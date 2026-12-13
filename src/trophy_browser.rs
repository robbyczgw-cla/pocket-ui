//! Per-game RetroAchievements browser (opened from a game card on all devices) and the optional
//! dual-screen lower trophy panel (Linux RG DS Plus and Android dual-screen handhelds).
//!
//! Pure state, filtering, ordering, and native-canvas painters (`Paint::Native` via `Canvas` + `Text`).
//! No network calls happen here: `App` loads the cached `GameSet` immediately from disk and refreshes
//! asynchronously in the background when signed in and on Wi-Fi.

use std::path::{Path, PathBuf};

use crate::achievements::snapshot::{GameSet, Summary, Trophy};
use crate::gfx::{mix, Canvas};
use crate::image::Image;
use crate::kit;
use crate::pad::Button;
use crate::palette::{pal, STRIPE};
use crate::retro;
use crate::text::{Face, Text};
use crate::touch::{Area, HitMap};
use crate::type_scale;

/// Gold colour for Hardcore unlocks and Mastered badges.
pub const GOLD: u32 = 0xe6b83c;
/// Silver colour for Softcore unlocks.
pub const SILVER: u32 = 0xb8c4d0;

/// Filter tab for the per-game trophy list (`X`, `L1`/`R1`, or `Left`/`Right`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Filter {
    /// Locked achievements first (ready to hunt), then unlocked achievements.
    #[default]
    All,
    /// Only locked achievements.
    Locked,
    /// Only unlocked achievements (Hardcore first, then Softcore).
    Unlocked,
}

impl Filter {
    pub const ALL: [Filter; 3] = [Filter::All, Filter::Locked, Filter::Unlocked];

    pub fn label(self) -> &'static str {
        match self {
            Filter::All => "All",
            Filter::Locked => "Locked",
            Filter::Unlocked => "Unlocked",
        }
    }

    pub fn next(self) -> Filter {
        match self {
            Filter::All => Filter::Locked,
            Filter::Locked => Filter::Unlocked,
            Filter::Unlocked => Filter::All,
        }
    }

    pub fn prev(self) -> Filter {
        match self {
            Filter::All => Filter::Unlocked,
            Filter::Locked => Filter::All,
            Filter::Unlocked => Filter::Locked,
        }
    }
}

/// Loading and data state of the per-game trophy browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BrowserState {
    NotSignedIn,
    Loading {
        /// Known tally while the full achievement list loads in the background.
        summary: Option<Summary>,
    },
    NoSet,
    OfflineEmpty {
        summary: Option<Summary>,
    },
    Ready {
        set: GameSet,
        offline_cached: bool,
        refreshing: bool,
    },
}

/// What a button press in the trophy browser asks the App to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowserAction {
    Nothing,
    Close,
    Refresh,
}

/// Interactive state for the full-screen per-game RetroAchievements browser.
#[derive(Clone, Debug)]
pub struct TrophyBrowser {
    pub system: String,
    pub system_label: String,
    pub game_title: String,
    pub rom: PathBuf,
    pub stripe: u32,
    pub state: BrowserState,
    pub filter: Filter,
    /// Selected index into [`Self::visible_indices`].
    pub sel: usize,
    /// Index of the first visible card in [`Self::visible_indices`].
    pub top: usize,
}

/// Layout geometry reported by a paint pass, used for touch hit-testing and layout guard tests.
#[derive(Clone, Debug)]
pub struct PaintLayout {
    pub filter_areas: [(Filter, Area); 3],
    pub visible_cards: Vec<(usize, Area)>,
    pub list_top: i32,
    pub list_bottom: i32,
}

impl Default for PaintLayout {
    fn default() -> Self {
        let z = Area::new(0, 0, 0, 0);
        PaintLayout {
            filter_areas: [(Filter::All, z), (Filter::Locked, z), (Filter::Unlocked, z)],
            visible_cards: Vec::new(),
            list_top: 0,
            list_bottom: 0,
        }
    }
}

/// Ordered indices into `achievements` for `filter`:
/// - `All`: locked first, then unlocked (hardcore before softcore), preserving original order inside each group.
/// - `Locked`: only locked achievements, in original order.
/// - `Unlocked`: only unlocked achievements (hardcore before softcore), in original order.
pub fn ordered_indices(achievements: &[Trophy], filter: Filter) -> Vec<usize> {
    let locked = || achievements.iter().enumerate().filter(|(_, a)| !a.is_unlocked()).map(|(i, _)| i);
    let hardcore = || achievements.iter().enumerate().filter(|(_, a)| a.hardcore).map(|(i, _)| i);
    let softcore = || achievements.iter().enumerate().filter(|(_, a)| a.unlocked && !a.hardcore).map(|(i, _)| i);
    match filter {
        Filter::All => locked().chain(hardcore()).chain(softcore()).collect(),
        Filter::Locked => locked().collect(),
        Filter::Unlocked => hardcore().chain(softcore()).collect(),
    }
}

/// Formats points cleanly for pills (`"1 pt"` / `"10 pts"`).
pub fn points_label(points: u32) -> String {
    if points == 1 {
        "1 pt".to_string()
    } else {
        format!("{points} pts")
    }
}

/// Formats the progress summary line for a `GameSet`.
pub fn progress_line(set: &GameSet) -> String {
    let unlocked = set.unlocked_count();
    let total = set.total();
    let pct = set.percent();
    let earned = set.earned_points();
    let pts = set.total_points();
    if total == 1 {
        format!("{unlocked} of 1 achievement · {pct}% · {earned} of {pts} pts")
    } else {
        format!("{unlocked} of {total} achievements · {pct}% · {earned} of {pts} pts")
    }
}

/// Shorter progress line when a compact panel cannot fit points on the same line.
pub fn compact_progress_line(set: &GameSet) -> String {
    let unlocked = set.unlocked_count();
    let total = set.total();
    let pct = set.percent();
    if total == 1 {
        format!("{unlocked} of 1 achievement · {pct}%")
    } else {
        format!("{unlocked} of {total} achievements · {pct}%")
    }
}

/// One-line summary for the game card's `Achievements` action row.
pub fn card_row_line(summary: Option<&Summary>, set: Option<&GameSet>, signed_in: bool) -> String {
    if let Some(s) = set.filter(|s| s.has_set()) {
        if s.mastered() {
            return format!("Mastered · {} of {} achievements", s.unlocked_count(), s.total());
        }
        return compact_progress_line(s);
    }
    if let Some(s) = summary.filter(|s| s.game_id != 0 && s.total > 0) {
        let unlocked = s.unlocked.min(s.total);
        let pct = crate::achievements::case_line::percent(unlocked, s.total);
        if unlocked == s.total {
            return format!("Mastered · {unlocked} of {} achievements", s.total);
        }
        return if s.total == 1 {
            format!("{unlocked} of 1 achievement · {pct}%")
        } else {
            format!("{unlocked} of {} achievements · {pct}%", s.total)
        };
    }
    if signed_in {
        "Browse this game's achievements".into()
    } else {
        "Sign in under Settings to track achievements".into()
    }
}

impl TrophyBrowser {
    pub fn open(
        system: String,
        system_label: String,
        game_title: String,
        rom: PathBuf,
        stripe: u32,
        signed_in: bool,
        cached: Option<GameSet>,
        summary: Option<Summary>,
        will_refresh: bool,
    ) -> TrophyBrowser {
        let state = match cached {
            Some(set) if set.has_set() => BrowserState::Ready {
                set,
                offline_cached: !will_refresh && signed_in,
                refreshing: will_refresh,
            },
            Some(_) if !will_refresh => BrowserState::NoSet,
            _ if !signed_in => BrowserState::NotSignedIn,
            _ if will_refresh => BrowserState::Loading { summary },
            _ => BrowserState::OfflineEmpty { summary },
        };
        TrophyBrowser {
            system,
            system_label,
            game_title,
            rom,
            stripe,
            state,
            filter: Filter::All,
            sel: 0,
            top: 0,
        }
    }

    pub fn set(&self) -> Option<&GameSet> {
        match &self.state {
            BrowserState::Ready { set, .. } => Some(set),
            _ => None,
        }
    }

    pub fn visible_indices(&self) -> Vec<usize> {
        match self.set() {
            Some(set) => ordered_indices(&set.achievements, self.filter),
            None => Vec::new(),
        }
    }

    /// `(all, locked, unlocked)` counts for the filter bar.
    pub fn counts(&self) -> (usize, usize, usize) {
        match self.set() {
            Some(set) => {
                let all = set.achievements.len();
                let unlocked = set.unlocked_count() as usize;
                let locked = all.saturating_sub(unlocked);
                (all, locked, unlocked)
            }
            None => (0, 0, 0),
        }
    }

    pub fn set_filter(&mut self, filter: Filter) {
        if self.filter != filter {
            self.filter = filter;
            self.sel = 0;
            self.top = 0;
        }
    }

    /// Applies a freshly fetched `GameSet` from the background worker.
    pub fn apply_fetched(&mut self, set: GameSet) {
        if !set.has_set() {
            self.state = BrowserState::NoSet;
            self.sel = 0;
            self.top = 0;
            return;
        }
        self.state = BrowserState::Ready {
            set,
            offline_cached: false,
            refreshing: false,
        };
        let len = self.visible_indices().len();
        if len == 0 {
            self.sel = 0;
            self.top = 0;
        } else {
            self.sel = self.sel.min(len - 1);
            self.top = self.top.min(self.sel);
        }
    }

    /// Marks that an online refresh failed (offline or server unreachable): keeps any cached list visible with a calm note.
    pub fn apply_offline(&mut self) {
        match &mut self.state {
            BrowserState::Ready { offline_cached, refreshing, .. } => {
                *offline_cached = true;
                *refreshing = false;
            }
            BrowserState::Loading { summary } => {
                let summary = summary.clone();
                self.state = BrowserState::OfflineEmpty { summary };
            }
            _ => {}
        }
    }

    /// Marks that an online refresh has started.
    pub fn start_refresh(&mut self) {
        match &mut self.state {
            BrowserState::Ready { offline_cached, refreshing, .. } => {
                *offline_cached = false;
                *refreshing = true;
            }
            BrowserState::OfflineEmpty { summary } => {
                let summary = summary.clone();
                self.state = BrowserState::Loading { summary };
            }
            _ => {}
        }
    }

    pub fn hints(&self) -> Vec<(&'static str, &'static str)> {
        match &self.state {
            BrowserState::Ready { .. } => vec![("B", "Back"), ("X", "Filter"), ("Y", "Refresh")],
            BrowserState::OfflineEmpty { .. } => vec![("B", "Back"), ("Y", "Refresh")],
            _ => vec![("B", "Back")],
        }
    }

    pub fn press(&mut self, b: Button, _confirm: Button, cancel: Button) -> BrowserAction {
        if b == cancel {
            return BrowserAction::Close;
        }
        let len = self.visible_indices().len();
        match b {
            Button::Up if len > 0 => {
                self.sel = self.sel.saturating_sub(1);
                if self.sel < self.top {
                    self.top = self.sel;
                }
                BrowserAction::Nothing
            }
            Button::Down if len > 0 => {
                self.sel = (self.sel + 1).min(len - 1);
                BrowserAction::Nothing
            }
            Button::North | Button::R1 | Button::Right if self.set().is_some() => {
                self.set_filter(self.filter.next());
                BrowserAction::Nothing
            }
            Button::L1 | Button::Left if self.set().is_some() => {
                self.set_filter(self.filter.prev());
                BrowserAction::Nothing
            }
            Button::West if matches!(self.state, BrowserState::Ready { refreshing: false, .. } | BrowserState::OfflineEmpty { .. }) => {
                BrowserAction::Refresh
            }
            _ => BrowserAction::Nothing,
        }
    }

    /// Compact state hash for UI sound / nav-probe change detection.
    pub fn mark(&self) -> (u8, u8, usize, usize, usize) {
        let kind = match &self.state {
            BrowserState::NotSignedIn => 0,
            BrowserState::Loading { .. } => 1,
            BrowserState::NoSet => 2,
            BrowserState::OfflineEmpty { .. } => 3,
            BrowserState::Ready { offline_cached, refreshing, .. } => {
                4 + (*offline_cached as u8) + 2 * (*refreshing as u8)
            }
        };
        let count = self.set().map_or(0, |s| s.achievements.len());
        (kind, self.filter as u8, self.sel, self.top, count)
    }
}

/// Optional cached badge PNG lookup from `<data>/achievements/badges/<badge>.png` (never blocks on network).
pub fn cached_badge(data_dir: Option<&Path>, badge: &str) -> Option<Image> {
    let dir = data_dir?;
    let safe: String = badge.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect();
    if safe.is_empty() {
        return None;
    }
    let path = crate::achievements::dir(dir).join("badges").join(format!("{safe}.png"));
    crate::image::load_png(&path)
}

/// Paints a crisp rounded or retro-notched card/panel background.
fn paint_box(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, radius: i32, fill: u32) {
    if retro::on() {
        retro::window(c, x, y, w, h, radius, fill);
    } else {
        c.round_rect(x, y, w, h, radius, fill);
    }
}

/// Paints a pill tag (filter button, status badge, or points pill).
fn paint_pill(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, fill: u32) {
    if retro::on() {
        retro::pill(c, x, y, w, h, h / 2, fill);
    } else {
        c.round_rect(x, y, w, h, (h / 2).max(4), fill);
    }
}

/// Paints a crisp horizontal progress bar with fill percentage `pct` (0..=100).
pub fn paint_progress_bar(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, pct: u32, fill: u32, track: u32) {
    let h = h.max(6);
    let r = if retro::on() { 0 } else { h / 2 };
    if retro::on() {
        c.rect(x, y, w, h, track);
    } else {
        c.round_rect(x, y, w, h, r, track);
    }
    let filled = ((w as i64 * pct.min(100) as i64) / 100) as i32;
    if filled > 0 {
        let fw = filled.max(h.min(w));
        if retro::on() {
            c.rect(x, y, fw, h, fill);
        } else {
            c.round_rect(x, y, fw, h, r, fill);
        }
    }
}

/// Paints a crisp native geometric trophy/status icon (or a cached badge PNG with status border) in `(x, y, size, size)`.
fn paint_status_icon(c: &mut Canvas, x: i32, y: i32, size: i32, trophy: &Trophy, selected: bool, badge: Option<&Image>) {
    let p = pal();
    let accent = if trophy.hardcore {
        GOLD
    } else if trophy.unlocked {
        SILVER
    } else if selected {
        mix(p.label_dust, p.label, 80)
    } else {
        mix(p.spine, p.dust, 110)
    };
    let bg = if selected { mix(p.label, p.ink, 28) } else { mix(p.spine, p.void, 85) };
    let r = if retro::on() { 0 } else { (size / 5).max(4) };
    if retro::on() {
        c.rect(x, y, size, size, accent);
        c.rect(x + 2, y + 2, (size - 4).max(1), (size - 4).max(1), bg);
    } else {
        c.round_rect(x, y, size, size, r, accent);
        c.round_rect(x + 2, y + 2, (size - 4).max(1), (size - 4).max(1), (r - 2).max(2), bg);
    }
    if let Some(img) = badge {
        let pad = 3;
        let inner = (size - 2 * pad).max(4);
        c.blit_scaled(img, x + pad, y + pad, inner, inner);
        return;
    }
    // Crisp native trophy silhouette: cup bowl, stem, base, and handles.
    let cx = x + size / 2;
    let cup_w = (size * 44 / 100).max(8);
    let cup_h = (size * 34 / 100).max(7);
    let cup_x = cx - cup_w / 2;
    let cup_y = y + (size * 22 / 100).max(4);
    let stem_w = (size * 12 / 100).max(3);
    let stem_h = (size * 14 / 100).max(3);
    let base_w = (size * 42 / 100).max(8);
    let base_h = (size * 10 / 100).max(3);
    if trophy.is_unlocked() {
        // Solid cup for unlocked (gold for hardcore, silver for softcore).
        c.rect(cup_x, cup_y, cup_w, cup_h, accent);
        let ear_w = (size * 10 / 100).max(2);
        let ear_h = (cup_h * 55 / 100).max(3);
        c.rect(cup_x - ear_w - 1, cup_y + 2, ear_w, ear_h, accent);
        c.rect(cup_x + cup_w + 1, cup_y + 2, ear_w, ear_h, accent);
        c.rect(cx - stem_w / 2, cup_y + cup_h, stem_w, stem_h, accent);
        c.rect(cx - base_w / 2, cup_y + cup_h + stem_h, base_w, base_h, accent);
        // Hardcore inner sparkle dot.
        if trophy.hardcore {
            let dot = (size / 12).max(2);
            c.rect(cx - dot / 2, cup_y + cup_h / 2 - dot / 2, dot, dot, bg);
        }
    } else {
        // Clean lock / hollow cup mark for locked achievements.
        let t = (size / 14).max(2);
        c.rect(cup_x, cup_y, cup_w, t, accent);
        c.rect(cup_x, cup_y + cup_h - t, cup_w, t, accent);
        c.rect(cup_x, cup_y, t, cup_h, accent);
        c.rect(cup_x + cup_w - t, cup_y, t, cup_h, accent);
        c.rect(cx - stem_w / 2, cup_y + cup_h, stem_w, stem_h, accent);
        c.rect(cx - base_w / 2, cup_y + cup_h + stem_h, base_w, base_h, accent);
    }
}

/// Measures a trophy card's height and wrapped description lines so nothing ever clips or overlaps at any size.
struct CardMeasure {
    height: i32,
    desc_lines: Vec<String>,
    title_px: u32,
    desc_px: u32,
    pill_px: u32,
    icon_size: i32,
    pad_v: i32,
}

fn measure_trophy_card(
    text: &mut Text,
    trophy: &Trophy,
    card_w: i32,
    short: bool,
    max_desc_lines: usize,
) -> CardMeasure {
    let title_px = if short { 28 } else { 30 };
    let desc_px = if short { 22 } else { 24 };
    let pill_px = if short { 20 } else { 22 };
    let pad_h = 20;
    let pad_v = if short { 12 } else { 15 };
    let icon_size = (type_scale::px(title_px) as i32 + type_scale::px(desc_px) as i32 + 6).clamp(38, 64);
    let text_w = (card_w - 2 * pad_h - icon_size - 18).max(120);
    let desc_lines = text.literal(|text| {
        text.wrap_prose_at_most(Face::Body, desc_px, &trophy.description, text_w, max_desc_lines)
    });
    let title_h = type_scale::line(title_px, 6);
    let desc_step = type_scale::line(desc_px, 6);
    let text_h = title_h + 6 + (desc_lines.len().max(1) as i32) * desc_step;
    let height = pad_v * 2 + text_h.max(icon_size);
    CardMeasure {
        height,
        desc_lines,
        title_px,
        desc_px,
        pill_px,
        icon_size,
        pad_v,
    }
}

/// Paints the full-screen per-game RetroAchievements browser onto `c`.
/// Works cleanly across `640x480` (1280x960 logical), `720x720` (1440x1440 logical), `1280x720`, `1920x1080`,
/// and `2560x1600`, in both `Normal` and `Large` text and both `Retro` and `Barlow` fonts.
pub fn paint_trophy_browser(
    c: &mut Canvas,
    text: &mut Text,
    hits: &mut HitMap,
    browser: &mut TrophyBrowser,
    data_dir: Option<&Path>,
) -> PaintLayout {
    let p = pal();
    c.clear(p.void);

    let pad = kit::PAD;
    let left = pad;
    let full_w = (c.w - 2 * pad).max(200);
    let right = left + full_w;
    let short = kit::short_screen(c.h);

    // Top page heading, matching Settings / Older saves header chrome.
    let title_base = kit::header_title(c.h);
    text.draw(c, Face::Title, 50, pad + kit::BTN_PAD, title_base, p.chalk, "Achievements");

    let mut y = kit::header_bottom(c.h) + if short { 8 } else { 14 };
    let hints = browser.hints();
    let foot_top = kit::hint_bar_top(c.h) - if short { 12 } else { 18 };

    // Summary header card with console stripe, game title, progress bar, and optional Mastered badge.
    let head_title_px = if short { 32 } else { 36 };
    let head_sub_px = if short { 22 } else { 26 };
    let inner_pad = 22;
    let stripe_w = STRIPE.max(6);
    let inner_left = left + stripe_w + inner_pad;
    let inner_right = right - inner_pad;
    let inner_w = (inner_right - inner_left).max(140);

    let (summary_opt, set_opt, offline_cached, refreshing) = match &browser.state {
        BrowserState::Ready { set, offline_cached, refreshing } => (Some(set.summary()), Some(set.clone()), *offline_cached, *refreshing),
        BrowserState::Loading { summary } | BrowserState::OfflineEmpty { summary } => (summary.clone(), None, false, matches!(browser.state, BrowserState::Loading { .. })),
        _ => (None, None, false, false),
    };

    let mastered = set_opt.as_ref().is_some_and(GameSet::mastered);
    let mastered_hardcore = set_opt.as_ref().is_some_and(GameSet::mastered_hardcore);
    let pct = set_opt
        .as_ref()
        .map(GameSet::percent)
        .or_else(|| summary_opt.as_ref().filter(|s| s.total > 0).map(|s| crate::achievements::case_line::percent(s.unlocked, s.total)))
        .unwrap_or(0);
    let has_bar = set_opt.as_ref().is_some_and(GameSet::has_set) || summary_opt.as_ref().is_some_and(|s| s.game_id != 0 && s.total > 0);
    let status_note: Option<&str> = if offline_cached {
        Some("Offline, showing cached list")
    } else if refreshing {
        Some("Updating…")
    } else {
        None
    };

    let title_h = type_scale::line(head_title_px, 6);
    let sub_h = type_scale::line(head_sub_px, 6);
    let bar_h = if short { 10 } else { 12 };
    let note_h = if status_note.is_some() { type_scale::line(20, 6) + 4 } else { 0 };
    let card_h = 16 + title_h + 6 + sub_h + if has_bar { 12 + bar_h } else { 0 } + note_h + 16;

    paint_box(c, left, y, full_w, card_h, if short { 14 } else { 18 }, p.pill);
    c.rect(left, y + if retro::on() { retro::U } else { 8 }, stripe_w, (card_h - if retro::on() { 2 * retro::U } else { 16 }).max(4), browser.stripe);

    let mut cy = y + 16 + type_scale::px(head_title_px) as i32;
    let mut title_room = inner_w;
    if mastered {
        let badge_txt = if mastered_hardcore { "Mastered (Hardcore)" } else { "Mastered" };
        let bp = 22u32;
        let bw = text.width(Face::Body, bp, badge_txt) + 28;
        let bh = type_scale::row(34, bp);
        let bx = inner_right - bw;
        let by = cy - bh + type_scale::px(bp) as i32 / 3;
        paint_pill(c, bx, by, bw, bh, GOLD);
        text.draw(c, Face::Body, bp, bx + 14, by + bh / 2 + type_scale::mid(bp), p.ink, badge_txt);
        title_room = (bx - 16 - inner_left).max(120);
    }
    let game_name = text.literal(|text| text.fit(Face::Title, head_title_px, &browser.game_title, title_room));
    text.literal(|text| text.draw(c, Face::Title, head_title_px, inner_left, cy, p.chalk, &game_name));

    cy += sub_h + 4;
    let stats_line = if let Some(set) = set_opt.as_ref() {
        let full = progress_line(set);
        if text.width(Face::Body, head_sub_px, &full) <= inner_w {
            full
        } else {
            compact_progress_line(set)
        }
    } else if let Some(sum) = summary_opt.as_ref().filter(|s| s.game_id != 0 && s.total > 0) {
        let unlocked = sum.unlocked.min(sum.total);
        let p_val = crate::achievements::case_line::percent(unlocked, sum.total);
        format!("{unlocked} of {} achievements · {p_val}%", sum.total)
    } else {
        browser.system_label.clone()
    };
    if set_opt.is_some() || summary_opt.as_ref().is_some_and(|s| s.game_id != 0 && s.total > 0) {
        let fitted = text.fit(Face::Body, head_sub_px, &stats_line, inner_w);
        text.draw(c, Face::Body, head_sub_px, inner_left, cy, p.amber, &fitted);
    } else {
        let fitted = text.literal(|text| text.fit(Face::Body, head_sub_px, &stats_line, inner_w));
        text.literal(|text| text.draw(c, Face::Body, head_sub_px, inner_left, cy, p.dust, &fitted));
    }

    if has_bar {
        let by = cy + 12;
        let fill_color = if mastered || set_opt.as_ref().is_some_and(|s| s.hardcore_count() > 0 && s.hardcore_count() == s.unlocked_count()) {
            GOLD
        } else {
            p.amber
        };
        let track = mix(p.pill, p.chalk, 50);
        paint_progress_bar(c, inner_left, by, inner_w, bar_h, pct, fill_color, track);
        cy = by + bar_h;
    }
    if let Some(note) = status_note {
        let ny = cy + type_scale::px(20) as i32 + 6;
        let fitted = text.fit(Face::Body, 20, note, inner_w);
        text.draw(c, Face::Body, 20, inner_left, ny, p.dust, &fitted);
    }

    y += card_h + if short { 12 } else { 16 };

    let mut layout = PaintLayout {
        list_top: y,
        list_bottom: foot_top,
        ..Default::default()
    };

    // Non-ready states (Not signed in, Loading, No set, Offline empty).
    if !matches!(browser.state, BrowserState::Ready { .. }) {
        let (heading, body): (&str, &str) = match &browser.state {
            BrowserState::NotSignedIn => (
                "Not signed in",
                "Sign in under Settings › Playing › RetroAchievements to browse and unlock achievements for your games.",
            ),
            BrowserState::Loading { .. } => (
                "Loading achievements…",
                "Fetching this game's achievement list from RetroAchievements.",
            ),
            BrowserState::NoSet => (
                "No achievements for this game",
                "RetroAchievements has no achievement set for this version of the game.",
            ),
            BrowserState::OfflineEmpty { .. } => (
                "Offline",
                "Couldn't reach RetroAchievements and no cached list is saved yet. Connect to Wi-Fi and press Y to refresh.",
            ),
            BrowserState::Ready { .. } => unreachable!(),
        };
        let box_h = ((foot_top - y) / 2).clamp(150, 260);
        let box_y = y + ((foot_top - y - box_h) / 3).max(8);
        paint_box(c, left, box_y, full_w, box_h, 18, p.spine);
        let bx = left + 28;
        let bw = (full_w - 56).max(140);
        let h_base = box_y + 28 + type_scale::px(34) as i32;
        let h_fit = text.fit(Face::Title, 34, heading, bw);
        text.draw(c, Face::Title, 34, bx, h_base, p.chalk, &h_fit);
        let mut py = h_base + type_scale::line(26, 10);
        for line in text.wrap_prose(Face::Body, 26, body, bw) {
            if py > box_y + box_h - 14 {
                break;
            }
            text.draw(c, Face::Body, 26, bx, py, p.dust, &line);
            py += type_scale::line(26, 8);
        }
        kit::pill_hints(c, text, hits, &hints);
        return layout;
    }

    // Filter bar: All (N), Locked (L), Unlocked (U).
    let (all_n, locked_n, unlocked_n) = browser.counts();
    let filter_px = if short { 22 } else { 26 };
    let filter_h = type_scale::row(if short { 42 } else { 48 }, filter_px);
    let filter_gap = 12;
    let mut fx = left;
    for (idx, (f, count)) in [(Filter::All, all_n), (Filter::Locked, locked_n), (Filter::Unlocked, unlocked_n)].into_iter().enumerate() {
        let active = browser.filter == f;
        let label = format!("{} ({count})", crate::i18n::tr(f.label()));
        let tw = text.literal(|text| text.width(Face::Body, filter_px, &label));
        let pw = (tw + 32).min((full_w - 2 * filter_gap) / 3);
        let area = Area::new(fx, y, pw, filter_h);
        layout.filter_areas[idx] = (f, area);
        paint_pill(c, fx, y, pw, filter_h, if active { p.chalk } else { p.pill });
        let fitted = text.literal(|text| text.fit(Face::Body, filter_px, &label, pw - 16));
        let fw = text.literal(|text| text.width(Face::Body, filter_px, &fitted));
        text.literal(|text| {
            text.draw(
                c,
                Face::Body,
                filter_px,
                fx + (pw - fw) / 2,
                y + filter_h / 2 + type_scale::mid(filter_px),
                if active { p.ink } else { p.dust },
                &fitted,
            )
        });
        fx += pw + filter_gap;
    }

    y += filter_h + if short { 10 } else { 14 };
    layout.list_top = y;
    layout.list_bottom = foot_top;

    let visible = browser.visible_indices();
    let set = browser.set().cloned().unwrap_or_default();
    if visible.is_empty() {
        let msg = match browser.filter {
            Filter::Locked => "Every achievement of this game is unlocked.",
            Filter::Unlocked => "No unlocked achievements yet.",
            Filter::All => "No achievements for this game.",
        };
        let by = y + 48;
        let fitted = text.fit(Face::Body, 28, msg, full_w - 40);
        text.draw(c, Face::Body, 28, left + 20, by, p.dust, &fitted);
        kit::pill_hints(c, text, hits, &hints);
        return layout;
    }

    // Clamp selection & measure cards to ensure selected card is always wholly visible inside [y, foot_top].
    browser.sel = browser.sel.min(visible.len() - 1);
    let scrollbar_reserve = 22;
    let card_w = (full_w - scrollbar_reserve).max(200);
    let card_gap = if short { 8 } else { 10 };
    let max_desc_lines = if short { 2 } else { 3 };
    let avail_h = (foot_top - y).max(80);

    let measures: Vec<CardMeasure> = visible
        .iter()
        .map(|&idx| measure_trophy_card(text, &set.achievements[idx], card_w, short, max_desc_lines))
        .collect();

    // Ensure `browser.top <= browser.sel`, and advance `browser.top` while `browser.sel` would fall past `avail_h`.
    if browser.sel < browser.top {
        browser.top = browser.sel;
    }
    while browser.top < browser.sel {
        let used: i32 = (browser.top..=browser.sel)
            .map(|i| measures[i].height + if i > browser.top { card_gap } else { 0 })
            .sum();
        if used <= avail_h {
            break;
        }
        browser.top += 1;
    }

    // Paint visible cards starting from `browser.top`.
    let mut cy = y;
    let mut shown_count = 0usize;
    for (vis_idx, (&ach_idx, m)) in visible.iter().zip(measures.iter()).enumerate().skip(browser.top) {
        if shown_count > 0 && cy + m.height > foot_top {
            break;
        }
        let trophy = &set.achievements[ach_idx];
        let selected = vis_idx == browser.sel;
        let card_bg = if selected { p.label } else { p.spine };
        let fg = if selected { p.ink } else { p.chalk };
        let dim = if selected { p.label_dust } else { p.dust };

        let draw_h = m.height.min((foot_top - cy).max(40));
        paint_box(c, left, cy, card_w, draw_h, if short { 12 } else { 14 }, card_bg);
        if selected {
            c.rect(left, cy + if retro::on() { retro::U } else { 6 }, STRIPE.max(5), (draw_h - if retro::on() { 2 * retro::U } else { 12 }).max(4), browser.stripe);
        }
        let area = Area::new(left, cy, card_w, draw_h);
        hits.row(area, vis_idx);
        layout.visible_cards.push((vis_idx, area));

        let ix = left + 20;
        let iy = cy + (draw_h - m.icon_size) / 2;
        let badge = cached_badge(data_dir, &trophy.badge);
        paint_status_icon(c, ix, iy, m.icon_size, trophy, selected, badge.as_ref());

        // Right-aligned points + status pills on top row.
        let status_word = if trophy.hardcore {
            "Hardcore"
        } else if trophy.unlocked {
            "Unlocked"
        } else {
            "Locked"
        };
        let pts_str = points_label(trophy.points);
        let pts_w = text.width(Face::Body, m.pill_px, &pts_str) + 20;
        let status_w = text.width(Face::Body, m.pill_px, status_word) + 20;
        let pill_h = type_scale::row(if short { 28 } else { 32 }, m.pill_px);
        let pill_y = cy + m.pad_v;
        let mut rx = left + card_w - 18;

        // Points pill
        rx -= pts_w;
        let pts_bg = if selected { mix(p.label, p.ink, 35) } else { p.pill };
        paint_pill(c, rx, pill_y, pts_w, pill_h, pts_bg);
        let pts_tw = text.width(Face::Body, m.pill_px, &pts_str);
        text.draw(c, Face::Body, m.pill_px, rx + (pts_w - pts_tw) / 2, pill_y + pill_h / 2 + type_scale::mid(m.pill_px), fg, &pts_str);

        // Status pill
        rx -= 8 + status_w;
        let (st_bg, st_fg) = if trophy.hardcore {
            (GOLD, p.ink)
        } else if trophy.unlocked {
            (SILVER, p.ink)
        } else if selected {
            (mix(p.label, p.ink, 25), p.label_dust)
        } else {
            (mix(p.spine, p.void, 90), p.dust)
        };
        paint_pill(c, rx, pill_y, status_w, pill_h, st_bg);
        let st_tw = text.width(Face::Body, m.pill_px, status_word);
        text.draw(c, Face::Body, m.pill_px, rx + (status_w - st_tw) / 2, pill_y + pill_h / 2 + type_scale::mid(m.pill_px), st_fg, status_word);

        // Trophy title (fitted cleanly left of the status pill).
        let tx = ix + m.icon_size + 18;
        let title_room = (rx - 14 - tx).max(80);
        let title_base = cy + m.pad_v + type_scale::px(m.title_px) as i32;
        let fitted_title = text.literal(|text| text.fit(Face::Title, m.title_px, &trophy.title, title_room));
        text.literal(|text| text.draw(c, Face::Title, m.title_px, tx, title_base, fg, &fitted_title));

        // Wrapped description below title.
        let desc_step = type_scale::line(m.desc_px, 6);
        let mut dy = title_base + 6 + type_scale::px(m.desc_px) as i32;
        for line in &m.desc_lines {
            if dy > cy + draw_h - 6 {
                break;
            }
            text.literal(|text| text.draw(c, Face::Body, m.desc_px, tx, dy, dim, line));
            dy += desc_step;
        }

        cy += draw_h + card_gap;
        shown_count += 1;
    }

    if visible.len() > shown_count && shown_count > 0 {
        kit::scrollbar(c, y, avail_h, browser.top, shown_count, visible.len());
    }
    hits.list(browser.sel, visible.len(), 0.0, 80.0);
    kit::pill_hints(c, text, hits, &hints);
    layout
}

/// Content shown by the dual-screen lower achievements panel (`LowerMode::Achievements`).
#[derive(Clone, Debug)]
pub enum LowerTrophiesData {
    Ready {
        set: GameSet,
        offline_cached: bool,
    },
    Loading {
        summary: Summary,
    },
    /// The game's progress is known, its list isn't and nothing fetches it now (no Wi-Fi, or the last fetch failed).
    Unavailable {
        summary: Summary,
    },
}

/// What the lower panel says under the progress of a game whose list isn't there ([`LowerTrophiesData`]).
pub fn lower_waiting_text(data: &LowerTrophiesData) -> Option<&'static str> {
    match data {
        LowerTrophiesData::Ready { .. } => None,
        LowerTrophiesData::Loading { .. } => Some("Loading achievements…"),
        LowerTrophiesData::Unavailable { .. } => Some("Couldn't reach RetroAchievements. Is this device online?"),
    }
}

/// Paints the dual-screen lower achievements panel natively at `c.w x c.h` (e.g. Retroid Pocket Duo
/// `1920x1080` or `1280x960`, Linux RG DS Plus `1024x768`). Returns the number of trophy cards painted.
pub fn paint_lower_trophies(
    c: &mut Canvas,
    text: &mut Text,
    game_title: &str,
    system_label: &str,
    stripe: u32,
    data: &LowerTrophiesData,
    data_dir: Option<&Path>,
) -> usize {
    let p = pal();
    c.clear(p.void);

    let (w, h) = (c.w, c.h);
    let pad = (w / 42).clamp(20, 40);
    let full_w = (w - 2 * pad).max(200);
    let left = pad;
    let short = h <= 820;

    // Header summary panel with console stripe, title, progress stats, and progress bar.
    let head_title_px = if short { 32 } else { 38 };
    let head_sub_px = if short { 22 } else { 26 };
    let bar_h = if short { 10 } else { 14 };
    let title_h = type_scale::line(head_title_px, 6);
    let sub_h = type_scale::line(head_sub_px, 6);
    let head_h = 18 + title_h + 6 + sub_h + 14 + bar_h + 18;
    let mut y = pad;

    paint_box(c, left, y, full_w, head_h, if short { 14 } else { 18 }, p.pill);
    let stripe_w = STRIPE.max(6);
    c.rect(left, y + if retro::on() { retro::U } else { 10 }, stripe_w, (head_h - if retro::on() { 2 * retro::U } else { 20 }).max(4), stripe);

    let in_x = left + stripe_w + 22;
    let in_right = left + full_w - 22;
    let in_w = (in_right - in_x).max(140);

    let (pct, stats_text, mastered, mastered_hc, offline_note) = match data {
        LowerTrophiesData::Ready { set, offline_cached } => {
            let line = if text.width(Face::Body, head_sub_px, &progress_line(set)) <= in_w {
                progress_line(set)
            } else {
                compact_progress_line(set)
            };
            (set.percent(), line, set.mastered(), set.mastered_hardcore(), *offline_cached)
        }
        LowerTrophiesData::Loading { summary } | LowerTrophiesData::Unavailable { summary } => {
            let u = summary.unlocked.min(summary.total);
            let pct = crate::achievements::case_line::percent(u, summary.total);
            let line = format!("{u} of {} achievements · {pct}%", summary.total);
            (pct, line, u == summary.total && summary.total > 0, false, false)
        }
    };

    let mut title_room = in_w;
    let t_base = y + 18 + type_scale::px(head_title_px) as i32;
    // Right-aligned badge in header: Mastered pill or system name.
    if mastered {
        let badge = if mastered_hc { "Mastered (Hardcore)" } else { "Mastered" };
        let bp = 22u32;
        let bw = text.width(Face::Body, bp, badge) + 24;
        let bh = type_scale::row(34, bp);
        let bx = in_right - bw;
        let by = t_base - bh + type_scale::px(bp) as i32 / 3;
        paint_pill(c, bx, by, bw, bh, GOLD);
        text.draw(c, Face::Body, bp, bx + 12, by + bh / 2 + type_scale::mid(bp), p.ink, badge);
        title_room = (bx - 16 - in_x).max(120);
    } else if !system_label.is_empty() {
        let sp = 22u32;
        let sw = text.literal(|text| text.width(Face::Body, sp, system_label)).min(in_w / 3);
        let fitted_sys = text.literal(|text| text.fit(Face::Body, sp, system_label, sw));
        let actual_sw = text.literal(|text| text.width(Face::Body, sp, &fitted_sys));
        text.literal(|text| text.draw(c, Face::Body, sp, in_right - actual_sw, t_base, p.dust, &fitted_sys));
        title_room = (in_right - actual_sw - 18 - in_x).max(120);
    }
    let fitted_title = text.literal(|text| text.fit(Face::Title, head_title_px, game_title, title_room));
    text.literal(|text| text.draw(c, Face::Title, head_title_px, in_x, t_base, p.chalk, &fitted_title));

    let s_base = t_base + sub_h + 4;
    let fitted_stats = text.fit(Face::Body, head_sub_px, &stats_text, in_w);
    text.draw(c, Face::Body, head_sub_px, in_x, s_base, p.amber, &fitted_stats);

    let bar_y = s_base + 14;
    let bar_fill = if mastered { GOLD } else { p.amber };
    paint_progress_bar(c, in_x, bar_y, in_w, bar_h, pct, bar_fill, mix(p.pill, p.chalk, 50));

    y += head_h + if short { 12 } else { 16 };
    let foot_px = if short { 20 } else { 22 };
    let foot_h = type_scale::line(foot_px, 8) + pad;
    let body_bottom = (h - foot_h).max(y + 80);

    let LowerTrophiesData::Ready { set, .. } = data else {
        // Progress bar already visible: the list on its way, or why it isn't.
        let waiting = lower_waiting_text(data).unwrap_or_default();
        let mut line_y = y + 48;
        for line in text.wrap_prose(Face::Body, 26, waiting, full_w - 40).into_iter().take(3) {
            text.draw(c, Face::Body, 26, left + 20, line_y, p.dust, &line);
            line_y += type_scale::line(26, 8);
        }
        return 0;
    };

    // Section heading: "Next to unlock" when locked achievements remain, else "Unlocked achievements".
    let order = ordered_indices(&set.achievements, Filter::All);
    let has_locked = set.unlocked_count() < set.total();
    let sec_title = if has_locked { "Next to unlock" } else { "Unlocked achievements" };
    let sec_px = if short { 22 } else { 24 };
    let sec_base = y + type_scale::px(sec_px) as i32;
    text.draw(c, Face::Body, sec_px, left + 6, sec_base, p.dust, sec_title);
    y = sec_base + 12;

    // Choose 2 columns on wide panels when each column stays generous (>= 540 px at Normal, >= 640 px at Large),
    // otherwise 1 clean full-width column so text never cramps or clips.
    let min_col_w = if type_scale::px(24) > 26 { 640 } else { 520 };
    let gap = if short { 10 } else { 14 };
    let cols: usize = if (full_w - gap) / 2 >= min_col_w { 2 } else { 1 };
    let col_w = if cols == 2 { (full_w - gap) / 2 } else { full_w };

    let mut painted = 0usize;
    let mut row_y = y;
    let mut idx_pos = 0usize;
    while idx_pos < order.len() {
        let row_slice = &order[idx_pos..(idx_pos + cols).min(order.len())];
        let row_measures: Vec<CardMeasure> = row_slice
            .iter()
            .map(|&ai| measure_trophy_card(text, &set.achievements[ai], col_w, short, 2))
            .collect();
        let row_h = row_measures.iter().map(|m| m.height).max().unwrap_or(80);
        if row_y + row_h > body_bottom {
            break;
        }
        for (col_i, (&ai, m)) in row_slice.iter().zip(row_measures.iter()).enumerate() {
            let trophy = &set.achievements[ai];
            let cx = left + col_i as i32 * (col_w + gap);
            paint_box(c, cx, row_y, col_w, row_h, if short { 10 } else { 14 }, p.spine);

            let ix = cx + 16;
            let iy = row_y + (row_h - m.icon_size) / 2;
            let badge = cached_badge(data_dir, &trophy.badge);
            paint_status_icon(c, ix, iy, m.icon_size, trophy, false, badge.as_ref());

            // Points pill right-aligned on top row.
            let pts = points_label(trophy.points);
            let pts_w = text.width(Face::Body, m.pill_px, &pts) + 18;
            let pill_h = type_scale::row(if short { 26 } else { 30 }, m.pill_px);
            let px_x = cx + col_w - 14 - pts_w;
            let py_y = row_y + m.pad_v;
            let (pill_bg, pill_fg) = if trophy.hardcore {
                (GOLD, p.ink)
            } else if trophy.unlocked {
                (SILVER, p.ink)
            } else {
                (p.pill, p.dust)
            };
            paint_pill(c, px_x, py_y, pts_w, pill_h, pill_bg);
            let pts_tw = text.width(Face::Body, m.pill_px, &pts);
            text.draw(c, Face::Body, m.pill_px, px_x + (pts_w - pts_tw) / 2, py_y + pill_h / 2 + type_scale::mid(m.pill_px), pill_fg, &pts);

            let tx = ix + m.icon_size + 14;
            let title_room = (px_x - 10 - tx).max(60);
            let title_base = row_y + m.pad_v + type_scale::px(m.title_px) as i32;
            let fitted = text.literal(|text| text.fit(Face::Title, m.title_px, &trophy.title, title_room));
            text.literal(|text| text.draw(c, Face::Title, m.title_px, tx, title_base, p.chalk, &fitted));

            let desc_step = type_scale::line(m.desc_px, 5);
            let mut dy = title_base + 5 + type_scale::px(m.desc_px) as i32;
            for line in &m.desc_lines {
                if dy > row_y + row_h - 6 {
                    break;
                }
                text.literal(|text| text.draw(c, Face::Body, m.desc_px, tx, dy, p.dust, line));
                dy += desc_step;
            }
            painted += 1;
        }
        row_y += row_h + gap;
        idx_pos += cols;
    }

    // Quiet footer line showing remaining count or offline status.
    let remaining = order.len().saturating_sub(painted);
    let footer_line = if offline_note && remaining > 0 {
        format!("{remaining} more · Offline, showing cached list")
    } else if offline_note {
        "Offline, showing cached list".to_string()
    } else if remaining > 0 {
        format!("{remaining} more achievements · Open game card to browse all")
    } else {
        "Open game card to browse all achievements".to_string()
    };
    let f_base = h - pad / 2 - 4;
    let fitted_foot = text.fit(Face::Body, foot_px, &footer_line, full_w);
    text.draw(c, Face::Body, foot_px, left + 6, f_base, p.dust, &fitted_foot);

    painted
}

/// Realistic demo trophy set for `--snapshot trophies` and `--snapshot second:trophies:...` visual checks.
pub fn demo_game_set(mastered: bool) -> GameSet {
    let t = |id: u32, title: &str, description: &str, points: u32, unlocked: bool, hardcore: bool| Trophy {
        id,
        title: title.into(),
        description: description.into(),
        points,
        unlocked: unlocked || mastered,
        hardcore: hardcore || mastered,
        badge: String::new(),
        kind: 0,
    };
    let achievements = vec![
        t(101, "Forest Temple Explorer", "Defeat the guardian of the ancient forest temple without using a health potion.", 10, false, false),
        t(102, "Skyward Dash", "Cross the broken canyon bridge in under 45 seconds during the storm chapter.", 15, false, false),
        t(103, "Master Collector", "Find all 24 golden medallions hidden across the four overworld regions.", 25, false, false),
        t(104, "No-Hit Duel", "Win the clocktower boss battle without taking any damage at all.", 50, true, true),
        t(105, "First Lantern", "Light your first beacon at the village crossroads.", 5, true, true),
        t(106, "Bridge Builder", "Repair the eastern river crossing before nightfall.", 10, true, true),
        t(107, "Market Regular", "Trade three rare relics with the travelling merchant.", 5, true, false),
        t(108, "Harbour Arrival", "Sail safely into Port Cobalt and speak with the lighthouse keeper.", 10, true, false),
        t(109, "Secret Library", "Unlock the hidden archive behind the observatory bookshelf.", 10, true, false),
    ];
    GameSet {
        game_id: 4242,
        title: "Chrono Lantern".into(),
        hash: "0123456789abcdef0123456789abcdef".into(),
        updated: 1_760_000_000,
        achievements,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font_style::{self, FontStyle};
    use crate::i18n::{tr_in, Lang};
    use crate::palette::pal;
    use crate::scaled_layout;
    use crate::text_size::TextSize;

    #[test]
    fn filter_and_ordering_put_locked_first_then_hardcore_then_softcore() {
        let set = demo_game_set(false);
        assert_eq!(set.total(), 9);
        assert_eq!(set.unlocked_count(), 6);
        assert_eq!(set.hardcore_count(), 3);
        assert!(!set.mastered());

        let all = ordered_indices(&set.achievements, Filter::All);
        assert_eq!(all.len(), 9);
        // First 3 are locked, next 3 are hardcore, last 3 are softcore.
        assert!(all[..3].iter().all(|&i| !set.achievements[i].is_unlocked()));
        assert!(all[3..6].iter().all(|&i| set.achievements[i].hardcore));
        assert!(all[6..9].iter().all(|&i| set.achievements[i].unlocked && !set.achievements[i].hardcore));

        let locked = ordered_indices(&set.achievements, Filter::Locked);
        assert_eq!(locked.len(), 3);
        assert!(locked.iter().all(|&i| !set.achievements[i].is_unlocked()));

        let unlocked = ordered_indices(&set.achievements, Filter::Unlocked);
        assert_eq!(unlocked.len(), 6);
        assert!(unlocked[..3].iter().all(|&i| set.achievements[i].hardcore));
        assert!(unlocked[3..].iter().all(|&i| set.achievements[i].unlocked && !set.achievements[i].hardcore));
    }

    #[test]
    fn browser_handles_filters_navigation_offline_cache_and_zero_achievement_fallback() {
        let set = demo_game_set(false);
        let mut b = TrophyBrowser::open(
            "gba".into(),
            "Game Boy Advance".into(),
            set.title.clone(),
            PathBuf::from("/roms/gba/Lantern.gba"),
            0xd4a438,
            true,
            Some(set.clone()),
            Some(set.summary()),
            false,
        );
        assert_eq!(b.counts(), (9, 3, 6));
        assert_eq!(b.filter, Filter::All);
        assert_eq!(b.press(Button::Down, Button::East, Button::South), BrowserAction::Nothing);
        assert_eq!(b.sel, 1);
        assert_eq!(b.press(Button::North, Button::East, Button::South), BrowserAction::Nothing);
        assert_eq!((b.filter, b.sel), (Filter::Locked, 0));
        assert_eq!(b.press(Button::R1, Button::East, Button::South), BrowserAction::Nothing);
        assert_eq!((b.filter, b.sel), (Filter::Unlocked, 0));
        assert_eq!(b.press(Button::L1, Button::East, Button::South), BrowserAction::Nothing);
        assert_eq!(b.filter, Filter::Locked);
        assert_eq!(b.press(Button::West, Button::East, Button::South), BrowserAction::Refresh);
        assert_eq!(b.press(Button::South, Button::East, Button::South), BrowserAction::Close);

        // Offline refresh failure keeps cached list visible with offline_cached = true.
        b.start_refresh();
        b.apply_offline();
        assert!(matches!(b.state, BrowserState::Ready { offline_cached: true, refreshing: false, .. }));

        // 0-achievement game falls back cleanly to NoSet.
        b.apply_fetched(GameSet { game_id: 0, ..Default::default() });
        assert_eq!(b.state, BrowserState::NoSet);
        assert!(b.visible_indices().is_empty());

        // Signed out without cache shows NotSignedIn.
        let out = TrophyBrowser::open(
            "gba".into(),
            "Game Boy Advance".into(),
            "Lantern".into(),
            PathBuf::from("/roms/gba/Lantern.gba"),
            0xd4a438,
            false,
            None,
            None,
            false,
        );
        assert_eq!(out.state, BrowserState::NotSignedIn);
    }

    #[test]
    fn trophy_browser_paints_cleanly_without_overlap_across_screens_sizes_and_fonts() {
        let panels = [
            ((640u32, 480u32), (1280u32, 960u32)),
            ((720u32, 720u32), (1440u32, 1440u32)),
            ((1280u32, 720u32), (1280u32, 720u32)),
            ((1920u32, 1080u32), (1920u32, 1080u32)),
        ];
        for text_size in [TextSize::Normal, TextSize::Large] {
            for style in [FontStyle::Barlow, FontStyle::Retro] {
                type_scale::set(text_size);
                font_style::set(style);
                let mut text = Text::new();
                for (panel, logical) in panels {
                    scaled_layout::set_step(logical, panel);
                    let mut buf = vec![0u32; (logical.0 * logical.1) as usize];
                    let mut c = Canvas::new(&mut buf, logical.0, logical.1);
                    let mut hits = HitMap::default();
                    let set = demo_game_set(false);
                    let mut browser = TrophyBrowser::open(
                        "gba".into(),
                        "Game Boy Advance".into(),
                        set.title.clone(),
                        PathBuf::from("/roms/gba/Lantern.gba"),
                        0xd4a438,
                        true,
                        Some(set.clone()),
                        Some(set.summary()),
                        false,
                    );
                    let layout = paint_trophy_browser(&mut c, &mut text, &mut hits, &mut browser, None);

                    // Non-trivial real pixels drawn (not blank void).
                    let void = pal().void & 0x00ff_ffff;
                    let non_void = buf.iter().filter(|&&px| (px & 0x00ff_ffff) != void).count();
                    assert!(
                        non_void > (logical.0 * logical.1 / 8) as usize,
                        "{panel:?} {text_size:?} {style:?}: expected substantial rendered UI, got {non_void} px"
                    );

                    // Filter pills stay within canvas width and never overlap horizontally.
                    for i in 0..3 {
                        let a = layout.filter_areas[i].1;
                        assert!(a.w > 40 && a.h > 20, "{panel:?} {text_size:?} {style:?}: filter {i} degenerate {a:?}");
                        assert!(a.x >= 0 && a.x + a.w <= logical.0 as i32, "{panel:?}: filter {i} clipped {a:?}");
                        if i > 0 {
                            let prev = layout.filter_areas[i - 1].1;
                            assert!(
                                prev.x + prev.w < a.x,
                                "{panel:?} {text_size:?} {style:?}: filter {i} overlaps previous ({prev:?} vs {a:?})"
                            );
                        }
                    }

                    // Trophy cards stay inside [list_top, list_bottom] and never overlap vertically.
                    assert!(
                        !layout.visible_cards.is_empty(),
                        "{panel:?} {text_size:?} {style:?}: at least one trophy card must fit"
                    );
                    for w in layout.visible_cards.windows(2) {
                        let (_, a) = w[0];
                        let (_, b) = w[1];
                        assert!(
                            a.y + a.h < b.y,
                            "{panel:?} {text_size:?} {style:?}: cards overlap ({a:?} vs {b:?})"
                        );
                    }
                    for &(_, area) in &layout.visible_cards {
                        assert!(
                            area.y >= layout.list_top && area.y + area.h <= layout.list_bottom,
                            "{panel:?} {text_size:?} {style:?}: card {area:?} clipped outside [{}, {}]",
                            layout.list_top,
                            layout.list_bottom
                        );
                    }
                }
            }
        }
        // Reset thread-local/global font & scale state cleanly.
        type_scale::set(TextSize::Normal);
        font_style::set(FontStyle::Barlow);
    }

    #[test]
    fn lower_trophies_panel_paints_cleanly_on_dual_screen_resolutions() {
        let panels = [(1920u32, 1080u32), (1280u32, 960u32), (1024u32, 768u32)];
        let set = demo_game_set(false);
        let data = LowerTrophiesData::Ready { set: set.clone(), offline_cached: false };
        for text_size in [TextSize::Normal, TextSize::Large] {
            for style in [FontStyle::Barlow, FontStyle::Retro] {
                type_scale::set(text_size);
                font_style::set(style);
                let mut text = Text::new();
                for (w, h) in panels {
                    scaled_layout::set_step((w, h), (w, h));
                    let mut buf = vec![0u32; (w * h) as usize];
                    let mut c = Canvas::new(&mut buf, w, h);
                    let painted = paint_lower_trophies(&mut c, &mut text, &set.title, "Game Boy Advance", 0xd4a438, &data, None);
                    assert!(
                        painted >= 2,
                        "{w}x{h} {text_size:?} {style:?}: expected at least 2 trophy cards on lower panel, got {painted}"
                    );
                    let void = pal().void & 0x00ff_ffff;
                    let non_void = buf.iter().filter(|&&px| (px & 0x00ff_ffff) != void).count();
                    assert!(non_void > (w * h / 6) as usize, "{w}x{h}: lower panel too empty ({non_void} px)");
                }
            }
        }
        type_scale::set(TextSize::Normal);
        font_style::set(FontStyle::Barlow);
    }

    #[test]
    fn key_browser_strings_are_translated_in_all_nine_languages() {
        let samples = [
            "Loading achievements…",
            "Offline, showing cached list",
            "No achievements for this game",
            "Next to unlock",
            "Mastered",
            "Locked",
        ];
        for lang in [Lang::De, Lang::Es, Lang::Fr, Lang::It, Lang::Pt, Lang::Ja, Lang::Ko, Lang::Vi, Lang::Zh] {
            for s in samples {
                let translated = tr_in(lang, s);
                assert_ne!(translated, s, "{lang:?} did not translate {s:?}");
            }
        }
    }
}
