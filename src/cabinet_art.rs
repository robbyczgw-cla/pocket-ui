//! Painting for the Cabinet look (`cabinet`): the wooden cabinet, the cases' spines and fronts, a case turning
//! towards you, and the cartridge or disc going into the console. Everything is drawn here in code; the only
//! pictures are the user's own box art and the console sprites of `system_art`.
//!
//! Spines and fronts are made once per game and kept (`app_cabinet.rs`); a frame copies them, so only the
//! case being turned is drawn pixel by pixel.

use crate::cabinet::{ink_on, luma, Size, BOARD};
use crate::gfx::{avg4, mix, Canvas};
use crate::image::Image;
use crate::system_art::Sprite;
use crate::text::{Face, Text};
use std::rc::Rc;

/// A picture with straight alpha, 0xAARRGGBB.
///
/// Painted natively at `n` = 2 (docs/dev/native-paint.md) a picture keeps a half copy for each of the four places it
/// can sit within a screen pixel (`half`), made the first time it is drawn there: a blit then reads one value per screen
/// pixel instead of four. The copy is dropped when a method of `Pic` changes it and is not cloned; code that writes
/// `px` itself does so before the picture is first drawn (making it), as everywhere today.
pub struct Pic {
    pub w: i32,
    pub h: i32,
    pub px: Vec<u32>,
    half: [std::sync::OnceLock<Vec<u32>>; 4],
    ground_shadow: std::sync::OnceLock<Option<(i32, i32, i32)>>,
}

impl Clone for Pic {
    fn clone(&self) -> Pic {
        Pic::of(self.w, self.h, self.px.clone())
    }
}

const OPAQUE: u32 = 0xff00_0000;

/// In a half copy (`Pic::half`): all four design pixels see-through (the screen pixel stays), and some solid and some
/// not (worked out from the four). Solid pixels keep their mean; four identical translucent pixels keep that
/// pixel too, so a flat film needs one alpha blend, not four identical ones.
const HALF_CLEAR: u32 = 0;
const HALF_MIXED: u32 = 0x0100_0000;

impl Pic {
    pub fn image_bytes(&self, reserve: bool) -> usize {
        // The four possible offsets together occupy (w + 1) * (h + 1) cells. Reserve
        // them on admission so later draws cannot push the cache over its budget.
        let half = if reserve {
            (self.w as usize + 1) * (self.h as usize + 1)
        } else {
            self.half.iter().filter_map(|h| h.get()).map(Vec::capacity).sum()
        };
        (self.px.capacity() + half) * 4
    }

    pub fn new(w: i32, h: i32, argb: u32) -> Pic {
        let (w, h) = (w.max(1), h.max(1));
        Pic::of(w, h, vec![argb; (w * h) as usize])
    }

    /// The picture `w` x `h` of `px` (row by row, `w * h` pixels).
    pub fn of(w: i32, h: i32, px: Vec<u32>) -> Pic {
        Pic { w, h, px, half: Default::default(), ground_shadow: std::sync::OnceLock::new() }
    }

    /// Cached bottom contact shadow footprint `(foot_cx, foot_w, foot_y)` (`insert_scene::ground_shadow_of`),
    /// scanned once per immutable picture instead of every 60-FPS frame.
    pub fn ground_shadow(&self) -> Option<(i32, i32, i32)> {
        *self.ground_shadow.get_or_init(|| crate::insert_scene::ground_shadow_of(&self.px, self.w as usize, self.h as usize))
    }

    /// Something of the picture changed: its half copies and cached ground shadow are out of date.
    pub fn changed(&mut self) {
        for h in &mut self.half {
            if h.get().is_some() {
                h.take();
            }
        }
        if self.ground_shadow.get().is_some() {
            self.ground_shadow.take();
        }
    }

    /// Its half copy for a place `fx`, `fy` (0 or 1) design pixels into a screen pixel: `(fx + w).div_ceil(2)` x
    /// `(fy + h).div_ceil(2)` screen pixels, each the mean of its four design pixels when all are solid (`OPAQUE` set),
    /// `HALF_CLEAR` when none is, the original pixel when all four are identical and translucent, `HALF_MIXED`
    /// otherwise (also where the cell reaches past the picture's edge).
    pub fn half(&self, fx: u8, fy: u8) -> (&[u32], usize) {
        let (fx, fy) = (fx as i32 & 1, fy as i32 & 1);
        let (hw, hh) = ((fx + self.w + 1) / 2, (fy + self.h + 1) / 2);
        let v = self.half[(fy * 2 + fx) as usize].get_or_init(|| {
            let mut out = vec![0u32; (hw * hh) as usize];
            self.fill_half_cells(&mut out, fx, fy, hw, 0..hw, 0..hh);
            out
        });
        (v, hw as usize)
    }

    #[inline]
    fn half_cell_border(&self, x: i32, y: i32) -> u32 {
        let at = |x: i32, y: i32| if x < 0 || y < 0 || x >= self.w || y >= self.h { None } else { Some(self.px[(y * self.w + x) as usize]) };
        let q = [at(x, y), at(x + 1, y), at(x, y + 1), at(x + 1, y + 1)];
        match q {
            [Some(a), Some(b), Some(c), Some(d)] if (a & b & c & d) >> 24 == 255 => OPAQUE | avg4(a, b, c, d),
            _ if q.iter().all(|p| p.is_none_or(|p| p >> 24 == 0)) => HALF_CLEAR,
            [Some(a), Some(b), Some(c), Some(d)] if a == b && a == c && a == d => a,
            _ => HALF_MIXED,
        }
    }

    fn fill_half_cells(&self, out: &mut [u32], fx: i32, fy: i32, hw: i32, cols: std::ops::Range<i32>, rows: std::ops::Range<i32>) {
        let (pw, ph) = (self.w, self.h);
        let pwu = pw as usize;
        // Interior screen columns where both 2*i - fx and 2*i - fx + 1 lie in 0..pw.
        let in_i0 = ((fx + 1) / 2).clamp(cols.start, cols.end);
        let in_i1 = ((pw - 1 + fx) / 2).clamp(in_i0, cols.end);
        for j in rows {
            let y = 2 * j - fy;
            let dst_row = &mut out[(j * hw) as usize..((j + 1) * hw) as usize];
            if y < 0 || y + 1 >= ph {
                for i in cols.clone() {
                    dst_row[i as usize] = self.half_cell_border(2 * i - fx, y);
                }
                continue;
            }
            for i in cols.start..in_i0 {
                dst_row[i as usize] = self.half_cell_border(2 * i - fx, y);
            }
            let r0 = &self.px[y as usize * pwu..][..pwu];
            let r1 = &self.px[(y + 1) as usize * pwu..][..pwu];
            for i in in_i0..in_i1 {
                let x = (2 * i - fx) as usize;
                let (a, b, c, d) = (r0[x], r0[x + 1], r1[x], r1[x + 1]);
                dst_row[i as usize] = if (a & b & c & d) >> 24 == 255 {
                    OPAQUE | avg4(a, b, c, d)
                } else if (a | b | c | d) >> 24 == 0 {
                    HALF_CLEAR
                } else if a == b && a == c && a == d {
                    a
                } else {
                    HALF_MIXED
                };
            }
            for i in in_i1..cols.end {
                dst_row[i as usize] = self.half_cell_border(2 * i - fx, y);
            }
        }
    }

    /// Clones `self`, applies `mutate` which only modifies pixels inside `(rx, ry, rw, rh)`, and preserves any already
    /// computed `half` caches by updating only the cells overlapping that rectangle.
    pub fn clone_and_patch(&self, rect: (i32, i32, i32, i32), mutate: impl FnOnce(&mut Pic)) -> Pic {
        let mut out = Pic::of(self.w, self.h, self.px.clone());
        mutate(&mut out);
        let (rx, ry, rw, rh) = rect;
        if rw <= 0 || rh <= 0 {
            for (slot, src) in self.half.iter().enumerate() {
                if let Some(v) = src.get() {
                    let _ = out.half[slot].set(v.clone());
                }
            }
            return out;
        }
        let (rx0, rx1) = (rx.max(0), (rx + rw).min(self.w));
        let (ry0, ry1) = (ry.max(0), (ry + rh).min(self.h));
        for (slot, src) in self.half.iter().enumerate() {
            let Some(v) = src.get() else { continue };
            let (fx, fy) = ((slot & 1) as i32, (slot >> 1) as i32);
            let (hw, hh) = ((fx + self.w + 1) / 2, (fy + self.h + 1) / 2);
            let mut patched = v.clone();
            if rx0 < rx1 && ry0 < ry1 {
                let c0 = ((rx0 + fx) / 2).clamp(0, hw);
                let c1 = ((rx1 - 1 + fx) / 2 + 1).clamp(c0, hw);
                let r0 = ((ry0 + fy) / 2).clamp(0, hh);
                let r1 = ((ry1 - 1 + fy) / 2 + 1).clamp(r0, hh);
                out.fill_half_cells(&mut patched, fx, fy, hw, c0..c1, r0..r1);
            }
            let _ = out.half[slot].set(patched);
        }
        out
    }

    #[inline]
    pub fn get(&self, x: i32, y: i32) -> u32 {
        self.px[(y.clamp(0, self.h - 1) * self.w + x.clamp(0, self.w - 1)) as usize]
    }

    /// Paints `rgb` over (x, y) with coverage `a` (0-255); the pixel becomes at least that solid.
    #[inline]
    pub fn blend(&mut self, x: i32, y: i32, rgb: u32, a: u32) {
        self.changed();
        self.blend_changed(x, y, rgb, a);
    }

    /// `blend` for a painter that called `changed` once before many pixels (`plain_label`: a front's name and console
    /// pixel by pixel, the check per pixel cost more than the mixing).
    fn blend_changed(&mut self, x: i32, y: i32, rgb: u32, a: u32) {
        if x < 0 || y < 0 || x >= self.w || y >= self.h || a == 0 {
            return;
        }
        let i = (y * self.w + x) as usize;
        let d = self.px[i];
        let da = d >> 24;
        let out = if da == 0 {
            rgb & 0xffffff
        } else {
            mix(d & 0xffffff, rgb & 0xffffff, a.min(255))
        };
        self.px[i] = (da.max(a.min(255))) << 24 | out;
    }

    pub fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, argb: u32) {
        self.changed();
        for yy in y.max(0)..(y + h).min(self.h) {
            for xx in x.max(0)..(x + w).min(self.w) {
                self.px[(yy * self.w + xx) as usize] = argb;
            }
        }
    }

    /// Mixes `rgb` into the solid pixels of a rectangle with `a` (0-255).
    pub fn tint(&mut self, x: i32, y: i32, w: i32, h: i32, rgb: u32, a: u32) {
        self.changed();
        for yy in y.max(0)..(y + h).min(self.h) {
            for xx in x.max(0)..(x + w).min(self.w) {
                let i = (yy * self.w + xx) as usize;
                let d = self.px[i];
                if d >> 24 != 0 {
                    self.px[i] = (d & 0xff00_0000) | mix(d & 0xffffff, rgb, a);
                }
            }
        }
    }

    /// Cuts the corners round (anti-aliased): radii top-left, top-right, bottom-right, bottom-left.
    pub fn round(&mut self, radii: [f32; 4]) {
        self.changed();
        let (w, h) = (self.w as f32, self.h as f32);
        for (k, r) in radii.into_iter().enumerate() {
            if r <= 0.0 {
                continue;
            }
            let ri = r.ceil() as i32;
            for dy in 0..ri {
                for dx in 0..ri {
                    // Distance of the pixel centre from the corner circle's centre.
                    let (fx, fy) = (dx as f32 + 0.5, dy as f32 + 0.5);
                    let d = ((r - fx).powi(2) + (r - fy).powi(2)).sqrt();
                    let cover = (r - d + 0.5).clamp(0.0, 1.0);
                    if cover >= 1.0 {
                        continue;
                    }
                    let (x, y) = match k {
                        0 => (dx, dy),
                        1 => (w as i32 - 1 - dx, dy),
                        2 => (w as i32 - 1 - dx, h as i32 - 1 - dy),
                        _ => (dx, h as i32 - 1 - dy),
                    };
                    let i = (y * self.w + x) as usize;
                    let a = ((self.px[i] >> 24) as f32 * cover) as u32;
                    self.px[i] = a << 24 | (self.px[i] & 0xffffff);
                }
            }
        }
    }

    /// A copy `w` x `h` (nearest pixel), for a case's front shrinking into the console.
    pub fn scaled(&self, w: i32, h: i32) -> Pic {
        let (w, h) = (w.max(1), h.max(1));
        let mut out = Pic::new(w, h, 0);
        for y in 0..h {
            let sy = (y * self.h / h).min(self.h - 1);
            for x in 0..w {
                let sx = (x * self.w / w).min(self.w - 1);
                out.px[(y * w + x) as usize] = self.px[(sy * self.w + sx) as usize];
            }
        }
        out
    }
}

impl Pic {
    /// A copy `w` x `h` sampled between pixels (bilinear, alpha-weighted): for a smooth picture, a printed disc, that
    /// must stay smooth on its way into the console.
    pub fn scaled_smooth(&self, w: i32, h: i32) -> Pic {
        let (w, h) = (w.max(1), h.max(1));
        let mut out = Pic::new(w, h, 0);
        let (kx, ky) = (self.w as f32 / w as f32, self.h as f32 / h as f32);
        for y in 0..h {
            let v = (y as f32 + 0.5) * ky - 0.5;
            let (v0, dv) = (v.floor() as i32, v - v.floor());
            for x in 0..w {
                let u = (x as f32 + 0.5) * kx - 0.5;
                let (u0, du) = (u.floor() as i32, u - u.floor());
                let (mut c, mut a) = ([0f32; 3], 0f32);
                for (ox, oy, wt) in [(0, 0, (1.0 - du) * (1.0 - dv)), (1, 0, du * (1.0 - dv)), (0, 1, (1.0 - du) * dv), (1, 1, du * dv)] {
                    let q = self.get(u0 + ox, v0 + oy);
                    let qa = (q >> 24) as f32 * wt;
                    a += qa;
                    for (ch, sh) in c.iter_mut().zip([16, 8, 0]) {
                        *ch += qa * (q >> sh & 0xff) as f32;
                    }
                }
                if a > 0.0 {
                    let ch = |i: usize| ((c[i] / a).round() as u32).min(255);
                    out.px[(y * w + x) as usize] = (a.round() as u32).min(255) << 24 | ch(0) << 16 | ch(1) << 8 | ch(2);
                }
            }
        }
        out
    }
}

/// Multiplies the three channels of `p` by `shade`/256 (`shade` up to 256).
#[inline]
fn shaded(p: u32, shade: u32) -> u32 {
    if shade >= 256 {
        return p & 0xffffff;
    }
    ((p & 0xff00ff) * shade >> 8 & 0xff00ff) | ((p & 0x00ff00) * shade >> 8 & 0x00ff00)
}

/// At `n` = 2 (docs/dev/native-paint.md): every screen pixel under the design rectangle `x0..x1`, `y0..y1` (cut to the
/// canvas) becomes the mean of `f(x, y, bg)` at its four design pixels, `bg` being what the screen pixel shows now;
/// design pixels of the cell outside the rectangle stay `bg`. `f` returns the design pixel as the old way painted it
/// over `bg` (`bg` itself where nothing is painted). The 2:1 filter's picture bit for bit wherever the part painted over
/// was even within each screen pixel; one pass over the screen pixels, no design-size copy.
#[inline]
pub fn cells_over(c: &mut Canvas, x0: i32, x1: i32, y0: i32, y1: i32, mut f: impl FnMut(i32, i32, u32) -> u32) {
    let (x0, x1, y0, y1) = (x0.max(0), x1.min(c.w), y0.max(0), y1.min(c.h));
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let stride = c.stride();
    let rows = (c.pixels().len() / stride.max(1)) as i32;
    let (_, sr0, _, fy) = c.cell(0, y0);
    let (_, sr1, _, _) = c.cell(0, y1 - 1);
    let (sc0, sc1) = ((x0 / 2) as usize, (((x1 - 1) / 2 + 1) as usize).min(stride));
    let px = c.pixels_mut();
    for sr in sr0.max(0)..(sr1 + 1).min(rows) {
        // The cell's two design rows; the first or the last screen row may hold only one of the rectangle's.
        let top = y0 - fy as i32 + 2 * (sr - sr0);
        let (in0, in1) = (top >= y0, top + 1 < y1);
        let line = &mut px[sr as usize * stride..][..stride];
        for sc in sc0..sc1 {
            let x = sc as i32 * 2;
            let (l, r) = (x >= x0, x + 1 < x1);
            let bg = line[sc];
            let a = if in0 && l { f(x, top, bg) } else { bg };
            let b = if in0 && r { f(x + 1, top, bg) } else { bg };
            let cc = if in1 && l { f(x, top + 1, bg) } else { bg };
            let d = if in1 && r { f(x + 1, top + 1, bg) } else { bg };
            line[sc] = avg4(a, b, cc, d);
        }
    }
}

/// `cells_over` for an `f` that does not depend on the column (a band darkened or faded row by row): `f` is worked out
/// once per design row of a screen pixel instead of once per design pixel. Bit for bit what `cells_over` makes of it.
pub fn rows_over(c: &mut Canvas, x0: i32, x1: i32, y0: i32, y1: i32, mut f: impl FnMut(i32, u32) -> u32) {
    let (x0, x1, y0, y1) = (x0.max(0), x1.min(c.w), y0.max(0), y1.min(c.h));
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let stride = c.stride();
    let rows = (c.pixels().len() / stride.max(1)) as i32;
    let (_, sr0, _, fy) = c.cell(0, y0);
    let (_, sr1, _, _) = c.cell(0, y1 - 1);
    let (sc0, sc1) = ((x0 / 2) as usize, (((x1 - 1) / 2 + 1) as usize).min(stride));
    let px = c.pixels_mut();
    for sr in sr0.max(0)..(sr1 + 1).min(rows) {
        let top = y0 - fy as i32 + 2 * (sr - sr0);
        let (in0, in1) = (top >= y0, top + 1 < y1);
        let line = &mut px[sr as usize * stride..][..stride];
        for sc in sc0..sc1 {
            let x = sc as i32 * 2;
            let (l, r) = (x >= x0, x + 1 < x1);
            let bg = line[sc];
            let t = if in0 { f(top, bg) } else { bg };
            let u = if in1 { f(top + 1, bg) } else { bg };
            line[sc] = avg4(if l { t } else { bg }, if r { t } else { bg }, if l { u } else { bg }, if r { u } else { bg });
        }
    }
}

/// `px` (solid design pixels, `w` wide, whole rows) copied 1:1 to (x, y), cut to the canvas: `Canvas::copy_design`
/// without see-through, but at `n` = 2 straight from two rows at any place, odd ones included (the Shelf look's strip
/// sits wherever the row's tallest case puts it). Bit for bit the old picture; where the block covers only part of a
/// screen pixel, the rest is what the screen shows.
pub fn copy_solid(c: &mut Canvas, x: i32, y: i32, w: usize, px: &[u32]) {
    if c.n() == 1 || w == 0 {
        return c.copy_design(x, y, w, px, None);
    }
    let h = (px.len() / w) as i32;
    let wi = w as i32;
    let (x0, x1, y0, y1) = (x.max(0), (x + wi).min(c.w), y.max(0), (y + h).min(c.h));
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let stride = c.stride();
    let rows = (c.pixels().len() / stride.max(1)) as i32;
    let (_, sr0, _, gy) = c.cell(x0, y0);
    let (_, sr1, _, _) = c.cell(x0, y1 - 1);
    let (sc0, sc1) = (x0 / 2, ((x1 - 1) / 2 + 1).min(stride as i32));
    let line_of = |yy: i32| &px[(yy - y) as usize * w..][..w];
    let out = c.pixels_mut();
    for sr in sr0.max(0)..(sr1 + 1).min(rows) {
        let top = y0 - gy as i32 + 2 * (sr - sr0);
        let (a, b) = ((top >= y0).then(|| line_of(top)), (top + 1 < y1).then(|| line_of(top + 1)));
        let line = &mut out[sr as usize * stride..][..stride];
        // The screen columns whose two design columns are both inside: two rows, no tests.
        let (f0, f1) = ((x0 + 1) / 2, (x1 / 2).min(sc1));
        if let (Some(a), Some(b)) = (a, b) {
            let k0 = (2 * f0 - x) as usize;
            for (i, d) in line[f0 as usize..f1.max(f0) as usize].iter_mut().enumerate() {
                let k = k0 + 2 * i;
                *d = avg4(a[k], a[k + 1], b[k], b[k + 1]);
            }
        }
        for sc in sc0..sc1 {
            if let (Some(_), Some(_)) = (a, b) {
                if sc >= f0 && sc < f1 {
                    continue;
                }
            }
            let xx = 2 * sc;
            let bg = line[sc as usize];
            let at = |l: Option<&[u32]>, col: i32| match l {
                Some(l) if col >= x0 && col < x1 => l[(col - x) as usize],
                _ => bg,
            };
            line[sc as usize] = avg4(at(a, xx), at(a, xx + 1), at(b, xx), at(b, xx + 1));
        }
    }
}

/// A tile of solid design pixels (`w` wide, `px.len() / w` rows) at half size for a place `fx`, `fy` (0 or 1) into a
/// screen pixel: cell (i, j) is the mean of design columns `2i - fx`, `2i - fx + 1` and rows `2j - fy`, `2j - fy + 1`
/// (`(fx + w).div_ceil(2)` x `(fy + h).div_ceil(2)` cells). Cells reaching past the tile's edge hold 0 and are never read
/// (`paint_strip`). Made once per tile and place, kept beside the tile (the Shelf look's row).
pub fn half_tile(px: &[u32], w: usize, fx: u8, fy: u8) -> Vec<u32> {
    let h = px.len() / w.max(1);
    let mut out = vec![0u32; (fx as usize % 2 + w).div_ceil(2) * (fy as usize % 2 + h).div_ceil(2)];
    half_tile_cols(px, w, fx, fy, (0, w), &mut out);
    out
}

/// The cells of `out`, a [`half_tile`] of `px` at this place, that show any of the design columns `from..to`, made again.
pub fn half_tile_cols(px: &[u32], w: usize, fx: u8, fy: u8, (from, to): (usize, usize), out: &mut [u32]) {
    let h = px.len() / w.max(1);
    let (fx, fy) = (fx as usize & 1, fy as usize & 1);
    let (hw, hh) = ((fx + w).div_ceil(2), (fy + h).div_ceil(2));
    let cols = (from + fx) / 2..(to + fx).div_ceil(2).min(hw);
    for j in 0..hh {
        let Some(y) = (2 * j).checked_sub(fy).filter(|y| y + 1 < h) else { continue };
        let (a, b) = (&px[y * w..][..w], &px[(y + 1) * w..][..w]);
        for i in cols.clone() {
            let Some(x) = (2 * i).checked_sub(fx).filter(|x| x + 1 < w) else { continue };
            out[j * hw + i] = avg4(a[x], a[x + 1], b[x], b[x + 1]);
        }
    }
}

/// At `n` = 2: a strip of solid tiles (`tiles[k]` is tile `first + k`, each `tile_w` design pixels wide and `room` rows
/// tall, `halves[k]` its `half_tile` for this place) shown from the strip's column `scroll` on, `view` design pixels wide
/// at design (`left`, `top`): what `copy_solid` makes of the strip put together in design pixels, bit for bit, without
/// putting it together. Cells inside one tile are copied from its half, row by row; a cell across two tiles or past the
/// strip's edge takes the mean of its four (the screen where it has none). `tile_w` is even.
#[allow(clippy::too_many_arguments)]
pub fn paint_strip(c: &mut Canvas, (left, top): (i32, i32), (view, room): (i32, i32), scroll: i32, first: i32, tile_w: i32, tiles: &[&[u32]], halves: &[&[u32]]) {
    let (x0, x1, y0, y1) = (left.max(0), (left + view).min(c.w), top.max(0), (top + room).min(c.h));
    if x0 >= x1 || y0 >= y1 || tiles.is_empty() {
        return;
    }
    let fx = (left - scroll).rem_euclid(2);
    let stride = c.stride();
    let rows = (c.pixels().len() / stride.max(1)) as i32;
    let (_, sr0, _, gy) = c.cell(x0, y0);
    let (_, sr1, _, _) = c.cell(x0, y1 - 1);
    let fy = (gy as i32 + y0 - top).rem_euclid(2) as usize;
    let hw = ((fx + tile_w + 1) / 2) as usize;
    let end = first + tiles.len() as i32;
    // The design pixel of the strip at (x, y), when the strip has one there.
    let at = |x: i32, y: i32| -> Option<u32> {
        if x < x0 || x >= x1 || y < y0 || y >= y1 {
            return None;
        }
        let col = x - left + scroll;
        let t = col.div_euclid(tile_w);
        if t < first || t >= end {
            return None;
        }
        Some(tiles[(t - first) as usize][((y - top) * tile_w + col - t * tile_w) as usize])
    };
    // Screen columns of cells inside one tile: (from, to, tile, the tile's first cell's screen column).
    let (sc0, sc1) = (x0 / 2, ((x1 - 1) / 2 + 1).min(stride as i32));
    let mut runs: Vec<(i32, i32, usize, i32)> = Vec::new();
    for k in 0..tiles.len() as i32 {
        let xa = left - scroll + (first + k) * tile_w;
        let (lo, hi) = (xa.max(x0), (xa + tile_w).min(x1));
        let (a, b) = ((lo + 1).div_euclid(2), hi.div_euclid(2));
        if a < b {
            runs.push((a, b, k as usize, (xa - fx).div_euclid(2)));
        }
    }
    let out = c.pixels_mut();
    for sr in sr0.max(0)..(sr1 + 1).min(rows) {
        let yy = y0 - gy as i32 + 2 * (sr - sr0);
        let line = &mut out[sr as usize * stride..][..stride];
        let cell = |line: &mut [u32], sc: i32| {
            let bg = line[sc as usize];
            let x = 2 * sc;
            let q = |x: i32, y: i32| at(x, y).unwrap_or(bg);
            line[sc as usize] = avg4(q(x, yy), q(x + 1, yy), q(x, yy + 1), q(x + 1, yy + 1));
        };
        if yy < y0 || yy + 1 >= y1 {
            for sc in sc0..sc1 {
                cell(line, sc);
            }
            continue;
        }
        let j = ((yy - top) as usize + fy) / 2;
        let mut next = sc0;
        for &(a, b, k, base) in &runs {
            for sc in next..a {
                cell(line, sc);
            }
            let h = &halves[k][j * hw..][..hw];
            line[a as usize..b as usize].copy_from_slice(&h[(a - base) as usize..(b - base) as usize]);
            next = b;
        }
        for sc in next..sc1 {
            cell(line, sc);
        }
    }
}

/// One source pixel over `bg` as `put` paints it, the result returned (`cells_over`).
#[inline]
fn over(bg: u32, s: u32, shade: u32) -> u32 {
    let a = s >> 24;
    if a == 255 {
        shaded(s, shade)
    } else if a != 0 {
        mix(bg, shaded(s, shade), a)
    } else {
        bg
    }
}

/// `p` with its colours multiplied by `shade`/256 as [`blit`] paints it, its alpha kept: a case taken off a page
/// (Android's start and way back) looks as it stood there.
pub fn lit(p: &Pic, shade: u32) -> Pic {
    if shade >= 256 {
        return p.clone();
    }
    Pic::of(p.w, p.h, p.px.iter().map(|&s| (s & 0xff00_0000) | shaded(s, shade)).collect())
}

/// Copies `p` onto the canvas at (x, y), its colours multiplied by `shade`/256, only rows from `clip.0` to
/// `clip.1` (exclusive).
pub fn blit(c: &mut Canvas, p: &Pic, x: i32, y: i32, shade: u32, clip: (i32, i32)) {
    blit_cols(c, p, x, y, shade, clip, (0, p.w));
}

/// `blit` of the picture's columns `cols.0..cols.1` only (a spine cut off at the cabinet's inner walls): nothing is made.
#[allow(clippy::too_many_arguments)]
pub fn blit_cols(c: &mut Canvas, p: &Pic, x: i32, y: i32, shade: u32, clip: (i32, i32), cols: (i32, i32)) {
    let (y0, y1) = (y.max(clip.0).max(0), (y + p.h).min(clip.1).min(c.h));
    let (x0, x1) = ((x + cols.0.max(0)).max(0), (x + cols.1.min(p.w)).min(c.w));
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    if c.n() != 1 {
        return blit_half(c, p, (x, y), shade, (x0, x1, y0, y1));
    }
    let c_w = c.w;
    for row in y0..y1 {
        let src = &p.px[((row - y) * p.w + (x0 - x)) as usize..((row - y) * p.w + (x1 - x)) as usize];
        let dst = &mut c.pixels_mut()[(row * c_w + x0) as usize..(row * c_w + x1) as usize];
        blit_row(dst, src, shade);
    }
}

/// One row of `blit`: eight pixels at a time where all eight are solid (the wood of the walls and boards, a case's
/// printed face), with no test per pixel, which the compiler does four at a time; the rest pixel by pixel. The same
/// pixels either way. The Cabinet's walls, boards and spines are most of its frame: on the Brick's A53 the test per
/// pixel kept the walls at 2-2.5 ms of a moving frame (docs/TRIMUI-BRICK.md).
fn blit_row(dst: &mut [u32], src: &[u32], shade: u32) {
    let mut d8 = dst.chunks_exact_mut(8);
    let mut s8 = src.chunks_exact(8);
    for (d, s) in (&mut d8).zip(&mut s8) {
        if s.iter().fold(0xff, |m, &p| m & (p >> 24)) == 0xff {
            crate::gfx::copy_shaded_run(d, s, shade);
        } else if s.iter().fold(0, |m, &p| m | (p >> 24)) != 0 {
            for (d, &s) in d.iter_mut().zip(s) {
                put(d, s, shade);
            }
        }
    }
    for (d, &s) in d8.into_remainder().iter_mut().zip(s8.remainder()) {
        put(d, s, shade);
    }
}

/// `blit` at `n` = 2 of the design rectangle `x0..x1`, `y0..y1` (inside the picture and the canvas): a screen pixel
/// the rectangle covers whole takes the picture's half copy (`Pic::half`), one value, shaded after the mean (within a
/// step of the old picture where `shade` is below 256, the same where it is 256); the rest, and pixels partly
/// see-through, the mean of the four as the old picture made it.
fn blit_half(c: &mut Canvas, p: &Pic, (x, y): (i32, i32), shade: u32, (x0, x1, y0, y1): (i32, i32, i32, i32)) {
    let (sx, sy, fx, fy) = c.cell(x, y);
    let (half, hw) = p.half(fx, fy);
    let stride = c.stride();
    let rows = (c.pixels().len() / stride.max(1)) as i32;
    let (_, sr0, _, gy) = c.cell(x0, y0);
    let (_, sr1, _, _) = c.cell(x0, y1 - 1);
    let (sc0, sc1) = (x0 / 2, ((x1 - 1) / 2 + 1).min(stride as i32));
    let pw = p.w;
    let sample = |xx: i32, yy: i32, bg: u32| over(bg, p.px[((yy - y) * pw + xx - x) as usize], shade);
    let px = c.pixels_mut();
    // The columns whose two design columns both lie inside x0..x1: in a row inside y0..y1 too they need no edge checks.
    let (ci0, ci1) = ((x0 + 1).div_euclid(2).clamp(sc0, sc1), x1.div_euclid(2).clamp(sc0, sc1));
    for sr in sr0.max(0)..(sr1 + 1).min(rows) {
        let top = y0 - gy as i32 + 2 * (sr - sr0);
        let (in0, in1) = (top >= y0, top + 1 < y1);
        let hrow = &half[(sr - sy) as usize * hw..][..hw];
        let line = &mut px[sr as usize * stride..][..stride];
        // One screen pixel the slow way: the mean of its four design pixels over what is there (outside: what is there).
        let general = |d: &mut u32, sc: i32| {
            let xx = sc * 2;
            let (l, r) = (xx >= x0, xx + 1 < x1);
            if in0 && in1 && l && r {
                let v = hrow[(sc - sx) as usize];
                if v >> 24 == 255 {
                    *d = shaded(v, shade);
                    return;
                }
                if v != HALF_MIXED {
                    put(d, v, shade);
                    return;
                }
            }
            let bg = *d;
            let a = if in0 && l { sample(xx, top, bg) } else { bg };
            let b = if in0 && r { sample(xx + 1, top, bg) } else { bg };
            let cc = if in1 && l { sample(xx, top + 1, bg) } else { bg };
            let e = if in1 && r { sample(xx + 1, top + 1, bg) } else { bg };
            *d = avg4(a, b, cc, e);
        };
        if in0 && in1 && ci0 < ci1 {
            // A whole row: solid cells straight from the half copy, see-through ones skipped, mixed ones the slow way.
            for sc in sc0..ci0 {
                general(&mut line[sc as usize], sc);
            }
            let src = &hrow[(ci0 - sx) as usize..(ci1 - sx) as usize];
            let dst = &mut line[ci0 as usize..ci1 as usize];
            let mut d8 = dst.chunks_exact_mut(8);
            let mut s8 = src.chunks_exact(8);
            let mut col = ci0;
            for (d, s) in (&mut d8).zip(&mut s8) {
                if s.iter().fold(0xff, |m, &p| m & (p >> 24)) == 0xff {
                    crate::gfx::copy_shaded_run(d, s, shade);
                } else if s.iter().fold(0, |m, &p| m | p) != 0 {
                    for (j, (&v, dp)) in s.iter().zip(d.iter_mut()).enumerate() {
                        if v >> 24 == 255 {
                            *dp = shaded(v, shade);
                        } else if v != HALF_MIXED {
                            put(dp, v, shade);
                        } else {
                            general(dp, col + j as i32);
                        }
                    }
                }
                col += 8;
            }
            for (j, (&v, dp)) in s8.remainder().iter().zip(d8.into_remainder().iter_mut()).enumerate() {
                if v >> 24 == 255 {
                    *dp = shaded(v, shade);
                } else if v != HALF_MIXED {
                    put(dp, v, shade);
                } else {
                    general(dp, col + j as i32);
                }
            }
            for sc in ci1..sc1 {
                general(&mut line[sc as usize], sc);
            }
        } else {
            for sc in sc0..sc1 {
                general(&mut line[sc as usize], sc);
            }
        }
    }
}

/// One source pixel onto the canvas (straight alpha), as `blit` does.
#[inline]
fn put(d: &mut u32, s: u32, shade: u32) {
    let a = s >> 24;
    if a == 255 {
        *d = shaded(s, shade);
    } else if a != 0 {
        *d = mix(*d, shaded(s, shade), a);
    }
}

/// A picture (a sticker) drawn with its middle at (cx, cy), `scale` times its size and turned by `angle` radians (the
/// direction of `case_stickers::rotated`'s positive degrees), nearest pixel so it stays pixel art. `alpha` 0 to 255 over
/// what is there; `flat` paints every solid pixel in that one colour instead (a shadow). Only the turned rectangle is
/// visited, rows inside `clip` (top, bottom). At scale 1 and angle 0 on a whole-pixel middle it is the picture exactly.
#[allow(clippy::too_many_arguments)]
pub fn blit_pose(c: &mut Canvas, p: &Pic, cx: f32, cy: f32, scale: f32, angle: f32, alpha: u32, flat: Option<u32>, clip: (i32, i32)) {
    if alpha == 0 || scale <= 0.0 {
        return;
    }
    let alpha = alpha.min(255) as u8;
    let (sin, cos) = angle.sin_cos();
    let (pcx, pcy) = (p.w as f32 / 2.0, p.h as f32 / 2.0);
    let (hw, hh) = ((p.w as f32 * cos.abs() + p.h as f32 * sin.abs()) * scale / 2.0, (p.w as f32 * sin.abs() + p.h as f32 * cos.abs()) * scale / 2.0);
    let (x0, x1) = (((cx - hw).floor() as i32).max(0), ((cx + hw).ceil() as i32).min(c.w));
    let (y0, y1) = (((cy - hh).floor() as i32).max(clip.0).max(0), ((cy + hh).ceil() as i32).min(clip.1).min(c.h));
    let inv = 1.0 / scale;
    if c.n() != 1 {
        // Painted natively: each design pixel as below, the four of a screen pixel averaged (`cells_over`).
        return cells_over(c, x0, x1, y0, y1, |x, y, bg| {
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let sx = ((dx * cos + dy * sin) * inv + pcx).floor() as i32;
            let sy = ((-dx * sin + dy * cos) * inv + pcy).floor() as i32;
            if sx < 0 || sy < 0 || sx >= p.w || sy >= p.h {
                return bg;
            }
            let v = p.px[(sy * p.w + sx) as usize];
            if v >> 24 != 0 {
                mix(bg, flat.unwrap_or(v & 0xff_ffff), alpha as u32)
            } else {
                bg
            }
        });
    }
    for y in y0..y1 {
        let dy = y as f32 + 0.5 - cy;
        for x in x0..x1 {
            let dx = x as f32 + 0.5 - cx;
            let sx = ((dx * cos + dy * sin) * inv + pcx).floor() as i32;
            let sy = ((-dx * sin + dy * cos) * inv + pcy).floor() as i32;
            if sx < 0 || sy < 0 || sx >= p.w || sy >= p.h {
                continue;
            }
            let v = p.px[(sy * p.w + sx) as usize];
            if v >> 24 != 0 {
                c.blend(x, y, flat.unwrap_or(v & 0xff_ffff), alpha);
            }
        }
    }
}

/// `blit` with the rows pushed sideways, the top row by `top_dx` and the bottom one not at all: the picture rocks on
/// its bottom edge (`playful::wiggle`) or leans. A copy with offsets, nothing is made.
pub fn blit_sheared(c: &mut Canvas, p: &Pic, x: i32, y: i32, top_dx: f32, shade: u32, clip: (i32, i32)) {
    if top_dx.abs() < 0.5 {
        return blit(c, p, x, y, shade, clip);
    }
    let (y0, y1) = (y.max(clip.0).max(0), (y + p.h).min(clip.1).min(c.h));
    let last = (p.h - 1).max(1) as f32;
    if c.n() != 1 {
        if y0 >= y1 {
            return;
        }
        // Painted natively: each row's push worked out once, the four design pixels of a screen pixel averaged.
        let dxs: Vec<i32> = (y0..y1).map(|row| (top_dx * (1.0 - (row - y) as f32 / last)).round() as i32).collect();
        let reach = top_dx.abs().ceil() as i32 + 1;
        return cells_over(c, x - reach, x + p.w + reach, y0, y1, |cx, cy, bg| {
            let sx = cx - x - dxs[(cy - y0) as usize];
            if sx < 0 || sx >= p.w {
                return bg;
            }
            over(bg, p.px[((cy - y) * p.w + sx) as usize], shade)
        });
    }
    let c_w = c.w;
    for row in y0..y1 {
        let dx = (top_dx * (1.0 - (row - y) as f32 / last)).round() as i32;
        let (x0, x1) = ((x + dx).max(0), (x + dx + p.w).min(c.w));
        if x0 >= x1 {
            continue;
        }
        let src = &p.px[((row - y) * p.w + (x0 - x - dx)) as usize..][..(x1 - x0) as usize];
        let dst = &mut c.pixels_mut()[(row * c_w + x0) as usize..(row * c_w + x1) as usize];
        for (d, &s) in dst.iter_mut().zip(src) {
            put(d, s, shade);
        }
    }
}

/// `p` drawn `w` x `h` at (x, y), nearest pixel, straight onto the canvas (a squash or a stretch of a few per cent:
/// nothing is made, unlike `Pic::scaled`).
#[allow(clippy::too_many_arguments)]
pub fn blit_scaled(c: &mut Canvas, p: &Pic, x: i32, y: i32, w: i32, h: i32, shade: u32, clip: (i32, i32)) {
    if w <= 0 || h <= 0 {
        return;
    }
    if (w, h) == (p.w, p.h) {
        return blit(c, p, x, y, shade, clip);
    }
    let (y0, y1) = (y.max(clip.0).max(0), (y + h).min(clip.1).min(c.h));
    let (x0, x1) = (x.max(0), (x + w).min(c.w));
    if c.n() != 1 {
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        // Painted natively: the source column and row of each design pixel worked out once.
        let sxs: Vec<i32> = (x0..x1).map(|col| (((col - x) as i64 * p.w as i64 / w as i64) as i32).min(p.w - 1)).collect();
        let sys: Vec<i32> = (y0..y1).map(|row| (((row - y) as i64 * p.h as i64 / h as i64) as i32).min(p.h - 1)).collect();
        return cells_over(c, x0, x1, y0, y1, |cx, cy, bg| over(bg, p.px[(sys[(cy - y0) as usize] * p.w + sxs[(cx - x0) as usize]) as usize], shade));
    }
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let c_w = c.w as usize;
    let span = (x1 - x0) as usize;
    // Precompute source column indices once (0 divisions in the row x col inner pixel loop, bit-for-bit identical).
    let mut stack_sxs = [0usize; 2048];
    let mut heap_sxs;
    let sxs: &mut [usize] = if span <= stack_sxs.len() {
        &mut stack_sxs[..span]
    } else {
        heap_sxs = vec![0usize; span];
        &mut heap_sxs[..]
    };
    let (pw_i64, w_i64, pw_last) = (p.w as i64, w as i64, p.w - 1);
    for (i, slot) in sxs.iter_mut().enumerate() {
        let col = x0 + i as i32;
        *slot = (((col - x) as i64 * pw_i64 / w_i64) as i32).min(pw_last) as usize;
    }
    let (ph_i64, h_i64, ph_last, pw_u) = (p.h as i64, h as i64, p.h - 1, p.w as usize);
    let pixels = c.pixels_mut();
    for row in y0..y1 {
        let sy = (((row - y) as i64 * ph_i64 / h_i64) as i32).min(ph_last) as usize;
        let src = &p.px[sy * pw_u..][..pw_u];
        let dst = &mut pixels[row as usize * c_w + x0 as usize..][..span];
        for (d, &sx) in dst.iter_mut().zip(sxs.iter()) {
            put(d, src[sx], shade);
        }
    }
}

/// A round picture (a disc) turned by `angle` radians about its middle, drawn with its middle at (cx, cy): each
/// pixel inside its circle is read from where the turn brings it, between the four nearest (a printed disc's title
/// stays smooth as it turns). Only the circle is touched.
pub fn blit_spun(c: &mut Canvas, p: &Pic, cx: f32, cy: f32, angle: f32, clip: (i32, i32)) {
    // Each row walks the picture in 16.16 fixed point, one step per screen pixel: nearest pixel, a few integer
    // operations per pixel (on the H700 the bilinear version cost 29 ms a frame for the box's disc).
    let r = p.w.min(p.h) as f32 / 2.0;
    let (pcx, pcy) = (p.w as f32 / 2.0, p.h as f32 / 2.0);
    let (sin, cos) = (-angle).sin_cos();
    let fx = |v: f32| (v * 65536.0) as i64;
    let (y0, y1) = (((cy - r).floor() as i32).max(clip.0).max(0), ((cy + r).ceil() as i32).min(clip.1).min(c.h));
    let (pw, ph) = (p.w as i64, p.h as i64);
    let (du, dv) = (fx(cos), fx(sin));
    let c_w = c.w;
    // Each row's columns inside the circle and where in the picture its first one reads.
    let span = |row: i32| {
        let dy = row as f32 + 0.5 - cy;
        let half = (r * r - dy * dy).max(0.0).sqrt();
        let (x0, x1) = (((cx - half).ceil() as i32).max(0), ((cx + half).floor() as i32).min(c_w));
        let dx0 = x0 as f32 + 0.5 - cx;
        (x0, x1, fx(pcx + dx0 * cos - dy * sin), fx(pcy + dx0 * sin + dy * cos))
    };
    if c.n() != 1 {
        if y0 >= y1 {
            return;
        }
        // Painted natively: the same steps (u + k·du is the walk's k-th step exactly), four design pixels a screen pixel.
        let spans: Vec<(i32, i32, i64, i64)> = (y0..y1).map(span).collect();
        let (lo, hi) = spans.iter().fold((i32::MAX, i32::MIN), |(lo, hi), s| (lo.min(s.0), hi.max(s.1)));
        return cells_over(c, lo, hi, y0, y1, |col, row, bg| {
            let (x0, x1, u, v) = spans[(row - y0) as usize];
            if col < x0 || col >= x1 {
                return bg;
            }
            let k = (col - x0) as i64;
            let (iu, iv) = ((u + k * du) >> 16, (v + k * dv) >> 16);
            if iu >= 0 && iv >= 0 && iu < pw && iv < ph {
                over(bg, p.px[(iv * pw + iu) as usize], 256)
            } else {
                bg
            }
        });
    }
    for row in y0..y1 {
        let (x0, x1, mut u, mut v) = span(row);
        if x0 >= x1 {
            continue;
        }
        let dst = &mut c.pixels_mut()[(row * c_w + x0) as usize..(row * c_w + x1) as usize];
        for d in dst.iter_mut() {
            let (iu, iv) = (u >> 16, v >> 16);
            if iu >= 0 && iv >= 0 && iu < pw && iv < ph {
                put(d, p.px[(iv * pw + iu) as usize], 256);
            }
            u += du;
            v += dv;
        }
    }
}

/// A console's disc tray `out` (0-1) of the drive whose slot is at `slot_y`, `w` wide and centred on `cx`: a dark
/// plate coming towards you under the slot, its top face foreshortened, with the round well the disc lies in.
/// Returns the well's middle (y) and how tall its top face is drawn.
pub fn tray(c: &mut Canvas, cx: i32, slot_y: i32, w: i32, out: f32, body: u32) -> (i32, i32) {
    let depth = (w as f32 * 0.42 * out.clamp(0.0, 1.0)).round() as i32;
    if depth <= 1 {
        return (slot_y, 0);
    }
    // The top face (seen from above at a slant, lit from above) with a dark outline, and its front edge lighter still.
    let top = mix(body, 0xffffff, 46);
    let edge = (w / 28).clamp(4, 12);
    c.rect(cx - w / 2 - 2, slot_y, w + 4, depth + edge + 2, 0x0a0a0b);
    c.rect(cx - w / 2, slot_y, w, depth, top);
    c.rect(cx - w / 2, slot_y + depth, w, edge, mix(body, 0xffffff, 90));
    // The well: an ellipse a disc lies in, as foreshortened as the face, its far rim in shadow.
    let (rx, ry) = ((w as f32 * 0.42) as i32, (depth as f32 * 0.42) as i32);
    let wy = slot_y + depth / 2;
    ellipse(c, cx, wy, rx, ry.max(1), mix(top, 0x000000, 60));
    ellipse(c, cx, wy + ry / 6, rx - 3, (ry - 2).max(1), mix(top, 0x000000, 30));
    (wy, depth)
}

/// A top-loader's lid over its round opening, middle (cx, cy), radii `rx` x `ry` as the console's picture shows it
/// lying shut, `open` 0 (shut: nothing is drawn, the picture shows it) to 1 (standing up past upright), hinged at its
/// back edge. Drawn in two parts so that the disc goes between them: `lid_behind` before the disc (the dark opening,
/// and the lid while it stands up behind it), `lid_over` after it (the lid on its way down over the disc).
pub fn lid_behind(c: &mut Canvas, (cx, cy, rx, ry): (i32, i32, i32, i32), open: f32, top: u32) {
    if open <= 0.0 {
        return;
    }
    ellipse(c, cx, cy, rx + 1, ry + 1, 0x0a0a0b);
    ellipse(c, cx, cy, rx - 1, (ry - 1).max(1), 0x141417);
    ellipse(c, cx, cy + ry / 5, rx * 3 / 5, (ry * 3 / 5).max(1), 0x1e1f23);
    // Standing up behind the opening: its underside, darker.
    if let Some((y0, y1)) = lid_span(cy, rx, ry, open).filter(|(_, y1)| *y1 <= cy - ry + 2) {
        lid_face(c, cx, rx, (y0, y1), mix(top, 0x000000, 80));
    }
}

/// The lid's second part (`lid_behind`): coming down over the opening, its top side to you.
pub fn lid_over(c: &mut Canvas, (cx, cy, rx, ry): (i32, i32, i32, i32), open: f32, top: u32) {
    if open <= 0.0 {
        return;
    }
    if let Some((y0, y1)) = lid_span(cy, rx, ry, open) {
        if y1 > cy - ry + 2 {
            lid_face(c, cx, rx, (y0, y1), top);
        }
    }
}

/// The rows the lid covers at `open`: from its back edge (the hinge, `cy - ry`) to its front edge, which swings from
/// `cy + ry` (shut) up over the hinge (standing, as tall as the lid is wide, a little foreshortened).
fn lid_span(cy: i32, rx: i32, ry: i32, open: f32) -> Option<(i32, i32)> {
    let th = open.clamp(0.0, 1.0) * 1.75;
    let hinge = (cy - ry) as f32;
    let front = hinge + 2.0 * ry as f32 * th.cos() - 1.7 * rx as f32 * th.sin();
    let (a, b) = (hinge.min(front).round() as i32, hinge.max(front).round() as i32);
    (b - a >= 2).then_some((a, b))
}

fn lid_face(c: &mut Canvas, cx: i32, rx: i32, (y0, y1): (i32, i32), color: u32) {
    let (my, hy) = ((y0 + y1) / 2, ((y1 - y0) / 2).max(1));
    ellipse(c, cx, my, rx + 1, hy + 1, 0x0a0a0b);
    ellipse(c, cx, my, rx, hy, color);
    // The light catching its rim.
    ellipse(c, cx, my - hy / 3, rx * 4 / 5, (hy / 3).max(1), mix(color, 0xffffff, 40));
    ellipse(c, cx, my, rx * 3 / 4, (hy * 3 / 4).max(1), color);
}

/// A filled ellipse.
fn ellipse(c: &mut Canvas, cx: i32, cy: i32, rx: i32, ry: i32, color: u32) {
    let half = |dy: i32| (rx as f32 * (1.0 - (dy as f32 / ry as f32).powi(2)).max(0.0).sqrt()) as i32;
    if c.n() != 1 {
        // Painted natively: the same spans, each screen pixel by how much of it they cover.
        let halves: Vec<i32> = (-ry..=ry).map(half).collect();
        return cells_over(c, cx - rx, cx + rx + 1, cy - ry, cy + ry + 1, |x, y, bg| {
            let h = halves[(y - cy + ry) as usize];
            if (cx - h..=cx + h).contains(&x) { color } else { bg }
        });
    }
    let c_w = c.w;
    for dy in -ry..=ry {
        let row = cy + dy;
        if row < 0 || row >= c.h {
            continue;
        }
        let half = half(dy);
        let (x0, x1) = ((cx - half).max(0), (cx + half + 1).min(c.w));
        if x0 < x1 {
            c.pixels_mut()[(row * c_w + x0) as usize..(row * c_w + x1) as usize].fill(color);
        }
    }
}

/// Darkens every pixel of rows `y0..y1` to `keep`/256 of its brightness.
pub fn dim(c: &mut Canvas, y0: i32, y1: i32, keep: u32) {
    if keep >= 256 {
        return;
    }
    let (y0, y1) = (y0.clamp(0, c.h), y1.clamp(0, c.h));
    if c.n() != 1 {
        // Painted natively: a screen pixel holding only part of the band is darkened by that part (`rows_over`). A
        // screen row wholly inside it has its design pixels darkened alike, and their mean is that one darkened pixel:
        // the same bits in one multiply (the launch darkens the whole screen every frame, H700 14.11.).
        let w = c.w;
        if y0 >= y1 {
            return;
        }
        let (_, sr0, _, fy0) = c.cell(0, y0);
        let (_, sr1, _, fy1) = c.cell(0, y1 - 1);
        // The screen rows the band covers whole: from the first whose top design row is `y0` or later, to the last whose
        // bottom one is before `y1`.
        let (full0, full1) = (if fy0 == 0 { sr0 } else { sr0 + 1 }, if fy1 as i32 == c.n() - 1 { sr1 } else { sr1 - 1 });
        let stride = c.stride();
        let rows = (c.pixels().len() / stride.max(1)) as i32;
        let cols = (w.max(0) as usize).div_ceil(2).min(stride);
        if (full0..=full1).is_empty() || cols * 2 != w as usize {
            return rows_over(c, 0, w, y0, y1, |_, bg| shaded(bg, keep));
        }
        if fy0 != 0 {
            rows_over(c, 0, w, y0, y0 + 1, |_, bg| shaded(bg, keep));
        }
        if fy1 as i32 != c.n() - 1 {
            rows_over(c, 0, w, y1 - 1, y1, |_, bg| shaded(bg, keep));
        }
        let (r0, r1) = (full0.max(0), (full1 + 1).min(rows));
        let px = c.pixels_mut();
        for r in r0..r1 {
            crate::gfx::shade_u32_run(&mut px[r as usize * stride..][..cols], keep);
        }
        return;
    }
    let c_w = c.w;
    crate::gfx::shade_u32_run(&mut c.pixels_mut()[(y0 * c_w) as usize..(y1 * c_w) as usize], keep);
}

/// Exact ring membership matching `glow`'s `lit`: `d < 1.0 && ((1.0 - d) * 4.0).ceil() >= min_ring`.
#[inline]
fn glow_in_ring(d: f32, min_ring: u8) -> bool {
    d < 1.0 && ((1.0 - d) * 4.0).ceil() >= min_ring as f32
}

/// Exact horizontal half-open design span `[l, r)` clamped to `[x0, x1)` where `glow_in_ring(dx^2 + dy2, min_ring)`.
#[inline]
fn glow_span(cx: i32, rx: i32, dy2: f32, min_ring: u8, x0: i32, x1: i32) -> (i32, i32) {
    if !glow_in_ring(dy2, min_ring) {
        return (cx.clamp(x0, x1), cx.clamp(x0, x1));
    }
    let thresh = 1.0 - (min_ring - 1) as f32 * 0.25;
    let rxf = rx as f32;
    let mut k = ((thresh - dy2).max(0.0).sqrt() * rxf) as i32;
    if k < 0 {
        k = 0;
    }
    while k > 0 {
        let dx = k as f32 / rxf;
        if glow_in_ring(dx * dx + dy2, min_ring) {
            break;
        }
        k -= 1;
    }
    loop {
        let dx = (k + 1) as f32 / rxf;
        if !glow_in_ring(dx * dx + dy2, min_ring) {
            break;
        }
        k += 1;
    }
    let l = (cx - k).clamp(x0, x1);
    let r = (cx + k + 1).clamp(l, x1);
    (l, r)
}

/// A light at (`cx`, `cy`): an ellipse `rx` by `ry` brightening towards `color`, strongest in the middle, `strength`
/// 0-1. In four steps, not a smooth gradient, so it reads as pixel art beside the console (the launch animation's
/// glow as the cartridge or disc goes in).
pub fn glow(c: &mut Canvas, cx: i32, cy: i32, rx: i32, ry: i32, color: u32, strength: f32) {
    if strength <= 0.0 || rx <= 0 || ry <= 0 {
        return;
    }
    let (x0, x1) = ((cx - rx).max(0), (cx + rx).min(c.w));
    let (y0, y1) = ((cy - ry).max(0), (cy + ry).min(c.h));
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let max = (strength.min(1.0) * 200.0) as u32;
    let t = [
        0u32,
        (max as f32 * 0.0625) as u32,
        (max as f32 * 0.25) as u32,
        (max as f32 * 0.5625) as u32,
        max,
    ];
    let lit = |x: i32, y: i32, bg: u32| {
        let (dx, dy) = ((x - cx) as f32 / rx as f32, (y - cy) as f32 / ry as f32);
        let d = dx * dx + dy * dy;
        if d >= 1.0 {
            return bg;
        }
        // 1, 3/4, 1/2, 1/4 of the light in rings from the middle out.
        let step = ((1.0 - d) * 4.0).ceil() / 4.0;
        mix(bg, color, (max as f32 * step * step) as u32)
    };
    let row_spans = |y: i32| -> [(i32, i32); 4] {
        let dy = (y - cy) as f32 / ry as f32;
        let dy2 = dy * dy;
        let s1 = glow_span(cx, rx, dy2, 1, x0, x1);
        let s2 = glow_span(cx, rx, dy2, 2, s1.0, s1.1);
        let s3 = glow_span(cx, rx, dy2, 3, s2.0, s2.1);
        let s4 = glow_span(cx, rx, dy2, 4, s3.0, s3.1);
        [s1, s2, s3, s4]
    };
    if c.n() != 1 {
        // Painted natively: the four design pixels of each screen pixel lit and averaged.
        // Screen pixels whose four design pixels all sit in the same ring average to that one mix,
        // so uniform interior runs execute via SIMD `mix_run` and only the 1-2 px ring borders use `avg4`.
        let stride = c.stride();
        let rows = (c.pixels().len() / stride.max(1)) as i32;
        let (_, sr0, _, gy) = c.cell(0, y0);
        let (_, sr1, _, _) = c.cell(0, y1 - 1);
        let (sc0, sc1) = (x0 / 2, ((x1 - 1) / 2 + 1).min(stride as i32));
        let px = c.pixels_mut();
        for sr in sr0.max(0)..(sr1 + 1).min(rows) {
            let top = y0 - gy as i32 + 2 * (sr - sr0);
            let (in0, in1) = (top >= y0, top + 1 < y1);
            let line = &mut px[sr as usize * stride..][..stride];
            let slow_cell = |line: &mut [u32], sc: i32| {
                let x = sc * 2;
                let (l, r) = (x >= x0, x + 1 < x1);
                let bg = line[sc as usize];
                let a = if in0 && l { lit(x, top, bg) } else { bg };
                let b = if in0 && r { lit(x + 1, top, bg) } else { bg };
                let cc = if in1 && l { lit(x, top + 1, bg) } else { bg };
                let e = if in1 && r { lit(x + 1, top + 1, bg) } else { bg };
                line[sc as usize] = avg4(a, b, cc, e);
            };
            if !in0 || !in1 {
                for sc in sc0..sc1 {
                    slow_cell(line, sc);
                }
                continue;
            }
            let st = row_spans(top);
            let sb = row_spans(top + 1);
            // Active screen column range where either design row is inside ring 1.
            let act_l = st[0].0.min(sb[0].0);
            let act_r = st[0].1.max(sb[0].1);
            if act_l >= act_r {
                continue;
            }
            let ac0 = (act_l / 2).clamp(sc0, sc1);
            let ac1 = ((act_r - 1) / 2 + 1).clamp(ac0, sc1);
            // Uniform screen column runs where all 4 design pixels lie in the exact same ring.
            let u_span = |dl: i32, dr: i32| -> (i32, i32) {
                let sl = ((dl + 1) / 2).clamp(ac0, ac1);
                let sr_e = (dr / 2).clamp(sl, ac1);
                (sl, sr_e)
            };
            let runs = [
                (u_span(st[0].0.max(sb[0].0), st[1].0.min(sb[1].0)), t[1]),
                (u_span(st[1].0.max(sb[1].0), st[2].0.min(sb[2].0)), t[2]),
                (u_span(st[2].0.max(sb[2].0), st[3].0.min(sb[3].0)), t[3]),
                (u_span(st[3].0.max(sb[3].0), st[3].1.min(sb[3].1)), t[4]),
                (u_span(st[3].1.max(sb[3].1), st[2].1.min(sb[2].1)), t[3]),
                (u_span(st[2].1.max(sb[2].1), st[1].1.min(sb[1].1)), t[2]),
                (u_span(st[1].1.max(sb[1].1), st[0].1.min(sb[0].1)), t[1]),
            ];
            let mut cur = ac0;
            for ((u0, u1), amount) in runs {
                let u0 = u0.max(cur);
                if u0 < u1 {
                    for sc in cur..u0 {
                        slow_cell(line, sc);
                    }
                    if amount > 0 {
                        crate::gfx::mix_run(&mut line[u0 as usize..u1 as usize], color, amount);
                    }
                    cur = u1;
                }
            }
            for sc in cur..ac1 {
                slow_cell(line, sc);
            }
        }
        return;
    }
    let c_w = c.w as usize;
    let px = c.pixels_mut();
    for y in y0..y1 {
        let [s1, s2, s3, s4] = row_spans(y);
        if s1.0 >= s1.1 {
            continue;
        }
        let row = &mut px[y as usize * c_w..][..c_w];
        for ((a, b), amount) in [
            ((s1.0, s2.0), t[1]),
            ((s2.0, s3.0), t[2]),
            ((s3.0, s4.0), t[3]),
            ((s4.0, s4.1), t[4]),
            ((s4.1, s3.1), t[3]),
            ((s3.1, s2.1), t[2]),
            ((s2.1, s1.1), t[1]),
        ] {
            if a < b && amount > 0 {
                crate::gfx::mix_run(&mut row[a as usize..b as usize], color, amount);
            }
        }
    }
}

/// The first row of a band of `n` rows from `y0` towards `y1` (`fade_band`).
#[inline]
fn band_top(y0: i32, y1: i32, n: i32) -> i32 {
    if y1 > y0 { y0 } else { y0 - n + 1 }
}

/// How much of row `row` a band from `y0` to `y1` (`n` rows) keeps, 0-256, as `fade_band` and `fade_band_to` fade it.
#[inline]
fn band_keep(y0: i32, y1: i32, n: i32, row: i32) -> u32 {
    let k = if y1 > y0 { row - y0 } else { y0 - row };
    let keep = 256 - (k * 256 / n) as u32;
    keep * keep / 256
}

/// `fade_band` towards `page` instead of black (the light page); black is `fade_band` itself.
pub fn fade_band_to(c: &mut Canvas, y0: i32, y1: i32, page: u32) {
    if page == 0 {
        return fade_band(c, y0, y1);
    }
    let n = (y1 - y0).abs().max(1);
    if c.n() != 1 {
        // Painted natively: each design row's share as below, the two of a screen row averaged.
        let w = c.w;
        return rows_over(c, 0, w, band_top(y0, y1, n), band_top(y0, y1, n) + n, |row, bg| mix(bg, page, 255 - band_keep(y0, y1, n, row).min(255)));
    }
    let c_w = c.w;
    for k in 0..n {
        let row = if y1 > y0 { y0 + k } else { y0 - k };
        if row < 0 || row >= c.h {
            continue;
        }
        let keep = 256 - (k * 256 / n) as u32;
        let keep = keep * keep / 256;
        crate::gfx::mix_run(&mut c.pixels_mut()[(row * c_w) as usize..((row + 1) * c_w) as usize], page, 255 - keep.min(255));
    }
}

/// Black rising over rows `y0..y1`: none at `y0`, all at `y1` (or the other way round when `y0 > y1`).
pub fn fade_band(c: &mut Canvas, y0: i32, y1: i32) {
    let n = (y1 - y0).abs().max(1);
    if c.n() != 1 {
        // Painted natively: each design row's share as below, the two of a screen row averaged.
        let w = c.w;
        return rows_over(c, 0, w, band_top(y0, y1, n), band_top(y0, y1, n) + n, |row, bg| shaded(bg, band_keep(y0, y1, n, row)));
    }
    let c_w = c.w;
    for k in 0..n {
        let row = if y1 > y0 { y0 + k } else { y0 - k };
        if row < 0 || row >= c.h {
            continue;
        }
        let keep = 256 - (k * 256 / n) as u32;
        let keep = keep * keep / 256;
        crate::gfx::shade_u32_run(&mut c.pixels_mut()[(row * c_w) as usize..((row + 1) * c_w) as usize], keep);
    }
}

/// A soft shadow: the rectangle (x, y, w, h) darkened by `strength` (0-1), fading out over `blur` pixels.
/// The fall-off is the product of one across and one down, so a frame pays a multiply per pixel.
pub fn soft_shadow(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, blur: i32, strength: f32, clip: (i32, i32)) {
    let c_w = c.w;
    if strength <= 0.0 || w <= 0 || h <= 0 {
        return;
    }
    let blur = blur.max(1);
    let fall = |d: i32| {
        let t = 1.0 - d as f32 / blur as f32;
        if t <= 0.0 {
            0.0
        } else {
            t * t
        }
    };
    let (x0, x1) = ((x - blur).max(0), (x + w + blur).min(c.w));
    // Wholly beside the canvas (a case's shadow past a tile of the Shelf look's row): nothing to darken.
    if x0 >= x1 {
        return;
    }
    let (r0, r1) = ((y - blur).max(clip.0).max(0), (y + h + blur).min(clip.1).min(c.h));
    if r0 >= r1 {
        return;
    }
    let fx_at = |col: i32| -> f32 {
        if col < x0 || col >= x1 {
            0.0
        } else if col < x {
            fall(x - col)
        } else if col >= x + w {
            fall(col - (x + w) + 1)
        } else {
            1.0
        }
    };
    let fy_at = |row: i32| {
        strength
            * fall(if row < y {
                y - row
            } else if row >= y + h {
                row - (y + h) + 1
            } else {
                0
            })
    };
    if c.n() != 1 {
        // Painted natively: the fall-off is a product of one across and one down, so its mean over a screen pixel's
        // four is the product of the two means. Screen columns wholly inside [x, x + w) have horizontal mean 1.0 and
        // execute in one SIMD `shade_u32_run`; only the left/right blur fringes evaluate `fx_at` with zero heap allocs.
        let fy = |row: i32| if (r0..r1).contains(&row) { fy_at(row) } else { 0.0 };
        let (sc0, sc1) = (x0 / 2, ((x1 - 1) / 2 + 1).min(c.stride() as i32));
        // Screen columns whose two design columns both lie in [x.max(x0), (x + w).min(x1)) have across == 1.0.
        let (ix0, ix1) = (x.max(x0), (x + w).min(x1));
        let (in0, in1) = if ix0 < ix1 {
            let a = ((ix0 + 1) / 2).clamp(sc0, sc1);
            let b = (ix1 / 2).clamp(a, sc1);
            (a, b)
        } else {
            (sc0, sc0)
        };
        let (_, sr0, _, gy) = c.cell(0, r0);
        let (_, sr1, _, _) = c.cell(0, r1 - 1);
        let stride = c.stride();
        let rows = (c.pixels().len() / stride.max(1)) as i32;
        let px = c.pixels_mut();
        for sr in sr0.max(0)..(sr1 + 1).min(rows) {
            let top = r0 - gy as i32 + 2 * (sr - sr0);
            let down = (fy(top) + fy(top + 1)) * 0.5;
            if down <= 0.004 {
                continue;
            }
            let line = &mut px[sr as usize * stride..][..stride];
            for sc in sc0..in0 {
                let k = (fx_at(2 * sc) + fx_at(2 * sc + 1)) * 0.5;
                let a = down * k;
                if a > 0.004 {
                    line[sc as usize] = shaded(line[sc as usize], 256 - (a * 256.0) as u32);
                }
            }
            if in0 < in1 {
                let keep = 256 - (down * 256.0) as u32;
                crate::gfx::shade_u32_run(&mut line[in0 as usize..in1 as usize], keep);
            }
            for sc in in1..sc1 {
                let k = (fx_at(2 * sc) + fx_at(2 * sc + 1)) * 0.5;
                let a = down * k;
                if a > 0.004 {
                    line[sc as usize] = shaded(line[sc as usize], 256 - (a * 256.0) as u32);
                }
            }
        }
        return;
    }
    let (in0, in1) = (x.clamp(x0, x1), (x + w).clamp(x0, x1));
    let px = c.pixels_mut();
    for row in r0..r1 {
        let fy = fy_at(row);
        if fy <= 0.004 {
            continue;
        }
        let base = (row * c_w) as usize;
        for col in x0..in0 {
            let a = fy * fall(x - col);
            if a > 0.004 {
                let p = &mut px[base + col as usize];
                *p = shaded(*p, 256 - (a * 256.0) as u32);
            }
        }
        if in0 < in1 {
            let keep = 256 - (fy * 256.0) as u32;
            crate::gfx::shade_u32_run(&mut px[base + in0 as usize..base + in1 as usize], keep);
        }
        for col in in1..x1 {
            let a = fy * fall(col - (x + w) + 1);
            if a > 0.004 {
                let p = &mut px[base + col as usize];
                *p = shaded(*p, 256 - (a * 256.0) as u32);
            }
        }
    }
}

// ---- wood ---------------------------------------------------------------------------------------------

/// Width of the cabinet's side walls as seen from the front.
pub const WALL: i32 = 30;

fn hash(n: u32) -> u32 {
    let mut x = n.wrapping_mul(0x9E37_79B9) ^ 0x85EB_CA6B;
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    x = x.wrapping_mul(0x297A_2D39);
    x ^ (x >> 15)
}

/// Smooth value noise, 0-1.
fn noise(x: f32, seed: u32) -> f32 {
    let i = x.floor();
    let f = x - i;
    let a = (hash(i as i32 as u32 ^ seed.wrapping_mul(7919)) & 0xffff) as f32 / 65535.0;
    let b = (hash((i as i32 + 1) as u32 ^ seed.wrapping_mul(7919)) & 0xffff) as f32 / 65535.0;
    let s = f * f * (3.0 - 2.0 * f);
    a + (b - a) * s
}

/// Grain brightness across the grain, one value per pixel: about 0.86-1.06, with the odd dark streak.
fn grain_table(len: usize, seed: u32) -> Vec<f32> {
    (0..len)
        .map(|u| {
            let u = u as f32;
            let broad = noise(u * 0.035, seed);
            let fine = noise(u * 0.23, seed ^ 11);
            let streak = noise(u * 0.9, seed ^ 17);
            0.86 + 0.13 * broad + 0.07 * fine + if streak > 0.86 { -0.06 } else { 0.0 }
        })
        .collect()
}

/// How far the grain wanders sideways at `v` along it: wood is never quite straight.
fn wander(v: f32, seed: u32) -> f32 {
    5.0 * (v * 0.011 + seed as f32).sin() + 9.0 * noise(v * 0.003, seed ^ 5) + 16.0
}

/// The grain at `u` across, shifted by how far it wanders there.
#[inline]
fn grain(table: &[f32], u: f32, shift: f32) -> f32 {
    let i = (u + shift).max(0.0) as usize;
    table[i.min(table.len() - 1)]
}

fn scale_rgb(c: u32, k: f32) -> u32 {
    let ch = |s: u32| (((c >> s & 0xff) as f32 * k).round().clamp(0.0, 255.0) as u32) << s;
    ch(16) | ch(8) | ch(0)
}

const BACK: u32 = 0x2c2019;
const BOARD_TOP: u32 = 0x6e523d;
const BOARD_EDGE: u32 = 0x56402f;
const WALL_FACE: u32 = 0x4f3a2b;

/// A wood colour in the appearance in use: the dark walnut above, or a light oak on the light page (the same
/// grain and shading, so it reads as the same cabinet in a lighter wood). Stained towards the colours in use
/// (Settings → Look → Theme, `palette::Scheme::wood`), each part as much lighter or darker than the board's
/// top as it was, so the shading stays.
fn wood(walnut: u32) -> u32 {
    // The 2000s room's cabinet is brushed aluminium with dark titanium compartments (`era_room::metal`).
    if metal() {
        let (top, edge, face, back) = crate::era_room::metal(crate::palette::pal().t > 127);
        return match walnut {
            BACK => back,
            BOARD_TOP => top,
            BOARD_EDGE => edge,
            _ => face,
        };
    }
    let oak = match walnut {
        BACK => 0xb09372,
        BOARD_TOP => 0xe2cca8,
        BOARD_EDGE => 0xc9a87f,
        _ => 0xc2a07a,
    };
    let p = crate::palette::pal();
    let plain = p.pick(walnut, oak);
    let s = crate::palette::scheme();
    if s.stain == 0 {
        return plain;
    }
    let top = p.pick(BOARD_TOP, 0xe2cca8);
    let k = (crate::palette::luminance(plain) + 0.05) / (crate::palette::luminance(top) + 0.05);
    let stain = p.pick(s.wood[0], s.wood[1]);
    mix(plain, scale_rgb(stain, k.sqrt() as f32), s.stain as u32)
}

/// Whether the cabinet is metal (the 2000s room): its grain then runs along the boards, brushed, not up the wood.
fn metal() -> bool {
    crate::palette::era_now() == Some(crate::era_room::Era::TwoThousands)
}

/// One compartment of the cabinet, `w` wide: the back panel `inner` pixels high (shaded under the board above
/// and towards the walls), the walls at both sides, then the board the cases stand on (`BOARD` high).
pub fn compartment(w: i32, inner: i32, seed: u32) -> Pic {
    if crate::palette::era_now() == Some(crate::era_room::Era::NightExpress) {
        return crate::era_room::night_express::compartment(w, inner, crate::palette::pal().is_light());
    }
    let h = inner + BOARD;
    let mut p = Pic::new(w, h, OPAQUE);
    let (back_c, wall_face, board_top, board_edge) = (wood(BACK), wood(WALL_FACE), wood(BOARD_TOP), wood(BOARD_EDGE));
    let wood_tex = crate::palette::custom_wood_texture();
    let sample_wood = |x: i32, y: i32, fallback: u32, part_k: f32, k: f32| -> u32 {
        if let Some(ref tex) = wood_tex {
            let tw = tex.w.max(1) as usize;
            let th = tex.h.max(1) as usize;
            let tx = (x.rem_euclid(tex.w.max(1))) as usize % tw;
            let ty = ((y + (seed as i32) * 37).rem_euclid(tex.h.max(1))) as usize % th;
            fast(tex.px[ty * tw + tx] & 0x00ff_ffff, part_k * k)
        } else {
            fast(fallback, k)
        }
    };
    let top_face = 9;
    let back = grain_table(w as usize + 64, seed);
    let walls = grain_table(4 * WALL as usize + 64, seed ^ 0x51);
    let board = grain_table(3 * BOARD as usize + 64, seed ^ 0x77);
    let brushed = metal();
    let drift: Vec<f32> = (0..w)
        .map(|x| if brushed { 0.0 } else { 3.0 * (x as f32 * 0.004 + seed as f32).sin() + 4.0 + 2.0 * noise(x as f32 * 0.02, seed) })
        .collect();
    // Per column: how far from a wall (darker near them), and whether it is the wall's inner side.
    let from_wall: Vec<i32> = (0..w).map(|x| (x - WALL).min(w - WALL - 1 - x)).collect();
    let col_ao: Vec<f32> = from_wall.iter().map(|&d| 0.72 + 0.28 * (d as f32 / 60.0).clamp(0.0, 1.0)).collect();
    for y in 0..h {
        let shift = wander(y as f32 + seed as f32 * 300.0, seed);
        let row = &mut p.px[(y * w) as usize..((y + 1) * w) as usize];
        // The walls' front edges: vertical grain, a lit edge on the inside, a dark one outside.
        for x in (0..WALL).chain(w - WALL..w) {
            let local = if x < WALL { x } else { w - 1 - x };
            let side = if x < WALL { 0.0 } else { WALL as f32 * 1.7 };
            let edge = if local == WALL - 1 {
                1.22
            } else if local == 0 {
                0.7
            } else {
                1.0
            };
            let gk = if wood_tex.is_some() { edge } else { grain(&walls, local as f32 * 1.6 + side, shift * 0.5) * edge };
            row[x as usize] = OPAQUE | sample_wood(x, y, wall_face, 0.78, gk);
        }
        if y < inner {
            // The back panel, in shadow under the board above, near the walls and at the floor.
            let top = (y as f32 / 70.0).min(1.0);
            let row_ao = (0.42 + 0.58 * top * top) * if y > inner - 10 { 0.86 } else { 1.0 };
            let side_k = 0.62 * (0.75 + 0.25 * top);
            let i = shift.max(0.0) as usize;
            // Brushed metal: the grain runs across, one value a row (a little of the wood's along it for life).
            let across = back[(y as usize * 3) % back.len()];
            for x in WALL..w - WALL {
                let k = if wood_tex.is_some() {
                    1.0
                } else if brushed {
                    0.6 * across + 0.4 * (0.93 + 0.07 * back[(x as usize + i).min(back.len() - 1)])
                } else {
                    back[(x as usize + i).min(back.len() - 1)]
                };
                row[x as usize] = OPAQUE
                    | if from_wall[x as usize] < 10 {
                        // The wall's inner side, seen at an angle.
                        sample_wood(x, y, wall_face, 0.78, side_k * k)
                    } else {
                        sample_wood(x, y, back_c, 0.55, k * row_ao * col_ao[x as usize])
                    };
            }
        } else if y < inner + top_face {
            // The board's top, lighter towards its front.
            let t = 0.82 + 0.18 * (y - inner) as f32 / top_face as f32;
            for x in WALL..w - WALL {
                let gk = if wood_tex.is_some() { t } else { grain(&board, (y - inner) as f32 * 3.0, drift[x as usize]) * t };
                row[x as usize] = OPAQUE | sample_wood(x, y, board_top, 1.0, gk);
            }
        } else {
            // The board's front edge: a lit top line, grain along it, dark underneath.
            let e = y - inner - top_face;
            let edge = match e {
                0 => 1.32,
                1 => 1.14,
                _ if e >= BOARD - top_face - 2 => 0.62,
                _ => 1.0 - (e as f32 / (BOARD - top_face) as f32) * 0.12,
            };
            for x in WALL..w - WALL {
                let gk = if wood_tex.is_some() { edge } else { grain(&board, (y - inner) as f32 * 2.6, drift[x as usize] * 1.5) * edge };
                row[x as usize] = OPAQUE | sample_wood(x, y, board_edge, 0.86, gk);
            }
        }
    }
    p
}

/// `scale_rgb` in whole numbers, for the hundreds of thousands of pixels of a compartment.
#[inline]
fn fast(c: u32, k: f32) -> u32 {
    let k = (k.max(0.0) * 256.0) as u32;
    let ch = |s: u32| (((c >> s & 0xff) * k) >> 8).min(255) << s;
    ch(16) | ch(8) | ch(0)
}

/// The cabinet's top board, `h` high, above the first shelf.
pub fn top_board(w: i32, h: i32) -> Pic {
    if crate::palette::era_now() == Some(crate::era_room::Era::NightExpress) {
        return crate::era_room::night_express::board(w, h, crate::palette::pal().is_light());
    }
    let mut p = Pic::new(w, h, OPAQUE);
    let board_edge = wood(BOARD_EDGE);
    let wood_tex = crate::palette::custom_wood_texture();
    let table = grain_table(3 * h as usize + 64, 0x1234);
    let brushed = metal();
    let drift: Vec<_> = (0..w).map(|x| if brushed { 0.0 } else { 3.0 * (x as f32 * 0.004).sin() + 4.0 + 2.0 * noise(x as f32 * 0.02, 9) }).collect();
    for (y, row) in (0..h).zip(p.px.chunks_exact_mut(p.w as usize)) {
        let shade = if y == 0 { 1.3 } else if y >= h - 3 { 0.66 } else { 1.0 };
        if let Some(ref tex) = wood_tex {
            let tw = tex.w.max(1) as usize;
            let th = tex.h.max(1) as usize;
            let ty = (y as usize) % th;
            for (x, pixel) in row.iter_mut().enumerate() {
                *pixel = OPAQUE | fast(tex.px[ty * tw + (x % tw)] & 0x00ff_ffff, 0.86 * shade);
            }
        } else {
            for (pixel, &drift) in row.iter_mut().zip(&drift) {
                *pixel = OPAQUE | scale_rgb(board_edge, grain(&table, y as f32 * 2.2, drift) * shade);
            }
        }
    }
    p
}

// ---- cases ----------------------------------------------------------------------------------------------

/// The colours of one game's case: the spine and label colour from its cover, its system's colour for the
/// band at the top of a disc case's spine, and the plastic of a cartridge.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Look {
    pub color: u32,
    pub band: u32,
    pub plastic: u32,
    /// A game without any box art: its case, cartridge and disc are home-made (masking tape and marker,
    /// `tape_label`), `color` the plain case's.
    pub tape: bool,
}

/// The Famicom and NES share a label source, but the Famicom shell is a short,
/// wide cartridge. Keep the printed centre from the NES template (136 by 152)
/// inside a recessed label, with moulded grips and a dark connector lip.
pub fn famicom_cartridge(source: &Pic, width: i32) -> Pic {
    let mut cart = Pic::new(112, 72, 0);
    for (x, y, w, h, color) in [
        (3, 0, 106, 72, 0x622932), (0, 3, 112, 64, 0x622932),
        (2, 4, 108, 61, 0xc65319), (4, 2, 104, 60, 0xffb523),
        (5, 3, 102, 3, 0xffe98e), (5, 7, 2, 51, 0xffd958),
        (8, 63, 96, 6, 0xe57918), (12, 65, 88, 3, 0xffb523),
        (16, 8, 80, 51, 0xffd958), (16, 7, 80, 50, 0x9b3e20),
        (18, 9, 76, 46, 0xffefbf),
    ] {
        cart.fill(x, y, w, h, OPAQUE | color);
    }
    for x in [7, 98] {
        for y in (18..48).step_by(5) {
            cart.fill(x, y, 7, 2, 0xffdc7316);
            cart.fill(x, y + 2, 7, 1, 0xffffdc6b);
        }
    }
    // Keep the entire upright NES sticker in proportion inside the wider recess.
    let ((sw, sh), (x, y, w, h)) = crate::media::label_cell(crate::media::Game::Nes).unwrap();
    let (left, top) = (x * source.w / sw, y * source.h / sh);
    let (right, bottom) = ((x + w) * source.w / sw, (y + h) * source.h / sh);
    let label = Image {
        w: (right - left) as u32,
        h: (bottom - top) as u32,
        px: (top..bottom).flat_map(|row| source.px[(row * source.w + left) as usize..(row * source.w + right) as usize].iter().copied()).collect(),
    };
    let fitted = cover_fit(&label, 72, 42);
    for (row, pixels) in fitted.px.chunks_exact(72).enumerate() {
        let start = (11 + row) * 112 + 20;
        for (dst, src) in cart.px[start..start + 72].iter_mut().zip(pixels) {
            *dst = OPAQUE | *src;
        }
    }
    cart.scaled(width, (width * cart.h + cart.w / 2) / cart.w)
}

/// Cartridge plastic per system, muted; others get a dark grey.
pub fn plastic(system: &str) -> u32 {
    match system {
        "gb" | "gbh" | "virtualboy" => 0xa9a6a0,
        "gbc" | "gbch" => 0x8d9097,
        "gba" | "gbah" => 0x3f3e48,
        "nes" | "nesh" | "famicom" | "fds" => 0x8b8a87,
        "snes" | "snesh" | "sfc" => 0x9c99a2,
        "n64" => 0x3a3a3f,
        "megadrive" | "genesis" | "megadrive-japan" | "megadriveh" | "genh" | "sega32x" | "mastersystem" | "sg-1000" => 0x1f1f21,
        "pico-8" | "pico8" | "tic-80" => 0x2c2a35,
        _ => 0x2e2e33,
    }
}

/// The title along a spine in `face`, read top to bottom: `len` pixels from `y0`, centred across `x0 .. x0 + thick`.
#[allow(clippy::too_many_arguments)]
pub fn spine_title(text: &mut Text, p: &mut Pic, face: Face, title: &str, px: u32, x0: i32, thick: i32, y0: i32, len: i32, ink: u32) {
    p.changed();
    // As thick as the case: the design's size whatever Settings → Text size says (`type_scale`).
    let _fixed = crate::type_scale::fixed();
    let title = text.fit(face, px, title, len);
    let tw = text.width(face, px, &title).max(1);
    let th = (px as i32 * 3 / 2).max(1);
    let mut buf = vec![0u32; (tw + 4) as usize * th as usize];
    {
        let mut c = Canvas::new(&mut buf, (tw + 4) as u32, th as u32);
        text.draw(&mut c, face, px, 2, px as i32, 0xffffff, &title);
    }
    let bw = tw + 4;
    let rows: Vec<i32> = (0..th).filter(|&r| (0..bw).any(|x| buf[(r * bw + x) as usize] & 0xff != 0)).collect();
    let (Some(&top), Some(&bottom)) = (rows.first(), rows.last()) else { return };
    // Centred on the capitals and the lower case, not on the box with room for descenders.
    let ink_h = bottom - top + 1;
    let right = x0 + (thick + ink_h) / 2 - 1;
    let start = y0 + (len - tw) / 2;
    for ty in top..=bottom {
        for tx in 0..bw {
            let a = buf[(ty * bw + tx) as usize] & 0xff;
            if a > 0 {
                p.blend(right - (ty - top), start + tx - 2, ink, a);
            }
        }
    }
}





/// `img` cut to the shape `w` x `h` (centred) and box-filtered to that size: how a cover fills a label.
pub fn cover_fill(img: &Image, w: i32, h: i32) -> Image {
    let (w, h) = (w.max(1) as u32, h.max(1) as u32);
    if img.w == 0 || img.h == 0 {
        return Image {
            w,
            h,
            px: vec![0; (w * h) as usize],
        };
    }
    // The part of the picture with the label's shape.
    let (sw, sh) = if img.w as u64 * h as u64 > img.h as u64 * w as u64 {
        ((img.h as u64 * w as u64 / h as u64).max(1) as u32, img.h)
    } else {
        (img.w, (img.w as u64 * h as u64 / w as u64).max(1) as u32)
    };
    let (ox, oy) = ((img.w - sw) / 2, (img.h - sh) / 2);
    let x_spans: Vec<(usize, usize)> = (0..w)
        .map(|tx| {
            let x0 = (ox + tx * sw / w) as usize;
            let x1 = (ox + ((tx + 1) * sw / w).max(tx * sw / w + 1)).min(img.w) as usize;
            (x0, x1)
        })
        .collect();
    let iw = img.w as usize;
    let mut px = Vec::with_capacity((w * h) as usize);
    for ty in 0..h {
        let y0 = (oy + ty * sh / h) as usize;
        let y1 = (oy + ((ty + 1) * sh / h).max(ty * sh / h + 1)).min(img.h) as usize;
        let rows = y1.saturating_sub(y0) as u32;
        for &(x0, x1) in &x_spans {
            let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
            for sy in y0..y1 {
                let row = &img.px[sy * iw + x0..sy * iw + x1];
                for &p in row {
                    r += (p >> 16) & 0xff;
                    g += (p >> 8) & 0xff;
                    b += p & 0xff;
                }
            }
            let n = (rows * x1.saturating_sub(x0) as u32).max(1);
            px.push((r / n) << 16 | (g / n) << 8 | (b / n));
        }
    }
    Image { w, h, px }
}

/// The whole cover in a label `w` x `h`, undistorted: scaled down (averaging, so it stays smooth) until it fits, in
/// the middle, the rest of the label in the colour of the cover's edge a little darker, as a printed label's margin.
/// Box art rarely has its label's shape (a Game Boy Advance box is near square, its cartridge's label wide); filling
/// the label cut off the box's sides and top.
pub fn cover_fit(img: &Image, w: i32, h: i32) -> Image {
    fit_with(img, w, h, 0.0, 50)
}

/// What of a cover a DS or 3DS case may cut off along its longer side (its scan's margin, both ends together) to fill
/// more of the insert: the box art of these cases is nearly square, their insert taller (`cover_fit_case`).
pub const CASE_TRIM: f32 = 0.10;

/// `cover_fit` for a case's insert `m`: a DS or 3DS case's cover may lose up to [`CASE_TRIM`] of its longer side and
/// the rest of the insert takes the cover's own edge colour, not a darker margin (thick
/// grey bars above and below Mario Kart DS); a PlayStation jewel case sits in a clear acrylic frame so wide full-case
/// scans fill edge-to-edge and square booklets sit flush right beside a clear ribbed hinge rather than an opaque black
/// bar. Every other case as `cover_fit`.
pub fn cover_fit_case(img: &Image, w: i32, h: i32, m: crate::media::Medium) -> Image {
    if m == crate::media::Medium::Ps1 {
        return fit_ps1_clear_jewel(img, w, h);
    }
    if matches!(m, crate::media::Medium::Ds | crate::media::Medium::N3ds) {
        // The game card reuses this insert. Only enlarge through a plain scan border,
        // never through lettering on a printed edge.
        let wide = img.w as u64 * h.max(1) as u64 > img.h as u64 * w.max(1) as u64;
        let (long, across) = if wide { (img.w, img.h) } else { (img.h, img.w) };
        let border = (long as f32 * CASE_TRIM / 2.0).ceil() as u32;
        let plain = long > 0 && across > 0 && [0, long - 1].into_iter().all(|edge| {
            let at = |i: u32, j: u32| img.px[(if wide { j * img.w + i } else { i * img.w + j }) as usize];
            let colour = at(edge, 0);
            (0..border).all(|d| (0..across).all(|j| at(edge.abs_diff(d), j) == colour))
        });
        fit_with(img, w, h, if plain { CASE_TRIM } else { 0.0 }, 0)
    } else {
        cover_fit(img, w, h)
    }
}

/// Paints a dark smoked translucent ribbed acrylic jewel-case hinge strip into `rect` of `px` (`stride` pixels wide).
/// Matches the dark anthracite polycarbonate tray visible behind the clear outer rim on real PlayStation jewel cases:
/// dark smoked acrylic with subtle light-grey horizontal rib glints (never milky white and never a flat opaque black bar).
/// Set `opaque_alpha` for `Pic` (0xff00_0000) or false for `Image`.
pub(crate) fn paint_clear_jewel_hinge(px: &mut [u32], stride: i32, (rx, ry, rw, rh): (i32, i32, i32, i32), tint: u32, opaque_alpha: bool) {
    if rw <= 0 || rh <= 0 || stride <= 0 {
        return;
    }
    let alpha = if opaque_alpha { OPAQUE } else { 0 };
    // Dark smoked-anthracite polycarbonate tone matching real PlayStation jewel-case trays (mean luma ~50-65),
    // gently harmonized with a whisper of the cover's own palette.
    let soft_tint = mix(tint & 0xffffff, 0x30343c, 232);
    let base = mix(0x2b2f37, soft_tint, 56);
    // Molded horizontal grip ribs (~18 down the case height, at least 3 px per rib so small screens stay sharp).
    let period = (rh as f32 / 18.0).max(3.0);
    let max_x = stride;
    let max_y = (px.len() as i32) / stride;
    let y0 = ry.max(0);
    let y1 = (ry + rh).min(max_y);
    let x0 = rx.max(0);
    let x1 = (rx + rw).min(max_x);
    for y in y0..y1 {
        let ly = y - ry;
        let phase = (ly as f32 % period) / period;
        // Molded dark smoked-acrylic rib profile: fine light-grey top catch, curved charcoal rib body,
        // subtle lower edge catch, and deep smoked groove between ribs.
        let rib_tone = if ly < 2 || ly >= rh - 2 {
            mix(base, 0x181a1f, 128)
        } else if phase < 0.20 {
            let k = 1.0 - phase / 0.20;
            mix(base, 0x9aa2ae, (72.0 + k * 54.0) as u32)
        } else if phase < 0.44 {
            let k = (phase - 0.20) / 0.24;
            mix(mix(base, 0x5c626d, 56), base, (k * 255.0) as u32)
        } else if phase < 0.58 {
            let k = (phase - 0.44) / 0.14;
            mix(base, 0x7e8692, (42.0 + k * 48.0) as u32)
        } else if phase < 0.88 {
            let k = (phase - 0.58) / 0.30;
            mix(base, 0x0e1014, (96.0 + k * 104.0) as u32)
        } else {
            let k = (phase - 0.88) / 0.12;
            mix(mix(base, 0x0e1014, 180), mix(base, 0x707783, 48), (k * 255.0) as u32)
        };
        // Gentle overhead light falloff along the acrylic height.
        let v_sheen = (1.0 - (ly as f32 / rh.max(1) as f32 - 0.30).abs() * 1.1).clamp(0.0, 1.0);
        let row_base = mix(rib_tone, 0x6c737f, (v_sheen * 24.0) as u32);
        let row_off = (y * stride) as usize;
        for x in x0..x1 {
            let lx = x - rx;
            let u = (lx as f32 + 0.5) / rw.max(1) as f32;
            // Left-biased cylindrical glass catch tapering softly darker toward the inner booklet edge.
            let left_catch = (1.0 - ((u - 0.22) / 0.36).abs()).clamp(0.0, 1.0);
            let smooth = left_catch * left_catch * (3.0 - 2.0 * left_catch);
            let right_shade = ((u - 0.45) / 0.55).clamp(0.0, 1.0);
            let lit = mix(
                mix(row_base, 0x9aa2af, (smooth * 46.0) as u32),
                0x121418,
                (right_shade * 68.0) as u32,
            );
            let c = if lx == 0 {
                // Thin recessed seam separating the bright clear outer rim from the dark smoked tray.
                mix(lit, 0x101216, 130)
            } else if lx == 1 && rw >= 4 {
                // Subtle inner acrylic highlight catching along the left edge of the ribs.
                mix(lit, 0x868e9a, 54)
            } else if lx == rw - 1 && rw >= 3 {
                // Subtle translucent glass divider line framing where the booklet begins.
                mix(lit, 0x5d6470, 58)
            } else if lx == rw - 2 && rw >= 5 {
                // Thin inner tray shadow just behind the booklet lip.
                mix(lit, 0x101216, 105)
            } else {
                lit
            };
            px[row_off + x as usize] = alpha | c;
        }
    }
}

/// Fits a PlayStation cover into its wide clear jewel-case window (`w` x `h`, ~1.15:1) without cropping or distorting:
/// wide full-case covers (such as 320x275 ScreenScraper scans that already carry the hinge) fill width edge-to-edge;
/// square booklets (NTSC with black PlayStation banner or PAL/JP 1:1 covers) sit flush right against the opening edge
/// with a dark smoked-acrylic ribbed hinge filling the left tray space.
fn fit_ps1_clear_jewel(img: &Image, w: i32, h: i32) -> Image {
    let (w_u, h_u) = (w.max(1) as u32, h.max(1) as u32);
    if img.w == 0 || img.h == 0 {
        return Image { w: w_u, h: h_u, px: vec![0; (w_u * h_u) as usize] };
    }
    let wide = img.w as u64 * h_u as u64 >= img.h as u64 * w_u as u64;
    if wide {
        // Wide full-case cover: fill full width, keep cover's own edge colour on any 1-2 px top/bottom margin.
        return fit_with(img, w, h, 0.0, 0);
    }
    // Square or narrower booklet: fit full height and align flush right, leaving the clear acrylic hinge on the left.
    let fw = ((img.w as f32 * h_u as f32 / img.h as f32).round() as u32).clamp(1, w_u);
    let fh = h_u;
    let scaled = img.resized(fw as i32, fh as i32);
    let ox = w_u - fw;
    // Sample average cover edge colour to gently harmonize the translucent clear hinge.
    let (mut r, mut g, mut b, mut n) = (0u64, 0u64, 0u64, 0u64);
    for (x, y) in (0..img.w).flat_map(|x| [(x, 0), (x, img.h - 1)]).chain((0..img.h).flat_map(|y| [(0, y), (img.w - 1, y)])) {
        let p = img.px[(y * img.w + x) as usize];
        r += (p >> 16 & 0xff) as u64;
        g += (p >> 8 & 0xff) as u64;
        b += (p & 0xff) as u64;
        n += 1;
    }
    let n = n.max(1);
    let edge = ((r / n) << 16 | (g / n) << 8 | (b / n)) as u32;
    let mut px = vec![0u32; (w_u * h_u) as usize];
    if ox > 0 {
        paint_clear_jewel_hinge(&mut px, w_u as i32, (0, 0, ox as i32, h_u as i32), edge, false);
    }
    for y in 0..fh {
        let dst = (y * w_u + ox) as usize;
        px[dst..dst + fw as usize].copy_from_slice(&scaled.px[(y * fw) as usize..((y + 1) * fw) as usize]);
    }
    Image { w: w_u, h: h_u, px }
}

/// `cover_fit` that may cut off `trim` of the cover's overflowing side to fill more, its margin darkened by `darken`.
fn fit_with(img: &Image, w: i32, h: i32, trim: f32, darken: u32) -> Image {
    let (w, h) = (w.max(1) as u32, h.max(1) as u32);
    if img.w == 0 || img.h == 0 {
        return Image { w, h, px: vec![0; (w * h) as usize] };
    }
    // The cover's size in the label: its height or its width the label's (and with a trim a little more of it shown,
    // its overflowing side cut in the middle).
    let wide = img.w as u64 * h as u64 > img.h as u64 * w as u64;
    let (fw, fh) = if wide {
        (w, ((img.h as f32 * w as f32 / (img.w as f32 * (1.0 - trim))) as u32).clamp(1, h))
    } else {
        (((img.w as f32 * h as f32 / (img.h as f32 * (1.0 - trim))) as u32).clamp(1, w), h)
    };
    let scaled = if trim > 0.0 { cover_fill(img, fw as i32, fh as i32) } else { img.resized(fw as i32, fh as i32) };
    // The margin: the average of the cover's outermost pixels.
    let (mut r, mut g, mut b, mut n) = (0u64, 0u64, 0u64, 0u64);
    for (x, y) in (0..img.w).flat_map(|x| [(x, 0), (x, img.h - 1)]).chain((0..img.h).flat_map(|y| [(0, y), (img.w - 1, y)])) {
        let p = img.px[(y * img.w + x) as usize];
        r += (p >> 16 & 0xff) as u64;
        g += (p >> 8 & 0xff) as u64;
        b += (p & 0xff) as u64;
        n += 1;
    }
    let n = n.max(1);
    let margin = mix(((r / n) << 16 | (g / n) << 8 | b / n) as u32, 0x000000, darken);
    let mut px = vec![margin; (w * h) as usize];
    let (ox, oy) = ((w - fw) / 2, (h - fh) / 2);
    for y in 0..fh {
        let dst = ((oy + y) * w + ox) as usize;
        px[dst..dst + fw as usize].copy_from_slice(&scaled.px[(y * fw) as usize..((y + 1) * fw) as usize]);
    }
    Image { w, h, px }
}

/// A label for a game without box art: its colour, its console and its name, clearly not a real cover. Laid out as a
/// printed title card: the picture (the console, or the emblem of a box that isn't a game: Favourites' star, the
/// search's glass) and the name under it, centred, the pair a little above the label's middle (it read as an empty
/// box with both at the top).
pub fn plain_label(text: &mut Text, p: &mut Pic, (x, y, w, h): (i32, i32, i32, i32), look: Look, title: &str, art: Option<&Sprite>) {
    p.changed();
    // A game without any box art: plain, with the name on a strip of masking tape (`tape_label`).
    if look.tape {
        p.fill(x, y, w, h, OPAQUE | look.color);
        crate::tape_label::on_label(text, p, (x, y, w, h), title);
        return;
    }
    text.literal(|text| {
    for row in 0..h {
        let c = mix(look.color, 0x000000, 20 + (row as u32 * 90 / h.max(1) as u32));
        p.fill(x, y + row, w, 1, OPAQUE | c);
    }
    let ink = ink_on(mix(look.color, 0x000000, 60));
    // Printed on the cover: its size follows the case, not Settings → Text size.
    let _fixed = crate::type_scale::fixed();
    let plan = plain_plan(text, (w, h), title, art);
    // Keep the system-colour rules clear of the title even on a short label.
    let unit = (w.min(h) / 40).max(1);
    if art.is_none() && plan.words_top > h / 9 + 5 * unit {
        let stripe = mix(look.band, ink, 78);
        let left = x + w / 6;
        p.fill(left, y + h / 9, w * 2 / 3, unit * 2, OPAQUE | stripe);
        p.fill(left, y + h / 9 + unit * 3, w / 4, unit, OPAQUE | stripe);
        p.fill(left, y + h - h / 9 - unit, w * 2 / 3, unit, OPAQUE | stripe);
    }
    if let Some(fitted) = &plan.fitted {
        let ax = x + (w - fitted.w as i32) / 2;
        for sy in 0..fitted.h as i32 {
            for sx in 0..fitted.w as i32 {
                let s = fitted.px[(sy * fitted.w as i32 + sx) as usize];
                if s >> 24 != 0 {
                    p.blend_changed(ax + sx, y + plan.art_top + sy, s & 0xffffff, 255);
                }
            }
        }
    }
    let px = plan.px;
    let mut base = y + plan.words_top + px as i32;
    let lines: Vec<String> = plan.lines.iter().take(3).map(|line| text.fit(Face::Title, px, line, plan.max_w)).collect();
    crate::media::note_front(title, &lines, px);
    for line in lines {
        let lw = text.width(Face::Title, px, &line);
        let mut buf = vec![0u32; (w * (px as i32 * 3 / 2)) as usize];
        {
            let mut c = Canvas::new(&mut buf, w as u32, (px * 3 / 2) as u32);
            text.draw(&mut c, Face::Title, px, (w - lw) / 2, px as i32, 0xffffff, &line);
        }
        for ty in 0..px as i32 * 3 / 2 {
            for tx in 0..w {
                let a = buf[(ty * w + tx) as usize] & 0xff;
                p.blend_changed(x + tx, base - px as i32 + ty, ink, a);
            }
        }
        base += plan.step;
        if base > y + h {
            break;
        }
    }
    })
}

/// How a plain label of `w` x `h` sets its picture and name: the same numbers paint it ([`plain_label`]) and say where
/// the printed words are ([`plain_zones`]).
struct PlainPlan {
    px: u32,
    lines: Vec<String>,
    step: i32,
    max_w: i32,
    /// The console, fitted, where it fits above the name.
    fitted: Option<Sprite>,
    /// Tops of the picture and of the name's first line, from the label's top.
    art_top: i32,
    words_top: i32,
}

fn plain_plan(text: &mut Text, (w, h): (i32, i32), title: &str, art: Option<&Sprite>) -> PlainPlan {
    // A game's name as it is, word for word: split over two lines, each is measured and painted as a string of its own,
    // and "Sonic Adventure" read "Sonic Aventura" in Spanish (new-player walk 2026-11-02).
    // A sixth of the label, or smaller until the name fits in two lines (never a lone word of it on a line of its
    // own), at the sizes the app paints anyway: a front made in a frame draws no letters of its own
    // (tests/shelf_moves.rs). 18 and 20 only for a long word on a small case ("Überrasch mich" at 1024x768 ended
    // "Überras…", taste pass 0.2). A name too long even then ends in "…".
    let sizes = [18u32, 20, 24, 28, 30, 37, 44, 50];
    let max_w = w - w / 6;
    let mut px = sizes.into_iter().rev().find(|&s| s >= 24 && s as i32 <= w / 6).unwrap_or(24);
    let mut lines = text.wrap(Face::Title, px, title, max_w);
    // Smaller also while a word is wider than the label on its own (a wide font: "Favorite" over "n").
    while lines.len() > 2 || !text.words_fit(Face::Title, px, title, max_w) {
        // A system card without a console has room for a third line of whole words.
        if art.is_none() && lines.len() == 3 && h >= 6 * px as i32 && text.words_fit(Face::Title, px, title, max_w) {
            break;
        }
        match sizes.into_iter().rev().find(|&s| s < px) {
            Some(smaller) => {
                px = smaller;
                lines = text.wrap(Face::Title, px, title, max_w);
            }
            // A word still too wide at the smallest size: the name on one line, ending in "…", not a word in pieces.
            None if !text.words_fit(Face::Title, px, title, max_w) => {
                lines = vec![title.to_string()];
                break;
            }
            None => {
                lines = text.wrap_at_most(Face::Title, px, title, max_w, 2);
                break;
            }
        }
    }
    if lines.len() == 2 {
        lines = balanced(text, px, title, max_w).unwrap_or(lines);
    }
    let step = px as i32 * 11 / 10;
    let words_h = lines.len() as i32 * step;
    // The console only where the whole name still fits under it: a short label gives its room to the name.
    let gap = h / 16;
    let fitted = art
        .filter(|_| h > 120 && h - h / 5 - words_h - gap >= h / 4)
        .map(|art| art.fitted_kept(w * 4 / 5, (h / 2).min(h - h / 5 - words_h - gap)))
        .filter(|f| f.w > 0 && f.h > 0);
    let block_h = fitted.as_ref().map_or(0, |f| f.h as i32 + gap) + words_h;
    // A little above the middle, where the eye puts the middle of a card.
    let art_top = ((h - block_h) * 2 / 5).max(h / 12);
    let words_top = art_top + fitted.as_ref().map_or(0, |f| f.h as i32 + gap);
    PlainPlan { px, lines, step, max_w, fitted, art_top, words_top }
}

/// What a plain label of `label` (x, y, w, h) prints, as rectangles on the front: the name (its lines, as wide as the
/// widest) and, where it fits, the console above it. Stickers keep off them (`case_stickers::layout_around`).
pub fn plain_zones(text: &mut Text, (x, y, w, h): (i32, i32, i32, i32), title: &str, art: Option<&Sprite>) -> Vec<(i32, i32, i32, i32)> {
    text.literal(|text| {
        let _fixed = crate::type_scale::fixed();
        let plan = plain_plan(text, (w, h), title, art);
        let mut widest = 0;
        for l in plan.lines.iter().take(3) {
            let l = text.fit(Face::Title, plan.px, l, plan.max_w);
            widest = widest.max(text.width(Face::Title, plan.px, &l));
        }
        let words = (x + (w - widest) / 2, y + plan.words_top, widest, plan.lines.len().min(3) as i32 * plan.step);
        let mut out = vec![words];
        if let Some(f) = &plan.fitted {
            out.push((x + (w - f.w as i32) / 2, y + plan.art_top, f.w as i32, f.h as i32));
        }
        out
    })
}

/// `title` on two lines of about the same width, at most `max` wide ("Gran" over "Turismo 4", not "Gran Turismo" over
/// a lone "4"): the narrowest width that still takes it in two lines. `None` when it needs more than two.
fn balanced(text: &mut Text, px: u32, title: &str, max: i32) -> Option<Vec<String>> {
    let (mut lo, mut hi) = (text.width(Face::Title, px, title) / 2, max);
    let whole = text.wrap(Face::Title, px, title, hi);
    if whole.len() > 2 {
        return None;
    }
    // Two lines of whole words: a narrower line would break a long word into pieces (`Text::wrap`).
    let words = whole.join(" ");
    while hi - lo > 4 {
        let mid = (lo + hi) / 2;
        let lines = text.wrap(Face::Title, px, title, mid);
        if lines.len() <= 2 && lines.join(" ") == words {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    Some(text.wrap(Face::Title, px, title, hi))
}


/// A soft diagonal reflection of clear plastic over the front.
pub fn sheen(p: &mut Pic, strength: u32) {
    p.changed();
    let (w, h) = (p.w as f32, p.h as f32);
    for y in 0..p.h {
        // Only the columns the band crosses on this row (d within 0.16 of 0.42).
        let dy = (y as f32 / h) * 0.6;
        let x0 = (((0.26 - dy) / 0.8 * w).floor() as i32).clamp(0, p.w);
        let x1 = (((0.58 - dy) / 0.8 * w).ceil() as i32 + 1).clamp(0, p.w);
        for x in x0..x1 {
            let d = (x as f32 / w) * 0.8 + (y as f32 / h) * 0.6;
            let band = (1.0 - ((d - 0.42) / 0.16).abs()).max(0.0);
            if band > 0.0 {
                let i = (y * p.w + x) as usize;
                let px = p.px[i];
                if px >> 24 != 0 {
                    p.px[i] = (px & 0xff00_0000) | mix(px & 0xffffff, 0xffffff, (band * strength as f32) as u32);
                }
            }
        }
    }
}

// ---- a case turning towards you ---------------------------------------------------------------------------

/// Where a case is drawn while it comes out: its middle on screen, how big (screen pixels per shelf pixel),
/// how far it has turned (0 = spine to you, 1 = front to you), and how lit (0-256).
#[derive(Clone, Copy, Debug)]
pub struct Turn {
    pub cx: f32,
    pub cy: f32,
    pub scale: f32,
    pub turned: f32,
    pub shade: u32,
}

const FOCAL: f32 = 1700.0;

/// Draws the case of `size` with its `spine` and `front` pictures (made at any scale) as `turn` says, in a
/// simple perspective: each visible face is a run of columns whose height follows its distance. Returns the
/// screen rectangle it covered.
pub fn draw_turning(c: &mut Canvas, spine: &Pic, front: &Pic, size: Size, turn: Turn, clip: (i32, i32)) -> (i32, i32, i32, i32) {
    draw_turning_glint(c, spine, front, size, turn, None, clip)
}

/// Like [`draw_turning`], with an optional angle-dependent specular [`crate::case_patina::Glint`] over the front face.
pub fn draw_turning_glint(
    c: &mut Canvas,
    spine: &Pic,
    front: &Pic,
    size: Size,
    turn: Turn,
    glint: Option<crate::case_patina::Glint>,
    clip: (i32, i32),
) -> (i32, i32, i32, i32) {
    let th = turn.turned.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2;
    let (sin, cos) = th.sin_cos();
    let (d, w, h) = (size.spine as f32 * turn.scale, size.front as f32 * turn.scale, size.h as f32 * turn.scale);
    // A box standing on its short side (SNES, N64) has a spine taller than its front: the spine goes from its own height
    // to the front's as it turns (the box is laid down as it comes round), never taller than the room it turns in.
    let front_h = size.front_h as f32 * turn.scale;
    let spine_h = (h + (front_h - h) * turn.turned.clamp(0.0, 1.0)).min(((clip.1 - clip.0) as f32).max(front_h));
    // Top view, box centre at the origin, z away from you: the spine is the near face, the front its right side.
    let rot = |x: f32, z: f32| (x * cos + z * sin, -x * sin + z * cos);
    let p1 = rot(-d / 2.0, -w / 2.0);
    let p2 = rot(d / 2.0, -w / 2.0);
    let p3 = rot(d / 2.0, w / 2.0);
    // The corner between spine and front is always the nearest: it keeps its size, the rest recedes.
    let zref = p2.1;
    let project = |(x, z): (f32, f32)| {
        let k = (FOCAL + zref) / (FOCAL + z);
        (turn.cx + x * k, k)
    };
    let (a, b, e) = (project(p1), project(p2), project(p3));
    let mut covered = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    // The spine faces you until the turn is a right angle; the front from the first degree on.
    if cos > 0.001 {
        face(c, spine, a, b, turn.cy, spine_h, shade_for(cos, turn.shade), None, clip, &mut covered);
    }
    if sin > 0.001 {
        face(c, front, b, e, turn.cy, front_h, shade_for(sin, turn.shade), glint, clip, &mut covered);
    }
    (covered.0, covered.1, covered.2 - covered.0, covered.3 - covered.1)
}

/// A case's cover `tex` swinging open towards you about the hinge at its left edge (a jewel or DVD case): `open` 0 shut
/// (the picture as it is at `(x, y)`, `w` x `h`) to 1 at `max_deg`. In the same perspective as [`draw_turning`]: the edge
/// that lifts comes nearer and grows, each column of the picture where it really is, never just squeezed. Lit by `shade`
/// (0-256), darker as it turns from the light. Returns the screen rectangle it covered.
#[allow(clippy::too_many_arguments)]
pub fn draw_hinged(c: &mut Canvas, tex: &Pic, (x, y): (f32, f32), (w, h): (f32, f32), open: f32, max_deg: f32, shade: u32, clip: (i32, i32)) -> (i32, i32, i32, i32) {
    let th = open.clamp(0.0, 1.0) * max_deg.to_radians();
    let (sin, cos) = th.sin_cos();
    // The free edge, w from the hinge, comes towards you by w·sin: nearer is larger.
    let k = FOCAL / (FOCAL - w * sin).max(FOCAL * 0.25);
    let a = (x, 1.0);
    let b = (x + w * cos * k, k);
    let mut covered = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    face(c, tex, a, b, y + h / 2.0, h, shade_for(cos, shade), None, clip, &mut covered);
    if covered.0 == i32::MAX {
        return (x as i32, y as i32, 0, 0);
    }
    (covered.0, covered.1, covered.2 - covered.0, covered.3 - covered.1)
}

fn shade_for(facing: f32, shade: u32) -> u32 {
    ((0.5 + 0.5 * facing) * shade as f32) as u32
}

/// One column of a [`face`]: its rows (r0..r1), the picture's column, where its top is, the step down the picture and
/// how much of the column the face covers (edge columns only partly).
#[derive(Clone, Copy)]
struct FaceCol {
    r0: i32,
    r1: i32,
    tx: i32,
    u: f32,
    top: f32,
    step: f32,
    edge: f32,
}

impl FaceCol {
    const EMPTY: Self = Self { r0: 0, r1: 0, tx: 0, u: 0.0, top: 0.0, step: 0.0, edge: 0.0 };
}

/// The design pixel of `face` at design row `row` of column `k` over `bg` (`bg` itself where nothing is painted).
#[inline(always)]
fn face_px(k: &FaceCol, row: i32, bg: u32, tex: &Pic, shade: u32, inv_h: f32, glint: Option<crate::case_patina::PreparedGlint>) -> u32 {
    if row < k.r0 || row >= k.r1 {
        return bg;
    }
    let ty = (((row as f32 + 0.5 - k.top) * k.step) as i32).clamp(0, tex.h - 1);
    let s = tex.px[(ty * tex.w + k.tx) as usize];
    let alpha = s >> 24;
    if alpha == 0 {
        return bg;
    }
    let mut lit = shaded(s, shade);
    if let Some(g) = glint {
        let v = (ty as f32 * inv_h).clamp(0.0, 1.0);
        lit = g.apply_px(lit, k.u, v);
    }
    let alpha = if k.edge >= 1.0 { alpha } else { (alpha as f32 * k.edge) as u32 };
    if alpha >= 255 {
        lit
    } else {
        mix(bg, lit, alpha)
    }
}

/// [`cells_over`] for a [`face`] (n = 2): the same four calls of [`face_px`] per screen pixel and the same mean, with
/// each screen column's two face columns looked up once instead of once per design pixel. The turning case of the
/// Shelf look went through `cells_over` at about 70 ns a design pixel on the H700 (44 % of a held D-pad's frame,
/// PERF-FEEL.md); bit for bit the same picture (`face_cells_is_cells_over`).
#[allow(clippy::too_many_arguments)]
fn face_cells(c: &mut Canvas, x0: i32, x1: i32, y0: i32, y1: i32, cols: &[FaceCol], tex: &Pic, shade: u32, inv_h: f32, glint: Option<crate::case_patina::PreparedGlint>) {
    let c0 = x0;
    let (x0, x1, y0, y1) = (x0.max(0), x1.min(c.w), y0.max(0), y1.min(c.h));
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let stride = c.stride();
    let rows = (c.pixels().len() / stride.max(1)) as i32;
    let (_, sr0, _, fy) = c.cell(0, y0);
    let (_, sr1, _, _) = c.cell(0, y1 - 1);
    let (sc0, sc1) = ((x0 / 2) as usize, (((x1 - 1) / 2 + 1) as usize).min(stride));
    let col = |x: i32| &cols[(x - c0) as usize];
    let px = c.pixels_mut();
    for sr in sr0.max(0)..(sr1 + 1).min(rows) {
        let top = y0 - fy as i32 + 2 * (sr - sr0);
        let (in0, in1) = (top >= y0, top + 1 < y1);
        let line = &mut px[sr as usize * stride..][..stride];
        for (sc, d) in (sc0..sc1).zip(line[sc0..sc1].iter_mut()) {
            let x = sc as i32 * 2;
            let (l, r) = (x >= x0, x + 1 < x1);
            let bg = *d;
            let (kl, kr) = (l.then(|| col(x)), r.then(|| col(x + 1)));
            let a = match kl { Some(k) if in0 => face_px(k, top, bg, tex, shade, inv_h, glint), _ => bg };
            let b = match kr { Some(k) if in0 => face_px(k, top, bg, tex, shade, inv_h, glint), _ => bg };
            let cc = match kl { Some(k) if in1 => face_px(k, top + 1, bg, tex, shade, inv_h, glint), _ => bg };
            let dd = match kr { Some(k) if in1 => face_px(k, top + 1, bg, tex, shade, inv_h, glint), _ => bg };
            *d = avg4(a, b, cc, dd);
        }
    }
}

/// One face from edge `a` to edge `b`, each (screen x, size factor); the picture runs left to right along it.
#[allow(clippy::too_many_arguments)]
fn face(
    c: &mut Canvas,
    tex: &Pic,
    a: (f32, f32),
    b: (f32, f32),
    cy: f32,
    h: f32,
    shade: u32,
    glint: Option<crate::case_patina::Glint>,
    clip: (i32, i32),
    covered: &mut (i32, i32, i32, i32),
) {
    if b.0 - a.0 < 0.5 {
        return;
    }
    let (x0, x1) = (a.0.floor() as i32, b.0.ceil() as i32);
    let (c0, c1) = (x0.max(0), x1.min(c.w));
    if c0 >= c1 {
        return;
    }
    let span = (c1 - c0) as usize;
    let mut stack_cols = [FaceCol::EMPTY; 1024];
    let mut heap_cols;
    let cols: &mut [FaceCol] = if span <= stack_cols.len() {
        &mut stack_cols[..span]
    } else {
        heap_cols = vec![FaceCol::EMPTY; span];
        &mut heap_cols[..]
    };
    let inv_dx = 1.0 / (b.0 - a.0);
    let tex_w_f = tex.w as f32;
    let tex_h_f = tex.h as f32;
    let (mut lo, mut hi) = (i32::MAX, i32::MIN);
    for (idx, slot) in cols.iter_mut().enumerate() {
        let col = c0 + idx as i32;
        let t = ((col as f32 + 0.5 - a.0) * inv_dx).clamp(0.0, 1.0);
        // Perspective-correct position across the face.
        let u = t * b.1 / ((1.0 - t) * a.1 + t * b.1);
        let k = a.1 + (b.1 - a.1) * t;
        let ch = h * k;
        let top = cy - ch * 0.5;
        let tx = ((u * tex_w_f) as i32).clamp(0, tex.w - 1);
        let (r0, r1) = ((top.floor() as i32).max(clip.0).max(0), ((top + ch).ceil() as i32).min(clip.1).min(c.h));
        let edge = if col == x0 {
            1.0 - (a.0 - x0 as f32)
        } else if col == x1 - 1 {
            1.0 - (x1 as f32 - b.0)
        } else {
            1.0
        };
        *slot = FaceCol { r0, r1, tx, u, top, step: tex_h_f / ch, edge: edge.clamp(0.0, 1.0) };
        if r0 < r1 {
            covered.0 = covered.0.min(col);
            covered.2 = covered.2.max(col + 1);
            covered.1 = covered.1.min(r0);
            covered.3 = covered.3.max(r1);
            lo = lo.min(r0);
            hi = hi.max(r1);
        }
    }
    if lo >= hi {
        return;
    }
    let inv_h = 1.0 / tex.h.max(1) as f32;
    let prepared = glint.map(crate::case_patina::Glint::prepare);
    if c.n() != 1 {
        // Painted natively: the four design pixels of each screen pixel, averaged (`cells_over`'s picture bit for bit).
        return face_cells(c, c0, c1, lo, hi, cols, tex, shade, inv_h, prepared);
    }
    // Row by row: column by column every pixel was 4 KB from the last on the Brick's 1024x768, and the A53 paid a cache miss
    // for each (a turning case took 12.7 of a Shelf frame's 22 ms, BRICK-60FPS.md). Each pixel is the one `paint` gives, with
    // the column's numbers at hand and a whole column's alpha left alone.
    let c_w = c.w as usize;
    let (tw, last) = (tex.w as usize, tex.h - 1);
    let px = c.pixels_mut();
    if let Some(g) = prepared {
        for row in lo..hi {
            let line = &mut px[row as usize * c_w..][c0 as usize..c1 as usize];
            let at = row as f32 + 0.5;
            for (k, d) in cols.iter().zip(line.iter_mut()) {
                if row < k.r0 || row >= k.r1 {
                    continue;
                }
                let ty = (((at - k.top) * k.step) as i32).clamp(0, last) as usize;
                let s = tex.px[ty * tw + k.tx as usize];
                let alpha = s >> 24;
                if alpha == 0 {
                    continue;
                }
                let lit = g.apply_px(shaded(s, shade), k.u, (ty as f32 * inv_h).clamp(0.0, 1.0));
                let alpha = if k.edge >= 1.0 { alpha } else { (alpha as f32 * k.edge) as u32 };
                *d = if alpha >= 255 { lit } else { mix(*d, lit, alpha) };
            }
        }
    } else {
        for row in lo..hi {
            let line = &mut px[row as usize * c_w..][c0 as usize..c1 as usize];
            let at = row as f32 + 0.5;
            for (k, d) in cols.iter().zip(line.iter_mut()) {
                if row < k.r0 || row >= k.r1 {
                    continue;
                }
                let ty = (((at - k.top) * k.step) as i32).clamp(0, last) as usize;
                let s = tex.px[ty * tw + k.tx as usize];
                let alpha = s >> 24;
                if alpha == 0 {
                    continue;
                }
                let lit = shaded(s, shade);
                let alpha = if k.edge >= 1.0 { alpha } else { (alpha as f32 * k.edge) as u32 };
                *d = if alpha >= 255 { lit } else { mix(*d, lit, alpha) };
            }
        }
    }
}

// ---- into the console ---------------------------------------------------------------------------------

/// A compact disc seen from its data side, radius `r`, a hint of the cover's colour in the sheen.
pub fn disc(c: &mut Canvas, cx: i32, cy: i32, r: i32, tint: u32, clip_bottom: i32) {
    let rf = r as f32;
    let base = mix(0xc4c8ce, tint, 18);
    let paint = |col: i32, row: i32, bg: u32| {
        let (dx, dy) = (col - cx, row - cy);
        let d = ((dx * dx + dy * dy) as f32).sqrt();
        let cover = (rf - d + 0.5).clamp(0.0, 1.0);
        if cover <= 0.0 || d < rf * 0.075 {
            return bg;
        }
        let color = if d < rf * 0.2 {
            0x8e939a
        } else if d < rf * 0.3 {
            0xb9bec5
        } else {
            // Silver with a rainbow arc where the light falls.
            let ang = (dy as f32).atan2(dx as f32);
            let sheen = (ang * 2.0 + 0.6).cos().max(0.0).powi(3);
            let hue = ((ang + std::f32::consts::PI) * 3.0 + d * 0.05) % 6.0;
            let rainbow = match hue as i32 {
                0 => 0xe8a0c0,
                1 => 0xa8a0e8,
                2 => 0x90d0e8,
                3 => 0xa0e8b0,
                4 => 0xe8e0a0,
                _ => 0xe8b890,
            };
            mix(mix(base, 0x7c8088, ((d / rf) * 60.0) as u32), rainbow, (sheen * 120.0) as u32)
        };
        mix(bg, color, (cover * 255.0) as u32)
    };
    let (y0, y1) = ((cy - r).max(0), (cy + r + 1).min(c.h).min(clip_bottom));
    let (x0, x1) = ((cx - r).max(0), (cx + r + 1).min(c.w));
    if c.n() != 1 {
        // Painted natively: the four design pixels of each screen pixel as below, averaged.
        return cells_over(c, x0, x1, y0, y1, paint);
    }
    let c_w = c.w;
    for row in y0..y1 {
        for col in x0..x1 {
            let i = (row * c_w + col) as usize;
            c.pixels_mut()[i] = paint(col, row, c.pixels()[i]);
        }
    }
}

/// A UMD: a disc in a small shell with a window. As a real one with its label upright (photos of "Pursuit Force UMD" and
/// "Cars UMD", Commons): the shell is straight at the top and rounded at the bottom, hugging the label.
pub fn umd(c: &mut Canvas, cx: i32, cy: i32, r: i32, tint: u32, clip_bottom: i32) {
    let (w, h) = (r * 2, r * 2 + r / 5);
    let mut p = Pic::new(w, h, OPAQUE | 0x2a2b30);
    p.tint(0, 0, w, 2, 0xffffff, 60);
    p.round([r as f32 * 0.25, r as f32 * 0.25, r as f32 * 0.5, r as f32 * 0.5]);
    blit(c, &p, cx - w / 2, cy - h / 2, 256, (0, clip_bottom));
    disc(c, cx, cy + r / 12, r * 4 / 5, tint, clip_bottom);
}

/// Luma of a colour as a factor for picking a readable plate colour.
pub fn plate_ink(bg: u32) -> u32 {
    if luma(bg) > 120 {
        0x2a1f16
    } else {
        0xd9cbb4
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn fast_glow_and_soft_shadow_match_reference_bit_for_bit() {
        use crate::gfx::{mix, Canvas};
        let (pw, ph) = (80u32, 60u32);
        let start: Vec<u32> = (0..pw * ph).map(|i| (i.wrapping_mul(2_654_435_761) >> 8) & 0x00ff_ffff).collect();
        for n in [1u32, 2] {
            let (w, h) = ((pw * n) as i32, (ph * n) as i32);
            // Reference glow.
            for (cx, cy, rx, ry, col, strength) in [(40, 30, 29, 21, 0xffc070, 0.72f32), (5, 7, 35, 35, 0x80a0ff, 1.0f32), (w - 3, h - 5, 19, 13, 0xffffff, 0.35f32)] {
                let (mut want, mut got) = (start.clone(), start.clone());
                let max = (strength.min(1.0) * 200.0) as u32;
                let (x0, x1) = ((cx - rx).max(0), (cx + rx).min(w));
                let (y0, y1) = ((cy - ry).max(0), (cy + ry).min(h));
                let lit = |x: i32, y: i32, bg: u32| {
                    let (dx, dy) = ((x - cx) as f32 / rx as f32, (y - cy) as f32 / ry as f32);
                    let d = dx * dx + dy * dy;
                    if d >= 1.0 {
                        return bg;
                    }
                    let step = ((1.0 - d) * 4.0).ceil() / 4.0;
                    mix(bg, col, (max as f32 * step * step) as u32)
                };
                {
                    let mut cw = if n == 1 { Canvas::new(&mut want, pw, ph) } else { Canvas::screen(&mut want, (pw, ph), 2) };
                    if n == 1 {
                        for y in y0..y1 {
                            for x in x0..x1 {
                                let i = (y * w + x) as usize;
                                cw.pixels_mut()[i] = lit(x, y, cw.pixels()[i]);
                            }
                        }
                    } else {
                        super::cells_over(&mut cw, x0, x1, y0, y1, lit);
                    }
                }
                {
                    let mut cg = if n == 1 { Canvas::new(&mut got, pw, ph) } else { Canvas::screen(&mut got, (pw, ph), 2) };
                    super::glow(&mut cg, cx, cy, rx, ry, col, strength);
                }
                assert_eq!(got, want, "glow n={n} ({cx},{cy}) {rx}x{ry}");
            }
            // Reference soft_shadow.
            for (x, y, sw, sh, blur, strength, clip) in [(17, 13, 41, 29, 9, 0.55, (0, h)), (-5, 7, 30, 40, 12, 0.7, (10, h - 5)), (51, 33, 3, 5, 8, 0.4, (0, h))] {
                let (mut want, mut got) = (start.clone(), start.clone());
                let fall = |d: i32| {
                    let t = 1.0 - d as f32 / blur as f32;
                    if t <= 0.0 { 0.0 } else { t * t }
                };
                let (x0, x1) = ((x - blur).max(0), (x + sw + blur).min(w));
                let (r0, r1) = ((y - blur).max(clip.0).max(0), (y + sh + blur).min(clip.1).min(h));
                let cols: Vec<f32> = (x0..x1).map(|c| fall(if c < x { x - c } else if c >= x + sw { c - (x + sw) + 1 } else { 0 })).collect();
                let fy_at = |r: i32| strength * fall(if r < y { y - r } else if r >= y + sh { r - (y + sh) + 1 } else { 0 });
                {
                    let mut cw = if n == 1 { Canvas::new(&mut want, pw, ph) } else { Canvas::screen(&mut want, (pw, ph), 2) };
                    if n == 1 {
                        for row in r0..r1 {
                            let fy = fy_at(row);
                            if fy <= 0.0 { continue; }
                            let line = &mut cw.pixels_mut()[(row * w + x0) as usize..(row * w + x1) as usize];
                            for (p, fx) in line.iter_mut().zip(&cols) {
                                let a = fy * fx;
                                if a > 0.004 { *p = super::shaded(*p, 256 - (a * 256.0) as u32); }
                            }
                        }
                    } else {
                        let fx = |c: i32| if (x0..x1).contains(&c) { cols[(c - x0) as usize] } else { 0.0 };
                        let fy = |r: i32| if (r0..r1).contains(&r) { fy_at(r) } else { 0.0 };
                        let (sc0, sc1) = (x0 / 2, ((x1 - 1) / 2 + 1).min(cw.stride() as i32));
                        let across: Vec<f32> = (sc0..sc1).map(|sc| (fx(2 * sc) + fx(2 * sc + 1)) / 2.0).collect();
                        let (_, sr0, _, gy) = cw.cell(0, r0);
                        let (_, sr1, _, _) = cw.cell(0, r1 - 1);
                        let stride = cw.stride();
                        let rows = (cw.pixels().len() / stride.max(1)) as i32;
                        let px = cw.pixels_mut();
                        for sr in sr0.max(0)..(sr1 + 1).min(rows) {
                            let top = r0 - gy as i32 + 2 * (sr - sr0);
                            let down = (fy(top) + fy(top + 1)) / 2.0;
                            if down <= 0.0 { continue; }
                            let line = &mut px[sr as usize * stride + sc0 as usize..][..across.len()];
                            for (p, k) in line.iter_mut().zip(&across) {
                                let a = down * k;
                                if a > 0.004 { *p = super::shaded(*p, 256 - (a * 256.0) as u32); }
                            }
                        }
                    }
                }
                {
                    let mut cg = if n == 1 { Canvas::new(&mut got, pw, ph) } else { Canvas::screen(&mut got, (pw, ph), 2) };
                    super::soft_shadow(&mut cg, x, y, sw, sh, blur, strength, clip);
                }
                assert_eq!(got, want, "soft_shadow n={n} ({x},{y}) {sw}x{sh}");
            }
        }
    }

    #[test]
    fn pic_clone_and_patch_matches_fresh_half_for_all_alignments() {
        let base = handheld(37, 29);
        for fy in 0..=1u8 {
            for fx in 0..=1u8 {
                let _ = base.half(fx, fy);
            }
        }
        let rect = (9, 7, 15, 11);
        let patched = base.clone_and_patch(rect, |p| {
            for y in rect.1..rect.1 + rect.3 {
                for x in rect.0..rect.0 + rect.2 {
                    p.px[(y * p.w + x) as usize] = 0xff_12_34_56;
                }
            }
        });
        let fresh = super::Pic::of(patched.w, patched.h, patched.px.clone());
        for fy in 0..=1u8 {
            for fx in 0..=1u8 {
                assert_eq!(patched.half(fx, fy), fresh.half(fx, fy), "half mismatch fx={fx} fy={fy}");
            }
        }
    }

    /// A handheld-like picture: a rounded body with see-through corners and a hole (its screen's bezel is solid).
    fn handheld(w: i32, h: i32) -> super::Pic {
        let px = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                let corner = (x < 9 || x >= w - 9) && (y < 9 || y >= h - 9) && (x.min(w - 1 - x) + y.min(h - 1 - y) < 9);
                let hole = x > w / 3 && x < w / 2 && y > h / 2 && y < h / 2 + 7;
                if corner || hole { 0 } else { 0xff00_0000 | (i as u32).wrapping_mul(2_654_435_761) >> 8 & 0xff_ffff }
            })
            .collect();
        super::Pic::of(w, h, px)
    }

    /// `ShapeShadow::paint` (one mask) is `blend_with` put by put, pixel for pixel: at 1 and 2 design pixels a screen
    /// pixel, at even and odd places, cut by the clip, at full, part and no strength, and painted again from its kept mask.
    #[test]
    fn a_shape_shadow_paints_as_put_by_put() {
        use crate::gfx::Canvas;
        let shadow = super::ShapeShadow::of(&handheld(57, 83), 4, 6, 10);
        let (pw, ph) = (90u32, 70u32);
        let start: Vec<u32> = (0..pw * ph).map(|i| i.wrapping_mul(2_654_435_761) >> 8).collect();
        for n in [1u32, 2] {
            let (w, h) = ((pw * n) as i32, (ph * n) as i32);
            for (x, y, strength, clip) in [(20, 15, 1.0, (0, h)), (21, 16, 0.37, (0, h)), (-7, -5, 0.8, (0, h)), (w - 40, h - 50, 1.0, (0, h)), (31, 22, 1.0, (40, 81)), (30, 20, 0.0, (0, h)), (30, 20, 1.0, (0, h))] {
                let (mut want, mut got) = (start.clone(), start.clone());
                fn canvas(buf: &mut [u32], (pw, ph): (u32, u32), n: u32) -> Canvas<'_> {
                    if n == 1 { Canvas::new(buf, pw, ph) } else { Canvas::screen(buf, (pw, ph), 2) }
                }
                shadow.paint_put_by_put(&mut canvas(&mut want, (pw, ph), n), x, y, strength, clip);
                shadow.paint(&mut canvas(&mut got, (pw, ph), n), x, y, strength, clip);
                assert!(got == want, "n = {n} at ({x}, {y}), strength {strength}, clip {clip:?}");
            }
        }
    }

    /// A handheld's shadow in the Cabinet TV's place is painted in every frame: it must cost about what painting the
    /// handheld itself costs (its area is larger: the fall-off round it). Put by put it cost 14x the picture on the aarch64 build machine,
    /// and the frames with a handheld were the Cabinet's slowest on the RG35XX Plus (p95 33.0 -> 37.9 ms from 0.5.1 to
    /// 0.6.0, the handheld larger); from its kept mask 1.9x. The size the Plus's handheld has (2 design pixels a screen
    /// pixel). Only in an optimised build (`--profile gate`): unoptimised timings say nothing.
    #[test]
    fn a_shape_shadow_costs_about_its_picture() {
        if cfg!(debug_assertions) {
            return;
        }
        use crate::gfx::Canvas;
        let pic = handheld(240, 330);
        let shadow = super::ShapeShadow::of(&pic, 6, 8, 14);
        let (pw, ph) = (640u32, 480u32);
        let mut buf = vec![0x30_2418u32; (pw * ph) as usize];
        // Measure UI-thread CPU time across small interleaved batches (not wall-clock `Instant::now()` of a single call):
        // interleaving picture and shadow rounds removes frequency-scaling skew between consecutive series.
        let measure = |buf: &mut [u32], paint: &mut dyn FnMut(&mut Canvas)| {
            let t0 = crate::run_ahead::thread_cpu_ms();
            for _ in 0..8 {
                let mut c = Canvas::screen(buf, (pw, ph), 2);
                paint(&mut c);
            }
            (crate::run_ahead::thread_cpu_ms() - t0) * 1000.0 / 8.0
        };
        // Warm up caches and masks before timing.
        {
            let mut c = Canvas::screen(&mut buf, (pw, ph), 2);
            super::blit(&mut c, &pic, 901, 301, 256, (0, 960));
            shadow.paint(&mut c, 901, 301, 0.45, (0, 960));
        }
        let (mut pic_us, mut shadow_us) = (f64::MAX, f64::MAX);
        for _ in 0..15 {
            pic_us = pic_us.min(measure(&mut buf, &mut |c| super::blit(c, &pic, 901, 301, 256, (0, 960))));
            shadow_us = shadow_us.min(measure(&mut buf, &mut |c| shadow.paint(c, 901, 301, 0.45, (0, 960))));
        }
        let put_us = (0..5)
            .map(|_| measure(&mut buf, &mut |c| shadow.paint_put_by_put(c, 901, 301, 0.45, (0, 960))))
            .fold(f64::MAX, f64::min);
        println!("shadow {shadow_us:.0} us ({:.2}x its picture), put by put {put_us:.0} us ({:.2}x), picture {pic_us:.0} us", shadow_us / pic_us, put_us / pic_us);
        assert!(shadow_us <= pic_us * SHADOW_PER_PICTURE, "the shadow {shadow_us:.0} us, its picture {pic_us:.0} us: {:.2}x", shadow_us / pic_us);
    }
    const SHADOW_PER_PICTURE: f64 = 3.0;

    /// A console with its pad beside it is no box (17.11.2026, the first previews showed odd shadows): the
    /// TV's box shadow round it was a grey block with corners where the picture has none. Its shadow keeps to its shape.
    #[test]
    fn a_shape_shadow_keeps_to_the_shape_and_is_soft() {
        // A low block on the left (a console) and a small one on the right (its pad), nothing over the pad.
        let (w, h) = (80, 40);
        let px = (0..w * h).map(|i| {
            let (x, y) = (i % w, i / w);
            if (x < 40 && y >= 10) || (x >= 60 && y >= 30) { 0xff40_4040 } else { 0 }
        }).collect();
        let p = super::Pic::of(w, h, px);
        let s = super::ShapeShadow::of(&p, 10, 12, 18);
        let at = |x: i32, y: i32| s.a[((y + s.pad) * s.w + x + s.pad) as usize];
        assert!(at(30, 30) > 240, "full under the block, moved right and down: {}", at(30, 30));
        // Over the pad (no picture there, and the block's shadow ends 10 px right of it plus the fall-off).
        assert_eq!(at(75, 5), 0, "nothing where the box would have its corner");
        // Soft: from full to nothing over the fall-off, no step bigger than a fifth of it.
        let row: Vec<i32> = (40..80).map(|x| at(x, 25) as i32).collect();
        assert!(row.windows(2).all(|p| (p[0] - p[1]).abs() < 52), "a hard edge in {row:?}");
    }

    /// A black console on the dark page (Mega Drive, GameCube Jet Black) gets the room's light on its top edge and loses
    /// its picture's light seam (a frame round it in the dark); a light console stays as it is.
    #[test]
    fn dark_plastic_is_lit_from_above_and_loses_its_seam() {
        let (w, h) = (20, 10);
        let seam = 0xffc0_c0c0;
        let black = 0xff10_1014;
        let px: Vec<u32> = (0..w * h).map(|i| {
            let (x, y) = (i % w, i / w);
            if x == 0 || x == w - 1 || y == h - 1 { seam } else if y >= 2 { black } else { 0 }
        }).collect();
        let mut p = super::Pic::of(w, h, px.clone());
        assert!(super::light_from_above(&mut p, 0xffe9cc));
        let luma = |c: u32| super::luma(c & 0xff_ffff);
        assert_eq!(p.px[(5 * w) as usize], 0, "the seam at its left edge went");
        assert_eq!(p.px[((h - 1) * w + 5) as usize], 0, "the seam at its bottom went");
        let (top, below) = (p.px[(2 * w + 5) as usize], p.px[(6 * w + 5) as usize]);
        assert!(luma(top) > luma(black) + 40, "its top edge catches the light: {top:x}");
        assert!(luma(below) < luma(top) && luma(below) >= luma(black), "less light down its front: {below:x}");
        let light: Vec<u32> = px.iter().map(|&c| if c == black { 0xffa0_a0a8 } else { c }).collect();
        let mut q = super::Pic::of(w, h, light.clone());
        assert!(!super::light_from_above(&mut q, 0xffe9cc));
        assert_eq!(q.px, light, "a light console is not touched");
    }

    #[test]
    fn dim_at_n2_is_rows_over_bit_for_bit_whatever_its_edges() {
        // Whole screen rows take one multiply (`dim`); the band's edges at odd rows still mix by their share.
        let back: Vec<u32> = (0..40 * 30).map(|i: u32| i.wrapping_mul(2654435761) & 0xffffff).collect();
        for (y0, y1) in [(0, 60), (5, 41), (1, 2), (1, 3), (2, 4), (7, 8), (-3, 70), (59, 60), (0, 1), (13, 58)] {
            for keep in [0, 1, 100, 153, 255] {
                let (mut a, mut b) = (back.clone(), back.clone());
                dim(&mut Canvas::screen(&mut a, (40, 30), 2), y0, y1, keep);
                rows_over(&mut Canvas::screen(&mut b, (40, 30), 2), 0, 80, y0, y1, |_, bg| shaded(bg, keep));
                assert_eq!(a, b, "band {y0}..{y1}, keep {keep}");
            }
        }
    }

    #[test]
    fn rows_over_is_cells_over_for_a_band_whatever_its_edges() {
        // A background that changes from screen pixel to screen pixel, bands with odd and even edges.
        let back: Vec<u32> = (0..40 * 30).map(|i: u32| i.wrapping_mul(2654435761) & 0xffffff).collect();
        for (x0, x1, y0, y1) in [(0, 80, 0, 60), (3, 77, 5, 41), (1, 2, 1, 2), (10, 11, 7, 8), (-4, 90, -3, 70)] {
            let f = |row: i32, bg: u32| shaded(bg, (row as u32 * 7) % 256);
            let (mut a, mut b) = (back.clone(), back.clone());
            cells_over(&mut Canvas::screen(&mut a, (40, 30), 2), x0, x1, y0, y1, |_, row, bg| f(row, bg));
            rows_over(&mut Canvas::screen(&mut b, (40, 30), 2), x0, x1, y0, y1, f);
            assert_eq!(a, b, "band {x0}..{x1} x {y0}..{y1}");
        }
    }

    use super::*;

    /// `blit`'s rows of eight solid pixels at a time paint what pixel by pixel painted: solid, see-through, half and
    /// mixed runs, rows not a multiple of eight long, cut at both ends, at full light and shaded.
    #[test]
    fn a_blit_paints_solid_runs_as_pixel_by_pixel_did() {
        let (w, h) = (53, 7);
        let px: Vec<u32> = (0..w * h)
            .map(|i| {
                let a = match (i / 5) % 7 { 0 | 1 | 2 => 255, 3 => 0, 4 => 128, 5 => 255, _ => (i * 37 % 256) as u32 };
                a << 24 | (i as u32).wrapping_mul(0x9e37_79b9) & 0xffffff
            })
            .collect();
        let pic = Pic::of(w, h, px);
        for shade in [256, 255, 200, 90] {
            for (x, cols) in [(3, (0, w)), (-4, (0, w)), (60 - w, (0, w)), (5, (7, 31))] {
                let mut got: Vec<u32> = (0..64 * 12).map(|i| 0x0010_2030 + i).collect();
                let mut want = got.clone();
                blit_cols(&mut Canvas::new(&mut got, 64, 12), &pic, x, 2, shade, (0, 12), cols);
                let (x0, x1) = ((x + cols.0).max(0), (x + cols.1).min(64));
                for row in 2..2 + h {
                    for col in x0..x1 {
                        put(&mut want[(row * 64 + col) as usize], pic.px[((row - 2) * w + col - x) as usize], shade);
                    }
                }
                assert_eq!(got, want, "shade {shade}, x {x}, cols {cols:?}");
            }
        }
    }

    /// 15.11.: the code-drawn UMD (a game without a picture of the real shell) is as a real one with its label upright: straight at
    /// the top, rounded at the bottom. It was round on top, a UMD upside down.
    #[test]
    fn the_drawn_umd_is_straight_at_the_top_and_rounded_at_the_bottom() {
        let mut buf = vec![0u32; 120 * 120];
        let mut c = Canvas::new(&mut buf, 120, 120);
        umd(&mut c, 60, 60, 40, 0x808080, 120);
        let row = |y: usize| buf[y * 120..(y + 1) * 120].iter().filter(|p| **p != 0).count();
        let (top, bottom) = (row(60 - 44), row(60 + 43));
        assert!(top > bottom + 10, "straight end up ({top} px wide), rounded end down ({bottom} px wide)");
    }

    /// One picture painted the old way (design pixels, then the 2:1 filter) and natively (`Canvas::screen`, `n` = 2),
    /// on a background that varies from screen pixel to screen pixel but is even within each (as a page is wherever
    /// these paint): the two must be the same, bit for bit (docs/dev/native-paint.md).
    /// `paint` is a trait object, so that the many closures of these tests share one compiled copy.
    #[inline(never)]
    fn old_and_new(w: u32, h: u32, paint: &dyn Fn(&mut Canvas<'_>)) -> (Vec<u32>, Vec<u32>) {
        let back = |x: u32, y: u32| 0x203040 + ((x * 7 + y * 13) % 32) * 0x010203;
        let mut design: Vec<u32> = (0..h * 2).flat_map(|y| (0..w * 2).map(move |x| back(x / 2, y / 2))).collect();
        paint(&mut Canvas::new(&mut design, w * 2, h * 2));
        let mut old = vec![0u32; (w * h) as usize];
        crate::scaled_layout::ScaledFrame::default().downscale(&design, (w * 2, h * 2), &mut old, (w, h));
        let mut new: Vec<u32> = (0..h).flat_map(|y| (0..w).map(move |x| back(x, y))).collect();
        paint(&mut Canvas::screen(&mut new, (w, h), 2));
        (old, new)
    }

    fn same(what: &str, (old, new): (Vec<u32>, Vec<u32>)) {
        let off = old.iter().zip(&new).filter(|(a, b)| a != b).count();
        assert_eq!(off, 0, "{what}: {off} of {} screen pixels differ from the old picture", old.len());
    }

    /// As `same`, but each channel may be `steps` apart (a mean shaded after it is taken, `blit_half`).
    fn close(what: &str, (old, new): (Vec<u32>, Vec<u32>), steps: u32) {
        let far = |a: u32, b: u32| [16, 8, 0].iter().map(|s| ((a >> s & 0xff) as i32 - (b >> s & 0xff) as i32).unsigned_abs()).max().unwrap();
        let worst = old.iter().zip(&new).map(|(a, b)| far(*a, *b)).max().unwrap_or(0);
        assert!(worst <= steps, "{what}: {worst} steps from the old picture, at most {steps}");
    }

    /// A picture with solid, see-through and half-solid pixels, in colours that change from pixel to pixel.
    fn sample_pic(w: i32, h: i32) -> Pic {
        let mut p = Pic::new(w, h, 0);
        for (i, px) in p.px.iter_mut().enumerate() {
            let i = i as u32;
            let a = match i % 7 {
                0 => 0,
                3 => 0x80,
                _ => 0xff,
            };
            *px = a << 24 | (i.wrapping_mul(0x0a0b0c) & 0xffffff);
        }
        p
    }

    #[test]
    fn the_shelf_strip_from_half_tiles_is_the_old_picture_at_every_scroll() {
        let (tw, room) = (16usize, 11usize);
        let tiles: Vec<Vec<u32>> = (0..5u32).map(|t| (0..(tw * room) as u32).map(|i| (i * 0x0a0b0c + t * 0x402010) & 0xffffff).collect()).collect();
        for (left, top) in [(6, 4), (7, 5), (6, 5), (7, 4)] {
            for scroll in [0, 1, 5, 16, 17, 30] {
                let (view, first) = (37, scroll / tw as i32);
                // The old way: the strip put together in design pixels, then copied.
                let strip: Vec<u32> = (0..room).flat_map(|y| (0..view).map(move |x| (x + scroll, y))).map(|(c, y)| tiles[c as usize / tw][y * tw + c as usize % tw]).collect();
                let fy = |c: &Canvas| c.cell(0, top).3;
                let at = format!("at ({left}, {top}), scroll {scroll}");
                same(&at, old_and_new(32, 12, &|c| {
                    if c.n() == 1 {
                        return copy_solid(c, left, top, view as usize, &strip);
                    }
                    let fx = (left - scroll).rem_euclid(2) as u8;
                    let used: Vec<&[u32]> = tiles[first as usize..].iter().map(|t| t.as_slice()).collect();
                    let halves: Vec<Vec<u32>> = used.iter().map(|t| half_tile(t, tw, fx, fy(c))).collect();
                    let halves: Vec<&[u32]> = halves.iter().map(|h| h.as_slice()).collect();
                    paint_strip(c, (left, top), (view, room as i32), scroll, first, tw as i32, &used, &halves);
                }));
            }
        }
    }

    #[test]
    fn some_columns_of_a_half_tile_made_again_are_the_whole_made_again() {
        let (w, h) = (64usize, 9usize);
        let px = |seed: u32| (0..(w * h) as u32).map(|i| super::hash(i ^ seed) & 0x00ff_ffff).collect::<Vec<u32>>();
        let (old, new) = (px(1), px(2));
        for (from, to) in [(0, 7), (10, 11), (13, 30), (50, 64), (0, 64)] {
            let mut tile = old.clone();
            for y in 0..h {
                tile[y * w + from..y * w + to].copy_from_slice(&new[y * w + from..y * w + to]);
            }
            for (fx, fy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let mut half = super::half_tile(&old, w, fx, fy);
                super::half_tile_cols(&tile, w, fx, fy, (from, to), &mut half);
                assert!(half == super::half_tile(&tile, w, fx, fy), "columns {from}..{to} at {fx},{fy}");
            }
        }
    }

    #[test]
    fn a_translucent_film_is_pixel_exact_at_every_place_and_shade() {
        for alpha in [1, 8, 38, 85, 128, 254] {
            let film = Pic::new(23, 17, (alpha << 24) | crate::shrink_wrap::FILM);
            for (x, y) in [(10, 8), (11, 9), (10, 9), (11, 8), (-3, -5), (90, 60)] {
                for shade in [80, 180, 256] {
                    same("flat film", old_and_new(48, 32, &|c| blit(c, &film, x, y, shade, (y + 1, y + 16))));
                }
            }
        }
        // The mixed-cell sentinel can itself be a real (almost transparent black) pixel.
        let film = Pic::new(23, 17, HALF_MIXED);
        same("sentinel colour", old_and_new(48, 32, &|c| blit(c, &film, 11, 9, 256, (0, c.h))));
    }

    #[test]
    fn a_solid_block_painted_natively_is_the_old_picture_at_every_place() {
        let block: Vec<u32> = (0..17 * 9).map(|i| i * 0x030507 & 0xffffff).collect();
        for (x, y) in [(10, 8), (11, 9), (10, 9), (11, 8), (-3, -5), (90, 60)] {
            same(&format!("copy_solid at ({x}, {y})"), old_and_new(48, 32, &|c| copy_solid(c, x, y, 17, &block)));
        }
    }

    #[test]
    fn the_top_board_keeps_its_grain_when_the_columns_are_prepared_once() {
        let (w, h) = (1248, 39);
        let board = top_board(w, h);
        let table = grain_table(3 * h as usize + 64, 0x1234);
        let color = wood(BOARD_EDGE);
        for y in 0..h {
            let shade = if y == 0 { 1.3 } else if y >= h - 3 { 0.66 } else { 1.0 };
            for x in 0..w {
                let drift = 3.0 * (x as f32 * 0.004).sin() + 4.0 + 2.0 * noise(x as f32 * 0.02, 9);
                let expected = OPAQUE | scale_rgb(color, grain(&table, y as f32 * 2.2, drift) * shade);
                assert_eq!(board.px[(y * w + x) as usize], expected, "board pixel ({x}, {y})");
            }
        }
    }

    #[test]
    fn the_cases_and_the_cabinet_painted_natively_are_the_old_picture() {
        let p = sample_pic(23, 17);
        let disc_pic = sample_pic(30, 30);
        for (x, y) in [(10, 8), (11, 9), (10, 9), (-5, -3), (70, 40)] {
            let at = format!(" at ({x}, {y})");
            same(&format!("blit{at}"), old_and_new(48, 32, &|c| blit(c, &p, x, y, 256, (0, c.h))));
            close(&format!("blit shaded, clipped{at}"), old_and_new(48, 32, &|c| blit(c, &p, x, y, 180, (y + 3, y + 12))), 1);
            let solid = Pic::of(p.w, p.h, p.px.iter().map(|q| q | OPAQUE).collect());
            same(&format!("blit solid{at}"), old_and_new(48, 32, &|c| blit(c, &solid, x, y, 256, (0, c.h))));
            close(&format!("blit solid, shaded{at}"), old_and_new(48, 32, &|c| blit(c, &solid, x, y, 200, (0, c.h))), 1);
            same(&format!("blit_cols{at}"), old_and_new(48, 32, &|c| blit_cols(c, &solid, x, y, 256, (0, c.h), (3, 18))));
            same(&format!("blit_sheared{at}"), old_and_new(48, 32, &|c| blit_sheared(c, &p, x, y, 5.3, 230, (0, c.h))));
            same(&format!("blit_scaled{at}"), old_and_new(48, 32, &|c| blit_scaled(c, &p, x, y, 31, 13, 256, (0, c.h))));
            same(&format!("blit_spun{at}"), old_and_new(48, 32, &|c| blit_spun(c, &disc_pic, x as f32 + 15.3, y as f32 + 14.7, 0.7, (0, c.h))));
            same(&format!("blit_affine{at}"), old_and_new(48, 32, &|c| blit_affine(c, &p, (x as f32 + 0.3, y as f32), (0.9, 0.2), (-0.3, 1.1), 240, (0, c.h))));
            same(&format!("blit_pose{at}"), old_and_new(48, 32, &|c| blit_pose(c, &p, x as f32 + 12.0, y as f32 + 9.0, 1.3, 0.4, 200, None, (0, c.h))));
            same(&format!("ellipse{at}"), old_and_new(48, 32, &|c| ellipse(c, x + 10, y + 8, 9, 5, 0x804020)));
            same(&format!("glow{at}"), old_and_new(48, 32, &|c| glow(c, x + 10, y + 8, 13, 7, 0xffe0a0, 0.8)));
            close(&format!("soft_shadow{at}"), old_and_new(48, 32, &|c| soft_shadow(c, x, y, 21, 11, 5, 0.6, (0, c.h))), 2);
            close(&format!("soft_shadow clipped{at}"), old_and_new(48, 32, &|c| soft_shadow(c, x, y, 21, 11, 5, 0.6, (y + 3, y + 10))), 2);
            same(&format!("disc{at}"), old_and_new(48, 32, &|c| disc(c, x + 14, y + 13, 12, 0x3060c0, y + 20)));
            same(&format!("dim{at}"), old_and_new(48, 32, &|c| dim(c, y, y + 19, 150)));
            same(&format!("fade_band{at}"), old_and_new(48, 32, &|c| fade_band(c, y, y + 15)));
            same(&format!("fade_band up{at}"), old_and_new(48, 32, &|c| fade_band(c, y + 15, y)));
            same(&format!("fade_band_to{at}"), old_and_new(48, 32, &|c| fade_band_to(c, y + 14, y + 1, 0xe8e0d0)));
            let turn = Turn { cx: x as f32 + 20.5, cy: y as f32 + 14.0, scale: 0.37, turned: 0.43, shade: 240 };
            // The front is painted over the spine's last screen column, which at `n` = 2 is already their mean: only
            // that one column of the seam may differ from the old picture.
            let (old, new) = old_and_new(48, 32, &|c| {
                draw_turning(c, &p, &disc_pic, Size { spine: 14, front: 80, h: 60, front_h: 60 }, turn, (0, c.h));
            });
            let cols: std::collections::BTreeSet<usize> = old.iter().zip(&new).enumerate().filter(|(_, (a, b))| a != b).map(|(i, _)| i % 48).collect();
            assert!(cols.len() <= 1, "draw_turning{at}: columns {cols:?} differ from the old picture, only the seam may");
        }
    }

    /// `face` at n = 2 the way it was painted before `face_cells`: `cells_over` asking `face_px` for each design pixel.
    /// Whether it painted anything.
    #[allow(clippy::too_many_arguments)]
    fn reference_face(c: &mut Canvas, tex: &Pic, a: (f32, f32), b: (f32, f32), cy: f32, h: f32, shade: u32, clip: (i32, i32)) -> bool {
        let (x0, x1) = (a.0.floor() as i32, b.0.ceil() as i32);
        let (c0, c1) = (x0.max(0), x1.min(c.w));
        if c0 >= c1 || b.0 - a.0 < 0.5 {
            return false;
        }
        let cols: Vec<FaceCol> = (c0..c1)
            .map(|col| {
                let t = ((col as f32 + 0.5 - a.0) / (b.0 - a.0)).clamp(0.0, 1.0);
                let u = t * b.1 / ((1.0 - t) * a.1 + t * b.1);
                let k = a.1 + (b.1 - a.1) * t;
                let ch = h * k;
                let top = cy - ch / 2.0;
                let tx = ((u * tex.w as f32) as i32).clamp(0, tex.w - 1);
                let (r0, r1) = ((top.floor() as i32).max(clip.0).max(0), ((top + ch).ceil() as i32).min(clip.1).min(c.h));
                let edge = if col == x0 { 1.0 - (a.0 - x0 as f32) } else if col == x1 - 1 { 1.0 - (x1 as f32 - b.0) } else { 1.0 };
                FaceCol { r0, r1, tx, u, top, step: tex.h as f32 / ch, edge: edge.clamp(0.0, 1.0) }
            })
            .collect();
        let (lo, hi) = cols.iter().filter(|k| k.r0 < k.r1).fold((i32::MAX, i32::MIN), |(lo, hi), k| (lo.min(k.r0), hi.max(k.r1)));
        if lo >= hi {
            return false;
        }
        let inv_h = 1.0 / tex.h.max(1) as f32;
        cells_over(c, c0, c1, lo, hi, |col, row, bg| face_px(&cols[(col - c0) as usize], row, bg, tex, shade, inv_h, None));
        true
    }

    /// The native face is cheaper than the old way, measured against it in the same run (so a loaded machine slows
    /// both): the Shelf look's selected case at the RG35XX Plus's size, a front of 300 x 420 design pixels turning.
    /// On the H700 the whole held-D-pad frame went from 19.3 to 15.3 ms with it (PERF-FEEL.md).
    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_the_native_face_is_cheaper_than_cells_over() {
        let tex = Pic::of(300, 420, sample_pic(300, 420).px.iter().map(|q| q | OPAQUE).collect());
        let (a, b) = ((310.0f32, 1.0f32), (610.0f32, 1.12f32));
        let run = |native: bool| {
            let mut buf = vec![0x203040u32; 640 * 480];
            (0..20)
                .map(|_| {
                    let mut c = Canvas::screen(&mut buf, (640, 480), 2);
                    let t = thread_cpu();
                    if native {
                        let mut covered = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
                        face(&mut c, &tex, a, b, 480.0, 420.0, 240, None, (0, 960), &mut covered);
                    } else {
                        reference_face(&mut c, &tex, a, b, 480.0, 420.0, 240, (0, 960));
                    }
                    thread_cpu() - t
                })
                .min()
                .unwrap()
        };
        let (old, new) = (run(false), run(true));
        eprintln!("a turning front at 640x480: {old:?} through cells_over, {new:?} natively");
        assert!(new * 10 < old * 9, "the native face ({new:?}) is no cheaper than cells_over ({old:?})");
    }

    /// The native face (`face_cells`) is `cells_over` with the face's own pixel, bit for bit: every turn, size, offset,
    /// clip and shade, see-through and half-solid texels, partly covered edge columns and a background that changes
    /// from screen pixel to screen pixel. Before 19.11. `face` painted through `cells_over`; the held D-pad in the Shelf
    /// look spent 44 % of its frame there on the H700 (PERF-FEEL.md).
    #[test]
    fn face_cells_is_cells_over() {
        let tex = sample_pic(37, 53);
        let mut checked = 0;
        for (i, (sx, w, cy, h)) in [(3.3f32, 41.7f32, 20.0f32, 31.0f32), (-6.4, 30.2, 11.5, 50.0), (60.6, 34.1, 33.2, 17.3), (0.5, 0.9, 7.0, 9.0), (10.0, 97.0, 31.7, 70.4)].into_iter().enumerate() {
            for (ka, kb) in [(1.0f32, 1.0f32), (0.8, 1.15), (1.2, 0.7)] {
                for shade in [256u32, 240, 131] {
                    for clip in [(0, 64), (5, 40), (17, 18)] {
                        let (a, b) = ((sx, ka), (sx + w, kb));
                        let back = |x: u32, y: u32| 0x102030 + ((x * 11 + y * 5 + i as u32) % 47) * 0x010305;
                        let make = || -> Vec<u32> { (0..32u32).flat_map(|y| (0..48u32).map(move |x| back(x, y))).collect() };
                        let (mut new, mut old) = (make(), make());
                        let mut covered = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
                        face(&mut Canvas::screen(&mut new, (48, 32), 2), &tex, a, b, cy, h, shade, None, clip, &mut covered);
                        // The reference: the old way, `cells_over` asking `face_px` for each design pixel.
                        if reference_face(&mut Canvas::screen(&mut old, (48, 32), 2), &tex, a, b, cy, h, shade, clip) {
                            checked += 1;
                        }
                        let off = old.iter().zip(&new).filter(|(o, n)| o != n).count();
                        assert_eq!(off, 0, "face {i} {ka}/{kb} shade {shade} clip {clip:?}: {off} screen pixels differ");
                    }
                }
            }
        }
        assert!(checked > 100, "only {checked} faces painted anything");
    }

    #[test]
    fn blit_scaled_matches_exact_per_pixel_division() {
        let pic = sample_pic(73, 91);
        for (x, y, w, h, clip) in [
            (5, 7, 113, 137, (0, 200)),
            (-11, -5, 67, 53, (3, 150)),
            (180, 140, 89, 77, (10, 190)),
        ] {
            let mut fast = vec![0x123456u32; 220 * 200];
            let mut expected = fast.clone();
            {
                let mut c = Canvas::new(&mut fast, 220, 200);
                blit_scaled(&mut c, &pic, x, y, w, h, 230, clip);
            }
            let (y0, y1) = (y.max(clip.0).max(0), (y + h).min(clip.1).min(200));
            let (x0, x1) = (x.max(0), (x + w).min(220));
            for row in y0..y1 {
                let sy = (((row - y) as i64 * pic.h as i64 / h as i64) as i32).min(pic.h - 1);
                for col in x0..x1 {
                    let sx = (((col - x) as i64 * pic.w as i64 / w as i64) as i32).min(pic.w - 1);
                    put(&mut expected[(row * 220 + col) as usize], pic.px[(sy * pic.w + sx) as usize], 230);
                }
            }
            assert_eq!(fast, expected, "blit_scaled ({x},{y},{w},{h}) must match per-pixel division bit for bit");
        }
    }

    #[test]
    fn a_shadow_beside_the_canvas_darkens_nothing() {
        let mut buf = vec![0xffffffu32; 64 * 32];
        let mut c = Canvas::new(&mut buf, 64, 32);
        soft_shadow(&mut c, 80, 4, 3, 20, 5, 0.3, (0, 32));
        soft_shadow(&mut c, -40, 4, 3, 20, 5, 0.3, (0, 32));
        assert!(buf.iter().all(|p| *p == 0xffffff));
    }

    /// CPU time the calling thread has used.
    fn thread_cpu() -> std::time::Duration {
        std::time::Duration::from_secs_f64(crate::run_ahead::thread_cpu_ms() / 1000.0)
    }

    #[test]
    fn the_wood_is_quick_to_make_and_darker_under_the_board_above() {
        // Wood is made on this thread only; its CPU time is not stretched by other work on a busy machine.
        let started = thread_cpu();
        let p = compartment(1208, 266, 1);
        let took = thread_cpu() - started;
        assert_eq!((p.w, p.h), (1208, 266 + BOARD));
        let lum = |y: i32| {
            (WALL + 100..p.w - WALL - 100)
                .map(|x| luma(p.px[(y * p.w + x) as usize] & 0xffffff))
                .sum::<u32>()
                / (p.w - 2 * WALL - 200) as u32
        };
        assert!(lum(4) < lum(150), "shadow under the board above: {} vs {}", lum(4), lum(150));
        assert!(p.px.iter().all(|px| px >> 24 == 0xff), "opaque");
        // A debug build is far slower than the release build the device runs; this only catches a regression by orders of magnitude.
        assert!(
            took < std::time::Duration::from_millis(if cfg!(debug_assertions) { 400 } else { 40 }),
            "{took:?}"
        );
    }

    /// A case turning on the Brick's 1024x768 (the Shelf's large front, the Cabinet's case coming out) was painted column by column:
    /// each pixel a row's width from the one before, a cache miss each on the A53. Its moving frames took 22 ms (Shelf) and 15 ms
    /// (Cabinet), 12.7 and 6.2 of them the turn (BRICK-60FPS.md, "Damage"). Painted row by row, the same turn costs the same on a canvas
    /// 16384 pixels wide as on one just wider than the case; column by column the wide one cost several times more on every machine.
    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_a_turning_case_costs_the_same_on_a_wide_screen() {
        let size = Size { spine: 40, front: 300, h: 420, front_h: 420 };
        let (spine, front) = (Pic::of(40, 420, sample_pic(40, 420).px.iter().map(|q| q | OPAQUE).collect()), Pic::of(300, 420, sample_pic(300, 420).px.iter().map(|q| q | OPAQUE).collect()));
        let turn = Turn { cx: 200.0, cy: 384.0, scale: 1.4, turned: 0.6, shade: 256 };
        let cost = |w: u32| {
            let mut buf = vec![0x203040u32; (w * 768) as usize];
            let mut c = Canvas::new(&mut buf, w, 768);
            let mut covered = (0, 0, 0, 0);
            let took = (0..15)
                .map(|_| {
                    let t = thread_cpu();
                    covered = draw_turning(&mut c, &spine, &front, size, turn, (0, 768));
                    thread_cpu() - t
                })
                .min()
                .unwrap();
            (took, covered)
        };
        let ((narrow, covered), (wide, _)) = (cost(400), cost(16384));
        assert!(covered.2 > 300 && covered.3 > 550 && covered.0 + covered.2 <= 400, "a large case inside the narrow canvas: {covered:?}");
        eprintln!("turning {covered:?}: {narrow:?} on 400 pixels wide, {wide:?} on 16384");
        // Measured: column by column 3.3x on the aarch64 build machine, 2.25x on x86; row by row 1.0x and 1.15x.
        assert!(wide * 5 < narrow * 8, "{wide:?} on a wide canvas against {narrow:?} on a narrow one");
    }

    #[test]
    fn a_case_facing_you_keeps_its_size_and_turned_shows_its_front_only() {
        let mut buf = vec![0u32; 800 * 600];
        let mut c = Canvas::new(&mut buf, 800, 600);
        let ff = crate::cabinet::FormFactor::DvdCase;
        let size = ff.size();
        let spine = Pic::new(size.spine, size.h, OPAQUE | 0xff0000);
        let front = Pic::new(size.front, size.h, OPAQUE | 0x00ff00);
        let r = draw_turning(
            &mut c,
            &spine,
            &front,
            size,
            Turn {
                cx: 400.0,
                cy: 300.0,
                scale: 1.0,
                turned: 0.0,
                shade: 256,
            },
            (0, 600),
        );
        assert!((r.2 - size.spine).abs() <= 1 && (r.3 - size.h).abs() <= 1, "spine at its shelf size: {r:?}");
        let green = c.pixels().iter().filter(|p| **p & 0xffffff == 0x00ff00).count();
        assert_eq!(green, 0, "no front yet");
        c.clear(0);
        let r = draw_turning(
            &mut c,
            &spine,
            &front,
            size,
            Turn {
                cx: 400.0,
                cy: 300.0,
                scale: 1.5,
                turned: 1.0,
                shade: 256,
            },
            (0, 600),
        );
        assert!((r.2 - (size.front as f32 * 1.5) as i32).abs() <= 2, "front at 1.5x: {r:?}");
        assert_eq!(c.pixels().iter().filter(|p| **p & 0xff0000 == 0xff0000).count(), 0, "the spine has turned away");
        // Halfway, both show and the whole thing is narrower than spine plus front.
        c.clear(0);
        let r = draw_turning(
            &mut c,
            &spine,
            &front,
            size,
            Turn {
                cx: 400.0,
                cy: 300.0,
                scale: 1.0,
                turned: 0.5,
                shade: 256,
            },
            (0, 600),
        );
        assert!(c.pixels().iter().any(|p| *p & 0xff0000 != 0) && c.pixels().iter().any(|p| *p & 0x00ff00 != 0));
        assert!(r.2 < size.spine + size.front, "{r:?}");
    }

    #[test]
    fn system_colour_frames_the_name_without_overprinting_it() {
        let mut text = Text::new();
        let mut label = |band| {
            let mut p = Pic::new(240, 280, 0);
            let look = Look { color: 0x888888, band, plastic: 0, tape: false };
            plain_label(&mut text, &mut p, (0, 0, 240, 280), look, "PlayStation", None);
            p.px
        };
        let a = label(0x995522);
        let b = label(0x225599);
        assert_ne!(&a[..240 * 60], &b[..240 * 60]);
        assert_eq!(&a[240 * 60..240 * 220], &b[240 * 60..240 * 220]);
        assert_ne!(&a[240 * 220..], &b[240 * 220..]);
        let name = "Nintendo Entertainment System";
        let plan = plain_plan(&mut text, (276, 400), name, None);
        assert_eq!(plan.lines.join(" "), name);
        assert!(plan.lines.len() <= 3);
        for line in &plan.lines {
            assert!(text.width(Face::Title, plan.px, line) <= plan.max_w);
        }
    }

    #[test]
    fn every_half_pixel_offset_fits_the_image_reservation() {
        for w in 16..=17 {
            for h in 16..=17 {
                let p = Pic::new(w, h, 0xff220000);
                let limit = p.image_bytes(true);
                assert_eq!(p.image_bytes(false), (w * h * 4) as usize);
                for i in 0..4 {
                    p.half(i % 2, i / 2);
                }
                assert_eq!(p.image_bytes(false), limit);
            }
        }
    }

    #[test]
    fn a_cover_is_fitted_whole_into_a_label_of_another_shape() {
        // A tall cover (red with a blue top row) in a wide label: all of it, the top row included, in the middle.
        let mut px = vec![0xc02020u32; 40 * 80];
        px[..40].fill(0x2020c0);
        let img = Image { w: 40, h: 80, px };
        let out = cover_fit(&img, 60, 20);
        assert_eq!((out.w, out.h), (60, 20));
        let at = |x: u32, y: u32| out.px[(y * 60 + x) as usize];
        assert_eq!(at(30, 0) & 0xff, (0xc0 + 3 * 0x20) / 4, "the cover's top row is there, not cut off: {:06x}", at(30, 0));
        assert!(at(30, 10) >> 16 & 0xff > 0xa0, "its middle");
        assert!(at(2, 10) >> 16 & 0xff < 0xa0, "a margin beside it, darker: {:06x}", at(2, 10));
        // The same shape: no margin, the cover fills it.
        let same = cover_fit(&img, 20, 40);
        assert!(same.px[20 * 20..].iter().all(|p| *p == 0xc02020), "no margin where the shapes agree");
    }

    #[test]
    fn a_ds_case_shows_its_near_square_cover_large_on_its_own_colour_never_grey_bars() {
        // Mario Kart DS (box art 512 x 459) in the DS case's taller insert had thick grey
        // bars above and below. White cover with a blue middle; the insert 146 x 160 (the DS case's).
        let (iw, ih) = (512u32, 459u32);
        let img = Image { w: iw, h: ih, px: (0..ih).flat_map(|y| (0..iw).map(move |x| if (100..400).contains(&x) && (100..360).contains(&y) { 0x2040c0 } else { 0xf4f4f4 })).collect() };
        let (w, h) = (146, 160);
        let plain = cover_fit(&img, w, h);
        let case = cover_fit_case(&img, w, h, crate::media::Medium::Ds);
        let rows_of = |out: &Image, c: u32| (0..out.h).filter(|&y| out.px[(y * out.w + out.w / 2) as usize] == c).count();
        // The margin is the cover's own white, not a darker grey.
        assert!(case.px[(w / 2) as usize] >> 16 & 0xff >= 0xf0, "the top row is the cover's white: {:06x}", case.px[(w / 2) as usize]);
        assert!(plain.px[(w / 2) as usize] >> 16 & 0xff < 0xf0, "elsewhere the margin stays a printed label's, darker");
        // Larger: more rows of the cover's blue in the middle column, the cover cut by at most CASE_TRIM of its width.
        let (blue_case, blue_plain) = (rows_of(&case, 0x2040c0), rows_of(&plain, 0x2040c0));
        assert!(blue_case > blue_plain, "the cover larger in the insert ({blue_case} vs {blue_plain} rows)");
        let shown = (0..w).filter(|&x| case.px[(80 * w + x) as usize] == 0x2040c0).count() as f32 / w as f32;
        assert!(shown < 300.0 / (iw as f32 * (1.0 - CASE_TRIM)) + 0.03, "no more than the trim cut off: {shown}");
        let mut printed = img.clone();
        for row in printed.px.chunks_exact_mut(iw as usize) {
            row[..12].fill(0xff2040);
            row[iw as usize - 12..].fill(0x20ff40);
        }
        for medium in [crate::media::Medium::Ds, crate::media::Medium::N3ds] {
            let case = cover_fit_case(&printed, w, h, medium);
            assert!(case.px.contains(&0xff2040) && case.px.contains(&0x20ff40), "{medium:?}: printed edges");
        }
        // Other cases as before.
        assert_eq!(cover_fit_case(&img, w, h, crate::media::Medium::Ps2).px, plain.px);
    }

    #[test]
    fn a_ps1_clear_jewel_case_fits_wide_covers_full_width_and_aligns_square_booklets_flush_right() {
        let (w, h) = (170, 148);
        // 1. Wide 320x275 cover (typical ScreenScraper PS1 scan): fills full width with no dark margin bars.
        let wide = Image { w: 320, h: 275, px: vec![0xd84030; 320 * 275] };
        let out_wide = cover_fit_case(&wide, w, h, crate::media::Medium::Ps1);
        assert_eq!((out_wide.w, out_wide.h), (w as u32, h as u32));
        assert_eq!(out_wide.px[(h as usize / 2) * w as usize], 0xd84030, "wide cover reaches left edge");
        assert_eq!(out_wide.px[(h as usize / 2) * w as usize + (w as usize - 1)], 0xd84030, "wide cover reaches right edge");
        assert!(luma(out_wide.px[w as usize / 2]) > 80, "top margin keeps cover tone, never darkened bar");

        // 2. Square 1:1 NTSC booklet (black PlayStation strip on left 18%, bright cyan art on right 82%).
        let (sw, sh) = (280u32, 280u32);
        let sq = Image {
            w: sw,
            h: sh,
            px: (0..sh).flat_map(|_| (0..sw).map(|x| if x < 50 { 0x101012 } else { 0x20b0d0 })).collect(),
        };
        let out_sq = cover_fit_case(&sq, w, h, crate::media::Medium::Ps1);
        let ox = (w - h) as usize;
        // Flush right: no right-side pillarbox; rightmost column is the cover's bright cyan.
        let right_mid = out_sq.px[(h as usize / 2) * w as usize + (w as usize - 1)];
        assert_eq!(right_mid, 0x20b0d0, "square booklet sits flush right: {right_mid:06x}");
        // Left PlayStation black strip survives whole directly after the clear hinge.
        let ps_strip = out_sq.px[(h as usize / 2) * w as usize + ox + 4];
        assert!(luma(ps_strip) < 30, "black PlayStation banner preserved whole at x={}: {ps_strip:06x}", ox + 4);
        // Smoked dark-anthracite ribbed hinge (0..ox): neither a flat opaque black block nor bright milky silver,
        // with crisp horizontal rib glints matching real PlayStation jewel-case trays.
        let hinge_lumas: Vec<u32> = (8..h as usize - 8).map(|y| luma(out_sq.px[y * w as usize + ox / 2])).collect();
        let mean_luma = hinge_lumas.iter().sum::<u32>() / hinge_lumas.len().max(1) as u32;
        let min_luma = *hinge_lumas.iter().min().unwrap();
        let max_luma = *hinge_lumas.iter().max().unwrap();
        assert!((35..=95).contains(&mean_luma), "smoked hinge must be dark charcoal acrylic, not black or milky silver (mean luma {mean_luma})");
        assert!(max_luma >= 75 && max_luma - min_luma >= 35, "smoked hinge must show crisp molded rib glints (range {min_luma}..{max_luma})");

        // Classic SegaDisc jewel case retains standard cover_fit unchanged.
        assert_eq!(cover_fit_case(&sq, w, h, crate::media::Medium::SegaDisc).px, cover_fit(&sq, w, h).px);
    }

    #[test]
    fn a_cover_fills_its_label_cut_to_shape() {
        // 4 x 2: left half red, right half blue; into a square label the middle is kept.
        let img = Image {
            w: 4,
            h: 2,
            px: vec![0xff0000, 0xff0000, 0x0000ff, 0x0000ff, 0xff0000, 0xff0000, 0x0000ff, 0x0000ff],
        };
        let out = cover_fill(&img, 2, 2);
        assert_eq!((out.w, out.h), (2, 2));
        assert_eq!(out.px[0], 0xff0000);
        assert_eq!(out.px[1], 0x0000ff);
    }

    #[test]
    fn blit_shades_and_respects_transparency() {
        let mut buf = vec![0x101010u32; 4];
        let mut c = Canvas::new(&mut buf, 2, 2);
        let mut p = Pic::new(2, 2, OPAQUE | 0x808080);
        p.px[1] = 0;
        blit(&mut c, &p, 0, 0, 128, (0, 2));
        assert_eq!(c.pixels()[0], 0x404040);
        assert_eq!(c.pixels()[1], 0x101010, "transparent pixel left alone");
    }

    #[test]
    fn glow_matches_pixel_reference_at_ring_boundaries() {
        let (w, h) = (32i32, 32i32);
        let (cx, cy, rx, ry, color, strength) = (16, 16, 10, 10, 0x00ff_ffff, 1.0f32);
        let max = (strength.min(1.0) * 200.0) as u32;
        let mut got = vec![0u32; (w * h) as usize];
        let mut exp = vec![0u32; (w * h) as usize];
        {
            let mut c = Canvas::new(&mut got, w as u32, h as u32);
            glow(&mut c, cx, cy, rx, ry, color, strength);
        }
        for y in 0..h {
            for x in 0..w {
                let (dx, dy) = ((x - cx) as f32 / rx as f32, (y - cy) as f32 / ry as f32);
                let d = dx * dx + dy * dy;
                if d < 1.0 {
                    let step = ((1.0 - d) * 4.0).ceil() / 4.0;
                    exp[(y * w + x) as usize] = mix(0, color, (max as f32 * step * step) as u32);
                }
            }
        }
        assert_eq!(got, exp, "glow n=1 ring boundary mismatch (e.g. offset (1, 7) with rx=ry=10)");
    }
}

/// `p` drawn through an affine map, nearest pixel: its pixel (s, t) lands on the screen at `o + s·u + t·v`. A row walks
/// the picture in 16.16 fixed point and only over the columns the picture covers, so it costs little more than a
/// plain blit of the same pixels (a lid swinging, a disc lying down: `insert_rig`). Nothing is made.
pub fn blit_affine(c: &mut Canvas, p: &Pic, o: (f32, f32), u: (f32, f32), v: (f32, f32), shade: u32, clip: (i32, i32)) {
    blit_affine_clipped(c, p, o, u, v, shade, clip, (0, c.w), (0.0, p.h as f32));
}

/// [`blit_affine`] clipped to screen columns `cols.0..cols.1` (a disk sliding into a side drive).
#[allow(clippy::too_many_arguments)]
pub fn blit_affine_cols(c: &mut Canvas, p: &Pic, o: (f32, f32), u: (f32, f32), v: (f32, f32), shade: u32, clip: (i32, i32), cols: (i32, i32)) {
    blit_affine_clipped(c, p, o, u, v, shade, clip, cols, (0.0, p.h as f32));
}

/// [`blit_affine`] of the picture's rows `rows.0` to `rows.1` only (a cartridge half in a front-loader's opening: the part
/// still outside is drawn again over the console, `insert_scene`).
#[allow(clippy::too_many_arguments)]
pub fn blit_affine_rows(c: &mut Canvas, p: &Pic, o: (f32, f32), u: (f32, f32), v: (f32, f32), shade: u32, clip: (i32, i32), rows: (f32, f32)) {
    blit_affine_clipped(c, p, o, u, v, shade, clip, (0, c.w), rows);
}

#[allow(clippy::too_many_arguments)]
fn blit_affine_clipped(c: &mut Canvas, p: &Pic, o: (f32, f32), u: (f32, f32), v: (f32, f32), shade: u32, clip: (i32, i32), cols: (i32, i32), rows: (f32, f32)) {
    let (t_lo, t_hi) = (rows.0.max(0.0), rows.1.min(p.h as f32));
    if t_hi <= t_lo {
        return;
    }
    let (col_lo, col_hi) = (cols.0.max(0), cols.1.min(c.w));
    if col_lo >= col_hi {
        return;
    }
    let det = u.0 * v.1 - u.1 * v.0;
    if det.abs() < 1e-3 || p.w <= 0 || p.h <= 0 {
        return;
    }
    // Screen to picture: s = (dx·v.y - dy·v.x) / det, t = (dy·u.x - dx·u.y) / det.
    let (ds_dx, ds_dy, dt_dx, dt_dy) = (v.1 / det, -v.0 / det, -u.1 / det, u.0 / det);
    let (pw, ph) = (p.w as f32, p.h as f32);
    let corners = [o, (o.0 + u.0 * pw, o.1 + u.1 * pw), (o.0 + v.0 * ph, o.1 + v.1 * ph), (o.0 + u.0 * pw + v.0 * ph, o.1 + u.1 * pw + v.1 * ph)];
    let (mut lo_y, mut hi_y) = (f32::MAX, f32::MIN);
    for k in corners {
        lo_y = lo_y.min(k.1);
        hi_y = hi_y.max(k.1);
    }
    let (y0, y1) = ((lo_y.floor() as i32).max(clip.0).max(0), (hi_y.ceil() as i32).min(clip.1).min(c.h));
    let c_w = c.w;
    const ONE: f32 = 65536.0;
    let (step_s, step_t) = ((ds_dx * ONE) as i64, (dt_dx * ONE) as i64);
    let (max_s, min_t, max_t) = ((p.w as i64) << 16, (t_lo * ONE) as i64, ((t_hi * ONE) as i64).min((p.h as i64) << 16));
    // Each row's columns and where in the picture its first one reads (16.16).
    let span = |row: i32| -> (i32, i32, i64, i64) {
        let dy = row as f32 + 0.5 - o.1;
        // At the row's first column (x = 0.5).
        let s0 = (0.5 - o.0) * ds_dx + dy * ds_dy;
        let t0 = (0.5 - o.0) * dt_dx + dy * dt_dy;
        // The columns where s stays in 0..w and t in 0..h.
        let (mut a, mut b) = (col_lo as f32, col_hi as f32);
        for (v0, d, max) in [(s0, ds_dx, pw), (t0 - t_lo, dt_dx, t_hi - t_lo)] {
            if d.abs() < 1e-6 {
                if v0 < 0.0 || v0 >= max {
                    b = a;
                }
            } else {
                let (e0, e1) = (-v0 / d, (max - v0) / d);
                a = a.max(e0.min(e1));
                b = b.min(e0.max(e1));
            }
        }
        let (x0, x1) = ((a.ceil() as i32).max(col_lo), (b.floor() as i32 + 1).min(col_hi));
        (x0, x1, ((s0 + x0 as f32 * ds_dx) * ONE) as i64, ((t0 + x0 as f32 * dt_dx) * ONE) as i64)
    };
    if c.n() != 1 {
        // Painted natively: the same walk (s + k·step is its k-th step exactly), four design pixels a screen pixel.
        if y0 >= y1 {
            return;
        }
        let spans: Vec<(i32, i32, i64, i64)> = (y0..y1).map(span).collect();
        let (lo, hi) = spans.iter().filter(|s| s.0 < s.1).fold((i32::MAX, i32::MIN), |(lo, hi), s| (lo.min(s.0), hi.max(s.1)));
        if lo >= hi {
            return;
        }
        return cells_over(c, lo, hi, y0, y1, |col, row, bg| {
            let (x0, x1, s, t) = spans[(row - y0) as usize];
            if col < x0 || col >= x1 {
                return bg;
            }
            let k = (col - x0) as i64;
            let (s, t) = (s + k * step_s, t + k * step_t);
            if s >= 0 && t >= min_t && s < max_s && t < max_t {
                over(bg, p.px[((t >> 16) * p.w as i64 + (s >> 16)) as usize], shade)
            } else {
                bg
            }
        });
    }
    for row in y0..y1 {
        let (x0, x1, mut s, mut t) = span(row);
        if x0 >= x1 {
            continue;
        }
        let dst = &mut c.pixels_mut()[(row * c_w + x0) as usize..(row * c_w + x1) as usize];
        for d in dst {
            if s >= 0 && t >= min_t && s < max_s && t < max_t {
                put(d, p.px[((t >> 16) * p.w as i64 + (s >> 16)) as usize], shade);
            }
            s += step_s;
            t += step_t;
        }
    }
}

// ---- shadows and light of things that are not boxes ---------------------------------------------------

/// The soft shadow of a picture that is not a box (a console with its controller beside it, a handheld), in its own
/// shape: `soft_shadow`'s look for the TV (moved `dx` right and `dy` down, cut at the picture's own bottom, the line it
/// stands on, and fading out over `blur` pixels) without a box's grey corners where the picture has none. Made once per
/// picture; painting it is one mask of its area (`Canvas::mask`), the mask at a strength kept for the next frame.
pub struct ShapeShadow {
    /// From the picture's top left to the shadow's (the fall-off reaches beyond the picture).
    pad: i32,
    w: i32,
    h: i32,
    /// Darkness 0-255 at full strength.
    a: Vec<u8>,
    /// `a` at the strength last painted (0-256).
    at: std::cell::RefCell<Option<(u32, Rc<[u8]>)>>,
    /// That mask in screen pixels at 2 design pixels a screen pixel (`gfx::half_mask`), for the strength and the place
    /// in a screen pixel it was made for.
    half: std::cell::RefCell<Option<((u32, u8, u8), Rc<(usize, usize, Vec<u8>)>)>>,
}

/// A [`ShapeShadow`] as its numbers alone, which a thread that helps the UI can make and hand over.
pub struct ShadowMask {
    pad: i32,
    w: i32,
    h: i32,
    a: Vec<u8>,
}

impl From<ShadowMask> for ShapeShadow {
    fn from(m: ShadowMask) -> ShapeShadow {
        ShapeShadow { pad: m.pad, w: m.w, h: m.h, a: m.a, at: Default::default(), half: Default::default() }
    }
}

/// How many [`ShapeShadow`]s were made (`bench-shelf`'s `shadows_made`: none once every picture of a browse was seen).
pub static SHADOWS_MADE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

impl ShapeShadow {
    pub fn of(p: &Pic, dx: i32, dy: i32, blur: i32) -> ShapeShadow {
        ShapeShadow::mask_of(p, dx, dy, blur).into()
    }

    /// The work of [`ShapeShadow::of`].
    pub fn mask_of(p: &Pic, dx: i32, dy: i32, blur: i32) -> ShadowMask {
        SHADOWS_MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let blur = blur.max(2);
        let pad = blur + 1;
        let (w, h) = (p.w + dx.max(0) + 2 * pad, p.h + 2 * pad);
        let (wu, hu) = (w as usize, h as usize);
        // The picture's solid pixels moved by (dx, dy), above the line it stands on.
        let mut mask = vec![0u8; wu * hu];
        let x_start = dx.max(0).min(p.w);
        let y_start = dy.max(0).min(p.h);
        let x_end = (p.w + dx).clamp(x_start, p.w);
        let y_end = (p.h + dy).clamp(y_start, p.h);
        for y in y_start..y_end {
            let src_row = &p.px[((y - dy) * p.w) as usize..][..p.w as usize];
            let dst_row = &mut mask[((y + pad) as usize) * wu..][..wu];
            for x in x_start..x_end {
                if src_row[(x - dx) as usize] >> 24 != 0 {
                    dst_row[(x + pad) as usize] = 1;
                }
            }
        }
        // Full strength up to a quarter of the fall-off out, then two box blurs over the rest: `soft_shadow`'s soft edge.
        let grow = blur / 4;
        let r = ((blur - grow) / 2).max(1);
        let mut m = vec![0f32; wu * hu];
        if grow > 0 {
            let g = grow as usize;
            let mut hmask = vec![0u8; wu * hu];
            for y in 0..hu {
                let s = &mask[y * wu..(y + 1) * wu];
                let d = &mut hmask[y * wu..(y + 1) * wu];
                let mut cnt: i32 = s[..=g.min(wu - 1)].iter().map(|&v| v as i32).sum();
                for x in 0..wu {
                    if cnt > 0 {
                        d[x] = 1;
                    }
                    if x + g + 1 < wu {
                        cnt += s[x + g + 1] as i32;
                    }
                    if x >= g {
                        cnt -= s[x - g] as i32;
                    }
                }
            }
            // Row-major vertical dilation using a sliding per-column counter.
            let mut col_cnt = vec![0i32; wu];
            for y in 0..=g.min(hu - 1) {
                let s = &hmask[y * wu..(y + 1) * wu];
                for x in 0..wu {
                    col_cnt[x] += s[x] as i32;
                }
            }
            for y in 0..hu {
                let d = &mut m[y * wu..(y + 1) * wu];
                for x in 0..wu {
                    if col_cnt[x] > 0 {
                        d[x] = 1.0;
                    }
                }
                if y + g + 1 < hu {
                    let add = &hmask[(y + g + 1) * wu..(y + g + 2) * wu];
                    for x in 0..wu {
                        col_cnt[x] += add[x] as i32;
                    }
                }
                if y >= g {
                    let sub = &hmask[(y - g) * wu..(y - g + 1) * wu];
                    for x in 0..wu {
                        col_cnt[x] -= sub[x] as i32;
                    }
                }
            }
        } else {
            for (d, &s) in m.iter_mut().zip(&mask) {
                if s != 0 {
                    *d = 1.0;
                }
            }
        }
        let ru = r as usize;
        let denom = (2 * r + 1) as f32;
        let mut tmp = vec![0f32; wu * hu];
        let mut col_sum = vec![0f32; wu];
        for _ in 0..2 {
            // Horizontal running sum (sequential).
            for y in 0..hu {
                let s = &m[y * wu..(y + 1) * wu];
                let d = &mut tmp[y * wu..(y + 1) * wu];
                let mut sum: f32 = s[..=ru.min(wu - 1)].iter().sum();
                for x in 0..wu {
                    d[x] = sum / denom;
                    if x + ru + 1 < wu {
                        sum += s[x + ru + 1];
                    }
                    if x >= ru {
                        sum -= s[x - ru];
                    }
                }
            }
            // Vertical running sum in row-major order (sequential cache-friendly access).
            col_sum.fill(0.0);
            for y in 0..=ru.min(hu - 1) {
                let s = &tmp[y * wu..(y + 1) * wu];
                for x in 0..wu {
                    col_sum[x] += s[x];
                }
            }
            for y in 0..hu {
                let d = &mut m[y * wu..(y + 1) * wu];
                for x in 0..wu {
                    d[x] = col_sum[x] / denom;
                }
                if y + ru + 1 < hu {
                    let add = &tmp[(y + ru + 1) * wu..(y + ru + 2) * wu];
                    for x in 0..wu {
                        col_sum[x] += add[x];
                    }
                }
                if y >= ru {
                    let sub = &tmp[(y - ru) * wu..(y - ru + 1) * wu];
                    for x in 0..wu {
                        col_sum[x] -= sub[x];
                    }
                }
            }
        }
        ShadowMask { pad, w, h, a: m.iter().map(|v| (v * 255.0).round().clamp(0.0, 255.0) as u8).collect() }
    }

    /// Its shadow for the picture standing at (x, y), `strength` (0-1) as `soft_shadow`'s, only rows `clip.0..clip.1`.
    /// The same pixels as one `Canvas::blend_with` put per pixel of it (`paint_put_by_put`), without a call per design
    /// pixel: a handheld in the Cabinet TV's place had its shadow put pixel by pixel in every frame, ~2.5x the rest of
    /// a frame (0.6.0: the Cabinet's p95 on the RG35XX Plus 33.0 -> 37.9 ms against 0.5.1, its handheld larger).
    pub fn paint(&self, c: &mut Canvas, x: i32, y: i32, strength: f32, clip: (i32, i32)) {
        let (x0, y0) = (x - self.pad, y - self.pad);
        let k = (strength.clamp(0.0, 1.0) * 256.0) as u32;
        let (top, bottom) = (y0.max(clip.0), (y0 + self.h).min(clip.1));
        if top >= bottom {
            return;
        }
        let made = self.at.borrow().as_ref().filter(|(at, _)| *at == k).map(|(_, a)| a.clone());
        let alpha = made.unwrap_or_else(|| {
            let a: Rc<[u8]> = self.a.iter().map(|&a| (a as u32 * k >> 8) as u8).collect();
            *self.at.borrow_mut() = Some((k, a.clone()));
            a
        });
        let w = self.w as usize;
        if c.n() == 2 && (top, bottom) == (y0, y0 + self.h) {
            // Whole, as most frames paint it: `Canvas::mask`'s steps with its screen pixels kept.
            let (sx, sy, fx, fy) = c.cell(x0, y0);
            let key = (k, fx & 1, fy & 1);
            let kept = self.half.borrow().as_ref().filter(|(at, _)| *at == key).map(|(_, h)| h.clone());
            let half = kept.unwrap_or_else(|| {
                let h = Rc::new(crate::gfx::half_mask(&alpha, w, self.h as usize, fx, fy));
                *self.half.borrow_mut() = Some((key, h.clone()));
                h
            });
            c.mask_screen(sx, sy, half.0, half.1, &half.2, 0);
            return;
        }
        let rows = &alpha[(top - y0) as usize * w..(bottom - y0) as usize * w];
        c.mask(x0, top, w, (bottom - top) as usize, rows, 0);
    }

    /// `paint` as it was: one `blend_with` put per pixel of the shadow (the reference of its test).
    #[cfg(test)]
    fn paint_put_by_put(&self, c: &mut Canvas, x: i32, y: i32, strength: f32, clip: (i32, i32)) {
        let (x0, y0) = (x - self.pad, y - self.pad);
        let k = (strength.clamp(0.0, 1.0) * 256.0) as u32;
        c.blend_with((x0, y0.max(clip.0), self.w, (y0 + self.h).min(clip.1) - y0.max(clip.0)), 0, |put| {
            for yy in 0..self.h {
                for xx in 0..self.w {
                    let a = self.a[(yy * self.w + xx) as usize] as u32 * k >> 8;
                    if a > 0 {
                        put(x0 + xx, y0 + yy, a as u8);
                    }
                }
            }
        });
    }
}

/// A picture of dark plastic (a black Mega Drive, a Jet Black GameCube) lit from above on the dark page, where it would
/// sink into the dark: its top edge catches the room's warm light, a little of it falling down its front. Pictures that
/// are not dark stay as they are. True if it was lit.
pub fn light_from_above(p: &mut Pic, light: u32) -> bool {
    let solid: Vec<usize> = (0..p.px.len()).filter(|&i| p.px[i] >> 24 != 0).collect();
    if solid.is_empty() {
        return false;
    }
    let luma = |c: u32| (299 * (c >> 16 & 0xff) + 587 * (c >> 8 & 0xff) + 114 * (c & 0xff)) / 1000;
    let mean = solid.iter().map(|&i| luma(p.px[i])).sum::<u32>() / solid.len() as u32;
    if mean >= DARK_PLASTIC {
        return false;
    }
    let (w, h) = (p.w, p.h);
    let at = |px: &[u32], x: i32, y: i32| x >= 0 && y >= 0 && x < w && y < h && px[(y * w + x) as usize] >> 24 != 0;
    // The light seam round the picture (the photo's background at its edge, unseen on a light card) would frame it on
    // the dark page: edge pixels much lighter than the plastic go.
    // Up to two pixels deep, where it is dithered.
    for _ in 0..2 {
        let seam = p.px.clone();
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) as usize;
                let edge = [(-1, 0), (1, 0), (0, -1), (0, 1)].iter().any(|&(dx, dy)| !at(&seam, x + dx, y + dy));
                if at(&seam, x, y) && edge && luma(seam[i]) > mean + SEAM {
                    p.px[i] = 0;
                }
            }
        }
    }
    let old = p.px.clone();
    for y in 0..h {
        for x in 0..w {
            if !at(&old, x, y) {
                continue;
            }
            // Down the front, less and less; the top edge (nothing above it) and the next row the most.
            let mut t = 34 - 26 * y / h.max(1);
            if !at(&old, x, y - 1) {
                t = 120;
            } else if !at(&old, x, y - 2) {
                t = 70;
            }
            let i = (y * w + x) as usize;
            p.px[i] = (old[i] & 0xff00_0000) | crate::gfx::mix(old[i] & 0xff_ffff, light, t as u32);
        }
    }
    p.changed();
    true
}

/// The mean brightness (0-255) under which a picture counts as dark plastic for `light_from_above`.
const DARK_PLASTIC: u32 = 64;
/// How much lighter than the dark plastic's mean an edge pixel is when it is the photo's seam, not the console.
const SEAM: u32 = 40;
