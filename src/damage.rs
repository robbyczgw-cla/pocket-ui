//! Which rows of a frame changed since the one before: pocket-ui says them to the screen's bridge with each picture
//! (`wl_surface.damage_buffer`), and the Brick's `pocket-fb` puts only those rows into its GPU texture. The whole
//! 1024x768 upload cost 6.8-7.9 ms of every frame on the Brick's A133P, memory-bound like the paint beside it
//! (BRICK-60FPS.md); a clock, a cursor or one moving case changes a few rows of it.
//!
//! pocket-ui paints every frame whole, so it finds the rows by content: a 64-bit hash per row against the frame before
//! ([`RowHashes`]). What it doesn't know (the first frame, a new size, after a failed frame) is the whole frame.

/// Rows of a picture, top first: `Spans` are half-open `start..end`, sorted, apart by more than [`MERGE_GAP`]; `All` is
/// every row (a picture nobody said anything about).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rows {
    All,
    Spans(Vec<(u32, u32)>),
}

/// Spans this close are one: each upload call has its own cost, a few rows more in one call are cheaper than two calls.
pub const MERGE_GAP: u32 = 16;

impl Default for Rows {
    fn default() -> Rows {
        Rows::Spans(Vec::new())
    }
}

impl Rows {
    pub fn none() -> Rows {
        Rows::default()
    }

    /// Adds rows `start..end` (an empty range adds nothing).
    pub fn add(&mut self, start: u32, end: u32) {
        let Rows::Spans(spans) = self else { return };
        if start >= end {
            return;
        }
        let (mut s, mut e) = (start, end);
        // Everything that touches the new span (within MERGE_GAP) goes into it.
        let first = spans.partition_point(|&(_, se)| se.saturating_add(MERGE_GAP) < s);
        let mut last = first;
        while last < spans.len() && spans[last].0 <= e.saturating_add(MERGE_GAP) {
            s = s.min(spans[last].0);
            e = e.max(spans[last].1);
            last += 1;
        }
        spans.splice(first..last, [(s, e)]);
    }

    /// Everything in `other` too.
    pub fn union(&mut self, other: &Rows) {
        match other {
            Rows::All => *self = Rows::All,
            Rows::Spans(o) => {
                for &(s, e) in o {
                    self.add(s, e);
                }
            }
        }
    }

    /// How many of a picture's `height` rows these are.
    pub fn count(&self, height: u32) -> u32 {
        match self {
            Rows::All => height,
            Rows::Spans(s) => s.iter().map(|&(a, b)| b.min(height).saturating_sub(a.min(height))).sum(),
        }
    }

    /// The spans inside a picture of `height` rows (`All` is one span over all of them).
    pub fn spans(&self, height: u32) -> Vec<(u32, u32)> {
        match self {
            Rows::All => vec![(0, height)],
            Rows::Spans(s) => s.iter().map(|&(a, b)| (a.min(height), b.min(height))).filter(|(a, b)| a < b).collect(),
        }
    }
}

struct HashTask {
    rows_ptr: usize,
    rows_len: usize,
    kept_ptr: usize,
    kept_len: usize,
    new_ptr: usize,
    new_len: usize,
    width: usize,
    known: bool,
}

struct PoolState {
    generation: u64,
    tasks: Vec<Option<HashTask>>,
    remaining: usize,
    stop: bool,
}

struct HashPool {
    shared: std::sync::Arc<(std::sync::Mutex<PoolState>, std::sync::Condvar, std::sync::Condvar)>,
    threads: Vec<std::thread::JoinHandle<()>>,
    spawns: usize,
}

struct PoolWait<'a>(&'a std::sync::Arc<(std::sync::Mutex<PoolState>, std::sync::Condvar, std::sync::Condvar)>);

impl Drop for PoolWait<'_> {
    fn drop(&mut self) {
        let (lock, _, done_cv) = &**self.0;
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        while st.remaining > 0 {
            st = done_cv.wait(st).unwrap_or_else(|e| e.into_inner());
        }
    }
}

impl HashPool {
    fn new() -> Self {
        let state = PoolState { generation: 0, tasks: Vec::new(), remaining: 0, stop: false };
        Self {
            shared: std::sync::Arc::new((std::sync::Mutex::new(state), std::sync::Condvar::new(), std::sync::Condvar::new())),
            threads: Vec::new(),
            spawns: 0,
        }
    }

    fn ensure_workers(&mut self, want: usize) {
        while self.threads.len() < want {
            let id = self.threads.len();
            let start_gen = {
                let mut st = self.shared.0.lock().unwrap_or_else(|e| e.into_inner());
                st.tasks.push(None);
                st.generation
            };
            let shared = self.shared.clone();
            if let Ok(handle) = std::thread::Builder::new().name(format!("damage-{id}")).spawn(move || {
                let mut seen = start_gen;
                let (lock, work_cv, done_cv) = &*shared;
                loop {
                    let task = {
                        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                        while !st.stop && st.generation == seen {
                            st = work_cv.wait(st).unwrap_or_else(|e| e.into_inner());
                        }
                        if st.stop {
                            return;
                        }
                        seen = st.generation;
                        st.tasks[id].take()
                    };
                    if let Some(t) = task {
                        // SAFETY: `changed_in` partitions `pixels`, `hashes`, and `new` into disjoint
                        // bands and waits on `PoolWait` until `remaining == 0` before returning.
                        let rows = unsafe { std::slice::from_raw_parts(t.rows_ptr as *const u32, t.rows_len) };
                        let kept = unsafe { std::slice::from_raw_parts_mut(t.kept_ptr as *mut u64, t.kept_len) };
                        let new = unsafe { std::slice::from_raw_parts_mut(t.new_ptr as *mut bool, t.new_len) };
                        hash_band_rows(rows, kept, new, t.width, t.known);
                        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                        st.remaining -= 1;
                        if st.remaining == 0 {
                            done_cv.notify_one();
                        }
                    }
                }
            }) {
                self.threads.push(handle);
                self.spawns += 1;
            } else {
                break;
            }
        }
    }
}

impl Drop for HashPool {
    fn drop(&mut self) {
        {
            let (lock, work_cv, _) = &*self.shared;
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            st.stop = true;
            work_cv.notify_all();
        }
        for handle in self.threads.drain(..) {
            let _ = handle.join();
        }
    }
}

fn hash_band_rows(rows: &[u32], kept: &mut [u64], new: &mut [bool], width: usize, known: bool) {
    for ((row, kept), new) in rows.chunks_exact(width).zip(kept.iter_mut()).zip(new.iter_mut()) {
        let hash = row_hash(row);
        *new = !known || *kept != hash;
        *kept = hash;
    }
}

/// The row hashes of the frame painted last, to find the rows the next one changes.
#[derive(Default)]
pub struct RowHashes {
    size: (u32, u32),
    hashes: Vec<u64>,
    /// Per row of the last call: whether it changed (kept to save an allocation a frame).
    new: Vec<bool>,
    /// Persistent worker threads reused across frames so 60 FPS hashing spawns zero threads per frame.
    pool: Option<HashPool>,
}

/// The threads that hash a frame's rows (the painting one and two more). Reading the 3 MB of a 1024x768 frame is at
/// the A53's memory floor on one core (2.0 ms); three cores read it in 1.2 ms (bench on the Brick, docs/TRIMUI-BRICK.md).
/// The Brick has four: pocket-fb's picture goes up on the fourth meanwhile.
pub const HASH_THREADS: usize = 3;

impl RowHashes {
    /// The next frame is compared with nothing: it is all new (a failed frame, a new surface).
    pub fn forget(&mut self) {
        self.size = (0, 0);
        self.hashes.clear();
    }

    /// The rows of `pixels` (`w` by `h`, row by row) that differ from the frame given last; that frame is then this one.
    /// The rows are hashed in [`HASH_THREADS`] bands at once.
    pub fn changed(&mut self, pixels: &[u32], w: u32, h: u32) -> Rows {
        self.changed_in(pixels, w, h, HASH_THREADS)
    }

    /// `changed` with the rows hashed in `bands` bands, each on its own thread (one: on this thread only).
    pub fn changed_in(&mut self, pixels: &[u32], w: u32, h: u32, bands: usize) -> Rows {
        let (wu, hu) = (w as usize, h as usize);
        if w == 0 || pixels.len() < wu * hu {
            self.forget();
            return Rows::All;
        }
        let known = self.size == (w, h) && self.hashes.len() == hu;
        self.hashes.resize(hu, 0);
        self.new.resize(hu, false);
        self.size = (w, h);
        let per = hu.div_ceil(bands.clamp(1, hu.max(1)));
        let pixels = &pixels[..wu * hu];
        if per >= hu {
            hash_band_rows(pixels, &mut self.hashes, &mut self.new, wu, known);
        } else {
            let mut parts = pixels.chunks(per * wu).zip(self.hashes.chunks_mut(per)).zip(self.new.chunks_mut(per));
            let mine = parts.next();
            let mut rest: Vec<_> = parts.collect();
            let pool = self.pool.get_or_insert_with(HashPool::new);
            pool.ensure_workers(rest.len());
            let live = pool.threads.len().min(rest.len());
            let overflow = rest.split_off(live);
            if live > 0 {
                let (lock, work_cv, _) = &*pool.shared;
                {
                    let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                    for (i, ((rows, kept), new)) in rest.into_iter().enumerate() {
                        st.tasks[i] = Some(HashTask {
                            rows_ptr: rows.as_ptr() as usize,
                            rows_len: rows.len(),
                            kept_ptr: kept.as_mut_ptr() as usize,
                            kept_len: kept.len(),
                            new_ptr: new.as_mut_ptr() as usize,
                            new_len: new.len(),
                            width: wu,
                            known,
                        });
                    }
                    st.remaining = live;
                    st.generation = st.generation.wrapping_add(1);
                    work_cv.notify_all();
                }
                let _wait = PoolWait(&pool.shared);
                if let Some(((rows, kept), new)) = mine {
                    hash_band_rows(rows, kept, new, wu, known);
                }
                for ((rows, kept), new) in overflow {
                    hash_band_rows(rows, kept, new, wu, known);
                }
            } else {
                if let Some(((rows, kept), new)) = mine {
                    hash_band_rows(rows, kept, new, wu, known);
                }
                for ((rows, kept), new) in overflow {
                    hash_band_rows(rows, kept, new, wu, known);
                }
            }
        }
        if !known {
            return Rows::All;
        }
        let mut rows = Rows::none();
        let mut run: Option<u32> = None;
        for (y, &new) in self.new.iter().enumerate() {
            match (new, run) {
                (true, None) => run = Some(y as u32),
                (false, Some(s)) => {
                    rows.add(s, y as u32);
                    run = None;
                }
                _ => {}
            }
        }
        if let Some(s) = run {
            rows.add(s, h);
        }
        rows
    }

    /// Like [`changed`](Self::changed), but only re-hashes rows inside `dirty` when the previous frame's hashes at
    /// `(w, h)` are already known. Untouched rows keep their stored hashes without reading memory, keeping the next
    /// full frame's `changed` exact while partial frames avoid scanning unchanged bands.
    pub fn update_rows(&mut self, pixels: &[u32], w: u32, h: u32, dirty: &Rows) -> Rows {
        let (wu, hu) = (w as usize, h as usize);
        if w == 0 || pixels.len() < wu * hu || self.size != (w, h) || self.hashes.len() != hu || *dirty == Rows::All {
            return self.changed(pixels, w, h);
        }
        let mut rows = Rows::none();
        for (a, b) in dirty.spans(h) {
            let mut run: Option<u32> = None;
            for y in a..b {
                let yu = y as usize;
                let hash = row_hash(&pixels[yu * wu..(yu + 1) * wu]);
                let diff = self.hashes[yu] != hash;
                self.hashes[yu] = hash;
                match (diff, run) {
                    (true, None) => run = Some(y),
                    (false, Some(s)) => {
                        rows.add(s, y);
                        run = None;
                    }
                    _ => {}
                }
            }
            if let Some(s) = run {
                rows.add(s, b);
            }
        }
        rows
    }
}

/// A row's 64-bit hash: four lanes of xor-multiply over the pixels two at a time (independent lanes keep the A53's
/// multiplier busy while the next words load), then mixed. Not linear, so the same change in two places doesn't cancel out.
pub fn row_hash(row: &[u32]) -> u64 {
    const K: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut lanes = [0x243f_6a88_85a3_08d3u64, 0x1319_8a2e_0370_7344, 0xa409_3822_299f_31d0, 0x082e_fa98_ec4e_6c89];
    let mut quads = row.chunks_exact(8);
    for q in &mut quads {
        for (i, lane) in lanes.iter_mut().enumerate() {
            let word = u64::from(q[2 * i]) | (u64::from(q[2 * i + 1]) << 32);
            *lane = (*lane ^ word).wrapping_mul(K);
        }
    }
    for (i, &p) in quads.remainder().iter().enumerate() {
        lanes[i % 4] = (lanes[i % 4] ^ u64::from(p) ^ 0xff00_0000_0000).wrapping_mul(K);
    }
    let mut h = row.len() as u64;
    for lane in lanes {
        h = (h ^ lane ^ (lane >> 29)).wrapping_mul(K).rotate_left(23);
    }
    h ^ (h >> 32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans_merge_when_they_touch_or_come_close() {
        let mut r = Rows::none();
        r.add(100, 110);
        r.add(10, 20);
        r.add(200, 201);
        assert_eq!(r, Rows::Spans(vec![(10, 20), (100, 110), (200, 201)]));
        r.add(115, 120);
        assert_eq!(r, Rows::Spans(vec![(10, 20), (100, 120), (200, 201)]), "5 rows apart: one span");
        r.add(18, 190);
        assert_eq!(r, Rows::Spans(vec![(10, 201)]), "one span over the others takes them in");
        r.add(5, 5);
        assert_eq!(r.count(768), 191);
        let mut all = Rows::All;
        all.add(1, 2);
        assert_eq!(all, Rows::All);
        r.union(&Rows::All);
        assert_eq!(r.spans(768), vec![(0, 768)]);
        assert_eq!(Rows::Spans(vec![(700, 900)]).spans(768), vec![(700, 768)]);
        assert_eq!(Rows::Spans(vec![(800, 900)]).count(768), 0);
    }

    #[test]
    fn update_rows_matches_full_hash_and_keeps_subsequent_full_hash_exact() {
        let (w, h) = (64u32, 100u32);
        let mut frame = vec![0x112233u32; (w * h) as usize];
        let mut partial = RowHashes::default();
        let mut full = RowHashes::default();
        assert_eq!(partial.changed(&frame, w, h), Rows::All);
        assert_eq!(full.changed(&frame, w, h), Rows::All);

        // Mutate rows 30..45, report dirty hint 25..50.
        for y in 30..45usize {
            frame[y * w as usize + 5] = 0xabcdef;
        }
        let mut hint = Rows::none();
        hint.add(25, 50);
        let got_partial = partial.update_rows(&frame, w, h, &hint);
        let got_full = full.changed(&frame, w, h);
        assert_eq!(got_partial, got_full);
        assert_eq!(got_partial, Rows::Spans(vec![(30, 45)]));

        // Next frame mutates a different band via full `changed()`: hashes must still agree completely.
        frame[80 * w as usize + 1] = 0x556677;
        assert_eq!(partial.changed(&frame, w, h), full.changed(&frame, w, h));
    }

    /// The rows are hashed in bands on threads: a change on a band's first or last row, a frame whose rows don't
    /// divide by the bands, a frame of fewer rows than bands, all find the same rows as one thread does.
    #[test]
    fn rows_hashed_on_threads_find_the_same_rows_as_one_thread() {
        for (w, h) in [(1024u32, 768u32), (640, 481), (7, 2), (33, 1), (1240, 1080)] {
            let mut frame: Vec<u32> = (0..w * h).map(|i| i.wrapping_mul(2_654_435_761)).collect();
            let (mut one, mut three, mut five) = (RowHashes::default(), RowHashes::default(), RowHashes::default());
            assert_eq!(three.changed_in(&frame, w, h, 3), Rows::All);
            assert_eq!(five.changed_in(&frame, w, h, 5), Rows::All);
            one.changed_in(&frame, w, h, 1);
            // Every band's edges at 3 and 5 bands, the first and last row, one in the middle.
            let mut edges = vec![0, h - 1, h / 2];
            for bands in [3, 5] {
                let per = h.div_ceil(bands);
                for b in 1..bands {
                    edges.extend([(b * per).saturating_sub(1), b * per].into_iter().filter(|&y| y < h));
                }
            }
            for (k, &y) in edges.iter().enumerate() {
                frame[(y * w + (k as u32 % w)) as usize] ^= 0x0001_0101;
                let want = one.changed_in(&frame, w, h, 1);
                assert_eq!(want.count(h), 1, "{w}x{h}: row {y} changed alone");
                assert_eq!(three.changed_in(&frame, w, h, 3), want, "{w}x{h}, 3 bands: row {y}");
                assert_eq!(five.changed_in(&frame, w, h, 5), want, "{w}x{h}, 5 bands: row {y}");
            }
            // Nothing changed: no rows, on threads too.
            assert_eq!(three.changed_in(&frame, w, h, 3), Rows::none());
        }
    }

    #[test]
    fn the_rows_a_frame_changed_are_found_and_nothing_else() {
        let (w, h) = (1024u32, 768u32);
        let mut frame: Vec<u32> = (0..w * h).map(|i| 0x0020_3040 + (i % 7)).collect();
        let mut hashes = RowHashes::default();
        assert_eq!(hashes.changed(&frame, w, h), Rows::All, "the first frame is all new");
        assert_eq!(hashes.changed(&frame, w, h), Rows::none(), "the same frame again changes nothing");
        // One pixel in row 300, the clock's rows 20..40, the bottom row.
        frame[(300 * w + 517) as usize] ^= 1;
        for y in 20..40 {
            frame[(y * w + 900) as usize] = 0xffffff;
        }
        frame[((h - 1) * w) as usize] = 0;
        assert_eq!(hashes.changed(&frame, w, h), Rows::Spans(vec![(20, 40), (300, 301), (767, 768)]));
        // The same change in two places of a row (a symmetric layout) is still a change.
        frame[(500 * w + 10) as usize] ^= 0x10;
        frame[(500 * w + 522) as usize] ^= 0x10;
        assert_eq!(hashes.changed(&frame, w, h), Rows::Spans(vec![(500, 501)]));
        // Two pixels swapped within a row.
        frame.swap((600 * w + 1) as usize, (600 * w + 2) as usize);
        assert_eq!(hashes.changed(&frame, w, h).count(h), 1);
        assert_eq!(hashes.changed(&frame[..(w * (h - 1)) as usize], w, h - 1), Rows::All, "a new size is all new");
        hashes.forget();
        assert_eq!(hashes.changed(&frame, w, h), Rows::All);
    }

    #[test]
    fn persistent_hash_pool_reuses_workers_across_100_frames_without_respawning() {
        let (w, h) = (256u32, 120u32);
        let mut frame: Vec<u32> = (0..w * h).map(|i| i.wrapping_mul(17)).collect();
        let (mut single, mut pooled) = (RowHashes::default(), RowHashes::default());
        assert_eq!(single.changed_in(&frame, w, h, 1), Rows::All);
        assert_eq!(pooled.changed_in(&frame, w, h, HASH_THREADS), Rows::All);
        for f in 0..100u32 {
            let y = (f * 7) % h;
            frame[(y * w + (f % w)) as usize] ^= 0x0011_2233;
            let expected = single.changed_in(&frame, w, h, 1);
            let actual = pooled.changed_in(&frame, w, h, HASH_THREADS);
            assert_eq!(actual, expected, "frame {f} changed rows mismatch");
        }
        assert_eq!(
            pooled.pool.as_ref().map_or(0, |p| p.spawns),
            HASH_THREADS - 1,
            "100 frames must reuse the same {} worker threads instead of spawning per frame",
            HASH_THREADS - 1
        );
    }
}

/// The rows `spans` (y, height) cover, widened by `margin` and cut to `0..height`, as one band `(y0, y1)`; None for no span.
/// Android's player uploads only this band of its touch-pad overlay when only a pressed button changed (its glow and
/// shadow reach `margin` beyond the button's area).
pub fn band(spans: impl IntoIterator<Item = (i32, i32)>, margin: i32, height: i32) -> Option<(i32, i32)> {
    let (mut y0, mut y1) = (i32::MAX, i32::MIN);
    for (y, h) in spans {
        y0 = y0.min(y - margin);
        y1 = y1.max(y + h + margin);
    }
    let (y0, y1) = (y0.max(0), y1.min(height));
    (y0 < y1).then_some((y0, y1))
}

#[cfg(test)]
mod band_tests {
    /// One button, two apart, a span past either edge, none at all.
    #[test]
    fn a_band_covers_its_spans_with_their_margin_inside_the_picture() {
        assert_eq!(super::band([(100, 50)], 8, 1000), Some((92, 158)));
        assert_eq!(super::band([(100, 50), (600, 40)], 0, 1000), Some((100, 640)));
        assert_eq!(super::band([(-20, 30), (990, 40)], 4, 1000), Some((0, 1000)));
        assert_eq!(super::band([], 8, 1000), None);
        assert_eq!(super::band([(2000, 10)], 0, 1000), None);
    }
}
