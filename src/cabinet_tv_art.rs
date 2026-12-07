//! Portable cabinet TV body, CRT glass and composition; no file lookups or worker ownership.
use crate::cabinet_art::Pic;
use crate::image::Image;
use crate::system_art::Sprite;
use std::time::Duration;

/// The crossfade from one game's picture to the next.
pub const FADE: Duration = Duration::from_millis(220);
/// Screens kept, by game and size.
pub const KEEP: usize = 12;
/// The glass's marker colour in `tv.png`.
pub(crate) const GLASS: u32 = 0xff00ff;
/// The glass where there is no picture (yet): a dark, slightly green-grey tube.
pub const TUBE: u32 = 0x1c211e;

const PNG: &[u8] = include_bytes!("../assets/media/tv/tv.png");

/// The TV's picture as drawn: `body` with the glass marked, `glass` its bounding box (x, y, w, h).
pub struct Template {
    pub body: Sprite,
    pub glass: (i32, i32, i32, i32),
}

pub fn template() -> &'static Template {
    static T: std::sync::OnceLock<Template> = std::sync::OnceLock::new();
    T.get_or_init(|| template_of(PNG))
}

/// A TV's picture read from its PNG, its glass the box of the marker colour.
fn template_of(png: &[u8]) -> Template {
    let body = crate::system_art::decode(png).unwrap_or(Sprite { w: 1, h: 1, px: vec![0] });
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, -1, -1);
    for y in 0..body.h as i32 {
        for x in 0..body.w as i32 {
            if is_glass(body.px[(y * body.w as i32 + x) as usize]) {
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
            }
        }
    }
    let glass = if x1 < 0 { (0, 0, 0, 0) } else { (x0, y0, x1 - x0 + 1, y1 - y0 + 1) };
    Template { body, glass }
}

/// Which TV stands in the Cabinet: one of the console's era (0.9, 04.12.2026), today's for the rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TvModel {
    /// `tv.png`: arcade boards, ports, computers, anything without one era.
    Today,
    /// The 8- and 16-bit consoles' living-room set, walnut wood.
    Wood80s,
    /// The 32- and 64-bit generation's black CRT.
    Black90s,
    /// The 2000s' silver CRT.
    Silver2000s,
}

impl TvModel {
    /// The TV for a game of `system` (its picture's id, `system_art::picture_id`, so aliases go with their console;
    /// the folder names other front ends use too, `gc`, `sg1000`, `32x`, `jaguar`, `tg-cd`).
    pub fn of(system: &str) -> TvModel {
        match crate::system_art::picture_id(system) {
            "atari2600" | "atari5200" | "atari7800" | "colecovision" | "intellivision" | "vectrex" | "sg-1000" | "sg1000" | "nes" | "fds"
            | "mastersystem" | "pcengine" | "pcenginecd" | "tg-cd" | "turbografx16" | "supergrafx" | "megadrive" | "segacd" | "snes" | "neogeo" => TvModel::Wood80s,
            "sega32x" | "32x" | "3do" | "atarijaguar" | "jaguar" | "psx" | "ps1" | "playstation" | "saturn" | "n64" | "neocd" | "virtualboy" | "dreamcast" => TvModel::Black90s,
            "ps2" | "gamecube" | "gc" | "ngc" | "xbox" | "wii" | "ps3" | "wiiu" => TvModel::Silver2000s,
            _ => TvModel::Today,
        }
    }

    /// Its picture: today's is 81 x 71, the era models twice as dense (`tv-*-hd.png`, drawn at half the scale).
    pub fn template(self) -> &'static Template {
        static T: std::sync::OnceLock<[Template; 3]> = std::sync::OnceLock::new();
        let era = T.get_or_init(|| {
            [
                template_of(include_bytes!("../assets/media/tv/tv-wood80s-hd.png")),
                template_of(include_bytes!("../assets/media/tv/tv-black90s-hd.png")),
                template_of(include_bytes!("../assets/media/tv/tv-silver2000s-hd.png")),
            ]
        });
        match self {
            TvModel::Today => template(),
            TvModel::Wood80s => &era[0],
            TvModel::Black90s => &era[1],
            TvModel::Silver2000s => &era[2],
        }
    }
}

/// `model`'s TV in the box today's TV takes at `f` screen pixels a template pixel (`body`): as large as fits in it
/// with its own shape (the era models are wider: their aspect 1.12-1.23 against today's 1.14), so the case and the
/// console beside it keep their room. The app sets it at the box's bottom, in its middle.
pub fn body_for(model: TvModel, f: f32) -> Body {
    if model == TvModel::Today {
        return body(f);
    }
    let today = &template().body;
    let (bw, bh) = ((today.w as f32 * f).round(), (today.h as f32 * f).round());
    let t = model.template();
    let k = (bw / t.body.w as f32).min(bh / t.body.h as f32);
    body_of(t, k, true)
}

fn is_glass(p: u32) -> bool {
    p >> 24 != 0 && p & 0xffffff == GLASS
}

/// The TV `f` screen pixels a template pixel (nearest): its body with the glass as the dark tube, and a mask of the
/// glass (true where the screen shows) over the glass's box, scaled the same way.
pub struct Body {
    pub pic: Pic,
    /// The glass's box on `pic`.
    pub glass: (i32, i32, i32, i32),
    /// `glass.2 * glass.3` entries: whether that pixel of the box is glass.
    pub mask: Vec<bool>,
    /// A handheld's glass as it stands in its picture, its corners in the glass's box (`glass_quad`): the picture is laid
    /// into it tilted as the handheld is (`lcd_in`). None for the TV and for a glass in two parts (the DS's screens).
    pub quad: Option<Quad>,
    /// For a tilted glass (`quad`): for each pixel of the glass's box, the pixel of a straight picture of the box's size
    /// that shows there (`warp_map`), so a live picture (the showcase's) tilts with it as the still does.
    pub warp: Option<Vec<u32>>,
}

/// For each pixel of a `w` x `h` box with a glass of corners `q`, the index of the pixel of a straight `w` x `h` picture
/// that shows there: the picture laid into the glass in perspective, as [`lcd_in`] lays the still.
pub fn warp_map(w: i32, h: i32, q: Quad) -> Option<Vec<u32>> {
    let inv = invert3(&square_to_quad(&q))?;
    let (w, h) = (w.max(1), h.max(1));
    let mut map = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let z = inv[6] * px + inv[7] * py + inv[8];
            let (u, v) = if z.abs() < 1e-9 { (0.0, 0.0) } else { ((inv[0] * px + inv[1] * py + inv[2]) / z, (inv[3] * px + inv[4] * py + inv[5]) / z) };
            let sx = ((u.clamp(0.0, 1.0) * w as f32) as i32).min(w - 1);
            let sy = ((v.clamp(0.0, 1.0) * h as f32) as i32).min(h - 1);
            map.push((sy * w + sx) as u32);
        }
    }
    Some(map)
}

/// `src` (a straight picture of the glass box's size) laid into the tilted glass through `map` ([`warp_map`]).
pub fn warp_with(src: &Pic, map: &[u32]) -> Pic {
    let mut out = Pic::new(src.w, src.h, 0);
    if map.len() == out.px.len() {
        for (o, &i) in out.px.iter_mut().zip(map) {
            *o = src.px.get(i as usize).copied().unwrap_or(0);
        }
    }
    out
}

/// A glass's four corners in its box, top left, top right, bottom right, bottom left (box pixels).
pub type Quad = [(i32, i32); 4];

/// The four corners of a glass of one piece, as it stands in its picture (tilted, in perspective), top left first and
/// clockwise. None when the glass is in more than one piece (the DS's two screens) or too small.
pub fn glass_quad(mask: &[bool], w: i32, h: i32) -> Option<Quad> {
    let at = |x: i32, y: i32| x >= 0 && y >= 0 && x < w && y < h && mask[(y * w + x) as usize];
    let total = mask.iter().filter(|m| **m).count();
    if total < 16 {
        return None;
    }
    // One piece: everything reached from the first glass pixel.
    let first = mask.iter().position(|m| *m)? as i32;
    let mut seen = vec![false; mask.len()];
    let mut stack = vec![(first % w, first / w)];
    seen[first as usize] = true;
    let mut reached = 0usize;
    while let Some((x, y)) = stack.pop() {
        reached += 1;
        for (nx, ny) in [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)] {
            if at(nx, ny) && !seen[(ny * w + nx) as usize] {
                seen[(ny * w + nx) as usize] = true;
                stack.push((nx, ny));
            }
        }
    }
    if reached * 10 < total * 9 {
        return None;
    }
    // How the glass is turned: the slope of its top edge (the topmost glass pixel of each column across its middle).
    let cols: Vec<(f32, f32)> = (w / 5..w * 4 / 5).filter_map(|x| (0..h).find(|&y| at(x, y)).map(|y| (x as f32, y as f32))).collect();
    let angle = if cols.len() >= 4 {
        let n = cols.len() as f32;
        let (mx, my) = (cols.iter().map(|p| p.0).sum::<f32>() / n, cols.iter().map(|p| p.1).sum::<f32>() / n);
        let (sxy, sxx) = cols.iter().fold((0.0, 0.0), |(a, b), p| (a + (p.0 - mx) * (p.1 - my), b + (p.0 - mx) * (p.0 - mx)));
        (sxy / sxx.max(1e-6)).atan()
    } else {
        0.0
    };
    let (sin, cos) = angle.sin_cos();
    // Turned back straight, its corners are where x + y and x - y are least and most (pixel corners, so a one-pixel
    // edge keeps its width).
    let (mut best, mut corner) = ([f32::MAX, f32::MIN, f32::MIN, f32::MAX], [(0.0f32, 0.0f32); 4]);
    for y in 0..h {
        for x in 0..w {
            if !at(x, y) {
                continue;
            }
            for (px, py) in [(x, y), (x + 1, y), (x, y + 1), (x + 1, y + 1)] {
                let (fx, fy) = (px as f32, py as f32);
                let (rx, ry) = (fx * cos + fy * sin, -fx * sin + fy * cos);
                let (sum, diff) = (rx + ry, rx - ry);
                if sum < best[0] { (best[0], corner[0]) = (sum, (fx, fy)); }
                if diff > best[1] { (best[1], corner[1]) = (diff, (fx, fy)); }
                if sum > best[2] { (best[2], corner[2]) = (sum, (fx, fy)); }
                if diff < best[3] { (best[3], corner[3]) = (diff, (fx, fy)); }
            }
        }
    }
    Some(corner.map(|(x, y)| (x.round() as i32, y.round() as i32)))
}

/// The projective map from the unit square to `q` (Heckbert): (u, v) in 0..1 to box pixels. Row-major 3x3.
fn square_to_quad(q: &Quad) -> [f32; 9] {
    let [(x0, y0), (x1, y1), (x2, y2), (x3, y3)] = q.map(|(x, y)| (x as f32, y as f32));
    let (sx, sy) = (x0 - x1 + x2 - x3, y0 - y1 + y2 - y3);
    if sx.abs() < 1e-6 && sy.abs() < 1e-6 {
        return [x1 - x0, x2 - x1, x0, y1 - y0, y2 - y1, y0, 0.0, 0.0, 1.0];
    }
    let (dx1, dx2, dy1, dy2) = (x1 - x2, x3 - x2, y1 - y2, y3 - y2);
    let den = dx1 * dy2 - dx2 * dy1;
    let g = (sx * dy2 - dx2 * sy) / den;
    let h = (dx1 * sy - sx * dy1) / den;
    [x1 - x0 + g * x1, x3 - x0 + h * x3, x0, y1 - y0 + g * y1, y3 - y0 + h * y3, y0, g, h, 1.0]
}

fn invert3(m: &[f32; 9]) -> Option<[f32; 9]> {
    let [a, b, c, d, e, f, g, h, i] = *m;
    let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    if det.abs() < 1e-9 {
        return None;
    }
    let k = 1.0 / det;
    Some([(e * i - f * h) * k, (c * h - b * i) * k, (b * f - c * e) * k, (f * g - d * i) * k, (a * i - c * g) * k, (c * d - a * f) * k, (d * h - e * g) * k, (b * g - a * h) * k, (a * e - b * d) * k])
}

/// [`lcd`] laid into a tilted glass `q` (its corners in the `w` x `h` box, `glass_quad`): the picture cut to the glass's
/// own shape and mapped onto it in perspective, so it tilts with the handheld (04.12.2026, on the RG Rotate: the
/// GBA stood tilted, its game sat straight in the glass). Outside the glass the tube.
pub fn lcd_in(img: &Image, w: i32, h: i32, q: Quad) -> Pic {
    let (w, h) = (w.max(1), h.max(1));
    let mut out = Pic::new(w, h, 0xff00_0000 | TUBE);
    let Some(inv) = invert3(&square_to_quad(&q)) else { return lcd(img, w, h) };
    if img.w == 0 || img.h == 0 {
        return out;
    }
    let len = |a: (i32, i32), b: (i32, i32)| ((a.0 - b.0) as f32).hypot((a.1 - b.1) as f32);
    let (qw, qh) = ((len(q[0], q[1]) + len(q[3], q[2])) / 2.0, (len(q[0], q[3]) + len(q[1], q[2])) / 2.0);
    // The part of the picture the glass shows: as much as fills its own shape, from the middle.
    let (iw, ih) = (img.w as f32, img.h as f32);
    let k = (qw.max(1.0) / iw).max(qh.max(1.0) / ih);
    let (cw, ch) = (qw.max(1.0) / k, qh.max(1.0) / k);
    let (ox, oy) = ((iw - cw) / 2.0, (ih - ch) / 2.0);
    for y in 0..h {
        for x in 0..w {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let z = inv[6] * px + inv[7] * py + inv[8];
            if z.abs() < 1e-9 {
                continue;
            }
            // Clamped: every pixel of the glass shows the picture (its mask cuts off the rest, `show`); a window here
            // left a dark notch along the Game Gear's top edge.
            let (u, v) = ((inv[0] * px + inv[1] * py + inv[2]) / z, (inv[3] * px + inv[4] * py + inv[5]) / z);
            let sx = ((ox + u.clamp(0.0, 1.0) * cw) as u32).min(img.w - 1);
            let sy = ((oy + v.clamp(0.0, 1.0) * ch) as u32).min(img.h - 1);
            let p = img.px[(sy * img.w + sx) as usize] & 0xff_ffff;
            out.px[(y * w + x) as usize] = 0xff00_0000 | crate::gfx::mix(p, 0x101010, 20);
        }
    }
    out
}

pub fn body(f: f32) -> Body {
    body_of(template(), f, false)
}

/// [`body`] of the TV template `t` at `f`: nearest from one screen pixel a template pixel up (with `area` only at whole
/// factors: at 1.16 or 1.63 nearest drew the wood TV's thin grille lines one and two pixels wide by turns, uneven bands);
/// otherwise each screen pixel is the mean of the template pixels it covers, each weighed by how much of it it covers (the glass counted as the dark
/// tube), and is glass where most of its area is, so a fine model drawn small neither shimmers nor shows the marker
/// colour at the glass's rim. The glass's box is the one of the screen pixels found glass (a rounded
/// box left a glass column outside it, a dark strip along the game).
pub(super) fn body_of(t: &Template, f: f32, area: bool) -> Body {
    let s = &t.body;
    let (w, h) = (((s.w as f32 * f).round() as i32).max(1), ((s.h as f32 * f).round() as i32).max(1));
    let mut pic = Pic::new(w, h, 0);
    let mut glassy = vec![false; (w * h) as usize];
    if f >= 1.0 && !(area && f.fract() != 0.0) {
        for y in 0..h {
            for x in 0..w {
                let sx = ((x as f32 / f) as u32).min(s.w - 1);
                let sy = ((y as f32 / f) as u32).min(s.h - 1);
                let p = s.px[(sy * s.w + sx) as usize];
                let g = is_glass(p);
                pic.px[(y * w + x) as usize] = if g { 0xff00_0000 | TUBE } else { p };
                glassy[(y * w + x) as usize] = g;
            }
        }
    } else {
        // The template pixels a screen pixel covers along one axis, with the part of each it covers (over one screen pixel a
        // template pixel: one, or two at its edges, so the inside stays sharp).
        let span = |i: i32, n: u32| -> Vec<(u32, f32)> {
            let (a, b) = (i as f32 / f, (i + 1) as f32 / f);
            let (lo, hi) = ((a.floor() as u32).min(n - 1), (b.ceil() as u32).clamp(1, n));
            (lo..hi.max(lo + 1)).map(|k| (k, (b.min(k as f32 + 1.0) - a.max(k as f32)).max(0.0))).filter(|(_, c)| *c > 0.0).collect()
        };
        let cols: Vec<_> = (0..w).map(|x| span(x, s.w)).collect();
        for y in 0..h {
            let rows = span(y, s.h);
            for x in 0..w {
                let (mut sum, mut area, mut solid, mut lit) = ([0f32; 3], 0f32, 0f32, 0f32);
                for &(sy, cy) in &rows {
                    for &(sx, cx) in &cols[x as usize] {
                        let c = cy * cx;
                        area += c;
                        let p = s.px[(sy * s.w + sx) as usize];
                        if p >> 24 < 128 {
                            continue;
                        }
                        solid += c;
                        let rgb = if is_glass(p) {
                            lit += c;
                            TUBE
                        } else {
                            p & 0xff_ffff
                        };
                        sum = [sum[0] + c * (rgb >> 16 & 255) as f32, sum[1] + c * (rgb >> 8 & 255) as f32, sum[2] + c * (rgb & 255) as f32];
                    }
                }
                if area > 0.0 && solid * 2.0 >= area {
                    let ch = |v: f32| ((v / solid).round() as u32).min(255);
                    pic.px[(y * w + x) as usize] = 0xff00_0000 | ch(sum[0]) << 16 | ch(sum[1]) << 8 | ch(sum[2]);
                    glassy[(y * w + x) as usize] = lit * 2.0 >= area;
                }
            }
        }
    }
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, -1, -1);
    for y in 0..h {
        for x in 0..w {
            if glassy[(y * w + x) as usize] {
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
            }
        }
    }
    if x1 < 0 {
        // No glass at this size: a one-pixel one in the template's place, so the picture has somewhere to go.
        let (gx, gy, _, _) = t.glass;
        (x0, y0) = (((gx as f32 * f) as i32).min(w - 1), ((gy as f32 * f) as i32).min(h - 1));
        (x1, y1) = (x0, y0);
    }
    let glass = (x0, y0, x1 - x0 + 1, y1 - y0 + 1);
    let mask = (0..glass.3).flat_map(|y| (0..glass.2).map(move |x| (x, y))).map(|(x, y)| glassy[((y0 + y) * w + x0 + x) as usize]).collect();
    Body { pic, glass, mask, quad: None, warp: None }
}

/// A handheld standing in the TV's place, `w` x `h` at most (the TV's own size: the frame stays the same): its plain
/// picture (`sprite`, `system_art`) scaled to fit (nearest, bottom and middle), with its display as the glass: found by
/// filling out from `seeds` (parts of the picture's width and height, `insert_scene::plain_display`) within `fuzz`, as
/// the handheld power-on finds it, and lit in `light` (0xRRGGBB) where no picture is yet. The picture goes onto the
/// glass as onto the TV's (`show`). None when the picture has no display there or no room.
pub fn handheld_body(sprite: &Sprite, seeds: &[(f32, f32)], fuzz: u32, light: u32, w: i32, h: i32) -> Option<Body> {
    let (sw, sh) = (sprite.w as i32, sprite.h as i32);
    if sw == 0 || sh == 0 || w <= 0 || h <= 0 {
        return None;
    }
    let at = seeds.iter().map(|&(x, y)| (x * sw as f32, y * sh as f32));
    let own = crate::insert_rig::display_mask(&sprite.px, sw as usize, sh as usize, at, fuzz);
    // One pixel more all round, as the power-on lights it (`insert_rig::lit_pixels`): the glass's soft edge too.
    let on = |x: i32, y: i32| x >= 0 && y >= 0 && x < sw && y < sh && own[(y * sw + x) as usize];
    let glass_at = |x: i32, y: i32| {
        let solid = sprite.px[(y * sw + x) as usize] >> 24 == 255;
        solid && (on(x, y) || on(x - 1, y) || on(x + 1, y) || on(x, y - 1) || on(x, y + 1))
    };
    let f = (w as f32 / sw as f32).min(h as f32 / sh as f32);
    let (pw, ph) = (((sw as f32 * f).floor() as i32).max(1), ((sh as f32 * f).floor() as i32).max(1));
    let mut pic = Pic::new(pw, ph, 0);
    let mut glass_px = vec![false; (pw * ph) as usize];
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, -1, -1);
    for y in 0..ph {
        let sy = ((y as f32 / f) as i32).min(sh - 1);
        for x in 0..pw {
            let sx = ((x as f32 / f) as i32).min(sw - 1);
            let p = sprite.px[(sy * sw + sx) as usize];
            let i = (y * pw + x) as usize;
            if glass_at(sx, sy) {
                glass_px[i] = true;
                pic.px[i] = 0xff00_0000 | crate::gfx::mix(light & 0xff_ffff, p & 0xff_ffff, 40);
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
            } else {
                pic.px[i] = p;
            }
        }
    }
    if x1 < 0 {
        return None;
    }
    let glass = (x0, y0, x1 - x0 + 1, y1 - y0 + 1);
    let mut mask = vec![false; (glass.2 * glass.3) as usize];
    for y in 0..glass.3 {
        for x in 0..glass.2 {
            mask[(y * glass.2 + x) as usize] = glass_px[((glass.1 + y) * pw + glass.0 + x) as usize];
        }
    }
    let quad = glass_quad(&mask, glass.2, glass.3);
    let warp = quad.and_then(|q| warp_map(glass.2, glass.3, q));
    Some(Body { pic, glass, mask, quad, warp })
}

/// A handheld's display look over `img`, `w` x `h`: the picture cut to fill the glass (its middle kept), sharp and
/// flat, a touch dimmer than a lit tube (an LCD, not a CRT: no curve, no scanlines).
pub fn lcd(img: &Image, w: i32, h: i32) -> Pic {
    let (w, h) = (w.max(1), h.max(1));
    let mut out = Pic::new(w, h, 0xff00_0000 | TUBE);
    if img.w == 0 || img.h == 0 {
        return out;
    }
    let (iw, ih) = (img.w as f32, img.h as f32);
    let k = (w as f32 / iw).max(h as f32 / ih);
    let (cw, ch) = (w as f32 / k, h as f32 / k);
    let (ox, oy) = ((iw - cw) / 2.0, (ih - ch) / 2.0);
    for y in 0..h {
        let sy = ((oy + (y as f32 + 0.5) / k) as u32).min(img.h - 1);
        for x in 0..w {
            let sx = ((ox + (x as f32 + 0.5) / k) as u32).min(img.w - 1);
            let p = img.px[(sy * img.w + sx) as usize] & 0xff_ffff;
            out.px[(y * w + x) as usize] = 0xff00_0000 | crate::gfx::mix(p, 0x101010, 20);
        }
    }
    out
}

/// The CRT look over `img`, `w` x `h`: the picture cut to fill the glass (its middle kept), on a slightly curved tube
/// (the corners pulled in), scanlines every second row, darker towards the rim, a warm tint and a soft glow.
pub fn crt(img: &Image, w: i32, h: i32) -> Pic {
    let (w, h) = (w.max(1), h.max(1));
    let mut out = Pic::new(w, h, 0xff00_0000 | TUBE);
    if img.w == 0 || img.h == 0 {
        return out;
    }
    // The part of the picture the glass shows: as much as fills it, from the middle.
    let (iw, ih) = (img.w as f32, img.h as f32);
    let k = (w as f32 / iw).max(h as f32 / ih);
    let (cw, ch) = (w as f32 / k, h as f32 / k);
    let (ox, oy) = ((iw - cw) / 2.0, (ih - ch) / 2.0);
    // Bilinear sample of the picture at (u, v) in 0..1 of the cut.
    let sample = |u: f32, v: f32| -> (f32, f32, f32) {
        let x = (ox + u * cw - 0.5).clamp(0.0, iw - 1.0);
        let y = (oy + v * ch - 0.5).clamp(0.0, ih - 1.0);
        let (x0, y0) = (x as u32, y as u32);
        let (x1, y1) = ((x0 + 1).min(img.w - 1), (y0 + 1).min(img.h - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let px = |x: u32, y: u32| img.px[(y * img.w + x) as usize];
        let ch = |p: u32, s: u32| ((p >> s) & 0xff) as f32;
        let mut c = [0.0f32; 3];
        for (i, s) in [16u32, 8, 0].into_iter().enumerate() {
            let top = ch(px(x0, y0), s) * (1.0 - fx) + ch(px(x1, y0), s) * fx;
            let bot = ch(px(x0, y1), s) * (1.0 - fx) + ch(px(x1, y1), s) * fx;
            c[i] = top * (1.0 - fy) + bot * fy;
        }
        (c[0], c[1], c[2])
    };
    // Scanlines at the picture's own scale on a big screen, every second screen row on a small one.
    let line = ((h as f32 / 120.0).round() as i32).max(1);
    let mut lit = vec![(0.0f32, 0.0f32, 0.0f32); (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            // -1..1 across the glass, then the barrel: further out is pulled in a little more.
            let (nx, ny) = (2.0 * (x as f32 + 0.5) / w as f32 - 1.0, 2.0 * (y as f32 + 0.5) / h as f32 - 1.0);
            let r2 = nx * nx + ny * ny;
            let bend = 1.0 + 0.045 * r2;
            let (bx, by) = (nx * bend, ny * bend);
            if bx.abs() > 1.0 || by.abs() > 1.0 {
                continue;
            }
            let (r, g, b) = sample((bx + 1.0) / 2.0, (by + 1.0) / 2.0);
            let scan = if (y / line) % 2 == 1 { 0.74 } else { 1.0 };
            let vignette = (1.0 - 0.30 * r2.min(2.0) / 2.0).max(0.55);
            let k = scan * vignette;
            // A warm tube: a little more red, a little less blue.
            lit[(y * w + x) as usize] = (r * k * 1.04, g * k, b * k * 0.90);
        }
    }
    // The glow: each pixel takes a fifth of its neighbours' light (a 3 x 3 box), so bright parts bleed softly.
    for y in 0..h {
        for x in 0..w {
            let (mut sr, mut sg, mut sb, mut n) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                let (xx, yy) = (x + dx, y + dy);
                if xx >= 0 && yy >= 0 && xx < w && yy < h {
                    let (r, g, b) = lit[(yy * w + xx) as usize];
                    (sr, sg, sb, n) = (sr + r, sg + g, sb + b, n + 1.0);
                }
            }
            let (r, g, b) = lit[(y * w + x) as usize];
            let glow = |c: f32, s: f32| (c * 0.85 + s / n.max(1.0) * 0.25).min(255.0) as u32;
            let tube = |c: u32, t: u32| c.max(t / 2);
            let rgb = tube(glow(r, sr), TUBE >> 16 & 0xff) << 16 | tube(glow(g, sg), TUBE >> 8 & 0xff) << 8 | tube(glow(b, sb), TUBE & 0xff);
            out.px[(y * w + x) as usize] = 0xff00_0000 | rgb;
        }
    }
    out
}

/// The screen of a game with no picture at all (or of a system's box): its console's pixel art on the dark tube,
/// through the same CRT look, so the TV never stands there blank.
pub fn console_screen(system: &str, w: i32, h: i32) -> Option<Pic> {
    let s = crate::system_art::get(system)?;
    // A 4:3 picture, the console about half its height, as a menu would show it.
    let (iw, ih) = (160u32, 120u32);
    let mut img = Image {
        w: iw,
        h: ih,
        px: vec![0x14191a; (iw * ih) as usize],
    };
    let f = (ih as f32 * 0.55 / s.h as f32).min(iw as f32 * 0.6 / s.w as f32);
    let (sw, sh) = ((s.w as f32 * f) as u32, (s.h as f32 * f) as u32);
    let (ox, oy) = ((iw - sw.min(iw)) / 2, (ih - sh.min(ih)) / 2);
    for y in 0..sh.min(ih) {
        for x in 0..sw.min(iw) {
            let p = s.px[(((y as f32 / f) as u32).min(s.h - 1) * s.w + ((x as f32 / f) as u32).min(s.w - 1)) as usize];
            if p >> 24 != 0 {
                img.px[((oy + y) * iw + ox + x) as usize] = p & 0xffffff;
            }
        }
    }
    Some(crt(&img, w, h))
}

/// The TV's size for a screen: `f` (screen pixels a template pixel) or None when there is no room for it. It stands
/// on the top board in `room` = (width beside the case out of the shelf, height of the showcase); below 60 px of glass
/// height (a 640 x 480 screen with a tall case out) it is left out rather than shown as a smudge.
pub fn scale_for(room_w: i32, room_h: i32, wanted: f32) -> Option<f32> {
    let t = template();
    let (tw, th) = (t.body.w as f32, t.body.h as f32);
    let f = wanted.min(room_w as f32 / tw).min(room_h as f32 / th);
    let glass_h = t.glass.3 as f32 * f;
    (glass_h >= 60.0).then_some(f)
}

/// Copies `screen` (the glass box's size) into the glass of `body` at `alpha` (0-255) over what is there.
pub fn show(body: &mut Pic, glass: (i32, i32, i32, i32), mask: &[bool], screen: &Pic, alpha: u32) {
    if alpha == 0 {
        return;
    }
    let alpha = alpha.min(255);
    let (gx, gy, gw, gh) = glass;
    let rw = gw.min(screen.w);
    let rh = gh.min(screen.h);
    if rw <= 0 || rh <= 0 {
        return;
    }
    body.changed();
    let bw = body.w;
    let bh = body.h;
    let sw = screen.w as usize;
    let gwu = gw as usize;
    let bwu = bw as usize;
    let y0 = (-gy).max(0);
    let y1 = rh.min(bh - gy);
    let x0 = (-gx).max(0);
    let x1 = rw.min(bw - gx);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    if alpha == 255 {
        for y in y0..y1 {
            let mrow = &mask[y as usize * gwu..];
            let srow = &screen.px[y as usize * sw..];
            let drow = &mut body.px[(gy + y) as usize * bwu..];
            for x in x0..x1 {
                if mrow[x as usize] {
                    drow[(gx + x) as usize] = 0xff00_0000 | (srow[x as usize] & 0x00ff_ffff);
                }
            }
        }
    } else {
        for y in y0..y1 {
            let mrow = &mask[y as usize * gwu..];
            let srow = &screen.px[y as usize * sw..];
            let drow = &mut body.px[(gy + y) as usize * bwu..];
            for x in x0..x1 {
                if !mrow[x as usize] {
                    continue;
                }
                let idx = (gx + x) as usize;
                let s = srow[x as usize] & 0x00ff_ffff;
                let d = drow[idx];
                let da = d >> 24;
                let out = if da == 0 { s } else { crate::gfx::mix(d & 0x00ff_ffff, s, alpha) };
                drow[idx] = da.max(alpha) << 24 | out;
            }
        }
    }
}
