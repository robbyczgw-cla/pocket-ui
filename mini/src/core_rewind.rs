//! Memory-capped micro-rewind ring buffer (XOR delta + 32-bit word RLE, zero external crates)
//! and atomic auto-resume slot storage for 128 MB Cortex-A7 handhelds.
//!
//! All rewind buffers (`head`, `scratch`, `ring`, `entries`) are allocated once when the core's
//! state size is first seen, strictly bounded by `max_bytes` (default 3 MiB, hard cap 4 MiB).
//! Steady-state `push` and `pop` perform zero heap allocations. Cores with states larger than
//! `MAX_RAW_STATE_BYTES` (512 KiB, e.g. PS1) or 0 bytes disable rewind automatically and hold
//! 0 bytes of RAM.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

/// Default RAM budget for rewind history (3 MiB).
pub const DEFAULT_MAX_BYTES: usize = 3 * 1024 * 1024;

/// Absolute hard RAM ceiling allowed for rewind on 128 MB handhelds (4 MiB).
pub const HARD_CAP_BYTES: usize = 4 * 1024 * 1024;

/// Raw save-state size threshold above which rewind disables itself automatically (512 KiB).
pub const MAX_RAW_STATE_BYTES: usize = 512 * 1024;

/// Default capture cadence in frames (every 10 frames = 6 snapshots/sec at 60 FPS).
pub const DEFAULT_FRAME_INTERVAL: u32 = 10;

/// Minimum byte ring size required to enable rewind.
const MIN_RING_BYTES: usize = 64;

/// Safety margin for worst-case XOR+RLE expansion:
/// Proof for `state_len <= 512 KiB` (`words <= 131_072`, `varint_len <= 3`):
/// - Token 0 may have `skip == 0` with overhead `1 + varint_len(run) <= 4` bytes.
/// - Every subsequent token has `skip >= 1` (`4*skip >= 4` bytes saved) and header
///   `varint_len(skip) + varint_len(run) <= 4` when `skip < 128` (or `<= 6` vs `>= 512` saved),
///   so overhead is `<= 0` bytes.
/// - Trailing `0..3` bytes copy 1:1.
/// Thus `encoded_len <= state_len + 4` for every possible byte pattern; `+ 8` gives extra margin.
const WORST_CASE_OVERHEAD: usize = 8;

#[inline]
fn put_varint(out: &mut Vec<u8>, mut v: usize) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

#[inline]
fn get_varint(data: &[u8], pos: &mut usize) -> Option<usize> {
    let mut v = 0usize;
    let mut shift = 0u32;
    loop {
        let b = *data.get(*pos)?;
        *pos += 1;
        v |= ((b & 0x7f) as usize) << shift;
        if b & 0x80 == 0 {
            return Some(v);
        }
        shift += 7;
        if shift > 28 {
            return None;
        }
    }
}

#[inline(always)]
fn read_u32(slice: &[u8], off: usize) -> u32 {
    u32::from_ne_bytes([slice[off], slice[off + 1], slice[off + 2], slice[off + 3]])
}

#[inline(always)]
fn read_u64(slice: &[u8], off: usize) -> u64 {
    u64::from_ne_bytes([
        slice[off],
        slice[off + 1],
        slice[off + 2],
        slice[off + 3],
        slice[off + 4],
        slice[off + 5],
        slice[off + 6],
        slice[off + 7],
    ])
}

/// Encodes `head ^ new` into `out` using 32-bit word XOR+RLE and updates `head` to match `new`
/// in a single pass (only writing changed words to `head` to minimize memory bandwidth on ARMv7).
///
/// Format: repeated `(varint(skip_words), varint(run_words), run_words * 4 XOR bytes)`, followed
/// by `len % 4` XORed trailing bytes. Trailing unchanged words are omitted.
pub(crate) fn encode_xor_rle_and_update(head: &mut [u8], new: &[u8], out: &mut Vec<u8>) {
    debug_assert_eq!(head.len(), new.len());
    out.clear();

    let len = head.len();
    let words = len / 4;
    let mut i = 0usize;

    while i < words {
        let start = i;
        // Fast inline 16-byte (2 x u64) stride scan with zero memcmp calls.
        while i + 4 <= words {
            let off = i * 4;
            let d0 = read_u64(head, off) ^ read_u64(new, off);
            let d1 = read_u64(head, off + 8) ^ read_u64(new, off + 8);
            if (d0 | d1) != 0 {
                break;
            }
            i += 4;
        }
        while i < words {
            let off = i * 4;
            if read_u32(head, off) != read_u32(new, off) {
                break;
            }
            i += 1;
        }
        let changed_from = i;
        while i < words {
            let off = i * 4;
            if read_u32(head, off) == read_u32(new, off) {
                break;
            }
            i += 1;
        }
        if i == changed_from {
            break;
        }
        put_varint(out, changed_from - start);
        put_varint(out, i - changed_from);
        for w in changed_from..i {
            let off = w * 4;
            let a = read_u32(head, off);
            let b = read_u32(new, off);
            out.extend_from_slice(&(a ^ b).to_ne_bytes());
            head[off..off + 4].copy_from_slice(&b.to_ne_bytes());
        }
    }

    for k in words * 4..len {
        out.push(head[k] ^ new[k]);
        head[k] = new[k];
    }
}

/// Applies an encoded XOR+RLE delta in-place to `state`, turning the newer state into the older one.
/// Returns `false` if the delta is truncated or out of bounds.
pub(crate) fn apply_xor_rle(state: &mut [u8], delta: &[u8]) -> bool {
    let words = state.len() / 4;
    let tail = state.len() % 4;
    if delta.len() < tail {
        return false;
    }
    let (tokens, tail_bytes) = delta.split_at(delta.len() - tail);
    let mut pos = 0usize;
    let mut w = 0usize;

    while pos < tokens.len() {
        let (Some(skip), Some(run)) = (get_varint(tokens, &mut pos), get_varint(tokens, &mut pos))
        else {
            return false;
        };
        w = match w.checked_add(skip) {
            Some(v) => v,
            None => return false,
        };
        let end_w = match w.checked_add(run) {
            Some(v) if v <= words => v,
            _ => return false,
        };
        let byte_len = match run.checked_mul(4) {
            Some(v) if pos.checked_add(v).is_some_and(|e| e <= tokens.len()) => v,
            _ => return false,
        };
        let mut t = pos;
        for idx in w..end_w {
            let off = idx * 4;
            let cur = u32::from_ne_bytes([
                state[off],
                state[off + 1],
                state[off + 2],
                state[off + 3],
            ]);
            let xor = u32::from_ne_bytes([
                tokens[t],
                tokens[t + 1],
                tokens[t + 2],
                tokens[t + 3],
            ]);
            state[off..off + 4].copy_from_slice(&(cur ^ xor).to_ne_bytes());
            t += 4;
        }
        pos += byte_len;
        w = end_w;
    }

    for (k, &b) in tail_bytes.iter().enumerate() {
        state[words * 4 + k] ^= b;
    }
    true
}

#[derive(Clone, Copy, Debug, Default)]
struct DeltaEntry {
    start: u32,
    len: u32,
}

/// Fixed-budget, zero-allocation steady-state rewind ring buffer for 128 MB handhelds.
pub struct MicroRewind {
    max_bytes: usize,
    frame_interval: u32,
    frame_counter: u32,
    enabled: bool,
    state_size: usize,
    head: Vec<u8>,
    has_head: bool,
    scratch: Vec<u8>,
    ring: Vec<u8>,
    ring_read: usize,
    ring_write: usize,
    ring_used: usize,
    entries: Vec<DeltaEntry>,
    ent_head: usize,
    ent_len: usize,
}

impl Default for MicroRewind {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_BYTES, DEFAULT_FRAME_INTERVAL)
    }
}

impl MicroRewind {
    /// Creates a new rewind buffer with budget `max_bytes` (clamped to `HARD_CAP_BYTES`) and
    /// capture cadence `frame_interval`. Allocates 0 bytes until configured or first valid `push`.
    pub fn new(max_bytes: usize, frame_interval: u32) -> Self {
        Self {
            max_bytes: max_bytes.min(HARD_CAP_BYTES),
            frame_interval,
            frame_counter: 0,
            enabled: false,
            state_size: 0,
            head: Vec::new(),
            has_head: false,
            scratch: Vec::new(),
            ring: Vec::new(),
            ring_read: 0,
            ring_write: 0,
            ring_used: 0,
            entries: Vec::new(),
            ent_head: 0,
            ent_len: 0,
        }
    }

    /// Creates a new rewind buffer with custom RAM budget and default 10-frame cadence.
    pub fn with_budget(max_bytes: usize) -> Self {
        Self::new(max_bytes, DEFAULT_FRAME_INTERVAL)
    }

    /// Configured RAM ceiling in bytes.
    pub fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    /// Configured capture interval in frames.
    pub fn frame_interval(&self) -> u32 {
        self.frame_interval
    }

    /// True when rewind is active for the current core's state size.
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Number of prior states reachable via `pop()`.
    pub fn depth(&self) -> usize {
        self.ent_len
    }

    /// Expected raw state size in bytes (0 when disabled or uninitialized).
    pub fn state_size(&self) -> usize {
        self.state_size
    }

    /// Latest captured state, if any.
    pub fn head(&self) -> Option<&[u8]> {
        self.has_head.then_some(self.head.as_slice())
    }

    /// Total heap memory currently held by all internal buffers (always `<= max_bytes`,
    /// and strictly `0` when disabled or cleared).
    pub fn ram_bytes(&self) -> usize {
        self.head.capacity()
            + self.scratch.capacity()
            + self.ring.capacity()
            + self.entries.capacity() * std::mem::size_of::<DeltaEntry>()
    }

    /// Compressed delta bytes currently occupied inside the circular ring.
    pub fn compressed_bytes(&self) -> usize {
        self.ring_used
    }

    /// Frame ticker for the emulation loop: returns `true` every `frame_interval` frames when
    /// rewind is enabled (or not yet disabled after startup with `state_size == 0` check).
    pub fn tick_should_capture(&mut self) -> bool {
        if !self.enabled || self.frame_interval == 0 {
            return false;
        }
        let capture = self.frame_counter == 0;
        self.frame_counter += 1;
        if self.frame_counter >= self.frame_interval {
            self.frame_counter = 0;
        }
        capture
    }

    /// Configures buffers for a core whose `retro_serialize_size()` is `raw_state_size`.
    /// Automatically disables rewind (0 bytes RAM) when `raw_state_size == 0`,
    /// `raw_state_size > MAX_RAW_STATE_BYTES`, or the budget cannot hold `head + scratch + ring`.
    pub fn configure(&mut self, raw_state_size: usize) -> bool {
        if raw_state_size == 0 || raw_state_size > MAX_RAW_STATE_BYTES {
            self.disable();
            return false;
        }
        if self.enabled && self.state_size == raw_state_size {
            return true;
        }

        self.disable();

        let scratch_cap = match raw_state_size.checked_add(WORST_CASE_OVERHEAD) {
            Some(v) => v,
            None => return false,
        };
        let fixed = match raw_state_size.checked_add(scratch_cap) {
            Some(v) => v,
            None => return false,
        };
        let entry_sz = std::mem::size_of::<DeltaEntry>();
        if fixed.saturating_add(entry_sz).saturating_add(MIN_RING_BYTES) > self.max_bytes {
            return false;
        }

        let remaining = self.max_bytes - fixed;
        let max_by_budget = (remaining / 8) / entry_sz;
        let max_entries = (remaining / 256).clamp(16, 4096).min(max_by_budget).max(1);

        let head = vec![0u8; raw_state_size];
        let scratch = Vec::with_capacity(scratch_cap);
        let entries = vec![DeltaEntry::default(); max_entries];
        let used_so_far = head.capacity() + scratch.capacity() + entries.capacity() * entry_sz;
        if used_so_far + MIN_RING_BYTES > self.max_bytes {
            return false;
        }
        let ring_cap = self.max_bytes - used_so_far;
        let mut ring = Vec::with_capacity(ring_cap);
        if used_so_far + ring.capacity() > self.max_bytes {
            // Defensive guard in case allocator over-allocated.
            let allowed = self.max_bytes.saturating_sub(used_so_far);
            if allowed < MIN_RING_BYTES {
                return false;
            }
            ring = Vec::with_capacity(allowed);
            if used_so_far + ring.capacity() > self.max_bytes {
                return false;
            }
        }
        ring.resize(ring_cap.min(ring.capacity()), 0);

        self.head = head;
        self.scratch = scratch;
        self.entries = entries;
        self.ring = ring;
        self.state_size = raw_state_size;
        self.enabled = true;
        self.has_head = false;
        self.ring_read = 0;
        self.ring_write = 0;
        self.ring_used = 0;
        self.ent_head = 0;
        self.ent_len = 0;
        self.frame_counter = 0;
        debug_assert!(self.ram_bytes() <= self.max_bytes);
        true
    }

    fn disable(&mut self) {
        self.enabled = false;
        self.state_size = 0;
        self.has_head = false;
        self.head = Vec::new();
        self.scratch = Vec::new();
        self.ring = Vec::new();
        self.entries = Vec::new();
        self.ring_read = 0;
        self.ring_write = 0;
        self.ring_used = 0;
        self.ent_head = 0;
        self.ent_len = 0;
        self.frame_counter = 0;
    }

    /// Clears all stored rewind history and releases buffer memory (`ram_bytes() == 0`).
    pub fn clear(&mut self) {
        self.disable();
    }

    /// Drops history while keeping pre-allocated buffers ready for the same `state_size`.
    pub fn reset_history(&mut self) {
        self.has_head = false;
        self.ring_read = 0;
        self.ring_write = 0;
        self.ring_used = 0;
        self.ent_head = 0;
        self.ent_len = 0;
        self.frame_counter = 0;
    }

    /// Records a raw save-state snapshot.
    ///
    /// - If `raw_state` is empty or exceeds `MAX_RAW_STATE_BYTES` (or cannot fit in `max_bytes`),
    ///   disables rewind cleanly with 0 bytes held and returns `false`.
    /// - If `raw_state.len()` changed since the previous push, resets buffers safely for the new size.
    /// - In steady state (`raw_state.len() == state_size`), performs zero heap allocations and evicts
    ///   the oldest deltas as needed without ever exceeding `max_bytes`.
    pub fn push(&mut self, raw_state: &[u8]) -> bool {
        let len = raw_state.len();
        if len == 0 || len > MAX_RAW_STATE_BYTES {
            self.disable();
            return false;
        }
        if !self.enabled || self.state_size != len {
            if !self.configure(len) {
                return false;
            }
        }
        if !self.has_head {
            self.head.copy_from_slice(raw_state);
            self.has_head = true;
            return true;
        }

        encode_xor_rle_and_update(&mut self.head, raw_state, &mut self.scratch);
        let delta_len = self.scratch.len();
        let ring_cap = self.ring.len();
        let entries_cap = self.entries.len();

        if delta_len > ring_cap {
            // Single delta larger than entire ring: drop history, keep updated head.
            self.ring_read = 0;
            self.ring_write = 0;
            self.ring_used = 0;
            self.ent_head = 0;
            self.ent_len = 0;
            return true;
        }

        while self.ent_len > 0
            && (self.ent_len >= entries_cap || self.ring_used + delta_len > ring_cap)
        {
            let oldest = self.entries[self.ent_head];
            self.ent_head = (self.ent_head + 1) % entries_cap;
            self.ent_len -= 1;
            let olen = oldest.len as usize;
            self.ring_used -= olen;
            self.ring_read = (self.ring_read + olen) % ring_cap;
        }

        let start = self.ring_write;
        let first = delta_len.min(ring_cap - start);
        self.ring[start..start + first].copy_from_slice(&self.scratch[..first]);
        if first < delta_len {
            self.ring[..delta_len - first].copy_from_slice(&self.scratch[first..delta_len]);
        }
        self.ring_write = (start + delta_len) % ring_cap;
        self.ring_used += delta_len;

        let slot = (self.ent_head + self.ent_len) % entries_cap;
        self.entries[slot] = DeltaEntry {
            start: start as u32,
            len: delta_len as u32,
        };
        self.ent_len += 1;
        true
    }

    /// Reconstructs the previous snapshot byte-identically into `out_buf` via reverse XOR.
    /// Returns `false` if rewind is disabled, empty, or `out_buf.len() != state_size`.
    pub fn pop(&mut self, out_buf: &mut [u8]) -> bool {
        if !self.enabled || !self.has_head || self.ent_len == 0 || out_buf.len() != self.state_size
        {
            return false;
        }

        let entries_cap = self.entries.len();
        let ring_cap = self.ring.len();
        self.ent_len -= 1;
        let slot = (self.ent_head + self.ent_len) % entries_cap;
        let entry = self.entries[slot];
        let start = entry.start as usize;
        let len = entry.len as usize;
        self.ring_write = start;
        self.ring_used -= len;

        let ok = if start + len <= ring_cap {
            apply_xor_rle(&mut self.head, &self.ring[start..start + len])
        } else {
            let first = ring_cap - start;
            self.scratch.clear();
            self.scratch.extend_from_slice(&self.ring[start..ring_cap]);
            self.scratch.extend_from_slice(&self.ring[..len - first]);
            apply_xor_rle(&mut self.head, &self.scratch[..len])
        };

        if !ok {
            self.reset_history();
            return false;
        }

        out_buf.copy_from_slice(&self.head);
        true
    }
}

pub fn crc32(bytes: &[u8]) -> u32 {
    crc32fast::hash(bytes)
}

pub fn digest(path: &Path) -> std::io::Result<(u64, u32)> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut buf = [0; 8192];
    let mut crc = crc32fast::Hasher::new();
    let mut size = 0;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok((size, crc.finalize()));
        }
        size += n as u64;
        crc.update(&buf[..n]);
    }
}

/// The largest auto-resume state accepted (the player's state budget, `core::host::MAX_STATE_BYTES`).
pub const MAX_AUTO_STATE_BYTES: usize = 8 << 20;
/// The largest `cards.json` read.
pub const MAX_AUTO_META_BYTES: u64 = 64 << 10;
/// The largest `scene-<n>.rgb565` written or listed.
pub const MAX_AUTO_SHOT_BYTES: usize = 128 * 96 * 2;
/// `cards.json`'s layout; an older one is never loaded.
pub const AUTO_SCHEMA: u32 = 5;

/// Writes `bytes` atomically: an exclusive temporary file beside it, synced, renamed, the folder synced
/// (`core::saves::write_atomic`).
fn write_atomic_bytes(path: &Path, bytes: &[u8]) -> Result<(), String> {
    crate::core::saves::write_atomic(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}

/// Which game on which core build a resume point belongs to: everything must match before its bytes are even read.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AutoIdentity {
    pub rom_path: PathBuf,
    /// The game file's size and SHA-256 ([`rom_fingerprint`]).
    pub rom_size: u64,
    pub rom_fingerprint: String,
    pub core_sha256: String,
    /// The core file's normalized name (`core_registry::normalize_core_name`).
    pub core_name: String,
    /// The core file's size and modification time (nanoseconds): another build under the same name and version.
    pub core_size: u64,
    pub core_mtime_ns: u64,
    /// What the core says it is (`retro_get_system_info`).
    pub core_library: String,
    pub core_version: String,
    /// `retro_serialize_size` of the core with this game loaded.
    pub state_size: usize,
}

#[cfg(test)]
thread_local! {
    /// Whole files read for a fingerprint on this thread (the tests' check that browsing cards reads none).
    pub static WHOLE_READS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Refuse compound media and bound the read itself, including files that grow.
pub fn fingerprint(path: &Path) -> std::io::Result<(u64, u32, String)> {
    use sha2::Digest;
    use std::io::Read;
    #[cfg(test)]
    WHOLE_READS.with(|n| n.set(n.get() + 1));
    let mut f = crate::core::saves::open_plain(path)?;
    let len = f.metadata()?.len();
    let max = crate::savecare::FULL_CRC_MAX;
    if len > max || path.extension().is_some_and(|e| ["cue", "m3u", "m3u8", "ccd", "gdi", "toc"].iter().any(|a| e.eq_ignore_ascii_case(a))) {
        return Err(std::io::Error::other("Cannot verify all game files"));
    }
    let mut buf = vec![0; 64 << 10];
    let mut sha = sha2::Sha256::new();
    let mut crc = crc32fast::Hasher::new();
    let mut total = 0;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 { break; }
        total += n as u64;
        if total > len { return Err(std::io::Error::other("File grew")); }
        crc.update(&buf[..n]);
        sha.update(&buf[..n]);
    }
    if total != len { return Err(std::io::Error::other("Short file")); }
    Ok((len, crc.finalize(), format!("{:x}", sha.finalize())))
}

pub fn rom_fingerprint(path: &Path) -> std::io::Result<(u64, String)> {
    fingerprint(path).map(|(len, _, sha)| (len, sha))
}

/// A file's size and modification time in nanoseconds since 1970 (0 when it has none).
pub fn size_and_mtime_ns(path: &Path) -> (u64, u64) {
    std::fs::metadata(path).map_or((0, 0), |m| (m.len(), m.modified().ok().map_or(0, time_ns)))
}

/// A time in nanoseconds since 1970 (0 before).
pub fn time_ns(t: std::time::SystemTime) -> u64 {
    t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos().min(u64::MAX as u128) as u64)
}

/// Metadata written to `cards.json`, the commit point of one generation of `scene-<n>.state` and `scene-<n>.rgb565`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AutoResumeMeta {
    pub schema: u32,
    pub generation: u64,
    /// The process that wrote this generation: with `generation`, the files' unique name.
    pub writer: u32,
    /// When it was saved, in nanoseconds since 1970 (against the battery save's and the clock's times).
    pub saved_at_ns: u64,
    pub identity: AutoIdentity,
    pub system_slug: String,
    pub timestamp_secs: u64,
    pub state_crc32: u32,
    pub has_screenshot: bool,
    pub preview_crc: u32,
    pub battery: Option<BatteryStamp>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BatteryStamp {
    pub(crate) files: [(PathBuf, Option<(u64, u32)>); 2],
}

impl BatteryStamp {
    pub fn read(paths: &crate::core::saves::Paths) -> Result<Self, String> {
        use crate::core::saves;
        let stamp = |p: PathBuf| -> Result<_, String> {
            if saves::vacant(&p) {
                return Ok((p, None));
            }
            let m = std::fs::symlink_metadata(&p).map_err(|e| e.to_string())?;
            if !m.is_file() || m.len() > saves::MAX_SAVE_FILE {
                return Err("Invalid save file".into());
            }
            let value = digest(&p).map_err(|e| e.to_string())?;
            Ok((p, Some(value)))
        };
        Ok(Self {
            files: [stamp(paths.srm())?, stamp(paths.rtc())?],
        })
    }
}

impl AutoResumeMeta {
    pub fn current(&self, paths: &crate::core::saves::Paths) -> bool {
        self.battery.is_some()
            && self.battery == BatteryStamp::read(paths).ok()
            && [paths.srm(), paths.rtc()]
                .iter()
                .all(|p| crate::core::saves::vacant(p) || std::fs::metadata(p).and_then(|m| m.modified()).is_ok_and(|t| time_ns(t) <= self.saved_at_ns))
    }
}

/// Loaded auto-resume snapshot verified against its `AutoResumeMeta` identity, size and CRC32.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedAutoResume {
    pub meta: AutoResumeMeta,
    pub state: Vec<u8>,
    pub screenshot_path: Option<PathBuf>,
}

/// Why a resume point is not loaded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AutoRefusal {
    /// No resume point (or an unreadable or older `cards.json`).
    None,
    /// One for another game, core, core build or state size: its state bytes were not read.
    Mismatch(String),
    /// The state file is missing, too big, cut short or fails its CRC32.
    Damaged(String),
}

/// Atomic auto-resume slot manager (`cards.json`, `scene-<n>.state`, `scene-<n>.rgb565`).
///
/// One generation is written whole (state and picture, each synced) before `cards.json` names it (written and synced
/// last, the commit point); the files of older generations are removed only after that. A cut at any moment leaves
/// the previous generation whole and named. On load, `cards.json` (at most 64 KiB) is read and matched against the
/// game and core first; the state (at most 8 MiB) is read only then, and checked for its size and CRC32.
pub struct AutoResumeStore {
    dir: PathBuf,
}

impl AutoResumeStore {
    /// Creates a store rooted at `dir` (e.g. `<data_dir>/resume`).
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn state_path(&self, generation: u64, writer: u32) -> PathBuf {
        self.dir.join(format!("scene-{generation}-{writer}.state"))
    }

    pub fn screenshot_path(&self, generation: u64, writer: u32) -> PathBuf {
        self.dir.join(format!("scene-{generation}-{writer}.rgb565"))
    }

    /// The store's own lock (`<dir>/.lock`, held while a generation is written or the store cleared): one writer at a
    /// time, a second one is refused at once.
    fn lock(&self) -> Result<crate::core::saves::FlockGuard, String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| format!("{}: {e}", self.dir.display()))?;
        crate::core::saves::lock_exclusive(&self.dir.join(".lock")).map_err(|e| format!("{}: {e}", self.dir.display()))
    }

    pub fn meta_path(&self) -> PathBuf {
        self.dir.join("cards.json")
    }

    /// Saves one generation: state, optional picture, then `cards.json` naming them (the commit point).
    #[cfg(test)]
    pub fn save(
        &self,
        identity: &AutoIdentity,
        system_slug: &str,
        timestamp_secs: u64,
        state_bytes: &[u8],
        preview_rgb565: Option<&[u8]>,
    ) -> Result<AutoResumeMeta, String> {
        self.commit(identity, system_slug, timestamp_secs, state_bytes, preview_rgb565, None, None)
    }

    pub fn commit(
        &self,
        identity: &AutoIdentity,
        system_slug: &str,
        timestamp_secs: u64,
        state_bytes: &[u8],
        preview: Option<&[u8]>,
        battery: Option<BatteryStamp>,
        protect: Option<&AutoIdentity>,
    ) -> Result<AutoResumeMeta, String> {
        if state_bytes.is_empty() {
            return Err("auto-resume state is empty".to_string());
        }
        if state_bytes.len() > MAX_AUTO_STATE_BYTES || state_bytes.len() != identity.state_size {
            return Err(format!("auto-resume state of {} bytes (core {})", state_bytes.len(), identity.state_size));
        }
        let _lock = self.lock()?;
        let mut cards = self.entries()?;
        let generation = cards.first().map_or(0, |m| m.generation).checked_add(1).ok_or("Generation overflow")?;
        let writer = std::process::id();
        cards.retain(|m| m.identity.rom_path != identity.rom_path || m.identity.core_name != identity.core_name);
        if cards.len() == 3 {
            let at = cards.iter().rposition(|m| Some(&m.identity) != protect).ok_or("All cards in use")?;
            cards.remove(at);
        }
        write_atomic_bytes(&self.state_path(generation, writer), state_bytes)?;
        let picture = preview
            .filter(|p| p.len() == MAX_AUTO_SHOT_BYTES)
            .filter(|p| write_atomic_bytes(&self.screenshot_path(generation, writer), p).is_ok());
        let meta = AutoResumeMeta {
            schema: AUTO_SCHEMA,
            generation,
            writer,
            saved_at_ns: time_ns(std::time::SystemTime::now()),
            identity: identity.clone(),
            system_slug: system_slug.to_string(),
            timestamp_secs,
            state_crc32: crc32(state_bytes),
            has_screenshot: picture.is_some(),
            preview_crc: picture.map_or(0, crc32),
            battery,
        };
        cards.insert(0, meta.clone());
        self.publish(&cards)?;
        Ok(meta)
    }

    pub fn entries(&self) -> Result<Vec<AutoResumeMeta>, String> {
        if crate::core::saves::vacant(&self.meta_path()) {
            return Ok(Vec::new());
        }
        let bytes = crate::core::saves::read_bounded(&self.meta_path(), MAX_AUTO_META_BYTES).map_err(|e| e.to_string())?;
        let cards: Vec<AutoResumeMeta> = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if cards.len() > 3
            || cards
                .iter()
                .any(|m| m.schema != AUTO_SCHEMA || !(1..=MAX_AUTO_STATE_BYTES).contains(&m.identity.state_size))
            || cards.iter().enumerate().any(|(i, m)| {
                cards[..i]
                    .iter()
                    .any(|other| m.identity.rom_path == other.identity.rom_path && m.identity.core_name == other.identity.core_name)
            })
            || cards.windows(2).any(|w| w[0].generation <= w[1].generation)
        {
            return Err("Invalid resume manifest".into());
        }
        Ok(cards)
    }

    pub fn guard(&self, m: &AutoResumeMeta) -> PathBuf {
        self.dir.join(format!("scene-{}-{}.pending", m.generation, m.writer))
    }

    pub fn preview(&self, m: &AutoResumeMeta) -> Option<Vec<u8>> {
        if !m.has_screenshot {
            return None;
        }
        let raw = crate::core::saves::read_bounded(&self.screenshot_path(m.generation, m.writer), MAX_AUTO_SHOT_BYTES as u64).ok()?;
        (raw.len() == MAX_AUTO_SHOT_BYTES && crc32(&raw) == m.preview_crc).then_some(raw)
    }

    pub fn remove(&self, id: &AutoIdentity) -> Result<(), String> {
        let _lock = self.lock()?;
        let mut cards = self.entries()?;
        cards.retain(|m| &m.identity != id);
        self.publish(&cards)
    }

    fn publish(&self, cards: &[AutoResumeMeta]) -> Result<(), String> {
        let json = serde_json::to_vec(cards).map_err(|e| e.to_string())?;
        if json.len() as u64 > MAX_AUTO_META_BYTES {
            return Err("Manifest too large".into());
        }
        write_atomic_bytes(&self.meta_path(), &json)?;
        self.remove_other_generations(cards);
        Ok(())
    }

    fn remove_other_generations(&self, keep: &[AutoResumeMeta]) {
        let Ok(rd) = std::fs::read_dir(&self.dir) else { return };
        for e in rd.flatten() {
            let name = e.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some((stem, ext)) = name.rsplit_once('.') else { continue };
            if !matches!(ext, "state" | "rgb565" | "pending") {
                continue;
            }
            let ours = stem
                .strip_prefix("scene-")
                .is_some_and(|r| !r.is_empty() && r.split('-').count() == 2 && r.split('-').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())));
            if ours && !keep.iter().any(|m| stem == format!("scene-{}-{}", m.generation, m.writer)) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }

    #[cfg(test)]
    pub fn peek_meta(&self) -> Option<AutoResumeMeta> {
        self.entries().ok()?.into_iter().next()
    }

    /// The resume point of exactly this game on exactly this core build: `cards.json` matched first, the state read and
    /// checked only then.
    pub fn load_matching(&self, want: &AutoIdentity) -> Result<LoadedAutoResume, AutoRefusal> {
        let mut cards = self.entries().map_err(AutoRefusal::Damaged)?;
        if cards.is_empty() {
            return Err(AutoRefusal::None);
        }
        let at = cards
            .iter()
            .position(|m| m.identity.rom_path == want.rom_path && m.identity.core_name == want.core_name)
            .unwrap_or(0);
        let meta = cards.remove(at);
        if meta.identity != *want {
            let have = &meta.identity;
            let what = if have.rom_path != want.rom_path {
                "another game"
            } else if have.rom_size != want.rom_size || have.rom_fingerprint != want.rom_fingerprint {
                "a changed game file"
            } else if have.core_name != want.core_name || have.core_library != want.core_library {
                "another core"
            } else if have.core_sha256 != want.core_sha256 || have.core_version != want.core_version || have.core_size != want.core_size || have.core_mtime_ns != want.core_mtime_ns {
                "another core version"
            } else {
                "another state size"
            };
            return Err(AutoRefusal::Mismatch(what.into()));
        }
        if meta.identity.state_size == 0 || meta.identity.state_size > MAX_AUTO_STATE_BYTES {
            return Err(AutoRefusal::Damaged(format!("state size {}", meta.identity.state_size)));
        }
        let path = self.state_path(meta.generation, meta.writer);
        let state = crate::core::saves::read_bounded(&path, meta.identity.state_size as u64).map_err(|e| AutoRefusal::Damaged(e.to_string()))?;
        if state.len() != meta.identity.state_size || crc32(&state) != meta.state_crc32 {
            return Err(AutoRefusal::Damaged(format!("{} does not match its CRC32", path.display())));
        }
        let shot = self.screenshot_path(meta.generation, meta.writer);
        let screenshot_path = (meta.has_screenshot && shot.is_file()).then_some(shot);
        Ok(LoadedAutoResume { meta, state, screenshot_path })
    }

    /// Removes `cards.json` first (nothing is named any more), then every generation's files.
    #[cfg(test)]
    pub fn clear(&self) -> Result<(), String> {
        let _lock = self.lock()?;
        if let Err(e) = std::fs::remove_file(self.meta_path()) {
            if e.kind() != std::io::ErrorKind::NotFound {
                return Err(format!("{}: {e}", self.meta_path().display()));
            }
        }
        self.remove_other_generations(&[]);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn lcg(seed: &mut u64) -> u64 {
        *seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        *seed
    }

    /// Generates realistic mutating 128 KiB SNES/GBA-style states (~3-6 KiB changed per step).
    fn mutate_state(buf: &mut [u8], step: usize, seed: &mut u64) {
        // Simulate changing OAM / WRAM regions: 8 scattered dirty spans (~4 KiB total).
        for span in 0..8 {
            let base = ((lcg(seed) as usize) % (buf.len() - 512)) & !3;
            let len = 256 + ((lcg(seed) as usize) % 256);
            for b in &mut buf[base..base + len] {
                *b = b.wrapping_add(((step + span) as u8).wrapping_mul(17) ^ 0x5a);
            }
        }
        // Also mutate a few single-byte counters and tail bytes.
        let tail = buf.len() - 1;
        buf[tail] = buf[tail].wrapping_add(1);
        buf[0] ^= (step as u8).wrapping_mul(31);
    }

    #[test]
    fn push_200_realistic_128k_states_stays_within_budget_and_pops_byte_exact() {
        let state_len = 128 * 1024 + 3; // non-word-aligned size to exercise trailing bytes too
        let max_bytes = DEFAULT_MAX_BYTES;
        let mut rw = MicroRewind::new(max_bytes, DEFAULT_FRAME_INTERVAL);
        assert_eq!(rw.ram_bytes(), 0);
        assert!(!rw.enabled());

        let mut seed = 0x1234_5678_9abc_def0u64;
        let mut cur = vec![0u8; state_len];
        for (i, b) in cur.iter_mut().enumerate() {
            *b = ((i * 73) ^ (i >> 5)) as u8;
        }

        let mut history: Vec<Vec<u8>> = Vec::with_capacity(200);
        for step in 0..200 {
            if step > 0 {
                mutate_state(&mut cur, step, &mut seed);
            }
            assert!(rw.push(&cur));
            assert!(rw.enabled());
            assert!(
                rw.ram_bytes() <= max_bytes,
                "step {step}: ram_bytes {} exceeded max_bytes {}",
                rw.ram_bytes(),
                max_bytes
            );
            history.push(cur.clone());
        }

        // Verify steady-state zero-allocation: record buffer pointers after warmup and push 20 more.
        let head_ptr = rw.head.as_ptr();
        let scratch_ptr = rw.scratch.as_ptr();
        let ring_ptr = rw.ring.as_ptr();
        let entries_ptr = rw.entries.as_ptr();
        let ram_before = rw.ram_bytes();
        for step in 200..220 {
            mutate_state(&mut cur, step, &mut seed);
            assert!(rw.push(&cur));
            assert!(rw.ram_bytes() <= max_bytes);
            history.push(cur.clone());
        }
        assert_eq!(rw.head.as_ptr(), head_ptr, "head must never reallocate");
        assert_eq!(rw.scratch.as_ptr(), scratch_ptr, "scratch must never reallocate");
        assert_eq!(rw.ring.as_ptr(), ring_ptr, "ring must never reallocate");
        assert_eq!(rw.entries.as_ptr(), entries_ptr, "entries must never reallocate");
        assert_eq!(rw.ram_bytes(), ram_before);

        let depth = rw.depth();
        assert!(
            depth >= 150,
            "expected deep history in 3 MiB budget for 128 KiB states, got {depth}"
        );
        assert_eq!(rw.head().unwrap(), history.last().unwrap().as_slice());

        // Pop every remaining state backwards and verify byte-for-byte identity.
        let mut out = vec![0u8; state_len];
        for back in 1..=depth {
            assert!(rw.pop(&mut out), "pop {back}/{depth} failed");
            let expected = &history[history.len() - 1 - back];
            assert_eq!(out.as_slice(), expected.as_slice(), "mismatch at pop {back}");
        }
        assert_eq!(rw.depth(), 0);
        assert!(!rw.pop(&mut out), "extra pop past empty history must return false");

        rw.clear();
        assert_eq!(rw.ram_bytes(), 0);
        assert!(!rw.enabled());
    }

    #[test]
    fn tight_budget_evicts_oldest_cleanly_including_ring_wraparound_and_resumed_push() {
        // 384 KiB budget with 128 KiB state -> ~120 KiB ring, forces multiple full ring wraps.
        let state_len = 128 * 1024;
        let max_bytes = 384 * 1024;
        let mut rw = MicroRewind::with_budget(max_bytes);
        let mut seed = 0xfeed_face_cafe_beefu64;
        let mut cur = vec![0x33u8; state_len];
        let mut history = Vec::new();

        for step in 0..160 {
            mutate_state(&mut cur, step, &mut seed);
            assert!(rw.push(&cur));
            assert!(rw.ram_bytes() <= max_bytes);
            history.push(cur.clone());
        }

        // Eviction and wraparound must have occurred (ring cannot hold all 159 deltas).
        let depth = rw.depth();
        assert!(depth > 10 && depth < 159, "unexpected depth {depth}");
        assert!(rw.ring_read > 0 || rw.ring_write < rw.ring_read, "expected ring wraparound");

        // Pop 3 steps back, then resume pushing new divergent frames, then pop everything!
        let mut out = vec![0u8; state_len];
        for b in 1..=3 {
            assert!(rw.pop(&mut out));
            assert_eq!(out, history[history.len() - 1 - b]);
        }
        history.truncate(history.len() - 3);
        cur = out.clone();

        for step in 200..215 {
            mutate_state(&mut cur, step, &mut seed);
            assert!(rw.push(&cur));
            assert!(rw.ram_bytes() <= max_bytes);
            history.push(cur.clone());
        }

        let new_depth = rw.depth();
        assert!(new_depth > 10);
        for b in 1..=new_depth {
            assert!(rw.pop(&mut out), "post-branch pop {b}/{new_depth}");
            assert_eq!(out, history[history.len() - 1 - b], "post-branch mismatch {b}");
        }
        assert!(!rw.pop(&mut out));
    }

    #[test]
    fn rejects_ps1_oversized_and_zero_states_with_zero_ram() {
        let mut rw = MicroRewind::default();
        // Exact threshold (512 KiB) is still allowed within 3 MiB budget.
        assert!(rw.configure(MAX_RAW_STATE_BYTES));
        assert!(rw.enabled());
        assert!(rw.ram_bytes() <= DEFAULT_MAX_BYTES);

        // 1 byte over threshold (512 KiB + 1, still well below 3 MiB/2) must disable and free RAM.
        assert!(!rw.configure(MAX_RAW_STATE_BYTES + 1));
        assert!(!rw.enabled());
        assert_eq!(rw.ram_bytes(), 0);

        // 768 KiB state (would fit 2x in 3 MiB budget, rejected specifically by 512 KiB guard).
        let mid_oversized = vec![0x5au8; 768 * 1024];
        assert!(!rw.push(&mid_oversized));
        assert!(!rw.enabled());
        assert_eq!(rw.ram_bytes(), 0);

        // 2 MiB PS1-like state exceeds MAX_RAW_STATE_BYTES (512 KiB).
        let ps1 = vec![0xa5u8; 2 * 1024 * 1024];
        assert!(!rw.configure(ps1.len()));
        assert!(!rw.enabled());
        assert_eq!(rw.ram_bytes(), 0);
        assert!(!rw.push(&ps1));
        assert!(!rw.enabled());
        assert_eq!(rw.ram_bytes(), 0);
        assert_eq!(rw.depth(), 0);

        // Zero-size state also disables cleanly.
        assert!(!rw.configure(0));
        assert!(!rw.push(&[]));
        assert!(!rw.enabled());
        assert_eq!(rw.ram_bytes(), 0);
    }

    #[test]
    fn handles_variable_state_sizes_without_panic_or_corruption() {
        let mut rw = MicroRewind::default();
        let s1 = vec![0x11u8; 64 * 1024];
        let mut s2 = s1.clone();
        s2[100] = 0x22;
        assert!(rw.push(&s1));
        assert!(rw.push(&s2));
        assert_eq!(rw.depth(), 1);

        // Core suddenly changes serialized size (e.g. dynamic state): resets cleanly.
        let b1 = vec![0x44u8; 96 * 1024];
        let mut b2 = b1.clone();
        b2[500] = 0x99;
        assert!(rw.push(&b1));
        assert_eq!(rw.state_size(), 96 * 1024);
        assert_eq!(rw.depth(), 0);
        assert!(rw.push(&b2));
        assert_eq!(rw.depth(), 1);
        assert!(rw.ram_bytes() <= rw.max_bytes());

        // Mismatched output buffer size is rejected safely without losing history.
        let mut wrong_buf = vec![0u8; 64 * 1024];
        assert!(!rw.pop(&mut wrong_buf));
        assert_eq!(rw.depth(), 1);

        let mut ok_buf = vec![0u8; 96 * 1024];
        assert!(rw.pop(&mut ok_buf));
        assert_eq!(ok_buf, b1);

        // Jumping to an oversized state disables rewind and drops RAM to 0.
        let huge = vec![0u8; MAX_RAW_STATE_BYTES + 1];
        assert!(!rw.push(&huge));
        assert!(!rw.enabled());
        assert_eq!(rw.ram_bytes(), 0);
    }

    #[test]
    fn frame_interval_ticker_and_worst_case_random_state_never_overflow_scratch() {
        let mut rw = MicroRewind::new(DEFAULT_MAX_BYTES, 10);
        assert!(!rw.tick_should_capture(), "disabled before configure");
        assert!(rw.configure(64 * 1024));
        let captures: Vec<bool> = (0..25).map(|_| rw.tick_should_capture()).collect();
        let true_indices: Vec<usize> = captures
            .iter()
            .enumerate()
            .filter_map(|(i, &c)| c.then_some(i))
            .collect();
        assert_eq!(true_indices, vec![0, 10, 20]);

        // Adversarial 100% random state transition (every word changes).
        let mut seed = 1u64;
        let mut a = vec![0u8; 64 * 1024];
        let mut b = vec![0u8; 64 * 1024];
        for x in &mut a {
            *x = (lcg(&mut seed) >> 24) as u8;
        }
        for x in &mut b {
            *x = (lcg(&mut seed) >> 24) as u8;
        }
        assert!(rw.push(&a));
        let scratch_cap = rw.scratch.capacity();
        assert!(rw.push(&b));
        assert_eq!(
            rw.scratch.capacity(),
            scratch_cap,
            "worst-case full-diff delta must not reallocate scratch"
        );
        let mut out = vec![0u8; 64 * 1024];
        assert!(rw.pop(&mut out));
        assert_eq!(out, a);
    }

    fn ident(state_size: usize) -> AutoIdentity {
        AutoIdentity {
            rom_path: PathBuf::from("/mnt/SDCARD/Roms/GBA/Golden Sun.gba"),
            rom_size: 8 << 20,
            rom_fingerprint: "rom".into(),
            core_sha256: "core".into(),
            core_name: "gpsp".into(),
            core_size: 812_345,
            core_mtime_ns: 1_765_000_000_123_456_789,
            core_library: "gpSP".into(),
            core_version: "v0.91 abc".into(),
            state_size,
        }
    }

    #[test]
    fn auto_resume_store_roundtrip_integrity_and_clear() {
        let dir = std::env::temp_dir().join(format!("mini-autoresume-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = AutoResumeStore::new(&dir);
        assert!(store.peek_meta().is_none());
        let id = ident(131_072);
        assert_eq!(store.load_matching(&id), Err(AutoRefusal::None));

        let state = vec![0x7au8; 131_072];
        let png = &[7u8; MAX_AUTO_SHOT_BYTES];
        let saved = store.save(&id, "gba", 1_700_000_000, &state, Some(png)).unwrap();
        assert_eq!(saved.identity, id);
        assert!(saved.has_screenshot);
        assert_eq!(store.peek_meta().unwrap(), saved);
        let loaded = store.load_matching(&id).unwrap();
        assert_eq!(loaded.state, state);
        assert_eq!(loaded.screenshot_path, Some(store.screenshot_path(saved.generation, saved.writer)));

        // Corrupt 1 byte in the state: CRC32 check rejects it.
        let mut corrupted = state.clone();
        corrupted[4096] ^= 0x01;
        std::fs::write(store.state_path(saved.generation, saved.writer), &corrupted).unwrap();
        assert!(matches!(store.load_matching(&id), Err(AutoRefusal::Damaged(_))));

        // A new generation replaces the old one's files only after its cards.json names it.
        let g2 = store.save(&id, "gba", 1_700_000_010, &state, None).unwrap();
        assert!(g2.generation > saved.generation);
        assert!(!store.state_path(saved.generation, saved.writer).exists() && !store.screenshot_path(saved.generation, saved.writer).exists());
        assert!(store.load_matching(&id).unwrap().screenshot_path.is_none());

        store.clear().unwrap();
        assert!(store.peek_meta().is_none());
        assert_eq!(std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name() != ".lock").count(), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A resume point of another game, a changed game file, another core, another core build or another state size is
    /// refused from `cards.json` alone: its state is never read (here it could not be: a folder stands in its place).
    #[test]
    fn a_resume_point_of_another_game_or_core_build_is_refused_before_its_state_is_read() {
        let dir = std::env::temp_dir().join(format!("mini-autoresume-id-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = AutoResumeStore::new(&dir);
        let id = ident(64);
        let saved = store.save(&id, "gba", 1, &[5u8; 64], None).unwrap();
        std::fs::remove_file(store.state_path(saved.generation, saved.writer)).unwrap();
        std::fs::create_dir(store.state_path(saved.generation, saved.writer)).unwrap();
        let cases: [(&str, Box<dyn Fn(&mut AutoIdentity)>); 8] = [
            ("another core version", Box::new(|i| i.core_mtime_ns += 1)),
            ("another core version", Box::new(|i| i.core_size += 1)),
            ("another game", Box::new(|i| i.rom_path = PathBuf::from("/x.gba"))),
            ("a changed game file", Box::new(|i| i.rom_fingerprint.push('x'))),
            ("a changed game file", Box::new(|i| i.rom_size += 1)),
            ("another core", Box::new(|i| i.core_name = "mgba".into())),
            ("another core version", Box::new(|i| i.core_version = "v0.92".into())),
            ("another state size", Box::new(|i| i.state_size = 72)),
        ];
        for (why, change) in cases {
            let mut want = id.clone();
            change(&mut want);
            assert_eq!(store.load_matching(&want), Err(AutoRefusal::Mismatch(why.into())));
        }
        // The matching identity does read it (and finds no file there).
        assert!(matches!(store.load_matching(&id), Err(AutoRefusal::Damaged(_))));
        // A cards.json of the first layout (no schema) is not a resume point at all.
        std::fs::write(
            store.meta_path(),
            br#"{"rom_path":"/x","system_slug":"gba","core_name":"gpsp","timestamp_secs":1,"state_size":64,"state_crc32":0,"has_screenshot":false}"#,
        )
        .unwrap();
        assert!(store.peek_meta().is_none());
        // A huge cards.json is not read.
        std::fs::write(store.meta_path(), vec![b' '; (MAX_AUTO_META_BYTES + 1) as usize]).unwrap();
        assert!(store.peek_meta().is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A save cut short before its commit (the state written, cards.json not yet): the previous generation still loads.
    #[test]
    fn a_save_cut_before_its_commit_leaves_the_previous_generation_whole() {
        let dir = std::env::temp_dir().join(format!("mini-autoresume-cut-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = AutoResumeStore::new(&dir);
        let id = ident(16);
        store.save(&id, "gba", 1, &[1u8; 16], None).unwrap();
        // The next generation's state lands, then the card fails at cards.json.
        let next = store.peek_meta().unwrap().generation + 1;
        write_atomic_bytes(&store.state_path(next, std::process::id()), &[2u8; 16]).unwrap();
        crate::core::saves::FAIL_STEP.with(|f| f.set(Some("rename")));
        assert!(write_atomic_bytes(&store.meta_path(), b"{}").is_err());
        let back = store.load_matching(&id).unwrap();
        assert_eq!(back.state, vec![1u8; 16]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// While one writer holds the store, a second one is refused at once (nothing of its own written); the files of a
    /// generation carry the writer's process id.
    #[test]
    fn a_second_resume_writer_is_refused_while_one_writes() {
        let dir = std::env::temp_dir().join(format!("mini-autoresume-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = AutoResumeStore::new(&dir);
        let id = ident(16);
        let m = store.save(&id, "gba", 1, &[1u8; 16], None).unwrap();
        assert_eq!(m.writer, std::process::id());
        assert!(store
            .state_path(m.generation, m.writer)
            .ends_with(format!("scene-{}-{}.state", m.generation, m.writer)));
        let held = store.lock().unwrap();
        assert!(store.save(&id, "gba", 2, &[2u8; 16], None).is_err());
        assert!(store.clear().is_err());
        assert_eq!(store.load_matching(&id).unwrap().state, vec![1u8; 16]);
        drop(held);
        let m2 = store.save(&id, "gba", 3, &[3u8; 16], None).unwrap();
        assert!(m2.generation > m.generation);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_rom_fingerprint_changes_with_the_game_file() {
        let dir = std::env::temp_dir().join(format!("mini-fp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("g.gba");
        let mut b = vec![0u8; 300 << 10];
        std::fs::write(&f, &b).unwrap();
        let a = rom_fingerprint(&f).unwrap();
        assert_eq!(a.0, 300 << 10);
        b[(300 << 10) - 1] = 1;
        std::fs::write(&f, &b).unwrap();
        assert_ne!(rom_fingerprint(&f).unwrap(), a, "the end of the file counts");
        let before_mid = rom_fingerprint(&f).unwrap();
        b[150 << 10] = 1;
        std::fs::write(&f, &b).unwrap();
        assert_ne!(rom_fingerprint(&f).unwrap(), before_mid, "the middle counts");
        b[0] = 1;
        std::fs::write(&f, &b).unwrap();
        let c = rom_fingerprint(&f).unwrap();
        b.push(0);
        std::fs::write(&f, &b).unwrap();
        assert_ne!(rom_fingerprint(&f).unwrap(), c, "the size counts");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn bench_128k_xor_rle_push_pop_smoke() {
        let state_len = 128 * 1024;
        let mut rw = MicroRewind::default();
        let mut seed = 0xabcd_ef01_2345_6789u64;
        let mut cur = vec![0u8; state_len];
        rw.push(&cur);

        let iters = 100usize;
        let mut states = Vec::with_capacity(iters);
        for step in 1..=iters {
            mutate_state(&mut cur, step, &mut seed);
            states.push(cur.clone());
        }

        let t0 = Instant::now();
        for s in &states {
            assert!(rw.push(s));
        }
        let push_us = t0.elapsed().as_micros() as f64 / iters as f64;

        let mut out = vec![0u8; state_len];
        let t1 = Instant::now();
        for _ in 0..iters {
            assert!(rw.pop(&mut out));
        }
        let pop_us = t1.elapsed().as_micros() as f64 / iters as f64;

        eprintln!(
            "core_rewind 128 KiB bench ({iters} iters): push={push_us:.1} us, pop={pop_us:.1} us, ram={} KiB",
            rw.ram_bytes() / 1024
        );
    }
}
