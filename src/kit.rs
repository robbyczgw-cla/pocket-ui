//! The interface's shared parts (docs/DESIGN.md, "Design language"): the hint bar, a list row in
//! the Settings style, the scroll bar, a panel, a sheet and an empty page's picture with its words. Pages paint with
//! these instead of copies of their own, so a selected row, a hint key or an empty page looks and measures the same
//! wherever it is. Everything takes its colours from `pal()` (an overlay over a game paints them in
//! `palette::scoped(0, …)`) and its sizes from `type_scale`, so Text size and the appearance reach every page alike.

use crate::button_prompts;
use crate::gfx::Canvas;
use crate::pad::Button;
use crate::palette::{pal, VOID};
use crate::text::{Face, Text};
use crate::touch::{hint_button, Area, HitMap};
use crate::type_scale;
use crate::ui_art::{self, Art};

/// The Settings family's grid: padding 30, pill 90, button 60 (10, 30 and 20 at scale 1, times three).
/// The edge of the screen to a pill or a band.
pub const PAD: i32 = 30;
/// A pill's height (the status pill, the hint pill, the pause menu's title).
pub const PILL: i32 = 90;
/// A key chip in the hint pill.
pub const BUTTON: i32 = 60;
/// From a pill's or a band's end to its text.
pub const BTN_PAD: i32 = 36;
/// The hint bar at the bottom: its height, its keys' height and its gap to the screen's bottom edge at Normal text (flatter
/// since 18.11.2026). It was a pill as tall as the status pill (`PILL`, 90) with 60 px keys,
/// `PAD` (30) over the edge, which took much of a small screen and floated under the shelf. With larger text the bar and
/// its keys grow with the letters (`hint_h`, `hint_key`).
pub const HINT_H: i32 = 62;
pub const HINT_KEY: i32 = 44;
pub const HINT_GAP: i32 = 10;
/// The pause menu's items and title.
pub const FONT: u32 = 46;
/// Headings in a pill's row, explanations, the hint pill's labels.
pub const SMALL: u32 = 30;

/// A screen of 720 to 899 lines (the Brick's 1024x768 and the Smart Pro's 1280x720, painted natively): the pages are made for
/// 960 and more, so what stands between a list and the footer is tighter there. 640x480 and the other small panels are painted
/// at 1280x960 and are not "short".
pub fn short_screen(h: i32) -> bool {
    (720..900).contains(&h)
}
/// A part of the frame round every page (the hint bar, the header's pill and its gaps, Home's top line), `px` made for 960
/// lines and more, on a screen `h` lines high. The Brick's 1024x768 is painted natively, with these made for 960 and 1080:
/// header and hint bar took 25 % of its height against the RG35XX Plus's 20 % (640x480, laid out at 1280x960), and the
/// pictures between them lost it (0.6.1). Between 740 and 959 lines the frame keeps 960's share of the height; the letters
/// in it keep their sizes (`type_scale`, the Brick's floors), so it reads as before. 960 and more, and the Smart Pro's
/// 1280x720 (16:9, its own layouts: `short_screen`), keep the design's pixels.
pub fn chrome(px: i32, h: i32) -> i32 {
    if (740..960).contains(&h) {
        (px * h + 480) / 960
    } else {
        px
    }
}

/// The header of a page of the Settings family on a screen `h` lines high (`chrome`): the status pill's top edge (`PAD`
/// under the screen's), the pill's height (`PILL` less 20) and the band's bottom (`PAD` + `PILL`), where a page's rows
/// start (12 under it).
pub fn header_top(h: i32) -> i32 {
    chrome(PAD, h)
}
pub fn header_pill(h: i32) -> i32 {
    chrome(PILL - 20, h)
}
pub fn header_bottom(h: i32) -> i32 {
    chrome(PAD + PILL, h)
}
/// The title's baseline in that header (Title 50, 58 under the band's top at 960 lines and more).
pub fn header_title(h: i32) -> i32 {
    chrome(PAD + 58, h)
}

/// A list row: 66 px around Body 36 (taller with larger text: `row`).
pub const ROW: i32 = 66;
pub const ROW_FONT: u32 = 36;
/// The corners of a panel and of the safe-mode box.
pub const PANEL_R: i32 = 24;
/// The inside of a panel: its text starts this far from its left edge, as a row's does from the band's end.
pub const PANEL_PAD: i32 = BTN_PAD;

/// A list row's height at the text size in use.
pub fn row() -> i32 {
    type_scale::row(ROW, ROW_FONT)
}

/// A bar always gets room for this many hints (it shrinks its type before it drops one of them), and in Easy (the looks for
/// a first-time player) shows no more than `EASY_HINTS`: a bar is read at a glance. A page's further hints join in their
/// order of need while they fit beside these at the same type (`pill_layout`): before 0.9, the RG Rotate showed four hints
/// on a 1440-px-wide bar and hid the one key that led back from the Details page.
pub const MAX_HINTS: usize = 4;
pub const EASY_HINTS: usize = 4;

/// The priority of each hint (0 is dropped last): A, B, HOME and START first, which every page needs, then the rest in
/// the order the page lists them.
fn hint_ranks(hints: &[(&str, &str)]) -> Vec<usize> {
    let yields = START_YIELDS.with(|y| y.get());
    let lead: &[&str] = LEAD.with(|l| l.get()).unwrap_or(&["A", "B", "HOME", "START"]);
    let fixed: Vec<&str> = lead.iter().copied().filter(|k| !(yields && *k == "START")).collect();
    // A TV remote's "Hold OK More" (`tv_mode::bar_for_remote`) and Android's "BACK Quick settings"
    // stand where HOME stands.
    hints.iter().enumerate().map(|(i, (k, _))| fixed.iter().position(|f| f == k || (*k == crate::tv_mode::HOLD_HINT.0 || *k == "BACK") && *f == "HOME").unwrap_or(lead.len() + i)).collect()
}

thread_local! {
    static START_YIELDS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static LEAD: std::cell::Cell<Option<&'static [&'static str]>> = const { std::cell::Cell::new(None) };
    static AT_MOST: std::cell::Cell<usize> = const { std::cell::Cell::new(usize::MAX) };
    static ROOM_FOR: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_HINTS) };
}

/// Until the guard is dropped, the bars painted get room for `n` hints instead of `MAX_HINTS`, in Large text too: a page all of whose
/// keys are needed takes smaller letters before it loses one of them (`pill_layout`).
pub fn room_for(n: usize) -> RoomFor {
    RoomFor(ROOM_FOR.with(|r| r.replace(n)))
}

pub struct RoomFor(usize);

impl Drop for RoomFor {
    fn drop(&mut self) {
        ROOM_FOR.with(|r| r.set(self.0));
    }
}

/// How many hints choose the bar's type (`core_hints`).
fn core_count() -> usize {
    ROOM_FOR.with(|r| r.get())
}

/// Until the guard is dropped, the bars painted show at most `n` hints (Easy's three), however many fit. The page still
/// hands over all of its hints: a TV remote's sheet offers every one of them (`tv_mode::note_bar`; before 0.9, Easy cut
/// X Details and Y Favourite before the sheet saw them, so a remote could never reach a game's card there).
pub fn at_most(n: usize) -> AtMost {
    AtMost(AT_MOST.with(|m| m.replace(n)))
}

pub struct AtMost(usize);

impl Drop for AtMost {
    fn drop(&mut self) {
        AT_MOST.with(|m| m.set(self.0));
    }
}

/// Until the guard is dropped, START ranks where the page lists it instead of next to A and B: for a view whose own keys
/// matter more than what START opens there (a sub-shelf's START Settings pushed Y Star / Unstar out
/// of every bar, the 3D case's START pushed out SELECT, the way to stickers and the rest). The bar keeps at most four.
/// In Large text such a view keeps its four on smaller letters rather than lose one to the larger type (`pill_layout`).
pub fn start_yields(on: bool) -> StartYields {
    StartYields(START_YIELDS.with(|y| y.replace(on)))
}

pub struct StartYields(bool);

impl Drop for StartYields {
    fn drop(&mut self) {
        START_YIELDS.with(|y| y.set(self.0));
    }
}

/// The shelf's bars: SELECT opens the search there, and it ranks right after X Details (a game's box and its back are
/// what the shelf is about) and before HOME and START. Where only four fit, HOME or START gives way, never Details.
pub const SHELF_LEAD: &[&str] = &["A", "B", "X", "SELECT", "HOME", "START"];
/// Easy's four hints (`EASY_HINTS`): what A plays, SELECT Search, HOME Quick settings, START Settings (the way out of Easy).
pub const EASY_LEAD: &[&str] = &["A", "SELECT", "HOME", "START"];

/// Until the guard is dropped, the keys of `lead` stay longest, in that order (START still gives way under `start_yields`);
/// the rest follow in the order the page lists them. Without it: A, B, HOME, START.
pub fn lead_ranks(lead: &'static [&'static str]) -> LeadRanks {
    LeadRanks(LEAD.with(|l| l.replace(Some(lead))))
}

pub struct LeadRanks(Option<&'static [&'static str]>);

impl Drop for LeadRanks {
    fn drop(&mut self) {
        LEAD.with(|l| l.set(self.0));
    }
}

/// `hints` cut to at most `max`: whole hints, the lowest priority first, the rest in their order (Easy has four).
pub fn top_hints<'a>(hints: &[(&'a str, &'a str)], max: usize) -> Vec<(&'a str, &'a str)> {
    let keep = type_scale::hints_that_fit(&vec![0; hints.len()], &hint_ranks(hints), 0, max);
    hints.iter().zip(keep).filter(|(_, k)| *k).map(|(h, _)| *h).collect()
}

/// A bar shows no more than this many hints, however wide it is: seven read as a sentence on the Rotate's 4-inch
/// square, not at a glance (a look, 04.12.2026).
pub const MAX_SHOWN: usize = 6;

/// Which of `hints` stay (whole, never a key without its word), given each one's width: of the `MAX_HINTS` most needed
/// as many as fit in `room` pixels (the least needed go first); then, only if all of those stayed, the page's other
/// hints in their order of need, each that still fits, up to `MAX_SHOWN` (a long one that doesn't fit leaves its
/// place to a shorter one after it: a bar on the Brick stood a third empty).
fn hints_kept(hints: &[(&str, &str)], widths: &[i32], room: i32) -> Vec<bool> {
    let ranks = hint_ranks(hints);
    let core = core_hints(hints);
    let core_widths: Vec<i32> = widths.iter().zip(&core).map(|(w, k)| if *k { *w } else { 0 }).collect();
    let mut keep = type_scale::hints_that_fit(&core_widths, &ranks, room, core_count());
    keep.iter_mut().zip(&core).for_each(|(k, c)| *k &= *c);
    if keep != core {
        return keep;
    }
    let mut used: i32 = widths.iter().zip(&keep).filter(|(_, k)| **k).map(|(w, _)| w).sum();
    let mut count = keep.iter().filter(|k| **k).count();
    let mut rest: Vec<usize> = (0..hints.len()).filter(|i| !keep[*i]).collect();
    rest.sort_by_key(|i| (ranks[*i], *i));
    for i in rest {
        if count >= MAX_SHOWN.min(AT_MOST.with(|m| m.get())) {
            break;
        }
        if used + widths[i] > room {
            continue;
        }
        count += 1;
        used += widths[i];
        keep[i] = true;
    }
    keep
}

/// The hints that choose the bar's type and always stay where they fit: the `MAX_HINTS` most needed (fewer under
/// `at_most`).
fn core_hints(hints: &[(&str, &str)]) -> Vec<bool> {
    type_scale::hints_that_fit(&vec![0; hints.len()], &hint_ranks(hints), 0, core_count().min(AT_MOST.with(|m| m.get())))
}

/// The hints the bar shows on a screen `screen` (w, h) big, in the order it paints them (B first, A last): every hint that fits
/// (`pill_layout`). For tests and for pages that ask what a player sees.
pub fn shown_hints<'a>(text: &mut Text, screen: (i32, i32), hints: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    pill_layout(text, screen, hints).3.into_iter().map(|(h, _)| h).collect()
}

/// The top edge of the hint bar on a screen `h` px high: what a page paints above it stays above this.
pub fn hint_bar_top(h: i32) -> i32 {
    h - chrome(HINT_GAP, h) - hint_h(h)
}

/// The base design size for the hint bar at the current text size.
/// Normally `SMALL` (30). In `TextSize::Large` with Retro Pixelify on native panels without a density boost
/// (such as 960x720, 1024x768, 1280x720, 1920x1080, 2560x1600), `type_scale::px(SMALL)` (35) quantizes to the
/// same 3x font-pixel bucket as Normal (30). Stepping up to the first design size whose Pixelify grid bucket
/// strictly exceeds Normal's ensures Large hint bars are visibly taller than Normal everywhere, while leaving
/// Normal text, Barlow, Retro Departure Mono, Vietnamese, and already-growing 2:1 panels untouched.
fn hint_bar_px() -> u32 {
    if !type_scale::is_large_scaled() {
        return SMALL;
    }
    if crate::font_style::get() != crate::font_style::FontStyle::Retro
        || crate::font_style::effective_letters() != crate::font_style::RetroLetters::Pixelify
    {
        return SMALL;
    }
    let Some(body) = crate::font_style::FontStyle::Retro.fitted().and_then(|f| f.body.as_ref()) else {
        return SMALL;
    };
    if body.grid <= 0.0 || body.scale <= 0.0 || body.screen_grid {
        return SMALL;
    }
    let _one = type_scale::panel(1.0);
    let unit = body.scale * body.grid;
    let bucket = |scaled_px: u32| (scaled_px as f32 * unit).round().max(2.0) as u32;
    let norm_bucket = bucket(type_scale::in_normal_sized(SMALL));
    if bucket(type_scale::px(SMALL)) > norm_bucket {
        return SMALL;
    }
    for cand in (SMALL + 1)..=48 {
        if bucket(type_scale::px(cand)) > norm_bucket {
            return cand;
        }
    }
    SMALL
}

/// How many design pixels the hint bar's text grew beyond `SMALL` at the active text size. Departure Mono's half step
/// (`type_scale::without_half_step`) paints its letters larger inside the same bar: the bar is the one height of its
/// panel and text size in every style (tests/hint_bar.rs).
fn hint_grow() -> i32 {
    let _one = type_scale::panel(1.0);
    (type_scale::without_half_step(|| type_scale::px(hint_bar_px())) as i32 - SMALL as i32).max(0)
}

/// Where the hint bar's top edge stood before its lines took 960's share of a shorter screen (`chrome`, 0.6.1): the
/// Cabinet's scene keeps its place over it, as tuned on the Brick (its TV and console in the Plus's share).
pub fn design_hint_bar_top(h: i32) -> i32 {
    h - HINT_GAP - HINT_H - hint_grow()
}

/// The hint bar's height on a screen `h` lines high: `HINT_H` (960's share of the height under 960 lines: `chrome`),
/// taller by as much as its letters grow (Medium, Large, the Brick's larger Normal).
pub fn hint_h(h: i32) -> i32 {
    chrome(HINT_H, h) + hint_grow()
}

/// A hint key's height on a screen `h` lines high: `HINT_KEY` (`chrome`), taller by as much as its letters grow.
pub fn hint_key(h: i32) -> i32 {
    chrome(HINT_KEY, h) + hint_grow()
}

/// The middle line of the hint bar on a screen `h` px high: a line of text beside it stands on it.
pub fn hint_bar_mid(h: i32) -> i32 {
    hint_bar_top(h) + hint_h(h) / 2
}

/// The lowest a page's content may reach: a little over the hint bar's top edge.
pub fn content_bottom(h: i32) -> i32 {
    hint_bar_top(h) - 8
}

/// The hint keys of a page of the shelf family (Home and its looks, the game card, console pages, search, Curator, the
/// first start): the same pill as every other page's (`pill_hints`), at the bottom right. Never a key without its word;
/// at most four hints, and when they don't fit whole hints go, the least needed first. Returns where each key can be tapped.
pub fn page_hints(c: &mut Canvas, text: &mut Text, hints: &[(&str, &str)]) -> Vec<(Area, Button)> {
    let hints = concise(c.h, hints);
    paint_bar(c, text, &hints, None).1
}

/// Keep Large on its full pixel grid. Below 28 the small panels would drop a whole
/// font step, and when Large keeps its full size it drops hints that don't fit.
/// Shorten the action first, keeping the arrow hint wherever it fits.
pub(crate) fn fit_game_tip(text: &mut Text, screen: (i32, i32), hints: &mut Vec<(&'static str, &'static str)>) {
    let fits = |text: &mut Text, hints: &[(&str, &str)]| {
        let (_, px, _, shown) = pill_layout(text, screen, hints);
        px >= 28 && shown.len() == hints.len()
    };
    if !type_scale::is_large_scaled() || fits(text, hints) {
        return;
    }
    hints[0].1 = match hints[0].0 {
        "X" => "Details",
        "Y" => "Status",
        _ => "Options",
    };
    if hints.last().is_some_and(|h| matches!(h.0, "< >" | "Up/Down")) && !fits(text, hints) {
        hints.pop();
    }
}

/// The same touch targets, type sizing and key symbols, with one action picked out.
pub fn first_game_hints(c: &mut Canvas, text: &mut Text, tip: crate::shelf::FirstGameTip, boxed: bool, play: &'static str, shelves: Option<&'static str>) -> Vec<(Area, Button)> {
    let mut hints = tip.hints(boxed, play, shelves);
    fit_game_tip(text, (c.w, c.h), &mut hints);
    paint_bar(c, text, &hints, Some(hints[0].0)).1
}

/// Where `page_hints`' pill starts on a canvas `w` by `h`: nothing of it is left of this (a fade between two bars mixes
/// only the part from the leftmost of them, `App::paint_hint_row`).
pub fn page_hints_left(text: &mut Text, w: i32, h: i32, hints: &[(&str, &str)]) -> i32 {
    w - PAD - pill_layout(text, (w, h), &on_screen(&concise(h, hints))).0
}

/// The hints as `paint_bar` lays them out: on a TV with a remote in use, "Hold OK More" in HOME's place
/// (`tv_mode::bar_for_remote`). A measure of the pill takes these, so it is the width painted (with
/// more hints joining where they fit, a different word could let one more in).
fn on_screen<'a>(hints: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    if crate::tv_mode::on() { crate::tv_mode::bar_for_remote(hints) } else { hints.to_vec() }
}

/// The page's hints as the bar shows them: on the Brick's short screen "Recent games" is "Recent".
fn concise<'a>(h: i32, hints: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    #[cfg(feature = "brick")]
    return hints.iter().map(|&(key, label)| (key, if crate::device::brick() && short_screen(h) && label == "Recent games" { "Recent" } else { label })).collect();
    #[cfg(not(feature = "brick"))]
    {
        let _ = h;
        hints.to_vec()
    }
}

/// The one hint bar of every page (docs/DESIGN.md "Hint bar"): the keys in a pill at the bottom right, a chip per key,
/// then its label, B first, A last, next to the face buttons. At most four hints; when they don't fit, whole hints go, the least
/// needed first (A, B, HOME and START stay longest; `type_scale::hints_that_fit`). Registers each key with `hits`;
/// returns where the pill starts (a description beside it ends 24 px short).
pub fn pill_hints(c: &mut Canvas, text: &mut Text, hits: &mut HitMap, hints: &[(&str, &str)]) -> i32 {
    let (x0, areas) = paint_bar(c, text, hints, None);
    for (area, b) in areas {
        hits.button(area, b);
    }
    x0
}

thread_local! {
    /// A notice is in front of the page being painted (`HintsHidden`): it owns A and B, so no bar promises them.
    static HINTS_HIDDEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// While it lives, every page's hint bar (`page_hints`, `pill_hints`, `footer`: all of them go through `paint_bar`)
/// paints nothing and registers no key: a notice is in front and takes A and B (`App::paint`, docs/DESIGN.md
/// "Messages"). The quick settings over it paint after it has gone.
pub struct HintsHidden(bool);

impl HintsHidden {
    pub fn new(hidden: bool) -> HintsHidden {
        HintsHidden(HINTS_HIDDEN.with(|h| h.replace(hidden)))
    }
}

impl Drop for HintsHidden {
    fn drop(&mut self) {
        HINTS_HIDDEN.with(|h| h.set(self.0));
    }
}

fn paint_bar(c: &mut Canvas, text: &mut Text, hints: &[(&str, &str)], highlight: Option<&str>) -> (i32, Vec<(Area, Button)>) {
    if HINTS_HIDDEN.with(|h| h.get()) {
        crate::tv_mode::note_no_bar();
        return (c.w - PAD, Vec::new());
    }
    // On a TV: the bar's keys a remote lacks go into held OK's sheet, and a remote in use sees "Hold OK More" (`tv_mode`).
    let remote;
    let hints = if crate::tv_mode::on() {
        crate::tv_mode::note_bar(hints);
        remote = crate::tv_mode::bar_for_remote(hints);
        &remote[..]
    } else {
        hints
    };
    // One bar on every page: a wide page's factor (`type_scale::wide_page`, Settings at 1920x1080) doesn't grow it or its
    // letters, so it stands the same over the shelf and over Settings (it was 71 there and 62 on the shelf, 18.11.2026).
    let _one = type_scale::panel(1.0);
    let (w, px, gap, shown) = pill_layout(text, (c.w, c.h), hints);
    let (x0, y0) = (c.w - PAD - w, hint_bar_top(c.h));
    if crate::retro::on() {
        crate::retro::frame(c, x0, y0, w, hint_h(c.h), pal().pill);
    } else {
        c.round_rect(x0, y0, w, hint_h(c.h), hint_h(c.h) / 2, pal().pill);
    }
    // For the snapshot checks of Settings → Text size: nothing else may run under the pill.
    crate::text::boxes::area(c, (x0, y0, w, hint_h(c.h)), "‹hints›");
    // For tests/brick_proportions.rs: the bar's share of the height, the Brick's against the Plus's.
    crate::shares::mark("hints", x0, y0, w, c.h - y0);
    let mut areas = Vec::new();
    let mut x = x0 + gap;
    for ((key, label), (kw, lw)) in shown {
        let bw = (kw + 16).max(hint_key(c.h));
        let start = x;
        let base = y0 + hint_h(c.h) / 2 + type_scale::mid(px);
        key_cap(c, text, (x, y0 + (hint_h(c.h) - hint_key(c.h)) / 2, bw, hint_key(c.h)), key, px, base, (pal().chip, pal().pill));
        x += bw + gap;
        let ink = if highlight == Some(key) { pal().amber } else { pal().soft };
        text.draw(c, Face::Body, px, x, base, ink, label);
        x += lw + gap * 2;
        crate::nav_probe::hint(c, (start, y0, x - start - gap, hint_h(c.h)), key, label);
        if let Some(b) = hint_button(key) {
            areas.push((Area::new(start - gap, y0 - 8, x - start - gap, hint_h(c.h) + 16), b));
        } else if let Some(pair) = pair_buttons(key) {
            // "L1/R1 Pages", "L1 R1 Scroll": left of the key cap's middle is the first key, from there on (the second
            // key's letters and the word) the second (halving the whole pill put R1's letters under L1).
            let split = start + bw / 2;
            areas.push((Area::new(start - gap, y0 - 8, split - (start - gap), hint_h(c.h) + 16), pair.0));
            areas.push((Area::new(split, y0 - 8, x - gap - split, hint_h(c.h) + 16), pair.1));
        }
    }
    PAINTED_HINTS.with(|p| {
        // A frame's bars, never more: a paint that keeps without anyone taking stays this small.
        if let Some(kept) = p.borrow_mut().as_mut().filter(|k| k.len() < MAX_KEPT_HINTS) {
            kept.extend(areas.iter().copied());
        }
    });
    (x0, areas)
}

thread_local! {
    /// The hint pills painted between `record_painted_hints` and `take_painted_hints` (`paint_bar`), for a page that
    /// doesn't keep its own map: Android's first start makes them its touch targets (`Setup::register_touch`). None:
    /// nobody asked, nothing is kept (every other bar on every platform paints past it).
    static PAINTED_HINTS: std::cell::RefCell<Option<Vec<(Area, Button)>>> = const { std::cell::RefCell::new(None) };
}

/// At most this many pills are kept (a few bars' worth).
const MAX_KEPT_HINTS: usize = 32;

/// From now on this thread keeps the hint pills it paints, until `take_painted_hints` (anything kept before goes).
pub fn record_painted_hints() {
    PAINTED_HINTS.with(|p| *p.borrow_mut() = Some(Vec::new()));
}

/// The two buttons of a hint that names a pair ("L1/R1", "L1 R1", "< >"), each a button of its own.
fn pair_buttons(key: &str) -> Option<(Button, Button)> {
    // "< >", the D-pad's Left and Right (the one way the bar writes them since 0.9).
    if key == "< >" {
        return Some((Button::Left, Button::Right));
    }
    if key == "Up/Down" {
        return Some((Button::Up, Button::Down));
    }
    let parts: Vec<&str> = key.split([' ', '/']).filter(|p| !p.is_empty()).collect();
    match parts[..] {
        [a, b] => Some((hint_button(a)?, hint_button(b)?)),
        _ => None,
    }
}

/// A key painted outside the bar as a hint of its own (the first start's "L2 Aa"): kept with the pills while they are
/// kept (`record_painted_hints`), so a tap on it is that button's press too.
pub fn note_painted_hint(area: Area, button: Button) {
    PAINTED_HINTS.with(|p| {
        if let Some(kept) = p.borrow_mut().as_mut().filter(|k| k.len() < MAX_KEPT_HINTS) {
            kept.push((area, button));
        }
    });
}

/// The hint pills painted since `record_painted_hints` (a tap on one is that button's press); the keeping ends.
pub fn take_painted_hints() -> Vec<(Area, Button)> {
    PAINTED_HINTS.with(|p| p.borrow_mut().take().unwrap_or_default())
}

/// A hint key: its round cap (`x`, `y`, `w`, `h`) in `bg` and `key` centred on it in Body `px` in `fg`, its baseline at
/// `base`, as the Button symbols in use show it (`button_prompts`): A, B, X and Y on Xbox's colours or as the
/// PlayStation shapes, every other key as it is. Every hint key goes through here (both hint bars, the manual's chips).
pub fn key_cap(c: &mut Canvas, text: &mut Text, (x, y, w, h): (i32, i32, i32, i32), key: &str, px: u32, base: i32, (bg, fg): (u32, u32)) {
    let (bg, fg) = button_prompts::colours(key).unwrap_or_else(|| cap_colours(bg, fg));
    if crate::retro::on() {
        crate::retro::cap(c, x, y, w, h, bg);
    } else {
        c.round_rect(x, y, w, h, h / 2, bg);
    }
    let shown = button_prompts::shown(key);
    let tw = text.width(Face::Body, px, shown);
    text.draw(c, Face::Body, px, x + (w - tw) / 2, base, fg, shown);
}

/// The least contrast between a key's letters and its cap (WCAG AA for text).
pub const CAP_CONTRAST: f64 = 4.5;

/// What a cap turned round (`cap_colours`: a light cap asked for, light letters given) aims for: WCAG AAA (7:1). The letters
/// are thin, and a 640x480 panel shows the 1280x960 layout halved, which mixes a stroke with the cap around it: at 4.56:1
/// (Clean's cap #79756d, white letters) the R36S's hint bar showed pale caps with letters that were hard to read (hand test
/// 20.11.2026 #15d). With 7:1 the halved letters keep 4.5:1 (`a_halved_key_cap_keeps_its_letters_readable`).
pub const TURNED_CAP_CONTRAST: f64 = 7.0;

/// The colours a key cap is painted in for the cap `bg` and letters `fg` a page asks for (`pal().chip`, `pal().pill`):
/// always light letters on a darker cap, at least `CAP_CONTRAST` apart. In the dark appearance the pages ask for a light
/// cap with dark letters (Retro Cocoa's cream, Warm's grey); on the Brick's bright panel the thin dark strokes of a
/// pixel face vanished in the cap's glow: L1, R1 and "< >" read as blank white keys, MENU and START as pale grey ones
/// (photos of the hand test, 17.11.2026), while the white letters on the red B and green A stayed. Here such a cap turns
/// round: the page's text colour (or the cap's own, if lighter) on the lightest mix of the two that still holds
/// `CAP_CONTRAST`. A cap already darker than its letters (the light appearance) stays as it is.
pub fn cap_colours(bg: u32, fg: u32) -> (u32, u32) {
    use crate::palette::{contrast, luminance};
    if luminance(bg) <= luminance(fg) {
        // A cap already darker than its letters (the light appearance) keeps its colour, a shade darker where the letters
        // need it to hold `TURNED_CAP_CONTRAST` too (halved on 640x480 the same as a turned cap).
        let mut cap = bg;
        for k in (0..=255u32).step_by(5) {
            cap = crate::gfx::mix(bg, 0x000000, k);
            if contrast(fg, cap) >= TURNED_CAP_CONTRAST {
                break;
            }
        }
        return (cap, fg);
    }
    let text = pal().text;
    let light = if luminance(text) > luminance(bg) { text } else { bg };
    for k in (0..=255u32).rev().step_by(5) {
        let cap = crate::gfx::mix(fg, bg, k);
        if luminance(cap) < luminance(light) && contrast(light, cap) >= TURNED_CAP_CONTRAST {
            return (cap, light);
        }
    }
    (fg, light)
}

/// How wide the hint pill of `hints` is on a screen `screen` (w, h) big (`pill_hints`).
pub fn pill_width(text: &mut Text, screen: (i32, i32), hints: &[(&str, &str)]) -> i32 {
    pill_layout(text, screen, &on_screen(hints)).0
}

/// The pill's width and the hints it shows with each key's and label's width (`pill_hints`).
#[allow(clippy::type_complexity)]
fn pill_layout<'a>(text: &mut Text, (screen_w, screen_h): (i32, i32), hints: &[(&'a str, &'a str)]) -> (i32, u32, i32, Vec<((&'a str, &'a str), (i32, i32))>) {
    // Measured as `paint_bar` paints it: without a wide page's factor.
    let _one = type_scale::panel(1.0);
    // The `MAX_HINTS` most needed hints choose the type: a fitting bar keeps its exact old spacing and type at the text
    // size's hint size (`hint_bar_px`). Before losing one of them (French/Italian Details on the Mini), close the gaps,
    // then try slightly smaller letters. In Large text a bar keeps its larger letters and lets the least needed hint go
    // instead (smaller letters would read as Normal, or collapse Retro back to its Normal pixel step), except on a view
    // whose own keys outrank START (`start_yields`: the 3D case, the details grid, a game below Home): those keys are how
    // the view is used, so they all stay, on smaller letters if they must. So do a page's own keys under `room_for`. Only the last layout may drop one by
    // priority. The page's further hints never shrink the type: they join at the size chosen while there is room
    // (`hints_kept`).
    let core = core_hints(hints);
    let top = hint_bar_px();
    let mut layouts = vec![(top, 15), (top, 10), (top, 6)];
    if !type_scale::is_large_scaled() || START_YIELDS.with(|y| y.get()) || core_count() > MAX_HINTS {
        if top > SMALL {
            layouts.push((SMALL, 6));
        }
        layouts.extend([(27, 6), (24, 6), (22, 6)]);
    }
    let key = hint_key(screen_h);
    for (index, &(px, gap)) in layouts.iter().enumerate() {
        let widths: Vec<(i32, i32)> = hints.iter().map(|(k, l)| (text.width(Face::Body, px, button_prompts::shown(k)).max(key - 16), text.width(Face::Body, px, l))).collect();
        let whole: Vec<i32> = widths.iter().map(|(kw, lw)| (kw + 16).max(key) + gap + lw + gap * 2).collect();
        let core_sum: i32 = whole.iter().zip(&core).filter(|(_, k)| **k).map(|(w, _)| w).sum();
        if core_sum + gap > screen_w - 2 * PAD && index + 1 < layouts.len() { continue; }
        let keep = hints_kept(hints, &whole, screen_w - 2 * PAD - gap);
        let mut shown: Vec<_> = hints.iter().copied().zip(widths).zip(keep).filter(|(_, k)| *k).map(|(h, _)| h).collect();
        // One order on every bar (docs/DESIGN.md "Hint bar"): B first, A last next to the face buttons, the rest
        // between in the page's order, whichever order the page lists them in (UX audit 05.12.2026: B stood beside A
        // on some pages and at the far left on others).
        shown.sort_by_key(|((key, _), _)| match *key { "B" => 0, "A" => 2, _ => 1 });
        let inner: i32 = shown.iter().map(|(_, (kw, lw))| (kw + 16).max(key) + gap + lw + gap * 2).sum();
        return (inner + gap, px, gap, shown);
    }
    unreachable!("last layout always taken")
}

/// The foot of a page of the Settings family: the hint pill at the bottom right (`pill_hints`) and the explanation of
/// the selected row at the left, never under the pill: its last line on the pill's line, the two lowest lines in the
/// column beside the pill and the ones above across the page (`footer_lines`), at most `lines` lines (the last shown
/// ending with "…"), in `color` (`pal().text`, or `pal().alert` for something that went wrong). A line break in
/// `desc` starts a new line. Returns the y of the explanation's top, so a list can stop above it.
#[allow(clippy::too_many_arguments)]
pub fn footer(c: &mut Canvas, text: &mut Text, hits: &mut HitMap, hints: &[(&str, &str)], desc: &str, lines: usize, color: u32) -> i32 {
    let pill_x = if hints.is_empty() {
        // No bar: a TV remote's sheet offers nothing of the page before (before 0.9: it kept the last page's keys).
        crate::tv_mode::note_no_bar();
        c.w - PAD
    } else {
        pill_hints(c, text, hits, hints)
    };
    footer_text(c, text, desc, pill_x, lines, color)
}

/// `footer`'s explanation alone, beside a hint pill already painted that starts at `pill_x` (Settings' categories paint
/// their hints first). Returns the y of the explanation's top.
pub fn footer_text(c: &mut Canvas, text: &mut Text, desc: &str, pill_x: i32, lines: usize, color: u32) -> i32 {
    let pill_top = hint_bar_top(c.h);
    let wrapped = footer_lines(text, desc, c.w, pill_x, lines);
    let px = footer_px(text, desc, pill_x);
    let (left, step, last) = (PAD + BTN_PAD, type_scale::line(px, 10), footer_baseline(c.h));
    // The lines are in the interface's language already (`footer_lines`): painted as they are, never looked up again.
    let translating = text.translating();
    text.set_translate(false);
    for (n, line) in wrapped.iter().enumerate() {
        text.draw(c, Face::Body, px, left, last - (wrapped.len() - 1 - n) as i32 * step, color, line);
    }
    text.set_translate(translating);
    (last - wrapped.len() as i32 * step).min(pill_top)
}

/// The top of the capitals of `desc`'s first line as `footer` paints it in at most `lines` lines on a `w`×`h` screen
/// beside a hint pill starting at `pill_x` (`type_scale::mid` is half their height), and how many lines it takes: where
/// a list over it may end (a gap above this).
pub fn footer_top(text: &mut Text, desc: &str, w: i32, h: i32, pill_x: i32, lines: usize) -> (i32, usize) {
    let n = footer_lines(text, desc, w, pill_x, lines).len();
    let px = footer_px(text, desc, pill_x);
    (footer_baseline(h) - (n as i32 - 1).max(0) * type_scale::line(px, 10) - 2 * type_scale::mid(px), n)
}

/// Fixed top y reserved for a footer of up to `lines` lines on a screen `screen_h` high, independent of how many
/// lines the currently highlighted row's description wraps to (`SMALL` at the active text size). Callers sizing
/// scrolling lists or panels above `kit::footer` should use this (or `footer_stable_top`) so visible row counts
/// and row heights never jump while moving between short and long descriptions.
pub fn footer_reserved_top(screen_h: i32, lines: usize) -> i32 {
    let lines = lines.max(1) as i32;
    let step = type_scale::line(SMALL, 10);
    (footer_baseline(screen_h) - lines * step).min(hint_bar_top(screen_h))
}

/// Stable top y reserved across every description of a page (each capped at `lines`), so a list with varying
/// description lengths never changes visible row count as selection moves, while still not reserving unused lines
/// above the page's tallest actual description.
pub fn footer_stable_top<'a>(
    text: &mut Text,
    w: i32,
    h: i32,
    pill_x: i32,
    lines: usize,
    descs: impl IntoIterator<Item = &'a str>,
) -> i32 {
    let mut top = hint_bar_top(h);
    for d in descs {
        if d.trim().is_empty() {
            continue;
        }
        let (t, _) = footer_top(text, d, w, h, pill_x, lines);
        top = top.min(t);
    }
    top
}

/// The words of a line as it may break: at plain spaces only. A no-break space (French "Complet\u{a0}:") holds its two
/// sides together; `split_whitespace` broke there and joined them again with a plain space, so ":" could start a line.
/// A lone "&" holds the words on both sides of it ("Lights & buttons", a page's name): it never starts or ends a line
/// (18.11.2026: "& buttons." stood alone under "Settings › Controls › Lights" beside the flatter hint bar).
#[cfg(test)]
fn words_of(line: &str) -> Vec<&str> {
    units_of(line).into_iter().map(|(_, w)| w).collect()
}

/// `words_of` with what joins each to the one before: a space between words, nothing between two hanzi or kana, where
/// Chinese and Japanese break too (`text::line_units`, with kinsoku). A Chinese sentence was one "word" wider than the
/// column and never stood beside the pill: a line more than English (24.11.2026, Options in Large text).
fn units_of(line: &str) -> Vec<(&'static str, &str)> {
    word_spans(line).into_iter().flat_map(|w| {
        let parts = crate::text::line_units(w);
        if parts.len() > 1 && parts.iter().skip(1).all(|(g, _)| g.is_empty()) { parts } else { vec![(" ", w)] }
    }).collect()
}

/// Units joined as they stood: the first without its glue.
fn join_units(units: &[(&str, &str)]) -> String {
    let mut out = String::new();
    for (i, (glue, w)) in units.iter().enumerate() {
        if i > 0 {
            out.push_str(glue);
        }
        out.push_str(w);
    }
    out
}

fn word_spans(line: &str) -> Vec<&str> {
    // Each word's byte range in `line`.
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut at = 0;
    for w in line.split(' ') {
        if !w.is_empty() {
            spans.push((at, at + w.len()));
        }
        at += w.len() + 1;
    }
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i < spans.len() {
        let (mut a, mut b) = spans[i];
        // This word, and an "&" after it with the word after that.
        while i + 2 < spans.len() && &line[spans[i + 1].0..spans[i + 1].1] == "&" {
            b = spans[i + 2].1;
            i += 2;
        }
        if &line[a..b] == "&" {
            // A leading "&" (or one at the end) joins what follows (or what precedes).
            if let Some(next) = spans.get(i + 1) {
                b = next.1;
                i += 1;
            } else if let Some(prev) = out.pop() {
                a = prev.0;
            }
        }
        out.push((a, b));
        i += 1;
    }
    out.into_iter().map(|(a, b)| &line[a..b]).collect()
}

/// The lines `footer` paints `desc` in on a screen `screen_w` wide with the hint pill starting at `pill_x`: wrapped
/// from the bottom up, the two lowest (beside the pill) to the column left of it, the rest to the page's width, each
/// paragraph (a line of `desc`) on lines of its own. At most `lines`: a longer one is wrapped to the column alone,
/// the last line shown ending with "…".
pub fn footer_lines(text: &mut Text, desc: &str, screen_w: i32, pill_x: i32, lines: usize) -> Vec<String> {
    let px = footer_px(text, desc, pill_x);
    let left = PAD + BTN_PAD;
    let (column, wide) = (pill_x - 24 - left, screen_w - 2 * left);
    let paragraphs: Vec<&str> = desc.trim().lines().filter(|l| !l.trim().is_empty()).collect();
    let mut budget = 2usize;
    let mut parts: Vec<Vec<String>> = Vec::new();
    for p in paragraphs.iter().rev() {
        if budget == 0 {
            parts.push(text.wrap_prose(Face::Body, px, p, wide));
            continue;
        }
        let narrow = text.wrap_prose(Face::Body, px, p, column);
        let k = budget.min(narrow.len());
        budget -= k;
        // A word wider than the column is never broken beside the pill: it goes above, across the page ("despertarlo." in
        // Retro's even-width letters, Large Spanish at 1024x768).
        let too_wide = |w: &str, text: &mut Text| text.width_plain(Face::Body, px, w) > column;
        // The words as painted: the paragraph in the interface's language (`wrap_prose` translates it as well).
        let shown = text.translated(p).to_string();
        let unbroken = !units_of(&shown).into_iter().any(|(_, w)| too_wide(w, text));
        // A line of the plain wrap that starts or ends at a lone "&" takes the way below, which keeps it with its words.
        let at_ampersand = narrow.iter().any(|l| l.starts_with("& ") || l.ends_with(" &") || l == "&");
        if k == narrow.len() && unbroken && !at_ampersand {
            parts.push(narrow);
            continue;
        }
        // The lines beside the pill are filled from the paragraph's end, the rest stands above across the page: a
        // lone word stays off the pill's line ("a TV."). The lines are the interface's language and this handheld's words
        // already, so they are measured and wrapped as they are: never looked up again (a piece like "Shelf, Easy," would
        // run the language table's patterns, which Settings' first frame must not, tests/settings_pages.rs) and never
        // reworded (Pocket Sync's "your other Pockets" became "your other Bricks" on a TrimUI).
        let part = text.literal(|text| {
            let mut words: Vec<(&str, &str)> = if unbroken {
                // The narrow lines' units, joined where two lines meet as they stood in the paragraph: nothing between two
                // hanzi, a space between "RomM" and "サーバー".
                let mut all: Vec<(&str, &str)> = Vec::new();
                for l in &narrow {
                    let mut units = units_of(l);
                    if let (Some((_, before)), Some(first)) = (all.last(), units.first_mut()) {
                        if shown.contains(&format!("{before}{}", first.1)) && !shown.contains(&format!("{before} {}", first.1)) {
                            first.0 = "";
                        }
                    }
                    all.append(&mut units);
                }
                all
            } else {
                units_of(&shown)
            };
            let mut beside: Vec<String> = Vec::new();
            for _ in 0..k {
                let mut line: Vec<(&str, &str)> = Vec::new();
                while let Some(&w) = words.last() {
                    let candidate = join_units(&std::iter::once(w).chain(line.iter().copied()).collect::<Vec<_>>());
                    if (!line.is_empty() || too_wide(w.1, text)) && text.width(Face::Body, px, &candidate) > column {
                        break;
                    }
                    line.insert(0, w);
                    words.pop();
                }
                beside.insert(0, join_units(&line));
            }
            // A short line above gets words back from the first line beside the pill until the two are about as long
            // ("LCD grid imitates a handheld screen," over "scanlines and CRT a TV.", not "LCD grid" alone on top).
            let mut part = if words.is_empty() { Vec::new() } else { text.wrap_prose(Face::Body, px, &join_units(&words), wide) };
            if let ([above], Some(first)) = (part.as_mut_slice(), beside.first_mut()) {
                while text.width(Face::Body, px, above) < text.width(Face::Body, px, first) {
                    let units = units_of(first);
                    let [(_, word), rest @ ..] = units.as_slice() else { break };
                    if rest.is_empty() {
                        break;
                    }
                    // The glue the paragraph had between the two: nothing between hanzi, a space between "RomM" and "サ".
                    let tail = units_of(above).last().map_or(String::new(), |(_, t)| t.to_string());
                    let glue = if shown.contains(&format!("{tail}{word}")) && !shown.contains(&format!("{tail} {word}")) { "" } else { " " };
                    let longer = format!("{above}{glue}{word}");
                    if text.width(Face::Body, px, &longer) > wide {
                        break;
                    }
                    let rest = join_units(rest);
                    *above = longer;
                    *first = rest;
                }
            }
            part.extend(beside);
            part
        });
        text.keep_lines_of(p, &part);
        parts.push(part);
    }
    let out: Vec<String> = parts.into_iter().rev().flatten().collect();
    if out.len() <= lines {
        return out;
    }
    let mut out: Vec<String> = Vec::new();
    for p in paragraphs {
        let room = lines.saturating_sub(out.len());
        if room == 0 {
            break;
        }
        out.extend(text.wrap_prose_at_most(Face::Body, px, p, column, room));
    }
    out
}

/// The size `footer` paints `desc` at beside a hint pill starting at `pill_x`: `SMALL`, a step smaller when a word of
/// it (in the interface's language) is wider than the column beside the pill, which would break it in two
/// ("despertarl" over "o." in Retro's even-width letters, Large Spanish at 1024x768).
pub fn footer_px(text: &mut Text, desc: &str, pill_x: i32) -> u32 {
    let column = pill_x - 24 - (PAD + BTN_PAD);
    let shown = text.translated(desc).to_string();
    if units_of(&shown).into_iter().any(|(_, w)| text.width_plain(Face::Body, SMALL, w) > column) {
        crate::title_block::smaller(SMALL)
    } else {
        SMALL
    }
}

/// Where `footer` puts its last line when the explanation stands beside the pill: the baseline on the pill's line.
pub fn footer_baseline(screen_h: i32) -> i32 {
    hint_bar_mid(screen_h) + type_scale::mid(SMALL)
}

/// The selection of a list row at (x, y), `w` x `h` (docs/DESIGN.md "Lists"): one sheet of the pulled-out label's
/// paper across the whole row, 4 px in from its top and bottom, lifted off a light page by the label's shadow. It was
/// a paper pill round the name running into a grey band, which looked half loaded (2).
/// Everything on it is `pal().ink`, quieter parts `pal().label_dust`.
pub fn selection(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32) {
    crate::nav_probe::focus(c, (x, y, w, h));
    let (y, h) = (y + 4, h - 8);
    if crate::retro::on() {
        crate::retro::bar(c, x, y, w, h);
        return;
    }
    c.round_rect(x, y, w, h, h / 2, pal().select);
    crate::game_card_model::lift_shadow(c, x + h / 2, y + h, w - h, pal().t);
}

/// `selection` with the game's system stripe as a short bar inside its left end, like a case's spine: the pause
/// menu's pages.
pub fn selection_striped(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, stripe: u32) {
    selection(c, x, y, w, h);
    let bar = (h - 8) / 2;
    let top = y + h / 2 - bar / 2;
    if crate::retro::on() {
        // Keep the stripe between the bevel and the cursor.
        c.rect(x + crate::retro::U, top, crate::retro::U, bar, stripe);
    } else {
        c.round_rect(x + 12, top, 6, bar, 3, stripe);
    }
}

/// A list row in the Settings style: the name `BTN_PAD` in, on the selection's paper when selected. Returns its text
/// baseline.
pub fn row_label(c: &mut Canvas, text: &mut Text, (x, y, w, h): (i32, i32, i32, i32), font: u32, label: &str, selected: bool) -> i32 {
    let base = y + h / 2 + type_scale::mid(font);
    crate::nav_probe::row(c, (x, y, w, h));
    if selected {
        selection(c, x, y, w, h);
    }
    text.draw(c, Face::Body, font, x + BTN_PAD, base, if selected { pal().ink } else { pal().text }, label);
    base
}

/// A drawn angle in the icons' manner (one colour, round ends): pointing right (`>`) or left (`<`), `h` tall, its
/// point at `tip` on the line `mid`. Rows and values use it instead of the letters ">" and "‹ ›".
pub fn chevron(c: &mut Canvas, tip: i32, mid: i32, h: i32, right: bool, color: u32) {
    angle(c, (tip, mid), h, right, color, if right { ">" } else { "<" }, (h / 12).max(1));
}

/// `chevron`, recorded for the snapshot checks as `name`: the angle is a mark like the letter it replaces ("›" of a
/// switch, ">" of a page), and nothing may run into it.
fn angle(c: &mut Canvas, (tip, mid): (i32, i32), h: i32, right: bool, color: u32, name: &str, r: i32) {
    let half = (h / 2 - r).max(1);
    let reach = half * 2 / 3;
    let w = reach + 2 * r + 1;
    crate::text::boxes::area(c, (if right { tip - w } else { tip }, mid - h / 2, w, h), name);
    if crate::retro::on() {
        // An odd number of steps keeps both arms identical around the tip.
        let step = ((h + 3 * c.n()) / (7 * c.n())).max(1) * c.n();
        let arm = ((h / step - 1) / 2).clamp(1, 4);
        let stroke = (2 * r + 1).min(w);
        for k in -arm..=arm {
            let dx = k.abs() * (w - stroke) / arm;
            let x = if right { tip - stroke + 1 - dx } else { tip + dx };
            c.rect(x, mid - step / 2 + k * step, stroke, step, color);
        }
        return;
    }
    // A disc per step down each stroke, all of them one shape: each disc as its rows (as `Canvas::disc` paints them),
    // painted once (gfx::Canvas::fill_rects), so the discs' soft edges don't pile up where they overlap.
    let mut rows = Vec::new();
    for k in 0..=half {
        let dx = reach * k / half;
        let x = if right { tip - r - dx } else { tip + r + dx };
        for y in [mid - k, mid + k] {
            for dy in -r..=r {
                let w = ((r * r - dy * dy) as f32).sqrt() as i32;
                rows.push((x - w, y + dy, w * 2 + 1, 1));
            }
        }
    }
    c.fill_rects(&rows, color);
}

/// How a row's value reads (`row_value`): its words, and its marks.
fn value_parts(value: &str) -> (&str, bool, bool) {
    if let Some(v) = value.strip_prefix("‹ ").and_then(|v| v.strip_suffix(" ›")) {
        return (v, true, false);
    }
    match value.strip_suffix('>') {
        Some(v) => (v.trim_end(), false, true),
        None => (value, false, false),
    }
}

/// A row's value at the right of a list, its right edge at `right`, on the baseline `base`: "Home net >" (a row that
/// opens a page) with a drawn angle after the words, "‹ On ›" (the selected row's switch, Left/Right change it)
/// between two. The angles stand where the letters were, so a finger's areas measured on the string still fit. On the
/// selected row all of it is ink on the paper; elsewhere the words and a page's angle are `pal().text` (a switch's
/// angles are only on the selected row), so every row says whether it opens a page before the cursor gets there. Returns the width it took.
pub fn row_value(c: &mut Canvas, text: &mut Text, font: u32, right: i32, base: i32, value: &str, selected: bool) -> i32 {
    let colours = if selected { (pal().ink, pal().ink) } else { (pal().text, pal().dust) };
    row_value_in(c, text, font, right, base, value, colours)
}

/// `row_value` with the words in `fg` and the angles in `mark`: a list whose paper glides to the selection blends
/// them as it passes (`app_motion::under`).
pub fn row_value_in(c: &mut Canvas, text: &mut Text, font: u32, right: i32, base: i32, value: &str, (fg, mark): (u32, u32)) -> i32 {
    let (words, switch, opens) = value_parts(value);
    let mid = base - type_scale::mid(font);
    let px = type_scale::px(font) as i32;
    let ww = text.width(Face::Body, font, words);
    if switch {
        let (lw, rw) = (text.width(Face::Body, font, "‹ "), text.width(Face::Body, font, " ›"));
        let x = right - rw - ww - lw;
        // A little larger than the letters' ‹ › (0.5.1): the selected row's value reads as one to step with Left/Right.
        let h = px * 11 / 20;
        angle(c, (x + 2, mid), h, false, mark, "‹", (h / 10).max(1));
        text.draw(c, Face::Body, font, x + lw, base, fg, words);
        angle(c, (right - 2, mid), h, true, mark, "›", (h / 10).max(1));
        return lw + ww + rw;
    }
    if opens {
        let aw = text.width(Face::Body, font, " >");
        let tail = if words.is_empty() { aw - text.width(Face::Body, font, " ") } else { aw };
        text.draw(c, Face::Body, font, right - tail - ww, base, fg, words);
        // A page's angle (0.5.1, a hand walk: which rows open a page was not clear enough): as tall as the letters, a
        // little bolder than the switch's, in the words' colour on every row, not the quiet one.
        let h = px * 7 / 10;
        angle(c, (right - 2, mid), h, true, fg, ">", (h / 9).max(1));
        return ww + tail;
    }
    text.draw_right(c, Face::Body, font, right, base, fg, words);
    ww
}

/// A row of a shelf-family list (the first start's lists, Settings' pages there, the search's results): a spine-coloured
/// bar, the selected one the pulled-out label's paper, lifted off a light page by the label's shadow (the selection in
/// Light was paper on paper, the weakest in the app). The caller paints ink on the selected one.
pub fn shelf_row(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, selected: bool) {
    crate::nav_probe::row(c, (x, y, w, h));
    if selected {
        crate::nav_probe::focus(c, (x, y, w, h));
    }
    if crate::retro::on() {
        if selected {
            crate::retro::bar(c, x, y, w, h);
        } else {
            crate::retro::notched(c, x, y, w, h, pal().spine);
        }
        return;
    }
    c.rect(x, y, w, h, if selected { pal().label } else { pal().spine });
    if selected {
        crate::game_card_model::lift_shadow(c, x, y + h, w, pal().t);
    }
}

/// The bar at the right edge of a list longer than its window: a 4 px track `track` high from `top`, its thumb where
/// the `visible` rows from `first` sit among `len`.
pub fn scrollbar(c: &mut Canvas, top: i32, track: i32, first: usize, visible: usize, len: usize) {
    if len <= visible || len == 0 {
        return;
    }
    let (bar_h, bar_y) = (track * visible as i32 / len as i32, track * first as i32 / len as i32);
    crate::nav_probe::list(c, (0, top, c.w, track));
    c.rect(c.w - 12, top, 4, track, pal().pill);
    c.rect(c.w - 12, top + bar_y, 4, bar_h.max(12), pal().chip);
}

/// A panel: a live readout or a state that is not a choice (Performance & fan's "Now", safe mode's "What happened"),
/// a rounded box in the pill colour. Its text starts `PANEL_PAD` in.
pub fn panel(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32) {
    if crate::retro::on() {
        crate::retro::frame(c, x, y, w, h, pal().pill);
        return;
    }
    c.round_rect(x, y, w, h, PANEL_R, pal().pill);
}

/// A state panel's label ("Status", `label` as shown) has its baseline 30 px under the panel's top and its last line
/// `under` px over the panel's bottom: how far everything in the panel moves down so that both ends have the same air
/// (the capitals stood on the top edge in Large). The panel keeps its height, so nothing under it moves.
pub fn state_panel_shift(text: &mut Text, label: &str, under: i32) -> i32 {
    ((under - (30 - text.ink_top(Face::Body, 24, label))) / 2).max(0)
}

/// A sheet over a dimmed page (a dialog, a picker): the page colour with a hairline round it, and on paper the
/// label's soft shadow under it so it lifts off the page.
pub fn sheet(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32) {
    // For the snapshot checks of Settings → Text size: the page under the sheet is dimmed, not read.
    crate::text::boxes::covered();
    if crate::retro::on() {
        crate::retro::frame(c, x, y, w, h, pal().void);
        return;
    }
    c.rect(x, y, w, h, pal().void);
    if pal().t > 0 {
        c.frame(x, y, w, h, 1, pal().pick(VOID, 0xd6d0c4));
        crate::game_card_model::lift_shadow(c, x, y + h, w, pal().t);
    } else {
        c.frame(x, y, w, h, 1, pal().pill);
    }
}

/// A fact's value that leads to a list of games (Connections: the game's developer, series, genre on the info page and
/// the box's back): the value, then a small drawn arrow in `quiet`; the selected one, both on a pill of `pill` with
/// `on_pill`, the way a shelf list's selection is paper with ink. `base` is the text's baseline; the value is cut with
/// "…" to stay inside `w` with its arrow and the pill's ends. Returns the width it took from `x`.
pub fn link_value(c: &mut Canvas, text: &mut Text, (x, base, w): (i32, i32, i32), value: &str, selected: bool, (fg, quiet, pill, on_pill): (u32, u32, u32, u32)) -> i32 {
    const FONT: u32 = 28;
    let (gap, end) = (12, 14);
    let a = type_scale::wide(10, FONT);
    let v = text.fit(Face::Body, FONT, value, w - gap - a - end);
    let vw = text.width(Face::Body, FONT, &v);
    let mid = base - type_scale::mid(FONT);
    if selected {
        let h = type_scale::row(44, FONT) - 6;
        c.round_rect(x - end, mid - h / 2, vw + gap + a + 2 * end, h, h / 2, pill);
    }
    text.draw(c, Face::Body, FONT, x, base, if selected { on_pill } else { fg }, &v);
    arrow(c, x + vw + gap, mid, a, if selected { on_pill } else { quiet });
    vw + gap + a
}

/// A small arrow pointing right, `w` wide, its point on `mid`.
fn arrow(c: &mut Canvas, x: i32, mid: i32, w: i32, color: u32) {
    let s = (w * 7 / 10).max(3);
    // One shape of rows: painted natively, its rows don't each keep a whole screen pixel (gfx::Canvas::fill_rects).
    let rows: Vec<_> = (-s..=s).map(|dy| (x, mid + dy, (w * (s - dy.abs()) / s).max(1), 1)).collect();
    c.fill_rects(&rows, color);
}

/// An empty page: its picture (`art`, an `ui_art` vignette) above the words, the heading in Title 37 and what to do in
/// Body 30 Quiet, left aligned at `x` and at most `w` wide, the heading's baseline at `base` (moved down as far as the
/// picture needs; the picture no higher than `top`). At most three lines of explanation, the last ending with "…"
/// above `bottom`. Returns the y under the words. Where the room can't take the picture, it is left out, never the
/// words. (The search keeps its own: its picture stands right of the words, the keyboard may take the room below.)
#[allow(clippy::too_many_arguments)]
pub fn empty_state(c: &mut Canvas, text: &mut Text, art: Option<Art>, (x, w): (i32, i32), top: i32, base: i32, bottom: i32, heading: &str, line: &str) -> i32 {
    let room = |c: &Canvas, art: Art| ui_art::size(art, ui_art::empty_scale(c.h)).1 + 28 + 3 * type_scale::line(SMALL, 12) < bottom - top - 60;
    let dy = match art {
        Some(art) if room(c, art) => ui_art::above_words(c, art, x, false, top, base, 37),
        _ => 0,
    };
    let base = base + dy;
    let heading = text.fit(Face::Title, 37, heading, w);
    text.draw(c, Face::Title, 37, x, base, pal().text, &heading);
    let step = type_scale::line(SMALL, 12);
    let mut y = base + 50 + type_scale::grow(SMALL);
    let lines = text.wrap_prose_at_most(Face::Body, SMALL, line, w, 3);
    for l in lines {
        if y > bottom {
            break;
        }
        text.draw(c, Face::Body, SMALL, x, y, pal().quiet, &l);
        y += step;
    }
    y
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pills Android's first start taps are kept only when asked for, and never pile up (every bar of
    /// every page paints through here, all the time).
    #[test]
    fn painted_hints_are_kept_only_when_asked_and_never_pile_up() {
        let mut text = crate::text::Text::builtin();
        let mut px = vec![0u32; 640 * 480];
        let mut paint = || {
            let mut c = Canvas::new(&mut px, 640, 480);
            page_hints(&mut c, &mut text, &[("A", "Open"), ("B", "Back")]);
        };
        paint();
        assert!(take_painted_hints().is_empty(), "nobody asked: nothing kept");
        record_painted_hints();
        paint();
        let kept = take_painted_hints();
        let mut buttons: Vec<Button> = kept.iter().map(|(_, b)| *b).collect();
        buttons.sort_by_key(|b| format!("{b:?}"));
        assert_eq!(buttons, vec![Button::East, Button::South], "{kept:?}");
        assert!(take_painted_hints().is_empty(), "taken once, and the keeping ended");
        record_painted_hints();
        for _ in 0..500 {
            paint();
        }
        assert!(take_painted_hints().len() <= MAX_KEPT_HINTS, "a forgotten take keeps a few bars, not every frame's");
    }

    #[test]
    fn arrows_and_angles_painted_natively_are_the_old_picture_not_a_pixel_thicker() {
        // The link arrow (1 px rows) and a row's angle (a disc per step) at even and odd places on a 640x480 panel
        // painted natively: the same picture as the design canvas through the 2:1 filter (they grew a pixel at the
        // bottom and the angle's overlapping discs piled up their soft edges when each piece rounded by itself).
        use crate::gfx::tests::{old_and_new, close};
        for (x, mid) in [(20, 30), (21, 31), (20, 31), (21, 30)] {
            for w in [10, 13, 22] {
                let pair = old_and_new(60, 40, |c| arrow(c, x, mid, w, 0xffffff));
                assert_eq!(pair.0, pair.1, "arrow {w} wide at {x},{mid}");
            }
            for (h, right) in [(15, true), (24, false), (33, true)] {
                close(&format!("angle {h} at {x},{mid}"), 0, old_and_new(60, 40, |c| angle(c, (x + 30, mid), h, right, 0xf0e0d0, ">", (h / 12).max(1))));
            }
        }
    }

    /// One order on every bar (UX audit 05.12.2026): B stood right before A on the notices, the pause menu, Lens and
    /// Echoes, at the far left on the game card and the box, in the middle on the empty Home. Now B first, A last, the
    /// rest in the page's order, on every page whatever order it lists them in, on every panel and in the long languages.
    #[test]
    fn b_stands_first_and_a_last_on_every_bar() {
        let mut text = Text::new();
        let bars: &[&[(&str, &str)]] = &[
            &[("A", "Check closely"), ("SELECT", "More about this"), ("B", "Close")],
            &[("A", "Play"), ("B", "Back"), ("X", "More"), ("START", "Game options"), ("L1 R1", "Scroll")],
            &[("X", "Add games"), ("B", "Look around"), ("START", "Settings"), ("A", "Find games")],
            &[("START", "Quick settings"), ("SELECT", "Recent games"), ("B", "Back"), ("A", "OK")],
            &[("B", "Back"), ("A", "Games"), ("X", "Credits"), ("Y", "Sources"), ("START", "Runs on")],
            &[("A", "Play"), ("X", "Details"), ("HOME", "Quick settings"), ("START", "Settings")],
        ];
        for lang in [crate::i18n::Lang::En, crate::i18n::Lang::De] {
            let _l = crate::i18n::for_this_thread(lang);
            for screen in [(640, 480), (720, 720), (1024, 768), (1240, 1080), (1280, 720)] {
                for bar in bars {
                    let shown: Vec<&str> = shown_hints(&mut text, screen, bar).iter().map(|(k, _)| *k).collect();
                    if let Some(b) = shown.iter().position(|k| *k == "B") {
                        assert_eq!(b, 0, "{lang:?} {screen:?}: B first: {shown:?}");
                    }
                    if let Some(a) = shown.iter().position(|k| *k == "A") {
                        assert_eq!(a, shown.len() - 1, "{lang:?} {screen:?}: A last: {shown:?}");
                    }
                    let rest: Vec<&str> = bar.iter().map(|(k, _)| *k).filter(|k| *k != "A" && *k != "B" && shown.contains(k)).collect();
                    let between: Vec<&str> = shown.iter().copied().filter(|k| *k != "A" && *k != "B").collect();
                    assert_eq!(between, rest, "{lang:?} {screen:?}: the rest in the page's order");
                }
            }
        }
    }

    #[test]
    fn a_hint_bar_shows_at_most_four_whole_hints_and_the_needed_ones_stay() {
        let shelf = [("A", "Play"), ("HOME", "Quick settings"), ("X", "Details"), ("Y", "Star"), ("SELECT", "Recent games"), ("START", "Settings")];
        let four = top_hints(&shelf, MAX_HINTS);
        assert_eq!(four, [("A", "Play"), ("HOME", "Quick settings"), ("X", "Details"), ("START", "Settings")], "Star and Recent games go, whole");
        let easy = [("A", "Play"), ("HOME", "Quick settings"), ("X", "Details"), ("Y", "Favourite"), ("SELECT", "Search"), ("START", "Settings")];
        let _lead = lead_ranks(EASY_LEAD);
        assert_eq!(top_hints(&easy, EASY_HINTS), [("A", "Play"), ("HOME", "Quick settings"), ("SELECT", "Search"), ("START", "Settings")], "Easy has four");
        let android_easy = [("A", "Play"), ("BACK", "Quick settings"), ("X", "Details"), ("Y", "Favourite"), ("SELECT", "Search"), ("START", "Settings")];
        assert_eq!(top_hints(&android_easy, EASY_HINTS), [("A", "Play"), ("BACK", "Quick settings"), ("SELECT", "Search"), ("START", "Settings")], "Android Easy keeps BACK Quick settings in HOME's slot");
        drop(_lead);
        // The pause menu: START (the way to the quick settings) outlasts SELECT.
        let pause = [("START", "Quick settings"), ("SELECT", "Recent games"), ("B", "Back"), ("A", "OK")];
        assert_eq!(top_hints(&pause, 3), [("START", "Quick settings"), ("B", "Back"), ("A", "OK")]);
        let few = [("B", "Back"), ("A", "OK")];
        assert_eq!(top_hints(&few, MAX_HINTS), few, "nothing goes that fits");
    }

    #[test]
    fn a_bar_shows_every_hint_that_fits_and_never_fewer_than_the_four_most_needed() {
        // Before 0.9 (the RG Rotate): the bar cut every page to four hints before it measured, so a 1440-px-wide bar
        // hid the fifth (Turn over on the 3D box, Review on Play History, Next on the user guide) on every screen.
        let mut text = Text::new();
        let lens = [("A", "Open"), ("START", "Show"), ("X", "Save"), ("Y", "Clear"), ("SELECT", "Order"), ("B", "Back")];
        let four = top_hints(&lens, MAX_HINTS);
        for screen in [(1280, 960), (1440, 1440), (1240, 1080), (1920, 1080)] {
            let shown = shown_hints(&mut text, screen, &lens);
            assert!(shown.len() > MAX_HINTS, "{screen:?}: room for more than four short hints: {shown:?}");
            for h in &four {
                assert!(shown.contains(h), "{screen:?}: {h:?} (one of the four most needed) stays: {shown:?}");
            }
            assert_eq!(shown.last(), Some(&("A", "Open")), "A stands last");
        }
        // Never worse than four: on a screen with room for the four alone, they keep their type and spacing.
        let long = [("A", "Play"), ("B", "Back"), ("START", "Game options"), ("X", "More"), ("< >", "Turn over"), ("SELECT", "Page")];
        let core = top_hints(&long, MAX_HINTS);
        for w in [700, 800, 958] {
            let all = pill_layout(&mut text, (w, 768), &long);
            let alone = pill_layout(&mut text, (w, 768), &core);
            assert_eq!((all.1, all.2), (alone.1, alone.2), "{w}: the further hints never shrink the type");
            let shown: Vec<_> = all.3.iter().map(|(h, _)| *h).collect();
            let shown_alone: Vec<_> = alone.3.iter().map(|(h, _)| *h).collect();
            for h in &shown_alone {
                assert!(shown.contains(h), "{w}: {h:?} shown with four is shown with six: {shown:?}");
            }
            assert!(all.0 <= w - 2 * PAD, "{w}: the pill fits its screen ({})", all.0);
        }
        // Never more than six, however wide.
        let many = [("A", "a"), ("B", "b"), ("X", "x"), ("Y", "y"), ("L1", "l"), ("R1", "r"), ("L2", "l"), ("R2", "r")];
        assert_eq!(shown_hints(&mut text, (1920, 1080), &many).len(), MAX_SHOWN);
    }

    #[test]
    fn further_hints_join_in_order_of_need_exactly_while_they_fit() {
        // Six hints of 100 px each, A B START pinned, X then Y then SELECT in the page's order (exact
        // boundaries, zero, one and two further hints).
        let h = [("A", "a"), ("X", "x"), ("Y", "y"), ("SELECT", "s"), ("START", "t"), ("B", "b")];
        let w = [100; 6];
        let kept = |room| -> Vec<&str> { h.iter().zip(hints_kept(&h, &w, room)).filter(|(_, k)| *k).map(|(h, _)| h.0).collect() };
        assert_eq!(kept(400), ["A", "X", "START", "B"], "the four most needed alone");
        assert_eq!(kept(499), ["A", "X", "START", "B"]);
        assert_eq!(kept(500), ["A", "X", "Y", "START", "B"], "one more where it fits");
        assert_eq!(kept(600), ["A", "X", "Y", "SELECT", "START", "B"], "and the next");
        assert_eq!(kept(350), ["A", "START", "B"], "short of four: the least needed of them goes, as before");
        // A longer fifth that doesn't fit leaves its place to a shorter sixth that does.
        let w = [100, 100, 300, 50, 100, 100];
        assert_eq!(h.iter().zip(hints_kept(&h, &w, 480)).filter(|(_, k)| *k).map(|(h, _)| h.0).collect::<Vec<_>>(), ["A", "X", "SELECT", "START", "B"]);
    }

    #[test]
    fn every_hint_writes_the_d_pad_s_pairs_one_way() {
        // Before 0.9: the bars said "LEFT RIGHT" on the box, "Left/Right" in setup and "< >" on most pages; German
        // "LINKS/RECHTS" pushed Turn over off the Brick's bar. One way now: "< >" for Left and Right, "Up/Down" for Up and
        // Down (the most used in the code and in the manual's key chips).
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        let mut stack = vec![dir];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    let src = std::fs::read_to_string(&p).unwrap();
                    for (n, line) in src.lines().enumerate() {
                        for bad in ["(\"LEFT RIGHT\",", "(\"Left/Right\",", "(\"LEFT/RIGHT\",", "(\"UP/DOWN\",", "(\"UP DOWN\","] {
                            if line.contains(bad) {
                                found.push(format!("{}:{}: {}", p.display(), n + 1, line.trim()));
                            }
                        }
                    }
                }
            }
        }
        assert!(found.is_empty(), "write \"< >\" and \"Up/Down\":\n{}", found.join("\n"));
    }

    #[test]
    fn a_pill_naming_a_pair_of_keys_is_two_taps() {
        assert_eq!(pair_buttons("L1/R1"), Some((Button::L1, Button::R1)));
        assert_eq!(pair_buttons("L1 R1"), Some((Button::L1, Button::R1)));
        assert_eq!(pair_buttons("< >"), Some((Button::Left, Button::Right)));
        assert_eq!(pair_buttons("A"), None);
    }

    #[test]
    fn only_the_native_720_to_899_line_screens_are_short() {
        // 1024x768 and 1280x720 are painted natively; the small panels (640x480 is painted at 1280x960) and
        // everything from 900 lines up keep the design's spacing.
        for h in [720, 768, 800, 899] {
            assert!(short_screen(h), "{h}");
        }
        for h in [480, 719, 900, 960, 1080, 1200] {
            assert!(!short_screen(h), "{h}");
        }
    }

    #[test]
    fn the_scroll_bar_is_only_there_when_the_list_is_longer_than_its_window() {
        let mut buf = vec![0u32; 200 * 100];
        let mut c = Canvas::new(&mut buf, 200, 100);
        scrollbar(&mut c, 0, 100, 0, 5, 5);
        assert!(buf.iter().all(|p| *p == 0));
        let mut c = Canvas::new(&mut buf, 200, 100);
        scrollbar(&mut c, 0, 100, 5, 5, 10);
        assert_eq!(buf[20 * 200 + 188], pal().pill, "the track");
        assert_eq!(buf[70 * 200 + 188], pal().chip, "the thumb, in the lower half for the second half of the list");
    }

    #[test]
    fn a_selected_row_is_one_sheet_of_paper() {
        let mut buf = vec![0u32; 600 * 80];
        let mut c = Canvas::new(&mut buf, 600, 80);
        selection(&mut c, 0, 0, 600, 66);
        assert_eq!(buf[33 * 600 + 100], pal().select);
        assert_eq!(buf[33 * 600 + 400], pal().select, "no band: the paper runs to the row's end");
        assert_eq!(pal().select, pal().label, "the selected row is on the label's paper");
    }

    #[test]
    fn a_value_names_its_marks() {
        assert_eq!(value_parts("Home net >"), ("Home net", false, true));
        assert_eq!(value_parts(">"), ("", false, true));
        assert_eq!(value_parts("‹ On ›"), ("On", true, false));
        assert_eq!(value_parts("Off"), ("Off", false, false));
    }

    #[test]
    fn an_angle_is_drawn_inside_its_box() {
        let mut buf = vec![0u32; 40 * 40];
        let mut c = Canvas::new(&mut buf, 40, 40);
        chevron(&mut c, 30, 20, 18, true, 1);
        let lit: Vec<(usize, usize)> = (0..40 * 40).filter(|i| buf[*i] == 1).map(|i| (i % 40, i / 40)).collect();
        assert!(!lit.is_empty());
        assert!(lit.iter().all(|(x, y)| (18..=30).contains(x) && (11..=29).contains(y)), "{lit:?}");
        assert!(lit.iter().any(|(x, y)| *x >= 28 && *y == 20), "the point at the right, on the middle line");
    }

    #[test]
    fn retro_hint_keys_keep_clear_of_the_frame() {
        use crate::font_style::{for_this_thread, FontStyle, RetroLetters};
        use crate::type_scale::TextSize;
        let mut text = Text::builtin().following_font();
        text.set_translate(false);
        for letters in [RetroLetters::Departure, RetroLetters::Pixelify] {
            let _style = for_this_thread(FontStyle::Retro, letters);
            for size in [TextSize::Normal, TextSize::Large] {
                type_scale::set(size);
                for panel in [(640, 480), (720, 720), (960, 720), (1024, 768), (1280, 720), (1920, 1080), (2560, 1600)] {
                    let logical = crate::scaled_layout::logical_size(panel);
                    crate::scaled_layout::set_step(logical, panel);
                    let n = crate::scaled_layout::native_divisor(panel).unwrap_or(1);
                    let canvas = (logical.0 / n, logical.1 / n);
                    let mut pixels = vec![pal().void; (canvas.0 * canvas.1) as usize];
                    let mut c = Canvas::screen(&mut pixels, canvas, n);
                    let (left, _) = paint_bar(&mut c, &mut text, &[("B", "Back"), ("A", "Open")], None);
                    let key = hint_key(c.h);
                    let top = hint_bar_top(c.h) + (hint_h(c.h) - key) / 2;
                    let edge = |y: i32| (y + c.n() / 2) / c.n() * c.n();
                    let span = left + key / 2..c.w - PAD - key / 2;
                    assert!(span.clone().any(|x| c.get(x, top + key / 2) != pal().pill));
                    for y in [edge(top) - c.n(), edge(top + key)] {
                        assert!(span.clone().all(|x| c.get(x, y) == pal().pill),
                            "{panel:?} {letters:?} {size:?}: no clear line between keys and rim");
                    }
                }
            }
        }
    }

    /// The TrimUI Brick's hand test (17.11.2026, Retro Cocoa, dark): L1, R1 and "< >" were blank white keys, MENU and START pale ones,
    /// dark pixel letters lost in the light cap's glow. Every key cap the pages ask for (`pal().chip`, `pal().pill`, as
    /// both hint bars, Settings' category row and the manual do), in every set of colours, Retro's too, dark and light,
    /// Barlow and Retro letters, is painted with letters lighter than the cap and at least `CAP_CONTRAST` from it.
    #[test]
    fn every_key_cap_has_light_letters_that_stand_out_from_it() {
        use crate::font_style::{for_this_thread, FontStyle, RetroLetters};
        use crate::palette::{contrast, luminance};
        let mut text = Text::new();
        text.set_translate(false);
        let mut faults = Vec::new();
        let (w, h) = (200, 80);
        let (x, y, cw, ch) = (20, 12, 150, 56);
        for style in [FontStyle::Barlow, FontStyle::Retro] {
            for letters in [RetroLetters::default(), RetroLetters::Pixelify] {
                if style == FontStyle::Barlow && letters != RetroLetters::default() {
                    continue;
                }
                let _style = for_this_thread(style, letters);
                let sets: Vec<(String, Box<dyn Fn()>)> = if style == FontStyle::Retro {
                    crate::retro::Colours::ALL.iter().map(|&k| (format!("{k:?}"), Box::new(move || crate::retro::set_colours(k)) as Box<dyn Fn()>)).collect()
                } else {
                    crate::palette::Colours::ALL.iter().map(|&k| (format!("{k:?}"), Box::new(move || crate::palette::set_colours(k)) as Box<dyn Fn()>)).collect()
                };
                for (name, set) in sets {
                    set();
                    for t in [0u8, 255] {
                        for key in ["L1", "R1", "< >", "MENU", "START", "SELECT", "HOME", "A", "B"] {
                            crate::palette::scoped(t, || {
                                let mut buf = vec![0u32; (w * h) as usize];
                                let mut c = Canvas::new(&mut buf, w as u32, h as u32);
                                let base = y + ch / 2 + type_scale::mid(SMALL);
                                key_cap(&mut c, &mut text, (x, y, cw, ch), key, SMALL, base, (pal().chip, pal().pill));
                                // The cap is the middle band's commonest colour; its letters the pixel furthest from it.
                                let band: Vec<u32> = (y + ch / 4..y + ch * 3 / 4).flat_map(|py| (x + 8..x + cw - 8).map(move |px| (px, py))).map(|(px, py)| c.get(px, py)).collect();
                                let mut counts = std::collections::HashMap::new();
                                for p in &band {
                                    *counts.entry(*p).or_insert(0) += 1;
                                }
                                let cap = *counts.iter().max_by_key(|(_, n)| **n).unwrap().0;
                                let ink = *band.iter().max_by(|a, b| contrast(**a, cap).total_cmp(&contrast(**b, cap))).unwrap();
                                let what = format!("{style:?}/{letters:?} {name} {} \"{key}\": cap {cap:06x}, letters {ink:06x}, {:.2}:1", if t == 0 { "dark" } else { "light" }, contrast(ink, cap));
                                if luminance(ink) <= luminance(cap) {
                                    faults.push(format!("{what}: dark letters on a light cap"));
                                } else if contrast(ink, cap) < CAP_CONTRAST {
                                    faults.push(format!("{what}: too little contrast"));
                                }
                            });
                        }
                    }
                }
            }
        }
        crate::palette::set_colours(crate::palette::Colours::Cocoa);
        assert!(faults.is_empty(), "{} key caps don't read:\n{}", faults.len(), faults.join("\n"));
    }

    /// R36S hand test 20.11.2026 #15d: on 640x480 (the layout halved) the B and A caps read as pale discs with letters
    /// lost in them. Every look's cap, painted at the 1280x960 layout's size and halved as `scaled_layout` does (2:1 box):
    /// the letters' strokes (the half of the letter's lit pixels furthest from the cap) keep 5:1 on average. Measured on
    /// 21.11.: caps at 4.5:1 gave 3.9-4.6 there, caps at 7:1 6.0-7.1.
    #[test]
    fn a_halved_key_cap_keeps_its_letters_readable() {
        use crate::font_style::{for_this_thread, FontStyle, RetroLetters};
        use crate::palette::contrast;
        let mut text = Text::new();
        text.set_translate(false);
        let mut faults = Vec::new();
        let key_h = hint_key(960);
        let (w, h) = (key_h * 3, key_h + 24);
        let (x, y) = (12, 12);
        for style in [FontStyle::Barlow, FontStyle::Retro] {
            let _style = for_this_thread(style, RetroLetters::default());
            let sets: Vec<(String, Box<dyn Fn()>)> = if style == FontStyle::Retro {
                crate::retro::Colours::ALL.iter().map(|&k| (format!("{k:?}"), Box::new(move || crate::retro::set_colours(k)) as Box<dyn Fn()>)).collect()
            } else {
                crate::palette::Colours::ALL.iter().map(|&k| (format!("{k:?}"), Box::new(move || crate::palette::set_colours(k)) as Box<dyn Fn()>)).collect()
            };
            for (name, set) in sets {
                set();
                for t in [0u8, 255] {
                    for key in ["A", "B"] {
                        crate::palette::scoped(t, || {
                            let mut buf = vec![0u32; (w * h) as usize];
                            let mut c = Canvas::new(&mut buf, w as u32, h as u32);
                            let base = y + key_h / 2 + type_scale::mid(SMALL);
                            key_cap(&mut c, &mut text, (x, y, key_h, key_h), key, SMALL, base, (pal().chip, pal().pill));
                            drop(c);
                            // 2:1 box reduction, channel by channel.
                            let half: Vec<u32> = (0..h / 2).flat_map(|py| (0..w / 2).map(move |px| (px, py))).map(|(px, py)| {
                                let at = |dx: i32, dy: i32| buf[((py * 2 + dy) * w + px * 2 + dx) as usize];
                                let ch = |sh: u32| ((at(0, 0) >> sh & 255) + (at(1, 0) >> sh & 255) + (at(0, 1) >> sh & 255) + (at(1, 1) >> sh & 255)) / 4;
                                ch(16) << 16 | ch(8) << 8 | ch(0)
                            }).collect();
                            let (hx, hy, hk) = (x / 2, y / 2, key_h / 2);
                            let inner: Vec<u32> = (hy + hk / 5..hy + hk * 4 / 5).flat_map(|py| (hx + hk / 5..hx + hk * 4 / 5).map(move |px| (px, py))).map(|(px, py)| half[(py * (w / 2) + px) as usize]).collect();
                            let mut counts = std::collections::HashMap::new();
                            for p in &inner {
                                *counts.entry(*p).or_insert(0) += 1;
                            }
                            let cap = *counts.iter().max_by_key(|(_, n)| **n).unwrap().0;
                            let mut lit: Vec<f64> = inner.iter().map(|p| contrast(*p, cap)).filter(|c| *c > 1.2).collect();
                            lit.sort_by(|a, b| b.total_cmp(a));
                            let top = &lit[..(lit.len() / 2).max(1)];
                            let mean = top.iter().sum::<f64>() / top.len() as f64;
                            if mean < 5.0 {
                                faults.push(format!("{style:?} {name} {} \"{key}\": cap {cap:06x}, letters {mean:.2}:1 after halving", if t == 0 { "dark" } else { "light" }));
                            }
                        });
                    }
                }
            }
        }
        crate::palette::set_colours(crate::palette::Colours::Cocoa);
        assert!(faults.is_empty(), "{} halved key caps don't read:\n{}", faults.len(), faults.join("\n"));
    }

    /// "&" binds the words beside it: never at a line's start or end (a page's name, "Lights & buttons").
    #[test]
    fn a_footer_never_breaks_at_an_ampersand() {
        assert_eq!(units_of("按 A 继续游戏"), vec![(" ", "按"), (" ", "A"), (" ", "继"), ("", "续"), ("", "游"), ("", "戏")]);
        assert_eq!(join_units(&units_of("在设置中更改。Wi-Fi 设置")), "在设置中更改。Wi-Fi 设置");
        assert_eq!(words_of("in Lights & buttons."), vec!["in", "Lights & buttons."]);
        assert_eq!(words_of("A & B & C d"), vec!["A & B & C", "d"]);
        assert_eq!(words_of("& x"), vec!["& x"]);
        let mut text = Text::new();
        text.set_translate(false);
        let desc = "F1/F2 are shortcuts, not game buttons. Set them in Settings › Controls › Lights & buttons.";
        for column in (200..1100).step_by(9) {
            let out = footer_lines(&mut text, desc, column + 600, column + 24 + PAD + BTN_PAD, 8);
            assert!(!out.iter().any(|l| l.starts_with('&') || l.ends_with('&')), "column {column}: {out:?}");
        }
    }

    /// French typography holds "Complet\u{a0}:" together with a no-break space (Settings' Motion line, 18.11.2026):
    /// `footer_lines` split it like a plain space and joined it with one, so the line read with a plain space and ":"
    /// could start a line. At every column, the lines put back together are the line itself, and none starts with
    /// French punctuation.
    #[test]
    fn a_footer_keeps_no_break_spaces() {
        let mut text = Text::new();
        text.set_translate(false);
        let desc = "Complet\u{a0}: les sélections glissent. Réduit\u{a0}: fondus seulement. Désactivé\u{a0}: rien ne bouge.";
        for column in (200..1100).step_by(9) {
            let out = footer_lines(&mut text, desc, column + 600, column + 24 + PAD + BTN_PAD, 8);
            assert_eq!(out.join(" "), desc, "column {column}: {out:?}");
            assert!(!out.iter().any(|l| l.starts_with([':', ';', '?', '!'])), "column {column}: {out:?}");
        }
    }

    /// The size sweep (1240x1080, German) found "ist." alone on the pill's line under a two-line explanation.
    #[test]
    fn a_footer_paragraph_does_not_end_on_one_word() {
        let mut text = Text::new();
        text.set_translate(false);
        // Whatever the column, no paragraph's last line is a lone word (`Text::wrap`).
        let desc = "Entfällt, solange die Farbkorrektur des Emulators an ist.";
        for column in (300..1100).step_by(7) {
            let out = footer_lines(&mut text, desc, column + 300, column + 24 + PAD + BTN_PAD, 5);
            if out.len() >= 2 {
                assert!(out.last().unwrap().contains(' '), "column {column}: {out:?}");
            }
        }
    }

    /// Sleep & power in Retro's letters, Large Spanish at 1024x768 (the merge gate, 09.11.2026): "despertarlo." was wider
    /// than the column beside the hints and came out broken in two. A word too wide for the column stays whole, above.
    /// A Chinese explanation has no spaces: it breaks between hanzi beside the pill like words do, never as one "word"
    /// too wide for the column that goes above and takes a line more (Options, Large text, 24.11.2026). Nothing lost,
    /// no space put in, every line beside the pill within the column.
    #[test]
    fn a_chinese_footer_breaks_between_hanzi_beside_the_pill() {
        let mut text = Text::new();
        text.set_translate(false);
        let desc = "电视般的行间暗线，在高分辨率菜单中会自动淡出，按 A 切换。";
        let column = text.width(Face::Body, SMALL, desc) * 2 / 3;
        let pill_x = column + 24 + PAD + BTN_PAD;
        let out = footer_lines(&mut text, desc, 1280, pill_x, 4);
        assert_eq!(out.len(), 2, "two lines beside the pill: {out:?}");
        assert_eq!(out.concat(), desc, "nothing lost, no space put in: {out:?}");
        let px = footer_px(&mut text, desc, pill_x);
        assert!(out.iter().all(|l| text.width(Face::Body, px, l) <= column), "{out:?}");
        // Latin words and kana keep the space they had where lines meet ("RomM サーバー", 26.11.2026).
        let mixed = "ご自身の RomM サーバーにあるゲームを棚に表示します。各ゲームは初回起動時にダウンロードされます。";
        let column = text.width(Face::Body, SMALL, mixed) / 3;
        let out = footer_lines(&mut text, mixed, 1280, column + 24 + PAD + BTN_PAD, 6);
        assert_eq!(out.concat().replace(' ', ""), mixed.replace(' ', ""), "nothing lost: {out:?}");
        assert!(!out.iter().any(|l| l.contains("RomMサ")), "no space lost: {out:?}");
    }

    #[test]
    fn a_footer_word_wider_than_the_column_beside_the_pill_stays_whole() {
        let mut text = Text::new();
        text.set_translate(false);
        let desc = "Guarda el juego y suspende el Pocket. Pulsa de nuevo el botón de encendido para despertarlo.";
        let wide = text.width(Face::Body, SMALL, "despertarlo.");
        for column in [wide - 40, wide - 1] {
            let out = footer_lines(&mut text, desc, 1024, column + 24 + PAD + BTN_PAD, 4);
            let words: Vec<&str> = out.iter().flat_map(|l| l.split_whitespace()).collect();
            assert_eq!(words, desc.split_whitespace().collect::<Vec<_>>(), "column {column}: every word whole, in order: {out:?}");
            // Painted a step smaller (`footer_px`), the lines beside the pill fit its column.
            let px = footer_px(&mut text, desc, column + 24 + PAD + BTN_PAD);
            assert!(px < SMALL, "column {column}: the explanation a step smaller");
            for (i, line) in out.iter().enumerate().rev().take(2) {
                assert!(text.width(Face::Body, px, line) <= column, "column {column}: line {i} beside the pill is too wide: {out:?}");
            }
        }
    }

    /// The hint bar is one height on a panel in Normal whatever the style: Departure Mono's half step on 640x480 and
    /// 720x720 paints its letters larger inside the same bar (`type_scale::without_half_step`).
    #[test]
    fn the_normal_hint_bar_is_one_height_in_every_style_on_the_2_to_1_panels() {
        use crate::font_style::{for_this_thread, FontStyle, RetroLetters};
        for (canvas, screen) in [((1280, 960), (640, 480)), ((1440, 1440), (720, 720))] {
            crate::scaled_layout::set_step(canvas, screen);
            type_scale::set(type_scale::TextSize::Normal);
            let heights: Vec<(i32, i32)> = [(FontStyle::Barlow, RetroLetters::Departure), (FontStyle::Retro, RetroLetters::Departure), (FontStyle::Retro, RetroLetters::Pixelify)]
                .map(|(style, letters)| {
                    let _s = for_this_thread(style, letters);
                    (hint_h(canvas.1 as i32), hint_key(canvas.1 as i32))
                })
                .to_vec();
            assert!(heights.windows(2).all(|w| w[0] == w[1]), "{screen:?}: {heights:?}");
            let _d = for_this_thread(FontStyle::Retro, RetroLetters::Departure);
            assert!(type_scale::px(SMALL) > type_scale::without_half_step(|| type_scale::px(SMALL)), "{screen:?}: the letters take the half step");
        }
        crate::scaled_layout::set_step((1240, 1080), (1240, 1080));
    }

    /// Empty Home and First-Time Setup hint bars must strictly grow their rendered label ink height in Large text
    /// across Barlow, Retro Departure Mono, and Retro Pixelify on every resolution from 640x480 to 2560x1600,
    /// without shrinking below SMALL or overflowing the screen width.
    #[test]
    fn large_hint_bar_grows_rendered_glyphs_on_empty_home_and_setup_across_screens_and_fonts() {
        use crate::font_style::{for_this_thread, FontStyle, RetroLetters};
        use crate::type_scale::TextSize;

        let bars: &[(&str, &[(&str, &str)])] = &[
            ("starter-home", &[("A", "Get the starter pack"), ("X", "Add games"), ("B", "Look around"), ("START", "Settings")]),
            ("starter-home-offline", &[("A", "Connect to Wi-Fi"), ("X", "Add games"), ("B", "Look around"), ("START", "Settings")]),
            ("setup-wifi", &[("A", "Connect"), ("B", "Back"), ("X", "Scan again"), ("START", "Skip the rest")]),
            ("setup-welcome", &[("< >", "Change"), ("A", "Next"), ("B", "Back"), ("START", "Skip")]),
            ("setup-games", &[("A", "All systems"), ("X", "Turn on file sharing"), ("Y", "From your phone"), ("B", "Back")]),
        ];
        let panels = [(640, 480), (720, 720), (960, 720), (1024, 768), (1280, 720), (1920, 1080), (2560, 1600)];
        let styles = [
            ("barlow", FontStyle::Barlow, RetroLetters::Departure),
            ("retro-departure", FontStyle::Retro, RetroLetters::Departure),
            ("retro-pixelify", FontStyle::Retro, RetroLetters::Pixelify),
        ];

        let mut text = Text::builtin().following_font();
        text.set_translate(false);
        let was_size = type_scale::get();
        let was_step = crate::scaled_layout::step();

        let render_label_ink_h = |text: &mut Text, panel: (u32, u32), size: TextSize, hints: &[(&str, &str)]| -> (i32, u32, u32) {
            type_scale::set(size);
            let logical = crate::scaled_layout::logical_size(panel);
            crate::scaled_layout::set_step(logical, panel);
            let n = crate::scaled_layout::native_divisor(panel).unwrap_or(1);
            let canvas = (logical.0 / n, logical.1 / n);
            let mut pixels = vec![pal().void; (canvas.0 * canvas.1) as usize];
            let mut c = Canvas::screen(&mut pixels, canvas, n);
            let (pill_w, px, _gap, shown) = pill_layout(text, (c.w, c.h), hints);
            assert!(pill_w <= c.w - 2 * PAD, "pill {pill_w} overflows {} on {panel:?}", c.w - 2 * PAD);
            assert!(!shown.is_empty(), "bar must show at least one hint on {panel:?}");
            let scaled_px = {
                let _one = type_scale::panel(1.0);
                type_scale::px(px)
            };
            let (left, _) = paint_bar(&mut c, text, hints, None);
            assert!(left >= PAD, "pill left {left} < PAD {PAD} on {panel:?}");
            let top = hint_bar_top(c.h);
            let bot = top + hint_h(c.h);
            // Label ink is painted in `pal().soft` inside the pill band; measure its vertical span in design px.
            let target = pal().soft;
            let (mut min_y, mut max_y) = (i32::MAX, i32::MIN);
            for y in top.max(0)..bot.min(c.h) {
                for x in left.max(0)..(c.w - PAD).min(c.w) {
                    if c.get(x, y) == target {
                        min_y = min_y.min(y);
                        max_y = max_y.max(y);
                    }
                }
            }
            assert!(max_y >= min_y, "no label ink painted for {hints:?} on {panel:?}");
            (max_y - min_y + 1, px, scaled_px)
        };

        let mut faults = Vec::new();
        for (style_name, style, letters) in styles {
            let _style = for_this_thread(style, letters);
            for panel in panels {
                for &(bar_name, hints) in bars {
                    let (norm_h, norm_px, norm_scaled) = render_label_ink_h(&mut text, panel, TextSize::Normal, hints);
                    let (large_h, large_px, large_scaled) = render_label_ink_h(&mut text, panel, TextSize::Large, hints);
                    if large_px < SMALL {
                        faults.push(format!("{style_name} {panel:?} {bar_name}: Large shrank design px to {large_px} (< {SMALL})"));
                    }
                    if large_scaled <= norm_scaled {
                        faults.push(format!("{style_name} {panel:?} {bar_name}: Large scaled px {large_scaled} did not grow over Normal {norm_scaled} (design {norm_px}->{large_px})"));
                    }
                    if large_h <= norm_h {
                        faults.push(format!("{style_name} {panel:?} {bar_name}: Large ink height {large_h} did not strictly grow over Normal {norm_h} (px {norm_px}->{large_px}, scaled {norm_scaled}->{large_scaled})"));
                    }
                }
            }
        }
        type_scale::set(was_size);
        crate::scaled_layout::set_step((was_step, was_step), (1, 1));
        assert!(faults.is_empty(), "{} hint-bar Large scaling faults:\n{}", faults.len(), faults.join("\n"));
    }
}

/// A QR code of `data` for a phone to scan from across the room, at most `size` pixels square at (`x`, `y`): the standard
/// white margin of four modules round it, every module the same whole number of the screen's pixels and every edge on
/// the screen's pixels (`scaled_layout::grid`: a 960x720 panel shows four canvas pixels as three, so modules and margin
/// come in fours there). Centred in `size` across. Returns the white square painted (x, y, w, h), None when `data` makes
/// no code.
pub fn qr_sharp(c: &mut Canvas, x: i32, y: i32, size: i32, data: &str) -> Option<[i32; 4]> {
    use qrcode::{Color, EcLevel, QrCode};
    const QUIET: i32 = 4;
    let code = QrCode::with_error_correction_level(data, EcLevel::M).ok()?;
    let g = crate::scaled_layout::grid() as i32;
    let modules = code.width() as i32;
    let up = |v: i32| (v + g - 1).div_euclid(g) * g;
    // The room left once the corner is moved onto the grid.
    let cell = ((size - (g - 1)) / (modules + 2 * QUIET)).max(1);
    let cell = if cell >= g { cell - cell % g } else { cell };
    let total = cell * (modules + 2 * QUIET);
    let (x, y) = (up(x + (size - total) / 2), up(y));
    c.round_rect(x, y, total, total, cell.min(12), 0xffffff);
    for (i, color) in code.to_colors().into_iter().enumerate() {
        if color == Color::Dark {
            let (mx, my) = (i as i32 % modules, i as i32 / modules);
            c.rect(x + (QUIET + mx) * cell, y + (QUIET + my) * cell, cell, cell, 0x000000);
        }
    }
    Some([x, y, total, total])
}

/// A QR code of `data`, `size` pixels square including a white margin of `quiet` modules (4 is the standard's; the
/// pairing codes use 2), dark modules in black, centred in `size` across, at `y`. `even`: each module an even number of
/// pixels, so that a 640×480 panel (the logical canvas halved) keeps them sharp.
pub fn qr(c: &mut Canvas, x: i32, y: i32, size: i32, data: &str, quiet: i32, even: bool) {
    use qrcode::{Color, EcLevel, QrCode};
    let Ok(code) = QrCode::with_error_correction_level(data, EcLevel::M) else {
        return;
    };
    let modules = code.width() as i32;
    let mut cell = (size / (modules + 2 * quiet)).max(1);
    if even && cell >= 4 {
        cell &= !1;
    }
    let total = cell * (modules + 2 * quiet);
    let (x, y) = (x + (size - total) / 2, y);
    c.round_rect(x, y, total, total, 12, 0xffffff);
    for (i, color) in code.to_colors().into_iter().enumerate() {
        if color == Color::Dark {
            let (mx, my) = (i as i32 % modules, i as i32 / modules);
            c.rect(x + (quiet + mx) * cell, y + (quiet + my) * cell, cell, cell, 0x000000);
        }
    }
}
