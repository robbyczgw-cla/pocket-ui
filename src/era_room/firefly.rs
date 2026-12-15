//! A tiny landscape on the far side of the shelf. Draw once in square art pixels,
//! then expand on the wall's block grid. The horizon moves with the shelf, and the
//! moon and cabin keep their proportions even on a square panel.
use super::{noise, Lower, Pic, WallSpec, UNIT};
use crate::gfx::{mix, Canvas};

pub(super) const NIGHT: WallSpec = WallSpec {
    top: [0x171938, 0x77447c],
    rail: [0xf3a25d, 0x904136, 0x351e32],
    rail_h: 5,
    lower: Lower::Lake { day: false, band: 0x372339 },
    floor: crate::palette::FIREFLY.dark.void,
    ..super::EIGHTIES_DARK
};

pub(super) const DAY: WallSpec = WallSpec {
    top: [0x78d5d9, 0xffde9d],
    rail: [0xffe6ac, 0xd88752, 0x884237],
    lower: Lower::Lake { day: true, band: 0xe9b789 },
    floor: crate::palette::FIREFLY.light.void,
    ..NIGHT
};

fn glow(c: &mut Canvas, x: i32, y: i32, r: i32, colour: u32, amount: i32) {
    for dy in -r..=r {
        for dx in -r..=r {
            let f = (r * r - dx * dx - dy * dy).max(0) * 256 / (r * r);
            c.blend(x + dx, y + dy, colour, (amount * f * f / 65536) as u8);
        }
    }
}

/// A value in -1..1 that drifts smoothly along `x`, eased between fixed points `every` columns apart: ridges and
/// banks without single-column jitter, which reads as torn teeth once the art is scaled up.
fn smooth(x: i32, every: i32, seed: u32) -> f32 {
    let f = x.rem_euclid(every) as f32 / every as f32;
    let f = f * f * (3.0 - 2.0 * f);
    let i = x.div_euclid(every);
    noise(i, 0, seed) * (1.0 - f) + noise(i + 1, 0, seed) * f
}

/// A spruce of stacked tiers, each wider than the one above, so the outline steps out bough by bough from the tip
/// to the ground and the ends of every tier dip a little. The side towards the light (`lit` 1 right, -1 left)
/// catches `rim` along each tier's lower edge.
fn spruce(c: &mut Canvas, x: i32, base: i32, h: i32, (body, rim): (u32, u32), lit: i32) {
    let tiers = (h / 9).clamp(2, 7);
    let top = base - h;
    let widest = h as f32 * 0.27 + 1.0;
    let step = h as f32 / tiers as f32;
    for t in 0..tiers {
        let y0 = top + (t as f32 * step - if t > 0 { step * 0.45 } else { 0.0 }) as i32;
        let y1 = top + ((t + 1) as f32 * step) as i32;
        let wide = widest * (t + 1) as f32 / tiers as f32;
        let from = if t == 0 { 0.0 } else { 0.4 };
        let rows = (y1 - y0).max(1);
        for y in y0..=y1 {
            let f = (y - y0) as f32 / rows as f32;
            let half = (wide * (from + (1.0 - from) * f)).round() as i32;
            c.rect(x - half, y, 2 * half + 1, 1, body);
            if f > 0.35 && half > 1 {
                let edge = 1 + half / 4;
                c.rect(if lit > 0 { x + half + 1 - edge } else { x - half }, y, edge, 1, rim);
            }
        }
        let half = wide.round() as i32;
        if half > 2 {
            c.rect(x - half, y1 + 1, 2, 1, body);
            c.rect(x + half - 1, y1 + 1, 2, 1, body);
        }
    }
}

/// The far shore's spruce tips over the last ridge: small pointed crowns a few columns apart, how far each rises.
fn crowns(x: i32) -> i32 {
    let cell = 5;
    let i = x.div_euclid(cell);
    (i - 1..=i + 1)
        .map(|j| {
            let cx = j * cell + 2 + (noise(j, 3, 9) * 1.5) as i32;
            2 + (noise(j, 4, 9).abs() * 6.0) as i32 - (x - cx).abs() * 2
        })
        .max()
        .unwrap_or(0)
        .max(0)
}

/// A gabled cabin on the headland, with light spilling from two windows.
fn cabin(c: &mut Canvas, x: i32, y: i32, day: bool) {
    let (logs, roof, trim, pane) = if day {
        (0xc76c41, 0x863442, 0xffb360, 0xfff1b6)
    } else {
        (0x773744, 0x281b3d, 0xf08445, 0xffee8e)
    };
    let ink = if day { 0x623343 } else { 0x201a34 };
    c.rect(x - 9, y - 10, 21, 10, ink);
    c.rect(x - 8, y - 10, 11, 10, logs);
    for i in 0..5 {
        c.rect(x - 8, y - i * 2 - 1, 11, 1, mix(logs, ink, 95));
    }
    c.rect(x + 5, y - 20, 3, 7, ink);
    c.rect(x + 4, y - 20, 5, 1, trim);
    for i in 0..10 {
        let left = x - 3 - i;
        c.rect(left, y - 19 + i, 11 + 2 * i, 1, roof);
        c.rect(left + 1, y - 18 + i, 2 * i, 1, logs);
        c.rect(left, y - 19 + i, 2, 1, trim);
        c.rect(x - 3 + i, y - 19 + i, 2, 1, ink);
    }
    c.rect(x - 4, y - 13, 3, 3, pane);
    c.rect(x - 2, y - 8, 4, 8, ink);
    for left in [x - 8, x + 5] {
        c.rect(left, y - 8, 5, 6, pane);
        c.rect(left + 2, y - 8, 1, 6, logs);
        c.rect(left, y - 6, 5, 1, logs);
        c.rect(left - 1, y - 2, 7, 1, trim);
        if !day {
            glow(c, left + 2, y - 5, 11, 0xff9d24, 82);
        }
    }
    for i in 0..14 {
        c.blend_span(x + 5 + i / 2, x + 8 + i / 2, y - 21 - i, 0xffead1, 120 - i as u8 * 8);
    }
}

/// The landscape's colours: sky, sunset, far ridge, near ridge, far spruce, near spruce, their lit edge, water.
/// By day the spruce stay a soft sage over the bright lake, not a black cutout.
fn tones(day: bool) -> [u32; 8] {
    if day {
        [0xffe4af, 0xffbd83, 0xc8958c, 0x8ea79a, 0x5f8f80, 0x416d55, 0x9db97f, 0x51a59d]
    } else {
        [0xe57580, 0xffb75e, 0x954772, 0x543764, 0x273653, 0x0f2133, 0x275461, 0x193453]
    }
}

fn landscape(c: &mut Canvas, spec: &WallSpec, day: bool, desk: bool) {
    let (w, h) = (c.w, c.h);
    let shore = h * 72 / 100;
    let moon = (w * 76 / 100, if desk { 55 } else { 41 });
    let house = w * 86 / 100;
    let [sky, sunset, far, near, trees, pine, rim, water] = tones(day);
    for y in 0..shore {
        let t = y * 400 / shore;
        let col = if t < 255 {
            mix(spec.top[0], spec.top[1], t as u32)
        } else {
            mix(spec.top[1], sky, (t - 255) as u32 * 255 / 145)
        };
        c.rect(0, y, w, 1, col);
    }
    glow(c, moon.0, shore, 58, sunset, 215);
    glow(c, moon.0, moon.1, 26, 0xffc66d, 98);
    for y in -9..=9 {
        for x in -9..=9 {
            if x * x + y * y <= 80 && (day || (x - 4) * (x - 4) + (y + 3) * (y + 3) > 61) {
                c.rect(moon.0 + x, moon.1 + y, 1, 1, 0xfff3bd);
            }
        }
    }
    // Long cloud banks catch the last light along their undersides.
    for i in 0..w / 13 {
        let x = (noise(i, 0, 7).abs() * w as f32) as i32;
        let y = shore / 2 + (noise(i, 1, 7).abs() * 25.0) as i32;
        for j in 0..4 {
            let a = (noise(i, j, 1) * 9.0) as i32;
            c.blend_span(x + a, x + a + 8 + j * 2, y + j, if day { 0xfff9df } else { 0xff9982 }, 75);
        }
    }
    if !day {
        for i in 0..w / 3 {
            let x = (i * 3 + (noise(i, 10, 4) * 12.0) as i32).rem_euclid(w);
            let y = 18 + (noise(i, 11, 4).abs() * 36.0) as i32;
            if i % 9 == 0 {
                c.rect(x - 1, y, 3, 1, 0xe3b7a3);
                c.rect(x, y - 1, 1, 3, 0xe3b7a3);
            }
            c.rect(x, y, 1, 1, 0xffefb7);
        }
    }
    // Two ridges and a line of distant spruce crowns along the far shore.
    for (layer, col) in [far, near, trees].into_iter().enumerate() {
        for x in 0..w {
            let t = x as f32 * 0.059 + layer as f32 * 2.8;
            let ridge = (t.sin() + (t * 2.7).sin() * 0.36).abs();
            let swell = (smooth(x, 7, layer as u32) + 1.0) * 1.5;
            let crown = if layer == 2 { crowns(x) } else { 0 };
            let rise = [10, 5, 1][layer] + (ridge * [15.0, 10.0, 4.0][layer] + swell) as i32 + crown;
            c.rect(x, shore - rise, 1, rise, col);
        }
    }
    for y in shore..h {
        let t = (y - shore) * 255 / (h - shore);
        c.rect(0, y, w, 1, mix(mix(water, sky, 120), water, t as u32));
        for j in 0..w / 9 {
            let x = (noise(j, y, 5).abs() * w as f32) as i32;
            let col = if (x - moon.0).abs() < 9 { 0xffed9d } else { sky };
            c.blend_span(x, x + 1 + j % 7, y, col, if col == sky { 48 } else { 165 });
        }
    }
    let base = shore + 8;
    for x in house - 26..w {
        let depth = ((x - house + 26) / 3).min(15) + (smooth(x, 6, 2) * 2.0) as i32;
        c.rect(x, base - depth / 2, 1, depth, pine);
    }
    for (dx, ht) in [(-17, 26), (-11, 33), (13, 31), (20, 48)] {
        spruce(c, house + dx, base, ht, (pine, rim), if house + dx < moon.0 { 1 } else { -1 });
    }
    if !day {
        glow(c, house - 3, base - 10, 23, 0xff7629, 75);
    }
    cabin(c, house, base, day);
    for j in 0..8 {
        let x = house + (noise(2, j, 5) * 6.0) as i32;
        c.blend_span(x - 4, x + 4, base + 6 + 2 * j, 0xffb449, 192 - j as u8 * 20);
    }
    // A stand of spruce in each near corner frames the lake; the open water between them reaches the shelf.
    for (x, ht) in [(-5, 80), (10, 63), (24, 44), (34, 27)] {
        spruce(c, x, h + 2, ht, (pine, rim), 1);
    }
    for (dx, ht) in [(4, 70), (18, 42)] {
        spruce(c, (w - dx).max(house + 34 - dx), h + 2, ht, (pine, rim), -1);
    }
    if !day {
        for i in 0..w / 10 {
            let x = (i * 10 + (noise(i, 9, 8) * 17.0) as i32).rem_euclid(w);
            let y = h - 4 - (noise(i, 0, 8).abs() * 35.0) as i32;
            glow(c, x, y, 5, 0xffbd3d, 120);
            c.rect(x, y, 1, 1, 0xfffa86);
        }
    }
}

pub(super) fn lake(spec: &WallSpec, w: i32, h: i32, sill: i32, board: i32, k: i32, day: bool, band: u32) -> Pic {
    let mut p = Pic::new(w, h, 0xff00_0000 | spec.floor);
    let sill = sill.clamp(1, board);
    let rows = 112;
    let cols = (w * rows / sill).clamp(112, 672);
    let mut art = vec![0; (cols * rows) as usize];
    landscape(&mut Canvas::new(&mut art, cols as u32, rows as u32), spec, day, sill == board);
    let rail = spec.rail_h * UNIT;
    for (y, row) in p.px.chunks_exact_mut(w as usize).take(board as usize).enumerate() {
        let y = y as i32;
        if y >= sill {
            // The scrolling cases need a uniform colour across each row below the sill.
            let d = y - sill;
            let col = if d < rail {
                spec.rail[if d < 2 {
                    0
                } else if d < rail - 3 {
                    1
                } else {
                    2
                }]
            } else {
                let edge = (d - rail).min(board - 1 - y);
                let bounce = (board - 1 - y) * 255 / (board - sill);
                let warm = mix(band, if day { 0xffdfa0 } else { 0x97433f }, (255 - bounce) as u32 / 3);
                mix(warm, 0x200f27, (115 - edge * 4).max(0) as u32)
            };
            row.fill(0xff00_0000 | col);
            continue;
        }
        let ay = (y / k * k) * rows / sill;
        for (bx, block) in row.chunks_mut(k as usize).enumerate() {
            let ax = bx as i32 * k * cols / w;
            let colour = art[(ay * cols + ax) as usize];
            let start = if sill == board { 42 } else { 18 };
            let strength = (ay - start).clamp(0, 18) * 255 / 18;
            block.fill(0xff00_0000 | mix(spec.floor, colour, strength as u32));
        }
    }
    p
}

/// A veil over just the words, fading out in the gap beside the case. Even the brightest
/// window at night or the darkest pine by day keeps the secondary text legible.
pub fn lake_caption(c: &mut Canvas, (x, y, width, end): (i32, i32, i32, i32), (top, bottom): (i32, i32), p: crate::palette::Palette) {
    let (a, b) = ((x - 10) & !1, (x + width + 14) & !1);
    let fade = 64;
    let start = (y - fade).max(top);
    let stop = (end + fade).min(bottom);
    let mut strip = |left: i32, w: i32, alpha: i32| {
        let mut ramp = [0; 64];
        for (i, v) in ramp.iter_mut().enumerate() {
            *v = (alpha * i as i32 / fade) as u8;
        }
        let above = (y - start).clamp(0, fade) as usize;
        let below = (stop - end).clamp(0, fade) as usize;
        c.shade_rows(left, start, w, p.void, &ramp[64 - above..]);
        c.shade_rect(left, y.max(start), w, end.min(stop) - y.max(start), p.void, alpha as u8);
        ramp.reverse();
        c.shade_rows(left, end, w, p.void, &ramp[..below]);
    };
    strip(a, b - a, 190);
    for i in 0..16 {
        let v = 190 * (31 - 2 * i) / 32;
        strip(a - (i + 1) * 2, 2, v);
        strip(b + i * 8, 8, v);
    }
}

#[test]
fn shelf_captions_read_across_the_lake_even_over_the_windows() {
    use crate::palette::{contrast, FIREFLY};
    for (spec, p) in [(&NIGHT, FIREFLY.dark), (&DAY, FIREFLY.light)] {
        for k in [2, 4] {
            let mut wall = super::wall(spec, 640, 480, 400, Some(250), Some(250), k);
            crate::room_light::at(if p.is_light() { 180.0 } else { 480.0 }, p.is_light()).tint_all(&mut wall.px);
            // An uncovered window or tree would lose the smaller words.
            assert!(wall
                .px
                .chunks_exact(640)
                .take(240)
                .skip(64)
                .any(|row| row[240..608].iter().any(|&bg| contrast(p.dust, bg) < 4.5)));
            let mut c = Canvas::new(&mut wall.px, 640, 480);
            c.rect(528, 36, 4, 8, p.dust);
            let before = c.get(528, 36);
            lake_caption(&mut c, (240, 64, 368, 240), (64, 240), p);
            assert_eq!(c.get(528, 36), before, "the caption must not shade the clock");
            for row in wall.px.chunks_exact(640).take(240).skip(64) {
                for &bg in &row[240..608] {
                    for fg in [p.chalk, p.dust, p.split_dim] {
                        assert!(contrast(fg, bg) >= 4.5, "{fg:06x} on {bg:08x}");
                    }
                }
            }
            // The shelf scrolls in separate tiles. They must join the wall without seams.
            for row in wall.px.chunks_exact(640).take(400).skip(256) {
                assert!(row.iter().all(|&pixel| pixel == row[0]));
            }
        }
    }
}

#[test]
fn the_open_lake_reaches_the_shelf_and_spruce_frame_the_corners() {
    let luma = |c: u32| super::luma(c & 0xff_ffff);
    for (spec, day) in [(&NIGHT, false), (&DAY, true)] {
        let [.., pine, _, water] = tones(day);
        for (w, h) in [(1920, 1080), (1280, 720), (720, 720), (640, 480)] {
            for k in [2, 4] {
                // The Cabinet's lake runs down to its board, the Shelf look's down to the rail.
                for (board, rail) in [(h * 3 / 5, None), (h * 5 / 6, Some(h / 2))] {
                    let wall = super::wall(spec, w, h, board, rail, rail, k);
                    let sill = rail.map_or(board, |r| r - spec.rail_h * UNIT / 2);
                    let rows = || wall.px.chunks_exact(w as usize).take(sill as usize).skip((sill - sill / 7) as usize);
                    // Open water above the sill: no dark stroke rises out of it (scaled up, thin dark columns there
                    // read as a torn picture).
                    for (y, row) in rows().enumerate() {
                        for (x, &p) in row.iter().enumerate().take(w as usize * 62 / 100).skip(w as usize * 30 / 100) {
                            assert!(luma(p) + 8.0 >= luma(water), "{w}x{h} k{k} board {board} day {day}: dark {p:08x} at {x},{y} above the sill");
                        }
                    }
                    // The near corner keeps its stand of spruce.
                    let corner: Vec<u32> = rows().flat_map(|row| row[..(w as usize * 3 / 100).max(4)].to_vec()).collect();
                    let trees = corner.iter().filter(|&&p| p & 0xff_ffff == pine).count();
                    assert!(trees * 2 > corner.len(), "{w}x{h} k{k} board {board} day {day}: spruce in the corner {trees}/{}", corner.len());
                }
            }
        }
    }
}
