//! Lower-screen live map and strategy guide reader UI for dual-screen Linux handhelds (e.g. RG DS Plus).
//!
//! Renders inside the `pocket-ui-second` Wayland window (`no_focus` untouched) while a one-screen game runs
//! on the upper panel:
//! - Top touch bar: tab chips (`Map`, `Guide`, `Manual`, `Notes`), optional `Continue` chip while paused,
//!   and an `Off` button that powers down the lower panel backlight (`bl_power=4`) until woken by touch.
//! - Content viewport: zoomed/panned map or manual page (`ImageViewport`), formatted Markdown or lazy-wrapped
//!   plain-text walkthrough (`WalkthroughDoc`) with `#`/`##` chapter jumps, or scrollable personal notes.
//! - Bottom touch bar: context-sensitive switcher (`< 2 / 4 · Name >`), discrete zoom controls (`- 2.2x +`),
//!   or chapter/page jumps (`< Sec`, `Sec >`, `Prev`, `Next`).
//! - True 0 Hz idle: requests frames only during touch drag, fling decay, or async image/guide decoding.

use std::path::PathBuf;
use std::sync::Arc;

use crate::game_table::{self, GuideKind, Tab, TableBundle};
use crate::gfx::{self, Canvas};
use crate::image::Image;
use crate::live_guide::{DecodeTier, DrawRect, ImageDecodeError, ImageViewport, LiveGuideState, WalkthroughDoc};
use crate::manual::{Block, Span};
use crate::palette;
use crate::text::{Face, Text};
use crate::touch::Phase;
use crate::type_scale;

/// Double-tap timing window in milliseconds.
const DOUBLE_TAP_MS: u64 = 320;
/// Maximum finger travel (in logical pixels) that still counts as a tap.
const TAP_SLOP_PX: f32 = 22.0;
/// Minimum horizontal swipe distance (in logical pixels) to switch maps or manual pages at 1.0x.
const SWIPE_MIN_PX: f32 = 64.0;
/// Touch-friendly button corner radius.
const CHIP_RADIUS: i32 = 10;

/// Interactive touch control painted in the top or bottom bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlId {
    Tab(Tab),
    Continue,
    ScreenOff,
    MapPrev,
    MapNext,
    ZoomOut,
    ZoomIn,
    ZoomReset,
    GuidePrev,
    GuideNext,
    SecPrev,
    SecNext,
    PageUp,
    PageDown,
    ManualPrev,
    ManualNext,
}

/// Screen-space hit target recorded during [`LiveGuideView::paint`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ControlHit {
    pub id: ControlId,
    pub rect: (i32, i32, i32, i32),
}

impl ControlHit {
    fn contains(&self, x: f32, y: f32) -> bool {
        let (rx, ry, rw, rh) = self.rect;
        let (ix, iy) = (x as i32, y as i32);
        ix >= rx && ix < rx + rw && iy >= ry && iy < ry + rh
    }
}

/// Outcome returned by [`LiveGuideView::touch`] to drive repainting, async decode, backlight, and persistence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TouchOutcome {
    /// Touch had no visible effect.
    None,
    /// Visual state changed; repaint the second window.
    Redraw,
    /// Tab, page, or map switched; repaint and persist bookmarks immediately.
    FlushNow,
    /// Active map or manual page changed resolution/index; repaint and trigger async decode + flush.
    NeedDecode,
    /// Player tapped `Off`; flush bookmarks and power down the lower panel backlight.
    ScreenOff,
    /// Player tapped `Continue` while the upper pause menu is open.
    ResumeGame,
}

/// Loaded content state for the active text or Markdown walkthrough file.
pub enum GuideContent {
    Empty,
    Loading,
    Ready(WalkthroughDoc),
    TooLarge,
    Failed,
}

/// Display status of the active map image or manual page image.
#[derive(Clone)]
pub enum ImageStatus {
    Empty,
    Loading,
    Ready(Arc<Image>),
    TooLarge,
    Unsupported,
    Failed,
}

impl ImageStatus {
    pub fn image(&self) -> Option<&Arc<Image>> {
        match self {
            ImageStatus::Ready(img) => Some(img),
            _ => None,
        }
    }

    pub fn from_error(err: ImageDecodeError) -> Self {
        match err {
            ImageDecodeError::TooLarge | ImageDecodeError::PixelLimitExceeded => ImageStatus::TooLarge,
            ImageDecodeError::UnsupportedFormat => ImageStatus::Unsupported,
            ImageDecodeError::SymlinkOrMissing | ImageDecodeError::DecodeFailed => ImageStatus::Failed,
        }
    }
}

/// Visual styling class for a rendered walkthrough line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LineStyle {
    Heading1,
    Heading2,
    Heading3,
    Body,
    Bullet,
    Quote,
    Code,
    TableHeader,
    TableRow,
    Rule,
    Blank,
}

/// One wrapped visual row in a Markdown walkthrough, tagged with its 0-based logical source line.
#[derive(Clone, Debug)]
struct VisualRow {
    source_line: usize,
    style: LineStyle,
    text: String,
}

/// Active touch tracking state for drag, pan, swipe, and double-tap detection.
#[derive(Default)]
struct TouchTracker {
    active: bool,
    down_x: f32,
    down_y: f32,
    last_x: f32,
    last_y: f32,
    down_ms: u64,
    last_ms: u64,
    dragging: bool,
    velocity_y: f32,
    last_tap_ms: u64,
    last_tap_x: f32,
    last_tap_y: f32,
}

/// Complete lower-screen live reader view: pure UI state, hit targets, layout cache, and canvas painter.
pub struct LiveGuideView {
    pub title: String,
    pub state: LiveGuideState,
    pub map_image: ImageStatus,
    pub map_loaded_path: Option<(PathBuf, DecodeTier)>,
    pub manual_pages: Vec<PathBuf>,
    pub manual_image: ImageStatus,
    pub manual_loaded_page: Option<(usize, DecodeTier)>,
    pub guide_content: GuideContent,
    pub guide_loaded_path: Option<PathBuf>,
    pub note_scroll: usize,
    /// Recorded hit boxes from the last [`Self::paint`] call.
    pub hits: Vec<ControlHit>,
    /// Content area `(x, y, w, h)` from the last [`Self::paint`] call.
    pub content_rect: (i32, i32, i32, i32),
    /// Cached Markdown visual rows for `(content_w, font_px, guide_path)`.
    md_rows: Vec<VisualRow>,
    md_cache_key: (i32, u32, Option<PathBuf>),
    /// Sub-row pixel accumulator during smooth touch drag/fling in Guide or Notes.
    scroll_accum_px: f32,
    /// Last painted line step (px) in Guide/Notes for touch-drag line conversion.
    last_line_step: f32,
    /// Last painted visible line count in Guide/Notes.
    last_visible_lines: usize,
    touch: TouchTracker,
}

impl LiveGuideView {
    /// Opens a live reader view from a discovered [`TableBundle`] and optional cached manual page image paths.
    pub fn open(title: &str, bundle: &TableBundle, manual_pages: Vec<PathBuf>) -> Self {
        let mut state = LiveGuideState::open(bundle, manual_pages.len());
        // If maps or guides exist, mark pending decode until the background worker delivers.
        let map_image = match state.active_map() {
            Some(m) if m.too_large => ImageStatus::TooLarge,
            Some(_) => {
                if state.tab == Tab::Map {
                    state.pending_decode = true;
                }
                ImageStatus::Loading
            }
            None => ImageStatus::Empty,
        };
        let manual_image = if !manual_pages.is_empty() {
            if state.tab == Tab::Manual {
                state.pending_decode = true;
            }
            ImageStatus::Loading
        } else {
            ImageStatus::Empty
        };
        let guide_content = match state.active_guide() {
            Some(g) if g.too_large => GuideContent::TooLarge,
            Some(_) => GuideContent::Loading,
            None => GuideContent::Empty,
        };
        LiveGuideView {
            title: title.to_string(),
            state,
            map_image,
            map_loaded_path: None,
            manual_pages,
            manual_image,
            manual_loaded_page: None,
            guide_content,
            guide_loaded_path: None,
            note_scroll: 0,
            hits: Vec::new(),
            content_rect: (0, 0, 0, 0),
            md_rows: Vec::new(),
            md_cache_key: (0, 0, None),
            scroll_accum_px: 0.0,
            last_line_step: 28.0,
            last_visible_lines: 12,
            touch: TouchTracker::default(),
        }
    }

    /// Returns the map image `(path, tier)` currently needed if not yet loaded at that tier.
    pub fn needed_map_decode(&self) -> Option<(PathBuf, DecodeTier)> {
        if self.state.tab != Tab::Map {
            return None;
        }
        let map = self.state.active_map()?;
        if map.too_large {
            return None;
        }
        let tier = DecodeTier::for_zoom(self.state.map_viewport.zoom);
        if self.map_loaded_path.as_ref() == Some(&(map.path.clone(), tier)) {
            return None;
        }
        Some((map.path.clone(), tier))
    }

    /// Returns the manual page `(page_index, path, tier)` currently needed if not yet loaded.
    pub fn needed_manual_decode(&self) -> Option<(usize, PathBuf, DecodeTier)> {
        if self.state.tab != Tab::Manual {
            return None;
        }
        let path = self.manual_pages.get(self.state.manual_page)?;
        let tier = DecodeTier::for_zoom(self.state.manual_viewport.zoom);
        if self.manual_loaded_page == Some((self.state.manual_page, tier)) {
            return None;
        }
        Some((self.state.manual_page, path.clone(), tier))
    }

    /// Returns the guide file `(path, kind)` currently needed if not yet loaded.
    pub fn needed_guide_load(&self) -> Option<(PathBuf, GuideKind)> {
        if self.state.tab != Tab::Guide {
            return None;
        }
        let g = self.state.active_guide()?;
        if g.too_large {
            return None;
        }
        if self.guide_loaded_path.as_ref() == Some(&g.path) {
            return None;
        }
        Some((g.path.clone(), g.kind))
    }

    /// Applies an asynchronously decoded map image if it still matches the active map.
    pub fn deliver_map_image(&mut self, path: &PathBuf, tier: DecodeTier, result: Result<Arc<Image>, ImageDecodeError>) {
        let Some(active) = self.state.active_map() else { return };
        if &active.path != path {
            return;
        }
        self.map_loaded_path = Some((path.clone(), tier));
        self.map_image = match result {
            Ok(img) => ImageStatus::Ready(img),
            Err(err) => ImageStatus::from_error(err),
        };
        self.state.pending_decode = false;
    }

    /// Applies an asynchronously decoded manual page image if it still matches the active page.
    pub fn deliver_manual_image(&mut self, page: usize, tier: DecodeTier, result: Result<Arc<Image>, ImageDecodeError>) {
        if page != self.state.manual_page {
            return;
        }
        self.manual_loaded_page = Some((page, tier));
        self.manual_image = match result {
            Ok(img) => ImageStatus::Ready(img),
            Err(err) => ImageStatus::from_error(err),
        };
        self.state.pending_decode = false;
    }

    /// Applies an asynchronously loaded walkthrough document if it still matches the active guide file.
    pub fn deliver_guide_doc(&mut self, path: &PathBuf, doc: Result<WalkthroughDoc, bool>) {
        let Some(active) = self.state.active_guide() else { return };
        if &active.path != path {
            return;
        }
        self.guide_loaded_path = Some(path.clone());
        self.md_rows.clear();
        self.md_cache_key = (0, 0, None);
        self.guide_content = match doc {
            Ok(d) => {
                let max_line = d.source_line_count().saturating_sub(1);
                if self.state.guide_line > max_line {
                    self.state.guide_line = max_line;
                    self.state.guide_subline = 0;
                }
                GuideContent::Ready(d)
            }
            Err(true) => GuideContent::TooLarge,
            Err(false) => GuideContent::Failed,
        };
        self.state.pending_decode = false;
    }

    /// Advances active fling scrolling by `dt_secs`; returns `true` if the viewport moved and needs a redraw.
    pub fn tick_fling(&mut self, dt_secs: f32, now_ms: u64) -> bool {
        if !self.state.scroll.is_animating() {
            return false;
        }
        let dy = self.state.scroll.step(dt_secs);
        if dy.abs() < 0.01 {
            return false;
        }
        self.apply_scroll_px(dy, now_ms)
    }

    /// Handles a touch event in logical canvas coordinates `(x, y)` at monotonic timestamp `now_ms`.
    pub fn touch(&mut self, phase: Phase, x: f32, y: f32, now_ms: u64) -> TouchOutcome {
        match phase {
            Phase::Down => {
                self.touch.active = true;
                self.touch.down_x = x;
                self.touch.down_y = y;
                self.touch.last_x = x;
                self.touch.last_y = y;
                self.touch.down_ms = now_ms;
                self.touch.last_ms = now_ms;
                self.touch.dragging = false;
                self.touch.velocity_y = 0.0;
                if self.in_content(x, y) && matches!(self.state.tab, Tab::Guide | Tab::Notes) {
                    self.state.scroll.begin_drag();
                }
                TouchOutcome::None
            }
            Phase::Move => {
                if !self.touch.active {
                    return TouchOutcome::None;
                }
                let dx = x - self.touch.last_x;
                let dy = y - self.touch.last_y;
                let dt_ms = now_ms.saturating_sub(self.touch.last_ms).max(1);
                if (x - self.touch.down_x).hypot(y - self.touch.down_y) > TAP_SLOP_PX {
                    self.touch.dragging = true;
                }
                self.touch.last_x = x;
                self.touch.last_y = y;
                self.touch.last_ms = now_ms;

                if !self.touch.dragging {
                    return TouchOutcome::None;
                }
                match self.state.tab {
                    Tab::Map => {
                        if self.state.map_viewport.is_zoomed() {
                            if let Some((img_s, view_s)) = self.active_image_and_view_sizes() {
                                self.state.pan_map(dx, dy, img_s, view_s, now_ms);
                                return TouchOutcome::Redraw;
                            }
                        }
                        TouchOutcome::None
                    }
                    Tab::Manual => {
                        if self.state.manual_viewport.is_zoomed() {
                            if let Some((img_s, view_s)) = self.active_image_and_view_sizes() {
                                self.state.pan_manual(dx, dy, img_s, view_s, now_ms);
                                return TouchOutcome::Redraw;
                            }
                        }
                        TouchOutcome::None
                    }
                    Tab::Guide | Tab::Notes => {
                        let inst_v = (-dy) * (1000.0 / dt_ms as f32);
                        self.touch.velocity_y = self.touch.velocity_y * 0.5 + inst_v * 0.5;
                        if self.apply_scroll_px(-dy, now_ms) {
                            TouchOutcome::Redraw
                        } else {
                            TouchOutcome::None
                        }
                    }
                    Tab::Phone => TouchOutcome::None,
                }
            }
            Phase::Up => {
                if !self.touch.active {
                    return TouchOutcome::None;
                }
                self.touch.active = false;
                let total_dx = x - self.touch.down_x;
                let total_dy = y - self.touch.down_y;
                let dragging = self.touch.dragging;

                if !dragging {
                    self.state.scroll.stop();
                    if let Some(hit) = self.hits.iter().copied().find(|h| h.contains(x, y)) {
                        self.touch.last_tap_ms = 0;
                        return self.activate_control(hit.id, now_ms);
                    }
                    if self.in_content(x, y) && matches!(self.state.tab, Tab::Map | Tab::Manual) {
                        let is_double = self.touch.last_tap_ms > 0
                            && now_ms.saturating_sub(self.touch.last_tap_ms) <= DOUBLE_TAP_MS
                            && (x - self.touch.last_tap_x).hypot(y - self.touch.last_tap_y) <= TAP_SLOP_PX * 2.5;
                        if is_double {
                            self.touch.last_tap_ms = 0;
                            return self.double_tap_content(x, y, now_ms);
                        }
                        self.touch.last_tap_ms = now_ms;
                        self.touch.last_tap_x = x;
                        self.touch.last_tap_y = y;
                    }
                    return TouchOutcome::None;
                }

                // Drag lifted: swipe switches map/manual page at 1.0x, zoomed drag refreshes debounce at lift,
                // or starts fling decay in Guide/Notes.
                match self.state.tab {
                    Tab::Map if self.state.map_viewport.is_zoomed() => {
                        if let Some((img_s, view_s)) = self.active_image_and_view_sizes() {
                            self.state.pan_map(0.0, 0.0, img_s, view_s, now_ms);
                        }
                        TouchOutcome::None
                    }
                    Tab::Manual if self.state.manual_viewport.is_zoomed() => {
                        if let Some((img_s, view_s)) = self.active_image_and_view_sizes() {
                            self.state.pan_manual(0.0, 0.0, img_s, view_s, now_ms);
                        }
                        TouchOutcome::None
                    }
                    Tab::Map if !self.state.map_viewport.is_zoomed() => {
                        if total_dx.abs() >= SWIPE_MIN_PX && total_dx.abs() > total_dy.abs() * 1.4 {
                            let moved = if total_dx < 0.0 {
                                self.state.next_map(now_ms)
                            } else {
                                self.state.prev_map(now_ms)
                            };
                            if moved {
                                self.invalidate_map_image();
                                return TouchOutcome::NeedDecode;
                            }
                        }
                        TouchOutcome::None
                    }
                    Tab::Manual if !self.state.manual_viewport.is_zoomed() => {
                        if total_dx.abs() >= SWIPE_MIN_PX && total_dx.abs() > total_dy.abs() * 1.4 {
                            let target = if total_dx < 0.0 {
                                self.state.manual_page.saturating_add(1)
                            } else {
                                self.state.manual_page.saturating_sub(1)
                            };
                            if self.state.select_manual_page(target, now_ms) {
                                self.invalidate_manual_image();
                                return TouchOutcome::NeedDecode;
                            }
                        }
                        TouchOutcome::None
                    }
                    Tab::Guide | Tab::Notes => {
                        self.state.scroll.end_drag_with_fling(self.touch.velocity_y);
                        if self.state.scroll.is_animating() {
                            TouchOutcome::Redraw
                        } else {
                            TouchOutcome::None
                        }
                    }
                    _ => TouchOutcome::None,
                }
            }
        }
    }

    /// Cancels an active touch gesture cleanly (e.g. on surface loss or focus change).
    pub fn cancel_touch(&mut self) {
        self.touch.active = false;
        self.touch.dragging = false;
        self.state.scroll.stop();
    }

    fn in_content(&self, x: f32, y: f32) -> bool {
        let (cx, cy, cw, ch) = self.content_rect;
        let (ix, iy) = (x as i32, y as i32);
        cw > 0 && ch > 0 && ix >= cx && ix < cx + cw && iy >= cy && iy < cy + ch
    }

    fn active_image_and_view_sizes(&self) -> Option<((u32, u32), (u32, u32))> {
        let (_, _, cw, ch) = self.content_rect;
        if cw <= 0 || ch <= 0 {
            return None;
        }
        let img = match self.state.tab {
            Tab::Map => self.map_image.image()?,
            Tab::Manual => self.manual_image.image()?,
            _ => return None,
        };
        Some(((img.w, img.h), (cw as u32, ch as u32)))
    }

    fn double_tap_content(&mut self, x: f32, y: f32, now_ms: u64) -> TouchOutcome {
        let Some((img_s, view_s)) = self.active_image_and_view_sizes() else {
            return TouchOutcome::None;
        };
        let lx = x - self.content_rect.0 as f32;
        let ly = y - self.content_rect.1 as f32;
        match self.state.tab {
            Tab::Map => {
                let prev_tier = DecodeTier::for_zoom(self.state.map_viewport.zoom);
                self.state.double_tap_map(lx, ly, img_s, view_s, now_ms);
                let next_tier = DecodeTier::for_zoom(self.state.map_viewport.zoom);
                if next_tier != prev_tier {
                    TouchOutcome::NeedDecode
                } else {
                    TouchOutcome::Redraw
                }
            }
            Tab::Manual => {
                let prev_tier = DecodeTier::for_zoom(self.state.manual_viewport.zoom);
                self.state.manual_viewport.double_tap_at(lx, ly, img_s, view_s);
                self.state.pan_manual(0.0, 0.0, img_s, view_s, now_ms);
                let next_tier = DecodeTier::for_zoom(self.state.manual_viewport.zoom);
                if next_tier != prev_tier {
                    TouchOutcome::NeedDecode
                } else {
                    TouchOutcome::Redraw
                }
            }
            _ => TouchOutcome::None,
        }
    }

    fn invalidate_map_image(&mut self) {
        self.map_loaded_path = None;
        self.map_image = match self.state.active_map() {
            Some(m) if m.too_large => ImageStatus::TooLarge,
            Some(_) => {
                self.state.pending_decode = true;
                ImageStatus::Loading
            }
            None => ImageStatus::Empty,
        };
    }

    fn invalidate_manual_image(&mut self) {
        self.manual_loaded_page = None;
        if self.manual_pages.get(self.state.manual_page).is_some() {
            self.state.pending_decode = true;
            self.manual_image = ImageStatus::Loading;
        } else {
            self.manual_image = ImageStatus::Empty;
        }
    }

    fn invalidate_guide_doc(&mut self) {
        self.guide_loaded_path = None;
        self.md_rows.clear();
        self.md_cache_key = (0, 0, None);
        self.scroll_accum_px = 0.0;
        self.guide_content = match self.state.active_guide() {
            Some(g) if g.too_large => GuideContent::TooLarge,
            Some(_) => {
                self.state.pending_decode = true;
                GuideContent::Loading
            }
            None => GuideContent::Empty,
        };
    }

    /// Executes a tapped toolbar control and returns the resulting [`TouchOutcome`].
    pub fn activate_control(&mut self, id: ControlId, now_ms: u64) -> TouchOutcome {
        match id {
            ControlId::Tab(t) => {
                if self.state.select_tab(t, now_ms) {
                    self.scroll_accum_px = 0.0;
                    if self.needed_map_decode().is_some()
                        || self.needed_manual_decode().is_some()
                        || self.needed_guide_load().is_some()
                    {
                        self.state.pending_decode = true;
                        TouchOutcome::NeedDecode
                    } else {
                        TouchOutcome::FlushNow
                    }
                } else {
                    TouchOutcome::None
                }
            }
            ControlId::Continue => TouchOutcome::ResumeGame,
            ControlId::ScreenOff => {
                self.state.set_screen_off(true);
                TouchOutcome::ScreenOff
            }
            ControlId::MapPrev => {
                if self.state.prev_map(now_ms) {
                    self.invalidate_map_image();
                    TouchOutcome::NeedDecode
                } else {
                    TouchOutcome::None
                }
            }
            ControlId::MapNext => {
                if self.state.next_map(now_ms) {
                    self.invalidate_map_image();
                    TouchOutcome::NeedDecode
                } else {
                    TouchOutcome::None
                }
            }
            ControlId::ZoomIn => self.step_zoom(true, now_ms),
            ControlId::ZoomOut => self.step_zoom(false, now_ms),
            ControlId::ZoomReset => {
                match self.state.tab {
                    Tab::Map if self.state.map_viewport.is_zoomed() => {
                        self.state.map_viewport.reset();
                        if let Some((img_s, view_s)) = self.active_image_and_view_sizes() {
                            self.state.pan_map(0.0, 0.0, img_s, view_s, now_ms);
                        }
                        TouchOutcome::FlushNow
                    }
                    Tab::Manual if self.state.manual_viewport.is_zoomed() => {
                        self.state.manual_viewport.reset();
                        if let Some((img_s, view_s)) = self.active_image_and_view_sizes() {
                            self.state.pan_manual(0.0, 0.0, img_s, view_s, now_ms);
                        }
                        TouchOutcome::FlushNow
                    }
                    _ => TouchOutcome::None,
                }
            }
            ControlId::ManualPrev => {
                let to = self.state.manual_page.saturating_sub(1);
                if self.state.select_manual_page(to, now_ms) {
                    self.invalidate_manual_image();
                    TouchOutcome::NeedDecode
                } else {
                    TouchOutcome::None
                }
            }
            ControlId::ManualNext => {
                let to = self.state.manual_page.saturating_add(1);
                if self.state.select_manual_page(to, now_ms) {
                    self.invalidate_manual_image();
                    TouchOutcome::NeedDecode
                } else {
                    TouchOutcome::None
                }
            }
            ControlId::GuidePrev => {
                if self.state.guides.len() > 1 {
                    let prev = if self.state.guide_index == 0 {
                        self.state.guides.len() - 1
                    } else {
                        self.state.guide_index - 1
                    };
                    if self.state.select_guide(prev, now_ms) {
                        self.invalidate_guide_doc();
                        return TouchOutcome::NeedDecode;
                    }
                }
                TouchOutcome::None
            }
            ControlId::GuideNext => {
                if self.state.guides.len() > 1 {
                    let next = (self.state.guide_index + 1) % self.state.guides.len();
                    if self.state.select_guide(next, now_ms) {
                        self.invalidate_guide_doc();
                        return TouchOutcome::NeedDecode;
                    }
                }
                TouchOutcome::None
            }
            ControlId::SecPrev => {
                let target = match &self.guide_content {
                    GuideContent::Ready(doc) => doc.prev_section(self.state.guide_line).map(|s| s.source_line),
                    _ => None,
                };
                if let Some(line) = target {
                    self.state.set_guide_position(line, 0, now_ms);
                    self.scroll_accum_px = 0.0;
                    TouchOutcome::FlushNow
                } else {
                    TouchOutcome::None
                }
            }
            ControlId::SecNext => {
                let target = match &self.guide_content {
                    GuideContent::Ready(doc) => doc.next_section(self.state.guide_line).map(|s| s.source_line),
                    _ => None,
                };
                if let Some(line) = target {
                    self.state.set_guide_position(line, 0, now_ms);
                    self.scroll_accum_px = 0.0;
                    TouchOutcome::FlushNow
                } else {
                    TouchOutcome::None
                }
            }
            ControlId::PageUp => {
                let step = self.last_visible_lines.saturating_sub(2).max(1) as isize;
                if self.step_lines(-step, now_ms) {
                    TouchOutcome::Redraw
                } else {
                    TouchOutcome::None
                }
            }
            ControlId::PageDown => {
                let step = self.last_visible_lines.saturating_sub(2).max(1) as isize;
                if self.step_lines(step, now_ms) {
                    TouchOutcome::Redraw
                } else {
                    TouchOutcome::None
                }
            }
        }
    }

    fn step_zoom(&mut self, zoom_in: bool, now_ms: u64) -> TouchOutcome {
        let Some((img_s, view_s)) = self.active_image_and_view_sizes() else {
            return TouchOutcome::None;
        };
        match self.state.tab {
            Tab::Map => {
                let before = self.state.map_viewport.zoom;
                let prev_tier = DecodeTier::for_zoom(before);
                if zoom_in {
                    self.state.step_map_zoom_in(img_s, view_s, now_ms);
                } else {
                    self.state.step_map_zoom_out(img_s, view_s, now_ms);
                }
                if (self.state.map_viewport.zoom - before).abs() < 0.001 {
                    return TouchOutcome::None;
                }
                if DecodeTier::for_zoom(self.state.map_viewport.zoom) != prev_tier {
                    TouchOutcome::NeedDecode
                } else {
                    TouchOutcome::Redraw
                }
            }
            Tab::Manual => {
                let before = self.state.manual_viewport.zoom;
                let prev_tier = DecodeTier::for_zoom(before);
                if zoom_in {
                    self.state.manual_viewport.step_zoom_in(img_s, view_s);
                } else {
                    self.state.manual_viewport.step_zoom_out(img_s, view_s);
                }
                if (self.state.manual_viewport.zoom - before).abs() < 0.001 {
                    return TouchOutcome::None;
                }
                self.state.pan_manual(0.0, 0.0, img_s, view_s, now_ms);
                if DecodeTier::for_zoom(self.state.manual_viewport.zoom) != prev_tier {
                    TouchOutcome::NeedDecode
                } else {
                    TouchOutcome::Redraw
                }
            }
            _ => TouchOutcome::None,
        }
    }

    fn apply_scroll_px(&mut self, delta_px: f32, now_ms: u64) -> bool {
        let step = self.last_line_step.max(12.0);
        self.scroll_accum_px += delta_px;
        let lines = (self.scroll_accum_px / step).trunc() as isize;
        if lines == 0 {
            return false;
        }
        self.scroll_accum_px -= (lines as f32) * step;
        let moved = self.step_lines(lines, now_ms);
        if !moved {
            self.scroll_accum_px = 0.0;
            self.state.scroll.stop();
        }
        moved
    }

    fn step_lines(&mut self, delta: isize, now_ms: u64) -> bool {
        match self.state.tab {
            Tab::Notes => {
                let before = self.note_scroll;
                self.note_scroll = if delta < 0 {
                    self.note_scroll.saturating_sub(delta.unsigned_abs())
                } else {
                    self.note_scroll.saturating_add(delta as usize)
                };
                self.note_scroll != before
            }
            Tab::Guide => {
                let GuideContent::Ready(doc) = &self.guide_content else { return false };
                if doc.is_markdown && !self.md_rows.is_empty() {
                    let cur = self.md_row_index_for_source_line(self.state.guide_line);
                    let max_top = self.md_rows.len().saturating_sub(self.last_visible_lines.max(1));
                    let next = if delta < 0 {
                        cur.saturating_sub(delta.unsigned_abs())
                    } else {
                        cur.saturating_add(delta as usize).min(max_top)
                    };
                    if next == cur {
                        return false;
                    }
                    let src = self.md_rows[next].source_line;
                    let sub = next.saturating_sub(self.md_first_row_of(src));
                    self.state.set_guide_position(src, sub, now_ms);
                    true
                } else {
                    let max_line = doc.source_line_count().saturating_sub(1);
                    let before = (self.state.guide_line, self.state.guide_subline);
                    let next_line = if delta < 0 {
                        self.state.guide_line.saturating_sub(delta.unsigned_abs())
                    } else {
                        self.state.guide_line.saturating_add(delta as usize).min(max_line)
                    };
                    if (next_line, 0) != before {
                        self.state.set_guide_position(next_line, 0, now_ms);
                        true
                    } else {
                        false
                    }
                }
            }
            _ => false,
        }
    }

    fn md_first_row_of(&self, source_line: usize) -> usize {
        self.md_rows.iter().position(|r| r.source_line >= source_line).unwrap_or(0)
    }

    fn md_row_index_for_source_line(&self, source_line: usize) -> usize {
        let base = self.md_first_row_of(source_line);
        let idx = base.saturating_add(self.state.guide_subline);
        idx.min(self.md_rows.len().saturating_sub(1))
    }

    // ---- Painting -----------------------------------------------------------------------------------------------

    /// Paints the complete lower-screen live reader into `c` and updates `self.hits` and `self.content_rect`.
    /// Always runs in the active theme's dark palette so Light appearance never flashes bright beside a game.
    pub fn paint(&mut self, c: &mut Canvas, text: &mut Text, paused: bool) {
        palette::scoped(0, || self.paint_dark(c, text, paused));
    }

    fn paint_dark(&mut self, c: &mut Canvas, text: &mut Text, paused: bool) {
        self.hits.clear();
        let pal = palette::pal();
        let bg = pal.void;
        let bar_bg = gfx::mix(pal.void, pal.spine, 180);
        let border = gfx::mix(pal.spine, pal.chalk, 55);
        c.clear(bg);

        let (w, h) = (c.w, c.h);
        if w < 120 || h < 120 {
            return;
        }
        let side = (w / 48).clamp(12, 28);
        let top_h = (type_scale::px(22) as i32 + 26).clamp(48, (h / 7).max(52));
        let bot_h = (type_scale::px(20) as i32 + 24).clamp(44, (h / 8).max(48));

        // Top bar background + subtle divider.
        c.rect(0, 0, w, top_h, bar_bg);
        c.rect(0, top_h - 1, w, 1, border);
        self.paint_top_bar(c, text, paused, side, top_h);

        // Bottom bar background + subtle divider.
        let bot_y = h - bot_h;
        c.rect(0, bot_y, w, bot_h, bar_bg);
        c.rect(0, bot_y, w, 1, border);

        // Main content viewport.
        let pad_v = 8;
        let cx = side;
        let cy = top_h + pad_v;
        let cw = (w - 2 * side).max(1);
        let ch = (bot_y - top_h - 2 * pad_v).max(1);
        self.content_rect = (cx, cy, cw, ch);

        match self.state.tab {
            Tab::Map => {
                let vp = self.state.map_viewport;
                let status = self.map_image.clone();
                Self::paint_image_viewport(c, text, self.content_rect, &status, vp, true);
            }
            Tab::Manual => {
                let vp = self.state.manual_viewport;
                let status = self.manual_image.clone();
                Self::paint_image_viewport(c, text, self.content_rect, &status, vp, false);
            }
            Tab::Guide => self.paint_guide_body(c, text, self.content_rect),
            Tab::Notes => self.paint_notes_body(c, text, self.content_rect),
            Tab::Phone => {}
        }

        self.paint_bottom_bar(c, text, side, bot_y, bot_h);
    }

    fn paint_top_bar(&mut self, c: &mut Canvas, text: &mut Text, paused: bool, side: i32, top_h: i32) {
        let pal = palette::pal();
        let mut items: Vec<(ControlId, String, bool, bool)> = Vec::new();
        for &tab in &self.state.tabs {
            let label = short_tab_label(tab, text);
            items.push((ControlId::Tab(tab), label, tab == self.state.tab, false));
        }
        if paused {
            items.push((ControlId::Continue, text.translated("Continue").to_string(), false, true));
        }
        items.push((ControlId::ScreenOff, text.translated("Off").to_string(), false, false));

        // Fit all top-bar chips cleanly into `w - 2 * side` without clipping even on 640x480 Large text.
        let avail_w = (c.w - 2 * side).max(80);
        let gap_base = 10;
        let pad_x_base = 16;
        let mut design_px = 20u32;
        let mut chip_widths = Vec::with_capacity(items.len());
        let mut pad_x = pad_x_base;
        let mut gap = gap_base;
        loop {
            chip_widths.clear();
            let mut total = 0i32;
            for (i, (_, label, _, _)) in items.iter().enumerate() {
                let tw = as_is(text, |t| t.width(Face::Body, design_px, label));
                let cw = (tw + 2 * pad_x).max(46);
                chip_widths.push(cw);
                total += cw;
                if i + 1 < items.len() {
                    total += gap;
                }
            }
            if total <= avail_w || design_px <= 11 {
                break;
            }
            design_px = design_px.saturating_sub(1);
            pad_x = (pad_x_base * design_px as i32 / 20).max(8);
            gap = (gap_base * design_px as i32 / 20).max(5);
        }

        let chip_h = (top_h - 14).clamp(32, top_h - 6);
        let chip_y = (top_h - chip_h) / 2;

        // Left-align tab chips; right-align Continue (if paused) and Off.
        let right_count = if paused { 2 } else { 1 };
        let left_count = items.len().saturating_sub(right_count);

        let mut x = side;
        for i in 0..left_count {
            let (id, ref label, selected, _) = items[i];
            let cw = chip_widths[i];
            self.paint_chip(c, text, (x, chip_y, cw, chip_h), label, design_px, selected, false);
            self.hits.push(ControlHit { id, rect: (x, chip_y, cw, chip_h) });
            x += cw + gap;
        }

        let mut rx = c.w - side;
        for i in (left_count..items.len()).rev() {
            let (id, ref label, selected, accent_fill) = items[i];
            let cw = chip_widths[i];
            rx -= cw;
            self.paint_chip(c, text, (rx, chip_y, cw, chip_h), label, design_px, selected || accent_fill, id == ControlId::ScreenOff);
            self.hits.push(ControlHit { id, rect: (rx, chip_y, cw, chip_h) });
            rx -= gap;
        }
        let _ = pal;
    }

    fn paint_bottom_bar(&mut self, c: &mut Canvas, text: &mut Text, side: i32, bot_y: i32, bot_h: i32) {
        let pal = palette::pal();
        let btn_h = (bot_h - 12).clamp(30, bot_h - 6);
        let btn_y = bot_y + (bot_h - btn_h) / 2;
        let design_px = if c.w <= 720 { 16 } else { 18 };
        let gap = 8;

        match self.state.tab {
            Tab::Map => {
                // Right side: [ - ] [ 1.0x ] [ + ]
                let zoom_label = format!("{:.1}x", self.state.map_viewport.zoom);
                let z_w = (as_is(text, |t| t.width(Face::Body, design_px, &zoom_label)) + 22).max(60);
                let step_w = 46;
                let mut rx = c.w - side;

                rx -= step_w;
                let plus_rect = (rx, btn_y, step_w, btn_h);
                self.paint_chip(c, text, plus_rect, "+", design_px, false, false);
                self.hits.push(ControlHit { id: ControlId::ZoomIn, rect: plus_rect });
                rx -= gap;

                rx -= z_w;
                let z_rect = (rx, btn_y, z_w, btn_h);
                self.paint_chip(c, text, z_rect, &zoom_label, design_px, self.state.map_viewport.is_zoomed(), false);
                self.hits.push(ControlHit { id: ControlId::ZoomReset, rect: z_rect });
                rx -= gap;

                rx -= step_w;
                let minus_rect = (rx, btn_y, step_w, btn_h);
                self.paint_chip(c, text, minus_rect, "-", design_px, false, false);
                self.hits.push(ControlHit { id: ControlId::ZoomOut, rect: minus_rect });

                // Left side: optional [ < ] label [ > ]
                let left_limit = rx - gap - side;
                let mut lx = side;
                let multi = self.state.maps.len() > 1;
                if multi {
                    let prev_r = (lx, btn_y, step_w, btn_h);
                    self.paint_chip(c, text, prev_r, "<", design_px, false, false);
                    self.hits.push(ControlHit { id: ControlId::MapPrev, rect: prev_r });
                    lx += step_w + gap;
                }
                let next_reserve = if multi { step_w + gap } else { 0 };
                let label_w = (left_limit - (lx - side) - next_reserve).max(40);
                let map_label = self
                    .state
                    .active_map()
                    .map(|m| {
                        let nice = clean_file_label(&m.name);
                        if multi {
                            format!("{} / {}  {}", self.state.map_index + 1, self.state.maps.len(), nice)
                        } else {
                            nice
                        }
                    })
                    .unwrap_or_default();
                let fitted = as_is(text, |t| t.fit_name(Face::Body, design_px, &map_label, label_w));
                let tw = as_is(text, |t| t.width(Face::Body, design_px, &fitted));
                let baseline = btn_y + (btn_h + type_scale::px(design_px) as i32 * 3 / 4) / 2;
                as_is(text, |t| t.draw(c, Face::Body, design_px, lx, baseline, pal.chalk, &fitted));
                if multi {
                    let nx = (lx + tw.min(label_w) + gap + 6).min(rx - gap - step_w);
                    let next_r = (nx, btn_y, step_w, btn_h);
                    self.paint_chip(c, text, next_r, ">", design_px, false, false);
                    self.hits.push(ControlHit { id: ControlId::MapNext, rect: next_r });
                }
            }
            Tab::Manual => {
                let zoom_label = format!("{:.1}x", self.state.manual_viewport.zoom);
                let z_w = (as_is(text, |t| t.width(Face::Body, design_px, &zoom_label)) + 22).max(60);
                let step_w = 46;
                let mut rx = c.w - side;

                rx -= step_w;
                let plus_rect = (rx, btn_y, step_w, btn_h);
                self.paint_chip(c, text, plus_rect, "+", design_px, false, false);
                self.hits.push(ControlHit { id: ControlId::ZoomIn, rect: plus_rect });
                rx -= gap;

                rx -= z_w;
                let z_rect = (rx, btn_y, z_w, btn_h);
                self.paint_chip(c, text, z_rect, &zoom_label, design_px, self.state.manual_viewport.is_zoomed(), false);
                self.hits.push(ControlHit { id: ControlId::ZoomReset, rect: z_rect });
                rx -= gap;

                rx -= step_w;
                let minus_rect = (rx, btn_y, step_w, btn_h);
                self.paint_chip(c, text, minus_rect, "-", design_px, false, false);
                self.hits.push(ControlHit { id: ControlId::ZoomOut, rect: minus_rect });

                let mut lx = side;
                let count = self.state.manual_page_count;
                let multi = count > 1;
                if multi {
                    let prev_r = (lx, btn_y, step_w, btn_h);
                    self.paint_chip(c, text, prev_r, "<", design_px, false, false);
                    self.hits.push(ControlHit { id: ControlId::ManualPrev, rect: prev_r });
                    lx += step_w + gap;
                }
                let page_word = text.translated("Page").to_string();
                let page_label = if count > 0 {
                    format!("{page_word} {} / {count}", self.state.manual_page + 1)
                } else {
                    String::new()
                };
                let pw = as_is(text, |t| t.width(Face::Body, design_px, &page_label));
                let max_lw = (rx - gap - lx - if multi { step_w + gap } else { 0 }).max(40);
                let fitted = as_is(text, |t| t.fit_name(Face::Body, design_px, &page_label, max_lw));
                let baseline = btn_y + (btn_h + type_scale::px(design_px) as i32 * 3 / 4) / 2;
                as_is(text, |t| t.draw(c, Face::Body, design_px, lx, baseline, pal.chalk, &fitted));
                if multi {
                    let nx = (lx + pw.min(max_lw) + gap).min(rx - gap - step_w);
                    let next_r = (nx, btn_y, step_w, btn_h);
                    self.paint_chip(c, text, next_r, ">", design_px, false, false);
                    self.hits.push(ControlHit { id: ControlId::ManualNext, rect: next_r });
                }
            }
            Tab::Guide => {
                let has_sections = matches!(&self.guide_content, GuideContent::Ready(d) if !d.sections.is_empty());
                let step_w = 44;
                let mut rx = c.w - side;

                // Right-aligned page buttons + optional chapter jumps.
                rx -= step_w;
                let down_r = (rx, btn_y, step_w, btn_h);
                self.paint_chip(c, text, down_r, "v", design_px, false, false);
                self.hits.push(ControlHit { id: ControlId::PageDown, rect: down_r });
                rx -= gap;

                rx -= step_w;
                let up_r = (rx, btn_y, step_w, btn_h);
                self.paint_chip(c, text, up_r, "^", design_px, false, false);
                self.hits.push(ControlHit { id: ControlId::PageUp, rect: up_r });
                rx -= gap;

                if has_sections {
                    let sec_next_txt = text.translated("Next section").to_string();
                    let sec_prev_txt = text.translated("Prev section").to_string();
                    let compact_next = if c.w < 900 { "Sec >".to_string() } else { format!("{sec_next_txt} >") };
                    let compact_prev = if c.w < 900 { "< Sec".to_string() } else { format!("< {sec_prev_txt}") };
                    let nw = (as_is(text, |t| t.width(Face::Body, design_px, &compact_next)) + 20).max(76);
                    let pw = (as_is(text, |t| t.width(Face::Body, design_px, &compact_prev)) + 20).max(76);

                    rx -= nw;
                    let sn_r = (rx, btn_y, nw, btn_h);
                    self.paint_chip(c, text, sn_r, &compact_next, design_px, false, false);
                    self.hits.push(ControlHit { id: ControlId::SecNext, rect: sn_r });
                    rx -= gap;

                    rx -= pw;
                    let sp_r = (rx, btn_y, pw, btn_h);
                    self.paint_chip(c, text, sp_r, &compact_prev, design_px, false, false);
                    self.hits.push(ControlHit { id: ControlId::SecPrev, rect: sp_r });
                    rx -= gap;
                }

                // Left side: guide file switcher or clean file title + line indicator.
                let mut lx = side;
                let multi = self.state.guides.len() > 1;
                if multi {
                    let pr = (lx, btn_y, step_w, btn_h);
                    self.paint_chip(c, text, pr, "<", design_px, false, false);
                    self.hits.push(ControlHit { id: ControlId::GuidePrev, rect: pr });
                    lx += step_w + gap;
                }
                let next_reserve = if multi { step_w + gap } else { 0 };
                let avail = (rx - lx - next_reserve).max(40);
                let title_str = self
                    .state
                    .active_guide()
                    .map(|g| {
                        let nice = clean_file_label(&g.name);
                        if multi {
                            format!("{} / {}  {}", self.state.guide_index + 1, self.state.guides.len(), nice)
                        } else {
                            nice
                        }
                    })
                    .unwrap_or_default();
                let fitted = as_is(text, |t| t.fit_name(Face::Body, design_px, &title_str, avail));
                let tw = as_is(text, |t| t.width(Face::Body, design_px, &fitted));
                let baseline = btn_y + (btn_h + type_scale::px(design_px) as i32 * 3 / 4) / 2;
                as_is(text, |t| t.draw(c, Face::Body, design_px, lx, baseline, pal.chalk, &fitted));
                if multi {
                    let nx = (lx + tw.min(avail) + gap + 6).min(rx - step_w);
                    let nr = (nx, btn_y, step_w, btn_h);
                    self.paint_chip(c, text, nr, ">", design_px, false, false);
                    self.hits.push(ControlHit { id: ControlId::GuideNext, rect: nr });
                }
            }
            Tab::Notes => {
                let step_w = 44;
                let mut rx = c.w - side;
                rx -= step_w;
                let down_r = (rx, btn_y, step_w, btn_h);
                self.paint_chip(c, text, down_r, "v", design_px, false, false);
                self.hits.push(ControlHit { id: ControlId::PageDown, rect: down_r });
                rx -= gap;

                rx -= step_w;
                let up_r = (rx, btn_y, step_w, btn_h);
                self.paint_chip(c, text, up_r, "^", design_px, false, false);
                self.hits.push(ControlHit { id: ControlId::PageUp, rect: up_r });

                let avail = (rx - gap - side).max(40);
                let fitted = as_is(text, |t| t.fit_name(Face::Body, design_px, &self.title, avail));
                let baseline = btn_y + (btn_h + type_scale::px(design_px) as i32 * 3 / 4) / 2;
                as_is(text, |t| t.draw(c, Face::Body, design_px, side, baseline, pal.dust, &fitted));
            }
            Tab::Phone => {}
        }
    }

    fn paint_chip(
        &self,
        c: &mut Canvas,
        text: &mut Text,
        (x, y, w, h): (i32, i32, i32, i32),
        label: &str,
        design_px: u32,
        selected: bool,
        quiet: bool,
    ) {
        let pal = palette::pal();
        let fill = if selected {
            pal.select
        } else if quiet {
            gfx::mix(pal.void, pal.spine, 100)
        } else {
            gfx::mix(pal.spine, pal.void, 90)
        };
        let fg = if selected {
            pal.void
        } else if quiet {
            pal.dust
        } else {
            pal.chalk
        };
        c.round_rect(x, y, w, h, CHIP_RADIUS.min(h / 2), fill);
        if !selected {
            let stroke = gfx::mix(pal.spine, pal.chalk, if quiet { 45 } else { 80 });
            c.frame(x, y, w, h, 1, stroke);
        }
        let tw = as_is(text, |t| t.width(Face::Body, design_px, label));
        let tx = x + ((w - tw) / 2).max(4);
        let baseline = y + (h + type_scale::px(design_px) as i32 * 3 / 4) / 2;
        let fitted = if tw > w - 8 {
            as_is(text, |t| t.fit_name(Face::Body, design_px, label, (w - 8).max(8)))
        } else {
            label.to_string()
        };
        as_is(text, |t| t.draw(c, Face::Body, design_px, tx, baseline, fg, &fitted));
    }

    fn paint_image_viewport(
        c: &mut Canvas,
        text: &mut Text,
        (cx, cy, cw, ch): (i32, i32, i32, i32),
        status: &ImageStatus,
        viewport: ImageViewport,
        is_map: bool,
    ) {
        let pal = palette::pal();
        let well_bg = gfx::mix(pal.void, pal.spine, 40);
        c.round_rect(cx, cy, cw, ch, 8, well_bg);

        match status {
            ImageStatus::Ready(img) => {
                let rect = viewport.draw_rect((img.w, img.h), (cw as u32, ch as u32));
                blit_clipped_image(c, (cx, cy, cw, ch), img, rect);
                let frame_col = gfx::mix(pal.spine, pal.chalk, 65);
                c.frame(cx, cy, cw, ch, 1, frame_col);
            }
            ImageStatus::Loading => {
                let msg = if is_map { "Loading map..." } else { "Loading page..." };
                paint_centered_status(c, text, (cx, cy, cw, ch), msg, pal.dust);
            }
            ImageStatus::TooLarge => {
                let msg = if is_map { "Map image is too large." } else { "Page image is too large." };
                paint_centered_status(c, text, (cx, cy, cw, ch), msg, pal.dust);
            }
            ImageStatus::Unsupported => {
                paint_centered_status(c, text, (cx, cy, cw, ch), "This image format is not supported here.", pal.dust);
            }
            ImageStatus::Failed | ImageStatus::Empty => {
                let msg = if is_map { "Could not open this map." } else { "Could not open this page." };
                paint_centered_status(c, text, (cx, cy, cw, ch), msg, pal.dust);
            }
        }
    }

    fn paint_guide_body(&mut self, c: &mut Canvas, text: &mut Text, (cx, cy, cw, ch): (i32, i32, i32, i32)) {
        let pal = palette::pal();
        let card_bg = gfx::mix(pal.void, pal.spine, 70);
        c.round_rect(cx, cy, cw, ch, 8, card_bg);

        match &self.guide_content {
            GuideContent::Empty => {
                paint_centered_status(c, text, (cx, cy, cw, ch), "No strategy guide found for this game.", pal.dust);
                return;
            }
            GuideContent::Loading => {
                paint_centered_status(c, text, (cx, cy, cw, ch), "Loading guide...", pal.dust);
                return;
            }
            GuideContent::TooLarge => {
                paint_centered_status(c, text, (cx, cy, cw, ch), "Guide file is too large.", pal.dust);
                return;
            }
            GuideContent::Failed => {
                paint_centered_status(c, text, (cx, cy, cw, ch), "Could not open this guide.", pal.dust);
                return;
            }
            GuideContent::Ready(_) => {}
        }

        // Comfortable reading measure centered on wide screens (e.g. 1920x1080 Retroid Duo).
        let pad_x = 20;
        let pad_y = 14;
        let scrollbar_w = 6;
        let max_measure = 860;
        let inner_w = (cw - 2 * pad_x - scrollbar_w - 8).min(max_measure).max(120);
        let text_x = cx + ((cw - scrollbar_w - inner_w) / 2).max(pad_x);
        let body_px = 20u32;
        let h1_px = 26u32;
        let h2_px = 23u32;
        let actual_px = type_scale::px(body_px);
        let line_step = ((actual_px as f32) * 1.42).round().max(18.0) as i32;
        self.last_line_step = line_step as f32;
        let usable_h = (ch - 2 * pad_y).max(line_step);
        let visible_lines = (usable_h / line_step).max(1) as usize;
        self.last_visible_lines = visible_lines;

        let is_md = matches!(&self.guide_content, GuideContent::Ready(d) if d.is_markdown);
        if is_md {
            self.ensure_md_rows(text, inner_w, body_px, h1_px, h2_px);
            let total = self.md_rows.len();
            if total == 0 {
                return;
            }
            let max_top = total.saturating_sub(visible_lines);
            let top = self.md_row_index_for_source_line(self.state.guide_line).min(max_top);
            let mut y = cy + pad_y;
            for row in self.md_rows.iter().skip(top).take(visible_lines) {
                let baseline = y + (actual_px as i32 * 4 / 5);
                match row.style {
                    LineStyle::Heading1 => {
                        let b = y + (type_scale::px(h1_px) as i32 * 4 / 5).min(line_step - 2);
                        as_is(text, |t| t.draw(c, Face::Title, h1_px, text_x, b, pal.select, &row.text));
                    }
                    LineStyle::Heading2 => {
                        let b = y + (type_scale::px(h2_px) as i32 * 4 / 5).min(line_step - 2);
                        as_is(text, |t| t.draw(c, Face::Title, h2_px, text_x, b, pal.select, &row.text));
                    }
                    LineStyle::Heading3 => {
                        as_is(text, |t| t.draw(c, Face::Title, body_px, text_x, baseline, pal.chalk, &row.text));
                    }
                    LineStyle::Body => {
                        as_is(text, |t| t.draw(c, Face::Body, body_px, text_x, baseline, pal.chalk, &row.text));
                    }
                    LineStyle::Bullet => {
                        as_is(text, |t| t.draw(c, Face::Body, body_px, text_x + 10, baseline, pal.chalk, &row.text));
                    }
                    LineStyle::Quote => {
                        c.rect(text_x, y + 2, 3, line_step - 4, pal.select);
                        as_is(text, |t| t.draw(c, Face::Body, body_px, text_x + 12, baseline, pal.dust, &row.text));
                    }
                    LineStyle::Code => {
                        c.rect(text_x, y, inner_w, line_step, gfx::mix(pal.void, pal.spine, 130));
                        as_is(text, |t| t.draw(c, Face::Body, body_px.saturating_sub(2), text_x + 8, baseline, pal.chalk, &row.text));
                    }
                    LineStyle::TableHeader => {
                        c.rect(text_x, y, inner_w, line_step, gfx::mix(pal.spine, pal.select, 45));
                        as_is(text, |t| t.draw(c, Face::Title, body_px.saturating_sub(2), text_x + 6, baseline, pal.select, &row.text));
                    }
                    LineStyle::TableRow => {
                        as_is(text, |t| t.draw(c, Face::Body, body_px.saturating_sub(2), text_x + 6, baseline, pal.chalk, &row.text));
                    }
                    LineStyle::Rule => {
                        c.rect(text_x, y + line_step / 2, inner_w, 1, gfx::mix(pal.spine, pal.chalk, 70));
                    }
                    LineStyle::Blank => {}
                }
                y += line_step;
            }
            paint_scrollbar(c, (cx + cw - scrollbar_w - 6, cy + pad_y, scrollbar_w, usable_h), top, visible_lines, total);
        } else {
            // Plain text: lazy wrap ONLY the currently visible source lines.
            let GuideContent::Ready(doc) = &mut self.guide_content else { return };
            let total_src = doc.source_line_count();
            if total_src == 0 {
                return;
            }
            let start_src = self.state.guide_line.min(total_src - 1);
            let mut drawn = 0usize;
            let mut src = start_src;
            let mut sub_skip = self.state.guide_subline;
            let mut y = cy + pad_y;
            while drawn < visible_lines && src < total_src {
                let wrapped = doc.wrap_line(src, inner_w, &mut |s| as_is(text, |t| t.width(Face::Body, body_px, s)));
                for wl in wrapped.iter().skip(sub_skip) {
                    if drawn >= visible_lines {
                        break;
                    }
                    let baseline = y + (actual_px as i32 * 4 / 5);
                    as_is(text, |t| t.draw(c, Face::Body, body_px, text_x, baseline, pal.chalk, &wl.text));
                    y += line_step;
                    drawn += 1;
                }
                sub_skip = 0;
                src += 1;
            }
            paint_scrollbar(
                c,
                (cx + cw - scrollbar_w - 6, cy + pad_y, scrollbar_w, usable_h),
                start_src,
                visible_lines,
                total_src,
            );
        }
    }

    fn ensure_md_rows(&mut self, text: &mut Text, inner_w: i32, body_px: u32, h1_px: u32, h2_px: u32) {
        let actual_px = type_scale::px(body_px);
        let key = (inner_w, actual_px, self.guide_loaded_path.clone());
        if self.md_cache_key == key && !self.md_rows.is_empty() {
            return;
        }
        self.md_rows.clear();
        self.md_cache_key = key;
        let GuideContent::Ready(doc) = &self.guide_content else { return };

        // Map each block index to a monotonic 0-based logical source line using section anchors.
        let mut block_source_lines = vec![0usize; doc.blocks.len()];
        let total_src = doc.source_line_count().max(1);
        for anchor in &doc.sections {
            if anchor.block_index < block_source_lines.len() {
                block_source_lines[anchor.block_index] = anchor.source_line;
            }
        }
        // Fill non-heading blocks smoothly between known section anchors so scroll & bookmarks align.
        let mut last_known_idx = 0usize;
        let mut last_known_line = 0usize;
        for bi in 0..doc.blocks.len() {
            if bi > 0 && block_source_lines[bi] > 0 {
                let next_line = block_source_lines[bi];
                let span_b = (bi - last_known_idx).max(1);
                for k in (last_known_idx + 1)..bi {
                    block_source_lines[k] = last_known_line + (next_line.saturating_sub(last_known_line) * (k - last_known_idx)) / span_b;
                }
                last_known_idx = bi;
                last_known_line = next_line;
            }
        }
        if last_known_idx + 1 < doc.blocks.len() {
            let span_b = (doc.blocks.len() - last_known_idx).max(1);
            for k in (last_known_idx + 1)..doc.blocks.len() {
                block_source_lines[k] = last_known_line
                    + (total_src.saturating_sub(1).saturating_sub(last_known_line) * (k - last_known_idx)) / span_b;
            }
        }

        let mut rows = Vec::new();
        for (bi, block) in doc.blocks.iter().enumerate() {
            let src = block_source_lines.get(bi).copied().unwrap_or(0);
            match block {
                Block::Heading { level, spans } => {
                    if !rows.is_empty() {
                        rows.push(VisualRow { source_line: src, style: LineStyle::Blank, text: String::new() });
                    }
                    let flat = spans_plain(spans);
                    let (px, style) = match *level {
                        1 => (h1_px, LineStyle::Heading1),
                        2 => (h2_px, LineStyle::Heading2),
                        _ => (body_px, LineStyle::Heading3),
                    };
                    for wl in game_table::wrap_single_line(src, &flat, inner_w, &mut |s| {
                        as_is(text, |t| t.width(Face::Title, px, s))
                    }) {
                        rows.push(VisualRow { source_line: src, style, text: wl.text });
                    }
                }
                Block::Paragraph(spans) => {
                    let flat = spans_plain(spans);
                    for wl in game_table::wrap_single_line(src, &flat, inner_w, &mut |s| {
                        as_is(text, |t| t.width(Face::Body, body_px, s))
                    }) {
                        rows.push(VisualRow { source_line: src, style: LineStyle::Body, text: wl.text });
                    }
                    rows.push(VisualRow { source_line: src, style: LineStyle::Blank, text: String::new() });
                }
                Block::Item { depth, number, spans } => {
                    let indent = "  ".repeat((*depth as usize).min(3));
                    let marker = match number {
                        Some(n) => format!("{n}. "),
                        None => "- ".to_string(),
                    };
                    let flat = format!("{indent}{marker}{}", spans_plain(spans));
                    for wl in game_table::wrap_single_line(src, &flat, (inner_w - 12).max(60), &mut |s| {
                        as_is(text, |t| t.width(Face::Body, body_px, s))
                    }) {
                        rows.push(VisualRow { source_line: src, style: LineStyle::Bullet, text: wl.text });
                    }
                }
                Block::Picture(_) => {}
                Block::Quote(spans) => {
                    let flat = spans_plain(spans);
                    for wl in game_table::wrap_single_line(src, &flat, (inner_w - 16).max(60), &mut |s| {
                        as_is(text, |t| t.width(Face::Body, body_px, s))
                    }) {
                        rows.push(VisualRow { source_line: src, style: LineStyle::Quote, text: wl.text });
                    }
                    rows.push(VisualRow { source_line: src, style: LineStyle::Blank, text: String::new() });
                }
                Block::Code(lines) => {
                    for line in lines {
                        for wl in game_table::wrap_single_line(src, line, (inner_w - 16).max(60), &mut |s| {
                            as_is(text, |t| t.width(Face::Body, body_px.saturating_sub(2), s))
                        }) {
                            rows.push(VisualRow { source_line: src, style: LineStyle::Code, text: wl.text });
                        }
                    }
                    rows.push(VisualRow { source_line: src, style: LineStyle::Blank, text: String::new() });
                }
                Block::Table { header, rows: trows } => {
                    let head_txt = header.iter().map(|c| spans_plain(c)).collect::<Vec<_>>().join("  |  ");
                    for wl in game_table::wrap_single_line(src, &head_txt, (inner_w - 12).max(60), &mut |s| {
                        as_is(text, |t| t.width(Face::Title, body_px.saturating_sub(2), s))
                    }) {
                        rows.push(VisualRow { source_line: src, style: LineStyle::TableHeader, text: wl.text });
                    }
                    for r in trows {
                        let row_txt = r.iter().map(|c| spans_plain(c)).collect::<Vec<_>>().join("  |  ");
                        for wl in game_table::wrap_single_line(src, &row_txt, (inner_w - 12).max(60), &mut |s| {
                            as_is(text, |t| t.width(Face::Body, body_px.saturating_sub(2), s))
                        }) {
                            rows.push(VisualRow { source_line: src, style: LineStyle::TableRow, text: wl.text });
                        }
                    }
                    rows.push(VisualRow { source_line: src, style: LineStyle::Blank, text: String::new() });
                }
                Block::Rule => {
                    rows.push(VisualRow { source_line: src, style: LineStyle::Rule, text: String::new() });
                }
            }
        }
        self.md_rows = rows;
    }

    fn paint_notes_body(&mut self, c: &mut Canvas, text: &mut Text, (cx, cy, cw, ch): (i32, i32, i32, i32)) {
        let pal = palette::pal();
        let card_bg = gfx::mix(pal.void, pal.spine, 70);
        c.round_rect(cx, cy, cw, ch, 8, card_bg);

        let trimmed = self.state.note.trim();
        if trimmed.is_empty() {
            paint_centered_status(c, text, (cx, cy, cw, ch), "No note saved for this game yet.", pal.dust);
            return;
        }
        let pad_x = 24;
        let pad_y = 18;
        let scrollbar_w = 6;
        let max_measure = 760;
        let inner_w = (cw - 2 * pad_x - scrollbar_w - 8).min(max_measure).max(120);
        let text_x = cx + ((cw - scrollbar_w - inner_w) / 2).max(pad_x);
        let body_px = 21u32;
        let actual_px = type_scale::px(body_px);
        let line_step = ((actual_px as f32) * 1.45).round().max(18.0) as i32;
        self.last_line_step = line_step as f32;
        let usable_h = (ch - 2 * pad_y).max(line_step);
        let visible_lines = (usable_h / line_step).max(1) as usize;
        self.last_visible_lines = visible_lines;

        let mut lines = Vec::new();
        for (i, raw) in trimmed.lines().enumerate() {
            for wl in game_table::wrap_single_line(i, raw, inner_w, &mut |s| as_is(text, |t| t.width(Face::Body, body_px, s))) {
                lines.push(wl.text);
            }
        }
        let max_scroll = lines.len().saturating_sub(visible_lines);
        self.note_scroll = self.note_scroll.min(max_scroll);

        let mut y = cy + pad_y;
        for line in lines.iter().skip(self.note_scroll).take(visible_lines) {
            let baseline = y + (actual_px as i32 * 4 / 5);
            as_is(text, |t| t.draw(c, Face::Body, body_px, text_x, baseline, pal.chalk, line));
            y += line_step;
        }
        paint_scrollbar(
            c,
            (cx + cw - scrollbar_w - 6, cy + pad_y, scrollbar_w, usable_h),
            self.note_scroll,
            visible_lines,
            lines.len(),
        );
    }
}

fn as_is<R>(text: &mut Text, f: impl FnOnce(&mut Text) -> R) -> R {
    let was = text.translating();
    text.set_translate(false);
    let out = f(text);
    text.set_translate(was);
    out
}

fn spans_plain(spans: &[Span]) -> String {
    let mut out = String::new();
    for s in spans {
        out.push_str(&s.text);
    }
    out
}

fn short_tab_label(tab: Tab, text: &mut Text) -> String {
    let key = match tab {
        Tab::Map => "Map",
        Tab::Guide => "Guide",
        Tab::Manual => "Manual",
        Tab::Notes => "Notes",
        Tab::Phone => "Phone",
    };
    text.translated(key).to_string()
}

fn clean_file_label(name: &str) -> String {
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    stem.replace('_', " ").trim().to_string()
}

fn paint_centered_status(c: &mut Canvas, text: &mut Text, (cx, cy, cw, ch): (i32, i32, i32, i32), msg: &str, color: u32) {
    let translated = text.translated(msg).to_string();
    let px = 20u32;
    let max_w = (cw - 32).max(60);
    let lines = game_table::wrap_single_line(0, &translated, max_w, &mut |s| as_is(text, |t| t.width(Face::Body, px, s)));
    let step = (type_scale::px(px) as i32 * 14 / 10).max(20);
    let total_h = lines.len() as i32 * step;
    let mut y = cy + (ch - total_h) / 2 + (type_scale::px(px) as i32 * 4 / 5);
    for wl in lines {
        let tw = as_is(text, |t| t.width(Face::Body, px, &wl.text));
        let tx = cx + ((cw - tw) / 2).max(16);
        as_is(text, |t| t.draw(c, Face::Body, px, tx, y, color, &wl.text));
        y += step;
    }
}

fn paint_scrollbar(c: &mut Canvas, (x, y, w, h): (i32, i32, i32, i32), top: usize, visible: usize, total: usize) {
    if total <= visible || h <= 16 || w <= 0 {
        return;
    }
    let pal = palette::pal();
    let track = gfx::mix(pal.void, pal.spine, 120);
    let thumb = gfx::mix(pal.spine, pal.select, 180);
    c.round_rect(x, y, w, h, w / 2, track);
    let thumb_h = ((visible as i64 * h as i64) / total as i64).clamp(24, h as i64) as i32;
    let max_top = total.saturating_sub(visible).max(1);
    let thumb_y = y + ((top.min(max_top) as i64 * (h - thumb_h) as i64) / max_top as i64) as i32;
    c.round_rect(x, thumb_y, w, thumb_h, w / 2, thumb);
}

/// Blits `img` at `rect` (in content-local coordinates) clipped cleanly to `clip = (cx, cy, cw, ch)`.
fn blit_clipped_image(c: &mut Canvas, (cx, cy, cw, ch): (i32, i32, i32, i32), img: &Image, rect: DrawRect) {
    if img.w == 0 || img.h == 0 || cw <= 0 || ch <= 0 || rect.w <= 0.5 || rect.h <= 0.5 {
        return;
    }
    let dst_x0 = (cx as f32 + rect.x).round() as i32;
    let dst_y0 = (cy as f32 + rect.y).round() as i32;
    let dst_x1 = (cx as f32 + rect.x + rect.w).round() as i32;
    let dst_y1 = (cy as f32 + rect.y + rect.h).round() as i32;

    let clip_x0 = dst_x0.max(cx);
    let clip_y0 = dst_y0.max(cy);
    let clip_x1 = dst_x1.min(cx + cw);
    let clip_y1 = dst_y1.min(cy + ch);
    if clip_x0 >= clip_x1 || clip_y0 >= clip_y1 {
        return;
    }

    let u0 = ((clip_x0 - dst_x0) as f32 / rect.w).clamp(0.0, 1.0);
    let v0 = ((clip_y0 - dst_y0) as f32 / rect.h).clamp(0.0, 1.0);
    let u1 = ((clip_x1 - dst_x0) as f32 / rect.w).clamp(0.0, 1.0);
    let v1 = ((clip_y1 - dst_y0) as f32 / rect.h).clamp(0.0, 1.0);

    let sx = (u0 * img.w as f32).floor().clamp(0.0, (img.w - 1) as f32) as u32;
    let sy = (v0 * img.h as f32).floor().clamp(0.0, (img.h - 1) as f32) as u32;
    let sx1 = (u1 * img.w as f32).ceil().clamp((sx + 1) as f32, img.w as f32) as u32;
    let sy1 = (v1 * img.h as f32).ceil().clamp((sy + 1) as f32, img.h as f32) as u32;
    let sw = sx1.saturating_sub(sx).max(1);
    let sh = sy1.saturating_sub(sy).max(1);

    c.blit_region(img, (sx, sy, sw, sh), clip_x0, clip_y0, clip_x1 - clip_x0, clip_y1 - clip_y0);
}
