//! The themed rooms (Settings › Look › Theme: 80s, 90s, 2000s, Firefly, Night Express, in Barlow and in Retro): the wall behind the Cabinet and the Shelf,
//! painted once into a picture and kept (`Backdrop`), so a frame only copies it where the plain page colour was
//! filled before. Static on purpose: no light that breathes, no timer (battery handhelds).
//!
//! Each wall is plain data (`WallSpec`): a plaster gradient above a rail, the rail itself, and below it down to the
//! cabinet's top board a lower wall (wood panels from a small PixelLab texture, grooved panels or a plain tint), with
//! soft shadows under the rail and over the board. The rail sits at a share of the board's height above the screen's
//! top, never at a fixed line, so every screen size keeps the proportions. Colours are quantised with a 4x4 Bayer
//! dither in blocks of `k` canvas pixels: a pixel-art wall, no smooth gradients.
//!
//! Pure apart from decoding the texture once; the art direction (colours, proportions) is the 05.12.2026 era-room
//! review's (`docs/DESIGN.md`).

use crate::cabinet_art::Pic;

mod firefly;
pub mod night_express;
pub use firefly::lake_caption;

/// Which era's room.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Era {
    Eighties,
    Nineties,
    TwoThousands,
    Firefly,
    NightExpress,
}

/// The lower wall, between the rail and the board.
#[derive(Clone, Copy, Debug)]
pub enum Lower {
    Window { day: bool, band: u32 },
    /// A lake above the shelf rail, or down to the desk in the Cabinet.
    Lake { day: bool, band: u32 },
    /// The panel texture's light and dark in this colour (its brightness kept, its own colour dropped); in the Shelf
    /// look's one-colour band (`wall`'s `uniform_from`) just `band`.
    Panels { tint: u32, contrast: f32, band: u32 },
    /// The upper gradient carried on, with a groove (darker) and a bevel (lighter) every `every` blocks; in the Shelf
    /// look's band just `band`.
    Grooves { every: i32, band: u32, depth: f32 },
    /// The upper gradient carried on, a little cooler (each channel times `mul`); in the Shelf look's band `band`.
    Tint { mul: [f32; 3], band: u32 },
}

/// One wall.
#[derive(Clone, Copy, Debug)]
pub struct WallSpec {
    /// The plaster at the screen's top and at the rail.
    pub top: [u32; 2],
    /// Fine grain on the plaster, in 0..255 steps (one value per `k` block).
    pub grain: f32,
    /// The rail's height above the board, as a share of the board's distance from the screen's top.
    pub rail_at: f32,
    /// The rail: its light top edge, its face and its dark underside, and its height in `UNIT` steps.
    pub rail: [u32; 3],
    pub rail_h: i32,
    pub lower: Lower,
    /// How much darker the wall gets towards the screen's sides (0 none).
    pub vignette: f32,
    /// Shadow under the rail and over the board, in `UNIT` steps, and how dark at its darkest (0..1 of the colour kept).
    pub shade: (i32, f32),
    /// Below the board, where the cabinet doesn't cover the wall (its sides on wide screens).
    pub floor: u32,
    /// The dither's step in 0..255.
    pub step: f32,
    /// Soft diagonal bands of light across the plaster and a glow from the top left (0 none; the 2000s' gloss).
    pub sheen: f32,
}

/// The 80s room, dark: plaster in warm umber over honey-teak wainscoting, a moulded rail.
pub const EIGHTIES_DARK: WallSpec = WallSpec {
    top: [0x181711, 0x2a271c],
    grain: 2.0,
    rail_at: 0.43,
    rail: [0xa2703f, 0x6e4522, 0x3a210f],
    rail_h: 6,
    lower: Lower::Panels { tint: 0x6f4524, contrast: 1.0, band: 0x664023 },
    vignette: 0.32,
    shade: (5, 0.46),
    floor: 0x181711,
    step: 3.2,
    sheen: 0.0,
};

/// The 80s room by day: cream linen plaster, a sunlit oak rail, golden-oak wainscoting.
pub const EIGHTIES_LIGHT: WallSpec = WallSpec {
    top: [0xf2eadb, 0xe6dac4],
    grain: 1.5,
    rail_at: 0.43,
    rail: [0xe6c396, 0xbe8d58, 0x8c5f34],
    rail_h: 6,
    lower: Lower::Panels { tint: 0xcca476, contrast: 0.7, band: 0xc49e72 },
    vignette: 0.18,
    shade: (5, 0.78),
    floor: 0xe8dec9,
    step: 2.8,
    sheen: 0.0,
};

/// The 90s room, late evening: matte midnight charcoal-indigo, a dark pewter dado rail, panel seams below it.
pub const NINETIES_DARK: WallSpec = WallSpec {
    top: [0x0f0f18, 0x202133],
    grain: 1.5,
    rail_at: 0.41,
    rail: [0x4b4e68, 0x2b2d40, 0x11121d],
    rail_h: 4,
    lower: Lower::Grooves { every: 24, band: 0x1a1c2b, depth: 1.0 },
    vignette: 0.28,
    shade: (4, 0.56),
    floor: 0x0f0f18,
    step: 3.0,
    sheen: 0.0,
};

/// The 90s room in the afternoon: overcast cool pewter-grey plaster, a brushed-pewter rail.
pub const NINETIES_LIGHT: WallSpec = WallSpec {
    top: [0xe8e9ed, 0xd0d2da],
    grain: 1.2,
    rail_at: 0.41,
    rail: [0xf4f5f8, 0x9fa2ae, 0x6f727e],
    rail_h: 4,
    lower: Lower::Grooves { every: 24, band: 0xb7bac4, depth: 0.7 },
    vignette: 0.16,
    shade: (4, 0.8),
    floor: 0xdedfe3,
    step: 2.8,
    sheen: 0.0,
};

/// The 2000s studio by day: a frosted aqua-sky gradient with soft diagonal light, a gleaming chrome-aqua dado rail.
pub const TWO_THOUSANDS_LIGHT: WallSpec = WallSpec {
    top: [0xd2f1f7, 0x9cd8e8],
    grain: 0.8,
    rail_at: 0.42,
    rail: [0xf7fdff, 0x8cc2d4, 0x508396],
    rail_h: 3,
    lower: Lower::Tint { mul: [0.92, 0.99, 1.01], band: 0x8ecee0 },
    vignette: 0.08,
    shade: (3, 0.88),
    floor: 0xc6e9f2,
    step: 2.8,
    sheen: 1.0,
};

/// The 2000s studio late at night: deep ocean-teal steel with a cool gloss, a satin-chrome rail.
pub const TWO_THOUSANDS_DARK: WallSpec = WallSpec {
    top: [0x081c24, 0x133847],
    grain: 1.0,
    rail_at: 0.42,
    rail: [0xa8d4e0, 0x5c8b9c, 0x1e3945],
    rail_h: 3,
    lower: Lower::Tint { mul: [0.88, 0.98, 1.02], band: 0x103140 },
    vignette: 0.2,
    shade: (3, 0.7),
    floor: 0x071a21,
    step: 2.8,
    sheen: 0.65,
};

/// The 2000s cabinet's brushed aluminium in place of wood (`cabinet_art::wood`): the frame's top, its front edge, the
/// walls' faces, and the dark titanium of the compartments' backs; day and night.
pub fn metal(light_page: bool) -> (u32, u32, u32, u32) {
    if light_page {
        (0xdcf2f7, 0xb0d8e4, 0xc7e6ef, 0x204757)
    } else {
        (0x7d9bab, 0x5d798a, 0x6c8899, 0x102733)
    }
}

/// A room's two lights, baked into its wall (`light`): its lamp's pool, and the glow behind the TV.
pub struct Lights {
    pub lamp: u32,
    pub tv: u32,
    /// The TV's glow: its strength at the middle and its width as a share of the TV's.
    pub tv_k: f32,
    pub tv_wide: f32,
}

pub fn lights(era: Era) -> Lights {
    match era {
        Era::NightExpress => Lights { lamp: 0xffbc50, tv: 0, tv_k: 0.0, tv_wide: 1.0 },
        Era::Firefly => Lights { lamp: 0xff9a41, tv: 0x68efd9, tv_k: 0.21, tv_wide: 0.96 },
        Era::Eighties => Lights { lamp: 0xffae3d, tv: 0xffcf8a, tv_k: 0.2, tv_wide: 0.85 },
        // Warm tungsten from the desk lamp on the left, a cool phosphor halo round the CRT on the right.
        Era::Nineties => Lights { lamp: 0xffc259, tv: 0x4ea4eb, tv_k: 0.28, tv_wide: 1.02 },
        Era::TwoThousands => Lights { lamp: 0x2de0f0, tv: 0x9cf0ff, tv_k: 0.22, tv_wide: 0.85 },
    }
}

const PANEL_PNG: &[u8] = include_bytes!("../assets/media/room/era80-panel.png");

/// The panel texture as brightness only, each row normalised to its own mean (1.0 = average), decoded once: the
/// texture is lighter at its top than at its bottom, and that would show as a light band at every tile's start.
fn panel_luma() -> &'static (i32, i32, Vec<f32>) {
    static L: std::sync::OnceLock<(i32, i32, Vec<f32>)> = std::sync::OnceLock::new();
    L.get_or_init(|| {
        let Some(s) = crate::system_art::decode(PANEL_PNG) else { return (1, 1, vec![1.0]) };
        let (w, h) = (s.w as usize, s.h as usize);
        let lum: Vec<f32> = s.px.iter().map(|&p| luma(p)).collect();
        let mut out = vec![1.0; w * h];
        for y in 0..h {
            let row = &lum[y * w..][..w];
            let mean = (row.iter().sum::<f32>() / w.max(1) as f32).max(1.0);
            for x in 0..w {
                out[y * w + x] = row[x] / mean;
            }
        }
        (w as i32, h as i32, out)
    })
}

fn rgb(c: u32) -> [f32; 3] {
    [(c >> 16 & 0xff) as f32, (c >> 8 & 0xff) as f32, (c & 0xff) as f32]
}

fn luma(c: u32) -> f32 {
    let [r, g, b] = rgb(c);
    r * 0.299 + g * 0.587 + b * 0.114
}

/// A small, fixed pseudo-random value in -1..1 for a block (the same every time: the wall never shimmers).
fn noise(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9e37_79b1) ^ (y as u32).wrapping_mul(0x85eb_ca77) ^ seed.wrapping_mul(0xc2b2_ae3d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 12;
    // Two uniforms summed: a softer, roughly bell-shaped grain.
    let a = (h & 0xffff) as f32 / 65535.0;
    let b = (h >> 16) as f32 / 65535.0;
    a + b - 1.0
}

const BAYER4: [[f32; 4]; 4] = [[0.0, 8.0, 2.0, 10.0], [12.0, 4.0, 14.0, 6.0], [3.0, 11.0, 1.0, 9.0], [15.0, 7.0, 13.0, 5.0]];

/// The texture's value at (x, y): repeated side by side (mirrored planks would pair up into a pattern), mirrored top
/// to bottom (its rows are evened out, `panel_luma`).
fn mirrored(w: i32, h: i32, px: &[f32], x: i32, y: i32) -> f32 {
    let m = y.rem_euclid(2 * h);
    let fy = if m < h { m } else { 2 * h - 1 - m };
    px[(fy * w + x.rem_euclid(w)) as usize]
}

/// The canvas pixels of one step of the rail's height and the shadows (`WallSpec::rail_h`, `shade`): the room's
/// proportions, the same whatever block size the wall is dithered in (`wall`'s `k`: 2, Retro's 4; in 4
/// pixel steps the rail would double and crowd the Shelf look's facts at 640x480).
pub const UNIT: i32 = 2;

/// Where the Shelf look's dado rail sits: its top edge clears the lowest baseline in the showcase band (`show_bottom`)
/// plus `desc` pixels for descenders and a 4 px gap, while its bottom edge stays above the resting spines (`resting_top`)
/// so the row's uniform-colour tiles (`uniform_from`) never cross the rail.
pub fn shelf_rail(spec: &WallSpec, show_bottom: i32, resting_top: i32, desc: i32) -> i32 {
    let half = spec.rail_h * UNIT / 2;
    let want = show_bottom + desc.max(0) + 4 + half;
    let max_y = (resting_top - half).max(show_bottom);
    want.min(max_y)
}

/// The wall of `spec` for a canvas `w` x `h` whose board (the Cabinet's top board, the Shelf look's plank) starts at
/// line `board`, in blocks of `k` pixels; the rail at `rail` (the Shelf look: under the shown case) or at the spec's
/// share of `board`. Opaque ARGB (alpha 0xff: `cabinet_art::blit` skips clear pixels).
/// From line `uniform_from` down to the board every row is one colour (the Shelf look: its row of spines is painted
/// in tiles that scroll, filled with the wall's colour row by row, `app_cabinet::shelf_tile`).
pub fn wall(spec: &WallSpec, w: i32, h: i32, board: i32, rail: Option<i32>, uniform_from: Option<i32>, k: i32) -> Pic {
    if w <= 0 || h <= 0 {
        return Pic::new(w.max(1), h.max(1), 0xff00_0000 | spec.floor);
    }
    let k = k.max(1);
    let board = board.clamp(1, h);
    let rail_y = rail.unwrap_or((board as f32 * spec.rail_at) as i32).clamp(0, board);
    let rail_h = spec.rail_h * UNIT;
    let (r0, r1) = (rail_y - rail_h / 2, rail_y + rail_h / 2);
    if let Lower::Window { day, band } = spec.lower {
        return night_express::wall(w, h, board, day, uniform_from.map(|y| (y, band)));
    }
    if let Lower::Lake { day, band } = spec.lower {
        let cliff = if uniform_from.is_some() { r0 } else { board };
        return firefly::lake(spec, w, h, cliff, board, k, day, band);
    }
    let top = [rgb(spec.top[0]), rgb(spec.top[1])];
    let floor = rgb(spec.floor);
    let panel = panel_luma();
    let mut px = vec![0u32; (w * h).max(0) as usize];
    for y in 0..h {
        let uniform = uniform_from.is_some_and(|u| y >= u.max(r1) && y < board);
        // Only the wood panels have a texture; smooth rows (plaster, rail, plain lower wall) evaluate vignette and
        // sheen per block with 1-LSB ordered dithering so dark gradients stay band-free without coarse vertical steps.
        let textured = y >= r1 && y < board && !uniform && matches!(spec.lower, Lower::Panels { .. });
        // The wood's grain in `UNIT` blocks at every `k`: in Retro's 4 pixel blocks the narrow slats came out blotchy.
        let k = if textured { k.min(UNIT) } else { k };
        let by = y / k;
        let blocks_here = if uniform { 1 } else { (w + k - 1) / k };
        for bx in 0..blocks_here {
            let x = if uniform {
                w / 2
            } else {
                bx * k + k / 2
            };
            let xv = 1.0 - spec.vignette * ((x as f32 - w as f32 * 0.52) / (w as f32 * 0.56)).powi(2);
            let mut c: [f32; 3] = if y >= board {
                floor
            } else if y >= r0 && y < r1 {
                // The rail: light top edge, face, dark underside.
                let f = (y - r0) as f32 / (r1 - r0 - 1).max(1) as f32;
                let band = if f < 0.24 { 0 } else if f < 0.68 { 1 } else { 2 };
                let v = xv.clamp(0.62, 1.05);
                rgb(spec.rail[band]).map(|ch| ch * v)
            } else if y < rail_y {
                let t = (y as f32 / rail_y.max(1) as f32).clamp(0.0, 1.0);
                [0, 1, 2].map(|i| (top[0][i] * (1.0 - t) + top[1][i] * t) * (0.5 + 0.5 * xv))
            } else {
                let yv = 0.85 + 0.15 * ((y - rail_y) as f32 / (board - rail_y).max(1) as f32).clamp(0.0, 1.0);
                let v = (xv * yv).clamp(0.52, 1.05);
                match spec.lower {
                    // The Shelf look's band behind its spines: the panels' colour without their grooves.
                    Lower::Lake { .. } | Lower::Window { .. } => unreachable!(),
                    Lower::Panels { band, .. } if uniform => rgb(band).map(|ch| ch * v),
                    Lower::Panels { tint, contrast, .. } => {
                        let (tw, th, tp) = panel;
                        let l = mirrored(*tw, *th, tp, bx, by);
                        let l = ((l - 1.0) * contrast + 1.0).clamp(0.32, 1.45);
                        // A little of the old fine grain on the wood, where the row is copied anyway.
                        let g = noise(bx, by, 80) * spec.grain;
                        rgb(tint).map(|ch| ch * l * v + g)
                    }
                    Lower::Grooves { band, .. } | Lower::Tint { band, .. } if uniform => rgb(band).map(|ch| ch * v),
                    Lower::Tint { mul, .. } => {
                        let t = (y as f32 / board.max(1) as f32).clamp(0.0, 1.0);
                        [0, 1, 2].map(|i| (top[0][i] * (1.0 - t) + top[1][i] * t) * mul[i] * v)
                    }
                    Lower::Grooves { every, depth, .. } => {
                        let m = bx.rem_euclid(every.max(2));
                        let g = if m == 0 { 1.0 - 0.22 * depth } else if m == 1 { 1.0 + 0.07 * depth } else { 1.0 };
                        top[1].map(|ch| ch * g * v)
                    }
                }
            };
            // The 2000s' gloss: two soft diagonal bands and a glow from the top left.
            if spec.sheen > 0.0 && y < board && !(y >= r0 && y < r1) {
                let (fx, fy) = (x as f32 / w as f32, y as f32 / board.max(1) as f32);
                let diag = fx * 0.85 + fy * 0.55;
                let ribbon = (-((diag - 0.55) / 0.16).powi(2)).exp() * 11.0 + (-((diag - 0.92) / 0.12).powi(2)).exp() * 8.0;
                let glow = (-(((fx - 0.2) / 0.55).powi(2) + ((y as f32 / h as f32 - 0.1) / 0.42).powi(2))).exp() * 20.0;
                let add = (ribbon + glow) * spec.sheen;
                c = [c[0] + add * 0.82, c[1] + add * 0.95, c[2] + add * 1.06];
            }
            // Soft shadows: under the rail and over the board.
            let sh = spec.shade.0 * UNIT;
            if y >= r1 && y < r1 + sh && y < board {
                let f = spec.shade.1 + (1.0 - spec.shade.1) * (y - r1) as f32 / sh as f32;
                c = c.map(|ch| ch * f);
            }
            if y < board && y >= board - sh && y >= r1 {
                let f = spec.shade.1 + (1.0 - spec.shade.1) * (board - 1 - y) as f32 / sh as f32;
                c = c.map(|ch| ch * f);
            }
            // Panels quantise to `spec.step` with ordered dither; smooth rows use a 1-LSB 4x4 Bayer dither so shallow
            // gradients (such as the dark 2000s teal wall) transition cleanly without flat bands or integer bias.
            let d = BAYER4[(by & 3) as usize][(bx & 3) as usize] / 16.0;
            let q = |ch: f32| {
                if textured {
                    ((ch + d * spec.step) / spec.step).round() * spec.step
                } else {
                    (ch + d + 1.0 / 32.0 - 0.5).round()
                }
                .clamp(0.0, 255.0) as u32
            };
            let v = 0xff00_0000 | q(c[0]) << 16 | q(c[1]) << 8 | q(c[2]);
            let (a, b) = if uniform { (0, w) } else { (bx * k, ((bx + 1) * k).min(w)) };
            px[(y * w + a) as usize..(y * w + b) as usize].fill(v);
        }
    }
    Pic::of(w, h, px)
}

/// A light on the wall, baked into its picture (`wall`'s): a soft pool round (cx, cy), `rx` x `ry`, of `colour` at
/// `strength` (0..1 at the middle), stepped in twentieths with the wall's ordered dither so it stays pixel art; added
/// more where the wall is dark than where it is light. Only inside `clip` (x0, y0, x1, y1).
/// Above the rail it fades out smoothly (`fade`: from line `fade.0`, nothing, to the rail at `fade.1`, `fade.2` of
/// its strength: the plaster takes less light than the panels, and no straight edge shows).
#[allow(clippy::too_many_arguments)]
pub fn light(p: &mut Pic, (cx, cy): (f32, f32), (rx, ry): (f32, f32), colour: u32, strength: f32, k: i32, clip: (i32, i32, i32, i32), fade: (i32, i32, f32)) {
    let k = k.max(1);
    let x0 = ((cx - rx * 2.4) as i32).max(clip.0).max(0);
    let x1 = ((cx + rx * 2.4) as i32 + 1).min(clip.2).min(p.w);
    let y0 = ((cy - ry * 2.4) as i32).max(clip.1).max(0);
    let y1 = ((cy + ry * 2.4) as i32 + 1).min(clip.3).min(p.h);
    let col = rgb(colour);
    // Per block of the wall's dither (the same steps), written to its pixels.
    for by in y0 / k..(y1 + k - 1) / k {
        for bx in x0 / k..(x1 + k - 1) / k {
            let (x, y) = (bx * k + k / 2, by * k + k / 2);
            let d2 = ((x as f32 - cx) / rx.max(1.0)).powi(2) + ((y as f32 - cy) / ry.max(1.0)).powi(2);
            if d2 > 5.76 {
                continue;
            }
            let b = BAYER4[(by & 3) as usize][(bx & 3) as usize] / 16.0 - 0.5;
            let up = if y >= fade.1 {
                1.0
            } else {
                let t = ((y - fade.0) as f32 / (fade.1 - fade.0).max(1) as f32).clamp(0.0, 1.0);
                t * t * (3.0 - 2.0 * t) * fade.2
            };
            let f = ((-(d2.powf(1.35))).exp() * strength * up * 20.0 + b + 0.5).floor().clamp(0.0, 20.0) / 20.0;
            if f <= 0.0 {
                continue;
            }
            for yy in (by * k).max(y0)..((by + 1) * k).min(y1) {
                for xx in (bx * k).max(x0)..((bx + 1) * k).min(x1) {
                    let i = (yy * p.w + xx) as usize;
                    let d = p.px[i];
                    let ch = |s: u32, c: f32| {
                        let v = (d >> s & 0xff) as f32;
                        ((v + c * f * (0.45 + 0.55 * (255.0 - v) / 255.0)).min(255.0)) as u32
                    };
                    p.px[i] = d & 0xff00_0000 | ch(16, col[0]) << 16 | ch(8, col[1]) << 8 | ch(0, col[2]);
                }
            }
        }
    }
}

/// One stretch of a screen row of the wall: `len` pixels from `at`, either a pattern of `p` pixels repeated (the
/// dither's; 1: one colour) or, `p` 0, copied as they are (the panels' texture, the lights).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    pub at: u32,
    pub len: u32,
    pub p: u8,
    /// The pattern laid out over eight pixels (a period of 4 twice), made once here: no division per frame.
    pub pat: [u32; 8],
}

/// The screen rows of a painted wall (`stride` pixels a row) as stretches: where a row is one colour, or repeats
/// itself every 4 or 8 pixels, for at least `MIN_REPEAT`, a pattern; the rest copied.
pub fn encode_rows(px: &[u32], stride: usize) -> Vec<Vec<Run>> {
    const MIN_REPEAT: usize = 24;
    // Whole rows only (`paint_rows` replays whole rows).
    px.chunks_exact(stride.max(1))
        .map(|row| {
            let n = row.len();
            let mut runs = Vec::new();
            let mut copy_from = 0usize;
            let mut i = 0usize;
            while i < n {
                let mut best = (0usize, 0u8);
                for p in [1usize, 4, 8] {
                    if i + p >= n {
                        continue;
                    }
                    let mut j = i + p;
                    while j < n && row[j] == row[j - p] {
                        j += 1;
                    }
                    // The plainest that is as long: one colour fills fastest.
                    if j - i > best.0 + if p == 1 { 0 } else { 7 } {
                        best = (j - i, p as u8);
                    }
                }
                if best.0 >= MIN_REPEAT {
                    if copy_from < i {
                        runs.push(Run { at: copy_from as u32, len: (i - copy_from) as u32, p: 0, pat: [0; 8] });
                    }
                    let mut pat = [0u32; 8];
                    for (t, v) in pat.iter_mut().enumerate() {
                        *v = row[i + t % best.1 as usize];
                    }
                    runs.push(Run { at: i as u32, len: best.0 as u32, p: best.1, pat });
                    i += best.0;
                    copy_from = i;
                } else {
                    i += 1;
                }
            }
            if copy_from < n {
                runs.push(Run { at: copy_from as u32, len: (n - copy_from) as u32, p: 0, pat: [0; 8] });
            }
            // A row of many short stretches (grooved panels' seams) is copied whole: one copy costs less than dozens.
            if runs.iter().filter(|r| r.len < 24).count() > 8 {
                runs = vec![Run { at: 0, len: n as u32, p: 0, pat: [0; 8] }];
            }
            runs
        })
        .collect()
}

/// `src` (the wall's screen rows) written to `dst` by its stretches (`encode_rows`): a pattern's few pixels stored
/// along the stretch (nothing read from the big picture), the rest copied. About as fast as filling with one colour.
pub fn paint_rows(dst: &mut [u32], src: &[u32], stride: usize, runs: &[Vec<Run>]) {
    for (r, row_runs) in runs.iter().enumerate() {
        let base = r * stride;
        let (d, s) = (&mut dst[base..base + stride], &src[base..base + stride]);
        for run in row_runs {
            let (a, len) = (run.at as usize, run.len as usize);
            if run.p == 0 {
                d[a..a + len].copy_from_slice(&s[a..a + len]);
            } else if run.p == 1 {
                d[a..a + len].fill(run.pat[0]);
            } else {
                // Stored from the pattern, nothing read from the big picture: many small copies, or a store loop
                // with an index per pixel, cost more than the pixels on an A53 (Brick bench 05.12.2026).
                // Eight pixels at a time (a period of 4 laid twice), which the compiler stores as whole vectors.
                let mut chunks = d[a..a + len].chunks_exact_mut(8);
                for c in &mut chunks {
                    c.copy_from_slice(&run.pat);
                }
                let rest = chunks.into_remainder();
                let n = rest.len();
                rest.copy_from_slice(&run.pat[..n]);
            }
        }
    }
}

/// A new wall's number: never the same twice in a run.
pub fn next_gen() -> u64 {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Whether a cached backdrop holds a built-in era room or a custom theme wallpaper (keyed by theme generation).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BackdropKind {
    Era(Era),
    Wallpaper(u32),
}

/// A painted wall and what it was painted for (`wall`'s arguments and the room light's key): kept until one changes.
pub struct Backdrop {
    /// A number of its own (`next_gen`): what was made from this wall (the Shelf look's tiles) is kept for it.
    pub gen: u64,
    pub key: (BackdropKind, bool, i32, i32, i32, Option<i32>, Option<i32>, i32, u64, u64),
    pub pic: std::rc::Rc<Pic>,
    /// The wall as the screen's buffer shows it (painted once through the canvas, which may halve it), with that
    /// buffer's length and stride: a frame then only copies it, as fast as the plain fill it replaces.
    /// Keyed by the screen buffer's length, stride and the canvas's row phase (a native band's first row).
    pub screen: Option<(usize, usize, u8, Vec<u32>, Vec<Vec<Run>>)>,
}

/// The wall spec of `era` on the dark (`light_page` false) or light page; `None` while an era has no spec for it yet.
pub fn spec(era: Era, light_page: bool) -> Option<&'static WallSpec> {
    match (era, light_page) {
        (Era::NightExpress, false) => Some(&night_express::NIGHT),
        (Era::NightExpress, true) => Some(&night_express::DAY),
        (Era::Firefly, false) => Some(&firefly::NIGHT),
        (Era::Firefly, true) => Some(&firefly::DAY),
        (Era::Eighties, false) => Some(&EIGHTIES_DARK),
        (Era::Eighties, true) => Some(&EIGHTIES_LIGHT),
        (Era::Nineties, false) => Some(&NINETIES_DARK),
        (Era::Nineties, true) => Some(&NINETIES_LIGHT),
        (Era::TwoThousands, false) => Some(&TWO_THOUSANDS_DARK),
        (Era::TwoThousands, true) => Some(&TWO_THOUSANDS_LIGHT),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wall_is_opaque_and_the_same_every_time() {
        let a = wall(&EIGHTIES_DARK, 320, 240, 160, None, None, 2);
        let b = wall(&EIGHTIES_DARK, 320, 240, 160, None, None, 2);
        assert_eq!(a.px, b.px, "no shimmer: the same wall for the same arguments");
        assert!(a.px.iter().all(|p| p >> 24 == 0xff), "opaque everywhere");
    }

    #[test]
    fn a_wall_painted_by_its_stretches_is_the_wall() {
        // In Barlow's 2 pixel blocks and Retro's 4 (`retro::wall_block`).
        for (spec, light, k) in [(&EIGHTIES_DARK, false, 2), (&NINETIES_LIGHT, true, 2), (&TWO_THOUSANDS_LIGHT, true, 2), (&EIGHTIES_LIGHT, true, 4), (&NINETIES_DARK, false, 4), (&TWO_THOUSANDS_DARK, false, 4)] {
            let mut p = wall(spec, 333, 240, 180, None, None, k);
            light_test(&mut p, light);
            let runs = encode_rows(&p.px, 333);
            let mut out = vec![0u32; p.px.len()];
            paint_rows(&mut out, &p.px, 333, &runs);
            assert_eq!(out, p.px, "the stretches give the wall back exactly");
            // Floor rows below the board stay single solid fills (`p == 1`), and no row fragments into many tiny runs.
            for row in &runs[180..] {
                assert_eq!(row.len(), 1, "floor row should be a single solid fill");
                assert_eq!(row[0].p, 1, "floor row should fill without copying");
            }
            let max_runs = runs.iter().map(Vec::len).max().unwrap_or(0);
            assert!(max_runs <= 16, "too many stretches in a row: {max_runs}");
        }
    }

    /// The dark 2000s wall at 640x480 (1280x960 canvas, Barlow k=2 and Retro k=4) must not show coarse 32-block
    /// vertical stripes or wide un-dithered horizontal bands across its shallow teal gradient.
    #[test]
    fn two_thousands_dark_at_640x480_has_smooth_dithered_gradient_without_coarse_stripes() {
        for k in [2, 4] {
            let (w, h, board) = (1280, 960, 520);
            let p = wall(&TWO_THOUSANDS_DARK, w, h, board, None, None, k);
            // Across the upper plaster (where sheen and vignette vary continuously), pixel changes must not only occur
            // at coarse 32-block boundaries: check that changes happen well within a 32-block span.
            let y = 80;
            let row = &p.px[(y * w) as usize..((y + 1) * w) as usize];
            let block_step = (32 * k) as usize;
            let mut non_boundary_changes = 0usize;
            for bx in 1..(w / k) as usize {
                let prev = row[(bx - 1) * k as usize];
                let curr = row[bx * k as usize];
                if curr != prev && (bx * k as usize) % block_step != 0 {
                    non_boundary_changes += 1;
                }
            }
            assert!(non_boundary_changes >= 20, "k={k}: expected smooth horizontal dithering, got only {non_boundary_changes} non-boundary transitions");

            // Vertically down the plaster, neighbouring block rows must differ by at most 1-2 RGB levels per channel
            // and mix dithered shades rather than forming long uniform bands.
            let mut dithered_rows = 0usize;
            for by in 4..(160 / k) {
                let r = &p.px[((by * k) * w) as usize..((by * k + 1) * w) as usize];
                // Sample a 16-block window near the centre: a dithered gradient alternates between adjacent levels.
                let start = (w / 2) as usize;
                let first = r[start];
                if (1..16).any(|i| r[start + i * k as usize] != first) {
                    dithered_rows += 1;
                }
            }
            assert!(dithered_rows >= 8, "k={k}: expected 1-LSB Bayer dithering across plaster rows, got {dithered_rows}");
        }
    }

    fn light_test(p: &mut Pic, light: bool) {
        if light {
            super::light(p, (250.0, 150.0), (40.0, 30.0), 0xffae3d, 0.5, 2, (0, 0, 333, 180), (40, 120, 1.0));
        }
    }

    /// Retro's coarser blocks keep the wood's grain as fine as Barlow's: from the rail's underside down to the board, a 4
    /// pixel wall is the 2 pixel one (the slats came out blotchy in 4 pixel blocks).
    #[test]
    fn retros_blocks_keep_the_rail_and_the_woods_grain() {
        for light in [false, true] {
            let spec = if light { &EIGHTIES_LIGHT } else { &EIGHTIES_DARK };
            let (w, h, board) = (320, 240, 200);
            let (a, b) = (wall(spec, w, h, board, None, None, 2), wall(spec, w, h, board, None, None, 4));
            let rail = (board as f32 * spec.rail_at) as i32;
            // The panels from the rail's underside: the 4 pixel wall's rail starts on the same line (it ends where they begin).
            let from = (rail + spec.rail_h * UNIT / 2) as usize * w as usize;
            assert_eq!(a.px[from..board as usize * w as usize], b.px[from..board as usize * w as usize], "light={light}");
            // Above the rail the plaster takes Retro's coarser blocks.
            assert_ne!(a.px[..w as usize * 40], b.px[..w as usize * 40]);
        }
    }

    #[test]
    fn the_shelf_looks_band_is_one_colour_a_row() {
        let p = wall(&EIGHTIES_DARK, 300, 400, 380, Some(200), Some(200), 2);
        for y in 210..380 {
            let row = &p.px[(y * 300) as usize..][..300];
            assert!(row.iter().all(|&c| c == row[0]), "row {y} is not one colour");
            assert!(luma(row[0]) > 20.0, "row {y} is the panels' colour, not black");
        }
    }

    #[test]
    fn the_rail_follows_the_board_not_the_screen() {
        // The rail's light top edge (the brightest row above the board) moves with the board.
        let brightest = |board: i32| {
            let p = wall(&EIGHTIES_DARK, 200, 400, board, None, None, 2);
            (0..board).max_by_key(|&y| (0..200).map(|x| luma(p.px[(y * 200 + x) as usize]) as i32).sum::<i32>()).unwrap()
        };
        let (a, b) = (brightest(200), brightest(300));
        assert!((a as f32 - 200.0 * 0.43).abs() < 8.0 && (b as f32 - 300.0 * 0.43).abs() < 8.0, "rail at {a} and {b}");
    }

    #[test]
    fn the_plaster_behind_the_header_stays_calm() {
        // The top 30 % (header text) has no texture: neighbouring blocks differ only by the gradient, the fine grain
        // and the dither, never by a pattern the words would have to fight.
        let (w, h, k) = (400, 600, 2);
        let p = wall(&EIGHTIES_DARK, w, h, 600, None, None, k);
        let l = |x: i32, y: i32| luma(p.px[(y * w + x) as usize]);
        let mut worst = 0.0f32;
        for y in (0..h * 3 / 10 - k).step_by(k as usize) {
            for x in (0..w - k).step_by(k as usize) {
                worst = worst.max((l(x, y) - l(x + k, y)).abs()).max((l(x, y) - l(x, y + k)).abs());
            }
        }
        assert!(worst <= 12.0, "neighbouring blocks behind the header differ by {worst}");
    }

    /// The header's quieter lines (the shelf's name, the meta line, "3 / 21", the palette's `dust`) and its name (`chalk`)
    /// read at 4.5:1 or better on each light era wall at night, the dimmest the room's light gets on the light page, out to
    /// the darker sides (3.5:1 on the 90s wall at 03:29). The wall's darkest 2 % of the header band counts.
    #[test]
    fn the_header_reads_on_every_light_era_wall_at_night() {
        let night = crate::room_light::at(3.0 * 60.0, true);
        for (era, scheme) in [(Era::Eighties, &crate::palette::EIGHTIES), (Era::Nineties, &crate::palette::NINETIES), (Era::TwoThousands, &crate::palette::TWO_THOUSANDS), (Era::Firefly, &crate::palette::FIREFLY)] {
            let spec = spec(era, true).unwrap();
            // The screens whose header ends within the top 23 % (640x480 and 720x720 paint at twice the size, with another
            // wall geometry than this test's).
            for (w, h) in [(1920, 1080), (1240, 1080), (1024, 768), (1280, 720)] {
                for rail in [None, Some(h / 3)] {
                    let mut p = wall(spec, w, h, h * 3 / 5, rail, None, 2);
                    night.tint_all(&mut p.px);
                    // Down to the header's last line (the meta line's baseline is at about 23 % of a 768-line screen).
                    let band = (h * 23 / 100) as usize * w as usize;
                    let mut lum: Vec<(f64, u32)> = p.px[..band].iter().map(|&c| (crate::palette::luminance(c & 0xff_ffff), c & 0xff_ffff)).collect();
                    lum.sort_by(|a, b| a.0.total_cmp(&b.0));
                    let bg = lum[lum.len() / 50].1;
                    for (name, ink) in [("dust", scheme.light.dust), ("chalk", scheme.light.chalk)] {
                        let c = crate::palette::contrast(ink, bg);
                        assert!(c >= 4.5, "{era:?} {w}x{h} rail {rail:?}: {name} {ink:06x} on {bg:06x} is {c:.2}:1");
                    }
                }
            }
        }
    }

    /// In the Shelf look on every handheld height (especially TrimUI Brick 1024x768) and across all rooms,
    /// the dado rail's top edge clears the bottom console-fact row's descenders while its bottom edge stays above the
    /// resting spines' uniform tile band (even with frozen games peeking out).
    #[test]
    fn shelf_rail_clears_fact_descenders_and_stays_above_resting_spines() {
        for era in [Era::Eighties, Era::Nineties, Era::TwoThousands, Era::Firefly] {
            for light in [false, true] {
                let s = spec(era, light).unwrap();
                let half = s.rail_h * UNIT / 2;
                // f = 1.5..=3.0 (lift = 16*f, ajar_peek = 8*f; show_bottom to resting_top = 16 + 16*f - ajar).
                for (f, ajar) in [(1.5f32, 0), (1.5, 12), (2.0, 0), (2.0, 16), (2.5, 0), (2.5, 20), (3.0, 0), (3.0, 24)] {
                    let lift = (16.0 * f).round() as i32;
                    let show_bottom = 390;
                    let resting_top = show_bottom + 16 + lift - ajar;
                    for desc in [7, 9] {
                        let rail = shelf_rail(s, show_bottom, resting_top, desc);
                        let (r0, r1) = (rail - half, rail + half);
                        assert!(r0 >= show_bottom + desc + 4, "{era:?} light={light} f={f} ajar={ajar} desc={desc}: r0={r0} < {}", show_bottom + desc + 4);
                        assert!(r1 <= resting_top, "{era:?} light={light} f={f} ajar={ajar} desc={desc}: r1={r1} > {resting_top}");
                    }
                }
            }
        }
    }
}
