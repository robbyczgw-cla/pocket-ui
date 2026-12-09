//! The pictures of a [`seasons::Layout`]: made once per room, season and scale, then only copied (`app_seasons`).
//!
//! Everything is a [`Pic`] with alpha, painted with `cabinet_art::blit`:
//! - [`face`] draws the garland or the string of lights (and their light) into a copy of the board's own picture (the
//!   Cabinet's top board, the Shelf's plank), so the board is painted exactly as before, once;
//! - [`patches`] makes small pictures for the pieces on the wall and on the board top, each with its light around it.
//!
//! The light is pixel art too: warm colour with an alpha in eight steps, dithered with a 4x4 Bayer pattern at the
//! steps' edges (no smooth airbrush, no hard rings), as the lamp's glow blends it over the wall and the wood.

use crate::cabinet_art::Pic;
use crate::seasons::{Glow, Layout, Piece, Placed, Rect};

/// Warm white of a bulb and of a flame (0RGB).
const BULB: u32 = 0xffc887;
const FLAME: u32 = 0xffb561;

/// A piece's picture at `k` screen pixels a pixel (nearest; negative `k`: scaled to `-k` pixels high), decoded once.
pub fn piece_pic(piece: Piece, k: i32) -> Pic {
    static DECODED: [std::sync::OnceLock<Pic>; 8] = [const { std::sync::OnceLock::new() }; 8];
    let i = Piece::ALL.iter().position(|p| *p == piece).unwrap_or(0);
    let src = DECODED[i].get_or_init(|| crate::system_art::decode(piece.png()).map_or_else(|| Pic::new(1, 1, 0), |s| Pic::of(s.w as i32, s.h as i32, s.px)));
    if k < 0 {
        let h = -k;
        let w = (src.w * h + src.h / 2) / src.h.max(1);
        return scale_to(src, w.max(1), h.max(1));
    }
    scale_to(src, src.w * k.max(1), src.h * k.max(1))
}

/// Nearest-pixel scaling to `w` x `h`.
fn scale_to(src: &Pic, w: i32, h: i32) -> Pic {
    let mut px = vec![0u32; (w * h) as usize];
    for y in 0..h {
        let sy = (y * src.h / h).min(src.h - 1);
        for x in 0..w {
            let sx = (x * src.w / w).min(src.w - 1);
            px[(y * w + x) as usize] = src.px[(sy * src.w + sx) as usize];
        }
    }
    Pic::of(w, h, px)
}

/// `src` over `dst` at (x, y) (alpha blend; `dst` keeps its own alpha where `src` is clear).
pub fn over(dst: &mut Pic, src: &Pic, x: i32, y: i32) {
    for sy in 0..src.h {
        let dy = y + sy;
        if dy < 0 || dy >= dst.h {
            continue;
        }
        for sx in 0..src.w {
            let dx = x + sx;
            if dx < 0 || dx >= dst.w {
                continue;
            }
            let s = src.px[(sy * src.w + sx) as usize];
            let a = s >> 24;
            if a == 0 {
                continue;
            }
            let d = &mut dst.px[(dy * dst.w + dx) as usize];
            *d = if a == 255 { s } else { blend(*d, s, a) };
        }
    }
}

/// `s` (with alpha `a`) over `d`: colour mixed, alpha the larger.
fn blend(d: u32, s: u32, a: u32) -> u32 {
    let mix = |sh: u32| ((d >> sh & 0xff) * (255 - a) + (s >> sh & 0xff) * a) / 255;
    let da = (d >> 24).max(a);
    da << 24 | mix(16) << 16 | mix(8) << 8 | mix(0)
}

fn set(p: &mut Pic, x: i32, y: i32, argb: u32) {
    if x >= 0 && y >= 0 && x < p.w && y < p.h {
        p.px[(y * p.w + x) as usize] = argb;
    }
}

/// A `k` x `k` block.
fn block(p: &mut Pic, x: i32, y: i32, k: i32, argb: u32) {
    for dy in 0..k {
        for dx in 0..k {
            set(p, x + dx, y + dy, argb);
        }
    }
}

const BAYER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];

/// The light of `glows` over a `w` x `h` picture whose (0, 0) is at (`ox`, `oy`) on the screen, as warm colour with
/// stepped, dithered alpha; rows from `clip.0` to `clip.1` (screen) only: light stays on its side of the board. `s`:
/// one pixel of the 768-line reference.
pub fn light(w: i32, h: i32, ox: i32, oy: i32, glows: &[Glow], s: f32, clip: (i32, i32)) -> Pic {
    light_with(w, h, ox, oy, glows, s, clip, wall_gain())
}

/// How strong the light is drawn: on a light page (Appearance Light, a light wall) a warm glow would read as a stain,
/// so it is a third as strong there.
pub fn glow_gain() -> f32 {
    if crate::palette::pal().is_light() { 0.35 } else { 1.0 }
}

/// The light on the wall: none on a light page (a warm haze on a pale wall reads as a stain), else as [`glow_gain`].
pub fn wall_gain() -> f32 {
    if crate::palette::pal().is_light() { 0.0 } else { 1.0 }
}

#[allow(clippy::too_many_arguments)]
fn light_with(w: i32, h: i32, ox: i32, oy: i32, glows: &[Glow], s: f32, clip: (i32, i32), gain: f32) -> Pic {
    let mut acc = vec![0f32; (w * h) as usize];
    let mut warm = vec![0f32; (w * h) as usize];
    for g in glows {
        let (tight, wide) = if g.flame { (3.5 * s, 21.0 * s) } else { (2.2 * s, 11.0 * s) };
        let reach = (wide * 2.6) as i32;
        let (gx, gy) = (g.x - ox, g.y - oy);
        for y in (gy - reach).max(0)..(gy + reach).min(h) {
            let sy = y + oy;
            if sy < clip.0 || sy >= clip.1 {
                continue;
            }
            for x in (gx - reach).max(0)..(gx + reach).min(w) {
                let d2 = ((x - gx) * (x - gx) + (y - gy) * (y - gy)) as f32;
                let l = 0.75 * g.strength * (0.55 * (-d2 / (2.0 * tight * tight)).exp() + 0.22 * (-d2 / (2.0 * wide * wide)).exp());
                let i = (y * w + x) as usize;
                acc[i] += l;
                if g.flame {
                    warm[i] += l;
                }
            }
        }
    }
    let mut px = vec![0u32; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) as usize;
            let l = (acc[i] * gain).min(0.62);
            if l < 0.012 {
                continue;
            }
            // eight steps, dithered between them
            let t = (BAYER[(y & 3) as usize][(x & 3) as usize] as f32 + 0.5) / 16.0;
            let a = ((l * 8.0 / 0.62 + t).floor() / 8.0 * 0.62 * 255.0) as u32;
            if a == 0 {
                continue;
            }
            let c = if warm[i] > acc[i] * 0.5 { FLAME } else { BULB };
            px[i] = a.min(255) << 24 | c;
        }
    }
    Pic::of(w, h, px)
}

/// The light of `glows` on a picture's own pixels (the board and what hangs on it), in eight dithered steps: each
/// pixel brighter and a little warmer by the light falling on it, its alpha and its texture kept.
fn shine(p: &mut Pic, ox: i32, oy: i32, glows: &[Glow], s: f32) {
    let gain = glow_gain();
    let (tight, wide) = (2.5 * s, 16.0 * s);
    let reach = (wide * 2.6) as i32;
    let mut acc = vec![0f32; (p.w * p.h) as usize];
    for g in glows {
        let (gx, gy) = (g.x - ox, g.y - oy);
        for y in (gy - reach).max(0)..(gy + reach).min(p.h) {
            for x in (gx - reach).max(0)..(gx + reach).min(p.w) {
                let d2 = ((x - gx) * (x - gx) + (y - gy) * (y - gy)) as f32;
                acc[(y * p.w + x) as usize] += g.strength * (0.5 * (-d2 / (2.0 * tight * tight)).exp() + 0.16 * (-d2 / (2.0 * wide * wide)).exp());
            }
        }
    }
    for y in 0..p.h {
        for x in 0..p.w {
            let i = (y * p.w + x) as usize;
            let px = p.px[i];
            if px >> 24 == 0 {
                continue;
            }
            let l = (acc[i] * gain).min(0.8);
            let t = (BAYER[(y & 3) as usize][(x & 3) as usize] as f32 + 0.5) / 16.0;
            let q = (l * 8.0 + t).floor() / 8.0;
            if q <= 0.0 {
                continue;
            }
            // brighter by up to 70 %, the blue a little less (warm), plus a little warm light on the darkest wood
            let ch = |sh: u32, warm: f32, add: f32| ((((px >> sh) & 0xff) as f32 * (1.0 + 0.7 * q * warm) + add * q).min(255.0)) as u32;
            p.px[i] = (px & 0xff00_0000) | ch(16, 1.0, 26.0) << 16 | ch(8, 0.85, 18.0) << 8 | ch(0, 0.6, 8.0);
        }
    }
}

/// A small warm bulb hanging at (x, y) under its wire, in art pixels of `k`.
fn bulb(p: &mut Pic, x: i32, y: i32, k: i32) {
    let socket = 0xff28_3222;
    let body = 0xffff_c887;
    let side = 0xffd9_a46c;
    let core = 0xffff_f2cf;
    for (dx, dy, c) in [(0, 0, socket), (0, 1, body), (-1, 2, side), (0, 2, core), (1, 2, side), (0, 3, side)] {
        block(p, x + dx * k, y + dy * k, k, c);
    }
}

/// A straight line of `k`-wide pixels.
fn line(p: &mut Pic, (x0, y0): (i32, i32), (x1, y1): (i32, i32), k: i32, argb: u32) {
    let n = (x1 - x0).abs().max((y1 - y0).abs()).max(1);
    for i in 0..=n {
        let x = x0 + (x1 - x0) * i / n;
        let y = y0 + (y1 - y0) * i / n;
        block(p, x, y, k.max(1), argb);
    }
}

/// The garland stretched over a swag `w` wide, its columns bent down along a catenary up to `sag`.
fn swag(garland: &Pic, w: i32, sag: i32) -> Pic {
    let st = scale_to(garland, w.max(1), garland.h);
    let mut out = Pic::new(w.max(1), garland.h + sag + 1, 0);
    for x in 0..st.w {
        let u = x as f32 / (st.w - 1).max(1) as f32;
        let dy = (sag as f32 * 4.0 * u * (1.0 - u)).round() as i32;
        for y in 0..st.h {
            out.px[((y + dy) * out.w + x) as usize] = st.px[(y * st.w + x) as usize];
        }
    }
    out
}

/// Draws the layout's things on the board's face into `board` (the board's picture, its top-left at (`bx`, `by`) on the
/// screen): the garland's swags and bows, or the string with its bulbs; then the light of the bulbs on the face.
pub fn face(layout: &Layout, board: &mut Pic, bx: i32, by: i32, s: f32) {
    let mut any = false;
    for p in &layout.items {
        match *p {
            Placed::Swag { x0, x1, y, sag, k } => {
                let g = piece_pic(Piece::Garland, k);
                over(board, &swag(&g, x1 - x0, sag), x0 - bx, y - by);
                any = true;
            }
            Placed::String { x0, x1, y, span, sag, k } => {
                let span = span.max(1);
                let wire = 0xff1a_2117;
                let mut xa = x0;
                while xa < x1 {
                    let xb = (xa + span).min(x1);
                    let mut prev = (xa - bx, y - by);
                    for x in xa..=xb {
                        let u = (x - xa) as f32 / (xb - xa).max(1) as f32;
                        let pt = (x - bx, y - by + (sag as f32 * 4.0 * u * (1.0 - u)).round() as i32);
                        line(board, prev, pt, 1, wire);
                        prev = pt;
                    }
                    // a brass pin at each end of the span
                    block(board, xa - bx - k / 2, y - by - k, k, 0xffc8_a254);
                    xa = xb;
                }
                block(board, x1 - bx - k / 2, y - by - k, k, 0xffc8_a254);
                any = true;
            }
            _ => {}
        }
    }
    if !any {
        return;
    }
    // the bulbs (garland: woven in; string: under the wire) and their light on the face
    let face_glows: Vec<Glow> = layout.glows.iter().copied().filter(|g| !g.flame && g.y >= by && g.y < by + board.h).collect();
    // the flames of what stands on the board light the wood under them (a warm pool on its top edge)
    let flames: Vec<Glow> = layout.glows.iter().copied().filter(|g| g.flame && g.y < by && g.y > by - (90.0 * s) as i32).map(|g| Glow { y: by + (4.0 * s) as i32, strength: g.strength * 0.9, ..g }).collect();
    shine(board, bx, by, &flames, s);
    let k = layout.items.iter().find_map(|p| match *p {
        Placed::Swag { k, .. } | Placed::String { k, .. } => Some(k),
        _ => None,
    });
    // the bulbs light the wood and the greenery as light does: brighter and warmer, their grain and colours kept
    shine(board, bx, by, &face_glows, s);
    for g in &face_glows {
        bulb(board, g.x - bx, g.y - by - 2 * k.unwrap_or(1), k.unwrap_or(1));
    }
    // the bows go over the gathered ends
    for p in &layout.items {
        if let Placed::Sprite { piece: Piece::Bow, x, y, k } = *p {
            over(board, &piece_pic(Piece::Bow, k), x - bx, y - by);
        }
    }
}

/// The string hanging from a thin plank's lower edge (`Placed::Hang`) as a patch: the wire pinned every `span` with a
/// brass pin, sagging `sag` between pins, a bulb at a quarter and three quarters of each span with a 1-pixel warm halo
/// round it. Static: no blinking.
fn hanging(x0: i32, x1: i32, y: i32, span: i32, sag: i32, k: i32) -> Patch {
    let k = k.max(1);
    let span = span.max(1);
    let (px0, py0) = (x0 - 2 * k, y - 2 * k);
    let mut pic = Pic::of(x1 - x0 + 4 * k, sag + 9 * k, vec![0; ((x1 - x0 + 4 * k) * (sag + 9 * k)) as usize]);
    let at = |x: i32| {
        let u = ((x - x0) % span) as f32 / span as f32;
        y + (sag as f32 * 4.0 * u * (1.0 - u)).round() as i32
    };
    let wire = 0xff1a_2117;
    let mut prev = (0, y - py0);
    for x in x0..=x1 {
        let pt = (x - px0, at(x.min(x1 - 1)) - py0);
        line(&mut pic, prev, pt, k, wire);
        prev = pt;
    }
    let mut xa = x0;
    while xa <= x1 {
        block(&mut pic, xa - px0 - k / 2, y - py0 - k, k, 0xffc8_a254);
        xa += span;
    }
    let mut xa = x0;
    while xa + span <= x1 + 1 {
        for q in [span / 4, span * 3 / 4] {
            let (bx, by) = (xa + q - px0, at(xa + q) - py0);
            // the halo: a warm, half-clear ring a bulb pixel wide round the bulb (3 x 4 bulb pixels)
            for yy in by - k..by + 5 * k {
                for xx in bx - 2 * k..bx + 2 * k + k {
                    if (0..pic.w).contains(&xx) && (0..pic.h).contains(&yy) {
                        let i = (yy * pic.w + xx) as usize;
                        if pic.px[i] >> 24 < 0x70 {
                            pic.px[i] = 0x70ff_d08a;
                        }
                    }
                }
            }
            bulb(&mut pic, bx, by, k);
        }
        xa += span;
    }
    Patch { x: px0, y: py0, pic }
}

/// A picture to copy onto the screen at (`x`, `y`).
pub struct Patch {
    pub x: i32,
    pub y: i32,
    pub pic: Pic,
}

/// The pieces on the wall and on the board top, each with its light, as patches. `light_bottom`: the light stays above
/// this row (the board face's bottom).
/// `taken`: what must stay as it is (the header's text, the TV and the console, the cases): the light is cleared there
/// too, so not even a glow's edge falls on it.
pub fn patches(layout: &Layout, s: f32, light_bottom: i32, taken: &[Rect]) -> Vec<Patch> {
    let mut out: Vec<Patch> = layout.items.iter().filter_map(|p| match *p {
        Placed::Hang { x0, x1, y, span, sag, k } => Some(hanging(x0, x1, y, span, sag, k)),
        _ => None,
    }).collect();
    let pad = (30.0 * s * 2.6) as i32;
    for (i, p) in layout.items.iter().enumerate() {
        let Placed::Sprite { piece, x, y, k } = *p else { continue };
        if piece == Piece::Bow {
            continue;
        }
        let pic = piece_pic(piece, k);
        // its light: the flames over it, or (the wreath) its own ring of small lamps
        let ribbon = match layout.items.get(i.wrapping_sub(1)) {
            Some(Placed::Ribbon { nx, ny, x: rx, w: rw, y: ry, k: rk }) if *rx == x => Some((*nx, *ny, *rx, *rw, *ry, *rk)),
            _ => None,
        };
        let top = ribbon.map_or(y, |r| r.1 - k.max(1));
        let (px0, py0) = (x - pad, top - pad);
        let shadow = (4.0 * s).ceil() as i32; // room under a standing piece for its contact shadow
        let (pw, ph) = (pic.w + 2 * pad, (y + pic.h + pad).min(light_bottom.max(y + pic.h + shadow)) - py0);
        let mine: Vec<Glow> = layout
            .glows
            .iter()
            .copied()
            .filter(|g| g.x >= x - 2 && g.x <= x + pic.w + 2 && g.y >= top - 2 && g.y <= y + pic.h + 2)
            .collect();
        let mut patch = light(pw, ph, px0, py0, &mine, s, (i32::MIN, light_bottom));
        if piece == Piece::Wreath || piece == Piece::WreathSmall {
            // its shadow on the wall its own lamps light: the glow under the wreath's shape, moved down and right
            let (dx, dy) = (3 * k.max(1), 4 * k.max(1));
            for yy in 0..pic.h {
                for xx in 0..pic.w {
                    if pic.px[(yy * pic.w + xx) as usize] >> 24 == 0 {
                        continue;
                    }
                    let (tx, ty) = (x + xx + dx - px0, y + yy + dy - py0);
                    if tx < patch.w && ty < patch.h {
                        let q = &mut patch.px[(ty * patch.w + tx) as usize];
                        let a = (*q >> 24) * 45 / 100;
                        *q = a << 24 | (*q & 0xff_ffff);
                    }
                }
            }
        }
        // not a pixel of light on what is taken: the light thins out over `fade` pixels before it and is gone on it (no
        // straight cut through a glow); the piece itself is never in what is taken
        let fade = (12.0 * s).max(4.0);
        let near: Vec<Rect> = taken.iter().copied().filter(|t| t.intersects(&Rect::new(px0 - fade as i32, py0 - fade as i32, patch.w + 2 * fade as i32, patch.h + 2 * fade as i32))).collect();
        if !near.is_empty() {
            for yy in 0..patch.h {
                for xx in 0..patch.w {
                    let i = (yy * patch.w + xx) as usize;
                    let a = patch.px[i] >> 24;
                    if a == 0 {
                        continue;
                    }
                    let (sx, sy) = (px0 + xx, py0 + yy);
                    let d = near
                        .iter()
                        .map(|t| {
                            let dx = (t.x - sx).max(sx - (t.right() - 1)).max(0);
                            let dy = (t.y - sy).max(sy - (t.bottom() - 1)).max(0);
                            ((dx * dx + dy * dy) as f32).sqrt()
                        })
                        .fold(f32::MAX, f32::min);
                    if d < fade {
                        let k = d / fade;
                        patch.px[i] = ((a as f32 * k) as u32) << 24 | (patch.px[i] & 0xff_ffff);
                    }
                }
            }
        }
        if let Some((nx, ny, rx, rw, ry, rk)) = ribbon {
            let red = 0xff9c_1a1f;
            let dark = 0xff6a_1216;
            line(&mut patch, (nx - px0, ny - py0), (rx + rw * 36 / 100 - px0, ry + 3 * rk - py0), rk.max(1), red);
            line(&mut patch, (nx - px0, ny - py0), (rx + rw * 64 / 100 - px0, ry + 3 * rk - py0), rk.max(1), dark);
            block(&mut patch, nx - px0 - rk / 2, ny - py0 - rk, rk.max(2), 0xffbf_a87f);
        }
        if piece != Piece::Wreath && piece != Piece::WreathSmall {
            // a soft contact shadow where it stands: a flat dark ellipse under its foot
            let (fx0, fx1) = (x - px0 + pic.w / 10, x - px0 + pic.w * 9 / 10);
            let (cx, rx) = ((fx0 + fx1) as f32 / 2.0, ((fx1 - fx0) as f32 / 2.0).max(1.0));
            let foot = y - py0 + pic.h;
            for dy in -1..shadow {
                let yy = foot + dy;
                if yy < 0 || yy >= patch.h {
                    continue;
                }
                let ry = 1.0 - (dy.max(0) as f32 / shadow as f32);
                for xx in fx0.max(0)..fx1.min(patch.w) {
                    let u = (xx as f32 - cx) / rx;
                    let a = ((1.0 - u * u).max(0.0) * ry * 110.0) as u32;
                    let q = &mut patch.px[(yy * patch.w + xx) as usize];
                    if a > *q >> 24 {
                        *q = a << 24;
                    }
                }
            }
        }
        over(&mut patch, &pic, x - px0, y - py0);
        if piece == Piece::Wreath || piece == Piece::WreathSmall {
            for g in &mine {
                block(&mut patch, g.x - px0, g.y - py0, k.max(1), 0xffff_f0c8);
            }
        }
        // only the part with something to paint is kept and copied
        if let Some((x0, y0, x1, y1)) = visible(&patch) {
            let mut px = Vec::with_capacity(((x1 - x0) * (y1 - y0)) as usize);
            for yy in y0..y1 {
                px.extend_from_slice(&patch.px[(yy * patch.w + x0) as usize..(yy * patch.w + x1) as usize]);
            }
            out.push(Patch { x: px0 + x0, y: py0 + y0, pic: Pic::of(x1 - x0, y1 - y0, px) });
        }
    }
    out
}

/// The box of a picture's pixels that aren't clear (x0, y0, x1, y1), None when all are.
fn visible(p: &Pic) -> Option<(i32, i32, i32, i32)> {
    let (mut x0, mut y0, mut x1, mut y1) = (p.w, p.h, 0, 0);
    for y in 0..p.h {
        for x in 0..p.w {
            if p.px[(y * p.w + x) as usize] >> 24 != 0 {
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
            }
        }
    }
    (x0 < x1).then_some((x0, y0, x1, y1))
}
