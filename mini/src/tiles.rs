//! What of a painted frame really changed, in tiles: the screen cut into `TILE_W` x `TILE_H` tiles, each with a hash of
//! its pixels. A frame goes to the framebuffer only where its tiles differ from the frame before (`Changed::refine`);
//! the insert scene also uses the hashes to know where it stands over the card (`insert::Settled`). On the Miyoo Mini
//! writing the framebuffer costs more than reading the picture once: a shelf move whose painted band is three quarters
//! of the screen changes tiles over about two fifths of it, a turning game card about a tenth.

/// The tiles: 32 pixels (a 128-byte stretch of a row) by 16 rows.
pub const TILE_W: usize = 32;
pub const TILE_H: usize = 16;

/// Tiles across and down a `w` x `h` picture (the last ones may be smaller).
pub fn tiles_of(w: usize, h: usize) -> (usize, usize) {
    (w.div_ceil(TILE_W), h.div_ceil(TILE_H))
}

/// Four interleaved polynomial hashes (`h * K + pixel`, modulo 2^32, pixel `i` of a tile row into lane `i % 4`) per tile
/// of `px` (`w` pixels a row) into `out`. `K` is odd, so a change of any one pixel always changes its lane's hash; for
/// more than one changed pixel in a lane, two different tiles hash alike with a chance of about 2^-32 per lane.
pub fn hash_tiles(px: &[u32], w: usize, h: usize, out: &mut Vec<[u32; 4]>) {
    let (tx, ty) = tiles_of(w, h);
    out.clear();
    out.resize(tx * ty, [0; 4]);
    for (y, row) in px.chunks_exact(w).take(h).enumerate() {
        let line = &mut out[(y / TILE_H) * tx..][..tx];
        for (state, seg) in line.iter_mut().zip(row.chunks(TILE_W)) {
            hash_run(state, seg);
        }
    }
}

/// The hash of tile `i` alone, as `hash_tiles` gives it.
fn hash_tile(px: &[u32], (w, h): (usize, usize), i: usize) -> [u32; 4] {
    let (tx, _) = tiles_of(w, h);
    let (x0, y0) = ((i % tx) * TILE_W, (i / tx) * TILE_H);
    let x1 = (x0 + TILE_W).min(w);
    let mut state = [0; 4];
    for y in y0..(y0 + TILE_H).min(h) {
        hash_run(&mut state, &px[y * w + x0..y * w + x1]);
    }
    state
}

const HASH_K: u32 = 0x9e37_79b1;

#[inline]
fn hash_run(state: &mut [u32; 4], seg: &[u32]) {
    let mut quads = seg.chunks_exact(4);
    #[cfg(all(target_arch = "arm", target_feature = "neon", target_endian = "little"))]
    // SAFETY: built with +neon; each quad is 4 u32 read as one vector, the state 4 u32 as one vector.
    unsafe {
        use std::arch::arm::*;
        let k = vdupq_n_u32(HASH_K);
        let mut h = vld1q_u32(state.as_ptr());
        for q in &mut quads {
            h = vmlaq_u32(vld1q_u32(q.as_ptr()), h, k);
        }
        vst1q_u32(state.as_mut_ptr(), h);
    }
    #[cfg(not(all(target_arch = "arm", target_feature = "neon", target_endian = "little")))]
    for q in &mut quads {
        for (s, &v) in state.iter_mut().zip(q) {
            *s = s.wrapping_mul(HASH_K).wrapping_add(v);
        }
    }
    for (s, &v) in state.iter_mut().zip(quads.remainder()) {
        *s = s.wrapping_mul(HASH_K).wrapping_add(v);
    }
}

/// The tiles marked in `on` as rectangles `(x, y, w, h)` of a `w` x `h` picture: each tile row's runs of marked tiles,
/// a run joined to the one right above it when they span the same columns.
pub fn tile_rects(on: impl Fn(usize) -> bool, (w, h): (usize, usize)) -> Vec<(i32, i32, i32, i32)> {
    let (tx, ty) = tiles_of(w, h);
    let mut out: Vec<(i32, i32, i32, i32)> = Vec::new();
    let mut above: Vec<usize> = Vec::new();
    for r in 0..ty {
        let (y0, y1) = (r * TILE_H, ((r + 1) * TILE_H).min(h));
        let mut here = Vec::new();
        let mut c = 0;
        while c < tx {
            if !on(r * tx + c) {
                c += 1;
                continue;
            }
            let c0 = c;
            while c < tx && on(r * tx + c) {
                c += 1;
            }
            let (x0, x1) = ((c0 * TILE_W) as i32, (c * TILE_W).min(w) as i32);
            match above.iter().find(|&&i| out[i].0 == x0 && out[i].2 == x1 - x0 && (out[i].1 + out[i].3) as usize == y0) {
                Some(&i) => {
                    out[i].3 += (y1 - y0) as i32;
                    here.push(i);
                }
                None => {
                    here.push(out.len());
                    out.push((x0, y0 as i32, x1 - x0, (y1 - y0) as i32));
                }
            }
        }
        above = here;
    }
    out
}

/// The tile hashes of the frame sent last, to send the next one only where it differs.
#[derive(Default)]
pub struct Changed {
    size: (usize, usize),
    hashes: Vec<[u32; 4]>,
    valid: bool,
    marked: Vec<bool>,
}

impl Changed {
    /// The rectangles of `px` (`w` x `h`) to send: of what the paint says it changed (`dirty`; `None` the whole
    /// picture), the tiles whose pixels differ from the frame before. `kept`: the picture outside `dirty` is the frame
    /// before as it was sent (the paint kept the canvas); otherwise every tile is hashed anew and `dirty` goes out as
    /// it is. Pixel for pixel the screen is what sending `dirty` would make it.
    pub fn refine(&mut self, px: &[u32], w: usize, h: usize, dirty: Option<&[(i32, i32, i32, i32)]>, kept: bool) -> Option<Vec<(i32, i32, i32, i32)>> {
        if !kept || !self.valid || self.size != (w, h) {
            hash_tiles(px, w, h, &mut self.hashes);
            self.size = (w, h);
            self.valid = true;
            return dirty.map(<[_]>::to_vec);
        }
        let (tx, ty) = tiles_of(w, h);
        self.marked.clear();
        self.marked.resize(tx * ty, dirty.is_none());
        for &(x, y, rw, rh) in dirty.unwrap_or_default() {
            let (x0, y0) = (x.max(0) as usize, y.max(0) as usize);
            let (x1, y1) = (((x + rw).max(0) as usize).min(w), ((y + rh).max(0) as usize).min(h));
            if x0 >= x1 || y0 >= y1 {
                continue;
            }
            for r in y0 / TILE_H..y1.div_ceil(TILE_H) {
                for c in x0 / TILE_W..x1.div_ceil(TILE_W) {
                    self.marked[r * tx + c] = true;
                }
            }
        }
        for i in 0..tx * ty {
            if self.marked[i] {
                let now = hash_tile(px, (w, h), i);
                self.marked[i] = now != self.hashes[i];
                self.hashes[i] = now;
            }
        }
        Some(tile_rects(|i| self.marked[i], (w, h)))
    }

    /// The next frame is sent as painted (after the screen was drawn by someone else, or the picture changed size).
    pub fn forget(&mut self) {
        self.valid = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One pixel changed anywhere in a picture of odd size changes exactly its tile's hash, and `refine` sends exactly
    /// that tile; changes inside what the paint named but undone again send nothing; what is outside the paint's
    /// rectangles is never looked at.
    #[test]
    fn one_changed_pixel_is_sent_as_its_own_tile_and_nothing_else() {
        let (w, h) = (75usize, 37usize);
        let mut seed = 0x1234_5678u32;
        let mut px: Vec<u32> = (0..w * h)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                seed & 0xff_ffff
            })
            .collect();
        let mut sent = Changed::default();
        assert_eq!(sent.refine(&px, w, h, None, true), None, "the first frame goes out whole");
        for (x, y) in [(0, 0), (74, 36), (31, 15), (32, 16), (64, 32), (40, 20)] {
            px[y * w + x] ^= 1 << (x % 24);
            let r = sent.refine(&px, w, h, None, true).unwrap();
            let (c0, r0) = ((x / TILE_W) * TILE_W, (y / TILE_H) * TILE_H);
            assert_eq!(r, vec![(c0 as i32, r0 as i32, ((c0 + TILE_W).min(w) - c0) as i32, ((r0 + TILE_H).min(h) - r0) as i32)], "pixel {x},{y}");
            assert_eq!(sent.refine(&px, w, h, None, true), Some(Vec::new()), "nothing changed since");
        }
        // Painted over with the same pixels: nothing to send.
        assert_eq!(sent.refine(&px, w, h, Some(&[(0, 0, w as i32, h as i32)]), true), Some(Vec::new()));
        // A change outside the named rectangle is the paint's business, not looked at.
        px[0] ^= 0x10;
        assert_eq!(sent.refine(&px, w, h, Some(&[(40, 20, 5, 5)]), true), Some(Vec::new()));
        // Not kept: everything hashed anew, the paint's own rectangles go out.
        assert_eq!(sent.refine(&px, w, h, Some(&[(1, 2, 3, 4)]), false), Some(vec![(1, 2, 3, 4)]));
    }

    /// Changed tiles side by side and above each other come as few rectangles, and every changed tile is in one.
    #[test]
    fn changed_tiles_come_as_few_rectangles_covering_each() {
        let (w, h) = (100usize, 50usize);
        let (tx, ty) = tiles_of(w, h);
        let on = |i: usize| {
            let (c, r) = (i % tx, i / tx);
            (1..=2).contains(&c) && r <= 2 || c == 3 && r == 3
        };
        let rects = tile_rects(on, (w, h));
        assert_eq!(rects, vec![(32, 0, 64, 48), (96, 48, 4, 2)]);
        for i in 0..tx * ty {
            let (x, y) = (((i % tx) * TILE_W) as i32, ((i / tx) * TILE_H) as i32);
            let covered = rects.iter().any(|r| x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3);
            assert_eq!(covered, on(i), "tile {i}");
        }
    }
}
