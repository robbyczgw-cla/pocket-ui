//! Record-store divider tabs and cloth bookmark ribbons for the Shelf look.
//!
//! Divider tabs separate letter groups on larger alphabetical game shelves (40+ games across 2+ letters)
//! without crowding small screens (`640x480`, `720x720`). Cloth bookmark ribbons peek quietly from the
//! top of a spine to mark currently playing (warm tangerine) and completed (warm antique gold) games.

use crate::cabinet_art::{self as art, Pic};
use crate::case_stickers::CaseStickers;
use crate::gfx::{mix, Canvas};
use crate::library_meta::Status;
use crate::text::{Face, Text};

/// Minimum number of games on a shelf before record-store divider tabs appear.
pub const MIN_GAMES: usize = 40;

/// Minimum distinct letter groups required for divider tabs to be useful.
pub const MIN_GROUPS: usize = 2;

/// How many design pixels a cloth bookmark tucks into the top edge of its spine.
pub const RIBBON_OVERLAP: i32 = 2;

/// Warm tangerine cloth ribbon for "Playing now" / recently played games.
pub const RIBBON_PLAYING: u32 = 0xF08A3E;
const RIBBON_PLAYING_HI: u32 = 0xFBA867;
const RIBBON_PLAYING_EDGE: u32 = 0xB85A18;

/// Warm antique-gold cloth ribbon for "Completed" games.
pub const RIBBON_COMPLETED: u32 = 0xE0AD4E;
const RIBBON_COMPLETED_HI: u32 = 0xF5CF7E;
const RIBBON_COMPLETED_EDGE: u32 = 0x9C7120;

/// Cream cardstock palette for divider tabs (Dark and Light themes).
pub const TAB_CREAM_DARK: u32 = 0xF3E5C7;
pub const TAB_CREAM_DARK_ACTIVE: u32 = 0xFAF0DA;
const TAB_BEVEL_DARK: u32 = 0xD8C194;
const TAB_EDGE_DARK: u32 = 0xFFF4DC;
const TAB_INK_DARK: u32 = 0x231A14;
pub const TAB_ACTIVE_CAP_DARK: u32 = 0xF08A3E;

pub const TAB_CREAM_LIGHT: u32 = 0xE8D8B9;
pub const TAB_CREAM_LIGHT_ACTIVE: u32 = 0xF4E9D2;
const TAB_BEVEL_LIGHT: u32 = 0xC9B289;
const TAB_EDGE_LIGHT: u32 = 0xF6EBD4;
const TAB_INK_LIGHT: u32 = 0x1E1611;
pub const TAB_ACTIVE_CAP_LIGHT: u32 = 0xD97028;

/// A single record-store cardstock divider placed before a letter group in the shelf row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DividerTab {
    /// Group label character (`'A'`..=`'Z'`, `'#'`, or star for favourites).
    pub letter: char,
    /// Horizontal position in row coordinates (aligned to 4 design pixels).
    pub x: i32,
    /// Tab width in design pixels (aligned to 4 design pixels).
    pub w: i32,
    /// Tab height from the shelf board upwards, standing slightly taller than the spines.
    pub h: i32,
    /// Index of the first item in `ShelfRow::items` belonging to this group.
    pub first_item: usize,
    /// System accent colour for the thin top strip when inactive.
    pub accent: u32,
}

/// Which cloth bookmark ribbon peeks from the top of a spine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BookmarkKind {
    #[default]
    None,
    /// Warm tangerine ribbon: currently playing or recently active.
    Playing,
    /// Warm antique-gold ribbon: completed or 100%.
    Completed,
}

impl BookmarkKind {
    /// Determines the bookmark ribbon for a game from its library status, collector stickers and recent play.
    pub fn of(status: Status, stickers: CaseStickers, recent_playing: bool) -> BookmarkKind {
        if status == Status::Completed || stickers.completed || stickers.hundred {
            BookmarkKind::Completed
        } else if status == Status::Playing || stickers.playing || (recent_playing && status != Status::Dropped) {
            BookmarkKind::Playing
        } else {
            BookmarkKind::None
        }
    }
}

/// Width of a divider tab in design pixels at shelf scale `f`, snapped to a multiple of 4 for crisp 2:1 scaling.
pub fn tab_width(f: f32) -> i32 {
    let raw = (13.0 * f).round() as i32;
    let clamped = raw.clamp(16, 48);
    (clamped + 3) / 4 * 4
}

/// How many design pixels a divider tab rises above the tallest spine in the row.
/// Always stays strictly below the selected case area (`lift - 4`).
pub fn tab_peek(f: f32, lift: i32) -> i32 {
    let raw = (9.0 * f).round() as i32;
    let max_peek = (lift - 4).max(6);
    raw.clamp(6, max_peek) & !1
}

/// Net design pixels a bookmark ribbon peeks above a spine's top edge.
pub fn ribbon_peek(f: f32) -> i32 {
    (ribbon_height(f) - RIBBON_OVERLAP).max(4)
}

/// Total height of a cloth bookmark ribbon in design pixels (including `RIBBON_OVERLAP`), even for crisp 2:1 scaling.
pub fn ribbon_height(f: f32) -> i32 {
    let raw = (6.5 * f).round() as i32;
    raw.clamp(6, 14) & !1
}

/// Width of a cloth bookmark ribbon in design pixels, scaled cleanly to the spine width.
pub fn ribbon_width(f: f32, spine_w: i32) -> i32 {
    let raw = (5.5 * f).round() as i32;
    let max_w = (spine_w / 2).max(6);
    raw.clamp(6, max_w.min(18)) & !1
}

/// Decides whether a row with `groups` (one letter per item) should show record-store divider tabs.
pub fn should_show_tabs(groups: &[char], view_w: i32) -> bool {
    if groups.len() < MIN_GAMES || view_w < 480 {
        return false;
    }
    let mut distinct = 0usize;
    let mut prev: Option<char> = None;
    for &ch in groups {
        if prev != Some(ch) {
            distinct += 1;
            prev = Some(ch);
            if distinct >= MIN_GROUPS {
                return true;
            }
        }
    }
    false
}

/// Decides whether a row should show record-store divider tabs when the `Letter tabs` switch is considered.
pub fn should_show_tabs_when(enabled: bool, groups: &[char], view_w: i32) -> bool {
    enabled && should_show_tabs(groups, view_w)
}

/// Returns the active divider tab index for selected item `sel` (the last tab whose `first_item <= sel`).
pub fn active_tab_index(tabs: &[DividerTab], sel: usize) -> Option<usize> {
    tabs.iter().rposition(|t| t.first_item <= sel)
}

/// Paints a single cream cardstock record-store divider tab at screen position `x`, standing on `floor`.
/// `lift_px` raises the active tab subtly when motion is enabled.
#[allow(clippy::too_many_arguments)]
pub fn paint_divider(
    c: &mut Canvas,
    text: &mut Text,
    tab: &DividerTab,
    x: i32,
    floor: i32,
    active: bool,
    lift_px: i32,
    light: bool,
    clip: (i32, i32),
) {
    let top = floor - tab.h - lift_px;
    let bot = floor.min(clip.1);
    let y0 = top.max(clip.0);
    if y0 >= bot || tab.w < 8 {
        return;
    }

    let (body, bevel, edge, ink, active_cap) = if light {
        (
            if active { TAB_CREAM_LIGHT_ACTIVE } else { TAB_CREAM_LIGHT },
            TAB_BEVEL_LIGHT,
            TAB_EDGE_LIGHT,
            TAB_INK_LIGHT,
            TAB_ACTIVE_CAP_LIGHT,
        )
    } else {
        (
            if active { TAB_CREAM_DARK_ACTIVE } else { TAB_CREAM_DARK },
            TAB_BEVEL_DARK,
            TAB_EDGE_DARK,
            TAB_INK_DARK,
            TAB_ACTIVE_CAP_DARK,
        )
    };

    let h = bot - y0;
    let s = c.n().max(1);
    // Slight chamfer on the top corners so it reads as die-cut cardstock at both 1:1 and 2:1 native paint.
    let cap_h = if active { 4.max(2 * s) } else { 2.max(s) };
    let cap_color = if active { active_cap } else { mix(tab.accent, bevel, 90) };

    // Main cardstock body.
    c.rect(x + s, y0, tab.w - 2 * s, s, cap_color);
    if h > s {
        c.rect(x, y0 + s, tab.w, h - s, body);
    }
    // Top coloured edge strip (thicker tangerine cap on the active group).
    if cap_h > s && h > s {
        c.rect(x, y0 + s, tab.w, (cap_h - s).min(h - s), cap_color);
    }
    // Left paper highlight and right shaded bevel for subtle thickness.
    let bevel_w = if tab.w >= 28 { 2.max(s) } else { s };
    if h > cap_h {
        c.rect(x, y0 + cap_h, s, h - cap_h, edge);
        c.rect(x + tab.w - bevel_w, y0 + cap_h, bevel_w, h - cap_h, bevel);
        // Subtle inner shadow at the very bottom where the tab meets the wooden shelf.
        let foot = 2.max(s);
        if h > cap_h + foot {
            c.rect(x, bot - foot, tab.w, foot, mix(body, bevel, 140));
        }
    }

    // Crisp letter near the top of the tab, always sized to fit within the tab width even at Large text size.
    let label = tab.letter.to_string();
    let _fixed = crate::type_scale::fixed();
    let avail_w = (tab.w - 4 - bevel_w).max(6);
    let max_px = ((tab.w as f32 * 0.62).round() as u32).clamp(10, 26);
    let mut px = max_px;
    while px > 10 && text.width(Face::Title, px, &label) > avail_w {
        px -= 1;
    }
    let tw = text.width(Face::Title, px, &label);
    let tx = x + ((tab.w - bevel_w - tw) / 2).max(1);
    let baseline = y0 + cap_h + (px as i32) + 3;
    if baseline < bot - 2 {
        text.draw(c, Face::Title, px, tx, baseline, ink, &label);
    }
}

/// Builds a tiny V-notched cloth bookmark ribbon as an alpha-blended `Pic` (handles both 1:1 and 2:1 native paint).
pub fn bookmark_pic(kind: BookmarkKind, rw: i32, rh: i32, light: bool) -> Pic {
    let mut p = Pic::new(rw, rh, 0);
    let (base, hi, edge) = match kind {
        BookmarkKind::Playing => (RIBBON_PLAYING, RIBBON_PLAYING_HI, RIBBON_PLAYING_EDGE),
        BookmarkKind::Completed => (RIBBON_COMPLETED, RIBBON_COMPLETED_HI, RIBBON_COMPLETED_EDGE),
        BookmarkKind::None => return p,
    };
    let outline = if light { mix(edge, 0x1A120C, 90) } else { edge };
    let notch = ((rh - RIBBON_OVERLAP) * 4 / 9).clamp(2, (rw / 2).max(2));

    for dy in 0..rh {
        for dx in 0..rw {
            let dist_mid = (dx * 2 + 1 - rw).abs();
            if dy < notch {
                let needed = ((notch - dy) * rw) / (notch * 2).max(1);
                if dist_mid < needed {
                    continue;
                }
            }
            let color = if dx == 0 || dx == rw - 1 || dy == rh - 1 {
                outline
            } else if dx == 1 {
                hi
            } else {
                base
            };
            p.px[(dy * rw + dx) as usize] = 0xff00_0000 | color;
        }
    }
    p
}

use std::cell::{Cell, RefCell};
use std::rc::Rc;

const BOOKMARK_CACHE_CAP: usize = 16;

thread_local! {
    /// Small LRU-like cache of rasterized bookmark ribbons so scroll/turn frames avoid reallocating `Pic` and
    /// recomputing `Pic::half()` on every paint.
    static BOOKMARK_CACHE: RefCell<Vec<((BookmarkKind, i32, i32, bool), Rc<Pic>)>> = const { RefCell::new(Vec::new()) };
    static BOOKMARK_BUILDS: Cell<u32> = const { Cell::new(0) };
}

/// How many bookmark ribbon `Pic`s were rasterized on this thread (for tests and diagnostics).
pub fn bookmark_builds() -> u32 {
    BOOKMARK_BUILDS.with(Cell::get)
}

fn cached_bookmark_pic(kind: BookmarkKind, rw: i32, rh: i32, light: bool) -> Rc<Pic> {
    let key = (kind, rw, rh, light);
    BOOKMARK_CACHE.with(|cache| {
        let mut entries = cache.borrow_mut();
        if let Some(pos) = entries.iter().position(|(k, _)| *k == key) {
            return Rc::clone(&entries[pos].1);
        }
        BOOKMARK_BUILDS.with(|n| n.set(n.get() + 1));
        let pic = Rc::new(bookmark_pic(kind, rw, rh, light));
        if entries.len() >= BOOKMARK_CACHE_CAP {
            entries.remove(0);
        }
        entries.push((key, Rc::clone(&pic)));
        pic
    })
}

/// Paints a tiny V-notched cloth bookmark ribbon peeking from the top of a spine.
#[allow(clippy::too_many_arguments)]
pub fn paint_bookmark(
    c: &mut Canvas,
    kind: BookmarkKind,
    spine_x: i32,
    spine_w: i32,
    spine_top: i32,
    f: f32,
    light: bool,
    clip: (i32, i32),
) {
    if kind == BookmarkKind::None || spine_w < 8 {
        return;
    }
    let rw = ribbon_width(f, spine_w);
    let rh = ribbon_height(f);
    let margin = ((spine_w as f32 * 0.14).round() as i32).clamp(2, 6);
    let rx = spine_x + (spine_w - rw - margin).max(1);
    let ry = spine_top - rh + RIBBON_OVERLAP;
    let pic = cached_bookmark_pic(kind, rw, rh, light);
    art::blit(c, &pic, rx, ry, 256, clip);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bookmark_priority_and_mapping() {
        let empty = CaseStickers::default();
        assert_eq!(BookmarkKind::of(Status::NotStarted, empty, false), BookmarkKind::None);
        assert_eq!(BookmarkKind::of(Status::Playing, empty, false), BookmarkKind::Playing);
        assert_eq!(BookmarkKind::of(Status::NotStarted, empty, true), BookmarkKind::Playing);
        assert_eq!(BookmarkKind::of(Status::Dropped, empty, true), BookmarkKind::None);
        assert_eq!(BookmarkKind::of(Status::Completed, empty, true), BookmarkKind::Completed);

        let mut hundred = CaseStickers::default();
        hundred.hundred = true;
        assert_eq!(BookmarkKind::of(Status::Playing, hundred, true), BookmarkKind::Completed);
    }

    #[test]
    fn tabs_require_large_shelf_and_multiple_groups() {
        let short: Vec<char> = vec!['A', 'B', 'C', 'D', 'E'];
        assert!(!should_show_tabs(&short, 1280));
        let medium: Vec<char> = ['A', 'C', 'E', 'G', 'M', 'S', 'Z'].into_iter().cycle().take(15).collect();
        assert!(!should_show_tabs(&medium, 1280), "15-game shelf must not crowd spines with letter tabs");
        let mut just_below = vec!['A'; 20];
        just_below.extend(std::iter::repeat_n('M', 19));
        assert_eq!(just_below.len(), MIN_GAMES - 1);
        assert!(!should_show_tabs(&just_below, 1280), "39 games is still below the 40-game threshold");
        let single_letter = vec!['M'; 50];
        assert!(!should_show_tabs(&single_letter, 1280));
        let mut full = vec!['A'; 20];
        full.extend(std::iter::repeat_n('M', 20));
        assert_eq!(full.len(), MIN_GAMES);
        assert!(should_show_tabs(&full, 1280));
        assert!(!should_show_tabs(&full, 320));
    }

    #[test]
    fn tabs_respect_letter_tabs_switch() {
        let mut large = vec!['A'; 24];
        large.extend(std::iter::repeat_n('S', 24));
        assert!(should_show_tabs_when(true, &large, 1280));
        assert!(!should_show_tabs_when(false, &large, 1280), "switching Letter tabs off hides divider tabs on large shelves");
    }

    #[test]
    fn divider_tab_and_bookmark_paint_visible_pixels_without_clipping() {
        let mut text = Text::new();
        let bg = 0x1A1412;
        let mut px = vec![bg; 320 * 240];
        let mut c = Canvas::new(&mut px, 320, 240);
        let tab = DividerTab {
            letter: 'M',
            x: 40,
            w: tab_width(2.0),
            h: 150,
            first_item: 0,
            accent: 0x6B5B95,
        };
        paint_divider(&mut c, &mut text, &tab, 40, 220, true, 2, false, (0, 240));
        paint_bookmark(&mut c, BookmarkKind::Playing, 90, 28, 90, 2.0, false, (0, 240));
        paint_bookmark(&mut c, BookmarkKind::Completed, 130, 28, 90, 2.0, false, (0, 240));

        // Verify cream cardstock, active tangerine cap, and both cloth ribbons are present.
        assert!(px.contains(&TAB_CREAM_DARK_ACTIVE), "active divider cream body must be painted");
        assert!(px.contains(&TAB_ACTIVE_CAP_DARK), "active divider tangerine cap must be painted");
        assert!(px.contains(&RIBBON_PLAYING), "tangerine playing bookmark must be painted");
        assert!(px.contains(&RIBBON_COMPLETED), "gold completed bookmark must be painted");
    }

    #[test]
    fn bookmark_ribbon_is_cached_across_repeated_frames() {
        let mut px = vec![0x1A1412u32; 320 * 240];
        // Use a fresh distinct scale factor so prior tests in this process cannot pre-seed this cache key.
        let f = 1.87;
        let before = bookmark_builds();
        for _ in 0..60 {
            let mut c = Canvas::new(&mut px, 320, 240);
            paint_bookmark(&mut c, BookmarkKind::Playing, 90, 28, 90, f, false, (0, 240));
        }
        let builds = bookmark_builds() - before;
        assert_eq!(builds, 1, "60 repeated bookmark paints must rasterize only once, got {builds}");
    }
}
