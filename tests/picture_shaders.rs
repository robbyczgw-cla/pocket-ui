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
    assert_eq!(n, 3 * 9 + 3 * 3, "3 sharpnesses × 9 effects, and LCD grid + SimpleTex + Pixel Transparency with GBA colours");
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

#[test]
fn pixel_transparency_matches_reference_casts_shadows_tints_per_system_avoids_moire_and_combines_with_gba_colours() {
    let Some((mut r, _h)) = renderer() else { return };

    // 1. Flat white field at GBA 5x Integer (1240x1080, picture at (20, 140), 1200x800):
    //    GPU output matches CPU reference bit-accurately across pixel cells, gaps, and grain tile seams.
    let white = frame(240, 160, |_, _| 0xffffff);
    let pt_gba = draw(&mut r, "gba", &white, 1.5, &settings(&[("sharpness", "crisp"), ("effect", "pixeltrans")]));
    let (x0, y0) = (20u32, 140u32);
    for dy in 0..10u32 {
        for dx in 0..10u32 {
            let (px, py) = (50 * 5 + dx, 40 * 5 + dy);
            let cx = fx::lcd_gap_cover((px as f32 + 0.5) / 5.0, 5.0, fx::PT_GAP);
            let cy = fx::lcd_gap_cover((py as f32 + 0.5) / 5.0, 5.0, fx::PT_GAP);
            let uv = [(px as f32 + 0.5) / 1200.0, (py as f32 + 0.5) / 800.0];
            let want = fx::pixel_transparency_apply([1.0; 3], [1.0; 3], cx, cy, 5.0, [px as f32 + 0.5, py as f32 + 0.5], uv, fx::PtProfile::Gba, false);
            let got = pt_gba.at(x0 + px, y0 + py);
            for ch in 0..3 {
                assert!((got[ch] - want[ch]).abs() <= 2.0 / 255.0, "PT GBA ({px},{py}) ch {ch}: GPU {} vs ref {}", got[ch], want[ch]);
            }
        }
    }

    // 2. System-specific reflective backing tints for GB, GBC, and GBA on identical white input.
    //    Average a 28x28 interior patch so zero-mean paper grain cancels cleanly across profiles.
    let white_gb = frame(160, 144, |_, _| 0xffffff);
    let shot_gb = draw(&mut r, "gb", &white_gb, 160.0 / 144.0, &settings(&[("sharpness", "crisp"), ("effect", "pixeltrans")]));
    let shot_gbc = draw(&mut r, "gbc", &white_gb, 160.0 / 144.0, &settings(&[("sharpness", "crisp"), ("effect", "pixeltrans")]));
    let mean_rgb = |shot: &Shot, sx: u32, sy: u32| {
        let mut s = [0.0f32; 3];
        for dy in 0..28u32 {
            for dx in 0..28u32 {
                let p = shot.at(sx + dx, sy + dy);
                for ch in 0..3 {
                    s[ch] += p[ch];
                }
            }
        }
        s.map(|v| v / (28.0 * 28.0))
    };
    let (c_gb, c_gbc, c_gba) = (mean_rgb(&shot_gb, 600, 520), mean_rgb(&shot_gbc, 600, 520), mean_rgb(&pt_gba, x0 + 580, y0 + 380));
    assert!(c_gb[1] > c_gb[2] + 0.04, "GB white must show warm sage-olive reflective backing: {c_gb:?}");
    assert!(c_gbc[1] < 0.95 && c_gbc[1] > 0.85, "GBC white must show reflective silver backing: {c_gbc:?}");
    assert!(c_gba[1] > c_gbc[1] + 0.015 && c_gbc[1] > c_gb[1] + 0.015, "GBA > GBC > GB backing luminance: {c_gb:?} {c_gbc:?} {c_gba:?}");

    // 3. Directional optical drop shadow: a dark square on white casts a visible shadow down-right,
    //    NOT up-left, while pure black inside the square stays dark for sharp contrast and text.
    let sq = frame(160, 144, |x, y| if (60..90).contains(&x) && (50..80).contains(&y) { 0x000000 } else { 0xffffff });
    let pt_sq = draw(&mut r, "gbc", &sq, 160.0 / 144.0, &settings(&[("sharpness", "crisp"), ("effect", "pixeltrans")]));
    let clean_sq = draw(&mut r, "gbc", &sq, 160.0 / 144.0, &settings(&[("sharpness", "crisp")]));
    // 7x Integer at (60, 36):
    // - Inside dark square (75, 65) stays jet black.
    assert!(pt_sq.at(60 + 75 * 7 + 3, 36 + 65 * 7 + 3)[1] < 0.02, "black pixels stay dark");
    // - Just right of square at texel (90, 65), output offset dx=1 (right after grid line): shadowed!
    let right_shadow = pt_sq.at(60 + 90 * 7 + 1, 36 + 65 * 7 + 3)[1];
    // - Just below square at texel (75, 80), output offset dy=1: shadowed!
    let below_shadow = pt_sq.at(60 + 75 * 7 + 3, 36 + 80 * 7 + 1)[1];
    // - Far unshadowed white at texel (120, 65) and just left of square at (59, 65): bright reflective backing!
    let far_white = pt_sq.at(60 + 120 * 7 + 3, 36 + 65 * 7 + 3)[1];
    let left_white = pt_sq.at(60 + 59 * 7 + 5, 36 + 65 * 7 + 3)[1];
    assert!(right_shadow < far_white - 0.07, "dark square must cast down-right shadow on right edge: right={right_shadow}, far={far_white}");
    assert!(below_shadow < far_white - 0.07, "dark square must cast down-right shadow on bottom edge: below={below_shadow}, far={far_white}");
    assert!((left_white - far_white).abs() < 0.04, "left side must not be shadowed: left={left_white}, far={far_white}");
    assert!(clean_sq.at(60 + 90 * 7 + 1, 36 + 65 * 7 + 3)[1] > 0.99, "Clean has no shadow");

    // 4. Custom 4-green DMG Game Boy palette keeps its lush green hue while casting visible drop shadows.
    let dmg = frame(160, 144, |x, y| if (60..90).contains(&x) && (50..80).contains(&y) { 0x0f380f } else { 0x9bbc0f });
    let pt_dmg = draw(&mut r, "gb", &dmg, 160.0 / 144.0, &settings(&[("sharpness", "crisp"), ("effect", "pixeltrans")]));
    let dmg_bg = pt_dmg.at(60 + 120 * 7 + 3, 36 + 65 * 7 + 3);
    let dmg_sh = pt_dmg.at(60 + 90 * 7 + 1, 36 + 65 * 7 + 3);
    assert!(dmg_bg[1] > dmg_bg[2] + 0.50, "DMG 4-green palette must preserve green chroma: {dmg_bg:?}");
    assert!(dmg_sh[1] < dmg_bg[1] - 0.025, "DMG dark shade must cast drop shadow onto light green: bg={dmg_bg:?}, sh={dmg_sh:?}");

    // 5. Pure black remains strictly #000000, and dark scenes never wash out with bright silver grid lines.
    let black = frame(240, 160, |_, _| 0x000000);
    let pt_black = draw(&mut r, "gba", &black, 1.5, &settings(&[("sharpness", "crisp"), ("effect", "pixeltrans")]));
    assert!(pt_black.0.chunks_exact(4).all(|p| p[0] == 0 && p[1] == 0 && p[2] == 0), "black must remain pure black");
    let cave = frame(240, 160, |_, _| 0x1a222e);
    let pt_cave = draw(&mut r, "gba", &cave, 1.5, &settings(&[("sharpness", "crisp"), ("effect", "pixeltrans")]));
    let clean_cave = draw(&mut r, "gba", &cave, 1.5, &settings(&[("sharpness", "crisp")]));
    let pt_cave_mean = mean_rgb(&pt_cave, x0 + 580, y0 + 380);
    let clean_cave_mean = mean_rgb(&clean_cave, x0 + 580, y0 + 380);
    assert!(pt_cave_mean[1] <= clean_cave_mean[1] + 0.005, "dark cave must stay dark, not milky: pt={pt_cave_mean:?} clean={clean_cave_mean:?}");

    // 6. Fractional-scale uniformity (zero Moire beating) at 1920x1080 Aspect (6.75x) and 1024x768 Brick Aspect (4.267x).
    for (vw, vh, x_start, block_px) in [(1920u32, 1080u32, 300u32, 27u32), (1024, 768, 128, 64)] {
        let flat = frame(240, 160, |_, _| 0xd8e0d0);
        r.set_frame_source("gba", &[]);
        r.upload(&flat);
        let buf = r.render_offscreen(vw, vh, 1.5, &settings(&[("scaling", "aspect"), ("sharpness", "crisp"), ("effect", "pixeltrans")]));
        let blocks: Vec<f32> = (0..10u32)
            .map(|b| {
                let mut s = 0.0f32;
                for y in (vh / 3)..(vh / 3 + 48) {
                    for dx in 0..block_px {
                        let i = ((y * vw + x_start + b * block_px + dx) * 4) as usize;
                        s += fx::lin(buf[i + 1] as f32 / 255.0);
                    }
                }
                s / (48.0 * block_px as f32)
            })
            .collect();
        let mean = blocks.iter().sum::<f32>() / blocks.len() as f32;
        let spread = blocks.iter().cloned().fold(0.0f32, f32::max) - blocks.iter().cloned().fold(9.0f32, f32::min);
        assert!(spread / mean < 0.02, "{vw}x{vh} fractional Pixel Transparency beat by {:.2}% (Moire)", spread / mean * 100.0);
    }

    // 7. GBA LCD colours integration without double colour correction, plus Sharp/Fullscreen/Frame/TATE safety.
    let split = frame(240, 160, |x, _| if x < 120 { 0xffffff } else { 0x80a060 });
    let off = draw(&mut r, "gba", &split, 1.5, &settings(&[("sharpness", "crisp"), ("effect", "pixeltrans")]));
    let on = draw(&mut r, "gba", &split, 1.5, &settings(&[("sharpness", "crisp"), ("effect", "pixeltrans"), ("lcd_colour", "on")]));
    let mid = (20 + 200 * 5 + 3, 303);
    assert!(on.at(mid.0, mid.1)[1] < off.at(mid.0, mid.1)[1] - 0.05, "GBA lcd_colour must apply under Pixel Transparency");
    let gbc_on = draw(&mut r, "gbc", &split, 1.5, &settings(&[("sharpness", "crisp"), ("effect", "pixeltrans"), ("lcd_colour", "on")]));
    let gbc_off = draw(&mut r, "gbc", &split, 1.5, &settings(&[("sharpness", "crisp"), ("effect", "pixeltrans")]));
    assert_eq!(gbc_on.at(mid.0, mid.1), gbc_off.at(mid.0, mid.1), "lcd_colour stays GBA-only");
    let mut core = settings(&[("sharpness", "crisp"), ("effect", "pixeltrans"), ("lcd_colour", "on")]);
    core.core_colour = true;
    let stepped = draw(&mut r, "gba", &split, 1.5, &core);
    assert_eq!(stepped.at(mid.0, mid.1), off.at(mid.0, mid.1), "core_colour avoids double colour correction");

    for extra in [&[("sharpness", "sharp")][..], &[("scaling", "fullscreen")], &[("scaling", "native"), ("frame", "wide")], &[("orientation", "right")]] {
        let mut s = settings(&[("sharpness", "crisp"), ("effect", "pixeltrans"), ("lcd_colour", "on")]);
        for (k, v) in extra {
            assert!(s.set(k, v));
        }
        let out = draw(&mut r, "gba", &split, 1.5, &s);
        assert!(out.0.chunks_exact(4).any(|p| p[1] > 120), "Pixel Transparency with {extra:?} must draw visible game pixels");
    }
}

/// Generates 4-way visual comparison sheets (Clean vs LCD grid vs SimpleTex vs Pixel Transparency)
/// and prints Host (Mesa/llvmpipe) render times when `POCKET_PT_SHOTS_DIR` is set.
#[test]
#[ignore = "writes visual comparison PNGs to POCKET_PT_SHOTS_DIR and logs host render timings"]
fn generate_pixel_transparency_comparison_sheets() {
    use font8x8::legacy::BASIC_LEGACY;
    use glow::HasContext;
    use std::path::PathBuf;
    use std::time::Instant;

    let Some(raw_dir) = std::env::var_os("POCKET_PT_SHOTS_DIR").map(PathBuf::from) else {
        eprintln!("Set POCKET_PT_SHOTS_DIR to write comparison PNGs");
        return;
    };
    let dir = if raw_dir.is_absolute() {
        raw_dir
    } else if let Some(target) = std::env::var_os("CARGO_TARGET_DIR") {
        PathBuf::from(target).join(raw_dir)
    } else {
        raw_dir
    };
    std::fs::create_dir_all(&dir).unwrap();
    let Some((mut r, h)) = renderer() else { panic!("headless GLES context required") };
    eprintln!("HOST RENDERER (not handheld hardware): {}", h.renderer);

    struct Buf { w: u32, h: u32, px: Vec<u32> }
    impl Buf {
        fn new(w: u32, h: u32, fill: u32) -> Self { Self { w, h, px: vec![fill; (w * h) as usize] } }
        fn set(&mut self, x: i32, y: i32, c: u32) {
            if x >= 0 && y >= 0 && (x as u32) < self.w && (y as u32) < self.h {
                self.px[(y as u32 * self.w + x as u32) as usize] = c;
            }
        }
        fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: u32) {
            for dy in 0..h { for dx in 0..w { self.set(x + dx, y + dy, c); } }
        }
        fn border(&mut self, x: i32, y: i32, w: i32, h: i32, c: u32) {
            self.rect(x, y, w, 1, c);
            self.rect(x, y + h - 1, w, 1, c);
            self.rect(x, y, 1, h, c);
            self.rect(x + w - 1, y, 1, h, c);
        }
        fn disc(&mut self, cx: i32, cy: i32, rx: i32, ry: i32, c: u32) {
            for y in (cy - ry)..=(cy + ry) {
                for x in (cx - rx)..=(cx + rx) {
                    let dx = (x - cx) as f32 / rx.max(1) as f32;
                    let dy = (y - cy) as f32 / ry.max(1) as f32;
                    if dx * dx + dy * dy <= 1.0 { self.set(x, y, c); }
                }
            }
        }
        fn text(&mut self, mut x: i32, y: i32, s: &str, c: u32) {
            for ch in s.chars() {
                let code = ch as usize;
                if code < BASIC_LEGACY.len() {
                    for (row, bits) in BASIC_LEGACY[code].iter().enumerate() {
                        for col in 0..8 {
                            if (bits >> col) & 1 != 0 {
                                self.set(x + col, y + row as i32, c);
                            }
                        }
                    }
                }
                x += 8;
            }
        }
        fn to_frame(&self) -> Frame {
            Frame {
                width: self.w,
                height: self.h,
                pitch: self.w as usize * 4,
                format: PIXEL_XRGB8888,
                data: self.px.iter().flat_map(|p| p.to_le_bytes()).collect(),
            }
        }
    }

    // Scene 1: Bright monster battle (GBC 160x144) on pure white #FFFFFF backdrop.
    let battle_frame = {
        let mut b = Buf::new(160, 144, 0xffffff);
        // Enemy status box top-left
        b.text(8, 8, "EMBERIX", 0x181818);
        b.text(14, 18, "LV24", 0x181818);
        b.rect(14, 28, 62, 5, 0x202020);
        b.rect(15, 29, 44, 3, 0x28b838);
        b.rect(59, 29, 16, 3, 0xf0f0f0);
        b.rect(8, 35, 72, 2, 0x181818);
        b.rect(8, 22, 2, 14, 0x181818);
        // Enemy oval platform + vibrant crimson/gold creature sprite top-right
        b.disc(118, 52, 26, 7, 0xd8e0c8);
        b.disc(118, 51, 22, 5, 0xeef4e4);
        b.disc(118, 36, 15, 14, 0x181818);
        b.disc(118, 36, 13, 12, 0xe83828);
        b.disc(115, 32, 8, 7, 0xff7830);
        b.disc(118, 41, 8, 6, 0xffd848);
        b.rect(108, 20, 4, 7, 0x181818); b.rect(109, 21, 2, 5, 0xffb830);
        b.rect(124, 20, 4, 7, 0x181818); b.rect(125, 21, 2, 5, 0xffb830);
        b.rect(111, 31, 4, 4, 0x101010); b.set(112, 32, 0xffffff);
        b.rect(121, 31, 4, 4, 0x101010); b.set(122, 32, 0xffffff);
        b.disc(135, 34, 5, 5, 0xffd028); b.disc(136, 33, 3, 3, 0xff5020);
        // Player platform + teal/cobalt back-sprite bottom-left
        b.disc(42, 92, 28, 7, 0xd8e0c8);
        b.disc(42, 91, 24, 5, 0xeef4e4);
        b.disc(42, 78, 17, 15, 0x181818);
        b.disc(42, 78, 15, 13, 0x2088c8);
        b.disc(38, 74, 10, 8, 0x48c0e8);
        b.disc(47, 81, 8, 7, 0x185898);
        b.rect(28, 64, 5, 7, 0x181818); b.rect(29, 65, 3, 5, 0x48c0e8);
        b.rect(50, 64, 5, 7, 0x181818); b.rect(51, 65, 3, 5, 0x48c0e8);
        // Player status box mid-right
        b.text(84, 64, "AQUAFIN", 0x181818);
        b.text(104, 74, "LV25", 0x181818);
        b.rect(86, 83, 62, 5, 0x202020);
        b.rect(87, 84, 54, 3, 0x28b838);
        b.rect(141, 84, 6, 3, 0xf0f0f0);
        b.text(92, 91, "48/52", 0x181818);
        b.rect(82, 100, 72, 2, 0x181818);
        b.rect(152, 84, 2, 17, 0x181818);
        // Bottom dialogue + action menu box
        b.rect(2, 106, 156, 36, 0xffffff);
        b.border(2, 106, 156, 36, 0x101010);
        b.border(4, 108, 152, 32, 0x101010);
        b.rect(80, 108, 2, 32, 0x101010);
        b.text(9, 114, "WHAT WILL", 0x101010);
        b.text(9, 126, "AQUAFIN?", 0x101010);
        b.text(86, 114, ">FIGHT", 0x101010);
        b.text(86, 126, " BAG", 0x101010);
        b.text(124, 126, "RUN", 0x101010);
        b.to_frame()
    };

    // Scene 2: Colorful GBC village overworld (160x144).
    let overworld_frame = {
        let mut b = Buf::new(160, 144, 0x68b830);
        // Textured grass blades
        for ty in 0..8 {
            for tx in 0..10 {
                let (x, y) = (tx * 16, ty * 16);
                if (tx + ty) % 2 == 0 {
                    b.set(x + 3, y + 4, 0x509820); b.set(x + 4, y + 5, 0x509820);
                    b.set(x + 11, y + 10, 0x80d048); b.set(x + 12, y + 9, 0x80d048);
                } else {
                    b.set(x + 6, y + 12, 0x509820); b.set(x + 10, y + 3, 0x80d048);
                }
            }
        }
        // Cream sand border + warm brick path
        b.rect(18, 20, 124, 96, 0xf4f0a8);
        b.rect(28, 30, 104, 76, 0x68b830);
        b.rect(68, 70, 24, 58, 0xc87838);
        b.rect(0, 100, 92, 22, 0xc87838);
        for y in (72..126).step_by(6) {
            for x in (0..92).step_by(8) {
                if (x >= 68 && x < 92) || y >= 100 {
                    b.set(x + 2, y + 1, 0xf0c078);
                    b.set(x + 5, y + 4, 0x985020);
                }
            }
        }
        // Top row of lush round trees
        for tx in 0..5 {
            let cx = 16 + tx * 32;
            b.disc(cx, 12, 14, 11, 0x102810);
            b.disc(cx, 11, 12, 9, 0x207030);
            b.disc(cx - 2, 9, 8, 6, 0x48a848);
            b.disc(cx - 3, 7, 4, 3, 0x98e068);
        }
        // Village house with cobalt/blue roof, wood walls, dark doorway
        b.rect(52, 34, 56, 40, 0x101010);
        b.rect(54, 36, 52, 16, 0x2840d8);
        for rx in (56..104).step_by(8) {
            b.rect(rx, 37, 4, 14, 0x6888ff);
            b.rect(rx + 4, 37, 2, 14, 0x182880);
        }
        b.rect(54, 53, 52, 19, 0xc08848);
        b.rect(56, 56, 12, 10, 0x202020); b.rect(58, 58, 8, 6, 0x88b8d8);
        b.rect(92, 56, 12, 10, 0x202020); b.rect(94, 58, 8, 6, 0x88b8d8);
        b.rect(72, 55, 16, 17, 0x101010);
        b.rect(74, 57, 12, 15, 0x182418);
        // Flowers with white petals
        for (fx, fy) in [(32, 52), (38, 62), (118, 84), (124, 68)] {
            b.rect(fx - 2, fy, 5, 1, 0xffffff);
            b.rect(fx, fy - 2, 1, 5, 0xffffff);
            b.set(fx, fy, 0xffd020);
        }
        // Outlined green hero sprite
        b.rect(34, 72, 12, 14, 0x101010);
        b.rect(36, 73, 8, 4, 0x28a838);
        b.rect(36, 77, 8, 4, 0xf8c888);
        b.set(38, 78, 0x101010); b.set(42, 78, 0x101010);
        b.rect(36, 81, 8, 4, 0x28a838);
        // Cream bottom HUD bar with icons, numbers, and red hearts
        b.rect(0, 126, 160, 18, 0xf4f0b0);
        b.rect(0, 126, 160, 1, 0x101010);
        b.text(4, 131, "B[S] A[W] 042", 0x101010);
        for h_i in 0..3 {
            let hx = 122 + h_i * 11;
            b.rect(hx + 1, 131, 3, 2, 0xd82028); b.rect(hx + 5, 131, 3, 2, 0xd82028);
            b.rect(hx, 133, 9, 3, 0xd82028);
            b.rect(hx + 2, 136, 5, 2, 0xd82028);
            b.rect(hx + 4, 138, 1, 1, 0xd82028);
            b.set(hx + 2, 132, 0xff9898);
        }
        b.to_frame()
    };

    // Scene 3: Classic Game Boy platformer (160x144) in both 4-green DMG AND 4-shade monochrome B&W.
    let make_gb_scene = |p: [u32; 4]| -> Frame {
        // p = [lightest, light, dark, darkest]
        let mut b = Buf::new(160, 144, p[0]);
        // Top HUD
        b.text(6, 5, "SCORE 012400", p[3]);
        b.text(114, 5, "W 1-1", p[3]);
        b.rect(0, 15, 160, 1, p[2]);
        // Fluffy clouds (outlined on lightest sky)
        for (cx, cy) in [(32, 34), (112, 28)] {
            b.disc(cx, cy, 14, 6, p[2]);
            b.disc(cx - 8, cy + 1, 8, 5, p[2]);
            b.disc(cx + 8, cy + 1, 8, 5, p[2]);
            b.disc(cx, cy, 12, 4, p[1]);
            b.disc(cx - 7, cy + 1, 6, 3, p[1]);
            b.disc(cx + 7, cy + 1, 6, 3, p[1]);
        }
        // Floating question & brick blocks
        for i in 0..4 {
            let bx = 40 + i * 16;
            b.rect(bx, 66, 15, 15, p[3]);
            b.rect(bx + 1, 67, 13, 13, if i == 1 { p[1] } else { p[2] });
            if i == 1 {
                b.text(bx + 4, 70, "?", p[3]);
            } else {
                b.rect(bx + 1, 73, 13, 1, p[3]);
                b.rect(bx + 7, 67, 1, 6, p[3]);
                b.rect(bx + 4, 74, 1, 6, p[3]);
            }
        }
        // Classic pipe on right
        b.rect(118, 86, 26, 34, p[3]);
        b.rect(116, 86, 30, 10, p[3]);
        b.rect(118, 88, 26, 6, p[2]);
        b.rect(121, 88, 6, 6, p[1]);
        b.rect(120, 96, 22, 24, p[2]);
        b.rect(123, 96, 5, 24, p[1]);
        // Hero sprite standing on ground
        b.rect(24, 96, 12, 22, p[3]);
        b.rect(26, 98, 8, 4, p[2]);
        b.rect(26, 102, 8, 5, p[1]);
        b.set(28, 104, p[3]); b.set(32, 104, p[3]);
        b.rect(26, 108, 8, 6, p[2]);
        b.rect(26, 114, 3, 4, p[3]); b.rect(31, 114, 3, 4, p[3]);
        // Ground tiles
        b.rect(0, 120, 160, 24, p[3]);
        for gx in (0..160).step_by(16) {
            b.rect(gx + 1, 121, 14, 10, p[2]);
            b.rect(gx + 2, 122, 11, 3, p[1]);
            b.rect(gx + 1, 132, 14, 11, p[2]);
        }
        b.to_frame()
    };
    let gb_dmg_frame = make_gb_scene([0x9bbc0f, 0x8bac0f, 0x306230, 0x0f380f]);
    let gb_mono_frame = make_gb_scene([0xffffff, 0xb0b0b0, 0x585858, 0x000000]);

    // Scene 4: GBA mixed sunlit + dark cavern + small crisp RPG menu (240x160).
    let gba_frame = {
        let mut b = Buf::new(240, 160, 0x88c8ff);
        // Sunlit bright sky gradient + white clouds
        b.rect(0, 0, 240, 28, 0x60a8f8);
        b.rect(0, 28, 240, 26, 0x98d4ff);
        b.rect(0, 54, 240, 20, 0xe8f4ff);
        b.disc(42, 22, 18, 8, 0xffffff);
        b.disc(56, 25, 14, 6, 0xffffff);
        b.disc(112, 18, 16, 6, 0xffffff);
        // Distant bright hills
        b.disc(48, 82, 56, 26, 0x50a848);
        b.disc(120, 86, 64, 28, 0x3c9038);
        // Dark dungeon cavern foreground bottom-left (tests dark contrast & no grey haze!)
        b.rect(0, 74, 136, 86, 0x181c28);
        b.rect(12, 86, 48, 56, 0x080a10);
        b.border(12, 86, 48, 56, 0x485068);
        b.rect(0, 140, 136, 20, 0x283040);
        // Glowing torch & bright knight sprite in dark foreground
        b.disc(72, 108, 6, 6, 0xffa820);
        b.disc(72, 107, 3, 3, 0xffffc0);
        b.rect(70, 114, 4, 14, 0x684020);
        b.rect(92, 104, 14, 24, 0x101010);
        b.rect(94, 106, 10, 8, 0xe8eef8);
        b.rect(94, 114, 10, 10, 0x3068d8);
        b.rect(96, 124, 3, 4, 0x503018); b.rect(100, 124, 3, 4, 0x503018);
        // Crisp bright white/cream RPG menu window on right with small 8x8 text
        b.rect(134, 12, 100, 138, 0xfcfcf8);
        b.border(134, 12, 100, 138, 0x182030);
        b.border(136, 14, 96, 134, 0x3858a8);
        b.rect(138, 16, 92, 14, 0x284898);
        b.text(144, 19, "PARTY MENU", 0xffffff);
        b.text(142, 36, ">ITEMS", 0x101018);
        b.text(142, 48, " MAGIC", 0x101018);
        b.text(142, 60, " EQUIP", 0x101018);
        b.text(142, 72, " STATUS", 0x101018);
        b.rect(140, 84, 88, 1, 0x3858a8);
        b.text(142, 90, "HP 148/160", 0x101018);
        b.rect(142, 100, 84, 5, 0x202028);
        b.rect(143, 101, 74, 3, 0x28c848);
        b.text(142, 110, "MP  28/40", 0x101018);
        b.rect(142, 120, 84, 5, 0x202028);
        b.rect(143, 121, 58, 3, 0x3088f8);
        b.text(142, 132, "GOLD 02480", 0x101018);
        b.to_frame()
    };

    let write_png = |path: &PathBuf, w: u32, h: u32, rgba: &[u8]| {
        let mut buf = Vec::new();
        let mut enc = png::Encoder::new(&mut buf, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(rgba).unwrap();
        std::fs::write(path, buf).unwrap();
    };

    let mut text = pocket_ui::text::Text::builtin();
    let blit_rgba = |dst: &mut [u32], dw: u32, dh: u32, src: &[u8], sw: u32, sh: u32, ox: u32, oy: u32| {
        for y in 0..sh.min(dh.saturating_sub(oy)) {
            for x in 0..sw.min(dw.saturating_sub(ox)) {
                let si = ((y * sw + x) * 4) as usize;
                let rgb = (u32::from(src[si]) << 16) | (u32::from(src[si + 1]) << 8) | u32::from(src[si + 2]);
                dst[((oy + y) * dw + ox + x) as usize] = rgb;
            }
        }
    };
    let save_canvas_png = |path: &PathBuf, w: u32, h: u32, px: &[u32]| {
        let rgba: Vec<u8> = px.iter().flat_map(|p| [((p >> 16) & 0xff) as u8, ((p >> 8) & 0xff) as u8, (p & 0xff) as u8, 255]).collect();
        write_png(path, w, h, &rgba);
    };

    let render_crop = |r: &mut Renderer, system: &str, f: &Frame, aspect: f32, vw: u32, vh: u32, s: &VideoSettings| -> (u32, u32, Vec<u8>) {
        r.set_frame_source(system, &[]);
        r.upload(f);
        let full = r.render_offscreen(vw, vh, aspect, s);
        let rect = r.placement(vw, vh, aspect, s).unwrap().0;
        let mut crop = vec![0u8; (rect.w * rect.h * 4) as usize];
        for y in 0..rect.h {
            let src_off = (((rect.y + y) * vw + rect.x) * 4) as usize;
            let dst_off = (y * rect.w * 4) as usize;
            crop[dst_off..dst_off + rect.w as usize * 4].copy_from_slice(&full[src_off..src_off + rect.w as usize * 4]);
        }
        (rect.w, rect.h, crop)
    };

    let mut make_4way = |file: &str, title: &str, system: &str, f: &Frame, aspect: f32, vw: u32, vh: u32, scaling: &str, lcd_colour: bool| {
        let lc = if lcd_colour { "on" } else { "off" };
        let modes: [(&str, VideoSettings); 4] = [
            ("Clean", settings(&[("scaling", scaling), ("sharpness", "crisp"), ("effect", "none")])),
            ("LCD grid", settings(&[("scaling", scaling), ("sharpness", "sharp"), ("effect", "grid"), ("lcd_colour", lc)])),
            ("SimpleTex", settings(&[("scaling", scaling), ("sharpness", "crisp"), ("effect", "simpletex"), ("lcd_colour", lc)])),
            ("Pixel Transparency", settings(&[("scaling", scaling), ("sharpness", "crisp"), ("effect", "pixeltrans"), ("lcd_colour", lc)])),
        ];
        let panels: Vec<(&str, u32, u32, Vec<u8>)> = modes.iter().map(|(lbl, s)| {
            let (pw, ph, buf) = render_crop(&mut r, system, f, aspect, vw, vh, s);
            (*lbl, pw, ph, buf)
        }).collect();
        let (pw, ph) = (panels[0].1, panels[0].2);
        let pad = 20u32;
        let top_bar = 44u32;
        let lbl_h = 30u32;
        let cw = pw * 2 + pad * 3;
        let ch = top_bar + (ph + lbl_h) * 2 + pad * 3;
        let mut canvas_px = vec![0x1b1817u32; (cw * ch) as usize];
        {
            let mut c = pocket_ui::gfx::Canvas::new(&mut canvas_px, cw, ch);
            text.draw_name(&mut c, pocket_ui::text::Face::Body, 22, pad as i32, 32, 0xf2e9dc, title);
        }
        for (idx, (lbl, w, h, buf)) in panels.iter().enumerate() {
            let col = (idx % 2) as u32;
            let row = (idx / 2) as u32;
            let ox = pad + col * (pw + pad);
            let oy = top_bar + pad + row * (ph + lbl_h + pad);
            {
                let mut c = pocket_ui::gfx::Canvas::new(&mut canvas_px, cw, ch);
                let col_fg = if idx == 3 { 0x9cd890 } else { 0xd8cfc2 };
                text.draw_name(&mut c, pocket_ui::text::Face::Body, 20, ox as i32, oy as i32 + 22, col_fg, lbl);
            }
            blit_rgba(&mut canvas_px, cw, ch, buf, *w, *h, ox, oy + lbl_h);
        }
        let out = dir.join(file);
        save_canvas_png(&out, cw, ch, &canvas_px);
        eprintln!("Wrote {} ({cw}x{ch}, panel {pw}x{ph})", out.display());
    };

    // 4-way sheets across all 4 required scene types + GB monochrome B&W.
    make_4way("01-gbc-battle-white-4way.png", "GBC White Battle (160x144 @ 1024x768 Brick Integer 5x)", "gbc", &battle_frame, 160.0 / 144.0, 1024, 768, "native", false);
    make_4way("02-gbc-overworld-4way.png", "GBC Overworld (160x144 @ 1280x720 Integer 5x)", "gbc", &overworld_frame, 160.0 / 144.0, 1280, 720, "native", false);
    make_4way("03a-gb-dmg-green-4way.png", "GB Classic 4-Green DMG Palette (160x144 @ 720x720 Integer 4x)", "gb", &gb_dmg_frame, 160.0 / 144.0, 720, 720, "native", false);
    make_4way("03b-gb-mono-bw-4way.png", "GB Monochrome Pocket/DMG (160x144 @ 720x720 Integer 4x)", "gb", &gb_mono_frame, 160.0 / 144.0, 720, 720, "native", false);
    make_4way("04-gba-mixed-text-4way.png", "GBA Bright+Dark+Menu w/ LCD colours (240x160 @ 1280x720 Aspect 4.5x)", "gba", &gba_frame, 1.5, 1280, 720, "aspect", true);

    // Sheet 5: Integer AND Fractional scaling matrix for Pixel Transparency across 720x720, 1024x768, 1280x720, 1920x1080.
    {
        let cases: [(&str, &str, &Frame, f32, u32, u32, &str, bool); 4] = [
            ("720x720 Aspect (4.50x frac GBC)", "gbc", &battle_frame, 160.0 / 144.0, 720, 720, "aspect", false),
            ("1024x768 Brick Aspect (5.33x frac GBC)", "gbc", &overworld_frame, 160.0 / 144.0, 1024, 768, "aspect", false),
            ("1024x768 Brick Aspect (4.27x frac GBA)", "gba", &gba_frame, 1.5, 1024, 768, "aspect", true),
            ("1920x1080 Aspect (6.75x frac GBA)", "gba", &gba_frame, 1.5, 1920, 1080, "aspect", true),
        ];
        // Take a 600x480 native 1:1 center-right crop of each rendered picture so every pixel is inspected 1:1 without resizing!
        let (tw, th) = (600u32, 480u32);
        let pad = 20u32;
        let top_bar = 44u32;
        let lbl_h = 30u32;
        let cw = tw * 2 + pad * 3;
        let ch = top_bar + (th + lbl_h) * 2 + pad * 3;
        let mut canvas_px = vec![0x1b1817u32; (cw * ch) as usize];
        {
            let mut c = pocket_ui::gfx::Canvas::new(&mut canvas_px, cw, ch);
            text.draw_name(&mut c, pocket_ui::text::Face::Body, 22, pad as i32, 32, 0xf2e9dc, "Pixel Transparency: 1:1 Native Crops Across Fractional Scales");
        }
        for (idx, (lbl, sys, frm, asp, vw, vh, sc, lc)) in cases.iter().enumerate() {
            let s = settings(&[("scaling", sc), ("sharpness", "crisp"), ("effect", "pixeltrans"), ("lcd_colour", if *lc { "on" } else { "off" })]);
            let (pw, ph, buf) = render_crop(&mut r, sys, frm, *asp, *vw, *vh, &s);
            let sx = pw.saturating_sub(tw) / 2;
            let sy = ph.saturating_sub(th) / 2;
            let col = (idx % 2) as u32;
            let row = (idx / 2) as u32;
            let ox = pad + col * (tw + pad);
            let oy = top_bar + pad + row * (th + lbl_h + pad);
            {
                let mut c = pocket_ui::gfx::Canvas::new(&mut canvas_px, cw, ch);
                text.draw_name(&mut c, pocket_ui::text::Face::Body, 18, ox as i32, oy as i32 + 20, 0x9cd890, lbl);
            }
            for y in 0..th.min(ph) {
                for x in 0..tw.min(pw) {
                    let si = (((sy + y) * pw + sx + x) * 4) as usize;
                    let rgb = (u32::from(buf[si]) << 16) | (u32::from(buf[si + 1]) << 8) | u32::from(buf[si + 2]);
                    canvas_px[((oy + lbl_h + y) * cw + ox + x) as usize] = rgb;
                }
            }
        }
        let out = dir.join("05-fractional-scales-1to1-pt.png");
        save_canvas_png(&out, cw, ch, &canvas_px);
        eprintln!("Wrote {} ({cw}x{ch})", out.display());
    }

    // Sheet 6: 2x-magnified pixel-level close-up comparing Clean | LCD grid | SimpleTex | Pixel Transparency
    // across GBC Battle text/sprite, GBC Overworld, GB 4-green DMG, GB Mono, GBA Menu text.
    {
        let rows: [(&str, &str, &Frame, f32, u32, u32, &str, bool, u32, u32); 5] = [
            ("GBC Battle (white + sprite + text)", "gbc", &battle_frame, 160.0 / 144.0, 1024, 768, "native", false, 355, 310),
            ("GBC Overworld (house + HUD)", "gbc", &overworld_frame, 160.0 / 144.0, 1280, 720, "native", false, 240, 180),
            ("GB 4-Green DMG (palette + shadow)", "gb", &gb_dmg_frame, 160.0 / 144.0, 720, 720, "native", false, 140, 240),
            ("GB Monochrome B&W (sage backing)", "gb", &gb_mono_frame, 160.0 / 144.0, 720, 720, "native", false, 140, 240),
            ("GBA Menu Text + Dark Edge (4.5x)", "gba", &gba_frame, 1.5, 1280, 720, "aspect", true, 540, 140),
        ];
        let (crop_w, crop_h) = (180u32, 110u32);
        let mag = 2u32;
        let (cell_w, cell_h) = (crop_w * mag, crop_h * mag);
        let pad = 16u32;
        let top_bar = 68u32;
        let lbl_h = 24u32;
        let cw = cell_w * 4 + pad * 5;
        let ch = top_bar + (cell_h + lbl_h + pad) * rows.len() as u32 + pad;
        let mut canvas_px = vec![0x1b1817u32; (cw * ch) as usize];
        let cols = ["Clean", "LCD grid", "SimpleTex", "Pixel Transparency"];
        {
            let mut c = pocket_ui::gfx::Canvas::new(&mut canvas_px, cw, ch);
            text.draw_name(&mut c, pocket_ui::text::Face::Body, 22, pad as i32, 28, 0xf2e9dc, "2x Pixel Close-Up: Clean vs LCD grid vs SimpleTex vs Pixel Transparency");
            for (ci, name) in cols.iter().enumerate() {
                let cx = pad + ci as u32 * (cell_w + pad);
                text.draw_name(&mut c, pocket_ui::text::Face::Body, 20, cx as i32, 58, if ci == 3 { 0x9cd890 } else { 0xd8cfc2 }, name);
            }
        }
        for (ri, (title, sys, frm, asp, vw, vh, sc, lc, sx, sy)) in rows.iter().enumerate() {
            let oy = top_bar + ri as u32 * (cell_h + lbl_h + pad);
            {
                let mut c = pocket_ui::gfx::Canvas::new(&mut canvas_px, cw, ch);
                text.draw_name(&mut c, pocket_ui::text::Face::Body, 17, pad as i32, oy as i32 + 18, 0xc4b8a8, title);
            }
            let lc_s = if *lc { "on" } else { "off" };
            let modes = [
                settings(&[("scaling", sc), ("sharpness", "crisp"), ("effect", "none")]),
                settings(&[("scaling", sc), ("sharpness", "sharp"), ("effect", "grid"), ("lcd_colour", lc_s)]),
                settings(&[("scaling", sc), ("sharpness", "crisp"), ("effect", "simpletex"), ("lcd_colour", lc_s)]),
                settings(&[("scaling", sc), ("sharpness", "crisp"), ("effect", "pixeltrans"), ("lcd_colour", lc_s)]),
            ];
            for (ci, s) in modes.iter().enumerate() {
                let (pw, ph, buf) = render_crop(&mut r, sys, frm, *asp, *vw, *vh, s);
                let x0 = (*sx).min(pw.saturating_sub(crop_w));
                let y0 = (*sy).min(ph.saturating_sub(crop_h));
                let ox = pad + ci as u32 * (cell_w + pad);
                for y in 0..crop_h.min(ph) {
                    for x in 0..crop_w.min(pw) {
                        let si = (((y0 + y) * pw + x0 + x) * 4) as usize;
                        let rgb = (u32::from(buf[si]) << 16) | (u32::from(buf[si + 1]) << 8) | u32::from(buf[si + 2]);
                        for dy in 0..mag {
                            for dx in 0..mag {
                                canvas_px[((oy + lbl_h + y * mag + dy) * cw + ox + x * mag + dx) as usize] = rgb;
                            }
                        }
                    }
                }
            }
        }
        let out = dir.join("06-pixel-closeup-2x-4way.png");
        save_canvas_png(&out, cw, ch, &canvas_px);
        eprintln!("Wrote {} ({cw}x{ch})", out.display());
    }

    // Host-only relative shader timing benchmark (Mesa/llvmpipe offscreen draws, NOT handheld GPU FPS!).
    r.set_frame_source("gba", &[]);
    r.upload(&gba_frame);
    let bench_modes: [(&str, VideoSettings); 6] = [
        ("Clean (crisp)", settings(&[("scaling", "aspect"), ("sharpness", "crisp"), ("effect", "none")])),
        ("LCD grid (sharp)", settings(&[("scaling", "aspect"), ("sharpness", "sharp"), ("effect", "grid")])),
        ("SimpleTex (crisp)", settings(&[("scaling", "aspect"), ("sharpness", "crisp"), ("effect", "simpletex")])),
        ("Pixel Transparency (crisp)", settings(&[("scaling", "aspect"), ("sharpness", "crisp"), ("effect", "pixeltrans")])),
        ("Pixel Transparency (sharp)", settings(&[("scaling", "aspect"), ("sharpness", "sharp"), ("effect", "pixeltrans")])),
        ("Pixel Transparency (crisp+gba)", settings(&[("scaling", "aspect"), ("sharpness", "crisp"), ("effect", "pixeltrans"), ("lcd_colour", "on")])),
    ];
    eprintln!("--- Host llvmpipe timing (1024x768 GBA Aspect, 40 draws each; NOT handheld GPU FPS) ---");
    for (name, s) in &bench_modes {
        let _ = r.draw_offscreen(1024, 768, 1.5, s); // warm shader compile
        unsafe { r.gl().finish(); }
        let t0 = Instant::now();
        for _ in 0..40 {
            assert!(r.draw_offscreen(1024, 768, 1.5, s));
            unsafe { r.gl().finish(); }
        }
        let ms = t0.elapsed().as_secs_f64() * 1000.0 / 40.0;
        eprintln!("HOST_BENCH {:30} {:.2} ms/frame", name, ms);
    }
}

#[test]
fn gba_3d_lut_gpu_output_matches_exact_cpu_formula_across_all_three_lcd_effects() {
    let Some((mut r, _h)) = renderer() else { return };
    // Patchwork of representative RGB555 colours (black, primaries, skin, sky, mid-greys, white) on 240x160 GBA at 5x Integer (1200x800 at (20, 140)).
    let swatches: [[u8; 3]; 12] = [
        [0, 0, 0],
        [255, 0, 0],
        [0, 255, 0],
        [0, 0, 255],
        [255, 255, 255],
        [123, 123, 123],
        [247, 198, 148],
        [99, 181, 247],
        [41, 140, 57],
        [214, 90, 41],
        [165, 57, 198],
        [24, 33, 49],
    ];
    let f = frame(240, 160, |x, _| {
        let [cr, cg, cb] = swatches[(x as usize / 20).min(swatches.len() - 1)];
        (u32::from(cr) << 16) | (u32::from(cg) << 8) | u32::from(cb)
    });
    let (x0, y0) = (20u32, 140u32);
    let shot_grid = draw(&mut r, "gba", &f, 1.5, &settings(&[("sharpness", "sharp"), ("effect", "grid"), ("lcd_colour", "on")]));
    let shot_st = draw(&mut r, "gba", &f, 1.5, &settings(&[("sharpness", "crisp"), ("effect", "simpletex"), ("lcd_colour", "on")]));
    let shot_pt = draw(&mut r, "gba", &f, 1.5, &settings(&[("sharpness", "crisp"), ("effect", "pixeltrans"), ("lcd_colour", "on")]));

    for (idx, &[cr, cg, cb]) in swatches.iter().enumerate() {
        let tx = idx as u32 * 20 + 10;
        let ty = 80u32;
        // Centre of texel (dx=2, dy=2 inside 5x5 cell): outside gap, flat neighbourhood.
        let (px, py) = (tx * 5 + 2, ty * 5 + 2);
        let src = [cr as f32 / 255.0, cg as f32 / 255.0, cb as f32 / 255.0];
        let gba_lin = fx::gba_colour(src);
        let cx = fx::lcd_gap_cover((px as f32 + 0.5) / 5.0, 5.0, fx::LCD_GAP);
        let cy = fx::lcd_gap_cover((py as f32 + 0.5) / 5.0, 5.0, fx::LCD_GAP);
        let grid_t = fx::lcd_transmission(cx, cy, 5.0);
        let want_grid = gba_lin.map(|c| fx::enc(c * grid_t).min(1.0));
        let got_grid = shot_grid.at(x0 + px, y0 + py);
        // 3/255 allows for software rasterisers whose 3D trilinear filter truncates intermediate 8-bit stages
        // on XRGB8888 values just shy of a 1/31 lattice point (e.g. 123/255 = 14.953/31); exact RGB555 lattice
        // accuracy (<= 0.55/255 across all 32,768 colours) is verified in picture_fx::tests.
        for ch in 0..3 {
            assert!((got_grid[ch] - want_grid[ch]).abs() <= 3.0 / 255.0, "Grid LUT swatch {idx} ch {ch}: gpu={} ref={}", got_grid[ch], want_grid[ch]);
        }
        let scx = fx::lcd_gap_cover((px as f32 + 0.5) / 5.0, 5.0, fx::SIMPLETEX_GAP);
        let scy = fx::lcd_gap_cover((py as f32 + 0.5) / 5.0, 5.0, fx::SIMPLETEX_GAP);
        let want_st = fx::simpletex_apply(gba_lin, scx, scy, 5.0, [px as f32 + 0.5, py as f32 + 0.5]).map(|c| fx::enc(c).min(1.0));
        let got_st = shot_st.at(x0 + px, y0 + py);
        for ch in 0..3 {
            assert!((got_st[ch] - want_st[ch]).abs() <= 3.0 / 255.0, "SimpleTex LUT swatch {idx} ch {ch}: gpu={} ref={}", got_st[ch], want_st[ch]);
        }
        let pcx = fx::lcd_gap_cover((px as f32 + 0.5) / 5.0, 5.0, fx::PT_GAP);
        let pcy = fx::lcd_gap_cover((py as f32 + 0.5) / 5.0, 5.0, fx::PT_GAP);
        let uv = [(px as f32 + 0.5) / 1200.0, (py as f32 + 0.5) / 800.0];
        let want_pt = fx::pixel_transparency_apply(src, src, pcx, pcy, 5.0, [px as f32 + 0.5, py as f32 + 0.5], uv, fx::PtProfile::Gba, true);
        let got_pt = shot_pt.at(x0 + px, y0 + py);
        for ch in 0..3 {
            assert!((got_pt[ch] - want_pt[ch]).abs() <= 3.0 / 255.0, "PixelTrans LUT swatch {idx} ch {ch}: gpu={} ref={}", got_pt[ch], want_pt[ch]);
        }
    }
}

#[test]
fn crisp_at_integer_scale_matches_sharp_identically() {
    let Some((mut r, _h)) = renderer() else { return };
    let f = frame(240, 160, |x, y| {
        if ((x / 3) + (y / 3)) % 2 == 0 { 0xe84828 } else { 0x1860d0 }
    });
    for effect in ["none", "grid", "simpletex"] {
        let sharp = draw(&mut r, "gba", &f, 1.5, &settings(&[("sharpness", "sharp"), ("effect", effect)]));
        let crisp = draw(&mut r, "gba", &f, 1.5, &settings(&[("sharpness", "crisp"), ("effect", effect)]));
        assert_eq!(sharp.0, crisp.0, "integer-scale Crisp must equal Sharp bit-for-bit for effect={effect}");
    }
    // PixelTransparency keeps GL_LINEAR under Crisp even at integer scales so its fractional drop-shadow tap stays feathered.
    let edge = frame(160, 144, |x, y| if (40..60).contains(&x) && (40..60).contains(&y) { 0x000000 } else { 0xffffff });
    let pt_sharp = draw(&mut r, "gb", &edge, 160.0 / 144.0, &settings(&[("sharpness", "sharp"), ("effect", "pixeltrans")]));
    let pt_crisp = draw(&mut r, "gb", &edge, 160.0 / 144.0, &settings(&[("sharpness", "crisp"), ("effect", "pixeltrans")]));
    assert_ne!(pt_sharp.0, pt_crisp.0, "integer-scale Crisp PixelTransparency must keep GL_LINEAR feathered drop shadows");
}

#[test]
fn u_tint_in_video_and_bezel_matches_legacy_overlay_draw_tint_pixel_for_pixel() {
    let Some((mut r, _h)) = renderer() else { return };
    let mut overlay = pocket_ui::overlay::Overlay::new(r.gl()).expect("overlay compiles");
    let f = frame(240, 160, |x, y| {
        let rr = (x * 255 / 239) as u32;
        let gg = (y * 255 / 159) as u32;
        let bb = (((x + y) * 255) / 398) as u32;
        (rr << 16) | (gg << 8) | bb
    });
    r.set_frame_source("gba", &[]);
    r.upload(&f);

    let tints: [(&str, [f32; 3]); 4] = [
        ("neutral", [1.0, 1.0, 1.0]),
        ("night-light", [1.0, 0.82, 0.60]),
        ("extra-dim", [0.55, 0.55, 0.55]),
        ("night-and-dim", [0.65, 0.48, 0.32]),
    ];
    let modes: [(&str, VideoSettings); 4] = [
        ("plain", settings(&[("sharpness", "sharp"), ("effect", "none"), ("frame", "none")])),
        ("grid-shell", settings(&[("sharpness", "sharp"), ("effect", "grid"), ("frame", "shell")])),
        ("crt", settings(&[("sharpness", "crisp"), ("effect", "crt"), ("frame", "none")])),
        ("pixeltrans", settings(&[("sharpness", "crisp"), ("effect", "pixeltrans"), ("frame", "none")])),
    ];

    for (mode_name, s) in &modes {
        r.set_tint([1.0; 3]);
        let neutral = r.render_offscreen(W, H, 1.5, s);
        for (tint_name, tint) in &tints {
            // Single-pass shader u_tint path (no fullscreen multiply pass).
            r.set_tint(*tint);
            let single = r.render_offscreen(W, H, 1.5, s);
            // Legacy two-pass path: untinted shaders followed by overlay::draw_tint fullscreen multiply.
            r.set_tint([1.0; 3]);
            let legacy = if *tint == [1.0; 3] {
                r.render_offscreen(W, H, 1.5, s)
            } else {
                r.render_offscreen_over(W, H, 1.5, s, &mut |gl| overlay.draw_tint(gl, *tint))
            };
            assert_eq!(single.len(), legacy.len());
            let mut max_diff = 0u8;
            let mut changed_vs_neutral = 0usize;
            for ((a, b), n) in single.chunks_exact(4).zip(legacy.chunks_exact(4)).zip(neutral.chunks_exact(4)) {
                for ch in 0..3 {
                    max_diff = max_diff.max(a[ch].abs_diff(b[ch]));
                    if a[ch] != n[ch] {
                        changed_vs_neutral += 1;
                    }
                }
            }
            let tol = if *tint == [1.0; 3] { 0 } else { 1 };
            assert!(
                max_diff <= tol,
                "{mode_name}/{tint_name}: u_tint diverged from overlay::draw_tint by {max_diff} (max allowed {tol})"
            );
            if *tint != [1.0; 3] {
                assert!(changed_vs_neutral > 10_000, "{mode_name}/{tint_name}: u_tint did not alter picture pixels");
            }
        }
    }

    // Verify draw_without_tint skips the multiply pass even when hud.tint != [1.0; 3] (so tint is never applied twice).
    let s = settings(&[("sharpness", "sharp"), ("effect", "none"), ("frame", "none")]);
    let warm = [0.90, 0.72, 0.50];
    let mut hud = pocket_ui::overlay::Hud::default();
    hud.tint = warm;
    r.set_tint(warm);
    let direct = r.render_offscreen(W, H, 1.5, &s);
    let with_hud = r.render_offscreen_over(W, H, 1.5, &s, &mut |gl| overlay.draw_without_tint(gl, &mut hud, W, H));
    assert_eq!(direct, with_hud, "draw_without_tint must not double-tint when u_tint already tinted the picture");
}

#[test]
fn program_cache_roundtrip_and_corrupt_recovery_on_real_gl() {
    let Some((gl, _h)) = pocket_ui::headless_gl::context().ok() else {
        if std::env::var_os("POCKET_REQUIRE_GL").is_some() {
            panic!("no headless GLES 3");
        }
        return;
    };
    let dir = tempfile::tempdir().expect("tempdir");
    let cache = pocket_ui::video_program::ProgramCache::with_dir(&gl, Some(dir.path().to_path_buf()));
    let mut programs = pocket_ui::video_program::Programs::new_with_cache(&gl, cache.clone()).expect("plain compiles");
    programs.warm(&gl, (pocket_ui::video_program::Sharpness::Sharp, pocket_ui::video_program::Effect::Grid, false));
    programs.delete(&gl);

    if cache.is_supported() {
        let bins: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("bin"))
            .collect();
        assert!(!bins.is_empty(), "driver supports program binaries, expected cached .bin files");
        // Second Programs instance loads from cached binaries cleanly.
        let mut programs2 = pocket_ui::video_program::Programs::new_with_cache(&gl, cache.clone()).expect("cached plain loads");
        programs2.warm(&gl, (pocket_ui::video_program::Sharpness::Sharp, pocket_ui::video_program::Effect::Grid, false));
        programs2.delete(&gl);
        // Corrupt every cached binary and confirm transparent recompile recovery.
        for path in &bins {
            std::fs::write(path, b"PUISHB01corrupted-bytes").unwrap();
        }
        let mut programs3 = pocket_ui::video_program::Programs::new_with_cache(&gl, cache).expect("corrupt cache falls back to compile");
        programs3.delete(&gl);
    }
}
