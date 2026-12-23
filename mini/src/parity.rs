//! Visual and feature parity helpers aligning pocket-ui mini with pocket-ui:
//! - grained walnut/oak wooden shelf board that adapts to every colour palette (0 bytes cached RAM),
//! - Firefly's evening wall behind the shelf: dusk over a far spruce ridge, a lake under the board and a few fireflies,
//!   painted from a formula for any part of the screen (0 bytes cached RAM),
//! - authentic Retro notched-corner pixel chrome (windows, keycaps, selection bars) vs smooth Barlow chrome,
//! - crisp pixel star icons and zero-allocation ROM region tags for game-card badges,
//! - deterministic Lived-in shelf layout powered by `pocket_ui::lived_in`,
//! - console colour/model/regional look selection with on-demand hardware preview sprites (0 bytes persistent RAM),
//! - shelf quick-filters (All / Favourites / Completed / Unplayed),
//! - CRT tube warm-up transition painter for home consoles (while handhelds launch directly with no TV flash).

use std::collections::BTreeMap;
use std::path::Path;

use pocket_ui::cabinet::FormFactor;
use pocket_ui::cabinet_art::Pic;
use pocket_ui::crt_on::{self, Screen as CrtScreen};
use pocket_ui::gfx::{mix, Canvas};
use pocket_ui::palette::Palette;
use pocket_ui::lived_in::{self, Pose};
use pocket_ui::region_pairs;
use pocket_ui::system_art::{self, GbaModel};

use crate::settings::{Colours, Settings};

/// Duration of the home-console CRT warm-up tail played after the insert scene's fade.
pub const CRT_TAIL_MS: u64 = 200;

// ---- Wooden shelf board ----------------------------------------------------------------------------------------

/// Palette-matched wood base colour: warm walnut on Cocoa, olive-stained walnut on Olive, dark mahogany on Famicom,
/// warm honey oak on Light, cherry on Firefly, and pocket-ui's own stains on the soft colours (`palette::ROSE.wood` and
/// on: rosewood, berry, sea-green, honey).
pub fn wood_base(colours: Colours) -> u32 {
    match colours {
        Colours::Cocoa => 0x6b452d,
        Colours::Olive => 0x454a2b,
        Colours::Famicom => 0x61272b,
        Colours::Light => 0xd2b68c,
        Colours::Rose => 0x7a4058,
        Colours::Berry => 0x6e2228,
        Colours::Lagoon => 0x1e5a52,
        Colours::Honey => 0x8a6420,
        Colours::Firefly => 0x884735,
    }
}

fn scale_channel(c: u32, mul_256: u32) -> u32 {
    ((c * mul_256 + 128) >> 8).min(255)
}

fn scale_rgb_256(rgb: u32, mul_256: u32) -> u32 {
    let r = scale_channel((rgb >> 16) & 0xff, mul_256);
    let g = scale_channel((rgb >> 8) & 0xff, mul_256);
    let b = scale_channel(rgb & 0xff, mul_256);
    (r << 16) | (g << 8) | b
}

/// Deterministic integer hash in 0..=255 for smooth procedural wood grain without heap allocations.
#[inline]
fn grain_hash(v: i32) -> u32 {
    let mut x = (v as u32).wrapping_mul(0x9e37_79b1);
    x ^= x >> 16;
    x = x.wrapping_mul(0x85eb_ca6b);
    x ^= x >> 13;
    x & 0xff
}

/// Paints a grained wooden shelf plank directly into `c` at `(x, y)` of size `w x h`: sunlit top bevel, subtle
/// horizontal wood grain streaks, and a darkened underside lip. Zero allocations, 0 bytes persistent RAM.
pub fn paint_wood_board(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, colours: Colours) {
    if w <= 0 || h <= 0 {
        return;
    }
    let base = wood_base(colours);
    let bevel = (h / 6).max(1).min(2);
    let lip = (h / 5).max(2).min(3);
    let cw = c.w;
    let ch = c.h;
    let x0 = x.max(0);
    let x1 = (x + w).min(cw);
    let y0 = y.max(0);
    let y1 = (y + h).min(ch);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let px = c.pixels_mut();
    for py in y0..y1 {
        let ly = py - y;
        let row_shade: u32 = if ly == 0 {
            332 // 1.30x sunlit top bevel
        } else if ly < bevel {
            292 // 1.14x upper highlight
        } else if ly >= h - 1 {
            154 // 0.60x bottom edge
        } else if ly >= h - lip {
            190 // 0.74x lower lip shade
        } else {
            256
        };
        let row_off = (py * cw) as usize;
        for px_x in x0..x1 {
            let lx = px_x - x;
            // Gentle horizontal cathedral wave + fine streak grain along the plank.
            let cell = lx >> 4;
            let frac = (lx & 15) as u32;
            let h0 = grain_hash(cell.wrapping_add(ly * 31));
            let h1 = grain_hash(cell.wrapping_add(1).wrapping_add(ly * 31));
            let smooth = (h0 * (16 - frac) + h1 * frac) >> 4;
            let fine = grain_hash((lx >> 2).wrapping_add(ly * 97));
            // Keep grain modulation subtle (~0.90x to ~1.10x) so the plank stays calm and warm.
            let wave = 232 + ((smooth * 3 + fine) >> 4);
            let mul = (row_shade * wave) >> 8;
            px[row_off + px_x as usize] = 0xff00_0000 | scale_rgb_256(base, mul);
        }
    }
}

// ---- Firefly's evening wall --------------------------------------------------------------------------------------

/// Where the wall's parts sit on a screen: its size, the board's top (the horizon: the ridge stands on it, the lake
/// lies under it), the layout's scale (750 x 560 is 1.0) and the Retro pixel (fireflies are whole pixels of it).
#[derive(Clone, Copy, Debug)]
pub struct Wall {
    pub w: i32,
    pub h: i32,
    pub board: i32,
    pub k: f32,
    pub u: i32,
}

impl Wall {
    fn s(&self, v: i32) -> i32 {
        (v as f32 * self.k).round() as i32
    }
}

/// The dusk light low over the ridge, the far ridge, the near spruce line, the lake and its faint shine.
pub const DUSK: u32 = 0x4a2a55;
const RIDGE_FAR: u32 = 0x22213f;
const RIDGE_NEAR: u32 = 0x142231;
const LAKE: u32 = 0x1b2440;
const SHINE: u32 = 0xc9e6dc;
/// A firefly's light: a warm gold glow round a pale yellow pixel.
pub const GLOW: u32 = 0xffbd3d;
pub const SPARK: u32 = 0xfff3a0;
/// How far up the dusk reaches above the board, and how strong it is at the horizon (of 255).
const DUSK_UP: i32 = 196;
const DUSK_MAX: u32 = 118;

/// The fireflies, in the 750 x 560 layout: across the screen, above the board by `up`; `big` ones show a small cross.
/// Most hover in the spines' row, so only the open part of a shelf shows them, and none reach the header's text.
const FIREFLIES: [(i32, i32, bool); 14] = [
    (62, 118, false),
    (128, 64, true),
    (196, 138, false),
    (252, 92, false),
    (318, 42, true),
    (372, 126, false),
    (430, 74, true),
    (482, 140, false),
    (526, 102, false),
    (574, 56, true),
    (618, 128, false),
    (664, 84, true),
    (700, 146, false),
    (724, 48, false),
];

/// The colour of the wall's row `y` without the ridge and the fireflies: the page up high, warming into dusk over the
/// last part above the board, the lake (darker towards the bottom) below it.
pub fn wall_row(g: &Wall, void: u32, y: i32) -> u32 {
    if y >= g.board {
        let depth = ((y - g.board) * 255 / (g.h - g.board).max(1)).clamp(0, 255) as u32;
        return mix(mix(void, LAKE, 200), void, depth * 3 / 5);
    }
    let up = g.s(DUSK_UP).max(1);
    let d = g.board - y;
    if d >= up {
        return void;
    }
    let t = ((up - d) * 255 / up) as u32;
    mix(void, DUSK, t * t / 255 * DUSK_MAX / 255)
}

/// Smooth value noise along the layout's x in 0..=255: a height per `cell` layout pixels, eased from one to the next
/// (integers only: the wall is painted on a Cortex-A7 without a fast sine).
fn swell(f: i32, cell: i32, salt: i32) -> i32 {
    let i = f.div_euclid(cell);
    let t = f.rem_euclid(cell) * 256 / cell;
    let e = (t * t * (768 - 2 * t)) >> 16;
    let (a, b) = (grain_hash(i * 31 + salt) as i32, grain_hash((i + 1) * 31 + salt) as i32);
    a + (((b - a) * e) >> 8)
}

/// The far ridge's and the near spruce line's heights above the board at column `x` (screen pixels).
fn ridges(g: &Wall, x: i32) -> (i32, i32) {
    let f = (x as f32 / g.k) as i32;
    let far = 12 + (swell(f, 64, 1) * 13 + swell(f, 23, 2) * 6) / 255;
    // The spruce line: a gentle swell, with a pointed top every 9 layout pixels.
    let cell = f.div_euclid(9);
    let dist = (2 * f.rem_euclid(9) - 8).abs();
    let tip = (2 + (grain_hash(cell * 7 + 3) % 6) as i32) * (8 - dist) / 8;
    let near = 4 + swell(f, 37, 3) * 3 / 255 + tip;
    (g.s(far).max(1), g.s(near).max(1))
}

/// Firefly's wall painted into the part `(x, y, w, h)` of the screen, the same pixels whatever part is asked for: the
/// screen's first paint and a later repaint of a few spines' columns fit together. Paint it before the shelf.
pub fn firefly_wall(c: &mut Canvas, (x, y, w, h): (i32, i32, i32, i32), g: &Wall, void: u32) {
    let (x0, y0) = (x.max(0), y.max(0));
    let (x1, y1) = ((x + w).min(c.w).min(g.w), (y + h).min(c.h).min(g.h));
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    for yy in y0..y1 {
        c.rect(x0, yy, x1 - x0, 1, wall_row(g, void, yy));
    }
    // The ridges stand on the board's top, in the rows just above it.
    if y0 < g.board && y1 > g.board - g.s(40) {
        for xx in x0..x1 {
            let (far, near) = ridges(g, xx);
            for (rise, col) in [(far, mix(RIDGE_FAR, void, 60)), (near, RIDGE_NEAR)] {
                let top = (g.board - rise).max(y0);
                let bottom = g.board.min(y1);
                if top < bottom {
                    c.rect(xx, top, 1, bottom - top, col);
                }
            }
        }
    }
    // The lake's faint shine: short pale strokes, one pixel high, on the right half of the water.
    let lake_top = g.board + g.s(14);
    for i in 0..4 {
        let sy = lake_top + g.s(4 + 5 * i);
        if sy < y0 || sy >= y1 {
            continue;
        }
        let sx = g.w / 2 + g.s(((grain_hash(i * 13 + 5) * 330) >> 8) as i32);
        let len = g.s(8 + (grain_hash(i * 29 + 1) % 14) as i32);
        let (a, b) = (sx.max(x0), (sx + len).min(x1));
        if a < b {
            c.blend_span(a, b, sy, SHINE, 46);
        }
    }
    for (fx, up, big) in FIREFLIES {
        let (cx, cy) = (g.s(fx), g.board - g.s(up));
        let r = g.s(if big { 9 } else { 7 }).max(4);
        if cx + r < x0 || cx - r >= x1 || cy + r < y0 || cy - r >= y1 {
            continue;
        }
        let (r2, base) = (r * r, if big { 86 } else { 64 });
        let inv = (1 << 16) / r2;
        // A soft round glow, strongest at the middle (quadratic fall-off), clipped to the asked part.
        for dy in -r..=r {
            let py = cy + dy;
            if py < y0 || py >= y1 {
                continue;
            }
            for dx in -r..=r {
                let px = cx + dx;
                if px < x0 || px >= x1 {
                    continue;
                }
                let f = ((r2 - dx * dx - dy * dy).max(0) * inv) >> 8;
                let a = (base * f * f) >> 16;
                if a > 0 {
                    c.blend(px, py, GLOW, a as u8);
                }
            }
        }
        // The firefly itself: one Retro pixel; a big one with a dimmer pixel on each side.
        let u = g.u.max(1);
        let (sx, sy) = (cx - u / 2, cy - u / 2);
        let dot = |c: &mut Canvas, px: i32, py: i32, col: u32| {
            let (a, b) = (px.max(x0), (px + u).min(x1));
            let (t, d) = (py.max(y0), (py + u).min(y1));
            if a < b && t < d {
                c.rect(a, t, b - a, d - t, col);
            }
        };
        dot(c, sx, sy, SPARK);
        if big {
            let dim = mix(SPARK, GLOW, 150);
            for (ox, oy) in [(-u, 0), (u, 0), (0, -u), (0, u)] {
                dot(c, sx + ox, sy + oy, dim);
            }
        }
    }
}

// ---- Retro pixel chrome vs smooth Barlow chrome ----------------------------------------------------------------

/// A rectangle with its four `u x u` corners cut off (chunky notched pixel-art window/bar/keycap).
pub fn notched(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, u: i32, color: u32) {
    let u = u.max(1);
    if w < 5 * u || h < 5 * u {
        c.rect(x, y, w, h, color);
        return;
    }
    c.rect(x + u, y, w - 2 * u, h, color);
    c.rect(x, y + u, u, h - 2 * u, color);
    c.rect(x + w - u, y + u, u, h - 2 * u, color);
}

/// The Retro window's rim: the page's letters sunk well into the window, clear against both the window and the page
/// (3:1, WCAG's non-text contrast) without the hard cream line of a plain outline.
pub fn frame_line(p: &Palette) -> u32 {
    mix(p.chalk, p.pill, 74)
}

#[allow(clippy::too_many_arguments)]
/// A framed UI panel in the palette's window colours: `chrome_window` with the window's fill, and in Retro the soft
/// rim of `frame_line` (Barlow keeps its band-coloured hairline).
pub fn chrome_panel(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, r: i32, u: i32, p: &Palette, retro: bool) {
    let border = if retro { frame_line(p) } else { p.band };
    chrome_window(c, x, y, w, h, r, u, p.pill, border, p.void, retro);
}

/// A framed UI panel (bottom hint bar, stickers sheet, console card): in Retro a chunky notched pixel window with a
/// soft drop shadow, a rim in `border`, light from the top left inside the rim, and on tall windows an inset rule
/// with faint scanlines (short bars such as the hint bar leave clear space around their keys); a smooth rounded frame
/// in Barlow.
#[allow(clippy::too_many_arguments)]
pub fn chrome_window(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, r: i32, u: i32, fill: u32, border: u32, void: u32, retro: bool) {
    if !retro {
        c.round_rect(x, y, w, h, r, fill);
        c.frame(x, y, w, h, u.max(1), border);
        return;
    }
    let u = u.max(2);
    let light = pocket_ui::palette::luminance(void) > 0.5;
    let shadow = if light { mix(void, border, 74) } else { mix(void, 0x000000, 164) };
    // Keep drop shadow inside the canvas's outer 1 px guard border.
    if x + u + w < c.w && y + u + h < c.h {
        notched(c, x + u, y + u, w, h, u, shadow);
    }
    notched(c, x, y, w, h, u, border);
    if w > 2 * u && h > 2 * u {
        notched(c, x + u, y + u, w - 2 * u, h - 2 * u, u, fill);
    }
    if w < 7 * u || h < 7 * u {
        return;
    }
    // Two tones on the rim, kept inside its outline: the side away from the light a step towards the window.
    let shade = mix(border, fill, if light { 48 } else { 64 });
    let (left, top) = if light { (x, y) } else { (x + w - u, y + h - u) };
    c.rect(x + u, top, w - 2 * u, u, shade);
    c.rect(left, y + u, u, h - 2 * u, shade);
    if h <= 24 * u {
        return;
    }
    let (t, i) = ((u / 2).max(1), 2 * u);
    c.frame(x + i, y + i, w - 2 * i, h - 2 * i, t, mix(fill, border, 72));
    // The stripes stay on the window's side of the text contrast: darker on a dark window, lighter on paper.
    let scan = mix(fill, if light { 0xffffff } else { 0x000000 }, 14);
    let mut yy = y + i + t + u;
    while yy + t <= y + h - i - t {
        c.rect(x + i + t, yy, w - 2 * (i + t), t, scan);
        yy += 2 * u;
    }
}

/// Light along the top and left of a notched face, a deeper lip along the right and the bottom; `t` is the light's
/// thickness (a key takes the thinner one, so its letter keeps the full face colour).
#[allow(clippy::too_many_arguments)]
fn raised(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, u: i32, color: u32, t: i32, light: u32, shade: u32) {
    notched(c, x, y, w, h, u, color);
    if w < 5 * u || h < 5 * u {
        return;
    }
    let (hi, lo) = (mix(color, 0xffffff, light), mix(color, 0x000000, shade));
    c.rect(x + u, y, w - 2 * u, t, hi);
    c.rect(x, y + u, t, h - 2 * u, hi);
    c.rect(x + w - u, y + u, u, h - 2 * u, lo);
    c.rect(x + u, y + h - u, w - 2 * u, u, lo);
}

/// A button hint keycap: a notched raised block in Retro, smooth pill in Barlow.
#[allow(clippy::too_many_arguments)]
pub fn chrome_keycap(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, r: i32, u: i32, bg: u32, retro: bool) {
    if !retro {
        c.round_rect(x, y, w, h, r, bg);
        return;
    }
    let u = u.max(2);
    raised(c, x, y, w, h, u, bg, (u / 2).max(1), 48, 90);
}

/// A crisp pixel triangle cursor pointing right, centred vertically at `mid`.
pub fn pixel_cursor(c: &mut Canvas, x: i32, mid: i32, u: i32, color: u32) {
    let u = u.max(2);
    for k in 0..3 {
        let half = 2 - k;
        c.rect(x + k * u, mid - u / 2 - half * u, u, (2 * half + 1) * u, color);
    }
}

/// A selected list/menu row highlight: notched raised bar lit from the top left (plus optional pixel triangle
/// cursor) in Retro, smooth rounded bar in Barlow.
#[allow(clippy::too_many_arguments)]
pub fn chrome_select(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, r: i32, u: i32, bg: u32, ink: u32, retro: bool, cursor: bool) {
    if !retro {
        c.round_rect(x, y, w, h, r, bg);
        return;
    }
    let u = u.max(2);
    raised(c, x, y, w, h, u, bg, u, 78, 62);
    if cursor && h >= 7 * u && w >= 12 * u {
        pixel_cursor(c, x + 2 * u, y + h / 2, u, ink);
    }
}

/// Selection bar under the chosen spine on Home and Shelf.
pub fn shelf_marker(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, color: u32, retro: bool) {
    if w <= 0 || h <= 0 {
        return;
    }
    if retro {
        let u = (h / 2).max(1);
        c.rect(x, y, w, h, color);
        if w > 2 * u && h >= 3 {
            c.rect(x + u, y, w - 2 * u, 1, mix(color, 0xffffff, 80));
        }
    } else {
        c.round_rect(x, y, w, h, (h / 2).max(1), color);
    }
}

/// Horizontal scroll arrow drawn in the left (`dir < 0`) or right (`dir > 0`) margin of a scrollable Home shelf
/// when more books lie off-screen in that direction. Crisp pixel triangle in Retro, smooth 1 px-stepped triangle in
/// Barlow; width is always `4 * u.max(2)`.
pub fn shelf_scroll_arrow(c: &mut Canvas, x0: i32, mid: i32, u: i32, dir: i32, color: u32, retro: bool) {
    let u = u.max(2);
    if retro {
        let steps = 4;
        for k in 0..steps {
            let half = if dir > 0 { steps - 1 - k } else { k };
            c.rect(x0 + k * u, mid - u / 2 - half * u, u, (2 * half + 1) * u, color);
        }
    } else {
        let steps = 4 * u;
        for k in 0..steps {
            let half = if dir > 0 { steps - 1 - k } else { k };
            c.rect(x0 + k, mid - half, 1, 2 * half + 1, color);
        }
    }
}

/// Draws a crisp, symmetric 5-point pixel star centred at `(cx, cy)` with outer radius `r` (works cleanly from r=4..12).
pub fn draw_star(c: &mut Canvas, cx: i32, cy: i32, r: i32, color: u32) {
    let r = r.max(4);
    // Scanline polygon fill of a classic upright 5-point star (outer radius `r`, inner radius `0.42 * r`).
    let inner = r as f32 * 0.42;
    let outer = r as f32;
    let mut vx = [0.0f32; 10];
    let mut vy = [0.0f32; 10];
    for i in 0..10 {
        let ang = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
        let rad = if i % 2 == 0 { outer } else { inner };
        vx[i] = cx as f32 + rad * ang.cos();
        vy[i] = cy as f32 + rad * ang.sin();
    }
    let y0 = (cy - r).max(0);
    let y1 = (cy + r).min(c.h - 1);
    let mut xs = [0.0f32; 10];
    for y in y0..=y1 {
        let fy = y as f32 + 0.5;
        let mut n = 0usize;
        for i in 0..10 {
            let j = (i + 1) % 10;
            let (ay, by) = (vy[i], vy[j]);
            if (ay <= fy && by > fy) || (by <= fy && ay > fy) {
                let t = (fy - ay) / (by - ay);
                xs[n] = vx[i] + t * (vx[j] - vx[i]);
                n += 1;
            }
        }
        xs[..n].sort_by(|a, b| a.total_cmp(b));
        let mut k = 0;
        while k + 1 < n {
            let x0 = xs[k].round() as i32;
            let x1 = xs[k + 1].round() as i32;
            if x1 >= x0 {
                c.rect(x0, y, (x1 - x0 + 1).max(1), 1, color);
            }
            k += 2;
        }
    }
}

/// Extracts a short region badge (`"USA"`, `"EUR"`, `"JPN"`, `"WORLD"`, `"USA/EUR"`, etc.) from standard No-Intro /
/// Redump / GoodTools ROM filename parenthetical tags. Zero heap allocations, zero disk I/O.
pub fn rom_region(rom: &Path) -> Option<&'static str> {
    let stem = rom.file_stem()?.to_str()?;
    let mut rest = stem;
    while let Some(open) = rest.find('(') {
        rest = &rest[open + 1..];
        let Some(close) = rest.find(')') else { break };
        let tag = rest[..close].trim();
        rest = &rest[close + 1..];
        let lower = tag.to_ascii_lowercase();
        let has_usa = lower.contains("usa") || lower == "u" || lower == "us";
        let has_eur = lower.contains("europe") || lower == "e" || lower == "eu";
        let has_jpn = lower.contains("japan") || lower == "j" || lower == "jp";
        if has_usa && has_eur {
            return Some("USA/EUR");
        }
        if has_usa {
            return Some("USA");
        }
        if has_eur {
            return Some("EUR");
        }
        if has_jpn {
            return Some("JPN");
        }
        if lower == "world" || lower == "w" {
            return Some("WORLD");
        }
        if lower == "ue" {
            return Some("USA/EUR");
        }
        if lower.contains("germany") || lower == "de" || lower == "g" {
            return Some("DEU");
        }
        if lower.contains("france") || lower == "fr" || lower == "f" {
            return Some("FRA");
        }
        if lower.contains("spain") || lower == "es" {
            return Some("ESP");
        }
        if lower.contains("italy") || lower == "it" {
            return Some("ITA");
        }
    }
    None
}

// ---- Lived-in shelf layout -------------------------------------------------------------------------------------

/// Per-item organic shelf placement derived deterministically from `pocket_ui::lived_in::plan_sized`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LivedPose {
    /// Whole degrees of tilt (-9..=9), 0 for upright.
    pub lean_deg: i8,
    /// Extra breathing gap before this spine (in design pixels, scaled via `App::s`).
    pub extra_gap: i32,
    /// Slightly recessed into the shelf (slightly dimmer and pushed up 2 design px).
    pub back: bool,
    /// Pulled slightly forward toward the front edge of the board (down 2 design px).
    pub forward: bool,
}

/// Computes the deterministic Lived-in poses for a shelf row of `paths`. Short rows (< 6 games) stay straight, matching
/// big pocket-ui (`lived_in::plan_sized`). Uses `stacks_ok = false` so every spine stays cleanly selectable on a
/// single-row handheld shelf.
pub fn lived_plan(paths: &[&Path]) -> Vec<LivedPose> {
    if paths.len() < 6 {
        return vec![LivedPose::default(); paths.len()];
    }
    let seeds: Vec<u64> = paths.iter().map(|p| {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        lived_in::seed(name)
    }).collect();
    let fixed = vec![false; seeds.len()];
    let plans = lived_in::plan_sized(&seeds, &fixed, &[], false);
    plans
        .into_iter()
        .map(|pl| {
            let lean_deg = match pl.pose {
                Pose::Lean(d) => d.round().clamp(-9.0, 9.0) as i8,
                _ => 0,
            };
            LivedPose {
                lean_deg,
                // Scale pocket-ui's 4/8/20 template-px gaps into gentle 2/4/8 design-px gaps on the compact shelf.
                extra_gap: match pl.extra {
                    0 => 0,
                    1..=4 => 2,
                    5..=8 => 4,
                    _ => 8,
                },
                back: pl.back,
                forward: pl.forward,
            }
        })
        .collect()
}

/// Packs a spine lean angle (`-9..=9`) into an extra cache key salt so leaned spines reuse `Art::spines`'s existing
/// byte budget with 0 extra memory budget.
pub fn lean_key_bits(lean_deg: i8) -> u32 {
    ((lean_deg as i32 + 16) as u32 & 0x3f) << 16
}

// ---- Shelf quick-filter ----------------------------------------------------------------------------------------

/// Quick-filter for browsing a system shelf (cycled via Up/Down on `Screen::Shelf`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShelfFilter {
    #[default]
    All,
    Favourites,
    Completed,
    Unplayed,
}

impl ShelfFilter {
    pub const ALL: [ShelfFilter; 4] = [ShelfFilter::All, ShelfFilter::Favourites, ShelfFilter::Completed, ShelfFilter::Unplayed];

    pub fn step(self, dir: i32) -> Self {
        let i = Self::ALL.iter().position(|f| *f == self).unwrap_or(0) as i32;
        Self::ALL[(i + dir).rem_euclid(Self::ALL.len() as i32) as usize]
    }

    pub fn label(self) -> &'static str {
        match self {
            ShelfFilter::All => "All",
            ShelfFilter::Favourites => "Favourites",
            ShelfFilter::Completed => "Completed",
            ShelfFilter::Unplayed => "Unplayed",
        }
    }

    pub fn empty_hint(self) -> &'static str {
        match self {
            ShelfFilter::All => "",
            ShelfFilter::Favourites => "No favourite games on this shelf yet",
            ShelfFilter::Completed => "No completed games on this shelf yet",
            ShelfFilter::Unplayed => "Every game on this shelf has been played",
        }
    }
}

// ---- Console looks, colours, regional names & on-demand preview -----------------------------------------------

/// Compact static hardware facts (maker, release year, media) for the Miyoo Mini's supported systems: 0 bytes heap,
/// never parses `consoles.json` into a persistent `OnceLock`.
pub fn console_facts(system: &str) -> Option<(&'static str, &'static str, &'static str)> {
    Some(match system {
        "gb" => ("Nintendo", "1989", "Cartridge"),
        "gbc" => ("Nintendo", "1998", "Cartridge"),
        "gba" => ("Nintendo", "2001", "Cartridge"),
        "nes" => ("Nintendo", "1983", "Cartridge"),
        "snes" => ("Nintendo", "1990", "Cartridge"),
        "megadrive" => ("Sega", "1988", "Cartridge"),
        "mastersystem" => ("Sega", "1985", "Cartridge"),
        "gamegear" => ("Sega", "1990", "Cartridge"),
        "segacd" => ("Sega", "1991", "CD-ROM"),
        "pcengine" => ("NEC / Hudson", "1987", "HuCard"),
        "ngp" | "ngpc" => ("SNK", "1998", "Cartridge"),
        "wonderswan" => ("Bandai", "1999", "Cartridge"),
        "atari2600" => ("Atari", "1977", "Cartridge"),
        "atarilynx" => ("Atari", "1989", "Cartridge"),
        "virtualboy" => ("Nintendo", "1995", "Cartridge"),
        "pokemini" => ("Nintendo", "2001", "Cartridge"),
        "psx" => ("Sony", "1994", "CD-ROM"),
        "pico8" => ("Lexaloffle", "2015", "Fantasy console"),
        "arcade" => ("Various", "1978+", "Arcade board"),
        "neogeo" => ("SNK", "1990", "Cartridge"),
        _ => return None,
    })
}

/// Applies the player's persisted GBA model, console shell colours, and regional console names to `pocket_ui`'s
/// shared statics (`system_art` and `region_pairs`).
pub fn apply_console_looks(settings: &Settings) {
    system_art::set_gba_model(if settings.gba_sp { GbaModel::Sp } else { GbaModel::Advance });
    system_art::set_colours_chosen(&settings.console_colours);
    region_pairs::set_chosen(&settings.console_names);
}

/// Whether `system` has switchable hardware colours, models, or regional looks.
pub fn has_console_variants(system: &str) -> bool {
    matches!(system, "gba" | "gbc" | "snes" | "megadrive" | "nes" | "pcengine")
}

/// Human-readable label for the currently selected look/colour/regional variant of `system`.
pub fn console_look_label(settings: &Settings, system: &str) -> String {
    match system {
        "gba" => {
            let stop = gba_stops()[gba_stop(settings)];
            match stop {
                (false, None) => "Advance · Original".into(),
                (false, Some(c)) => format!("Advance · {}", colour_label(c)),
                (true, None) => "GBA SP".into(),
                (true, Some(c)) => format!("GBA SP · {}", colour_label(c)),
            }
        }
        "gbc" => match settings.console_colours.get("gbc").map(String::as_str) {
            Some(c @ ("dandelion" | "teal")) => colour_label(c).into(),
            _ => "Original".into(),
        },
        "snes" => match settings.console_names.get("snes").map(String::as_str) {
            Some("snes-us") => "SNES (US console)".into(),
            Some("sfc") => "Super Famicom".into(),
            _ => "SNES".into(),
        },
        "megadrive" => match settings.console_names.get("megadrive").map(String::as_str) {
            Some("genesis") => "Genesis".into(),
            _ => "Mega Drive".into(),
        },
        "nes" => match settings.console_names.get("nes").map(String::as_str) {
            Some("famicom") => "Famicom".into(),
            _ => "NES".into(),
        },
        "pcengine" => match settings.console_names.get("pcengine").map(String::as_str) {
            Some("tg16") => "TurboGrafx-16".into(),
            _ => "PC Engine".into(),
        },
        _ => "Original".into(),
    }
}

/// Cycles the hardware colour, model, or regional look of `system` by `dir` (+1 or -1) and applies it immediately.
/// Returns `true` when `system` has variants and changed.
pub fn step_console_look(settings: &mut Settings, system: &str, dir: i32) -> bool {
    let step_idx = |cur: usize, len: usize| (cur as i32 + dir).rem_euclid(len as i32) as usize;
    match system {
        "gba" => {
            // Advance: Original, Milky Blue, Pink, Arctic White; then the SP: Original, Flame Red, Cobalt Blue. One list
            // for the label, the stepping and the saved values (`gba_stops`).
            let stops = gba_stops();
            let (sp, colour) = stops[step_idx(gba_stop(settings), stops.len())];
            settings.gba_sp = sp;
            settings.console_colours.remove("gba");
            settings.console_colours.remove("gba-sp");
            if let Some(c) = colour {
                settings.console_colours.insert(if sp { "gba-sp" } else { "gba" }.into(), c.into());
            }
        }
        "gbc" => {
            const STOPS: [Option<&str>; 3] = [None, Some("dandelion"), Some("teal")];
            let cur = STOPS.iter().position(|c| *c == settings.console_colours.get("gbc").map(String::as_str)).unwrap_or(0);
            match STOPS[step_idx(cur, STOPS.len())] {
                Some(c) => {
                    settings.console_colours.insert("gbc".into(), c.into());
                }
                None => {
                    settings.console_colours.remove("gbc");
                }
            }
        }
        "snes" => {
            let cur = match settings.console_names.get("snes").map(String::as_str) {
                Some("snes-us") => 1,
                Some("sfc") => 2,
                _ => 0,
            };
            let next = match step_idx(cur, 3) {
                1 => "snes-us",
                2 => "sfc",
                _ => "snes",
            };
            settings.console_names.insert("snes".into(), next.into());
        }
        "megadrive" => {
            let cur = usize::from(settings.console_names.get("megadrive").map(String::as_str) == Some("genesis"));
            let next = if step_idx(cur, 2) == 1 { "genesis" } else { "megadrive" };
            settings.console_names.insert("megadrive".into(), next.into());
        }
        "nes" => {
            let cur = usize::from(settings.console_names.get("nes").map(String::as_str) == Some("famicom"));
            let next = if step_idx(cur, 2) == 1 { "famicom" } else { "nes" };
            settings.console_names.insert("nes".into(), next.into());
        }
        "pcengine" => {
            let cur = usize::from(settings.console_names.get("pcengine").map(String::as_str) == Some("tg16"));
            let next = if step_idx(cur, 2) == 1 { "tg16" } else { "pcengine" };
            settings.console_names.insert("pcengine".into(), next.into());
        }
        _ => return false,
    }
    apply_console_looks(settings);
    true
}

/// The GBA's stops on the console page, in order: (the SP model, the colour id; None the original).
pub fn gba_stops() -> [(bool, Option<&'static str>); 7] {
    [(false, None), (false, Some("milky")), (false, Some("pink")), (false, Some("arctic")), (true, None), (true, Some("flame")), (true, Some("cobalt"))]
}

/// Where the saved GBA look stands in [`gba_stops`] (an unknown colour: that model's original).
fn gba_stop(settings: &Settings) -> usize {
    let key = if settings.gba_sp { "gba-sp" } else { "gba" };
    let colour = settings.console_colours.get(key).map(String::as_str);
    gba_stops().iter().position(|(sp, c)| *sp == settings.gba_sp && *c == colour).unwrap_or(if settings.gba_sp { 4 } else { 0 })
}

/// A colour id's name as the console page shows it.
fn colour_label(id: &str) -> &'static str {
    match id {
        "milky" => "Milky Blue",
        "pink" => "Pink",
        "arctic" => "Arctic White",
        "flame" => "Flame Red",
        "cobalt" => "Cobalt Blue",
        "dandelion" => "Dandelion",
        "teal" => "Teal",
        _ => "Original",
    }
}

/// Summary count of customised console looks for the Settings row value.
pub fn customised_looks_count(settings: &Settings) -> usize {
    let mut n = usize::from(settings.gba_sp) + settings.console_colours.len();
    for (k, v) in &settings.console_names {
        let is_default = matches!((k.as_str(), v.as_str()), ("snes", "snes") | ("megadrive", "megadrive") | ("nes", "nes") | ("pcengine", "pcengine"));
        if !is_default {
            n += 1;
        }
    }
    n
}

/// Regional display name for `system` (honouring `region_pairs`, falling back to `library::full_name`).
pub fn system_full_name(system: &str) -> String {
    if let Some(name) = region_pairs::current(system) {
        return name.long.to_string();
    }
    crate::library::full_name(system)
}

/// Regional short spine name for `system` on Home's books.
pub fn system_spine_name(system: &str, fullname: &str) -> String {
    if let Some(name) = region_pairs::current(system) {
        return name.short.to_string();
    }
    pocket_ui::system_names::spine_name(system, fullname)
}

/// The console's picture as the big pocket-ui 0.11 draws it on its shelves and consoles: the unified pixel art of
/// `assets/systems` (`system_art::png`), in the colour the player chose (`system_art::colour`, its own picture), as the
/// regional console when the system goes by that name (`regional_png`: the US SNES, the Famicom, the TurboGrafx-16).
/// The PNG's bytes, decoded by the caller.
pub fn console_png(system: &str) -> Option<&'static [u8]> {
    if let Some(c) = system_art::colour(system) {
        return Some(c.art_png());
    }
    regional_png(system).or_else(|| system_art::png(system))
}

/// The regional console's picture for a system shown under its other name (Settings > Console looks).
pub fn regional_png(system: &str) -> Option<&'static [u8]> {
    match (system_art::picture_id(system), region_pairs::current(system).map(|n| n.id)) {
        ("snes", Some("snes-us")) => Some(include_bytes!("../../assets/systems/snes-us.png")),
        ("nes", Some("famicom")) => Some(include_bytes!("../../assets/systems/famicom.png")),
        ("pcengine", Some("tg16")) => Some(include_bytes!("../../assets/systems/tg16.png")),
        _ => None,
    }
}

/// On-demand console hardware preview decoded directly from embedded PNG bytes without populating `system_art::get`'s
/// `OnceLock` cache. Dropping the returned `Pic` frees 100% of its pixels (0 bytes persistent RAM on the shelf).
/// The shelf's pixel-art picture ([`console_png`]), never the insert scene's photo-cut rig layers: Home and the
/// console page show one drawing for every console, as the big pocket-ui's shelf does.
pub fn console_preview(system: &str, max_w: i32, max_h: i32) -> Option<Pic> {
    let mut sprite = system_art::decode(console_png(system)?)?;
    if system_art::picture_id(system) == "gba" {
        // A detached one-pixel column on the silhouette becomes a bright
        // streak when enlarged. Keep vertical details attached to the shell.
        let w = sprite.w as usize;
        for x in 1..w - 1 {
            let mut start = x;
            while start < sprite.px.len() {
                if sprite.px[start] == 0 { start += w; continue; }
                let mut end = start;
                let mut attached = false;
                while end < sprite.px.len() && sprite.px[end] != 0 {
                    attached |= sprite.px[end - 1] != 0 || sprite.px[end + 1] != 0;
                    end += w;
                }
                if !attached {
                    for i in (start..end).step_by(w) { sprite.px[i] = 0; }
                }
                start = end;
            }
        }
    }
    let fitted = sprite.fitted(max_w, max_h);
    if fitted.w == 0 || fitted.h == 0 {
        return None;
    }
    Some(Pic::of(fitted.w as i32, fitted.h as i32, fitted.px))
}

/// Builds a clean `BTreeMap` of persisted console colours containing only known keys.
pub fn valid_console_colours(raw: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    raw.iter()
        .filter(|(k, v)| matches!((k.as_str(), v.as_str()), ("gba", "milky" | "pink" | "arctic") | ("gba-sp", "flame" | "cobalt") | ("gbc", "dandelion" | "teal")))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

// ---- Home-console CRT warm-up tail -----------------------------------------------------------------------------

/// Whether `system` uses an old-TV CRT warm-up transition at the end of its insert scene (home consoles and arcade
/// only; handhelds switch on their own display during the insert scene and fade directly with zero TV flash).
pub fn has_crt_tail(system: &str) -> bool {
    pocket_ui::eject::Screen::of(FormFactor::of(system)) == pocket_ui::eject::Screen::Tv
}

/// Alpha-blends a solid colour rectangle `(rx, ry, rw, rh)` onto `c` (`alpha` in 0..=256).
fn blend_rect(c: &mut Canvas, rx: i32, ry: i32, rw: i32, rh: i32, rgb: u32, alpha: u32) {
    if alpha == 0 || rw <= 0 || rh <= 0 {
        return;
    }
    let x0 = rx.max(0);
    let y0 = ry.max(0);
    let x1 = (rx + rw).min(c.w);
    let y1 = (ry + rh).min(c.h);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    if alpha >= 256 {
        c.rect(x0, y0, x1 - x0, y1 - y0, rgb);
        return;
    }
    let cw = c.w as usize;
    let px = c.pixels_mut();
    let sr = (rgb >> 16) & 0xff;
    let sg = (rgb >> 8) & 0xff;
    let sb = rgb & 0xff;
    let inv = 256 - alpha;
    for y in y0..y1 {
        let row = &mut px[y as usize * cw + x0 as usize..y as usize * cw + x1 as usize];
        for dst in row {
            let d = *dst;
            let r = (((d >> 16) & 0xff) * inv + sr * alpha) >> 8;
            let g = (((d >> 8) & 0xff) * inv + sg * alpha) >> 8;
            let b = ((d & 0xff) * inv + sb * alpha) >> 8;
            *dst = 0xff00_0000 | (r << 16) | (g << 8) | b;
        }
    }
}

/// Paints the home-console CRT power-on flash over black for `since` in `0..CRT_TAIL_MS`:
/// bright phosphor dot -> horizontal scan beam -> brief vertical CRT tube opening into AV-blue glow -> clean black
/// ready for the emulator. Pure rectangle fills, 0 bytes persistent RAM.
pub fn paint_crt_tail(c: &mut Canvas, since: std::time::Duration) {
    c.clear(0);
    let total = std::time::Duration::from_millis(CRT_TAIL_MS);
    if since >= total {
        return;
    }
    // Map our compact 200 ms tail onto `crt_on::DURATION` (460 ms), keeping the iconic dot -> line -> open -> settle arc.
    let frac = since.as_secs_f32() / total.as_secs_f32();
    let crt_t = crt_on::DURATION.mul_f32(frac.clamp(0.0, 0.999));
    let quads = crt_on::plan_for(CrtScreen::Tv, crt_t, (0.0, 0.0, c.w as f32, c.h as f32));
    // Fade the last 25% smoothly to black so the handover into RetroArch is seamless with no hard cut.
    let tail_fade = if frac > 0.72 { 1.0 - ((frac - 0.72) / 0.28).clamp(0.0, 1.0) } else { 1.0 };
    for q in quads {
        let rgb = q.rgb();
        if rgb == 0 {
            continue;
        }
        let a = ((q.alpha * tail_fade).clamp(0.0, 1.0) * 256.0) as u32;
        let (x, y, w, h) = (q.rect.0.round() as i32, q.rect.1.round() as i32, q.rect.2.round() as i32, q.rect.3.round() as i32);
        blend_rect(c, x, y, w.max(1), h.max(1), rgb, a);
    }
}
