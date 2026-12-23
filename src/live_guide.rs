//! Platform-independent engine for the dual-screen live map and strategy guide reader.
//!
//! Shared between Linux dual-screen sessions (Wayland lower panel beside a running game) and
//! Android dual-screen sessions (`LowerManualView`):
//! - [`ImageViewport`]: continuous pinch-to-zoom (`1.0x..=4.0x`), double-tap zoom, single-finger
//!   step zoom, clamped pan, and resolution-independent conversion to and from [`ReaderViewport`].
//! - [`ImageLruCache`]: strictly bounded 2-image decoded picture cache with byte and pixel limits
//!   so 1 GB Linux handhelds never grow RAM unboundedly alongside an emulator.
//! - [`WalkthroughDoc`]: parses `.md` guides once via [`crate::manual::parse`] with logical
//!   source-line heading anchors for section jumping, and wraps `.txt` guides lazily per line.
//! - [`LiveGuideState`]: event-driven reader state machine with 0 Hz idle detection and debounced
//!   bookmark persistence (`SessionUpdate`).

use std::collections::VecDeque;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::game_table::{
    self, GuideFile, GuideKind, ReaderViewport, SessionUpdate, Tab, TableBundle, WrappedLine,
    MAX_GUIDE_IMAGE_BYTES,
};
use crate::image::Image;
use crate::manual::{self, Block};

/// Minimum image zoom multiplier (1.0x fit to viewport).
pub const ZOOM_MIN: f32 = 1.0;
/// Maximum image zoom multiplier (4.0x).
pub const ZOOM_MAX: f32 = 4.0;
/// Target zoom level toggled by a double-tap gesture.
pub const DOUBLE_TAP_ZOOM: f32 = 2.5;
/// Discrete single-finger zoom steps for `-` / `+` buttons on small touchscreens.
pub const ZOOM_STEPS: [f32; 5] = [1.0, 1.5, 2.2, 3.0, 4.0];

/// Hard upper bound on decoded images kept in [`ImageLruCache`] (protects 1 GB devices).
pub const MAX_CACHED_IMAGES: usize = 2;
/// Maximum decoded edge length at 1x fit view.
pub const FIT_MAX_EDGE: u32 = 2048;
/// Maximum decoded edge length when zoomed on devices with ample memory.
pub const ZOOM_MAX_EDGE: u32 = 3072;
/// Decoded 0RGB byte ceiling for [`ImageLruCache`] on 1 GB handhelds (24 MiB).
pub const SMALL_MEMORY_CACHE_BYTES: usize = 24 * 1024 * 1024;
/// Default decoded 0RGB byte ceiling for [`ImageLruCache`] on higher-memory devices (64 MiB).
pub const DEFAULT_CACHE_BYTES: usize = 64 * 1024 * 1024;

/// Touch idle window before debounced bookmarks flush to disk (1.5 seconds).
pub const DIRTY_DEBOUNCE_MS: u64 = 1500;
/// Velocity below which fling scrolling settles to 0 Hz idle (pixels per second).
const FLING_STOP_SPEED: f32 = 8.0;
/// Exponential deceleration rate applied to fling momentum (1 / seconds).
const FLING_FRICTION: f32 = 6.5;

// ---- Image viewport ---------------------------------------------------------------------------------------------

/// Screen-space rectangle where a zoomed image should be painted inside the viewport.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Resolution-independent zoom and pan state for a map image or scanned manual page.
///
/// `pan_x` and `pan_y` store the normalized image point (`0.0..=1.0`) currently placed at the
/// center of the viewport. Because the coordinates are normalized rather than pixel offsets,
/// saved bookmarks land on the same area even after moving between screens of different sizes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImageViewport {
    pub zoom: f32,
    pub pan_x: f32,
    pub pan_y: f32,
}

impl Default for ImageViewport {
    fn default() -> Self {
        ImageViewport { zoom: ZOOM_MIN, pan_x: 0.5, pan_y: 0.5 }
    }
}

impl ImageViewport {
    /// Restores a viewport from persisted schema-v2 [`ReaderViewport`] values.
    pub fn from_reader_viewport(rv: ReaderViewport) -> Self {
        let n = rv.normalized();
        ImageViewport { zoom: n.zoom(), pan_x: n.pan_x(), pan_y: n.pan_y() }
    }

    /// Converts the current viewport into a clamped schema-v2 [`ReaderViewport`].
    pub fn to_reader_viewport(&self) -> ReaderViewport {
        ReaderViewport::from_normalized(self.zoom, self.pan_x, self.pan_y)
    }

    /// True when zoomed above 1.0x fit.
    pub fn is_zoomed(&self) -> bool {
        self.zoom.is_finite() && self.zoom > ZOOM_MIN + 0.01
    }

    /// Resets back to centered 1.0x fit.
    pub fn reset(&mut self) {
        *self = ImageViewport::default();
    }

    fn content_size(zoom: f32, img: (u32, u32), view: (u32, u32)) -> Option<(f32, f32)> {
        if img.0 == 0 || img.1 == 0 || view.0 == 0 || view.1 == 0 {
            return None;
        }
        let (iw, ih) = (img.0 as f32, img.1 as f32);
        let (vw, vh) = (view.0 as f32, view.1 as f32);
        let fit = (vw / iw).min(vh / ih);
        let z = if zoom.is_finite() { zoom.clamp(ZOOM_MIN, ZOOM_MAX) } else { ZOOM_MIN };
        Some((iw * fit * z, ih * fit * z))
    }

    /// Clamps zoom to `1.0..=4.0` and keeps pan centered when the image fits or flush with edges when zoomed.
    pub fn clamp_for(&mut self, img: (u32, u32), view: (u32, u32)) {
        self.zoom = if self.zoom.is_finite() {
            self.zoom.clamp(ZOOM_MIN, ZOOM_MAX)
        } else {
            ZOOM_MIN
        };
        if !self.pan_x.is_finite() {
            self.pan_x = 0.5;
        }
        if !self.pan_y.is_finite() {
            self.pan_y = 0.5;
        }
        let Some((cw, ch)) = Self::content_size(self.zoom, img, view) else {
            self.pan_x = 0.5;
            self.pan_y = 0.5;
            return;
        };
        let (vw, vh) = (view.0 as f32, view.1 as f32);
        let half_w = if cw > vw { (vw / (2.0 * cw)).min(0.5) } else { 0.5 };
        let half_h = if ch > vh { (vh / (2.0 * ch)).min(0.5) } else { 0.5 };
        self.pan_x = self.pan_x.clamp(half_w, 1.0 - half_w);
        self.pan_y = self.pan_y.clamp(half_h, 1.0 - half_h);
    }

    /// Computes the screen-space destination rectangle for painting `img` inside `view`.
    pub fn draw_rect(&self, img: (u32, u32), view: (u32, u32)) -> DrawRect {
        let mut clamped = *self;
        clamped.clamp_for(img, view);
        let Some((cw, ch)) = Self::content_size(clamped.zoom, img, view) else {
            return DrawRect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 };
        };
        let (vw, vh) = (view.0 as f32, view.1 as f32);
        DrawRect {
            x: vw * 0.5 - clamped.pan_x * cw,
            y: vh * 0.5 - clamped.pan_y * ch,
            w: cw,
            h: ch,
        }
    }

    /// Continuous pinch zoom keeping the image pixel under `(focal_x, focal_y)` pinned in place.
    pub fn zoom_around(&mut self, focal_x: f32, focal_y: f32, scale_factor: f32, img: (u32, u32), view: (u32, u32)) {
        if !scale_factor.is_finite() || scale_factor <= 0.0 || !focal_x.is_finite() || !focal_y.is_finite() {
            self.clamp_for(img, view);
            return;
        }
        self.clamp_for(img, view);
        let before = self.draw_rect(img, view);
        if before.w <= 0.0 || before.h <= 0.0 {
            return;
        }
        let img_u = ((focal_x - before.x) / before.w).clamp(0.0, 1.0);
        let img_v = ((focal_y - before.y) / before.h).clamp(0.0, 1.0);

        self.zoom = (self.zoom * scale_factor).clamp(ZOOM_MIN, ZOOM_MAX);
        let Some((nw, nh)) = Self::content_size(self.zoom, img, view) else {
            self.reset();
            return;
        };
        let (vw, vh) = (view.0 as f32, view.1 as f32);
        self.pan_x = img_u + (vw * 0.5 - focal_x) / nw;
        self.pan_y = img_v + (vh * 0.5 - focal_y) / nh;
        self.clamp_for(img, view);
    }

    /// Pans the image by screen-space drag deltas `(dx, dy)` in pixels.
    pub fn pan_by(&mut self, dx: f32, dy: f32, img: (u32, u32), view: (u32, u32)) {
        if !dx.is_finite() || !dy.is_finite() {
            self.clamp_for(img, view);
            return;
        }
        self.clamp_for(img, view);
        let Some((cw, ch)) = Self::content_size(self.zoom, img, view) else { return };
        if cw > 0.0 {
            self.pan_x -= dx / cw;
        }
        if ch > 0.0 {
            self.pan_y -= dy / ch;
        }
        self.clamp_for(img, view);
    }

    /// Toggles between 1.0x fit and [`DOUBLE_TAP_ZOOM`] centered around `(focal_x, focal_y)`.
    pub fn double_tap_at(&mut self, focal_x: f32, focal_y: f32, img: (u32, u32), view: (u32, u32)) {
        if self.is_zoomed() {
            self.reset();
            self.clamp_for(img, view);
        } else {
            let factor = DOUBLE_TAP_ZOOM / self.zoom.max(ZOOM_MIN);
            self.zoom_around(focal_x, focal_y, factor, img, view);
        }
    }

    /// Steps up to the next discrete zoom level in [`ZOOM_STEPS`].
    pub fn step_zoom_in(&mut self, img: (u32, u32), view: (u32, u32)) {
        let next = ZOOM_STEPS.iter().copied().find(|&s| s > self.zoom + 0.01).unwrap_or(ZOOM_MAX);
        self.zoom = next;
        self.clamp_for(img, view);
    }

    /// Steps down to the previous discrete zoom level in [`ZOOM_STEPS`].
    pub fn step_zoom_out(&mut self, img: (u32, u32), view: (u32, u32)) {
        let prev = ZOOM_STEPS.iter().rev().copied().find(|&s| s < self.zoom - 0.01).unwrap_or(ZOOM_MIN);
        self.zoom = prev;
        self.clamp_for(img, view);
    }
}

// ---- Bounded 2-image decode LRU cache ---------------------------------------------------------------------------

/// Decode resolution tier used as part of [`ImageCacheKey`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DecodeTier {
    /// Fit-to-panel detail (`<= 2048` px on the longest side).
    Fit,
    /// Zoomed detail (`<= 3072` px on devices with ample RAM, capped to `2048` px on 1 GB devices).
    Zoomed,
}

impl DecodeTier {
    /// Chooses the decode tier for a given viewport zoom factor.
    pub fn for_zoom(zoom: f32) -> Self {
        if zoom.is_finite() && zoom > 1.5 { DecodeTier::Zoomed } else { DecodeTier::Fit }
    }

    /// Maximum decoded pixel edge allowed for this tier and memory class.
    pub fn max_edge(self, small_memory: bool) -> u32 {
        match (self, small_memory) {
            (DecodeTier::Fit, _) | (DecodeTier::Zoomed, true) => FIT_MAX_EDGE,
            (DecodeTier::Zoomed, false) => ZOOM_MAX_EDGE,
        }
    }
}

/// Cache key identifying a decoded guide image and its resolution tier.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ImageCacheKey {
    pub path: PathBuf,
    pub tier: DecodeTier,
}

impl ImageCacheKey {
    pub fn new(path: impl Into<PathBuf>, tier: DecodeTier) -> Self {
        ImageCacheKey { path: path.into(), tier }
    }
}

/// Reason a guide or map image was refused or could not be decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageDecodeError {
    /// Path contained `..`, did not exist, was empty, or was a symlink.
    SymlinkOrMissing,
    /// Encoded file size exceeded [`MAX_GUIDE_IMAGE_BYTES`].
    TooLarge,
    /// Header pixel dimensions exceeded the device's OOM limit.
    PixelLimitExceeded,
    /// Extension is recognized by discovery (e.g. `.webp`) but requires a platform decoder.
    UnsupportedFormat,
    /// Decoded pixel buffer did not fit inside the cache's byte cap or decoding failed.
    DecodeFailed,
}

/// Decodes a local PNG or JPEG guide/map image with `O_NOFOLLOW`, file-size bounds, and header pixel-limit
/// checks before allocating any pixel buffer.
pub fn decode_guide_image(path: &Path, tier: DecodeTier, small_memory: bool) -> Result<Image, ImageDecodeError> {
    if path.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return Err(ImageDecodeError::SymlinkOrMissing);
    }
    let meta = std::fs::symlink_metadata(path).map_err(|_| ImageDecodeError::SymlinkOrMissing)?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() == 0 {
        return Err(ImageDecodeError::SymlinkOrMissing);
    }
    if meta.len() > MAX_GUIDE_IMAGE_BYTES {
        return Err(ImageDecodeError::TooLarge);
    }
    if let Some((w, h)) = game_table::probe_image_dimensions(path) {
        if !crate::image::size_ok_for(w, h, small_memory) {
            return Err(ImageDecodeError::PixelLimitExceeded);
        }
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .ok_or(ImageDecodeError::UnsupportedFormat)?;
    match ext.as_str() {
        "png" | "jpg" | "jpeg" => {}
        "webp" => return Err(ImageDecodeError::UnsupportedFormat),
        _ => return Err(ImageDecodeError::UnsupportedFormat),
    }
    let file = game_table::open_no_follow(path).map_err(|_| ImageDecodeError::SymlinkOrMissing)?;
    let max_edge = tier.max_edge(small_memory) as i32;
    let reader = std::io::BufReader::new(file.take(MAX_GUIDE_IMAGE_BYTES));
    crate::image::read_image_bounded(&ext, reader, max_edge, max_edge).ok_or(ImageDecodeError::DecodeFailed)
}

struct CacheEntry {
    key: ImageCacheKey,
    image: Arc<Image>,
    bytes: usize,
}

/// Strictly bounded LRU cache holding at most [`MAX_CACHED_IMAGES`] (2) decoded guide/map images
/// and never exceeding `max_bytes` of 0RGB pixel storage.
pub struct ImageLruCache {
    max_entries: usize,
    max_bytes: usize,
    total_bytes: usize,
    /// Ordered from most-recently-used (front) to least-recently-used (back).
    entries: VecDeque<CacheEntry>,
    hits: u64,
    misses: u64,
    evictions: u64,
}

impl Default for ImageLruCache {
    fn default() -> Self {
        Self::new(MAX_CACHED_IMAGES, DEFAULT_CACHE_BYTES)
    }
}

impl ImageLruCache {
    /// Creates an LRU cache whose entry count is strictly clamped to `1..=MAX_CACHED_IMAGES` (at most 2).
    pub fn new(max_entries: usize, max_bytes: usize) -> Self {
        ImageLruCache {
            max_entries: max_entries.clamp(1, MAX_CACHED_IMAGES),
            max_bytes: max_bytes.max(4),
            total_bytes: 0,
            entries: VecDeque::with_capacity(MAX_CACHED_IMAGES),
            hits: 0,
            misses: 0,
            evictions: 0,
        }
    }

    /// Creates a cache tuned for 1 GB Linux handhelds (at most 2 decoded images, 24 MiB ceiling).
    pub fn new_small_memory() -> Self {
        Self::new(MAX_CACHED_IMAGES, SMALL_MEMORY_CACHE_BYTES)
    }

    /// Maximum number of images kept simultaneously (never above [`MAX_CACHED_IMAGES`]).
    pub fn capacity(&self) -> usize {
        self.max_entries
    }

    /// Maximum decoded pixel bytes kept simultaneously.
    pub fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    /// Number of decoded images currently cached.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Exact decoded 0RGB byte total currently held in the cache.
    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn hits(&self) -> u64 {
        self.hits
    }

    pub fn misses(&self) -> u64 {
        self.misses
    }

    pub fn evictions(&self) -> u64 {
        self.evictions
    }

    /// Non-mutating membership probe (does not change LRU recency order).
    pub fn contains(&self, key: &ImageCacheKey) -> bool {
        self.entries.iter().any(|e| &e.key == key)
    }

    /// Current keys ordered from most-recently-used to least-recently-used.
    pub fn keys_mru_to_lru(&self) -> Vec<&ImageCacheKey> {
        self.entries.iter().map(|e| &e.key).collect()
    }

    /// Looks up `key`, promoting it to most-recently-used on a hit.
    pub fn get(&mut self, key: &ImageCacheKey) -> Option<Arc<Image>> {
        if let Some(pos) = self.entries.iter().position(|e| &e.key == key) {
            self.hits += 1;
            if pos != 0 {
                if let Some(entry) = self.entries.remove(pos) {
                    self.entries.push_front(entry);
                }
            }
            return self.entries.front().map(|e| Arc::clone(&e.image));
        }
        self.misses += 1;
        None
    }

    /// Inserts `image` under `key`, evicting least-recently-used entries to stay within both
    /// `max_entries` (<= 2) and `max_bytes`. Returns `false` if the single image exceeds `max_bytes`.
    pub fn insert(&mut self, key: ImageCacheKey, image: Arc<Image>) -> bool {
        let bytes = image.px.len().saturating_mul(std::mem::size_of::<u32>());
        if bytes > self.max_bytes {
            return false;
        }
        // Replacing an existing entry refreshes it in place without counting as an eviction.
        if let Some(pos) = self.entries.iter().position(|e| e.key == key) {
            if let Some(old) = self.entries.remove(pos) {
                self.total_bytes = self.total_bytes.saturating_sub(old.bytes);
            }
        }
        while self.entries.len() >= self.max_entries
            || (!self.entries.is_empty() && self.total_bytes.saturating_add(bytes) > self.max_bytes)
        {
            if let Some(evicted) = self.entries.pop_back() {
                self.total_bytes = self.total_bytes.saturating_sub(evicted.bytes);
                self.evictions += 1;
            }
        }
        self.total_bytes = self.total_bytes.saturating_add(bytes);
        self.entries.push_front(CacheEntry { key, image, bytes });
        true
    }

    /// Returns a cached image or decodes it safely via [`decode_guide_image`] and inserts it into the LRU.
    pub fn get_or_load(
        &mut self,
        path: &Path,
        tier: DecodeTier,
        small_memory: bool,
    ) -> Result<Arc<Image>, ImageDecodeError> {
        let key = ImageCacheKey::new(path.to_path_buf(), tier);
        if let Some(hit) = self.get(&key) {
            return Ok(hit);
        }
        let decoded = Arc::new(decode_guide_image(path, tier, small_memory)?);
        let _ = self.insert(key, Arc::clone(&decoded));
        Ok(decoded)
    }

    /// Drops all cached images immediately (for example when the lower screen turns off or a game exits).
    pub fn clear(&mut self) {
        self.entries.clear();
        self.total_bytes = 0;
    }
}

// ---- Walkthrough document engine --------------------------------------------------------------------------------

/// Heading anchor inside a Markdown walkthrough for `< Sec | Sec >` section navigation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SectionAnchor {
    pub title: String,
    /// 0-based logical line number in the original guide file.
    pub source_line: usize,
    /// Index of the corresponding [`Block::Heading`] inside [`WalkthroughDoc::blocks`].
    pub block_index: usize,
    /// Heading level (`1` = `#`, `2` = `##`, `3` = `###`).
    pub level: u8,
}

/// Parsed walkthrough document: Markdown uses [`crate::manual::parse`] with heading anchors, while
/// plain `.txt` files wrap lazily per source line via [`game_table::wrap_single_line`].
pub struct WalkthroughDoc {
    pub is_markdown: bool,
    pub source_lines: Vec<String>,
    pub blocks: Vec<Block>,
    pub sections: Vec<SectionAnchor>,
    wrap_width: i32,
    wrap_cache: Vec<Option<Vec<WrappedLine>>>,
}

impl WalkthroughDoc {
    /// Builds a [`WalkthroughDoc`] matching the file's [`GuideKind`].
    pub fn from_guide_file(kind: GuideKind, text: &str) -> Self {
        match kind {
            GuideKind::Markdown => Self::from_markdown(text),
            _ => Self::from_plain_text(text),
        }
    }

    /// Builds a plain-text walkthrough with lazy per-line wrapping (0 upfront layout work).
    pub fn from_plain_text(text: &str) -> Self {
        let mut source_lines: Vec<String> = text.split('\n').map(str::to_string).collect();
        if source_lines.is_empty() {
            source_lines.push(String::new());
        }
        let n = source_lines.len();
        WalkthroughDoc {
            is_markdown: false,
            source_lines,
            blocks: Vec::new(),
            sections: Vec::new(),
            wrap_width: 0,
            wrap_cache: vec![None; n],
        }
    }

    /// Parses a Markdown walkthrough once into structured blocks and extracts `#` / `##` section anchors
    /// mapped back to their exact 0-based logical source lines.
    pub fn from_markdown(text: &str) -> Self {
        let mut source_lines: Vec<String> = text.split('\n').map(str::to_string).collect();
        if source_lines.is_empty() {
            source_lines.push(String::new());
        }
        let blocks = manual::parse(text);
        let raw_headings = scan_markdown_heading_lines(&source_lines);
        let mut sections = Vec::new();
        let mut raw_cursor = 0usize;
        for (block_index, block) in blocks.iter().enumerate() {
            if let Block::Heading { level, spans } = block {
                let title: String = spans.iter().map(|s| s.text.as_str()).collect::<String>().trim().to_string();
                let source_line = raw_headings
                    .get(raw_cursor)
                    .copied()
                    .or_else(|| {
                        raw_headings
                            .iter()
                            .skip(raw_cursor)
                            .find(|&&(lvl, _)| lvl == *level)
                            .copied()
                    })
                    .map_or(0, |(_, line)| line);
                if raw_cursor < raw_headings.len() {
                    raw_cursor += 1;
                }
                if *level <= 2 && !title.is_empty() {
                    sections.push(SectionAnchor { title, source_line, block_index, level: *level });
                }
            }
        }
        let n = source_lines.len();
        WalkthroughDoc {
            is_markdown: true,
            source_lines,
            blocks,
            sections,
            wrap_width: 0,
            wrap_cache: vec![None; n],
        }
    }

    pub fn source_line_count(&self) -> usize {
        self.source_lines.len()
    }

    /// Number of source lines currently wrapped in the lazy line cache.
    pub fn cached_wrap_count(&self) -> usize {
        self.wrap_cache.iter().filter(|e| e.is_some()).count()
    }

    /// Wraps a single logical source line on demand, caching the result for `max_width`.
    pub fn wrap_line(
        &mut self,
        source_line: usize,
        max_width: i32,
        measure: &mut impl FnMut(&str) -> i32,
    ) -> &[WrappedLine] {
        let w = max_width.max(1);
        if self.wrap_width != w {
            self.wrap_width = w;
            for slot in &mut self.wrap_cache {
                *slot = None;
            }
        }
        if source_line >= self.source_lines.len() {
            return &[];
        }
        if self.wrap_cache[source_line].is_none() {
            let wrapped = game_table::wrap_single_line(source_line, &self.source_lines[source_line], w, measure);
            self.wrap_cache[source_line] = Some(wrapped);
        }
        self.wrap_cache[source_line].as_deref().unwrap_or(&[])
    }

    /// Returns the previous `#` / `##` section strictly before `current_line`, if any.
    pub fn prev_section(&self, current_line: usize) -> Option<&SectionAnchor> {
        self.sections.iter().rev().find(|s| s.source_line < current_line)
    }

    /// Returns the next `#` / `##` section strictly after `current_line`, if any.
    pub fn next_section(&self, current_line: usize) -> Option<&SectionAnchor> {
        self.sections.iter().find(|s| s.source_line > current_line)
    }
}

/// Scans logical lines of a Markdown file for ATX headings (`#`, `##`, `###`) outside fenced code blocks
/// and HTML comments, returning `(level, 0_based_line)`.
fn scan_markdown_heading_lines(lines: &[String]) -> Vec<(u8, usize)> {
    let mut out = Vec::new();
    let mut in_fence = false;
    let mut in_comment = false;
    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if !in_comment && trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if in_comment {
            if trimmed.contains("-->") {
                in_comment = false;
            }
            continue;
        }
        if trimmed.starts_with("<!--") {
            if !trimmed.contains("-->") {
                in_comment = true;
            }
            continue;
        }
        let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hashes) && trimmed.as_bytes().get(hashes) == Some(&b' ') {
            out.push((hashes as u8, idx));
        }
    }
    out
}

// ---- Fling scroll physics (0 Hz idle) ---------------------------------------------------------------------------

/// Touch fling momentum with exponential decay that cleanly stops to allow 0 Hz idle rendering.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScrollPhysics {
    /// Current scroll velocity in pixels per second.
    pub velocity: f32,
    /// True while a finger is actively dragging.
    pub dragging: bool,
}

impl ScrollPhysics {
    pub fn begin_drag(&mut self) {
        self.dragging = true;
        self.velocity = 0.0;
    }

    pub fn end_drag_with_fling(&mut self, velocity_px_per_sec: f32) {
        self.dragging = false;
        if velocity_px_per_sec.is_finite() && velocity_px_per_sec.abs() >= FLING_STOP_SPEED {
            self.velocity = velocity_px_per_sec.clamp(-8000.0, 8000.0);
        } else {
            self.velocity = 0.0;
        }
    }

    pub fn stop(&mut self) {
        self.dragging = false;
        self.velocity = 0.0;
    }

    /// True while the reader needs animation ticks; false when at 0 Hz idle.
    pub fn is_animating(&self) -> bool {
        self.dragging || self.velocity.abs() >= FLING_STOP_SPEED
    }

    /// Advances momentum by `dt_secs` and returns the pixel displacement for this step.
    pub fn step(&mut self, dt_secs: f32) -> f32 {
        if self.dragging || !dt_secs.is_finite() || dt_secs <= 0.0 || self.velocity.abs() < FLING_STOP_SPEED {
            if !self.dragging && self.velocity.abs() < FLING_STOP_SPEED {
                self.velocity = 0.0;
            }
            return 0.0;
        }
        let dt = dt_secs.min(0.1);
        let delta = self.velocity * dt;
        self.velocity *= (-FLING_FRICTION * dt).exp();
        if self.velocity.abs() < FLING_STOP_SPEED {
            self.velocity = 0.0;
        }
        delta
    }
}

// ---- Unified LiveGuideState -------------------------------------------------------------------------------------

/// Platform-independent reader state machine prepared for both Linux Sway (`power_now`)
/// and Android (`LowerManualView`).
pub struct LiveGuideState {
    pub tabs: Vec<Tab>,
    pub tab: Tab,
    pub maps: Vec<GuideFile>,
    pub map_index: usize,
    pub map_viewport: ImageViewport,
    pub manual_page: usize,
    pub manual_page_count: usize,
    pub manual_viewport: ImageViewport,
    pub guides: Vec<GuideFile>,
    pub guide_index: usize,
    pub guide_line: usize,
    pub guide_subline: usize,
    pub note: String,
    /// True when the player tapped Screen Off on the lower panel (backlight off, state preserved).
    pub screen_off: bool,
    /// True while an asynchronous map or manual page decode is in flight.
    pub pending_decode: bool,
    pub scroll: ScrollPhysics,
    dirty_since_ms: Option<u64>,
    tab_dirty: bool,
    map_dirty: bool,
    manual_dirty: bool,
    guide_dirty: bool,
}

impl LiveGuideState {
    /// Initializes a live reader session from a discovered [`TableBundle`] and known manual page count.
    /// Restores saved v1/v2 bookmarks (tab, active map, map viewport, manual page/viewport, guide position).
    pub fn open(bundle: &TableBundle, manual_page_count: usize) -> Self {
        let mut tabs = Vec::new();
        if !bundle.map_guides.is_empty() {
            tabs.push(Tab::Map);
        }
        if !bundle.text_guides.is_empty() {
            tabs.push(Tab::Guide);
        }
        if bundle.manual.is_some() || manual_page_count > 0 {
            tabs.push(Tab::Manual);
        }
        if !bundle.state.note.trim().is_empty() {
            tabs.push(Tab::Notes);
        }

        let maps = bundle.map_guides.clone();
        let map_index = if maps.is_empty() {
            0
        } else if let Some(saved_map) = bundle.state.active_map.as_deref() {
            maps.iter()
                .position(|m| m.name == saved_map)
                .unwrap_or_else(|| bundle.state.map_index.min(maps.len() - 1))
        } else {
            bundle.state.map_index.min(maps.len() - 1)
        };

        let guides = bundle.text_guides.clone();
        let guide_index = if guides.is_empty() {
            0
        } else if let Some(saved_guide) = bundle.state.active_guide.as_deref() {
            guides.iter().position(|g| g.name == saved_guide).unwrap_or(0)
        } else {
            0
        };

        let manual_page = if manual_page_count > 0 {
            bundle.state.manual_page.min(manual_page_count - 1)
        } else {
            bundle.state.manual_page
        };

        let tab = bundle
            .state
            .active_tab
            .filter(|t| tabs.contains(t))
            .unwrap_or_else(|| tabs.first().copied().unwrap_or(Tab::Notes));

        LiveGuideState {
            tabs,
            tab,
            maps,
            map_index,
            map_viewport: ImageViewport::from_reader_viewport(bundle.state.map_view),
            manual_page,
            manual_page_count,
            manual_viewport: ImageViewport::from_reader_viewport(bundle.state.manual_view),
            guides,
            guide_index,
            guide_line: bundle.state.guide_line,
            guide_subline: bundle.state.guide_subline,
            note: bundle.state.note.clone(),
            screen_off: false,
            pending_decode: false,
            scroll: ScrollPhysics::default(),
            dirty_since_ms: None,
            tab_dirty: false,
            map_dirty: false,
            manual_dirty: false,
            guide_dirty: false,
        }
    }

    /// True when the game has live lower-screen reader content and the panel should stay lit
    /// (`second_screen::power_now` `live_lower` gate).
    pub fn has_live_content(&self) -> bool {
        !self.tabs.is_empty() && !self.screen_off
    }

    /// True only while a gesture, fling decay, or async decode is active (0 Hz idle otherwise).
    pub fn needs_frame(&self) -> bool {
        !self.screen_off && (self.scroll.is_animating() || self.pending_decode)
    }

    pub fn active_map(&self) -> Option<&GuideFile> {
        self.maps.get(self.map_index)
    }

    pub fn active_guide(&self) -> Option<&GuideFile> {
        self.guides.get(self.guide_index)
    }

    fn touch_dirty(&mut self, now_ms: u64) {
        self.dirty_since_ms = Some(now_ms);
    }

    pub fn select_tab(&mut self, tab: Tab, now_ms: u64) -> bool {
        if !self.tabs.contains(&tab) || self.tab == tab {
            return false;
        }
        self.tab = tab;
        self.scroll.stop();
        self.tab_dirty = true;
        self.touch_dirty(now_ms);
        true
    }

    pub fn select_map(&mut self, index: usize, now_ms: u64) -> bool {
        if self.maps.is_empty() {
            return false;
        }
        let clamped = index.min(self.maps.len() - 1);
        if clamped == self.map_index {
            return false;
        }
        self.map_index = clamped;
        self.map_viewport.reset();
        self.map_dirty = true;
        self.touch_dirty(now_ms);
        true
    }

    pub fn next_map(&mut self, now_ms: u64) -> bool {
        if self.maps.len() <= 1 {
            return false;
        }
        let next = (self.map_index + 1) % self.maps.len();
        self.select_map(next, now_ms)
    }

    pub fn prev_map(&mut self, now_ms: u64) -> bool {
        if self.maps.len() <= 1 {
            return false;
        }
        let prev = if self.map_index == 0 { self.maps.len() - 1 } else { self.map_index - 1 };
        self.select_map(prev, now_ms)
    }

    pub fn pinch_map(&mut self, focal_x: f32, focal_y: f32, scale_factor: f32, img: (u32, u32), view: (u32, u32), now_ms: u64) {
        self.map_viewport.zoom_around(focal_x, focal_y, scale_factor, img, view);
        self.map_dirty = true;
        self.touch_dirty(now_ms);
    }

    pub fn pan_map(&mut self, dx: f32, dy: f32, img: (u32, u32), view: (u32, u32), now_ms: u64) {
        self.map_viewport.pan_by(dx, dy, img, view);
        self.map_dirty = true;
        self.touch_dirty(now_ms);
    }

    pub fn double_tap_map(&mut self, focal_x: f32, focal_y: f32, img: (u32, u32), view: (u32, u32), now_ms: u64) {
        self.map_viewport.double_tap_at(focal_x, focal_y, img, view);
        self.map_dirty = true;
        self.touch_dirty(now_ms);
    }

    pub fn step_map_zoom_in(&mut self, img: (u32, u32), view: (u32, u32), now_ms: u64) {
        self.map_viewport.step_zoom_in(img, view);
        self.map_dirty = true;
        self.touch_dirty(now_ms);
    }

    pub fn step_map_zoom_out(&mut self, img: (u32, u32), view: (u32, u32), now_ms: u64) {
        self.map_viewport.step_zoom_out(img, view);
        self.map_dirty = true;
        self.touch_dirty(now_ms);
    }

    pub fn select_manual_page(&mut self, page: usize, now_ms: u64) -> bool {
        if self.manual_page_count == 0 {
            return false;
        }
        let clamped = page.min(self.manual_page_count - 1);
        if clamped == self.manual_page {
            return false;
        }
        self.manual_page = clamped;
        self.manual_viewport.reset();
        self.manual_dirty = true;
        self.touch_dirty(now_ms);
        true
    }

    pub fn pinch_manual(&mut self, focal_x: f32, focal_y: f32, scale_factor: f32, img: (u32, u32), view: (u32, u32), now_ms: u64) {
        self.manual_viewport.zoom_around(focal_x, focal_y, scale_factor, img, view);
        self.manual_dirty = true;
        self.touch_dirty(now_ms);
    }

    pub fn pan_manual(&mut self, dx: f32, dy: f32, img: (u32, u32), view: (u32, u32), now_ms: u64) {
        self.manual_viewport.pan_by(dx, dy, img, view);
        self.manual_dirty = true;
        self.touch_dirty(now_ms);
    }

    pub fn select_guide(&mut self, index: usize, now_ms: u64) -> bool {
        if self.guides.is_empty() {
            return false;
        }
        let clamped = index.min(self.guides.len() - 1);
        if clamped == self.guide_index {
            return false;
        }
        self.guide_index = clamped;
        self.guide_line = 0;
        self.guide_subline = 0;
        self.scroll.stop();
        self.guide_dirty = true;
        self.touch_dirty(now_ms);
        true
    }

    pub fn set_guide_position(&mut self, source_line: usize, subline: usize, now_ms: u64) {
        if self.guide_line != source_line || self.guide_subline != subline {
            self.guide_line = source_line;
            self.guide_subline = subline;
            self.guide_dirty = true;
            self.touch_dirty(now_ms);
        }
    }

    /// Toggles the lower panel off while keeping the exact reading bookmark intact for wake-up.
    pub fn set_screen_off(&mut self, off: bool) {
        self.screen_off = off;
        if off {
            self.scroll.stop();
        }
    }

    /// True when unsaved bookmark edits exist.
    pub fn is_dirty(&self) -> bool {
        self.dirty_since_ms.is_some()
    }

    /// True when dirty changes have rested for at least [`DIRTY_DEBOUNCE_MS`] (no disk writes mid-drag).
    pub fn should_flush(&self, now_ms: u64) -> bool {
        self.dirty_since_ms.is_some_and(|t| now_ms.saturating_sub(t) >= DIRTY_DEBOUNCE_MS)
    }

    /// Produces a selective schema-v2 [`SessionUpdate`] containing only fields changed in this session.
    pub fn session_update(&self) -> SessionUpdate {
        SessionUpdate {
            note: None,
            manual_page: self.manual_dirty.then_some(self.manual_page),
            manual_view: self.manual_dirty.then(|| self.manual_viewport.to_reader_viewport()),
            map_index: self.map_dirty.then_some(self.map_index),
            active_map: self.map_dirty.then(|| self.active_map().map(|m| m.name.clone())),
            map_view: self.map_dirty.then(|| self.map_viewport.to_reader_viewport()),
            guide_line: self.guide_dirty.then_some(self.guide_line),
            guide_subline: self.guide_dirty.then_some(self.guide_subline),
            active_guide: self.guide_dirty.then(|| self.active_guide().map(|g| g.name.clone())),
            active_tab: self.tab_dirty.then_some(self.tab),
        }
    }

    /// Marks all bookmark changes flushed after `game_table::apply_session_update` succeeds.
    pub fn mark_flushed(&mut self) {
        self.dirty_since_ms = None;
        self.tab_dirty = false;
        self.map_dirty = false;
        self.manual_dirty = false;
        self.guide_dirty = false;
    }
}
