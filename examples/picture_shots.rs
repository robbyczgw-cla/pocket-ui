//! pocket-core's picture effects without a device: draws made-up test frames (drawn here, so free to share) through
//! the real renderer (`video::Renderer`, the shaders of `src/shaders/video.frag`) on a headless GLES 3 context
//! (`headless_gl`: Mesa's llvmpipe on a Linux machine), at the panel's 1240×1080, and writes each as a PNG.
//!
//!     cargo run --release --example picture_shots -- <out-dir> [scene-or-case-prefix …]
//!     cargo run --release --example picture_shots -- --time [frames]
//!     picture_shots --pt <dir> old|new [time]
//!
//! Cases are named `<scene>-<scaling>-<sharpness>-<effect>`, for example `snes-native-sharp-crt`, and `…-right` for the
//! picture of a Pocket held turned right (Screen orientation); scenes: snes, gba, gb, ps1, pattern, nds, n64 (640×480
//! through the 3D cores' path). `--time` draws every effect over the SNES scene at 4×, the PS1 scene at Aspect (3.875×)
//! and the N64 one, then the SNES scene at Fullscreen upright and turned (Screen orientation: the same pixels), each pass
//! until the GPU finished, and prints the wall time per picture; on llvmpipe that is the CPU's rasteriser (its timer
//! queries say nothing), so compare effects with each other, not with the device (docs/HOST.md "Picture effects":
//! `POCKET_CORE_GPU_TIMER=1` there).
//!
//! `--pt` measures Pixel Transparency on a computer and, built with `--features brick`, on a handheld (its EGL is
//! loaded at run time, no window, nothing outside `<dir>` is written). `old` draws in one pass, `new` in two parts
//! (where `video_program::splits`), at 640×480 and 1280×720, every picture timed until the GPU finished. Without `time`,
//! `old` then writes its pictures to `<dir>/ref` and `new` compares its own with them, pixel by pixel, removing each
//! one it has read. The exit code is 1 when a channel differs by more than 2 of 255 or a shader does not compile.
//! To compare two versions of the shader, `old` is a binary built with the other `video.frag`.

use std::path::Path;
use std::time::Instant;

use pocket_ui::libretro::{Frame, PIXEL_XRGB8888};
use pocket_ui::video::{Renderer, VideoSettings};

const VIEW: (u32, u32) = (1240, 1080);

struct Scene {
    name: &'static str,
    system: &'static str,
    w: u32,
    h: u32,
    aspect: f32,
    px: Vec<u32>,
}

impl Scene {
    fn new(name: &'static str, system: &'static str, w: u32, h: u32, aspect: f32) -> Self {
        Scene { name, system, w, h, aspect, px: vec![0; (w * h) as usize] }
    }
    fn set(&mut self, x: i32, y: i32, c: u32) {
        if x >= 0 && y >= 0 && (x as u32) < self.w && (y as u32) < self.h {
            self.px[(y as u32 * self.w + x as u32) as usize] = c;
        }
    }
    fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: u32) {
        for yy in y..y + h {
            for xx in x..x + w {
                self.set(xx, yy, c);
            }
        }
    }
    fn text(&mut self, x: i32, y: i32, s: &str, c: u32, shadow: Option<u32>) {
        for (i, ch) in s.chars().enumerate() {
            let glyph = font8x8::legacy::BASIC_LEGACY[(ch as usize).min(127)];
            for (row, bits) in glyph.iter().enumerate() {
                for col in 0..8 {
                    if bits >> col & 1 == 1 {
                        let (px, py) = (x + i as i32 * 8 + col, y + row as i32);
                        if let Some(s) = shadow {
                            self.set(px + 1, py + 1, s);
                        }
                        self.set(px, py, c);
                    }
                }
            }
        }
    }
    /// A sprite from rows of characters, each looked up in `pal` (space: transparent).
    fn sprite(&mut self, x: i32, y: i32, rows: &[&str], pal: &[(char, u32)]) {
        for (r, line) in rows.iter().enumerate() {
            for (c, ch) in line.chars().enumerate() {
                if let Some(&(_, col)) = pal.iter().find(|(k, _)| *k == ch) {
                    self.set(x + c as i32, y + r as i32, col);
                }
            }
        }
    }
    fn frame(&self) -> Frame {
        let data = self.px.iter().flat_map(|p| p.to_le_bytes()).collect();
        Frame { width: self.w, height: self.h, pitch: self.w as usize * 4, format: PIXEL_XRGB8888, data }
    }
}

fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) << 16 | (g as u32) << 8 | b as u32
}

fn lerp(a: u32, b: u32, t: f32) -> u32 {
    let ch = |s: u32| {
        let (x, y) = ((a >> s & 0xff) as f32, (b >> s & 0xff) as f32);
        ((x + (y - x) * t).round() as u32) << s
    };
    ch(16) | ch(8) | ch(0)
}

const HERO: &[&str] = &[
    "     RRRRR      ",
    "    RRRRRRRRR   ",
    "    HHHSSKS     ",
    "   HSHSSSKSSS   ",
    "   HSHHSSSKSSS  ",
    "   HHSSSSKKKK   ",
    "     SSSSSSS    ",
    "    RRBRRR      ",
    "   RRRBRRBRRR   ",
    "  RRRRBBBBRRRR  ",
    "  SSRBYBBYBRSS  ",
    "  SSSBBBBBBSSS  ",
    "  SSBBBBBBBBSS  ",
    "    BBB  BBB    ",
    "   HHH    HHH   ",
    "  HHHH    HHHH  ",
];
const HERO_PAL: &[(char, u32)] = &[('R', 0xd82800), ('H', 0x6b3a00), ('S', 0xfca044), ('K', 0x000000), ('B', 0x2038ec), ('Y', 0xfce0a8)];

/// A 16-bit home-console scene: a banded sky with a bright sun, hills, a dark cave wall, a sprite, coins and a HUD.
fn snes() -> Scene {
    let mut s = Scene::new("snes", "snes", 256, 224, 4.0 / 3.0);
    let bands = [0x1c2a6e, 0x26408c, 0x3a5aa8, 0x5276c0, 0x6c90d4, 0x8aaae0, 0xb4bcd8, 0xe0b890, 0xf09860];
    for y in 0..150 {
        let c = bands[(y as usize * bands.len() / 150).min(bands.len() - 1)];
        s.rect(0, y, 256, 1, c);
    }
    // Sun: white core, yellow rim.
    for y in -14..=14i32 {
        for x in -14..=14i32 {
            let d = ((x * x + y * y) as f32).sqrt();
            if d <= 14.0 {
                s.set(60 + x, 70 + y, if d < 9.0 { 0xfffff0 } else { 0xffd040 });
            }
        }
    }
    // Hills.
    for x in 0..256 {
        let h = 118.0 + 14.0 * ((x as f32) / 23.0).sin() + 6.0 * ((x as f32) / 7.0).cos();
        for y in h as i32..150 {
            s.set(x, y, if y < h as i32 + 2 { 0x8a6cb0 } else { 0x4a3a78 });
        }
    }
    // Ground: grass top, dirt tiles.
    for y in 150..224 {
        for x in 0..256 {
            let c = if y < 154 {
                0x58d838
            } else if y < 157 {
                0x30a020
            } else if (x / 16 + (y - 157) / 16) % 2 == 0 {
                0x8c5420
            } else {
                0x7a4818
            };
            s.set(x, y, c);
        }
    }
    // Dark cave wall on the right: bricks in deep greys (scanlines in dark areas).
    for y in 40..157 {
        for x in 176..256 {
            let (bx, by) = ((x - 176 + if (y / 8) % 2 == 0 { 0 } else { 8 }) % 16, y % 8);
            let c = if bx == 0 || by == 0 {
                0x101014
            } else if bx < 3 && by < 3 {
                0x40404c
            } else {
                0x262630
            };
            s.set(x, y, c);
        }
    }
    s.sprite(120, 134, HERO, HERO_PAL);
    for i in 0..4 {
        let cx = 90 + i * 22;
        for (dy, w) in [(0, 2), (1, 4), (2, 6), (3, 6), (4, 6), (5, 6), (6, 4), (7, 2)] {
            s.rect(cx + 3 - w / 2, 104 + dy, w, 1, 0xf8d820);
        }
        s.rect(cx + 3, 106, 1, 4, 0xa07000);
    }
    s.text(8, 8, "MARIO-ISH  x03", 0xffffff, Some(0x000000));
    s.text(152, 8, "SCORE 012300", 0xffffff, Some(0x000000));
    s.text(192, 140, "CAVE", 0xc8c8d0, None);
    s
}

/// A Game Boy Advance RPG scene: pastel field, a house, a text box.
fn gba() -> Scene {
    let mut s = Scene::new("gba", "gba", 240, 160, 1.5);
    for y in 0..160 {
        for x in 0..240 {
            let c = if y < 40 {
                lerp(0x78b8f8, 0xc8e8ff, y as f32 / 40.0)
            } else if (x / 8 + y / 8) % 2 == 0 {
                0x68c050
            } else {
                0x60b848
            };
            s.set(x, y, c);
        }
    }
    // House.
    s.rect(140, 30, 70, 50, 0xf0e0c0);
    for i in 0..20 {
        s.rect(135 + i, 30 - i, 80 - 2 * i, 1, if i % 3 == 0 { 0xb83820 } else { 0xd84830 });
    }
    s.rect(165, 55, 16, 25, 0x704020);
    s.rect(148, 44, 12, 10, 0x50a0e0);
    s.rect(190, 44, 12, 10, 0x50a0e0);
    // Path, flowers.
    for y in 80..120 {
        s.rect(166, y, 14, 1, 0xd8c890);
    }
    for (x, y, c) in [(30, 60, 0xff5080), (50, 75, 0xffe040), (80, 58, 0xff5080), (100, 90, 0xa060ff), (40, 100, 0xffe040)] {
        s.rect(x, y, 3, 3, c);
        s.set(x + 1, y + 1, 0xffffff);
    }
    s.sprite(60, 70, HERO, HERO_PAL);
    // Text box.
    s.rect(4, 118, 232, 38, 0xf8f8f8);
    s.rect(6, 120, 228, 34, 0x284878);
    s.rect(8, 122, 224, 30, 0xf8f8f8);
    s.text(14, 126, "Welcome to the village!", 0x303030, Some(0xc0c0c0));
    s.text(14, 140, "Skin, sky and grass.", 0x303030, Some(0xc0c0c0));
    s
}

/// A Game Boy scene in the four greens.
fn gb() -> Scene {
    let pal = [0xe0f8d0, 0x88c070, 0x346856, 0x081820];
    let mut s = Scene::new("gb", "gb", 160, 144, 160.0 / 144.0);
    for y in 0..144 {
        for x in 0..160 {
            s.set(x, y, pal[0]);
        }
    }
    for x in 0..160 {
        for y in 112..144 {
            s.set(x, y, if (x / 8 + y / 8) % 2 == 0 { pal[1] } else { pal[2] });
        }
    }
    for y in 24..64 {
        s.rect(12, y, 50, 1, pal[if y % 4 == 0 { 3 } else { 2 }]);
    }
    let gp = [('R', pal[3]), ('H', pal[3]), ('S', pal[1]), ('K', pal[3]), ('B', pal[2]), ('Y', pal[0])];
    s.sprite(90, 96, HERO, &gp);
    s.text(8, 4, "LEVEL 1-1", pal[3], None);
    s.text(80, 30, "PRESS", pal[3], None);
    s.text(80, 42, "START", pal[2], None);
    s
}

/// A PlayStation-like 3D frame: Gouraud-shaded shapes, a perspective floor, the console's 4×4 dither, and text.
fn ps1() -> Scene {
    let mut s = Scene::new("ps1", "psx", 320, 240, 4.0 / 3.0);
    const DITHER: [[i32; 4]; 4] = [[-4, 0, -3, 1], [2, -2, 3, -1], [-3, 1, -4, 0], [3, -1, 2, -2]];
    let dith = |c: u32, x: i32, y: i32| -> u32 {
        let d = DITHER[(y & 3) as usize][(x & 3) as usize] * 2;
        let ch = |sh: u32| ((((c >> sh & 0xff) as i32 + d).clamp(0, 255) as u32) & 0xf8) << sh;
        ch(16) | ch(8) | ch(0)
    };
    for y in 0..240 {
        for x in 0..320 {
            let c = if y < 120 {
                lerp(0x101830, 0x5070a8, y as f32 / 120.0)
            } else {
                // Floor: checker in perspective.
                let z = 60.0 / ((y - 110) as f32);
                let u = ((x as f32 - 160.0) * z / 8.0).floor() as i32;
                let v = (z * 8.0).floor() as i32;
                let base = if (u + v) % 2 == 0 { 0x907050 } else { 0x584030 };
                lerp(base, 0x202028, (z / 6.0).min(1.0))
            };
            s.set(x, y, dith(c, x, y));
        }
    }
    // A shaded sphere and a lit box.
    for y in -40..=40i32 {
        for x in -40..=40i32 {
            let r2 = (x * x + y * y) as f32 / 1600.0;
            if r2 <= 1.0 {
                let n = (1.0 - r2).sqrt();
                let l = (0.2 + 0.8 * (n * 0.7 - x as f32 / 40.0 * 0.3 - y as f32 / 40.0 * 0.5).max(0.0)).min(1.0);
                let spec = ((n * 0.7 - x as f32 / 40.0 * 0.3 - y as f32 / 40.0 * 0.5).max(0.0)).powf(30.0);
                let c = lerp(lerp(0x000000, 0xd03020, l), 0xffffff, spec);
                s.set(110 + x, 120 + y, dith(c, 110 + x, 120 + y));
            }
        }
    }
    for y in 80..170 {
        for x in 190..270 {
            let t = (x - 190) as f32 / 80.0;
            let c = if x < 230 { lerp(0x30c0a0, 0x186050, t * 2.0) } else { lerp(0x186050, 0x0c3028, (t - 0.5) * 2.0) };
            s.set(x, y, dith(c, x, y));
        }
    }
    s.text(12, 10, "LAP 2/3", 0xffffff, Some(0x000000));
    s.text(220, 10, "0'42\"18", 0xffe040, Some(0x000000));
    s.text(12, 222, "Gouraud + dither", 0xe0e0e0, Some(0x000000));
    s
}

/// A test pattern: grey ramp, colour bars, single-pixel lines and dots, text both ways round.
fn pattern() -> Scene {
    let mut s = Scene::new("pattern", "snes", 256, 224, 4.0 / 3.0);
    for i in 0..32 {
        let v = (i * 255 / 31) as u8;
        s.rect(i * 8, 0, 8, 40, rgb(v, v, v));
    }
    let bars = [0xffffff, 0xffff00, 0x00ffff, 0x00ff00, 0xff00ff, 0xff0000, 0x0000ff, 0x000000];
    for (i, c) in bars.iter().enumerate() {
        s.rect(i as i32 * 32, 40, 32, 40, *c);
    }
    for (i, c) in bars.iter().enumerate() {
        s.rect(i as i32 * 32, 80, 32, 20, lerp(0, *c, 0.35));
    }
    s.rect(0, 100, 256, 124, 0x000000);
    for y in 104..160 {
        if y % 2 == 0 {
            s.rect(4, y, 60, 1, 0xffffff);
        }
        if y % 4 == 0 {
            s.rect(68, y, 60, 1, 0xffffff);
        }
    }
    for x in 132..192 {
        if x % 2 == 0 {
            s.rect(x, 104, 1, 56, 0xffffff);
        }
    }
    for y in (104..160).step_by(6) {
        for x in (196..252).step_by(6) {
            s.set(x, y, 0xffffff);
        }
    }
    s.text(4, 168, "White on black 0123", 0xffffff, None);
    s.rect(0, 184, 256, 40, 0xffffff);
    s.text(4, 192, "Black on white 4567", 0x000000, None);
    s.text(4, 206, "Red on white", 0xd00000, None);
    s
}

/// Two GBA-like screens stacked, as the DS core sends them (256×384).
fn nds() -> Scene {
    let top = gba();
    let mut s = Scene::new("nds", "nds", 256, 384, 256.0 / 384.0);
    for y in 0..160i32 {
        for x in 0..240i32 {
            let c = top.px[(y * 240 + x) as usize];
            s.set(x + 8, y + 16, c);
            s.set(x + 8, y + 208, lerp(c, 0x204060, 0.4));
        }
    }
    s
}

/// A 3D core rendering at twice the console's lines: the PS1 scene drawn 2× (640×480) as an N64 core would hand it
/// over (a GL texture, `Renderer::copy_texture`), so the CRT draws the console's 240 lines, not 480.
fn n64() -> Scene {
    let small = ps1();
    let mut s = Scene::new("n64", "n64", 640, 480, 4.0 / 3.0);
    for y in 0..480 {
        for x in 0..640 {
            s.set(x, y, small.px[((y / 2) * 320 + x / 2) as usize]);
        }
    }
    s
}

fn scenes() -> Vec<Scene> {
    vec![snes(), gba(), gb(), ps1(), pattern(), nds(), n64()]
}

/// Hands the scene to the renderer: uploaded like a 2D core's frame, or as a 3D core's GL texture (n64).
fn give(r: &mut Renderer, scene: &Scene) {
    r.set_frame_source(scene.system, &[]);
    if scene.name != "n64" {
        r.upload(&scene.frame());
        return;
    }
    // RGBA bytes for a texture of our own, then the hardware-rendering path.
    let rgba: Vec<u8> = scene.px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, 255]).collect();
    unsafe {
        use glow::HasContext;
        let gl = r.gl();
        let tex = gl.create_texture().unwrap();
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
        gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, scene.w as i32, scene.h as i32, 0, glow::RGBA, glow::UNSIGNED_BYTE, Some(&rgba));
        r.copy_texture(tex, scene.w, scene.h, false);
        r.gl().delete_texture(tex);
    }
}

/// (scaling, sharpness, effect) per scene: the scales that occur on 1240×1080.
fn cases(scene: &str) -> Vec<(&'static str, &'static str, &'static str)> {
    let mut v = Vec::new();
    let effects: &[&str] = match scene {
        "gba" | "gb" | "nds" => &["none", "grid", "softglow", "smooth"],
        _ => &["none", "scanlines", "crt", "softglow", "smooth"],
    };
    let scalings: &[&str] = match scene {
        "nds" | "n64" => &["aspect"],
        "gb" | "gba" => &["native", "integer-smaller", "aspect"],
        _ => &["native", "aspect"],
    };
    for &scaling in scalings {
        for &sharp in &["sharp", "crisp"] {
            for &effect in effects {
                v.push((scaling, sharp, effect));
            }
        }
    }
    v
}

fn settings(scaling: &str, sharpness: &str, effect: &str, extra: &[(&str, &str)]) -> VideoSettings {
    let mut s = VideoSettings::default();
    s.set("scaling", scaling);
    s.set("sharpness", sharpness);
    s.set("effect", effect);
    for (k, v) in extra {
        s.set(k, v);
    }
    s
}

fn write_png(path: &Path, w: u32, h: u32, rgba: &[u8]) {
    let file = std::fs::File::create(path).expect("create png");
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(rgba).unwrap();
}

fn time(frames: u32) {
    let (gl, h) = pocket_ui::headless_gl::context().unwrap_or_else(|e| panic!("no headless GL: {e}"));
    println!("renderer: {}", h.renderer);
    let mut r = Renderer::new(gl).expect("renderer");
    r.set_gpu_timer(true);
    let pass = |r: &mut Renderer, scene: &Scene, s: &VideoSettings| {
        let _ = r.render_offscreen(VIEW.0, VIEW.1, scene.aspect, s); // compile, warm up
        r.gpu_timer_reset();
        let t0 = Instant::now();
        for _ in 0..frames {
            r.draw_offscreen(VIEW.0, VIEW.1, scene.aspect, s);
            // Until the GPU is done, so each pass is timed alone and the queries come back.
            unsafe { glow::HasContext::finish(r.gl()) };
        }
        let wall = t0.elapsed().as_secs_f32() * 1000.0 / frames as f32;
        (wall, r.gpu_timer_report().unwrap_or_else(|| "no timer query".into()))
    };
    const EFFECTS: [(&str, &str); 10] = [
        ("sharp", "none"),
        ("crisp", "none"),
        ("soft", "none"),
        ("sharp", "scanlines"),
        ("sharp", "crt"),
        ("crisp", "crt"),
        ("sharp", "softglow"),
        ("crisp", "softglow"),
        ("sharp", "smooth"),
        ("crisp", "smooth"),
    ];
    for (scene, scaling) in [(snes(), "native"), (ps1(), "aspect"), (n64(), "aspect")] {
        give(&mut r, &scene);
        for (sharp, effect) in EFFECTS {
            let (wall, gpu) = pass(&mut r, &scene, &settings(scaling, sharp, effect, &[]));
            println!("{:<7} {:<7} {:<6} {:<10} wall {:>6.2} ms/frame   {}", scene.name, scaling, sharp, effect, wall, gpu);
        }
    }
    // Screen orientation turns the picture in the vertex shader. At Fullscreen both cover the whole panel, so the same
    // pass over the same pixels: upright and turned should cost the same.
    let scene = snes();
    give(&mut r, &scene);
    for (sharp, effect) in EFFECTS {
        for orientation in ["normal", "right"] {
            let (wall, gpu) = pass(&mut r, &scene, &settings("fullscreen", sharp, effect, &[("orientation", orientation)]));
            println!("{:<7} {:<10} {:<6} {:<10} {:<6} wall {:>6.2} ms/frame   {}", scene.name, "fullscreen", sharp, effect, orientation, wall, gpu);
        }
    }
}

/// The GL of the machine at hand and what keeps its context alive. With the `brick` feature the vendor's EGL is
/// loaded at run time (a GBM render device where there is one, the default display else); without it, `headless_gl`.
#[cfg(feature = "brick")]
fn device_gl() -> (glow::Context, Box<dyn std::any::Any>) {
    use pocket_ui::brick_gl::Egl;
    let mut say = |line: String| {
        if !line.starts_with("EGL_EXTENSIONS") {
            eprintln!("egl: {line}");
        }
    };
    let egl = Egl::open("gbm-pbuffer", (16, 16), &mut say).or_else(|e| {
        eprintln!("egl: no GBM ({e:?}), trying the default display");
        Egl::open("pbuffer", (16, 16), &mut say)
    });
    let egl = egl.unwrap_or_else(|e| panic!("no GL: {e:?}"));
    assert!(egl.es3, "GLES 3 is needed");
    (egl.another_gl(), Box::new(egl))
}

#[cfg(not(feature = "brick"))]
fn device_gl() -> (glow::Context, Box<dyn std::any::Any>) {
    let (gl, headless) = pocket_ui::headless_gl::context().unwrap_or_else(|e| panic!("no headless GLES 3: {e}"));
    println!("gl: {}", headless.renderer);
    (gl, Box::new(headless))
}

/// The bottom quarter of `scene` in pseudo-random colours: every threshold of a look gets its pixels.
fn noisy(mut scene: Scene) -> Scene {
    let mut x = 0x2545_f491u32;
    for y in scene.h * 3 / 4..scene.h {
        for i in (y * scene.w)..((y + 1) * scene.w) {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            scene.px[i as usize] = x & 0xffffff;
        }
    }
    scene
}

/// A Game Boy Color picture: a corner of the GBA scene.
fn gbc() -> Scene {
    let wide = gba();
    let mut s = Scene::new("gbc", "gbc", 160, 144, 160.0 / 144.0);
    for y in 0..144 {
        for x in 0..160 {
            s.px[(y * 160 + x) as usize] = wide.px[((y + 16) * 240 + x + 60) as usize];
        }
    }
    s
}

fn read_png(path: &Path) -> Option<Vec<u8>> {
    let mut reader = png::Decoder::new(std::fs::File::open(path).ok()?).read_info().ok()?;
    let mut out = vec![0; reader.output_buffer_size()];
    reader.next_frame(&mut out).ok()?;
    Some(out)
}

/// Largest channel difference and the share of pixels more than 2 apart.
fn differ(a: &[u8], b: &[u8]) -> (u8, f64) {
    assert_eq!(a.len(), b.len());
    let mut max = 0;
    let mut far = 0u64;
    for (p, q) in a.chunks_exact(4).zip(b.chunks_exact(4)) {
        let d = p.iter().zip(q).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0);
        max = max.max(d);
        far += u64::from(d > 2);
    }
    (max, far as f64 * 100.0 / (a.len() / 4) as f64)
}

fn pt(dir: &Path, side: &str, time_only: bool) -> bool {
    const SIZES: [(u32, u32); 2] = [(640, 480), (1280, 720)];
    const WARM_UP: u32 = 20;
    const FRAMES: usize = 150;
    let new = match side {
        "old" => false,
        "new" => true,
        _ => panic!("old or new, not {side}"),
    };
    std::fs::create_dir_all(dir.join("ref")).expect("dir");
    // The driver's and pocket-ui's shader caches stay in the folder.
    for key in ["HOME", "XDG_CACHE_HOME", "MESA_SHADER_CACHE_DIR", "POCKETUI_DATA"] {
        std::env::set_var(key, dir.join("data"));
    }
    // `_context` is declared before the renderer, so it outlives it.
    let (gl, _context) = device_gl();
    let mut r = Renderer::new(gl).expect("renderer");
    let text = |name| unsafe { glow::HasContext::get_parameter_string(r.gl(), name) };
    println!("shader={side} GL_RENDERER={:?} GL_VERSION={:?}", text(glow::RENDERER), text(glow::VERSION));
    let started = Instant::now();
    if !time_only {
        if let Err(e) = r.check_variants() {
            println!("shader={side} FAILED: a shader does not compile: {e}");
            return false;
        }
    }
    r.set_split(new);

    let case = |scaling: &str, sharpness: &str, effect: &str, strength: &str, lcd: &str| {
        settings(scaling, sharpness, effect, &[("frame", "none"), ("pt_strength", strength), ("lcd_colour", lcd)])
    };
    let mut failed = 0;
    r.set_gpu_timer(true);
    for (w, h) in SIZES {
        // The looks as a small GPU draws them (Sharp); `full` covers the whole screen.
        let mut looks: Vec<(fn() -> Scene, &str, &str, &str)> = vec![
            (gb, "grid", "aspect", "off"),
            (gb, "pixeltrans", "aspect", "off"),
            (gba, "pixeltrans", "aspect", "on"),
        ];
        if (w, h) == (1280, 720) {
            looks.push((gb, "none", "aspect", "off"));
            looks.push((gb, "pixeltrans", "fullscreen", "off"));
        }
        for (scene, effect, scaling, lcd) in looks {
            let scene = scene();
            give(&mut r, &scene);
            let s = case(scaling, "sharp", effect, "authentic", lcd);
            let area = r.picture(w, h, scene.aspect, &s).expect("a picture");
            let draw = |r: &mut Renderer| {
                let t = Instant::now();
                r.draw_offscreen(w, h, scene.aspect, &s);
                unsafe { glow::HasContext::finish(r.gl()) };
                t.elapsed().as_secs_f32() * 1000.0
            };
            for _ in 0..WARM_UP {
                draw(&mut r);
            }
            r.gpu_timer_reset();
            let mut ms: Vec<f32> = (0..FRAMES).map(|_| draw(&mut r)).collect();
            ms.sort_by(f32::total_cmp);
            // Two parts from 2x up (`video_program::splits`).
            let split = new && effect == "pixeltrans" && area.w as u32 >= 2 * scene.w && area.h as u32 >= 2 * scene.h;
            if r.drew_split() != split {
                println!("shader={side} FAILED {effect} {} {w}x{h}: drawn in the wrong number of parts", scene.name);
                failed += 1;
            }
            let line = format!("shader={side} look={effect} scene={} screen={w}x{h} picture={}x{}", scene.name, area.w as u32, area.h as u32);
            println!("{line} median={:.2} p99={:.2} ms frames={FRAMES} via=glFinish", ms[FRAMES / 2], ms[FRAMES * 99 / 100]);
            if let Some(timer) = r.gpu_timer_report() {
                println!("{line} {timer} via=timer");
            }
        }
    }
    r.set_gpu_timer(false);
    if time_only {
        return failed == 0;
    }

    let mut worst = 0;
    let (mut compared, mut in_two) = (0, 0);
    for (w, h) in SIZES {
        for (scene, lcd) in [(noisy(gb()), "off"), (noisy(gbc()), "off"), (noisy(gba()), "off"), (noisy(gba()), "on")] {
            give(&mut r, &scene);
            // Sharp is drawn in two parts from 2x up, the others in one pass; those with the strongest look only.
            let cases: [(&str, &str, &[&str]); 5] = [
                ("aspect", "sharp", &["subtle", "authentic", "strong"]),
                ("integer-smaller", "sharp", &["subtle", "authentic", "strong"]),
                ("integer-smaller", "crisp", &["strong"]),
                ("aspect", "crisp", &["strong"]),
                ("aspect", "soft", &["strong"]),
            ];
            for (scaling, sharpness, strengths) in cases {
                let plain = case(scaling, sharpness, "none", "authentic", lcd);
                let clean = r.render_offscreen(w, h, scene.aspect, &plain);
                let area = r.picture(w, h, scene.aspect, &plain).expect("a picture");
                // "Integer (smaller)" is 1x for the GBA at 640×480: below 2x the look is drawn in one pass.
                let split = sharpness == "sharp" && area.w as u32 >= 2 * scene.w && area.h as u32 >= 2 * scene.h;
                for &strength in strengths {
                    let name = format!("{w}x{h}-{}-lcd-{lcd}-{scaling}-{sharpness}-{strength}", scene.name);
                    let picture = r.render_offscreen(w, h, scene.aspect, &case(scaling, sharpness, "pixeltrans", strength, lcd));
                    // A shader the driver rejects at this point falls back to the plain picture.
                    if picture == clean {
                        println!("shader={side} FAILED {name}: the look was not drawn");
                        failed += 1;
                    }
                    let file = dir.join("ref").join(format!("{name}.png"));
                    if !new {
                        write_png(&file, w, h, &picture);
                        continue;
                    }
                    if r.drew_split() != split {
                        println!("shader={side} FAILED {name}: drawn in the wrong number of parts");
                        failed += 1;
                    }
                    let Some(before) = read_png(&file) else {
                        println!("shader={side} FAILED {name}: no picture of the old shader");
                        failed += 1;
                        continue;
                    };
                    let _ = std::fs::remove_file(&file);
                    let (max, far) = differ(&picture, &before);
                    worst = worst.max(max);
                    compared += 1;
                    in_two += u32::from(split);
                    if max > 2 {
                        println!("shader={side} DIFFERS {name}: max {max}, {far:.4} % of pixels more than 2 apart");
                    }
                }
            }
        }
    }
    if new {
        println!("pixels: {compared} pictures against the old shader ({in_two} drawn in two parts), worst channel difference {worst} of 255");
    }
    println!("shader={side} done in {:.0} s, {failed} failures", started.elapsed().as_secs_f32());
    failed == 0 && worst <= 2
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--pt") {
        let (Some(dir), Some(side)) = (args.get(1), args.get(2)) else { panic!("usage: picture_shots --pt <dir> old|new [time]") };
        let time_only = args.get(3).is_some_and(|a| a == "time");
        if !pt(Path::new(dir), side, time_only) {
            std::process::exit(1);
        }
        return;
    }
    if args.first().map(String::as_str) == Some("--time") {
        time(args.get(1).and_then(|s| s.parse().ok()).unwrap_or(60));
        return;
    }
    let Some(out) = args.first() else {
        eprintln!("usage: picture_shots <out-dir> [scene-or-case-prefix …] | --time [frames]");
        std::process::exit(2);
    };
    let filters = &args[1..];
    let out = Path::new(out);
    std::fs::create_dir_all(out).expect("out dir");
    let (gl, h) = pocket_ui::headless_gl::context().unwrap_or_else(|e| panic!("no headless GL: {e}"));
    eprintln!("renderer: {}", h.renderer);
    let mut r = Renderer::new(gl).expect("renderer");
    for scene in scenes() {
        give(&mut r, &scene);
        let mut all = cases(scene.name);
        if scene.name == "gba" {
            all.push(("native", "sharp", "grid-colour"));
        }
        // Screen orientation: the picture held turned right, plain and with the scene's line effect.
        let turned_effect = if matches!(scene.name, "gba" | "gb" | "nds") { "grid" } else { "crt" };
        all.push(("native", "sharp", "none-right"));
        all.push(("native", "sharp", if turned_effect == "grid" { "grid-right" } else { "crt-right" }));
        for (scaling, sharp, effect) in all {
            let name = format!("{}-{scaling}-{sharp}-{effect}", scene.name);
            if !filters.is_empty() && !filters.iter().any(|f| name.starts_with(f.as_str())) {
                continue;
            }
            let s = match effect {
                "grid-colour" => settings(scaling, sharp, "grid", &[("lcd_colour", "on")]),
                e if e.ends_with("-right") => settings(scaling, sharp, e.trim_end_matches("-right"), &[("orientation", "right")]),
                _ => settings(scaling, sharp, effect, &[]),
            };
            let rgba = r.render_offscreen(VIEW.0, VIEW.1, scene.aspect, &s);
            write_png(&out.join(format!("{name}.png")), VIEW.0, VIEW.1, &rgba);
            println!("{name}");
        }
    }
}
