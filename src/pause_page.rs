//! The pause menu's pages as they are painted: the main page (the game's name, the rows at the left, the save's picture
//! at the right) and the Options family of pages (Options, Picture with its live preview, Emulator, Controls, Cheats,
//! Speed, rumble, fan, …: a heading, rows with their values, the explanation at the bottom left, the hints).
//!
//! One painter for both menus: Linux's (`main.rs` `paint_menu_page`, `paint_options`) and the one in Android's player
//! (`android/player/src/player.rs`, a game from the Handheld view). Each side gathers what a page shows from its own state
//! (Linux's from pocket-core over its FIFO, the player's from the core it runs itself) into the views here; every pixel
//! of the page comes from this file. Until 17.11.2026 Android painted a copy of its own (`pause_list`), and it drifted
//! in every part a player sees (the Retroid Pocket Mini V2 hand test: "the menus are still a bit different from Linux,
//! no preview on Picture").

use crate::gfx::Canvas;
use crate::image::Image;
use crate::kit::{self, BTN_PAD, FONT, PAD, PILL, SMALL};
use crate::palette::pal;
use crate::preview;
use crate::retro;
use crate::status_corner::Corner;
use crate::text::{Face, Text};
use crate::touch::{Area, HitMap};
use crate::type_scale;

/// The dark rim round the selected row's paper pill in the light appearance (`paint_main`), in pixels.
const SELECT_RIM: i32 = 3;
/// Retro's pause menu: how far a row's name and value end before its window's right edge (the selection bar ends
/// three frame pixels in, the text three more), and the gap between the rows' window and the preview window.
pub const RETRO_ROW_END: i32 = 6 * retro::U;
pub const RETRO_GAP: i32 = 6 * retro::U;

/// The most lines an options page's explanation takes (the list scrolls above them).
const MOST_DESC_LINES: usize = 8;

/// The hints of a row whose value Left/Right change.
pub const VALUE_HINTS: &[(&str, &str)] = &[("B", "Back"), ("< >", "Change")];

/// The width of Retro's rows' window on a canvas `w` wide when its rows need `need`: at least half the screen less
/// 80 (as before), at most what leaves the preview window beside it a third of the screen ("Guardar y salir" whole in
/// Large text on 1024x768); whole frame pixels.
pub fn retro_list_w(w: i32, need: i32) -> i32 {
    let (least, most) = (w / 2 - PAD - 80, w - PAD - (w / 3 + 32) - RETRO_GAP - PAD);
    let u = retro::U;
    (need.clamp(least, most.max(least)) + u - 1) / u * u
}

/// The main page is arranged for the 720x720 square (`type_scale::square_panel`: the RG Rotate, the RG CubeXX). The
/// landscape arrangement (the rows at the left, a window half the screen wide in the middle of the height) left the
/// square's lower third empty and the paused game small (a hand test on the RG Rotate, 01.12.2026: the room was badly
/// used). The picture is the whole screen, square there: the rows stay at the top left, the window beside them is a
/// square, its top on the first row's, the line under it. The split between
/// them is `square_split`'s. Every other canvas keeps the landscape arrangement.
pub fn square_main(w: i32, h: i32) -> bool {
    type_scale::square_panel(w, h)
}

/// The square's window from the room it has: `room_w` across, `room_h` down, the frame `r` round it; the inside keeps the
/// screen's shape (`w` x `h`) and is as large as both allow. Returns the inside's width and height.
fn square_inside(room_w: i32, room_h: i32, r: i32, w: i32, h: i32) -> (i32, i32) {
    let iw = (room_w - 2 * r).min((room_h - 2 * r) * w / h.max(1)).max(1);
    (iw, (iw * h / w.max(1)).max(1))
}

/// The room under the main page's window for its slots and the line under it (two lines), before the hints.
fn note_tail() -> i32 {
    48 + 34 + type_scale::line(SMALL, 8) + type_scale::px(SMALL) as i32 / 3 + 12
}

/// A core's aspect ratio (libretro's `geometry.aspect_ratio`) as a shape for `MainPage::shape`; None when it says none.
pub fn aspect_shape(aspect: f32) -> Option<(u32, u32)> {
    (aspect.is_finite() && (0.2..=5.0).contains(&aspect)).then(|| ((aspect * 1000.0).round() as u32, 1000))
}

/// How far a picture's shape may differ from the square's window (the game's shape) and still fill it: a save's
/// picture in the core's own pixels (a SNES game's 8:7 shown at 4:3) fills it, a DS game saved in another screen layout
/// keeps its own shape.
const SQUARE_RESHAPE: f32 = 0.2;
/// The square's picture inside its frame: 53 % of the screen's width (`square_split`).
const SQUARE_PICTURE: i32 = 53;
/// The rows' type on the square, in hundredths of the design's size: at most the 1280x720 pause menu's for the same
/// lines of screen (its 46 px of 720 lines; the square's 1440 lines are 720 of the panel: twice the design), at least
/// `SQUARE_LEAST_TYPE` (the room's 1.3 was too small on the 0.8.2 video).
const SQUARE_MOST_TYPE: i32 = 200;
const SQUARE_LEAST_TYPE: i32 = 165;
/// The least the square's picture gives up for the rows' type (`square_split`): 40 % of the width. Past that the type
/// steps down again, to the room's 1.3 at the least (a name still wider is fitted, as before).
const SQUARE_LEAST_PICTURE: i32 = 40;

/// The split of the square (`square_main`) between the rows and the window (on the 0.8.2 video:
/// the picture huge beside rows in three tenths of the screen, their type almost too small; layout B of five): the
/// window's picture `SQUARE_PICTURE` of the width, the rows the largest type from `SQUARE_MOST_TYPE` down that leaves
/// every name whole beside it. Where even `SQUARE_LEAST_TYPE` is too wide (German, Spanish), the window gives up width,
/// down to `SQUARE_LEAST_PICTURE`, before the type steps down further. Their values don't count (a long one is fitted, as beside every window): Disc's "2 of 3" or a stop of
/// Load would move the window. `lead`: from the rows' left edge to a name (Retro: the icon at twice its size, as every
/// row on the square is taller than 80), `tail`: from a name's end to the column's right edge. Returns the rows' type
/// factor (for `type_scale::panel`) and their width.
fn square_split(text: &mut Text, rows: &[MainRow], w: i32, lead: i32, tail: i32, gap: i32, r: i32) -> (f32, i32) {
    let names = |text: &mut Text, k: i32| {
        let _type = type_scale::panel(k as f32 / 100.0);
        let mut need = 0;
        for row in rows {
            let angle_w = if row.opens { SMALL as i32 / 2 + text.width(Face::Body, FONT, ">") } else { 0 };
            need = need.max(text.width(Face::Body, FONT, &row.label) + angle_w);
        }
        lead + need + tail
    };
    let room = |picture: i32| w - 2 * PAD - gap - (w * picture / 100 + 2 * r);
    let mut k = SQUARE_MOST_TYPE;
    while k > SQUARE_LEAST_TYPE && names(text, k) > room(SQUARE_PICTURE) {
        k -= 5;
    }
    if names(text, k) <= room(SQUARE_PICTURE) {
        return (k as f32 / 100.0, room(SQUARE_PICTURE));
    }
    let least = (type_scale::SQUARE_PAGE * 100.0).round() as i32;
    while k > least && names(text, k) > room(SQUARE_LEAST_PICTURE) {
        k -= 5;
    }
    (k as f32 / 100.0, names(text, k).clamp(room(SQUARE_PICTURE), room(SQUARE_LEAST_PICTURE)))
}

/// First index of a scrolled window of `visible` rows that keeps `sel` inside it.
pub fn window_start(sel: usize, visible: usize, len: usize) -> usize {
    if len <= visible {
        0
    } else {
        sel.saturating_sub(visible / 2).min(len - visible)
    }
}

/// The status corner (time, Wi-Fi while connected, battery) in a pill at the top right of a page; returns the pill's
/// left edge.
pub fn status_pill(c: &mut Canvas, text: &mut Text, corner: &Corner) -> i32 {
    let pill = header_pill(c.w, c.h);
    // For tests/brick_proportions.rs: the header's band, from the top edge to where the rows may start.
    crate::shares::mark("header", 0, 0, c.w, kit::header_bottom(c.h));
    pill.paint(c, text, corner, pal().pill, pal().soft)
}

fn header_pill(w: i32, h: i32) -> crate::status_corner::Pill {
    crate::status_corner::Pill { right: w - PAD, top: kit::header_top(h), h: kit::header_pill(h), px: SMALL, pad: BTN_PAD }
}

/// Where `status_pill` puts the pill's left edge on a canvas `w` x `h`, without painting it (`w - PAD` when nothing is
/// shown): a line beside the title stops short of it at any page factor and text size.
pub fn status_pill_left(w: i32, h: i32, text: &mut Text, corner: &Corner) -> i32 {
    let pill = header_pill(w, h);
    pill.layout(corner, |s| text.width(Face::Body, SMALL, s)).map_or(pill.right, |(_, left)| left)
}

/// The line under the main page's title while the game's saves fail: a small dot in the alert colour, then the words,
/// wrapped below the title. Returns where the rows may start.
pub fn trouble_line(c: &mut Canvas, text: &mut Text, line: &str) -> i32 {
    let (x, max) = (PAD + BTN_PAD, c.w - 2 * (PAD + BTN_PAD) - 28);
    let lines = text.wrap_prose(Face::Body, SMALL, line, max);
    // At the size painted (Settings → Text size, `type_scale`).
    let px = type_scale::px(SMALL) as i32;
    let line_h = px * 4 / 3;
    // Close under the title (it has no pill since 0.2), so the rows keep nearly their normal pitch below; Korean letters
    // stand taller than Latin ones and go down by the difference (`Text::cjk_rise`).
    let rise = lines.first().map_or(0, |l| text.cjk_rise(Face::Body, SMALL, l));
    let first = kit::header_bottom(c.h) + px * 2 / 3 + rise;
    c.disc(x + 8, first - px * 3 / 10, 8, crate::palette::ALERT);
    for (i, l) in lines.iter().enumerate() {
        text.draw(c, Face::Body, SMALL, x + 28, first + i as i32 * line_h, pal().pick(0xffffff, pal().text), l);
    }
    first + (lines.len() as i32 - 1) * line_h + px / 3
}

/// A line beside the pause menu's rows, right-aligned at the middle of the screen; a long one (German, a long
/// emulator line) is wrapped into the right half instead of running into the rows.
pub fn menu_note(c: &mut Canvas, text: &mut Text, note: &str, room: i32) {
    let lines = text.wrap_prose(Face::Body, SMALL, note, room);
    let line_h = type_scale::line(SMALL, SMALL as i32 / 3);
    let top = c.h / 2 - (lines.len() as i32 - 1) * line_h / 2;
    for (i, line) in lines.iter().enumerate() {
        text.draw_right(c, Face::Body, SMALL, c.w - PAD - BTN_PAD, top + i as i32 * line_h, page_note(), line);
    }
}

/// The line under the square's window (`finish_main`), in the interface's language, and its size. The lead, 02.12.2026:
/// "played 42 / min today" tore a number from its unit under the narrower window. Whole on one line where it fits.
/// The paused game's line (`paused_here`) stays on one line: its part after " · " ("Played 42 min today": the menu
/// says it is paused; every language keeps the " · "), then a size or two smaller (Retro's pixel letters step down by
/// whole pixels, about a third at a time, so that comes last). Every other line (a save's name and age, Quit's words)
/// keeps all its words and its size, on up to three lines ("La vez anterior" went missing, and a German save's
/// date lost its time on two): the square's window is at most 53 % wide, so its foot stands far above the hints.
/// Never broken between a number and the word after it (`glue_numbers`).
fn note_lines(text: &mut Text, note: &str, room: i32) -> (u32, Vec<String>) {
    let shown = text.translated(note).to_string();
    let fits = |text: &mut Text, px: u32, s: &str| as_is(text, |t| t.width(Face::Body, px, s)) <= room;
    if fits(text, SMALL, &shown) {
        return (SMALL, vec![shown]);
    }
    if !note.starts_with("Paused here · ") {
        return (SMALL, as_is(text, |t| t.wrap_prose_at_most(Face::Body, SMALL, &glue_numbers(&shown), room, 3)));
    }
    let short = shown.split_once(" · ").map_or_else(|| shown.clone(), |(_, rest)| capitalised(rest));
    for px in [SMALL, SMALL * 11 / 12, SMALL * 5 / 6] {
        if fits(text, px, &short) {
            return (px, vec![short]);
        }
    }
    let px = SMALL * 5 / 6;
    (px, as_is(text, |t| t.wrap_prose_at_most(Face::Body, px, &glue_numbers(&short), room, 2)))
}

/// `s` with its first letter a capital ("played 42 min today" standing alone).
fn capitalised(s: &str) -> String {
    let mut chars = s.chars();
    chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
}

/// `f` with `text` painting strings as they are (already in the interface's language).
fn as_is<R>(text: &mut Text, f: impl FnOnce(&mut Text) -> R) -> R {
    let translating = text.translating();
    text.set_translate(false);
    let result = f(text);
    text.set_translate(translating);
    result
}

/// `s` with a no-break space after every number a word follows ("42 min", "1 h"): a line never ends between them.
fn glue_numbers(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev = ' ';
    for ch in s.chars() {
        out.push(if ch == ' ' && prev.is_ascii_digit() { '\u{a0}' } else { ch });
        prev = ch;
    }
    out
}

/// `msg` in the page's quiet colour, wrapped and centred in the box (x, y, w, h): the square's window place without a
/// window (`square_main`).
fn centred_lines(c: &mut Canvas, text: &mut Text, (x, y, w, h): (i32, i32, i32, i32), msg: &str, px: u32) {
    let lines = text.wrap_prose(Face::Body, px, msg, w - 2 * BTN_PAD);
    let line_h = type_scale::line(px, px as i32 / 3);
    let first = y + h / 2 + type_scale::mid(px) - (lines.len() as i32 - 1) * line_h / 2;
    for (i, line) in lines.iter().enumerate() {
        let lw = text.width(Face::Body, px, line);
        text.draw(c, Face::Body, px, x + (w - lw) / 2, first + i as i32 * line_h, page_note(), line);
    }
}

/// `msg` in the middle of the box (x, y, w, h).
/// A size or two smaller where it is wider than the box ("Desde el principio" ran over Retro's frame at Large text).
fn centered(c: &mut Canvas, text: &mut Text, (x, y, w, h): (i32, i32, i32, i32), msg: &str, color: u32) {
    let (px, msg) = text.fit_sizes(Face::Body, &[FONT, FONT * 5 / 6, FONT * 2 / 3, SMALL * 5 / 6], msg, w - 32);
    let tw = text.width(Face::Body, px, &msg);
    text.draw(c, Face::Body, px, x + (w - tw) / 2, y + h / 2 + type_scale::mid(px), color, &msg);
}

/// The quiet lines on the page itself (under the window, beside the rows, Quit's words): Linux's light grey on its
/// always dark menu; in Android's light appearance (its player follows the app's) the page's secondary text, as the
/// grey all but vanished on the paper (27.11.2026).
fn page_note() -> u32 {
    pal().pick(0xcccccc, pal().dust)
}

/// The words in the window without a picture ("From the start", "Empty"): the window is black in both appearances, so
/// they are the dark appearance's text always; the light one's dark text was all but invisible on it (27.11.2026).
fn on_window() -> u32 {
    crate::palette::scoped(0, || pal().text)
}

// ---- The main page ----

/// Continue, Options and Save & quit show the paused game in the window at the right, as Save and Load show their
/// save there: the right two thirds of the page stood empty (dark) on them (choice A).
/// The window stands where Save's does, so nothing moves between the rows. Only where there is a picture of the game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Continue,
    Swap,
    Options,
    Quit,
    /// Save, Load, Earlier: their own window. Disc, Zoom, Pixel Path, Players, Achievements: their line beside the rows.
    Other,
}

/// Whether the row shows the paused game in the window (`RowKind`), not while quitting, with a picture of the game.
pub fn shows_game(row: RowKind, quitting: bool, picture: bool) -> bool {
    picture && !quitting && row != RowKind::Other
}

/// The line under the paused game: how long it was played today ("Paused here · played 42 min today"), or, where the
/// day's earlier games are not known (Android's player, Play history off), this time ("… played 12 min so far").
pub fn paused_here(today: Option<u64>, session: u64) -> String {
    match today {
        Some(t) => format!("Paused here · played {} today", crate::play_time::duration(t)),
        None => format!("Paused here · played {} so far", crate::play_time::duration(session)),
    }
}


/// A row of the main page as it is painted.
#[derive(Clone, Debug, PartialEq)]
pub struct MainRow {
    /// Its words as shown ("Save & quit").
    pub label: String,
    /// Its picture in the Retro style.
    pub icon: retro::Icon,
    /// Grey when off (Load with nothing to load, Earlier with nothing yet).
    pub enabled: bool,
    /// Opens a page of its own: ends in the drawn angle, A says Open.
    pub opens: bool,
    /// Its value at rest ("3", "Auto", "1 of 3", "12 min ago").
    pub chip: Option<String>,
    /// The widest value it can show (Load: the longest of its stops), for Retro's window width; None: no value.
    pub widest: Option<String>,
    /// Selected and Left/Right step its value: "‹ 3 ›".
    pub arrows: bool,
}

/// The window at the right while Save, Load or Earlier is selected.
pub struct Window<'a> {
    pub picture: Option<&'a Image>,
    /// What the window says without a picture: "No picture", "None yet", "From the start", "Empty".
    pub empty: &'a str,
    /// The line under it.
    pub note: String,
    /// The slots stand under the picture (`MainOut::slots` says where).
    pub slots: bool,
    /// How much height the slots take for a window this wide (the slim row's 28, the medium its own).
    pub strip_h: &'a dyn Fn(i32) -> i32,
    /// The part of `picture` that is the game (x, y, w, h): pocket-core's rectangle in its picture of the whole screen
    /// (`preview::Shot::game`), so the square's window shows the game without the screen's black bars. None: all of it.
    pub crop: Option<crate::preview::GameRect>,
}

/// The main page.
pub struct MainPage<'a> {
    pub title: &'a str,
    /// The battery in this game at the right of the title ("About 3 h 20 min left in this game").
    pub battery: Option<&'a str>,
    /// Saves that don't reach the card: the line under the title.
    pub trouble: Option<&'a str>,
    pub rows: &'a [MainRow],
    pub sel: usize,
    /// The selected row shows the window at the right (Save, Load, Earlier, not while quitting).
    pub window: Option<Window<'a>>,
    /// Quitting: what the page says instead of a note ("Saving and quitting…").
    pub quitting: Option<&'a str>,
    /// The line beside the rows for a row without the window.
    pub note: Option<String>,
    pub hints: &'a [(&'a str, &'a str)],
    /// The game's shape (width, height) from the core's geometry, the same on every row: on the square
    /// (`square_main`) the window takes it, with a picture or without (an empty slot keeps it, the window never
    /// changes size between rows). None (a game whose shape isn't known): the screen's.
    pub shape: Option<(u32, u32)>,
}

/// Where the slots go under the window: the slim row centred on `row`, the medium (`strip`: x, y, width).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SlotsAt {
    pub row: (i32, i32),
    pub strip: (i32, i32, i32),
}

/// Where the main page put things: each row, the window's picture (for Save's picture to fly out of), the slots; and
/// what `finish_main` paints after the slots (the line under the window).
#[derive(Default)]
pub struct MainOut {
    pub rows: Vec<Area>,
    pub picture: Option<(i32, i32, i32, i32)>,
    pub slots: Option<SlotsAt>,
    /// The window's black inside (x, y, w, h), where the picture or its words go.
    pub window: Option<(i32, i32, i32, i32)>,
    /// The line under the window: its left edge, width and first baseline, and how wide it may wrap.
    note_at: Option<(i32, i32, i32, i32)>,
    list_w: i32,
    /// The square's window place, frame included (`square_main`), with a window or without.
    square_at: Option<(i32, i32, i32, i32)>,
}

/// The main page over a canvas the caller has darkened (the paused game behind it), up to the window's picture. Then
/// the caller paints the slots under it (`MainOut::slots`), as Linux always did, and `finish_main` the rest: the line
/// under the window, Quit's words, the line beside the rows, the hints (Quit's spinner is the caller's).
pub fn paint_main(c: &mut Canvas, text: &mut Text, v: &MainPage) -> MainOut {
    let mut out = MainOut::default();
    let title = v.title;
    let sel = v.sel;
    let beside = v.window.is_some();
    // The game's name across the top as the page's plain title, as on Options (`sheet_header`): no paper under it,
    // so only the selected row looks selected (taste pass 0.2: a paper band read as a second selection). The menu
    // is dark in both appearances.
    // The title's band: `PAD` over it and `PILL` high, in 960's share of a shorter screen (`kit::chrome`).
    let (pad, pill) = (PAD, PILL);
    let (band_top, band) = (kit::header_top(c.h), kit::chrome(PILL, c.h));
    let title_w = c.w - 2 * pad;
    // Retro (`retro`): the title in a window across the top, the rows in a window at the left with an icon each.
    let retro = retro::on();

    // The battery in this game at the right ("About 3 h 20 min left in this game", `battery_games`); the title gets
    // the rest.
    let mut room = title_w - 2 * BTN_PAD;
    if let Some(line) = v.battery {
        if retro {
            // Retro's wide letters cut the game's name to "Donkey Kong Co…" beside the battery (Retro clip,
            // 06.11.2026): the name keeps what it needs up to three fifths, the battery line takes two lines beside it.
            let title_need = text.width(Face::Title, 50, title);
            let beside = (room - title_need - 40).clamp(room * 2 / 5, room * 3 / 5);
            let lines = text.wrap_prose_at_most(Face::Body, SMALL, line, beside, 2);
            let line_h = type_scale::line(SMALL, 4);
            let mid = band_top + band / 2 + type_scale::mid(SMALL) - (lines.len() as i32 - 1) * line_h / 2;
            let mut widest = 0;
            for (k, l) in lines.iter().enumerate() {
                widest = widest.max(text.width(Face::Body, SMALL, l));
                text.draw_right(c, Face::Body, SMALL, pad + title_w - BTN_PAD, mid + k as i32 * line_h, pal().dust, l);
            }
            room -= widest + 40;
        } else {
            let line = text.fit(Face::Body, SMALL, line, room * 3 / 5);
            room -= text.width(Face::Body, SMALL, &line) + 40;
            text.draw_right(c, Face::Body, SMALL, pad + title_w - BTN_PAD, band_top + band / 2 + type_scale::mid(SMALL), pal().dust, &line);
        }
    }
    // Title 50, as every page's. A game's name is its own: never translated.
    text.literal(|text| {
        let fitted = text.fit(Face::Title, 50, title, room);
        text.draw(c, Face::Title, 50, pad + BTN_PAD, band_top + band / 2 + type_scale::mid(50), pal().chalk, &fitted);
    });
    // Saves that don't reach the card: said under the title on every row (`app_save_trouble`); the rows start below.
    let below_title = match v.trouble {
        Some(line) => trouble_line(c, text, line),
        None => band_top + band,
    };
    crate::shares::mark("header", 0, 0, c.w, band_top + band);

    // Items from 24 px under the title, on the sheet's grid as every Settings and Options list (no longer centred
    // on the screen with a gap of its own); the selected one sits in a paper pill as wide as its text. A long menu
    // (Players, Achievements and Pixel Path all there) closes up so it stays between the title and the hints.
    // Retro: its window's frame (four frame pixels above and below the rows) and a gap stay clear of the hints too;
    // six rows in Spanish Large ran into the hint bar on 1024x768.
    let frame_room = if retro { 6 * retro::U } else { 0 };
    let square = square_main(c.w, c.h);
    // The window's frame.
    let r = if retro { 16 } else { 12 };
    let u = retro::U;
    // The square: the rows' type and width (`square_split`); their rows as much taller as their type is larger than
    // the room's, and half of what the text size adds (`type_scale::row`). The rows are painted at that size.
    let (rows_k, square_w) = if square {
        let lead = if retro { 10 * u + retro::ICON * 2 + 4 * u } else { BTN_PAD };
        square_split(text, v.rows, c.w, lead, if retro { RETRO_ROW_END } else { BTN_PAD }, if retro { RETRO_GAP } else { 40 }, r)
    } else {
        (type_scale::panel_factor(), 0)
    };
    // The room under the square's window for its line, at the page's type (the rows' larger type is for the rows): three
    // lines there (a save's name and age keeps its words on up to three, `finish_main`; review: a narrow DS window's ran
    // into the hints with two).
    let tail = note_tail() + if square { type_scale::line(SMALL, 8) } else { 0 };
    let rows_type = square.then(|| type_scale::panel(rows_k));
    let pill = if square { (PILL as f32 * rows_k / type_scale::SQUARE_PAGE).round() as i32 + type_scale::row(PILL, FONT) - (PILL as f32 * rows_k).round() as i32 } else { pill };
    let step = pill.min((c.h - band_top - band - below_title - 24 - frame_room) / v.rows.len().max(1) as i32);
    let top = below_title + 24;
    let gap = if retro { RETRO_GAP } else { 40 };
    // Retro: the rows' window and the room its icons take before each name. The window is as wide as its longest
    // name with its value at rest needs (Load: the longest of its stops, so it doesn't jump while stepping), at
    // least half the screen less 80 and at most what leaves the preview window a third of the screen
    // (`retro_list_w`); "Sichern & Ende" in Large ran into its frame on 640x480, "Load Where I quit" under the preview.
    // The icon two frame pixels after the bar's cursor, the name four after the icon.
    let icon_k = (2 * step.min(80) / 80).max(1);
    let icon_x = pad + 10 * u;
    let text_x = if retro { icon_x + retro::ICON * icon_k + 4 * u } else { pad + BTN_PAD };
    // The widest row: its name, its value at rest (`chips`: the longest it can show) and its angle.
    let mut widest = |chips: bool| {
        let mut need = 0;
        for row in v.rows {
            let chip_w = row.widest.as_ref().filter(|_| chips).map_or(0, |t| SMALL as i32 / 2 + text.width(Face::Body, FONT, t));
            let angle_w = if row.opens { SMALL as i32 / 2 + text.width(Face::Body, FONT, ">") } else { 0 };
            need = need.max(text.width(Face::Body, FONT, &row.label) + chip_w + angle_w);
        }
        need
    };
    let list_w = match (retro, square) {
        // The square: the rows take what `square_split` leaves them, the window the rest.
        (_, true) => {
            if retro { (square_w + u - 1) / u * u } else { square_w }
        }
        (true, false) => {
            let need = widest(true);
            retro_list_w(c.w, text_x + need + RETRO_ROW_END - pad)
        }
        (false, false) => 0,
    };
    // The square's window (`square_main`): beside the rows, its top on the first row's (Retro: on the rows' window's),
    // in the game's shape (`MainPage::shape`), as large as the room at their right and above the line allows. The rows
    // and the window are one block in the middle of the height between the title and the hints: at the top they left
    // the square's lower ~45 % empty, and a GBA game stood between black bars in a square window (layout
    // M1 of four, 02.12.2026). The block is as tall on every row (the shape is the game's, not the picture's), so
    // nothing moves while stepping. Its place holds the line beside the rows and Quit's words while no window shows.
    // Between 1:2 and 3:1 (a narrower window would leave the slots' row no room; a picture of another shape fits inside).
    let (shape_w, shape_h) = v.shape.filter(|&(w, h)| w > 0 && h > 0).map_or((c.w, c.h), |(w, h)| {
        let (w, h) = (w as i32, h as i32);
        (w.clamp(h / 2, h * 3), h)
    });
    let (square_at, top) = match square {
        true => {
            let left = pad + list_w + gap;
            let block_top = if retro { top - 4 * u } else { top };
            let hint_top = kit::hint_bar_top(c.h);
            let (iw, ih) = square_inside(c.w - pad - left, hint_top - block_top - tail, r, shape_w, shape_h);
            let rows_h = v.rows.len() as i32 * step + if retro { 8 * u } else { 0 };
            let block_h = rows_h.max(ih + 2 * r + tail);
            let dy = ((hint_top - 24 - block_top - block_h) / 2).max(0);
            // A window taller than the rows (a DS game's) has them in the middle of its height, and a window narrower
            // than its room stands in the middle of it (the short rows at the top beside a DS window left a void
            // under them, and a wide gap between them).
            let rows_dy = ((ih + 2 * r - rows_h) / 2).max(0);
            let x = left + (c.w - pad - left - iw - 2 * r) / 2;
            (Some((x, block_top + dy, iw, ih)), top + dy + rows_dy)
        }
        false => (None, top),
    };
    let list_top = top - 4 * retro::U;
    // For tests/square_pause.rs: the rows' column (as wide as the widest row needs where it is measured, else half).
    crate::shares::mark("pause-rows", pad, top, if list_w > 0 { list_w } else { c.w / 2 - pad }, v.rows.len() as i32 * step);
    if retro {
        retro::frame(c, pad, list_top, list_w, v.rows.len() as i32 * step + 8 * u, pal().pill);
        retro::frame_lines_are_no_text(c, pad, list_top, list_w, v.rows.len() as i32 * step + 8 * u);
    }
    for (i, row) in v.rows.iter().enumerate() {
        let label = row.label.as_str();
        let y = top + i as i32 * step;
        let baseline = y + step / 2 + type_scale::mid(FONT);
        // A row that opens a page ends in the drawn angle on every row: Retro's at the window's right edge, as a
        // Settings list's; the plain look's after the name, inside the selected pill.
        let angle_w = if row.opens { SMALL as i32 / 2 + text.width(Face::Body, FONT, ">") } else { 0 };
        let label_room = if retro {
            pad + list_w - RETRO_ROW_END - text_x - angle_w
        } else if square {
            list_w - 2 * BTN_PAD - angle_w
        } else if beside {
            c.w - pad - c.w / 2 - 2 * r - 16 - (pad + 2 * BTN_PAD) - angle_w
        } else {
            c.w / 2 - pad - (pad + 2 * BTN_PAD) - angle_w
        };
        let (label_px, label_text, label_w) = if text.width(Face::Body, FONT, label) <= label_room {
            (FONT, std::borrow::Cow::Borrowed(label), text.width(Face::Body, FONT, label))
        } else {
            let (px, fit) = text.fit_sizes(Face::Body, &[FONT, FONT * 5 / 6, FONT * 2 / 3, SMALL, SMALL * 5 / 6], label, label_room.max(0));
            let w = text.width(Face::Body, px, &fit);
            (px, std::borrow::Cow::Owned(fit), w)
        };
        let label_baseline = y + step / 2 + type_scale::mid(label_px);
        out.rows.push(Area::new(pad, y, if retro || square { list_w } else { c.w / 2 - pad }, step));
        // Save and Load show their state: the slot ("3" at rest, "‹ 3 ›" when selected), or on Load also "Auto" and
        // "Undo"; Disc the disc chosen ("1 of 3", "‹ 2 of 3 ›").
        let chip = row.chip.as_ref().map(|name| {
            let arrows = i == sel && row.arrows;
            // Not under the preview window at the right (half the screen): "Antes de cargar" in Spanish ran
            // beneath it on 1024x768. The window's caption says it in full.
            let room = if retro {
                // Retro: inside the rows' window, whatever is selected (it ran under the preview, Retro clip).
                pad + list_w - RETRO_ROW_END - (text_x + label_w + SMALL as i32 / 2)
            } else if square {
                // The square: inside the rows' width, whatever is selected (the window stands beside it).
                pad + list_w - BTN_PAD - (pad + BTN_PAD + label_w + SMALL as i32 / 2)
            } else if beside {
                c.w - pad - (c.w / 2 + 24) - 16 - (pad + BTN_PAD + label_w + SMALL as i32 / 2) - BTN_PAD
            } else {
                i32::MAX / 2
            };
            let marks_w = |text: &mut Text, px: u32| text.width(Face::Body, px, "‹ ") + text.width(Face::Body, px, " ›");
            if arrows {
                // Selected, it keeps its arrows, the row's only sign that Left/Right step through it, and its value
                // whole: smaller where the row is short of room, down to the page's small notes (on
                // the square and the Brick the arrows went and the value read "Earlier just n…", "Load Before l…"; the
                // line under the picture says it at the page's size). Measured in the same three pieces
                // `kit::row_value_in` paints; arrows give way only if even the pair itself won't fit inside `room`.
                const STEPPED: [u32; 6] = [FONT, FONT * 5 / 6, FONT * 2 / 3, SMALL * 5 / 6, SMALL * 2 / 3, SMALL * 3 / 5];
                match STEPPED.into_iter().find(|&px| marks_w(text, px) + text.width(Face::Body, px, name) <= room) {
                    Some(px) => (px, format!("‹ {name} ›"), marks_w(text, px) + text.width(Face::Body, px, name)),
                    None => {
                        let px = STEPPED[STEPPED.len() - 1];
                        let marks = marks_w(text, px);
                        if room > marks {
                            let fit = text.fit(Face::Body, px, name, room - marks);
                            let w = marks + text.width(Face::Body, px, &fit);
                            (px, format!("‹ {fit} ›"), w)
                        } else {
                            let fit = text.fit(Face::Body, px, name, room.max(0));
                            let w = text.width(Face::Body, px, &fit);
                            (px, fit, w)
                        }
                    }
                }
            } else if text.width(Face::Body, FONT, name) <= room {
                (FONT, name.clone(), text.width(Face::Body, FONT, name))
            } else {
                // At rest: the name a size or two smaller before it is ever cut short (0.8 check video on the Brick:
                // "Load From the…").
                let (px, fit) = text.fit_sizes(Face::Body, &[FONT, FONT * 5 / 6, FONT * 2 / 3, SMALL * 5 / 6], name, room.max(0));
                let w = text.width(Face::Body, px, &fit);
                (px, fit, w)
            }
        });
        let (chip_px, chip, chip_text_w) = chip.map_or((FONT, None, 0), |(px, t, w)| (px, Some(t), w));
        let chip_w = if chip.is_some() { SMALL as i32 / 2 + chip_text_w } else { 0 };
        // Barlow: Linux's white and grey on its always dark menu; Android's light appearance the page's own (27.11.2026).
        let fg = if i == sel { pal().ink } else if !row.enabled { if retro { pal().off } else { 0x7f7f7f } } else if retro { pal().text } else { pal().pick(0xffffff, pal().text) };
        if retro {
            if i == sel {
                retro::bar(c, pad + 3 * u, y + 2, list_w - 6 * u, step - 4);
            }
            let icon_y = y + (step - retro::ICON * icon_k) / 2;
            retro::icon(c, row.icon, icon_x, icon_y, icon_k);
            text.draw(c, Face::Body, label_px, text_x, label_baseline, fg, &label_text);
        } else if i == sel {
            let pill_w = label_w + chip_w + angle_w + 2 * BTN_PAD;
            crate::nav_probe::focus(c, (pad, y, pill_w, step));
            // Light: the white paper pill on the paper page all but vanished (Android, 27.11.2026); a dark rim holds it.
            if pal().is_light() {
                c.round_rect(pad - SELECT_RIM, y - SELECT_RIM, pill_w + 2 * SELECT_RIM, step + 2 * SELECT_RIM, step / 2 + SELECT_RIM, pal().label_dust);
            }
            c.round_rect(pad, y, pill_w, step, step / 2, pal().select);
            text.draw(c, Face::Body, label_px, pad + BTN_PAD, label_baseline, pal().ink, &label_text);
        } else {
            text.draw(c, Face::Body, label_px, pad + BTN_PAD, label_baseline, fg, &label_text);
        }
        if row.opens {
            let right = if retro { pad + list_w - RETRO_ROW_END } else { text_x + label_w + angle_w };
            kit::row_value_in(c, text, FONT, right, baseline, ">", (fg, fg));
        }
        if let Some(chip) = chip {
            // Its arrows drawn, as every list's (`kit::row_value`), from the same piece widths that sized it.
            let (x, color) = (text_x + label_w + SMALL as i32 / 2, if i == sel { pal().label_dust } else if retro { pal().dust } else { pal().pick(0x9a9a9a, pal().dust) });
            let right = x + chip_text_w;
            kit::row_value_in(c, text, chip_px, right, baseline, &chip, (color, color));
        }
    }

    drop(rows_type);
    out.square_at = square_at.map(|(x, y, iw, ih)| (x, y, iw + 2 * r, ih + 2 * r));
    // Right: a dark window, half the screen, with the save's preview or a message.
    if let Some(win) = &v.window {
        // A little lower with larger text (Settings → Text size), so the note under it keeps clear of the hints.
        let (hw, hh) = (c.w / 2, c.h / 2 - 5 * type_scale::grow(SMALL));
        // The strip borrows its height from the picture. Together they still need room for two note lines
        // before the hint pill (native 1024x768 with German/Large otherwise hides the save's age).
        let note_tail = note_tail();
        let (win_top, bottom) = (kit::header_bottom(c.h) + 16, crate::kit::hint_bar_top(c.h));
        let hh = hh.min((bottom - win_top - 2 * r - note_tail).max(1));
        // Under the picture the slots (`app_save_media`): the slim row in the dots' 28 px, or with "Memory card in
        // the pause menu" the medium, for which the picture gives up its height but those 28 px; the note and
        // everything around stay where they were.
        // Retro: beside the rows' window, a gap of six frame pixels, as wide as that leaves.
        let hw = if retro { hw.min(c.w - pad - 2 * r - (pad + list_w + RETRO_GAP)) } else { hw };
        let ox = c.w - pad - hw - 2 * r;
        let centred = (c.h - hh - 2 * r) / 2;
        // Retro: its top on the rows' window's, so the two windows line up.
        let centred = if retro { list_top } else { centred };
        let oy = centred.min(bottom - hh - 2 * r - note_tail).max(win_top);
        let (ox, oy, hw, hh) = square_at.unwrap_or((ox, oy, hw, hh));
        let strip_h = (win.strip_h)(hw + 2 * r);
        let hh_full = hh;
        let hh = hh + 28 - strip_h;
        // The square: a taller strip (the memory card's) takes its height from the window keeping the game's shape.
        let (ox, hw) = match square_at {
            Some(_) if strip_h > 28 && hh_full > 0 => {
                let nw = (hw as i64 * hh.max(1) as i64 / hh_full as i64) as i32;
                (ox + (hw - nw) / 2, nw)
            }
            _ => (ox, hw),
        };
        if retro {
            retro::frame(c, ox, oy, hw + 2 * r, hh + 2 * r, pal().pill);
            retro::frame_lines_are_no_text(c, ox, oy, hw + 2 * r, hh + 2 * r);
        } else {
            c.round_rect(ox, oy, hw + 2 * r, hh + 2 * r, r * 2, 0x262626);
        }
        c.rect(ox + r, oy + r, hw, hh, 0x000000);
        crate::shares::mark("pause-preview", ox + r, oy + r, hw, hh);
        out.window = Some((ox + r, oy + r, hw, hh));
        match win.picture {
            // The square: the game alone (`Window::crop`) filling the window in the game's shape; a picture of another
            // shape (a DS game saved in another screen layout) keeps its own inside it.
            Some(img) if square_at.is_some() => {
                let part = win.crop.filter(|&(x, y, w, h)| w > 0 && h > 0 && x + w <= img.w && y + h <= img.h).unwrap_or((0, 0, img.w, img.h));
                let (pw, ph) = (part.2 as f32, part.3 as f32);
                let near = ((pw / ph) / (hw as f32 / hh.max(1) as f32) - 1.0).abs() <= SQUARE_RESHAPE;
                let (iw, ih) = if near { (hw, hh) } else { let k = (hw as f32 / pw).min(hh as f32 / ph); ((pw * k).round() as i32, (ph * k).round() as i32) };
                out.picture = Some((ox + r + (hw - iw) / 2, oy + r + (hh - ih) / 2, iw, ih));
                c.blit_region(img, part, ox + r + (hw - iw) / 2, oy + r + (hh - ih) / 2, iw, ih);
            }
            Some(img) => {
                // The picture keeps its shape inside the window.
                let (iw, ih) = img.fit(hw, hh);
                out.picture = Some((ox + r + (hw - iw) / 2, oy + r + (hh - ih) / 2, iw, ih));
                c.blit_scaled(img, ox + r + (hw - iw) / 2, oy + r + (hh - ih) / 2, iw, ih);
            }
            None => centered(c, text, (ox + r, oy + r, hw, hh), win.empty, on_window()),
        }
        let mut note_y = oy + hh + 2 * r + 48;
        if win.slots {
            out.slots = Some(SlotsAt { row: (ox + (hw + 2 * r) / 2, oy + hh + 2 * r + 26), strip: (ox, oy + hh + 2 * r + 14, hw + 2 * r) });
        }
        // The note where it was under the dots, with the slots or without (Earlier, RetroArch's one save).
        note_y += strip_h + 6;
        // Centred under the window, as wide as the screen leaves on both sides of its middle, on a second line
        // if it is wider (larger text).
        // Retro: within the window's width (it ran to 10 px from the screen's edge); the square's too, in both looks
        // (German in Large ran to 8 px from its edge; `note_lines` shortens it instead).
        let room = if retro || square { hw + 2 * r } else { 2 * (c.w - 8 - (ox + hw / 2 + r)) };
        out.note_at = Some((ox, hw + 2 * r, note_y, room));
    }
    out.list_w = list_w;
    out
}

/// The main page after the slots (`paint_main`): the line under the window, Quit's words, the line beside the rows, the
/// hints.
pub fn finish_main(c: &mut Canvas, text: &mut Text, hits: &mut HitMap, v: &MainPage, out: &MainOut) {
    let (pad, retro, list_w) = (PAD, retro::on(), out.list_w);
    if let (Some(win), Some((ox, ww, note_y, room))) = (&v.window, out.note_at) {
        if out.square_at.is_some() {
            // The square: on one line (`note_lines`); the lines are in the interface's language already.
            let (px, lines) = note_lines(text, &win.note, room);
            as_is(text, |text| {
                for (k, line) in lines.iter().enumerate() {
                    let w = text.width(Face::Body, px, line);
                    text.draw(c, Face::Body, px, ox + (ww - w) / 2, note_y + k as i32 * type_scale::line(SMALL, 8), page_note(), line);
                }
            });
        } else {
            for (k, line) in text.wrap_prose_at_most(Face::Body, SMALL, &win.note, room, 2).iter().enumerate() {
                let w = text.width(Face::Body, SMALL, line);
                text.draw(c, Face::Body, SMALL, ox + (ww - w) / 2, note_y + k as i32 * type_scale::line(SMALL, 8), page_note(), line);
            }
        }
    }
    if let Some(msg) = v.quitting {
        match out.square_at {
            // The square: in the window's place (it stood in the middle of a half-empty screen).
            Some(at) if v.window.is_none() => centred_lines(c, text, at, msg, FONT),
            _ => text.draw_right(c, Face::Body, FONT, c.w - pad - BTN_PAD, c.h / 2, page_note(), msg),
        }
        return;
    }
    if let (Some(note), Some(at)) = (&v.note, out.square_at) {
        centred_lines(c, text, at, note, SMALL);
    } else if let Some(note) = &v.note {
        let room = if retro { c.w - PAD - BTN_PAD - (pad + list_w + RETRO_GAP) } else { c.w / 2 - PAD };
        menu_note(c, text, note, room);
    }
    kit::pill_hints(c, text, hits, v.hints);
}

/// The main page's hints: what Left/Right step on the selected row (`step`: "Slot", "State", "Disc"), START's way to the
/// quick settings (`quick`); SELECT's to the recent games (`switcher`); B; A, which says Open on a row that opens a page.
/// Where they don't fit whole, SELECT's goes first and START's stays: it is the way to the quick settings, on every row
/// (before 0.9: on Save, Load, Earlier and Disc the step took its place, and START seemed to do nothing there).
pub fn main_hints(step: Option<&'static str>, opens: bool, switcher: bool, quick: bool) -> Vec<(&'static str, &'static str)> {
    let mut hints = Vec::new();
    if let Some(what) = step {
        hints.push(("< >", what));
    }
    if quick {
        hints.push(("START", "Quick settings"));
    }
    if switcher {
        hints.push(("SELECT", "Recent games"));
    }
    hints.extend([("B", "Back"), ("A", if opens && step.is_none() { "Open" } else { "OK" })]);
    hints
}

// ---- The Options family of pages ----

/// A row of an options page: its name, its value (">" or "2 on >" for a row that opens a page, "" for one that does
/// something), its explanation.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OptRow {
    pub name: String,
    pub value: String,
    pub desc: String,
    /// A step in, under the row it belongs to (Sharpness and Effect under the Look's Custom).
    pub indent: bool,
    /// Left/Right change it (a cheat's line that only explains doesn't).
    pub fixed: bool,
    /// What A does on a row that neither opens a page nor steps a value (Bluetooth's Connect, Disconnect, Turn on, Turn
    /// off: one of `ACTION_HINTS`); its hints say so. None: the row's value decides (`hints_for`).
    pub action: Option<&'static str>,
}

/// The hints of a row whose A does one thing (`OptRow::action`), by that word.
pub const ACTION_HINTS: &[&[(&str, &str)]] = &[
    &[("B", "Back"), ("A", "Connect")],
    &[("B", "Back"), ("A", "Disconnect")],
    &[("B", "Back"), ("A", "Turn on")],
    &[("B", "Back"), ("A", "Turn off")],
];

impl OptRow {
    pub fn new(name: impl Into<String>, value: impl Into<String>, desc: impl Into<String>) -> OptRow {
        OptRow { name: name.into(), value: value.into(), desc: desc.into(), ..OptRow::default() }
    }
}

/// The Picture page's preview: how many rows its list shows, where the images go, and what they show.
pub struct PicturePreview<'a> {
    pub rows: usize,
    pub layout: preview::Layout,
    pub live: &'a preview::Live,
}

/// An options page.
pub struct OptionsPage<'a> {
    /// "Options", "Options › Picture", "Emulator   Sound", a question.
    pub heading: Option<&'a str>,
    /// Information under the heading (the Achievements page's points).
    pub counts: Option<&'a str>,
    pub rows: &'a [OptRow],
    pub sel: usize,
    /// A confirmation or note in place of the selected row's explanation.
    pub footer: Option<&'a str>,
    /// Core option descriptions may be long. Give them the width above the button hints.
    pub description_above_hints: bool,
    /// The selected row only explains (a cheat's heading): B is its only hint.
    pub explanation: bool,
    /// The game's system stripe at the selected row's start.
    pub accent: u32,
    pub corner: &'a Corner,
    pub picture: Option<PicturePreview<'a>>,
}

/// Where an options page put its rows (None: scrolled out of view), and the selected row's explanation as painted,
/// line by line.
#[derive(Default)]
pub struct OptionsOut {
    pub rows: Vec<Option<Area>>,
    pub desc: Vec<String>,
}

/// The Picture page on a `w`×`h` screen: how many rows its list shows and where the preview goes, between the rows and
/// the room the longest value's line takes (`option_table::picture_help_all`, at most `preview::HELP_LINES` lines). The
/// same for every console, so the preview has one size and place whatever rows a console has (the list scrolls).
pub fn picture_page(text: &mut Text, w: i32, h: i32) -> (usize, preview::Layout) {
    let lines = picture_help_lines(text, w, h);
    let foot = h - kit::footer_baseline(h) + SMALL as i32 - type_scale::line(SMALL, 10);
    preview::picture_page_over((w, h), PAD, foot, kit::header_bottom(h) + 12, lines, SMALL)
}

/// How many lines the Picture page keeps for a value's line on a `w`×`h` screen: the most any takes beside the hint pill
/// (`kit::footer`) in the language and text size in use, at most `preview::HELP_LINES`.
pub fn picture_help_lines(text: &mut Text, w: i32, h: i32) -> usize {
    // The explanation stands beside the hint pill, in the column left of it, its last line on the pill's.
    let pill_x = w - PAD - kit::pill_width(text, (w, h), VALUE_HINTS);
    // Kept while nothing that changes the wrapping does (the page repaints on every press): the screen, the pill, the
    // language, and the letters' size and face as one measured sample.
    let key = (w, h, pill_x, type_scale::px(SMALL), crate::i18n::current(), text.width_plain(Face::Body, SMALL, "Wm0 é"), type_scale::line(SMALL, 10));
    thread_local! {
        static LAST: std::cell::RefCell<Option<((i32, i32, i32, u32, crate::i18n::Lang, i32, i32), usize)>> = const { std::cell::RefCell::new(None) };
    }
    if let Some(n) = LAST.with(|l| l.borrow().as_ref().filter(|(k, _)| *k == key).map(|(_, n)| *n)) {
        return n;
    }
    let n = crate::option_table::picture_help_all().iter().map(|d| kit::footer_lines(text, d, w, pill_x, preview::HELP_LINES).len()).max().unwrap_or(1);
    LAST.with(|l| *l.borrow_mut() = Some((key, n)));
    n
}

/// Options screens in NextUI's layout: a list of rows with the value at the right; the selected row is one sheet of
/// paper with the game's system colour as a short stripe at its start. The selected entry's explanation sits at the
/// bottom left beside the hint pill (`kit::footer`), the status pill at the top right.
pub fn paint_options(c: &mut Canvas, text: &mut Text, hits: &mut HitMap, v: &OptionsPage) -> OptionsOut {
    let rows = v.rows;
    let sel = v.sel;
    let mut out = OptionsOut { rows: vec![None; rows.len()], desc: Vec::new() };
    let (pad, row, font) = (PAD, type_scale::row(66, 36), 36u32);
    // The heading ("Options   <game>") stops short of the status pill, which is wider with Wi-Fi and "charging".
    let pill_left = status_pill(c, text, v.corner);
    // The page's title in Title 50, as every page's (`sheet_header`); a question ("Couldn't save. Quit anyway?") is
    // the title, not a small line over it.
    if let Some(h) = v.heading {
        let h = text.fit(Face::Title, 50, h, pill_left - 24 - (pad + BTN_PAD));
        text.draw(c, Face::Title, 50, pad + BTN_PAD, kit::header_title(c.h), pal().chalk, &h);
    }
    let mut top = kit::header_bottom(c.h) + 12;
    let right = c.w - pad;
    // Counts are information, not part of the title: Retro's wider title face must not hide the points.
    if let Some(counts) = v.counts {
        let step = type_scale::line(SMALL, 8);
        for line in text.wrap_prose(Face::Body, SMALL, counts, right - (pad + BTN_PAD)) {
            text.draw(c, Face::Body, SMALL, pad + BTN_PAD, top + SMALL as i32, pal().dust, &line);
            top += step;
        }
        top += 12;
    }
    // Explanation of the selected row (or the last confirmation) beside the hints or over them, as on every page
    // of Settings (`kit::footer`); the hints say what B, A and Left/Right do here.
    let desc = v.footer.map(str::to_string).unwrap_or_else(|| rows.get(sel).map(|r| r.desc.clone()).unwrap_or_default());
    let hints = hints_for(rows.get(sel), v.explanation);
    let pill_x = c.w - PAD - kit::pill_width(text, (c.w, c.h), hints);
    let full_width = c.w - 2 * (PAD + BTN_PAD);
    let last_line = if v.description_above_hints { kit::content_bottom(c.h) - type_scale::px(SMALL) as i32 / 3 }
        else { kit::footer_baseline(c.h) };
    // Long lists (a core's options) scroll; the explanation below keeps the room the page's tallest explanation takes
    // (`list_bottom`), up to eight lines: the list shows fewer rows rather than cut one (a long emulator line with its
    // restart note in Large text, 17.11.2026), and no more room than that: five lines kept under every list left a
    // third of the Brick's screen empty under Options (hand test, 17.11.2026). The Picture page with Large text shows
    // fewer rows, so its preview keeps a useful size (`picture_page`).
    let (bottom, need) = if v.picture.is_some() {
        (c.h - (c.h - kit::footer_baseline(c.h) + preview::HELP_LINES as i32 * type_scale::line(SMALL, 10)), preview::HELP_LINES)
    } else {
        list_bottom(text, c.w, c.h, rows, v.footer.map(|f| (f, hints)), v.explanation, v.description_above_hints.then_some(last_line))
    };
    // Three rows at least (the selected one and its neighbours): where an explanation needs more room than that leaves
    // (eight lines in Large text on the Brick), it is cut with "…" at the room there is, never painted over the rows.
    let least = top + 3 * row;
    let squeezed = bottom < least;
    let fit = ((bottom.max(least) - top) / row) as usize;
    let fit = v.picture.as_ref().map_or(fit, |p| p.rows.min(fit));
    let visible = fit.min(rows.len().max(1));
    let first = window_start(sel, visible, rows.len());
    for (k, r) in rows.iter().enumerate().skip(first).take(visible) {
        let (name, value) = (&r.name, &r.value);
        let i = k;
        let y = top + (k - first) as i32 * row;
        let base = y + row / 2 + type_scale::mid(font);
        // Sharpness and Effect stand a step in under the Look (Custom).
        let step_in = if r.indent { 36 } else { 0 };
        // The selected row's value that Left/Right change stands between its arrows (`kit::row_value`).
        let selected = i == sel;
        let shown = if selected && !r.fixed && !value.is_empty() && !value.ends_with('>') { format!("‹ {value} ›") } else { value.clone() };
        // The name gives way to a long value; both stay inside the row.
        let value_w = if shown.is_empty() { 0 } else { text.width(Face::Body, font, &shown) + 40 };
        let name = text.fit(Face::Body, font, name, right - pad - 2 * BTN_PAD - value_w - step_in);
        // One sheet of paper with the game's system stripe at its start, as a case's spine (`kit::selection_striped`).
        if selected {
            kit::selection_striped(c, pad, y, right - pad, row, v.accent);
        }
        text.draw(c, Face::Body, font, pad + BTN_PAD + step_in, base, if selected { pal().ink } else { pal().text }, &name);
        if !shown.is_empty() {
            kit::row_value(c, text, font, right - BTN_PAD, base, &shown, selected);
        }
        out.rows[i] = Some(Area::new(pad, y, right - pad, row));
    }
    if rows.len() > visible {
        // A thin bar at the right edge shows where the window sits in the list.
        let track = visible as i32 * row;
        kit::scrollbar(c, top, track, first, visible, rows.len());
    }

    if let Some(p) = &v.picture {
        p.live.paint(c, text, &p.layout, 0x9a978f);
    }

    // Five lines, more when the list leaves room above them: a long explanation (German, Spanish) ends in "…" only
    // when it must.
    let step = type_scale::line(SMALL, 10);
    let spare = (last_line - (top + visible as i32 * row) - SMALL as i32 - 12) / step + 1;
    let desc_lines = if v.picture.is_some() {
        preview::HELP_LINES
    } else {
        let spare = spare.max(1) as usize;
        if squeezed { spare.min(MOST_DESC_LINES) } else { spare.max(5).max(need).min(MOST_DESC_LINES) }
    };
    if v.description_above_hints {
        out.desc = text.wrap_prose_at_most(Face::Body, SMALL, &desc, full_width, desc_lines);
        let translating = text.translating();
        text.set_translate(false);
        for (i, line) in out.desc.iter().rev().enumerate() {
            text.draw(c, Face::Body, SMALL, pad + BTN_PAD, last_line - i as i32 * step, pal().text, line);
        }
        text.set_translate(translating);
        kit::pill_hints(c, text, hits, hints);
    } else {
        out.desc = kit::footer_lines(text, &desc, c.w, pill_x, desc_lines);
        kit::footer(c, text, hits, hints, &desc, desc_lines, pal().text);
    }
    out
}

/// The lowest an options page's rows may reach on a `w`×`h` screen, and how many lines that leaves the footer:
/// computed uniformly across EVERY row on the page at `MOST_DESC_LINES` (plus any page-wide `footer`), so the
/// visible row count never jumps as the selection moves between short and long descriptions.
fn list_bottom(
    text: &mut Text,
    w: i32,
    h: i32,
    rows: &[OptRow],
    footer: Option<(&str, &[(&str, &str)])>,
    explanation: bool,
    full_width_baseline: Option<i32>,
) -> (i32, usize) {
    // The top of `d`'s capitals painted in at most `most` lines beside `hints`, and how many lines it takes.
    let mut top_of = |d: &str, hints: &[(&str, &str)], most: usize| {
        if let Some(last) = full_width_baseline {
            let lines = text.wrap_prose_at_most(Face::Body, SMALL, d, w - 2 * (PAD + BTN_PAD), most).len();
            (last - (lines as i32 - 1).max(0) * type_scale::line(SMALL, 10) - 2 * type_scale::mid(SMALL), lines)
        } else {
            let pill_x = w - PAD - kit::pill_width(text, (w, h), hints);
            kit::footer_top(text, d, w, h, pill_x, most)
        }
    };
    let (mut bottom, mut need) = (kit::content_bottom(h), 0);
    let entries: Vec<(&str, &[(&str, &str)])> = rows
        .iter()
        .map(|r| (r.desc.as_str(), hints_for(Some(r), explanation)))
        .chain(footer)
        .collect();
    for (d, hints) in entries {
        if d.trim().is_empty() {
            continue;
        }
        let (first, lines) = top_of(d, hints, MOST_DESC_LINES);
        bottom = bottom.min(first - 10);
        need = need.max(lines);
    }
    (bottom, need)
}

/// What B, A and Left/Right do on an options page's selected row: a page's row opens, a value changes, any other row
/// is chosen; a row that only explains has Back alone.
pub fn hints_for(row: Option<&OptRow>, explanation: bool) -> &'static [(&'static str, &'static str)] {
    if let Some(hints) = row.and_then(|r| r.action).and_then(|a| ACTION_HINTS.iter().find(|h| h[1].1 == a)) {
        if !explanation {
            return hints;
        }
    }
    match row.map(|r| r.value.as_str()) {
        _ if explanation => &[("B", "Back")],
        // A row Left/Right don't change (an achievement, a cheat's line that only explains) promises no "< > Change"
        // and no "A Choose" (audit 04.12.2026: the Achievements page offered both on read-only rows).
        Some(v) if row.is_some_and(|r| r.fixed) && !v.ends_with('>') => &[("B", "Back")],
        Some(v) if v.ends_with('>') => &[("B", "Back"), ("A", "Open")],
        Some("") | None => &[("B", "Back"), ("A", "Choose")],
        Some(_) => VALUE_HINTS,
    }
}

// ---- Messages over the game ----

/// A message over the game (a note at the start, what a save did, why something didn't work) is a dark pill at the
/// bottom centre of the screen, `NOTE_MARGIN` from its edge, at `NOTE_ALPHA`: pocket-core paints it so on Linux
/// (`overlay`), Android's player with the same function.
pub const NOTE_FONT: u32 = 34;
pub const NOTE_PAD_X: i32 = 20;
pub const NOTE_PAD_Y: i32 = 12;
pub const NOTE_MARGIN: i32 = 24;
pub const NOTE_PILL: u32 = 0x1a1a1a;
pub const NOTE_ALPHA: f32 = 0.82;
/// The see-through colour of the pill's picture (`pixel_live::KEY`).
pub const NOTE_KEY: u32 = 0x010203;
/// The widest a message gets before it goes on to a second line (the save warning, a long German note).
pub const NOTE_WRAP_AT: i32 = 1000;
/// A panel narrower than this has the messages in `NOTE_SMALL_FONT`.
pub const NOTE_SMALL_VIEW: u32 = 800;
pub const NOTE_SMALL_FONT: u32 = 22;

/// A message in its dark pill for a screen `view_w` wide: one line, or a rounded box of several when it is wider than
/// `NOTE_WRAP_AT` (the save warning); a small panel gets a smaller type and lines that stay on it. Returns width,
/// height and pixels (`NOTE_KEY` is transparent).
pub fn note_pill(text: &mut Text, msg: &str, view_w: u32) -> (i32, i32, Vec<u32>) {
    let font = if view_w < NOTE_SMALL_VIEW { NOTE_SMALL_FONT } else { NOTE_FONT };
    // Retro: the text keeps its padding from the window's inner line, not from its outer edge (it sat on the line,
    // Retro clip 06.11.2026); frame pixels of half `U` on a small panel, as pocket-ui's look there.
    let u = if view_w < NOTE_SMALL_VIEW { retro::U / 2 } else { retro::U };
    let inset = if retro::on() { retro::frame_inset(u) } else { 0 };
    let (pad_x, pad_y) = (NOTE_PAD_X + inset, NOTE_PAD_Y + inset);
    let wrap_at = NOTE_WRAP_AT.min(view_w as i32 - 2 * NOTE_MARGIN - 2 * pad_x);
    let lines = if text.width(Face::Body, font, msg) > wrap_at { text.wrap_prose(Face::Body, font, msg, wrap_at) } else { vec![msg.to_string()] };
    let line_h = font as i32 * 13 / 10;
    let w = lines.iter().map(|l| text.width(Face::Body, font, l)).max().unwrap_or(0) + 2 * pad_x;
    let h = font as i32 + (lines.len() as i32 - 1) * line_h + 2 * pad_y;
    let mut buf = vec![NOTE_KEY; (w * h) as usize];
    let mut c = Canvas::new(&mut buf, w as u32, h as u32);
    let radius = if lines.len() > 1 { 26 } else { h / 2 };
    if retro::on() {
        retro::frame_at(&mut c, 0, 0, w, h, NOTE_PILL, u);
    } else {
        c.round_rect(0, 0, w, h, radius, NOTE_PILL);
    }
    for (i, l) in lines.iter().enumerate() {
        text.draw(&mut c, Face::Body, font, pad_x, pad_y + font as i32 * 4 / 5 + i as i32 * line_h, 0xffffff, l);
    }
    (w, h, buf)
}

// ---- Zoom ----

/// The Zoom page (`zoom`): the part of the paused screen `frame` in view, `zoom`'s level times as large as the screen
/// shows it, moving inside the game's own rectangle `game` (without the black borders or a frame); "2x" in a pill at the
/// top left, the hints at the bottom right. Linux paints it from pocket-core's shot of the screen, Android's player from
/// its own picture of the screen (`Graphics::render_preview`): the same page.
pub fn paint_zoom(c: &mut Canvas, text: &mut Text, hits: &mut HitMap, frame: &Image, zoom: &crate::zoom::Zoom, game: Option<crate::preview::GameRect>) {
    // The game's part, `level` times as large as the screen shows it; a game smaller than that is shown whole, centred.
    let part = zoom.part(frame.w, frame.h, game);
    let (dw, dh) = ((part.2 as u64 * c.w as u64 * zoom.level() as u64 / frame.w.max(1) as u64) as i32, (part.3 as u64 * c.h as u64 * zoom.level() as u64 / frame.h.max(1) as u64) as i32);
    c.clear(0x000000);
    c.blit_region(frame, part, (c.w - dw) / 2, (c.h - dh) / 2, dw, dh);
    let label = zoom.label();
    let w = text.width(Face::Body, SMALL, &label) + 2 * BTN_PAD;
    retro::pill(c, PAD, PAD, w, PILL, PILL / 2, crate::palette::DARK.select);
    text.draw(c, Face::Body, SMALL, PAD + BTN_PAD, PAD + (PILL - 20) / 2 + type_scale::mid(SMALL), crate::palette::INK, &label);
    kit::pill_hints(c, text, hits, ZOOM_HINTS);
}

/// The Zoom page's hints.
pub const ZOOM_HINTS: &[(&str, &str)] = &[("D-pad", "Move"), ("A", "2x / 3x"), ("B", "Back")];

#[cfg(test)]
mod tests {
    use super::*;

    /// Android's player paints these bars in its list menu (`main_hints` without START and SELECT, `hints_for` on the
    /// Options pages) and takes a tap on a pill as that pill's key (`pad::android::key`). Every pill must press its key:
    /// "< > Slot" on Save and Load, "< > Change" on a value row (04.12.2026: only B and A took a tap, the arrows did
    /// nothing). Both halves of a pair pill count, on the Mini V2 and on a 1920 px screen.
    #[test]
    fn every_pill_of_the_android_pause_menu_takes_a_tap() {
        let value = OptRow::new("Speed", "Normal", "");
        let page = OptRow::new("Emulator", ">", "");
        let action = OptRow::new("Restore", "", "");
        let mut bars: Vec<Vec<(&str, &str)>> = Vec::new();
        for step in [None, Some("Slot"), Some("State"), Some("Disc")] {
            for opens in [false, true] {
                bars.push(main_hints(step, opens, false, false));
            }
        }
        for row in [Some(&value), Some(&page), Some(&action), None] {
            bars.push(hints_for(row, false).to_vec());
        }
        bars.push(hints_for(Some(&value), true).to_vec());
        for (w, h) in [(1240, 1080), (1920, 1080)] {
            let mut pixels = vec![0u32; (w * h) as usize];
            let mut c = Canvas::new(&mut pixels, w, h);
            let mut text = Text::builtin();
            text.set_translate(false);
            for bar in &bars {
                let pills = kit::page_hints(&mut c, &mut text, bar);
                assert!(!pills.is_empty(), "{w}x{h} {bar:?}");
                for (_, b) in &pills {
                    let key = crate::pad::android::key(*b);
                    assert!(key.is_some(), "{w}x{h}: a tap on {b:?} of {bar:?} presses nothing");
                    assert_eq!(key.and_then(crate::pad::android::button), Some(*b), "{w}x{h}: {b:?} of {bar:?}");
                }
                if bar.iter().any(|(k, _)| *k == "< >") {
                    for b in [crate::pad::Button::Left, crate::pad::Button::Right] {
                        assert!(pills.iter().any(|(_, p)| *p == b), "{w}x{h}: {bar:?} has no {b:?} half");
                    }
                }
            }
        }
    }

    /// An achievement's row only shows: the bar says B Back, never "< > Change" or "A Choose" (both did nothing there),
    /// while a value row Left/Right change keeps "< > Change" and a row that opens a page "A Open".
    #[test]
    fn a_read_only_row_promises_no_change() {
        let achievement = OptRow { fixed: true, ..OptRow::new("Thunder Clap", "Unlocked", "Defeat the boss") };
        assert_eq!(hints_for(Some(&achievement), false), [("B", "Back")]);
        let nothing_yet = OptRow { fixed: true, ..OptRow::new("No achievements yet", "", "") };
        assert_eq!(hints_for(Some(&nothing_yet), false), [("B", "Back")]);
        let hardcore = OptRow::new("Hardcore", "Off", "");
        assert_eq!(hints_for(Some(&hardcore), false), VALUE_HINTS);
        let page = OptRow { fixed: true, ..OptRow::new("Emulator", ">", "") };
        assert_eq!(hints_for(Some(&page), false), [("B", "Back"), ("A", "Open")]);
        // A row whose A does one thing (Options › Bluetooth): its word, no "< > Change" for its state ("Connected").
        for (word, value) in [("Connect", "Paired"), ("Disconnect", "Connected"), ("Turn on", "Off"), ("Turn off", "On")] {
            let device = OptRow { fixed: true, action: Some(word), ..OptRow::new("JBL Flip 5", value, "") };
            assert_eq!(hints_for(Some(&device), false), [("B", "Back"), ("A", word)], "{word}");
        }
        let working = OptRow { fixed: true, ..OptRow::new("JBL Flip 5", "Connecting", "") };
        assert_eq!(hints_for(Some(&working), false), [("B", "Back")], "nothing to press while it works");
    }

    #[test]
    fn r36s_test7_the_gpsp_bios_explanation_stays_above_the_hints() {
        let (w, h) = crate::scaled_layout::logical_size((640, 480));
        let mut pixels = vec![0u32; (w * h) as usize];
        let mut c = Canvas::new(&mut pixels, w, h);
        let mut text = Text::builtin();
        text.set_translate(false);
        let mut hits = HitMap::default();
        let description = "Choose the BIOS image to use. The official BIOS must be provided by the user. Using a non-official (or builtin) BIOS might result in incompatibility problems with some games. Best results are to be achieved with the official Nintendo BIOS.";
        let mut rows = vec![OptRow::new("BIOS", "Auto select", description)];
        for name in ["Boot mode", "Dynamic Recompiler", "No Sprite Limit", "RTC support", "RTC Time Source", "Link Cable Connectivity", "Rumble support", "Sound Output Rate (Hz)"] {
            rows.push(OptRow::new(name, "Auto", ""));
        }
        let corner = Corner::battery_only("32%");
        let page = OptionsPage { heading: Some("Emulator"), counts: None, rows: &rows, sel: 0, footer: None,
            description_above_hints: true, explanation: false, accent: 0xa0a0a0, corner: &corner, picture: None };
        let painted = paint_options(&mut c, &mut text, &mut hits, &page);
        assert_eq!(painted.desc.join(" "), description);
        let top = kit::hint_bar_top(h as i32) as usize;
        assert!((top..h as usize).all(|y| pixels[y * w as usize..y * w as usize + w as usize / 2].iter().all(|&px| px == 0)),
            "the BIOS explanation entered the hint band");
    }

    /// The rows that show the paused game, and the line under it.
    #[test]
    fn continue_options_and_quit_show_the_game_with_how_long_it_was_played() {
        for row in [RowKind::Continue, RowKind::Options, RowKind::Quit] {
            assert!(shows_game(row, false, true), "{row:?}");
            assert!(!shows_game(row, true, true), "{row:?} while quitting");
            assert!(!shows_game(row, false, false), "{row:?} without a picture");
        }
        assert!(!shows_game(RowKind::Other, false, true));
        assert_eq!(paused_here(Some(42 * 60), 300), "Paused here · played 42 min today");
        assert_eq!(paused_here(Some(30), 30), "Paused here · played under a minute today");
        assert_eq!(paused_here(None, 3900), "Paused here · played 1 h 05 min so far");
    }

    /// Android's list menu follows the app's light appearance (Linux's is always dark): the words in the empty window
    /// ("From the start", "Empty", "No picture", "None yet") were the light text on the always black window, and the
    /// line under it, the one beside the rows, Quit's words, the save trouble line and Barlow's rows and values Linux's
    /// white and greys on the paper, all but invisible (27.11.2026). No test painted the main page in the light
    /// appearance. Every state, every set of colours, Barlow and Retro, dark and light: the words in the window, the
    /// rows and the lines on the page keep WCAG AA (4.5:1) to what they stand on.
    /// Barlow light, 27.11.2026: the selected row's white pill on the paper page was barely there (1.1:1). In every set of
    /// colours its edge stands out from the page at least as a control must (WCAG 3:1); dark keeps its pill as it was.
    #[test]
    fn the_selected_row_stands_out_on_the_light_page() {
        use crate::font_style::{for_this_thread, FontStyle, RetroLetters};
        use crate::palette::contrast;
        let _style = for_this_thread(FontStyle::Barlow, RetroLetters::default());
        let (w, h) = (1240, 1080);
        let mut text = Text::builtin();
        text.set_translate(false);
        let rows: Vec<MainRow> = ["Continue", "Save", "Save & quit"]
            .iter().map(|&label| MainRow { label: label.into(), icon: retro::Icon::Continue, enabled: true, opens: false, chip: None, widest: None, arrows: false }).collect();
        let hints = main_hints(None, false, false, false);
        for &colours in crate::palette::Colours::ALL.iter() {
            crate::palette::set_colours(colours);
            for t in [0u8, 255] {
                crate::palette::scoped(t, || {
                    let mut px = vec![0u32; (w * h) as usize];
                    let mut c = Canvas::new(&mut px, w as u32, h as u32);
                    c.clear(pal().void);
                    let page = MainPage { title: "Kirby's Adventure", battery: None, trouble: None, rows: &rows, sel: 1, window: None, quitting: None, note: None, hints: &hints, shape: None };
                    let out = paint_main(&mut c, &mut text, &page);
                    let a = out.rows[1];
                    // Along the row's middle line, from the page left of the pill into it: the strongest step from the page.
                    let mid = (a.y + a.h / 2) as usize * w + 2;
                    let edge = px[mid..mid + 120].iter().map(|&p| contrast(p, pal().void)).fold(0.0, f64::max);
                    if t == 255 {
                        assert!(edge >= 3.0, "{colours:?} light: the selected pill's edge is {edge:.2}:1 to the page");
                    }
                });
            }
        }
        crate::palette::set_colours(crate::palette::Colours::default());
    }

    #[test]
    fn the_window_s_words_and_the_lines_on_the_page_read_in_both_appearances() {
        use crate::font_style::{for_this_thread, FontStyle, RetroLetters};
        use crate::palette::contrast;
        let (w, h) = (1240, 1080);
        let mut text = Text::builtin().following_font();
        text.set_translate(false);
        let rows: Vec<MainRow> = [("Continue", retro::Icon::Continue, None), ("Save", retro::Icon::Save, Some("2")), ("Load", retro::Icon::Load, Some("From the start")), ("Earlier", retro::Icon::Load, Some("12 min ago")), ("Save & quit", retro::Icon::Quit, None)]
            .iter().map(|&(label, icon, chip)| MainRow { label: label.into(), icon, enabled: true, opens: false, chip: chip.map(Into::into), widest: chip.map(Into::into), arrows: false }).collect();
        // What a region stands on (its commonest colour) and its ink (the pixel furthest from that).
        let read = |px: &[u32], (x, y, rw, rh): (i32, i32, i32, i32), ground: Option<u32>| {
            let all: Vec<u32> = (y.max(0)..(y + rh).min(h)).flat_map(|py| (x.max(0)..(x + rw).min(w)).map(move |qx| px[(py * w + qx) as usize])).collect();
            let ground = ground.unwrap_or_else(|| {
                let mut counts = std::collections::HashMap::new();
                for p in &all {
                    *counts.entry(*p).or_insert(0) += 1;
                }
                *counts.iter().max_by_key(|(_, n)| **n).unwrap().0
            });
            let ink = all.iter().copied().max_by(|a, b| contrast(*a, ground).total_cmp(&contrast(*b, ground))).unwrap_or(ground);
            (ink, ground, contrast(ink, ground))
        };
        let mut faults = Vec::new();
        let mut check = |what: String, (ink, ground, k): (u32, u32, f64)| {
            if k < 4.5 {
                faults.push(format!("{what}: {ink:06x} on {ground:06x}, {k:.2}:1"));
            }
        };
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
                    crate::palette::scoped(t, || {
                        let look = format!("{style:?} {name} {}", if t == 0 { "dark" } else { "light" });
                        let hints = main_hints(Some("Slot"), false, false, false);
                        let paint = |text: &mut Text, page: &MainPage| {
                            let mut px = vec![0u32; (w * h) as usize];
                            let mut c = Canvas::new(&mut px, w as u32, h as u32);
                            c.clear(pal().void);
                            let out = paint_main(&mut c, text, page);
                            let before = px.clone();
                            let mut c = Canvas::new(&mut px, w as u32, h as u32);
                            finish_main(&mut c, text, &mut HitMap::default(), page, &out);
                            (px, before, out)
                        };
                        let strip_h = |_: i32| 28;
                        for (empty, note) in [("From the start", "Starts over · Quit replaces it"), ("Empty", "Saves here"), ("No picture", "12 min ago"), ("None yet", "Kept while you play")] {
                            let page = MainPage { title: "Kirby's Adventure", battery: None, trouble: Some("Saves don't reach the card"), rows: &rows, sel: 2,
                                window: Some(Window { picture: None, empty, note: note.into(), slots: false, strip_h: &strip_h, crop: None }),
                                quitting: None, note: None, hints: &hints, shape: None };
                            let (px, _, out) = paint(&mut text, &page);
                            let (x, y, ww, wh) = out.window.expect("the window");
                            check(format!("{look} \"{empty}\" in the window"), read(&px, (x, y, ww, wh), Some(0x000000)));
                            check(format!("{look} \"{note}\" under the window"), read(&px, (x - 40, y + wh + 40, ww + 80, kit::hint_bar_top(h) - (y + wh + 40)), None));
                            // Barlow's rows (no icons, no frame), up to the window: their names and values. Retro's take
                            // their colours from the palette's tokens (checked for AA there).
                            if empty == "From the start" && style == FontStyle::Barlow {
                                for (i, a) in out.rows.iter().enumerate().filter(|&(i, _)| i != page.sel) {
                                    check(format!("{look} row {:?}", rows[i].label), read(&px, (a.x, a.y, a.w.min(x - 24 - a.x), a.h), Some(pal().void)));
                                }
                            }
                        }
                        // The save trouble line alone on the page, its words without the alert dot.
                        {
                            let mut px = vec![0u32; (w * h) as usize];
                            let mut c = Canvas::new(&mut px, w as u32, h as u32);
                            c.clear(pal().void);
                            trouble_line(&mut c, &mut text, "Saves don't reach the card");
                            check(format!("{look} the save trouble line"), read(&px, (PAD + BTN_PAD + 24, 0, w, h), Some(pal().void)));
                        }
                        // The line beside the rows (a row without the window), and Quit's words: what finish_main adds.
                        for (quitting, note) in [(None, Some("Saved to slot 2".to_string())), (Some("Saving and quitting…"), None)] {
                            let page = MainPage { title: "Kirby's Adventure", battery: None, trouble: None, rows: &rows, sel: 0, window: None, quitting, note, hints: &hints, shape: None };
                            let (px, before, _) = paint(&mut text, &page);
                            let top = kit::hint_bar_top(h) as usize * w as usize;
                            let new = (0..top).filter(|&i| px[i] != before[i]).map(|i| px[i])
                                .max_by(|a, b| contrast(*a, pal().void).total_cmp(&contrast(*b, pal().void))).unwrap_or(pal().void);
                            check(format!("{look} {}", if quitting.is_some() { "Quit's words" } else { "the line beside the rows" }), (new, pal().void, contrast(new, pal().void)));
                        }
                    });
                }
            }
        }
        crate::palette::set_colours(crate::palette::Colours::Cocoa);
        assert!(faults.is_empty(), "{} pause page lines don't read:\n{}", faults.len(), faults.join("\n"));
    }

    #[test]
    fn the_main_page_s_hints_are_linux_s() {
        use super::main_hints;
        assert_eq!(main_hints(None, true, true, true), [("START", "Quick settings"), ("SELECT", "Recent games"), ("B", "Back"), ("A", "Open")]);
        assert_eq!(main_hints(Some("Slot"), false, true, true), [("< >", "Slot"), ("START", "Quick settings"), ("SELECT", "Recent games"), ("B", "Back"), ("A", "OK")]);
        // Found in the 0.9 hint-bar check: START keeps its place on the stepping rows (Save, Load, Earlier, Disc); SELECT gives way.
        for step in ["Slot", "State", "Disc"] {
            let four = crate::kit::top_hints(&main_hints(Some(step), false, true, true), crate::kit::MAX_HINTS);
            assert_eq!(four, [("< >", step), ("START", "Quick settings"), ("B", "Back"), ("A", "OK")]);
        }
        assert_eq!(main_hints(Some("Disc"), false, false, false), [("< >", "Disc"), ("B", "Back"), ("A", "OK")]);
    }

    /// The line under the square's window stays on one line in every language, look and text size, and a number never
    /// ends a line before its unit (the 0.8.2 square pause, 02.12.2026: "played 42 / min today").
    #[test]
    fn the_square_s_line_under_the_picture_is_one_line_in_every_language() {
        use crate::font_style::{for_this_thread, FontStyle, RetroLetters};
        assert_eq!(glue_numbers("played 1 h 05 min today"), "played 1\u{a0}h 05\u{a0}min today");
        assert_eq!(capitalised("heute 42 min gespielt"), "Heute 42 min gespielt");
        assert_eq!(capitalised("今日已玩"), "今日已玩");
        // The window's width on the square in B (`square_split`), Retro's frame round it: the narrowest it gets in
        // English; German and Spanish narrow it a little more, so a tenth less.
        let room = 1440 * SQUARE_PICTURE / 100 * 9 / 10;
        let mut text = Text::builtin().following_font();
        let mut bad = Vec::new();
        for style in [FontStyle::Barlow, FontStyle::Retro] {
            let _style = for_this_thread(style, RetroLetters::default());
            for size in [type_scale::TextSize::Normal, type_scale::TextSize::Large] {
                let was = type_scale::get();
                type_scale::set(size);
                let _square = type_scale::panel(type_scale::SQUARE_PAGE);
                for lang in crate::i18n::Lang::ALL {
                    let _l = crate::i18n::for_this_thread(lang);
                    for note in [paused_here(Some(42 * 60), 300), paused_here(None, 3900)] {
                        let (px, lines) = note_lines(&mut text, &note, room);
                        let wide = lines.iter().map(|l| as_is(&mut text, |t| t.width(Face::Body, px, l))).max().unwrap_or(0);
                        let torn = lines.iter().any(|l| l.trim_end().ends_with(|c: char| c.is_ascii_digit()));
                        if lines.len() != 1 || wide > room || torn {
                            bad.push(format!("{style:?} {size:?} {lang:?} {note:?}: {lines:?} at {px} px, {wide} of {room}"));
                        }
                    }
                }
                type_scale::set(was);
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    /// A save's line under the square's window keeps every word ("La vez anterior · …" lost the save's name when
    /// it was shortened like the paused game's line), on two or three lines where one is too narrow.
    #[test]
    fn the_square_s_other_lines_under_the_picture_keep_every_word() {
        let mut text = Text::builtin().following_font();
        text.set_translate(false);
        let note = "Previous quit · saved on 2 December at 18:30, 3 hours ago";
        let (px, lines) = note_lines(&mut text, note, 500);
        assert_eq!(px, SMALL, "{lines:?}");
        assert!(lines.len() == 2 && lines[0].starts_with("Previous quit"), "{lines:?}");
        // Three lines where two don't hold it, the time included (German Retro Large lost "14:02").
        let note = "Slot 1 · replaces the save from 23 October 2026, 14:02, played for 3 hours";
        let (_, lines) = note_lines(&mut text, note, 360);
        assert!(lines.len() == 3 && lines.iter().any(|l| l.contains("14:02")) && !lines.concat().contains('…'), "{lines:?}");
        assert!(!lines.iter().any(|l| l.trim_end().ends_with(|c: char| c.is_ascii_digit())), "a number torn from its word: {lines:?}");
    }

    /// Pause menu with `Swap screens` and the filled-slot confirmation page across all required screen sizes
    /// (`640x480` at 2x, `720x720` at 2x, `1280x720`, `1920x1080`), both text sizes (`Normal` & `Large`), both styles
    /// (`Barlow`, `Retro` Pixelify & Departure Mono), and all 10 languages: zero row-label truncation (`…`), zero row
    /// spillover into the preview window, and real rendered preview pixels.
    #[test]
    fn swap_screens_and_slot_confirm_fit_and_render_cleanly_across_matrix() {
        use crate::font_style::{for_this_thread, FontStyle, RetroLetters};
        let screens: [((u32, u32), (u32, u32)); 4] = [
            ((1280, 960), (640, 480)),
            ((1440, 1440), (720, 720)),
            ((1280, 720), (1280, 720)),
            ((1920, 1080), (1920, 1080)),
        ];
        let looks = [
            (FontStyle::Barlow, RetroLetters::Pixelify),
            (FontStyle::Retro, RetroLetters::Pixelify),
            (FontStyle::Retro, RetroLetters::Departure),
        ];
        let sample_img = Image {
            w: 256,
            h: 192,
            px: (0..256 * 192).map(|i| if (i / 256 + i % 256) % 2 == 0 { 0xff2a8844 } else { 0xff1e6299 }).collect(),
        };
        let swap_rows: Vec<MainRow> = [
            ("Continue", retro::Icon::Continue, None, false),
            ("Save", retro::Icon::Save, Some("1"), true),
            ("Load", retro::Icon::Load, Some("2"), true),
            ("Swap screens", retro::Icon::Look, None, false),
            ("Options", retro::Icon::Options, None, true),
            ("Save & quit", retro::Icon::Quit, None, false),
        ]
        .into_iter()
        .map(|(label, icon, chip, arrows)| MainRow {
            label: label.into(),
            icon,
            enabled: true,
            opens: label == "Options",
            chip: chip.map(Into::into),
            widest: chip.map(Into::into),
            arrows: arrows && chip.is_some(),
        })
        .collect();
        let confirm_rows: Vec<MainRow> = [
            ("Cancel", retro::Icon::Continue),
            ("Load", retro::Icon::Load),
            ("Overwrite", retro::Icon::Save),
        ]
        .into_iter()
        .map(|(label, icon)| MainRow { label: label.into(), icon, enabled: true, opens: false, chip: None, widest: None, arrows: false })
        .collect();
        let swap_hints = main_hints(None, false, false, false);
        let confirm_hints: [(&str, &str); 2] = [("B", "Cancel"), ("A", "OK")];
        let strip_h = |_: i32| 28;
        let mut text = Text::builtin_with_cjk().following_font();
        let mut faults = Vec::new();
        let was_size = type_scale::get();

        for (style, letters) in looks {
            let _style = for_this_thread(style, letters);
            let retro = style == FontStyle::Retro;
            for size in [type_scale::TextSize::Normal, type_scale::TextSize::Large] {
                type_scale::set(size);
                for ((cw, ch), (pw, ph)) in screens {
                    crate::scaled_layout::set_step((cw, ch), (pw, ph));
                    let _panel = type_scale::panel(type_scale::wide_page(cw as i32, ch as i32));
                    let square = square_main(cw as i32, ch as i32);
                    for lang in crate::i18n::Lang::ALL {
                        let _lang = crate::i18n::for_this_thread(lang);
                        let at = format!("{pw}x{ph} {style:?}/{letters:?} {size:?} {lang:?}");
                        let confirm_title = crate::i18n::tr("Load slot 2?");
                        let cases: [(&str, &str, &[MainRow], usize, &str, &[(&str, &str)]); 2] = [
                            (
                                "swap",
                                "Chrono Trigger",
                                &swap_rows,
                                3,
                                "Swap top and bottom displays. Also tap R2 in play.",
                                &swap_hints,
                            ),
                            (
                                "confirm",
                                &confirm_title,
                                &confirm_rows,
                                1,
                                "Saved 2 min ago. Replaces your current progress.",
                                &confirm_hints,
                            ),
                        ];
                        for (tag, title, rows, sel, note, hints) in cases {
                            let mut px = vec![0u32; (cw * ch) as usize];
                            let mut c = Canvas::new(&mut px, cw, ch);
                            c.clear(pal().void);
                            let page = MainPage {
                                title,
                                battery: None,
                                trouble: None,
                                rows,
                                sel,
                                window: Some(Window {
                                    picture: Some(&sample_img),
                                    empty: "No picture",
                                    note: note.into(),
                                    slots: false,
                                    strip_h: &strip_h,
                                    crop: None,
                                }),
                                quitting: None,
                                note: None,
                                hints,
                                shape: Some((4, 3)),
                            };
                            let out = paint_main(&mut c, &mut text, &page);
                            finish_main(&mut c, &mut text, &mut HitMap::default(), &page, &out);

                            // Preview window must exist and hold visible pixels from the screenshot.
                            let Some((wx, wy, ww, wh)) = out.window else {
                                faults.push(format!("{at} {tag}: missing preview window"));
                                continue;
                            };
                            let px_ref = &px;
                            let preview_lit = (wy + 4..wy + wh - 4)
                                .step_by(8)
                                .flat_map(|y| (wx + 4..wx + ww - 4).step_by(8).map(move |x| px_ref[(y as u32 * cw + x as u32) as usize]))
                                .filter(|&p| p != 0 && p != pal().void)
                                .count();
                            if preview_lit == 0 {
                                faults.push(format!("{at} {tag}: preview window has no visible screenshot pixels"));
                            }

                            // Selected row pill/label must stay strictly left of the preview window frame (zero overlap) and never truncate with '…'.
                            let frame_r = if retro { 16 } else { 12 };
                            let win_left = wx - frame_r;
                            let sel_row = &rows[sel];
                            let angle_w = if sel_row.opens { SMALL as i32 / 2 + text.width(Face::Body, FONT, ">") } else { 0 };
                            let u = retro::U;
                            let row_a = out.rows[sel];
                            let icon_k = (2 * row_a.h.min(80) / 80).max(1);
                            let text_x = if retro { PAD + 10 * u + retro::ICON * icon_k + 4 * u } else { PAD + BTN_PAD };
                            let label_room = if retro {
                                PAD + out.list_w - RETRO_ROW_END - text_x - angle_w
                            } else if square {
                                out.list_w - 2 * BTN_PAD - angle_w
                            } else {
                                cw as i32 - PAD - cw as i32 / 2 - 2 * frame_r - 16 - (PAD + 2 * BTN_PAD) - angle_w
                            };
                            let (_, fitted) = text.fit_sizes(
                                Face::Body,
                                &[FONT, FONT * 5 / 6, FONT * 2 / 3, SMALL, SMALL * 5 / 6],
                                &sel_row.label,
                                label_room.max(0),
                            );
                            if fitted.contains('…') {
                                faults.push(format!("{at} {tag}: row {:?} truncated to {fitted:?} (room={label_room})", sel_row.label));
                            }
                            if !retro && !square {
                                // Check real pixels in the clear gap column just left of the preview frame along the selected row: must be background void, no leaked pill/text!
                                let gap_x = (win_left - 6).max(0) as u32;
                                let leaked = (row_a.y..row_a.y + row_a.h)
                                    .filter(|&y| px[(y as u32 * cw + gap_x) as usize] != pal().void)
                                    .count();
                                if leaked > 0 {
                                    faults.push(format!("{at} {tag}: selected row {:?} spilled into preview gap ({leaked} px at x={gap_x}, win_left={win_left})", sel_row.label));
                                }
                            }
                        }
                    }
                }
            }
        }
        crate::scaled_layout::set_step((1280, 720), (1280, 720));
        type_scale::set(was_size);
        assert!(faults.is_empty(), "{} pause-page layout faults:\n{}", faults.len(), faults.join("\n"));
    }

    #[test]
    fn options_visible_row_count_is_invariant_across_short_and_long_descriptions() {
        let rows: Vec<OptRow> = (0..12)
            .map(|i| OptRow {
                name: format!("Option {i}"),
                value: "On".into(),
                desc: if i == 5 {
                    "A very long technical explanation that wraps across six or seven full lines on compact screens and in Large text, explaining every nuance of the emulator option and how changing it takes effect after restarting the game.".into()
                } else {
                    "Short help.".into()
                },
                indent: false,
                fixed: false,
                action: None,
            })
            .collect();
        let was_size = type_scale::get();
        let mut faults = Vec::new();
        for panel in [(640u32, 480u32), (720, 720), (1024, 768), (1920, 1080)] {
            let logical = crate::scaled_layout::logical_size_for(panel, false);
            crate::scaled_layout::set_step(logical, panel);
            let (cw, ch) = logical;
            for (style, letters) in [
                (crate::font_style::FontStyle::Barlow, crate::font_style::RetroLetters::Departure),
                (crate::font_style::FontStyle::Retro, crate::font_style::RetroLetters::Departure),
            ] {
                let _s = crate::font_style::for_this_thread(style, letters);
                let mut text = Text::new();
                for size in [type_scale::TextSize::Normal, type_scale::TextSize::Large] {
                    type_scale::set(size);
                    let mut counts = Vec::new();
                    for sel in [0usize, 1, 5, 11] {
                        let mut px = vec![0u32; (cw * ch) as usize];
                        let mut hits = HitMap::default();
                        let corner = Corner::default();
                        let out = paint_options(
                            &mut Canvas::new(&mut px, cw, ch),
                            &mut text,
                            &mut hits,
                            &OptionsPage {
                                heading: Some("Options"),
                                counts: None,
                                rows: &rows,
                                sel,
                                footer: None,
                                description_above_hints: false,
                                explanation: false,
                                accent: 0x5c5aa8,
                                corner: &corner,
                                picture: None,
                            },
                        );
                        let visible = out.rows.iter().filter(|r| r.is_some()).count();
                        counts.push((sel, visible));
                    }
                    if counts.iter().any(|&(_, v)| v != counts[0].1) {
                        faults.push(format!("{panel:?} {style:?} {size:?}: visible row count jumped: {counts:?}"));
                    }
                }
            }
        }
        crate::scaled_layout::set_step((1280, 720), (1280, 720));
        type_scale::set(was_size);
        assert!(faults.is_empty(), "{}", faults.join("\n"));
    }
}
