//! Rewind history: the last seconds of save states, kept as small reverse deltas.
//!
//! The newest state is stored whole; every older one is stored as the difference to the state
//! after it (XOR, with runs of unchanged 8-byte words left out). Two neighbouring frames differ in
//! a few kilobytes, so a minute of a 400 KB state fits into a few megabytes, and stepping back is
//! one XOR pass over the newest state. When the history outgrows its budget the oldest delta goes.
//!
//! Only the data structure: when a state is taken is `rewind_pace`'s, who takes it and on which thread
//! the difference is worked out is `rewind_recorder`'s.

use std::collections::VecDeque;

/// What lies between two neighbouring states.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Gap {
    /// Refreshes of play from the older state to the newer one: how long the step back stands for.
    pub refreshes: u16,
    /// Checksum of the first picture after the older state (`POCKET_CORE_REWIND_CHECK`): the one that comes out when
    /// the game is taken back to it.
    pub check: Option<u64>,
}

impl Gap {
    pub fn of(refreshes: u16) -> Self {
        Gap { refreshes, check: None }
    }
}

struct Delta {
    bytes: Vec<u8>,
    gap: Gap,
}

impl Delta {
    /// Memory it holds.
    fn cost(&self) -> usize {
        self.bytes.capacity() + std::mem::size_of::<Delta>()
    }
}

/// What came of taking a state for the history (`libretro::Core::capture_rewind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Captured {
    State,
    /// The core gave none (not ready yet, no states, saves blocked).
    Refused,
    /// The core asks for more bytes than allowed: nothing was allocated.
    TooLarge(usize),
}

pub struct Rewind {
    /// The newest state, whole.
    head: Vec<u8>,
    has_head: bool,
    generation: Option<u64>,
    /// Deltas, oldest first: `deltas[i]` turns state i+1 back into state i.
    deltas: VecDeque<Delta>,
    delta_bytes: usize,
    /// What the buffer for the next state holds: the one `push_owned` gave back last.
    spare: usize,
    /// Refreshes all deltas span.
    span: usize,
    /// The gap the last `step_back` went over.
    stepped: Gap,
    budget: usize,
    max_refreshes: usize,
}

fn varint_len(mut v: usize) -> usize {
    let mut n = 1;
    while v >= 0x80 {
        v >>= 7;
        n += 1;
    }
    n
}

fn put_varint(out: &mut Vec<u8>, mut v: usize) {
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn get_varint(data: &[u8], pos: &mut usize) -> Option<usize> {
    let mut v = 0usize;
    let mut shift = 0;
    loop {
        let b = *data.get(*pos)?;
        *pos += 1;
        v |= ((b & 0x7f) as usize) << shift;
        if b & 0x80 == 0 {
            return Some(v);
        }
        shift += 7;
        if shift >= usize::BITS {
            return None;
        }
    }
}

/// The history could not go on: no memory for it, or two states that do not belong together. Release builds abort on a
/// panic, so whatever runs on rewind's own thread returns this instead and never panics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lost;

#[cfg(test)]
thread_local! {
    /// The calling thread gets that many more buffers, then no memory.
    pub(crate) static BUFFERS_LEFT: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
    /// Peak `head_cap + work_cap + delta_bytes + size_of::<Delta>() + scratch_cap` observed during `encode`.
    static PEAK_ENCODE_BYTES: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    static LAST_NON_SCRATCH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Room for `more` bytes in `v`, no more than that, or `Lost`.
pub(crate) fn reserve(v: &mut Vec<u8>, more: usize) -> Result<(), Lost> {
    #[cfg(test)]
    if let Some(left) = BUFFERS_LEFT.get() {
        BUFFERS_LEFT.set(Some(left.saturating_sub(1)));
        if left == 0 {
            return Err(Lost);
        }
    }
    v.try_reserve_exact(more).map_err(|_| Lost)
}

/// A copy that takes only the memory its bytes need.
fn exact(data: &[u8]) -> Result<Vec<u8>, Lost> {
    let mut v = Vec::new();
    reserve(&mut v, data.len())?;
    v.extend_from_slice(data);
    Ok(v)
}

/// A buffer of `capacity` is not worth keeping for a state of `len`: it comes from a much larger one.
fn oversized(capacity: usize, len: usize) -> bool {
    capacity.saturating_sub(len) > len / 8 + 4096
}

fn word(data: &[u8], i: usize) -> Option<u64> {
    data.get(i * 8..)?.first_chunk().map(|w| u64::from_ne_bytes(*w))
}

/// Words compared at once while nothing changes: a cache line.
const BLOCK: usize = 8;

fn same_block(old: &[u8], new: &[u8], i: usize) -> bool {
    let (from, to) = (i * 8, (i + BLOCK) * 8);
    let (old, new) = (old.get(from..to), new.get(from..to));
    // By reference: a copy of each block costs as much as the whole compare.
    match (old.and_then(|s| s.first_chunk::<{ BLOCK * 8 }>()), new.and_then(|s| s.first_chunk())) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// `old ^ new` as tokens: (words unchanged, words changed, the changed words XORed), repeated, then the
/// trailing bytes that don't fill a word. Both slices have the same length. None once it passes `limit` bytes or
/// `room_for` cannot free enough space for the next growth.
fn encode(
    old: &[u8],
    new: &[u8],
    limit: usize,
    mut room_for: impl FnMut(usize) -> Option<usize>,
) -> Result<Option<Vec<u8>>, Lost> {
    if old.len() != new.len() {
        return Err(Lost);
    }
    let words = old.len() / 8;
    let tail_len = old.len() - words * 8;
    let mut out = Vec::new();
    // The changed bytes from..to; there is room for them already.
    let put_changes = |out: &mut Vec<u8>, from: usize, to: usize| {
        let (a, b) = (old.get(from..to).ok_or(Lost)?, new.get(from..to).ok_or(Lost)?);
        out.extend(a.iter().zip(b).map(|(a, b)| a ^ b));
        Ok(())
    };
    let mut i = 0;
    while i < words {
        let start = i;
        // Most of a state stands still: whole blocks first, the last few words one by one.
        while i + BLOCK <= words && same_block(old, new, i) {
            i += BLOCK;
        }
        while i < words && word(old, i) == word(new, i) {
            i += 1;
        }
        let changed_from = i;
        while i < words && word(old, i) != word(new, i) {
            i += 1;
        }
        if i == words && changed_from == i {
            break; // nothing but unchanged words left; the decoder stops at the end of the state
        }
        let skip = changed_from - start;
        let run_words = i - changed_from;
        let token_len = varint_len(skip) + varint_len(run_words) + run_words * 8;
        let min_total = out.len().saturating_add(token_len).saturating_add(tail_len);
        if min_total > limit {
            return Ok(None);
        }
        if out.capacity() < out.len().saturating_add(token_len) {
            let Some(room_now) = room_for(min_total) else {
                return Ok(None);
            };
            let room = room_now.min(limit);
            let double = out.capacity().saturating_mul(2).max(256).min(room);
            let target = min_total.max(double);
            if target > room {
                return Ok(None);
            }
            let more = target - out.len();
            reserve(&mut out, more)?;
            #[cfg(test)]
            if let Some(peak) = PEAK_ENCODE_BYTES.get() {
                PEAK_ENCODE_BYTES.set(Some(peak.max(LAST_NON_SCRATCH.get().saturating_add(out.capacity()))));
            }
        }
        put_varint(&mut out, skip);
        put_varint(&mut out, run_words);
        put_changes(&mut out, changed_from * 8, i * 8)?;
    }
    if tail_len > 0 {
        let min_total = out.len().saturating_add(tail_len);
        if min_total > limit {
            return Ok(None);
        }
        if out.capacity() < min_total {
            if room_for(min_total).is_none() {
                return Ok(None);
            }
            let more = min_total - out.len();
            reserve(&mut out, more)?;
            #[cfg(test)]
            if let Some(peak) = PEAK_ENCODE_BYTES.get() {
                PEAK_ENCODE_BYTES.set(Some(peak.max(LAST_NON_SCRATCH.get().saturating_add(out.capacity()))));
            }
        }
        put_changes(&mut out, words * 8, old.len())?;
    }
    Ok(Some(out))
}

/// XORs a delta into `state`, turning the newer state into the older one.
fn apply(state: &mut [u8], delta: &[u8]) -> bool {
    apply_tokens(state, delta).is_some()
}

fn apply_tokens(state: &mut [u8], delta: &[u8]) -> Option<()> {
    let xor = |to: &mut [u8], change: &[u8]| to.iter_mut().zip(change).for_each(|(a, b)| *a ^= b);
    let words = state.len() / 8;
    // The trailing bytes sit after the tokens; a run of unchanged words at the end has no token.
    let (tokens, tail) = delta.split_at_checked(delta.len().checked_sub(state.len() % 8)?)?;
    let (mut pos, mut w) = (0usize, 0usize);
    while pos < tokens.len() {
        let (skip, run) = (get_varint(tokens, &mut pos)?, get_varint(tokens, &mut pos)?);
        let from = w.checked_add(skip)?;
        w = from.checked_add(run).filter(|end| *end <= words)?;
        let end = pos.checked_add(run * 8)?;
        xor(state.get_mut(from * 8..w * 8)?, tokens.get(pos..end)?);
        pos = end;
    }
    xor(state.get_mut(words * 8..)?, tail);
    Some(())
}

impl Rewind {
    /// Keeps at most `budget` bytes in total and `max_refreshes` of play.
    pub fn new(budget: usize, max_refreshes: usize) -> Self {
        Rewind {
            head: Vec::new(),
            has_head: false,
            generation: None,
            deltas: VecDeque::new(),
            delta_bytes: 0,
            spare: 0,
            span: 0,
            stepped: Gap::default(),
            budget,
            max_refreshes,
        }
    }

    /// Reset and option changes can invalidate a format without changing its size.
    pub(crate) fn bind(&mut self, generation: u64) {
        if self.generation.is_some_and(|old| old != generation) {
            self.clear();
        }
        self.generation = Some(generation);
    }

    /// Forgets every state. The buffer stays for the next one.
    pub fn clear(&mut self) {
        self.has_head = false;
        self.head.clear();
        self.drop_deltas();
    }

    fn drop_deltas(&mut self) {
        self.deltas.clear();
        self.delta_bytes = 0;
        self.span = 0;
    }

    /// How many states can be stepped back.
    pub fn len(&self) -> usize {
        self.deltas.len()
    }

    pub fn is_empty(&self) -> bool {
        self.deltas.is_empty()
    }

    /// Refreshes of play the history spans.
    pub fn refreshes(&self) -> usize {
        self.span
    }

    /// Memory held, used or not, the buffer the next state is written into included: it is at least as large as the
    /// newest state's.
    pub fn bytes(&self) -> usize {
        self.head.capacity() + self.spare.max(self.head.capacity()) + self.delta_bytes
    }

    /// Memory actually owned by this history (`head` and stored deltas), without estimating a caller-held spare buffer.
    pub(crate) fn held(&self) -> usize {
        self.head.capacity() + self.delta_bytes
    }

    /// The largest state the budget has room for beside what is kept, while the buffer for it is not allocated yet.
    pub fn room(&self) -> usize {
        if self.deltas.is_empty() {
            return usize::MAX;
        }
        self.budget.saturating_sub(self.head.capacity() + self.delta_bytes)
    }

    /// Adds a state, `gap` after the one before it. The buffer moves in, nothing is copied; the one it replaces comes
    /// back with old bytes in it. Buffers much larger than the state are not kept. `Lost`: the history is empty.
    pub fn push_owned(&mut self, state: Vec<u8>, gap: Gap) -> Result<Vec<u8>, Lost> {
        let got = self.add(state, gap);
        if got.is_err() {
            self.clear();
            (self.head, self.spare) = (Vec::new(), 0);
        }
        got
    }

    fn add(&mut self, mut state: Vec<u8>, gap: Gap) -> Result<Vec<u8>, Lost> {
        if state.is_empty() {
            return Ok(state);
        }
        let goes_on = self.has_head && self.head.len() == state.len();
        if !goes_on {
            // First state, or a core whose state size changed: start over.
            self.clear();
            if oversized(self.head.capacity(), state.len()) {
                self.head = Vec::new();
            }
        }
        if oversized(state.capacity(), state.len()) {
            state = exact(&state)?;
        }
        if goes_on {
            let fixed = self.head.capacity().saturating_add(state.capacity()).saturating_add(std::mem::size_of::<Delta>());
            if let Some(limit) = self.budget.checked_sub(fixed) {
                let (deltas, delta_bytes, span, budget) = (&mut self.deltas, &mut self.delta_bytes, &mut self.span, self.budget);
                let mut room_for = |need: usize| -> Option<usize> {
                    while fixed.saturating_add(*delta_bytes).saturating_add(need) > budget {
                        let oldest = deltas.pop_front()?;
                        *delta_bytes = delta_bytes.saturating_sub(oldest.cost());
                        *span = span.saturating_sub(oldest.gap.refreshes as usize);
                    }
                    #[cfg(test)]
                    LAST_NON_SCRATCH.set(fixed.saturating_add(*delta_bytes));
                    Some(budget.saturating_sub(fixed.saturating_add(*delta_bytes)))
                };
                match encode(&self.head, &state, limit, &mut room_for)? {
                    Some(mut bytes) => {
                        if bytes.capacity() > bytes.len() {
                            bytes.shrink_to_fit();
                        }
                        if room_for(bytes.capacity()).is_some() {
                            self.deltas.try_reserve(1).map_err(|_| Lost)?;
                            let delta = Delta { bytes, gap };
                            self.delta_bytes += delta.cost();
                            self.span += gap.refreshes as usize;
                            self.deltas.push_back(delta);
                        } else {
                            self.drop_deltas();
                        }
                    }
                    // More than the whole budget: no older state could stay either.
                    None => self.drop_deltas(),
                }
            } else {
                self.drop_deltas();
            }
        }
        let mut old = std::mem::replace(&mut self.head, state);
        self.has_head = true;
        if oversized(old.capacity(), self.head.len()) {
            old = Vec::new();
        }
        self.spare = old.capacity();
        while self.span > self.max_refreshes || self.bytes() > self.budget {
            let Some(oldest) = self.deltas.pop_front() else { break };
            self.took_out(&oldest);
        }
        Ok(old)
    }

    /// `delta` is no longer in `deltas`.
    fn took_out(&mut self, delta: &Delta) {
        self.delta_bytes = self.delta_bytes.saturating_sub(delta.cost());
        self.span = self.span.saturating_sub(delta.gap.refreshes as usize);
    }

    /// `push_owned` for tests that keep their states: one refresh after the state before.
    #[cfg(test)]
    pub fn push(&mut self, state: &[u8]) {
        self.push_owned(state.to_vec(), Gap::of(1)).unwrap();
    }

    /// Goes back one state and returns it, or None when the history is used up. `stepped` tells how far that was.
    pub fn step_back(&mut self) -> Option<&[u8]> {
        let delta = self.deltas.pop_back()?;
        self.took_out(&delta);
        if !apply(&mut self.head, &delta.bytes) {
            self.clear();
            return None;
        }
        self.stepped = delta.gap;
        Some(&self.head)
    }

    /// The gap the last `step_back` went over.
    pub fn stepped(&self) -> Gap {
        self.stepped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake emulator state: some bytes change every frame, most stay.
    fn state(frame: usize, len: usize) -> Vec<u8> {
        let mut s: Vec<u8> = (0..len).map(|i| (i * 31 % 251) as u8).collect();
        for k in 0..40 {
            let at = (frame * 977 + k * 4093) % len;
            s[at] = s[at].wrapping_add(frame as u8).wrapping_add(1);
        }
        s
    }

    #[test]
    fn steps_back_through_every_state_exactly() {
        for len in [1000usize, 1003, 8, 7, 65_536 + 5] {
            let mut r = Rewind::new(usize::MAX, usize::MAX);
            let states: Vec<_> = (0..50).map(|f| state(f, len)).collect();
            for s in &states {
                r.push(s);
            }
            assert_eq!(r.len(), 49);
            for f in (0..49).rev() {
                assert_eq!(r.step_back().unwrap(), &states[f][..], "len {len} frame {f}");
            }
            assert!(r.step_back().is_none() && r.is_empty());
        }
    }

    #[test]
    fn identical_and_fully_different_states_roundtrip() {
        let mut r = Rewind::new(usize::MAX, usize::MAX);
        let a = vec![7u8; 4096];
        let b: Vec<u8> = (0..4096).map(|i| !(i as u8)).collect();
        r.push(&a);
        r.push(&a);
        r.push(&b);
        r.push(&b);
        assert_eq!(r.step_back().unwrap(), &b[..]);
        assert_eq!(r.step_back().unwrap(), &a[..]);
        assert_eq!(r.step_back().unwrap(), &a[..]);
        assert!(r.step_back().is_none());
    }

    #[test]
    fn deltas_are_small_and_the_budget_drops_the_oldest() {
        let len = 400_000;
        let mut r = Rewind::new(1_000_000, usize::MAX);
        for f in 0..2000 {
            r.push(&state(f, len));
        }
        assert!(r.bytes() <= 1_000_000, "{}", r.bytes());
        assert!(r.len() > 100, "400 KB states at ~1 KB per frame: {} frames in 1 MB", r.len());
        // What is left is still exact, newest first.
        let n = r.len();
        assert_eq!(r.step_back().unwrap(), &state(1998, len)[..]);
        assert_eq!(r.len(), n - 1);
    }

    /// `cargo test --release --lib rewind_speed -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn rewind_speed() {
        for len in [130_000usize, 400_000, 1_000_000] {
            let mut r = Rewind::new(48 << 20, 3600);
            let states: Vec<_> = (0..120).map(|f| state(f, len)).collect();
            let t = std::time::Instant::now();
            for round in 0..10 {
                for s in &states {
                    r.push(s);
                    let _ = round;
                }
            }
            let per = t.elapsed().as_secs_f64() * 1000.0 / 1200.0;
            let t = std::time::Instant::now();
            let mut n = 0;
            while r.step_back().is_some() {
                n += 1;
            }
            println!("{len} bytes: push {per:.3} ms, step back {:.3} ms, {n} frames kept", t.elapsed().as_secs_f64() * 1000.0 / n.max(1) as f64);
        }
    }

    #[test]
    fn frame_limit_keeps_the_newest() {
        let mut r = Rewind::new(usize::MAX, 10);
        for f in 0..100 {
            r.push(&state(f, 512));
        }
        assert_eq!(r.len(), 10);
        let mut last = Vec::new();
        while let Some(s) = r.step_back() {
            last = s.to_vec();
        }
        assert_eq!(last, state(89, 512));
    }

    #[test]
    fn a_changed_state_size_starts_a_new_history() {
        let mut r = Rewind::new(usize::MAX, usize::MAX);
        r.push(&[1u8; 64]);
        r.push(&[2u8; 64]);
        assert_eq!(r.len(), 1);
        r.push(&[3u8; 80]);
        assert_eq!(r.len(), 0);
        r.push(&[4u8; 80]);
        assert_eq!(r.step_back().unwrap(), &[3u8; 80][..]);
        r.clear();
        assert!(r.step_back().is_none());
        assert_eq!(r.bytes(), 160, "both buffers stay for the next state, and count");
    }

    #[test]
    fn corrupt_deltas_end_the_history_instead_of_panicking() {
        let mut s = vec![0u8; 64];
        assert!(!apply(&mut s, &[0x01, 0xff, 0xff]));
        assert!(!apply(&mut s, &[0x00, 0x09]));
        assert!(!apply(&mut s, &[0x80]));
        assert!(!apply(&mut s, &[0x00, 0x01, 1, 2]), "a run needs its 8 bytes");
        let mut far = Vec::new();
        put_varint(&mut far, usize::MAX);
        assert!(!apply(&mut s, &[&far[..], &[1]].concat()), "a run past the end of everything");
        assert!(!apply(&mut s, &[&[0][..], &far].concat()));
        let mut odd = vec![0u8; 9];
        assert!(!apply(&mut odd, &[]), "the trailing byte is missing");
    }

    /// The format's definition, word by word: what `encode` has to produce whatever it skips on the way.
    fn encode_plainly(old: &[u8], new: &[u8]) -> Vec<u8> {
        let words = old.len() / 8;
        let same = |i: usize| old[i * 8..i * 8 + 8] == new[i * 8..i * 8 + 8];
        let (mut out, mut i) = (Vec::new(), 0);
        while i < words {
            let skip = (i..words).take_while(|&w| same(w)).count();
            let run = (i + skip..words).take_while(|&w| !same(w)).count();
            if run == 0 {
                break;
            }
            put_varint(&mut out, skip);
            put_varint(&mut out, run);
            out.extend((i + skip..i + skip + run).flat_map(|w| (0..8).map(move |k| w * 8 + k)).map(|k| old[k] ^ new[k]));
            i += skip + run;
        }
        out.extend((words * 8..old.len()).map(|k| old[k] ^ new[k]));
        out
    }

    #[test]
    fn block_compare_writes_the_same_bytes_as_word_by_word() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut random = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for len in (0..200usize).chain([1000, 1003, 4096, 65_536 + 5]) {
            for density in [0u64, 1, 3, 40, 400] {
                let old: Vec<u8> = (0..len).map(|_| random() as u8).collect();
                let mut new = old.clone();
                for _ in 0..(len as u64 * density / 400).max(density.min(1)) {
                    if len > 0 {
                        // Single bytes and runs, so a change starts and ends anywhere in a block.
                        let (at, run) = (random() as usize % len, 1 + random() as usize % 90);
                        new[at..(at + run).min(len)].iter_mut().for_each(|b| *b ^= random() as u8);
                    }
                }
                let got = encode(&old, &new, usize::MAX, |_| Some(usize::MAX)).unwrap().unwrap();
                assert_eq!(got, encode_plainly(&old, &new), "len {len} density {density}");
                let mut back = new;
                assert!(apply(&mut back, &got) && back == old, "len {len} density {density}");
            }
        }
    }

    #[test]
    fn the_buffer_moves_in_and_the_old_one_comes_back() {
        let mut r = Rewind::new(usize::MAX, usize::MAX);
        let (a, b) = (vec![1u8; 4096], vec![2u8; 4096]);
        let (at_a, at_b) = (a.as_ptr(), b.as_ptr());
        assert!(r.push_owned(a, Gap::of(1)).unwrap().is_empty(), "there was no state before the first");
        let back = r.push_owned(b, Gap::of(1)).unwrap();
        assert_eq!(back.as_ptr(), at_a, "the first state's own buffer");
        assert_eq!(r.head.as_ptr(), at_b, "the second state was not copied");
        assert_eq!(r.step_back().unwrap(), &[1u8; 4096][..]);
    }

    #[test]
    fn the_budget_covers_the_working_buffer_too() {
        let (len, budget) = (100_000, 260_000);
        let mut r = Rewind::new(budget, usize::MAX);
        for f in 0..400 {
            r.push(&state(f, len));
            assert!(2 * len + r.delta_bytes <= budget, "frame {f}: {} bytes of deltas", r.delta_bytes);
        }
        assert!(r.len() > 50, "{} steps", r.len());
        // Two states that share nothing: their delta alone passes the budget, so the history starts at the new one.
        let other: Vec<u8> = state(399, len).iter().map(|b| !b).collect();
        r.push(&other);
        assert!(r.is_empty() && r.bytes() <= budget);
        r.push(&other);
        assert_eq!(r.step_back().unwrap(), &other[..], "and goes on from there");
    }

    /// All the memory behind the history and the buffer that came back, whatever `bytes` says.
    fn held(r: &Rewind, free: &Vec<u8>) -> usize {
        r.head.capacity() + free.capacity() + r.deltas.iter().map(|d| d.bytes.capacity()).sum::<usize>()
    }

    #[test]
    fn a_state_that_shrinks_gives_the_memory_of_the_large_one_back() {
        let budget = crate::play_speed::REWIND_BYTES;
        let (large, small) = (20usize << 20, 1usize << 20);
        let mut r = Rewind::new(budget, usize::MAX);
        let mut free: Vec<u8> = Vec::new();
        // As the players do it: the state goes into the buffer that came back. A tenth of it changes each time.
        let mut push = |r: &mut Rewind, free: &mut Vec<u8>, n: usize, len: usize| {
            let mut state = std::mem::take(free);
            state.clear();
            state.resize(len, 7);
            state[..len / 10].fill(n as u8);
            *free = r.push_owned(state, Gap::of(1)).unwrap();
            assert!(held(r, free) <= r.bytes() && r.bytes() <= budget, "state {n}: {} held, {} counted", held(r, free), r.bytes());
        };
        for n in 0..4 {
            push(&mut r, &mut free, n, large);
        }
        assert!(r.len() > 1 && held(&r, &free) > 2 * large);
        push(&mut r, &mut free, 4, small);
        assert!(held(&r, &free) <= 2 * (small + small / 8 + 4096), "{} bytes for a state of {small}", held(&r, &free));
        for n in 5..600 {
            push(&mut r, &mut free, n, small);
        }
        assert!(r.len() > 300 && r.bytes() > budget - small, "the budget is used: {} states", r.len());
        assert!(r.room() >= small && r.room() < large, "a large state needs the room of the small ones");
    }

    #[test]
    fn without_memory_the_history_ends_empty_and_nothing_panics() {
        let mut ended = 0;
        for buffers in 0.. {
            let mut r = Rewind::new(usize::MAX, usize::MAX);
            r.push(&state(0, 40_003));
            r.push(&state(1, 40_003));
            BUFFERS_LEFT.set(Some(buffers));
            // A buffer far too large, so that the state has to move as well.
            let mut next = Vec::with_capacity(1 << 20);
            next.extend(state(2, 40_003));
            let got = r.push_owned(next, Gap::of(1));
            BUFFERS_LEFT.set(None);
            if got.is_ok() {
                assert_eq!(r.step_back().unwrap(), &state(1, 40_003)[..]);
                break;
            }
            ended += 1;
            assert_eq!((got, r.len(), r.bytes()), (Err(Lost), 0, 0), "{buffers} buffers");
            assert!(r.step_back().is_none());
        }
        assert!(ended >= 3, "the state, the difference and its final size each ask for memory: {ended}");
        assert_eq!(encode(&[0; 16], &[0; 8], usize::MAX, |_| Some(usize::MAX)), Err(Lost));
    }

    #[test]
    fn peak_encode_memory_never_exceeds_budget_for_disjoint_15_mib_states() {
        let len = 15usize << 20;
        let budget = crate::play_speed::REWIND_BYTES;
        let mut r = Rewind::new(budget, usize::MAX);
        let a = vec![0x55u8; len];
        let b = vec![0xaau8; len];
        let mut c = vec![0x33u8; len];
        // Also scatter unchanged words so `encode` grows incrementally and shrinks in place.
        for i in (0..len).step_by(64) {
            c[i..i + 8].copy_from_slice(&b[i..i + 8]);
        }
        PEAK_ENCODE_BYTES.set(Some(0));
        r.push_owned(a.clone(), Gap::of(1)).unwrap();
        r.push_owned(b.clone(), Gap::of(1)).unwrap();
        let peak_ab = PEAK_ENCODE_BYTES.get().unwrap();
        assert!(peak_ab <= budget, "A->B peak {peak_ab} exceeded budget {budget}");
        assert_eq!(r.len(), 1);
        // Push C while B's ~15 MiB delta is already stored: old delta must be evicted before scratch grows.
        PEAK_ENCODE_BYTES.set(Some(0));
        r.push_owned(c, Gap::of(1)).unwrap();
        let peak_bc = PEAK_ENCODE_BYTES.get().unwrap();
        assert!(peak_bc <= budget, "B->C peak {peak_bc} exceeded budget {budget}");
        assert_eq!(r.step_back().unwrap(), &b[..]);
        assert!(r.bytes() <= budget);
        // Tighter budget (40 MiB): two disjoint 15 MiB states stop encoding early without exceeding 40 MiB.
        let tight = 40usize << 20;
        let mut r = Rewind::new(tight, usize::MAX);
        PEAK_ENCODE_BYTES.set(Some(0));
        r.push_owned(a, Gap::of(1)).unwrap();
        r.push_owned(b, Gap::of(1)).unwrap();
        let peak_tight = PEAK_ENCODE_BYTES.get().unwrap();
        PEAK_ENCODE_BYTES.set(None);
        assert!(peak_tight <= tight, "tight peak {peak_tight} exceeded budget {tight}");
        assert!(r.is_empty() && r.bytes() <= tight);
    }

    #[test]
    fn a_minute_is_counted_in_refreshes_not_in_states() {
        let mut r = Rewind::new(usize::MAX, 3600);
        for f in 0..3000 {
            r.push_owned(state(f, 256), Gap::of(3)).unwrap();
        }
        assert_eq!((r.len(), r.refreshes()), (1200, 3600), "every third refresh: 1200 states are a minute");
        // A long stretch without a state passes the minute by itself: nothing before it is worth going back to.
        r.push_owned(state(9000, 256), Gap::of(4000)).unwrap();
        assert!(r.is_empty());
    }

    #[test]
    fn a_step_tells_how_far_it_went_and_which_picture_follows() {
        let mut r = Rewind::new(usize::MAX, usize::MAX);
        r.push_owned(state(0, 256), Gap::default()).unwrap();
        r.push_owned(state(1, 256), Gap { refreshes: 3, check: Some(11) }).unwrap();
        r.push_owned(state(2, 256), Gap { refreshes: 90, check: Some(22) }).unwrap();
        assert_eq!(r.step_back().unwrap(), &state(1, 256)[..]);
        assert_eq!(r.stepped(), Gap { refreshes: 90, check: Some(22) });
        assert_eq!(r.step_back().unwrap(), &state(0, 256)[..]);
        assert_eq!(r.stepped(), Gap { refreshes: 3, check: Some(11) });
        assert_eq!(r.refreshes(), 0);
    }
}
