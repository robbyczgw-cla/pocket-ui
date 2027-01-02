//! Desk stand and nightstand charging mode: a quiet, OLED-safe desk clock that appears when the handheld sits idle on
//! the shelf while plugged into USB-C. Renders one frame per minute with a 4 px burn-in drift, and returns to the shelf
//! immediately on any button press.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::cabinet_art::{self, Pic};
use crate::cabinet_tv::{self, TvModel};
use crate::font_style::{self, FontStyle};
use crate::gfx::{mix, Canvas};
use crate::image::Image;
use crate::text::{Face, Text};
use crate::type_scale;
use crate::year_shelf;

/// Idle time on the shelf while charging before Desk charge mode opens.
pub const IDLE_BEFORE_ENTER: Duration = Duration::from_secs(120);
/// Refresh interval while Desk charge mode is active (1 frame per minute).
pub const FRAME_INTERVAL: Duration = Duration::from_secs(60);
/// Amplitude of the per-minute OLED burn-in drift in logical pixels.
pub const DRIFT_PX: i32 = 4;

/// OLED-safe dark cocoa palette.
pub const OLED_BLACK: u32 = 0x000000;
const CARD_BG: u32 = 0x120d0b;
const CARD_BORDER: u32 = 0x332620;
const PILL_BG: u32 = 0x110c0a;
const SEG_EMPTY_BG: u32 = 0x090706;
const SEG_EMPTY_BORDER: u32 = 0x3b2e26;
const INK_CLOCK: u32 = 0xede2d0;
const INK_TITLE: u32 = 0xe3d6c4;
const INK_MUTED: u32 = 0x9c8d7e;
const INK_QUIET: u32 = 0x6e6155;
const ACCENT_AMBER: u32 = 0xe6a74a;
const ACCENT_MINT: u32 = 0x6fbf8a;
const ACCENT_LOW: u32 = 0xd95b5b;
const ACCENT_BAR: u32 = 0xe2883b;
const WOOD_TOP: u32 = 0x5c3c27;
const WOOD_MID: u32 = 0x3d2618;
const WOOD_DARK: u32 = 0x24150d;

/// Brightness factor for the dimmed 90s CRT TV (out of 255).
const TV_SHADE: u32 = 192;
/// Dimming factor toward black for the sleeping pet and cocoa mug (out of 255).
const PROP_DIM: u8 = 54;

/// Closed 8-step 4 px OLED drift ring; every minute shifts by 4 px.
const DRIFT_RING: [(i32, i32); 8] = [
    (0, 0),
    (DRIFT_PX, 0),
    (DRIFT_PX, DRIFT_PX),
    (0, DRIFT_PX),
    (-DRIFT_PX, DRIFT_PX),
    (-DRIFT_PX, 0),
    (-DRIFT_PX, -DRIFT_PX),
    (0, -DRIFT_PX),
];

/// Deterministic OLED burn-in drift offset `(dx, dy)` in logical pixels for `minute_index`.
pub fn drift_offset(minute_index: u64) -> (i32, i32) {
    DRIFT_RING[(minute_index as usize) % DRIFT_RING.len()]
}

/// What the event loop should do after [`DeskDock::tick`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tick {
    /// Not eligible and not active: nothing to schedule.
    Idle,
    /// Just left Desk charge mode (unplugged or disabled): repaint the shelf now.
    Left,
    /// Wait until this instant before checking or painting again.
    WaitUntil(Instant),
    /// Paint a Desk charge frame now, then wait until this instant for the next minute.
    RepaintAt(Instant),
}

/// Where the handheld is, for whether Desk charge mode may open. It opens only on the free grown-up shelf: never in
/// Kids Mode or its setup and PIN pages (the clock shows the last game played, which a child's shelf may not offer),
/// never over a game, a menu, a page or a dialog.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Place {
    /// Desk charge is switched on (Cozy extras).
    pub enabled: bool,
    pub charging: bool,
    /// Kids Mode runs, or one of its pages (setup, PIN, the grown-up's page) is open.
    pub kids: bool,
    /// Home or a shelf with nothing open over it, no game running or starting, awake.
    pub free_shelf: bool,
}

impl Place {
    pub fn eligible(&self) -> bool {
        self.enabled && self.charging && !self.kids && self.free_shelf
    }
}

/// What an input does while Desk charge mode is (or just was) on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Press(crate::pad::Button),
    Release(crate::pad::Button),
    Touch(crate::touch::Phase),
}

/// The rest of the gesture that woke the shelf, which goes nowhere either.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Swallow {
    Button(crate::pad::Button),
    Touch,
}

/// Lifecycle state for Desk charge mode on the shelf.
pub struct DeskDock {
    active: bool,
    /// The input that woke the shelf, until its release or lift.
    swallow: Option<Swallow>,
    enter_after: Duration,
    last_activity: Instant,
    last_minute: Option<u64>,
    next_tick: Option<Instant>,
    cached_cover_key: Option<(String, PathBuf)>,
    cached_cover: Option<Image>,
}

impl DeskDock {
    pub fn new(now: Instant) -> Self {
        // `POCKETUI_SLEEP_MINUTE_SECS` shortens every minute of the sleep timers, and the clock's two with them.
        let minute = std::env::var("POCKETUI_SLEEP_MINUTE_SECS").ok().and_then(|v| v.parse().ok());
        Self::with_delay(now, minute.map_or(IDLE_BEFORE_ENTER, |m: u64| Duration::from_secs(2 * m)))
    }

    pub fn with_delay(now: Instant, enter_after: Duration) -> Self {
        Self {
            active: false,
            swallow: None,
            enter_after,
            last_activity: now,
            last_minute: None,
            next_tick: None,
            cached_cover_key: None,
            cached_cover: None,
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Any user activity resets the idle countdown.
    pub fn note_activity(&mut self, now: Instant) {
        self.last_activity = now;
    }

    /// Leaves Desk charge mode immediately.
    pub fn exit(&mut self, now: Instant) {
        self.active = false;
        self.last_minute = None;
        self.next_tick = None;
        self.last_activity = now;
    }

    /// Handles a button press. Returns `true` when Desk charge mode was active and consumed the press to wake.
    pub fn on_button(&mut self, now: Instant) -> bool {
        if self.active {
            self.exit(now);
            true
        } else {
            self.note_activity(now);
            false
        }
    }

    /// The first input while the clock shows only wakes the shelf: a touch with its moves and lift, a button with its
    /// release. True when `input` was that (nothing under it may open a card or a game). Any other input counts as
    /// activity and goes on.
    pub fn wake(&mut self, now: Instant, input: Input) -> bool {
        match (self.swallow, input) {
            (Some(Swallow::Touch), Input::Touch(phase)) => {
                if phase == crate::touch::Phase::Up {
                    self.swallow = None;
                }
                self.note_activity(now);
                return true;
            }
            (Some(Swallow::Button(b)), Input::Release(r)) if b == r => {
                self.swallow = None;
                self.note_activity(now);
                return true;
            }
            (Some(Swallow::Button(b)), Input::Press(p)) if b == p => {
                // A repeat of the held button.
                self.note_activity(now);
                return true;
            }
            _ => {}
        }
        if !self.active {
            self.note_activity(now);
            return false;
        }
        self.exit(now);
        self.swallow = match input {
            Input::Press(b) => Some(Swallow::Button(b)),
            Input::Touch(crate::touch::Phase::Up) | Input::Release(_) => None,
            Input::Touch(_) => Some(Swallow::Touch),
        };
        true
    }

    /// Advances the idle and 1-frame-per-minute timer. Away from the free shelf (`Place::eligible` false: a game, a
    /// menu, Kids Mode) the idle countdown starts over, so the clock comes only after `enter_after` of real idle on the
    /// shelf, also after a long game.
    pub fn tick(&mut self, now: Instant, eligible: bool, minute_index: u64) -> Tick {
        if !eligible {
            self.last_activity = now;
            if self.active {
                self.exit(now);
                return Tick::Left;
            }
            return Tick::Idle;
        }
        if self.active {
            let due = self.last_minute != Some(minute_index) || self.next_tick.is_none_or(|t| now >= t);
            if due {
                self.last_minute = Some(minute_index);
                let next = now + FRAME_INTERVAL;
                self.next_tick = Some(next);
                return Tick::RepaintAt(next);
            }
            return Tick::WaitUntil(self.next_tick.unwrap_or(now + FRAME_INTERVAL));
        }
        let enter_at = self.last_activity + self.enter_after;
        if now >= enter_at {
            self.active = true;
            self.last_minute = Some(minute_index);
            let next = now + FRAME_INTERVAL;
            self.next_tick = Some(next);
            Tick::RepaintAt(next)
        } else {
            Tick::WaitUntil(enter_at)
        }
    }

    /// Returns a cached last-frame or box-cover image for `(system, rom)`, loading from disk only when the game changes.
    pub fn cover_for(&mut self, data_dir: &Path, system: &str, rom: &Path) -> Option<&Image> {
        let key = (system.to_string(), rom.to_path_buf());
        if self.cached_cover_key.as_ref() != Some(&key) {
            let cover_path = crate::covers::active_cover_path(data_dir, system, rom);
            let loaded = cabinet_tv::source(data_dir, system, rom, Some(&cover_path))
                .and_then(|p| crate::image::load_image(&p));
            self.cached_cover_key = Some(key);
            self.cached_cover = loaded;
        }
        self.cached_cover.as_ref()
    }
}

/// Complete, pure render state for Desk charge mode (used live and for deterministic snapshots/tests).
#[derive(Clone)]
pub struct Snapshot {
    pub companion: Option<crate::room_props::Pet>,
    pub clock: String,
    pub date: String,
    pub battery_percent: Option<u8>,
    pub charging: bool,
    pub eta_label: Option<String>,
    pub game_title: Option<String>,
    pub game_subtitle: Option<String>,
    pub minute_index: u64,
    pub cover: Option<Image>,
}

/// Deterministic preview snapshot for tests and gallery renders.
pub fn sample_snapshot(minute_index: u64) -> Snapshot {
    let mins = 47 + (minute_index % 12);
    Snapshot {
        companion: Some(crate::room_props::Pet::Cat),
        clock: format!("22:{mins:02}"),
        date: "WED \u{00b7} 09 DEC \u{00b7} 2026".to_string(),
        battery_percent: Some(84),
        charging: true,
        eta_label: Some("~18 min".to_string()),
        game_title: Some("Chrono Trigger".to_string()),
        game_subtitle: Some("SNES \u{00b7} 18 h 40 m".to_string()),
        minute_index,
        cover: None,
    }
}

/// Local clock (`HH:MM`), uppercase date line (`WED · 09 DEC · 2026`) and unix minute index.
pub fn clock_and_date() -> (String, String, u64) {
    let secs = crate::play_time::now_secs();
    let minute_index = secs / 60;
    #[cfg(not(target_os = "emscripten"))]
    {
        let t = secs as libc::time_t;
        let mut tm = std::mem::MaybeUninit::<libc::tm>::zeroed();
        // SAFETY: `t` and `tm` are valid pointers for the duration of `localtime_r`.
        let ok = unsafe { !libc::localtime_r(&t, tm.as_mut_ptr()).is_null() };
        if ok {
            // SAFETY: `localtime_r` returned non-null, so `tm` is initialized.
            let tm = unsafe { tm.assume_init() };
            let clock = format!("{:02}:{:02}", tm.tm_hour.clamp(0, 23), tm.tm_min.clamp(0, 59));
            let wday = WEEKDAYS[tm.tm_wday.clamp(0, 6) as usize];
            let month = MONTHS[tm.tm_mon.clamp(0, 11) as usize];
            let year = 1900 + tm.tm_year;
            let date = format!("{wday} \u{00b7} {:02} {month} \u{00b7} {year}", tm.tm_mday.clamp(1, 31));
            return (clock, date, minute_index);
        }
    }
    let day = crate::civil_date::local_day(secs, 0);
    let (year, month, mday) = crate::civil_date::civil(day);
    let wday = WEEKDAYS[((day + 4).rem_euclid(7)) as usize];
    let mname = MONTHS[(month.saturating_sub(1) as usize).min(11)];
    let hm = (secs % 86_400) / 60;
    let clock = format!("{:02}:{:02}", hm / 60, hm % 60);
    let date = format!("{wday} \u{00b7} {mday:02} {mname} \u{00b7} {year}");
    (clock, date, minute_index)
}

const WEEKDAYS: [&str; 7] = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];
const MONTHS: [&str; 12] = ["JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC"];

/// 14x16 procedural retro cartridge icon for the battery module card.
const CART_W: i32 = 14;
const CART_H: i32 = 16;
const CART_ROWS: [&str; 16] = [
    ".############.",
    "##..######..##",
    "##############",
    "#............#",
    "##############",
    "#..LLLLLLLL..#",
    "#..LLLLLLLL..#",
    "#..LLLLLLLL..#",
    "#..LLLLLLLL..#",
    "#..LLLLLLLL..#",
    "#..LLLLLLLL..#",
    "#............#",
    "#....dddd....#",
    "#...dddddd...#",
    "#............#",
    ".############.",
];

fn paint_cartridge(c: &mut Canvas, x: i32, y: i32, k: i32) {
    let shell = 0xc9c0b5;
    let groove = 0x8e857a;
    let label = 0xded3c0;
    let notch = 0x70675d;
    for (ry, row) in CART_ROWS.iter().enumerate() {
        for (rx, ch) in row.bytes().enumerate() {
            let col = match ch {
                b'#' => shell,
                b'.' => continue,
                b'L' => label,
                b'd' => notch,
                _ => groove,
            };
            c.rect(x + rx as i32 * k, y + ry as i32 * k, k, k, col);
        }
    }
    // Inner recessed body fill.
    c.rect(x + k, y + 3 * k, 12 * k, k, groove);
    c.rect(x + k, y + 5 * k, 2 * k, 6 * k, shell);
    c.rect(x + 11 * k, y + 5 * k, 2 * k, 6 * k, shell);
    c.rect(x + k, y + 11 * k, 12 * k, 4 * k, shell);
    c.rect(x + 5 * k, y + 12 * k, 4 * k, k, notch);
    c.rect(x + 4 * k, y + 13 * k, 6 * k, k, notch);
}

/// Draws a dimmed retro night-clock scene inside the CRT glass when no game cover/last-frame is available.
fn fallback_crt_screen(w: i32, h: i32) -> Pic {
    let (w, h) = (w.max(1), h.max(1));
    let mut pic = Pic::new(w, h, 0xff160f0d);
    let cx = w / 2;
    let cy = h * 44 / 100;
    let r = (w.min(h) * 30 / 100).max(6);
    for y in 0..h {
        let t = (y as f32 / h as f32).clamp(0.0, 1.0);
        // Warm dusk horizon gradient.
        let bg = if t < 0.62 {
            mix(0x1b1526, 0x3b2218, (t / 0.62 * 255.0) as u32)
        } else {
            mix(0x3b2218, 0x160d09, ((t - 0.62) / 0.38 * 255.0) as u32)
        };
        let scan = if y % 2 == 1 { mix(bg, 0x000000, 46) } else { bg };
        for x in 0..w {
            let dx = x - cx;
            let dy = y - cy;
            let d2 = dx * dx + dy * dy;
            let mut col = scan;
            // Warm glowing pendulum body below the clock ring.
            let py = y - (cy + r * 9 / 10);
            let p2 = dx * dx + py * py;
            if p2 <= (r * 7 / 10) * (r * 7 / 10) {
                col = mix(0xb96828, 0x622f12, ((p2 as f32 / ((r * r).max(1) as f32)).sqrt() * 220.0) as u32);
            }
            // Golden clock ring.
            let inner = (r - 2).max(1);
            if d2 <= r * r && d2 >= inner * inner {
                col = 0xd9a752;
            } else if d2 < inner * inner {
                col = 0x201820;
            }
            // Clock hands (10:10-ish calm hands).
            if (dx.abs() <= 1 && dy <= 0 && dy >= -(r * 6 / 10)) || (dy.abs() <= 1 && dx >= 0 && dx <= r * 5 / 10) {
                col = 0xe8c47a;
            }
            if y % 2 == 1 {
                col = mix(col, 0x000000, 36);
            }
            pic.px[(y * w + x) as usize] = 0xff00_0000 | col;
        }
    }
    // A few quiet stars in the upper corners.
    for &(sx, sy) in &[
        (w * 16 / 100, h * 20 / 100),
        (w * 24 / 100, h * 34 / 100),
        (w * 80 / 100, h * 22 / 100),
        (w * 86 / 100, h * 36 / 100),
    ] {
        if sx >= 0 && sx < w && sy >= 0 && sy < h {
            pic.px[(sy * w + sx) as usize] = 0xffd8c7a3;
        }
    }
    pic
}

fn paint_card_box(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, retro: bool, bg: u32, border: u32) {
    let t = if retro { 2 } else { 2 };
    if retro {
        c.rect(x, y, w, h, bg);
        c.frame(x, y, w, h, t, border);
    } else {
        let r = 10.min(h / 4).max(4);
        c.round_rect(x, y, w, h, r, border);
        c.round_rect(x + t, y + t, (w - 2 * t).max(1), (h - 2 * t).max(1), (r - t).max(2), bg);
    }
}

fn paint_shelf_ledge(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32) {
    let h = h.max(8);
    c.rect(x, y, w, 2, WOOD_TOP);
    c.rect(x, y + 2, w, (h - 4).max(2), WOOD_MID);
    c.rect(x, y + h - 2, w, 2, WOOD_DARK);
    // Subtle wood plank line.
    if h >= 10 {
        c.rect(x + 8, y + h / 2, (w - 16).max(0), 1, mix(WOOD_MID, WOOD_DARK, 120));
    }
}

fn paint_battery_card(
    c: &mut Canvas,
    text: &mut Text,
    snap: &Snapshot,
    x: i32,
    y: i32,
    w: i32,
    retro: bool,
) -> i32 {
    let pad_x = (w / 24).clamp(14, 24);
    let pad_y = (c.h / 48).clamp(12, 20);
    let head_fs = if c.h <= 768 { 20u32 } else { 22u32 };
    let sub_fs = if c.h <= 768 { 17u32 } else { 19u32 };
    let head_px = type_scale::px(head_fs) as i32;
    let sub_px = type_scale::px(sub_fs) as i32;
    let seg_h = (c.h / 34).clamp(18, 28);
    let gap1 = (pad_y * 2 / 3).max(8);
    let gap2 = (pad_y * 2 / 3).max(8);
    let content_h = head_px + gap1 + seg_h + gap2 + sub_px;
    let card_h = content_h + pad_y * 2;

    paint_card_box(c, x, y, w, card_h, retro, CARD_BG, CARD_BORDER);

    // Cartridge pixel icon on the left if width allows comfortably.
    let k = ((content_h / CART_H).clamp(2, 5)).max(2);
    let cart_w = CART_W * k;
    let cart_h = CART_H * k;
    let show_cart = w >= cart_w + pad_x * 3 + 180;
    let body_x = if show_cart {
        let cx = x + pad_x;
        let cy = y + (card_h - cart_h) / 2;
        paint_cartridge(c, cx, cy, k);
        cx + cart_w + pad_x
    } else {
        x + pad_x
    };
    let body_w = (x + w - pad_x - body_x).max(80);

    // Top line: BATTERY · 84% (left) + optional ETA (right).
    let pct = snap.battery_percent.map(|p| p.min(100));
    let left_label = match pct {
        Some(p) => format!("BATTERY \u{00b7} {p}%"),
        None => "BATTERY".to_string(),
    };
    let head_y = y + pad_y + head_px * 4 / 5;
    let right_eta = snap.eta_label.as_deref().unwrap_or("");
    let eta_w = if !right_eta.is_empty() { text.width(Face::Body, head_fs, right_eta) } else { 0 };
    let max_left_w = if eta_w > 0 && eta_w + 16 < body_w / 2 { body_w - eta_w - 14 } else { body_w };
    let left_fit = text.fit(Face::Title, head_fs, &left_label, max_left_w);
    text.draw(c, Face::Title, head_fs, body_x, head_y, INK_TITLE, &left_fit);
    if eta_w > 0 && eta_w + 16 < body_w / 2 {
        text.draw(c, Face::Body, head_fs, body_x + body_w - eta_w, head_y, INK_MUTED, right_eta);
    }

    // Middle: 10 tactile segments.
    let seg_y = y + pad_y + head_px + gap1;
    let seg_count = 10i32;
    let seg_gap = (body_w / 55).clamp(4, 10);
    let seg_w = ((body_w - seg_gap * (seg_count - 1)) / seg_count).max(8);
    let pct_val = pct.unwrap_or(0) as i32;
    let low = pct.is_some_and(|p| p < 15);
    for i in 0..seg_count {
        let sx = body_x + i * (seg_w + seg_gap);
        let seg_start = i * 10;
        let fill_pct = (pct_val - seg_start).clamp(0, 10);
        let fill_col = if low {
            ACCENT_LOW
        } else if i < 6 {
            ACCENT_AMBER
        } else {
            ACCENT_MINT
        };
        // Empty well + border.
        if retro {
            c.rect(sx, seg_y, seg_w, seg_h, SEG_EMPTY_BG);
            c.frame(sx, seg_y, seg_w, seg_h, 1, SEG_EMPTY_BORDER);
        } else {
            let r = 4.min(seg_h / 3);
            c.round_rect(sx, seg_y, seg_w, seg_h, r, SEG_EMPTY_BORDER);
            c.round_rect(sx + 1, seg_y + 1, (seg_w - 2).max(1), (seg_h - 2).max(1), (r - 1).max(1), SEG_EMPTY_BG);
        }
        if fill_pct > 0 {
            let fw = ((seg_w * fill_pct + 5) / 10).clamp(3, seg_w);
            if retro {
                c.rect(sx, seg_y, fw, seg_h, fill_col);
            } else {
                let r = 4.min(seg_h / 3).min(fw / 2);
                c.round_rect(sx, seg_y, fw, seg_h, r, fill_col);
            }
        }
    }

    // Bottom line inside card.
    let status = if snap.charging {
        if pct == Some(100) {
            "USB-C \u{00b7} Full"
        } else {
            "USB-C \u{00b7} Charging"
        }
    } else {
        "On battery"
    };
    let sub_y = seg_y + seg_h + gap2 + sub_px * 4 / 5;
    let sub_fit = text.fit(Face::Body, sub_fs, status, body_w);
    text.draw(c, Face::Body, sub_fs, body_x, sub_y, INK_QUIET, &sub_fit);

    card_h
}

fn paint_crt_vignette(
    c: &mut Canvas,
    snap: &Snapshot,
    area_x: i32,
    area_y: i32,
    area_w: i32,
    area_h: i32,
) {
    let ledge_h = (area_h / 26).clamp(10, 16);
    let avail_h = (area_h - ledge_h - 12).max(80);
    // Size the 90s CRT TV so TV + sleeping pet (+ optional cocoa) sit cleanly inside `area_w`.
    let today = &cabinet_tv::template().body;
    let max_tv_w = (area_w as f32 * 0.56).max(96.0);
    let max_tv_h = (avail_h as f32 * 0.88).max(84.0);
    let f = (max_tv_w / today.w as f32).min(max_tv_h / today.h as f32).clamp(1.2, 6.0);
    let mut tv = cabinet_tv::body_for(TvModel::Black90s, f);
    let (gw, gh) = (tv.glass.2, tv.glass.3);
    if gw > 0 && gh > 0 {
        let screen = match snap.cover.as_ref() {
            Some(img) => cabinet_tv::crt(img, gw, gh),
            None => fallback_crt_screen(gw, gh),
        };
        cabinet_tv::show(&mut tv.pic, tv.glass, &tv.mask, &screen, 255);
    }

    let idx = crate::room_props::animated_prop_index(snap.minute_index, 1, 4);
    let pet = snap.companion.map(|p| p.vinyl(idx));
    let cocoa = crate::room_props::cocoa_candle_frame(idx);
    let k = (tv.pic.h / 96).clamp(1, 3);
    let pet_space = pet.map_or(0, |p| (k * 4).max(10) + p.w as i32 * k);
    let cocoa_w = cocoa.w as i32 * k;
    let cocoa_h = cocoa.h as i32 * k;
    let gap = (k * 3).max(8);
    let base_w = tv.pic.w + pet_space;
    let with_cocoa_w = base_w + gap + cocoa_w;
    let show_cocoa = with_cocoa_w + 16 <= area_w;
    let group_w = if show_cocoa { with_cocoa_w } else { base_w };
    let ledge_w = (group_w + 28).min(area_w);
    let ledge_x = area_x + (area_w - ledge_w) / 2;
    let floor_y = area_y + (area_h + tv.pic.h.min(avail_h)) / 2 - ledge_h / 2;
    let floor_y = floor_y.min(area_y + area_h - ledge_h - 4);

    let group_x = area_x + (area_w - group_w) / 2;
    let tv_x = group_x;
    let tv_y = (floor_y - tv.pic.h + 2).max(area_y);

    // Walnut ledge first, then animated pixel-art props standing cleanly on top of it.
    paint_shelf_ledge(c, ledge_x, floor_y, ledge_w, ledge_h);
    cabinet_art::blit(c, &tv.pic, tv_x, tv_y, TV_SHADE, (0, c.h));
    if let Some(pet) = pet {
        let x = group_x + base_w - pet.w as i32 * k;
        year_shelf::paint_sprite(c, pet, x, floor_y - pet.h as i32 * k + 1, k, false, PROP_DIM);
    }

    if show_cocoa {
        let cocoa_x = group_x + base_w + gap;
        let cocoa_y = floor_y - cocoa_h + 1;
        year_shelf::paint_sprite(c, cocoa, cocoa_x, cocoa_y, k, false, PROP_DIM);
    }
}

fn paint_continue_block(
    c: &mut Canvas,
    text: &mut Text,
    snap: &Snapshot,
    x: i32,
    y: i32,
    max_w: i32,
) -> i32 {
    let Some(title) = snap.game_title.as_deref().filter(|s| !s.is_empty()) else {
        return 0;
    };
    let eye_fs = if c.h <= 768 { 16u32 } else { 18u32 };
    let title_fs = if c.h <= 768 { 24u32 } else { 28u32 };
    let eye_px = type_scale::px(eye_fs) as i32;
    let title_px = type_scale::px(title_fs) as i32;
    let gap = 8;
    let block_h = eye_px + gap + title_px;
    let bar_w = 4;
    let bar_gap = 12;

    c.rect(x, y + 2, bar_w, (block_h - 2).max(16), ACCENT_BAR);
    let tx = x + bar_w + bar_gap;
    let tw = (max_w - bar_w - bar_gap).max(60);

    let eye = text.fit(Face::Body, eye_fs, "READY TO CONTINUE", tw);
    text.draw(c, Face::Body, eye_fs, tx, y + eye_px * 4 / 5, ACCENT_BAR, &eye);

    let line = match snap.game_subtitle.as_deref().filter(|s| !s.is_empty()) {
        Some(sub) => format!("{title} \u{00b7} {sub}"),
        None => title.to_string(),
    };
    let fitted = text.fit(Face::Title, title_fs, &line, tw);
    text.draw(c, Face::Title, title_fs, tx, y + eye_px + gap + title_px * 4 / 5, INK_TITLE, &fitted);
    block_h
}

/// Paints Desk charge mode onto `c`. Pure, zero I/O, OLED-safe, works in Retro and Barlow and Normal and Large text.
pub fn paint(c: &mut Canvas, text: &mut Text, snap: &Snapshot) {
    c.clear(OLED_BLACK);

    let retro = font_style::get() == FontStyle::Retro;
    let (dx, dy) = drift_offset(snap.minute_index);
    let margin_x = (c.w * 55 / 1000).clamp(28, 76);
    let margin_y = (c.h * 50 / 1000).clamp(22, 56);
    let inner_x = margin_x + dx;
    let inner_y = margin_y + dy;
    let inner_w = (c.w - margin_x * 2).max(200);
    let inner_h = (c.h - margin_y * 2).max(200);

    // Top bar: subtle title left + charging status pill right.
    let top_fs = if c.h <= 768 { 17u32 } else { 19u32 };
    let top_px = type_scale::px(top_fs) as i32;
    let top_h = (top_px + 18).max(34);
    let badge_text = match (snap.charging, snap.battery_percent) {
        (true, Some(100)) => "FULL \u{00b7} 100%".to_string(),
        (true, Some(p)) => format!("CHARGING \u{00b7} {}%", p.min(100)),
        (false, Some(p)) => format!("BATTERY \u{00b7} {}%", p.min(100)),
        (true, None) => "CHARGING".to_string(),
        (false, None) => "DESK MODE".to_string(),
    };
    let dot_r = 4;
    let pill_pad = 14;
    let badge_w = text.width(Face::Body, top_fs, &badge_text);
    let pill_w = (badge_w + pill_pad * 2 + dot_r * 2 + 10).min(inner_w / 2);
    let pill_x = inner_x + inner_w - pill_w;
    paint_card_box(c, pill_x, inner_y, pill_w, top_h, retro, PILL_BG, CARD_BORDER);
    let dot_col = if snap.charging { ACCENT_MINT } else { ACCENT_AMBER };
    c.disc(pill_x + pill_pad + dot_r, inner_y + top_h / 2, dot_r, dot_col);
    let badge_fit = text.fit(Face::Body, top_fs, &badge_text, (pill_w - pill_pad * 2 - dot_r * 2 - 10).max(40));
    text.draw(
        c,
        Face::Body,
        top_fs,
        pill_x + pill_pad + dot_r * 2 + 10,
        inner_y + (top_h + top_px * 3 / 5) / 2,
        INK_MUTED,
        &badge_fit,
    );

    let header_max_w = (pill_x - inner_x - 16).max(60);
    let header_fit = text.fit(Face::Body, top_fs, "POCKET-UI \u{00b7} DESK CHARGE", header_max_w);
    text.draw(
        c,
        Face::Body,
        top_fs,
        inner_x,
        inner_y + (top_h + top_px * 3 / 5) / 2,
        INK_QUIET,
        &header_fit,
    );

    // Bottom quiet wake hint.
    let hint_fs = if c.h <= 768 { 17u32 } else { 19u32 };
    let hint_px = type_scale::px(hint_fs) as i32;
    let hint_text = "Press any button to return";
    let hint_fit = text.fit(Face::Body, hint_fs, hint_text, inner_w);
    let hint_w = text.width(Face::Body, hint_fs, &hint_fit);
    let hint_y = inner_y + inner_h - 4;
    let square = c.w * 10 <= c.h * 11;
    let hint_x = if square {
        inner_x + (inner_w - hint_w) / 2
    } else {
        inner_x + inner_w - hint_w
    };
    text.draw(c, Face::Body, hint_fs, hint_x, hint_y, INK_QUIET, &hint_fit);

    let body_top = inner_y + top_h + (c.h / 36).clamp(14, 28);
    let body_bottom = hint_y - hint_px - (c.h / 45).clamp(12, 24);
    let body_h = (body_bottom - body_top).max(160);

    if square {
        paint_square_body(c, text, snap, inner_x, body_top, inner_w, body_h, retro);
    } else {
        paint_landscape_body(c, text, snap, inner_x, body_top, inner_w, body_h, retro);
    }
}

fn fit_clock_size(text: &mut Text, clock: &str, wanted: u32, max_w: i32) -> u32 {
    let mut fs = wanted.clamp(64, 190);
    while fs > 64 && text.width(Face::Title, fs, clock) > max_w {
        fs = fs.saturating_sub(6).max(64);
    }
    fs
}

fn paint_landscape_body(
    c: &mut Canvas,
    text: &mut Text,
    snap: &Snapshot,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    retro: bool,
) {
    let col_gap = (w / 24).clamp(24, 56);
    let left_w = ((w - col_gap) * 50 / 100).max(260);
    let right_x = x + left_w + col_gap;
    let right_w = (w - left_w - col_gap).max(200);

    // Left column: huge crisp clock + date + 10-segment battery card + ready to continue.
    let wanted_clock = ((h as f32 * 0.25).round() as u32).clamp(76, 168);
    let clock_fs = fit_clock_size(text, &snap.clock, wanted_clock, left_w);
    let date_fs = if c.h <= 768 { 20u32 } else { 23u32 };
    let date_px = type_scale::px(date_fs) as i32;

    let clock_baseline = y + (clock_fs as i32 * 84 / 100);
    text.draw(c, Face::Title, clock_fs, x, clock_baseline, INK_CLOCK, &snap.clock);

    let date_y = clock_baseline + (c.h / 42).clamp(14, 26) + date_px * 4 / 5;
    let date_fit = text.fit(Face::Body, date_fs, &snap.date, left_w);
    text.draw(c, Face::Body, date_fs, x, date_y, INK_MUTED, &date_fit);

    let card_y = date_y + (c.h / 34).clamp(16, 30);
    let card_h = paint_battery_card(c, text, snap, x, card_y, left_w, retro);

    let cont_y = card_y + card_h + (c.h / 34).clamp(16, 30);
    if cont_y + 44 <= y + h {
        paint_continue_block(c, text, snap, x, cont_y, left_w);
    }

    // Right column: dimmed 90s CRT TV + sleeping pet + cocoa mug on walnut ledge.
    paint_crt_vignette(c, snap, right_x, y, right_w, h);
}

fn paint_square_body(
    c: &mut Canvas,
    text: &mut Text,
    snap: &Snapshot,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    retro: bool,
) {
    let wanted_clock = ((h as f32 * 0.145).round() as u32).clamp(84, 172);
    let clock_fs = fit_clock_size(text, &snap.clock, wanted_clock, w);
    let clock_w = text.width(Face::Title, clock_fs, &snap.clock);
    let clock_baseline = y + (clock_fs as i32 * 86 / 100);
    text.draw(c, Face::Title, clock_fs, x + (w - clock_w) / 2, clock_baseline, INK_CLOCK, &snap.clock);

    let date_fs = 24u32;
    let date_px = type_scale::px(date_fs) as i32;
    let date_fit = text.fit(Face::Body, date_fs, &snap.date, w);
    let date_w = text.width(Face::Body, date_fs, &date_fit);
    let date_y = clock_baseline + 24 + date_px * 4 / 5;
    text.draw(c, Face::Body, date_fs, x + (w - date_w) / 2, date_y, INK_MUTED, &date_fit);

    let card_w = (w * 78 / 100).min(960).max(320);
    let card_x = x + (w - card_w) / 2;
    let card_y = date_y + 28;
    let card_h = paint_battery_card(c, text, snap, card_x, card_y, card_w, retro);

    let cont_reserve = if snap.game_title.is_some() { 96 } else { 0 };
    let vig_y = card_y + card_h + 24;
    let vig_h = (y + h - cont_reserve - vig_y).max(160);
    paint_crt_vignette(c, snap, x, vig_y, w, vig_h);

    if snap.game_title.is_some() {
        let cont_y = (vig_y + vig_h + 18).min(y + h - 78);
        paint_continue_block(c, text, snap, card_x, cont_y, card_w);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font_style::{FontStyle, RetroLetters};
    use crate::settings::TextSize;

    fn render_panel(
        panel: (u32, u32),
        style: FontStyle,
        letters: RetroLetters,
        size: TextSize,
        snap: &Snapshot,
    ) -> Vec<u32> {
        let prev_style = font_style::get();
        let prev_letters = font_style::retro_letters();
        let prev_size = type_scale::get();
        font_style::set(style);
        font_style::set_retro_letters(letters);
        type_scale::set(size);

        let logical = crate::scaled_layout::logical_size_for(panel, false);
        let n = if logical.0 == panel.0 * 2 && logical.1 == panel.1 * 2 { 2 } else { 1 };
        let mut buf = vec![0u32; (panel.0 * panel.1) as usize];
        let mut c = if n == 2 {
            Canvas::screen(&mut buf, panel, 2)
        } else {
            Canvas::new(&mut buf, panel.0, panel.1)
        };
        let mut text = Text::new();
        paint(&mut c, &mut text, snap);

        font_style::set(prev_style);
        font_style::set_retro_letters(prev_letters);
        type_scale::set(prev_size);
        buf
    }

    fn dark_fraction(buf: &[u32]) -> f32 {
        let dark = buf
            .iter()
            .filter(|&&px| {
                let r = (px >> 16) & 0xff;
                let g = (px >> 8) & 0xff;
                let b = px & 0xff;
                r <= 24 && g <= 24 && b <= 24
            })
            .count();
        dark as f32 / buf.len().max(1) as f32
    }

    fn bright_pixels(buf: &[u32]) -> usize {
        buf.iter()
            .filter(|&&px| {
                let r = (px >> 16) & 0xff;
                let g = (px >> 8) & 0xff;
                let b = px & 0xff;
                r >= 160 || g >= 160 || b >= 160
            })
            .count()
    }

    #[test]
    fn oled_dark_majority_and_visible_clock_and_battery_across_all_screens() {
        let snap = sample_snapshot(0);
        for &(panel, style, letters, size) in &[
            ((640, 480), FontStyle::Retro, RetroLetters::Departure, TextSize::Normal),
            ((640, 480), FontStyle::Retro, RetroLetters::Departure, TextSize::Large),
            ((720, 720), FontStyle::Retro, RetroLetters::Departure, TextSize::Normal),
            ((720, 720), FontStyle::Retro, RetroLetters::Departure, TextSize::Large),
            ((1024, 768), FontStyle::Retro, RetroLetters::Pixelify, TextSize::Large),
            ((1280, 720), FontStyle::Barlow, RetroLetters::Departure, TextSize::Normal),
            ((1920, 1080), FontStyle::Retro, RetroLetters::Departure, TextSize::Normal),
            ((1920, 1080), FontStyle::Barlow, RetroLetters::Departure, TextSize::Large),
        ] {
            let buf = render_panel(panel, style, letters, size, &snap);
            let dark = dark_fraction(&buf);
            assert!(
                dark > 0.70,
                "{panel:?} {style:?}/{size:?}: expected >70% OLED-dark pixels, got {:.1}%",
                dark * 100.0
            );
            let bright = bright_pixels(&buf);
            assert!(
                bright > 400,
                "{panel:?} {style:?}/{size:?}: expected visible clock/battery pixels, got {bright}"
            );
            // Outer 4-px screen border stays clean OLED black (no overflow onto edges).
            let (w, h) = (panel.0 as usize, panel.1 as usize);
            let edge_lit = (0..w)
                .flat_map(|x| [buf[x], buf[(h - 1) * w + x]])
                .chain((0..h).flat_map(|y| [buf[y * w], buf[y * w + w - 1]]))
                .filter(|&px| (px & 0xffffff) != OLED_BLACK)
                .count();
            assert_eq!(edge_lit, 0, "{panel:?} {style:?}/{size:?}: outer edge overflowed");
        }
    }

    #[test]
    fn companion_changes_the_record_player_on_the_clock_at_every_size() {
        use crate::room_props::Pet;
        for panel in [(640, 480), (1024, 768), (1280, 720)] {
            for i in 0..4 {
                let pictures = [Some(Pet::Cat), Some(Pet::JackRussell), Some(Pet::Maltese), None].map(|companion| {
                    let snap = Snapshot { companion, ..sample_snapshot(i) };
                    render_panel(panel, FontStyle::Retro, RetroLetters::Departure, TextSize::Normal, &snap)
                });
                for (n, frame) in pictures.iter().enumerate() {
                    for other in &pictures[..n] {
                        let changed = frame.iter().zip(other).filter(|(a, b)| a != b).count();
                        assert!(changed > 40, "{panel:?} frame {i}: only {changed} pixels changed");
                    }
                }
            }
        }
    }

    #[test]
    fn battery_segments_reflect_charge_level() {
        let low = Snapshot { battery_percent: Some(20), ..sample_snapshot(0) };
        let high = Snapshot { battery_percent: Some(90), ..sample_snapshot(0) };
        let buf_low = render_panel((1280, 720), FontStyle::Retro, RetroLetters::Departure, TextSize::Normal, &low);
        let buf_high = render_panel((1280, 720), FontStyle::Retro, RetroLetters::Departure, TextSize::Normal, &high);
        let count_accent = |buf: &[u32]| {
            buf.iter()
                .filter(|&&px| matches!(px & 0xffffff, ACCENT_AMBER | ACCENT_MINT))
                .count()
        };
        assert!(
            count_accent(&buf_high) > count_accent(&buf_low) * 2,
            "90% battery must light substantially more segment pixels than 20%"
        );
    }

    #[test]
    fn oled_drift_shifts_pixels_between_minute_0_and_minute_1() {
        assert_eq!(drift_offset(0), (0, 0));
        assert_eq!(drift_offset(1), (DRIFT_PX, 0));
        assert_ne!(drift_offset(0), drift_offset(1));

        // Keep clock text identical so only the 4 px OLED drift (and sleeping pet frame) moves pixels.
        let s0 = sample_snapshot(0);
        let mut s1 = sample_snapshot(0);
        s1.minute_index = 1;
        let b0 = render_panel((1280, 720), FontStyle::Retro, RetroLetters::Departure, TextSize::Normal, &s0);
        let b1 = render_panel((1280, 720), FontStyle::Retro, RetroLetters::Departure, TextSize::Normal, &s1);

        // Verify the upper-left clock region actually shifted right by DRIFT_PX pixels.
        let w = 1280usize;
        let mut shifted_matches = 0usize;
        let mut unshifted_diffs = 0usize;
        for y in 80..260 {
            for x in 40..560 {
                let p0 = b0[y * w + x];
                if (p0 & 0xffffff) == INK_CLOCK {
                    if b1[y * w + x + DRIFT_PX as usize] == p0 {
                        shifted_matches += 1;
                    }
                    if b1[y * w + x] != p0 {
                        unshifted_diffs += 1;
                    }
                }
            }
        }
        assert!(shifted_matches > 200, "clock pixels should match after +{DRIFT_PX} px drift");
        assert!(unshifted_diffs > 100, "minute 0 and minute 1 must differ in place");
    }

    #[test]
    fn state_machine_enters_on_charging_idle_ticks_once_per_minute_and_wakes_on_any_button() {
        let t0 = Instant::now();
        let mut dock = DeskDock::with_delay(t0, Duration::from_secs(120));

        // Not charging: stays idle.
        assert_eq!(dock.tick(t0, false, 100), Tick::Idle);
        assert!(!dock.is_active());

        // Charging, before idle threshold: waits until threshold.
        assert_eq!(
            dock.tick(t0 + Duration::from_secs(60), true, 100),
            Tick::WaitUntil(t0 + Duration::from_secs(120))
        );
        assert!(!dock.is_active());

        // Reaches idle threshold while charging: enters and schedules next frame in 60 s.
        let t_enter = t0 + Duration::from_secs(120);
        assert_eq!(dock.tick(t_enter, true, 100), Tick::RepaintAt(t_enter + FRAME_INTERVAL));
        assert!(dock.is_active());

        // 30 s later in same minute: does not repaint (0% GPU idle).
        assert_eq!(
            dock.tick(t_enter + Duration::from_secs(30), true, 100),
            Tick::WaitUntil(t_enter + FRAME_INTERVAL)
        );

        // Next minute: repaints once and schedules +60 s.
        let t_min1 = t_enter + FRAME_INTERVAL;
        assert_eq!(dock.tick(t_min1, true, 101), Tick::RepaintAt(t_min1 + FRAME_INTERVAL));

        // Any single button press exits immediately and consumes the press.
        assert!(dock.on_button(t_min1 + Duration::from_secs(5)));
        assert!(!dock.is_active());
        // A second button press while inactive is not consumed.
        assert!(!dock.on_button(t_min1 + Duration::from_secs(6)));
    }

    #[test]
    fn only_the_free_grown_up_shelf_opens_it() {
        let shelf = Place { enabled: true, charging: true, kids: false, free_shelf: true };
        assert!(shelf.eligible());
        assert!(!Place { kids: true, ..shelf }.eligible(), "never in Kids Mode or its pages");
        assert!(!Place { free_shelf: false, ..shelf }.eligible());
        assert!(!Place { charging: false, ..shelf }.eligible());
        assert!(!Place { enabled: false, ..shelf }.eligible());
    }

    #[test]
    fn after_a_game_or_kids_mode_the_full_idle_time_starts_over() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut dock = DeskDock::with_delay(t0, IDLE_BEFORE_ENTER);
        // 110 s idle on the shelf, then a 30 minute game (or Kids Mode): the shelf is no place for the clock meanwhile.
        assert_eq!(dock.tick(at(110), true, 1), Tick::WaitUntil(at(120)));
        assert_eq!(dock.tick(at(111), false, 1), Tick::Idle);
        assert_eq!(dock.tick(at(1900), false, 31), Tick::Idle);
        // Back on the shelf: two real minutes from here, not at once.
        assert_eq!(dock.tick(at(1901), true, 31), Tick::WaitUntil(at(1900 + 120)));
        assert!(!dock.is_active());
        assert_eq!(dock.tick(at(2019), true, 33), Tick::WaitUntil(at(2020)));
        assert!(matches!(dock.tick(at(2020), true, 33), Tick::RepaintAt(_)));
        assert!(dock.is_active());
        // Kids Mode entered while it shows: it goes at once.
        assert_eq!(dock.tick(at(2030), false, 33), Tick::Left);
        assert!(!dock.is_active());
    }

    #[test]
    fn the_waking_touch_or_press_is_used_up_with_its_whole_gesture() {
        use crate::pad::Button;
        use crate::touch::Phase;
        let t0 = Instant::now();
        let woken = || {
            let mut dock = DeskDock::with_delay(t0, Duration::ZERO);
            assert!(matches!(dock.tick(t0, true, 0), Tick::RepaintAt(_)));
            dock
        };
        // A tap: down wakes, its moves and its lift go nowhere; the next tap is the shelf's.
        let mut dock = woken();
        for phase in [Phase::Down, Phase::Move, Phase::Move, Phase::Up] {
            assert!(dock.wake(t0, Input::Touch(phase)), "{phase:?} of the waking touch");
        }
        assert!(!dock.is_active());
        assert!(!dock.wake(t0, Input::Touch(Phase::Down)), "the next touch opens what it touches");
        // A press: held (the repeat) and released, all used up; another button meanwhile is the shelf's.
        let mut dock = woken();
        assert!(dock.wake(t0, Input::Press(Button::East)));
        assert!(dock.wake(t0, Input::Press(Button::East)), "the held key's repeat");
        assert!(!dock.wake(t0, Input::Press(Button::Down)), "another key is the shelf's");
        assert!(!dock.wake(t0, Input::Release(Button::Down)));
        assert!(dock.wake(t0, Input::Release(Button::East)), "its release");
        assert!(!dock.wake(t0, Input::Press(Button::East)), "pressed again: the shelf's");
        // Not on screen: nothing is used up, and the input counts as activity.
        let mut dock = DeskDock::with_delay(t0, IDLE_BEFORE_ENTER);
        assert!(!dock.wake(t0 + Duration::from_secs(100), Input::Touch(Phase::Down)));
        assert_eq!(dock.tick(t0 + Duration::from_secs(130), true, 0), Tick::WaitUntil(t0 + Duration::from_secs(220)));
    }

    fn write_rgb_png(path: &Path, w: u32, h: u32, buf: &[u32]) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let file = std::fs::File::create(path).expect("create png");
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().expect("png header");
        let mut rgb = Vec::with_capacity(buf.len() * 3);
        for &px in buf {
            rgb.push(((px >> 16) & 0xff) as u8);
            rgb.push(((px >> 8) & 0xff) as u8);
            rgb.push((px & 0xff) as u8);
        }
        writer.write_image_data(&rgb).expect("png data");
    }

    fn sample_game_frame() -> Image {
        // Cozy pixel-art RPG meadow & castle scene for the CRT cover preview.
        let (w, h) = (160u32, 120u32);
        let mut px = vec![0u32; (w * h) as usize];
        for y in 0..h {
            for x in 0..w {
                let col = if y < 56 {
                    // Twilight sky gradient.
                    mix(0x1f2f5c, 0xc96d4b, y * 255 / 56)
                } else if y < 74 {
                    // Distant purple hills.
                    let ridge = 56 + (((x as i32 * 3 + 10) / 14).rem_euclid(5) as u32) * 2;
                    if y < ridge { mix(0x1f2f5c, 0xc96d4b, (y * 255 / 56).min(255)) } else { 0x3b3556 }
                } else {
                    // Warm emerald grass with golden path in center.
                    let path_w = 10 + (y - 74) / 2;
                    let dx = (x as i32 - 80).abs() as u32;
                    if dx < path_w { 0xc9a96e } else if (x + y) % 7 == 0 { 0x457c4b } else { 0x34643c }
                };
                px[(y * w + x) as usize] = 0xff00_0000 | col;
            }
        }
        // Small warm pixel castle silhouette on the hill.
        for y in 42..66 {
            for x in 68..92 {
                let tower = x < 74 || x >= 86 || y >= 50;
                if tower {
                    let window = (y == 54 || y == 55) && (x == 79 || x == 80 || x == 70 || x == 88);
                    px[(y * w + x) as usize] = if window { 0xfff5c969 } else { 0xff2b263d };
                }
            }
        }
        Image { w, h, px }
    }

    #[test]
    #[ignore]
    fn render_preview_gallery() {
        let out_dir = std::env::var_os("POCKETUI_DESK_DOCK_OUT")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("desk-dock-preview"));
        let base = sample_snapshot(0);
        let mut with_cover = sample_snapshot(0);
        with_cover.cover = Some(sample_game_frame());
        let mut drift_m1 = sample_snapshot(0);
        drift_m1.minute_index = 1;
        drift_m1.clock = "22:48".to_string();

        let cases: &[(&str, (u32, u32), FontStyle, RetroLetters, TextSize, &Snapshot)] = &[
            ("1920x1080-retro-normal.png", (1920, 1080), FontStyle::Retro, RetroLetters::Departure, TextSize::Normal, &base),
            ("1920x1080-retro-cover.png", (1920, 1080), FontStyle::Retro, RetroLetters::Departure, TextSize::Normal, &with_cover),
            ("1920x1080-barlow-normal.png", (1920, 1080), FontStyle::Barlow, RetroLetters::Departure, TextSize::Normal, &base),
            ("1920x1080-barlow-large.png", (1920, 1080), FontStyle::Barlow, RetroLetters::Departure, TextSize::Large, &base),
            ("1280x720-retro-normal-m0.png", (1280, 720), FontStyle::Retro, RetroLetters::Departure, TextSize::Normal, &base),
            ("1280x720-retro-normal-m1.png", (1280, 720), FontStyle::Retro, RetroLetters::Departure, TextSize::Normal, &drift_m1),
            ("1280x720-barlow-large.png", (1280, 720), FontStyle::Barlow, RetroLetters::Departure, TextSize::Large, &base),
            ("1024x768-pixelify-large.png", (1024, 768), FontStyle::Retro, RetroLetters::Pixelify, TextSize::Large, &base),
            ("720x720-retro-normal.png", (720, 720), FontStyle::Retro, RetroLetters::Departure, TextSize::Normal, &base),
            ("720x720-retro-large.png", (720, 720), FontStyle::Retro, RetroLetters::Departure, TextSize::Large, &base),
            ("720x720-barlow-normal.png", (720, 720), FontStyle::Barlow, RetroLetters::Departure, TextSize::Normal, &with_cover),
            ("640x480-retro-normal.png", (640, 480), FontStyle::Retro, RetroLetters::Departure, TextSize::Normal, &base),
            ("640x480-retro-large.png", (640, 480), FontStyle::Retro, RetroLetters::Departure, TextSize::Large, &base),
        ];
        for &(name, panel, style, letters, size, snap) in cases {
            let buf = render_panel(panel, style, letters, size, snap);
            write_rgb_png(&out_dir.join(name), panel.0, panel.1, &buf);
        }
    }
}
