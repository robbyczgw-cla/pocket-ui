//! The console page (X on a system): what the console was, from `consoles` (assets/data/consoles.json), and what
//! it is on this Pocket (games, time, the emulator, the BIOS). B goes back, A opens the system's games, X its
//! Credits & links (`credits_page`), Y lists the sources, up/down (L1/R1 a page) scroll when the page is longer
//! than the screen.
//!
//! Drawn like the game card: Chalk and Dust on the page, the system's colour as a stripe down the left edge and
//! behind its picture, section headings in the title face. Also the short facts the Split look shows under a
//! selected system (`paint_facts`).

use crate::consoles::{self, Console, Row};
use crate::credits_page::{self, CreditsData, CreditsPage, Link};
use crate::gfx::{mix, Canvas};
use crate::pad::Button;
use crate::palette::*;
use crate::status_corner::Corner;
use crate::system_art::Sprite;
use crate::text::{Face, Text};
use crate::touch::Area;

pub(crate) const TITLE_BASE: i32 = 118;
pub(crate) const HEAD_BASE: i32 = 162;
/// The scrolling part: under the headline, above the credit line and the hints.
pub(crate) const BODY_TOP: i32 = 184;
const BODY_BOTTOM_GAP: i32 = 130;
/// The line of sources over the hint bar.
const SOURCE_ROOM: i32 = 36;
const ROW: i32 = 40;
const SMALL_LINE: i32 = 28;

/// `ROW`, `SMALL_LINE` and the 36 px between the lines of a value at the text size in use (Settings → Text size).
fn row_step() -> i32 {
    crate::type_scale::line(28, ROW - 28)
}

fn small_line() -> i32 {
    crate::type_scale::line(21, SMALL_LINE - 21)
}

fn value_line() -> i32 {
    crate::type_scale::line(28, 8)
}
/// Where the second column starts, and the console's picture box at the top right.
const RIGHT_X: i32 = 700;
const ART_W: i32 = 420;
const ART_H: i32 = 276;
/// The line under the picture that names its colour ("‹ Milky Blue ›"), when the console has more than one.
const COLOUR_ROW: i32 = 44;
/// One press of up/down scrolls this far.
pub(crate) const STEP: i32 = 2 * ROW;

/// Everything the page shows; the console's facts and what the app found out about it on this device.
#[derive(Clone, Debug)]
pub struct PageData {
    pub console: &'static Console,
    pub stripe: u32,
    /// Games of the system in the library.
    pub games: usize,
    /// Seconds played on the system, as far as recorded; 0 leaves the row out.
    pub played_secs: u64,
    /// The game played last and when (unix seconds).
    pub last: Option<(String, u64)>,
    /// "Flycast on pocket-core" (`consoles::runner_text`).
    pub runs_on: Option<String>,
    /// `consoles::bios_status`.
    pub bios: Option<String>,
    /// RetroAchievements over the console's games with a set: "35 of 120 achievements in 3 games" (`achievements::snapshot`).
    pub achievements: Option<String>,
    /// The name of the colour the console is shown in ("Original", "Milky Blue"); None for a console that comes in one
    /// colour only. Left and Right change it (`Out::Colour`), the label under the picture says so.
    pub colour: Option<&'static str>,
}

/// The page's colours that depend on the look: the page itself and its quieter text (the Split look's are its own).
#[derive(Clone, Copy, Debug)]
pub struct Look {
    pub bg: u32,
    pub dim: u32,
}

impl Look {
    pub fn plain() -> Look {
        Look {
            bg: pal().void,
            dim: pal().quiet,
        }
    }

    pub fn split() -> Look {
        Look {
            bg: pal().split_bg,
            dim: pal().split_dim,
        }
    }
}

/// What a button press on the page asks the app to do.
#[derive(Debug, PartialEq)]
pub enum Out {
    None,
    Back,
    /// A: the system's list of games.
    Games,
    /// START: which emulator plays the console's games ("Runs on", `emu_choice_page`).
    Emulator,
    /// X: Credits & links; the App finds the links in the library and calls `open_credits`.
    Credits,
    /// A on a link of Credits & links.
    Open(Link),
    /// Left (-1) or Right (1): the console in its next colour; the App changes it and the page's `colour`.
    Colour(i32),
}

/// What the last paint offers to touch: the hint keys, and the scroll position as a list (row, rows, pitch).
#[derive(Default, Debug)]
pub struct Hits {
    pub buttons: Vec<(Area, Button)>,
    pub scroll: Option<(usize, usize, f32)>,
    /// Credits & links: the links on screen as rows of the list in `scroll`.
    pub rows: Vec<(Area, usize)>,
}

pub struct Page {
    pub data: PageData,
    pub scroll: i32,
    max_scroll: i32,
    /// Y: the sources instead of the facts, and how far they are scrolled.
    pub sources: Option<i32>,
    sources_max: i32,
    /// X: Credits & links, over the facts.
    pub credits: Option<CreditsPage>,
}

impl Page {
    pub fn new(data: PageData) -> Page {
        Page {
            data,
            scroll: 0,
            max_scroll: 0,
            sources: None,
            sources_max: 0,
            credits: None,
        }
    }

    /// Where the player is on the page (for the UI sounds).
    pub fn mark(&self) -> (i32, Option<i32>, Option<credits_page::Mark>) {
        (self.scroll, self.sources, self.credits.as_ref().map(CreditsPage::mark))
    }

    /// Whether the console has Credits & links (X).
    pub fn has_credits(&self) -> bool {
        crate::console_credits::for_system(&self.data.console.id).is_some()
    }

    /// Shows Credits & links with the links the App found.
    pub fn open_credits(&mut self, data: CreditsData) {
        self.credits = Some(CreditsPage::new(data));
    }

    fn scrollable(&self) -> bool {
        if self.sources.is_some() {
            self.sources_max > 0
        } else {
            self.max_scroll > 0
        }
    }

    pub fn press(&mut self, b: Button) -> Out {
        if let Some(credits) = self.credits.as_mut() {
            return match credits.press(b) {
                credits_page::Out::None => Out::None,
                credits_page::Out::Close => {
                    self.credits = None;
                    Out::None
                }
                credits_page::Out::Open(link) => Out::Open(link),
            };
        }
        let step = match b {
            Button::Up => -STEP,
            Button::Down => STEP,
            Button::L1 => -4 * STEP,
            Button::R1 => 4 * STEP,
            _ => 0,
        };
        if let Some(at) = self.sources.as_mut() {
            match b {
                Button::South | Button::West => self.sources = None,
                _ if step != 0 => *at = (*at + step).clamp(0, self.sources_max),
                _ => {}
            }
            return Out::None;
        }
        match b {
            Button::South => Out::Back,
            Button::East => Out::Games,
            Button::Start => Out::Emulator,
            Button::Left if self.data.colour.is_some() => Out::Colour(-1),
            Button::Right if self.data.colour.is_some() => Out::Colour(1),
            Button::North if self.has_credits() => Out::Credits,
            Button::West => {
                self.sources = Some(0);
                Out::None
            }
            _ if step != 0 => {
                self.scroll = (self.scroll + step).clamp(0, self.max_scroll);
                Out::None
            }
            _ => Out::None,
        }
    }

    pub fn hints(&self) -> Vec<(&'static str, &'static str)> {
        if let Some(credits) = &self.credits {
            return credits.hints();
        }
        let mut h = if self.sources.is_some() {
            vec![("B", "Back")]
        } else {
            vec![("B", "Back"), ("A", "Games"), ("X", "Credits"), ("Y", "Sources"), ("START", "Runs on")]
        };
        if self.sources.is_none() && !self.has_credits() {
            h.retain(|(k, _)| *k != "X");
        }
        // With Credits and Sources, Sources' comes last: a bar with room for four only leaves it out (Y still opens them,
        // and the line of sources over the bar names them), START Runs on stays, the way to choose the console's emulator
        // (it was "extremely hidden", the bar left it out on every console with credits). A wider bar
        // and a TV remote's sheet still offer it (since 0.9).
        if self.scrollable() {
            h.push(("L1 R1", "Scroll"));
        }
        h
    }

    /// Paints the page. `art`: the console's picture, already fitted into `art_box`; `corner`: the status corner.
    pub fn paint(&mut self, c: &mut Canvas, text: &mut Text, art: Option<&Sprite>, corner: Option<&Corner>, look: Look) -> Hits {
        if let Some(credits) = self.credits.as_mut() {
            let p = credits.paint(c, text, corner, look.bg);
            return Hits {
                buttons: p.buttons,
                scroll: Some(p.list),
                rows: p.rows,
            };
        }
        c.clear(look.bg);
        c.rect(0, 0, STRIPE, c.h, self.data.stripe);
        let console = self.data.console;
        let left = corner.map_or(c.w - MARGIN, |k| k.paint(c, text, c.w - MARGIN, 80, pal().dust));
        let corner_w = c.w - MARGIN - crate::status_corner::room_left_of(left, c.w - MARGIN);
        let full_w = c.w - 2 * MARGIN;
        let mut hits = Hits::default();
        let mut body_gap = BODY_BOTTOM_GAP;
        if self.sources.is_some() {
            let title = text.fit(Face::Title, 67, "Sources", full_w - corner_w);
            let sub = text.fit(Face::Body, 28, consoles::shown_name(console), full_w);
            // The title higher by as much as its letters would meet the line under it (Vietnamese "Nguồn", Large, square).
            let lift = text.lower_under((Face::Title, 67, &title), (Face::Body, 28, &sub), HEAD_BASE - TITLE_BASE);
            text.draw(c, Face::Title, 67, MARGIN, TITLE_BASE - lift, pal().text, &title);
            text.draw(c, Face::Body, 28, MARGIN, HEAD_BASE, look.dim, &sub);
            let at = self.sources.unwrap_or(0);
            let (height, view) = scrolled(c, BODY_TOP, c.h - BODY_BOTTOM_GAP, at, look.bg, |body, y0| paint_sources(body, text, console, y0));
            self.sources_max = (height - view).max(0);
            let at = at.min(self.sources_max);
            self.sources = Some(at);
            hits.scroll = Some(scroll_list(at, self.sources_max));
        } else {
            // A complete system name in the existing title slot: one size smaller, then a known short alias.
            let room = full_w - corner_w;
            let shown = consoles::shown_name(console);
            let name = if text.width(Face::Title, 50, shown) > room {
                console.aka.iter().map(String::as_str).min_by_key(|name| name.len()).unwrap_or(shown)
            } else { shown };
            let (px, title) = text.fit_sizes(Face::Title, &[67, 50], name, room);
            let head = console.lines.headline.as_ref().map(|h| text.fit(Face::Body, 28, h, full_w));
            // Where the headline's ink would meet the title's (Large text at the Brick's millimetres on the 720x720 square:
            // "Game Boy Advance" over "Nintendo · 2001 ..."), the title stands that much higher; the body below stays.
            let lift = head.as_deref().map_or(0, |h| text.lower_under((Face::Title, px, &title), (Face::Body, 28, h), HEAD_BASE - TITLE_BASE));
            text.draw(c, Face::Title, px, MARGIN, TITLE_BASE - lift, pal().text, &title);
            if let Some(h) = &head {
                text.draw(c, Face::Body, 28, MARGIN, HEAD_BASE, look.dim, h);
            }
            // The line of where the facts come from stands over the hint bar, and the body ends a line higher (the bar's
            // width follows the page's state, so the line does not stand beside it).
            let names = console.source_names().join(" · ");
            let gap = BODY_BOTTOM_GAP + SOURCE_ROOM;
            let data = &self.data;
            let (height, view) = scrolled(c, BODY_TOP, c.h - gap, self.scroll, look.bg, |body, y0| {
                paint_body(body, text, data, art, look, y0)
            });
            self.max_scroll = (height - view).max(0);
            self.scroll = self.scroll.min(self.max_scroll);
            hits.scroll = Some(scroll_list(self.scroll, self.max_scroll));
            // A tap on the left or right half of the colour label is Left or Right (when it is in view).
            if let (Some(_), Some(_)) = (art, self.data.colour) {
                let (x, y) = (c.w - MARGIN - ART_W, BODY_TOP - self.scroll + ART_H);
                if y >= BODY_TOP && y + COLOUR_ROW <= c.h - gap {
                    hits.buttons.push((Area::new(x, y, ART_W / 2, COLOUR_ROW), Button::Left));
                    hits.buttons.push((Area::new(x + ART_W / 2, y, ART_W / 2, COLOUR_ROW), Button::Right));
                }
            }
            // Where the facts come from; Y lists the pages.
            let names = text.fit(Face::Body, 21, &names, full_w);
            let line_base = crate::kit::hint_bar_top(c.h) - 12;
            text.draw(c, Face::Body, 21, MARGIN, line_base, pal().dust, &names);
            // A tap on the line opens them, as Y: the bar may leave Y out for START Runs on (`hints`).
            hits.buttons.push((Area::new(MARGIN, line_base - 30, text.width(Face::Body, 21, &names).max(1), 40), Button::West));
            body_gap = gap;
        }
        let (at, max, top, bottom) = match self.sources {
            Some(at) => (at, self.sources_max, BODY_TOP, c.h - BODY_BOTTOM_GAP),
            None => (self.scroll, self.max_scroll, BODY_TOP, c.h - body_gap),
        };
        if max > 0 {
            // A thin bar on the right: where in the page the view is.
            let view_h = bottom - top;
            let total = view_h + max;
            let bar_h = (view_h * view_h / total).max(40);
            let bar_y = top + (view_h - bar_h) * at / max.max(1);
            c.rect(c.w - 28, top, 4, view_h, pal().spine);
            c.rect(c.w - 28, bar_y, 4, bar_h, pal().dust);
        }
        hits.buttons.extend(paint_hints(c, text, &self.hints()));
        hits
    }
}

/// The size the console's picture is fitted into (its box is a little larger).
pub fn art_box() -> (i32, i32) {
    (ART_W - 40, ART_H - 32)
}

/// The scroll position as a list for touch swipes: one row per press of up/down.
fn scroll_list(at: i32, max: i32) -> (usize, usize, f32) {
    ((at / STEP) as usize, (max + STEP - 1) as usize / STEP as usize + 1, STEP as f32)
}

/// Paints `f` into the strip from `top` to `bottom`, moved up by `scroll`; text running under an edge fades out
/// there. Returns the height `f` painted and the strip's height.
pub(crate) fn scrolled(c: &mut Canvas, top: i32, bottom: i32, scroll: i32, bg: u32, f: impl FnOnce(&mut Canvas, i32) -> i32) -> (i32, i32) {
    let w = c.w;
    let view_h = bottom - top;
    let mut body = c.rows(top, bottom);
    let height = f(&mut body, -scroll);
    let max = (height - view_h).max(0);
    const FADE: i32 = 36;
    let down: Vec<u8> = (0..FADE).map(|k| (255 - k * 255 / FADE) as u8).collect();
    // (Not over the stripe down the left edge.)
    if scroll > 0 {
        body.shade_rows(STRIPE, 0, w - STRIPE, bg, &down);
    }
    if scroll < max {
        let up: Vec<u8> = down.iter().rev().copied().collect();
        body.shade_rows(STRIPE, view_h - FADE, w - STRIPE, bg, &up);
    }
    (height, view_h)
}

/// The heading over what plays the console here. "Pocket" is the Linux handheld's word; Android says "this device", as its
/// other pages do (RG556 QA 06.12.2026: the Wii U page said "On this Pocket" on Android).
pub fn here_heading(android: bool) -> &'static str {
    if android { "On this device" } else { "On this Pocket" }
}

/// A section heading: "Timeline", "Hardware", "On this Pocket".
pub(crate) fn heading(c: &mut Canvas, text: &mut Text, x: i32, y: i32, s: &str) {
    text.draw(c, Face::Title, 37, x, y, pal().text, s);
}

/// A label/value row; the value wraps in its column. Returns the y of the next row.
#[allow(clippy::too_many_arguments)]
pub(crate) fn row(c: &mut Canvas, text: &mut Text, x: i32, key_w: i32, w: i32, y: i32, label: &str, value: &str) -> i32 {
    let (key_w, lines, stacked) = row_layout(text, key_w, w, label, value);
    text.draw(c, Face::Body, 28, x, y, pal().dust, label);
    let (vx, vy) = if stacked { (x + 24, y + value_line()) } else { (x + key_w, y) };
    let n = lines.len().max(1) as i32;
    for (i, line) in lines.iter().enumerate() {
        text.draw(c, Face::Body, 28, vx, vy + i as i32 * value_line(), pal().chalk, line);
    }
    y + row_step() + (n - 1) * value_line() + if stacked { value_line() } else { 0 }
}

/// Where a row's value goes: the label column's width, the value's lines, and whether it is stacked under its label. The
/// label column is as wide as its labels need at the text size in use, but never so wide that the value's longest word
/// no longer fits beside it (a price torn one character a line down a strip beside "North America", a Game Boy
/// Advance page, 2026-11-03): the column gives way, and when even that is not enough the value goes under its label.
pub(crate) fn row_layout(text: &mut Text, key_w: i32, w: i32, label: &str, value: &str) -> (i32, Vec<String>, bool) {
    let label_w = text.width(Face::Body, 28, label) + 16;
    let mut key_w = crate::type_scale::wide(key_w, 28).max(label_w);
    // The value as it is shown (translated), measured word by word without counting the words as shown strings.
    let shown = text.wrap_prose(Face::Body, 28, value, i32::MAX / 4).join(" ");
    let longest = crate::text::line_units(&shown).iter().map(|(_, word)| text.width_plain(Face::Body, 28, word)).max().unwrap_or(0);
    if w - key_w < longest {
        key_w = (w - longest).max(label_w).min(key_w);
    }
    if w - key_w < longest {
        // Not even beside the label alone: under it, a little in.
        return (0, text.wrap_prose(Face::Body, 28, value, w - 24), true);
    }
    (key_w, text.wrap_prose(Face::Body, 28, value, w - key_w), false)
}

/// Small print under a row, in Dust.
fn small(c: &mut Canvas, text: &mut Text, x: i32, w: i32, y: i32, s: &str) -> i32 {
    let mut y = y - 8;
    for line in text.wrap_prose(Face::Body, 21, s, w) {
        text.draw(c, Face::Body, 21, x, y, pal().dust, &line);
        y += small_line();
    }
    y + 12
}

/// A region as a label of `key_w`: in words when they fit, else the codes ("UK, IE, IT, AU").
fn region_label(text: &mut Text, key: &str, key_w: i32) -> String {
    let name = consoles::region_name(key);
    if text.width(Face::Body, 28, &name) <= crate::type_scale::wide(key_w, 28) - 16 {
        name
    } else {
        consoles::region_codes(key)
    }
}

/// The facts and the player's side, in two columns, then the family and the note on the sales figure across the
/// page; drawn at `y0` (negative when scrolled). Returns the height.
fn paint_body(c: &mut Canvas, text: &mut Text, d: &PageData, art: Option<&Sprite>, look: Look, y0: i32) -> i32 {
    let con = d.console;
    // The second column starts where the console's picture does when the page is narrower than its design (a 1024 px screen's
    // 1024 px): at RIGHT_X a strip 250 px wide was left for the hardware and the prices.
    let (lx, rx) = (MARGIN, RIGHT_X.min(c.w - MARGIN - ART_W));
    let lw = rx - 28 - lx;
    let rw = c.w - MARGIN - rx;
    // Right column: the console on its colour (a system without a picture has no box), then the hardware and the
    // launch prices.
    let art_x = c.w - MARGIN - ART_W;
    let mut ry = y0 + 34;
    if let Some(a) = art {
        c.rect(art_x, y0, ART_W, ART_H, mix(d.stripe, look.bg, 90));
        let (aw, ah) = (a.w as i32, a.h as i32);
        c.blit_sprite(a, art_x + (ART_W - aw) / 2, y0 + (ART_H - ah) / 2, 0);
        ry = y0 + ART_H + 56;
        // Under the picture: the colour it is shown in, and that Left and Right change it, as the arrows of a row do.
        if let Some(name) = d.colour {
            let shown = text.fit(Face::Body, 28, &format!("‹ {name} ›"), ART_W);
            let w = text.width(Face::Body, 28, &shown);
            text.draw(c, Face::Body, 28, art_x + (ART_W - w) / 2, y0 + ART_H + 34, look.dim, &shown);
            ry += COLOUR_ROW;
        }
    }
    // The summary runs beside the picture, or within its column when there is none.
    let summary_w = if art.is_some() { art_x - 40 - lx } else { lw };
    let hw = con.hardware();
    if !hw.is_empty() {
        heading(c, text, rx, ry, "Hardware");
        ry += 46 + crate::type_scale::grow(37);
        for (k, v) in hw {
            ry = row(c, text, rx, 150, rw, ry, k, &v);
        }
        ry += 34;
    }
    if !con.launch_price.is_empty() {
        heading(c, text, rx, ry, "Launch price");
        ry += 46 + crate::type_scale::grow(37);
        for (region, price) in &con.launch_price {
            let label = region_label(text, region, 230);
            ry = row(c, text, rx, 230, rw, ry, &label, price);
        }
        ry += 34;
    }

    // Left column: what it was, when, and what it is here.
    let mut ly = y0 + 34;
    if let Some(s) = &con.summary {
        for line in text.wrap_prose(Face::Body, 28, s, summary_w) {
            text.draw(c, Face::Body, 28, lx, ly, pal().chalk, &line);
            ly += crate::type_scale::line(28, 12);
        }
    }
    if !con.aka.is_empty() {
        ly = small(c, text, lx, summary_w, ly + 8, &format!("Also known as {}", con.aka.join(", ")));
    }
    ly += 66;
    let key_w = 200;
    heading(c, text, lx, ly, "Timeline");
    ly += 46 + crate::type_scale::grow(37);
    for (region, date) in con.releases() {
        let label = region_label(text, &region, key_w);
        ly = row(c, text, lx, key_w, lw, ly, &label, &consoles::readable_date(&date));
    }
    if let Some(end) = &con.discontinued {
        ly = row(c, text, lx, key_w, lw, ly, "Discontinued", &consoles::readable_date(end));
        if let Some(note) = &con.lines.ended_note {
            ly = small(c, text, lx + key_w, lw - key_w, ly, note);
        }
    }
    if let Some(sold) = &con.lines.sold {
        ly = row(c, text, lx, key_w, lw, ly, "Sold", sold);
    }
    ly += 34;
    heading(c, text, lx, ly, here_heading(crate::device::android_profile()));
    ly += 46 + crate::type_scale::grow(37);
    let mut yours = consoles::games_text(d.games);
    if let Some((name, _)) = &d.last {
        yours = format!("{yours} · last: {name}");
    }
    ly = row(c, text, lx, key_w, lw, ly, "Your games", &yours);
    let played = match (d.played_secs, &d.last) {
        (0, _) => None,
        (secs, Some((_, at))) => Some(format!("{}, last {}", crate::recents::duration(secs), crate::recents::ago(*at))),
        (secs, None) => Some(crate::recents::duration(secs)),
    };
    if let Some(p) = played {
        ly = row(c, text, lx, key_w, lw, ly, "Played", &p);
    }
    if let Some(r) = &d.runs_on {
        ly = row(c, text, lx, key_w, lw, ly, "Emulator", r);
    }
    if let Some(b) = &d.bios {
        ly = row(c, text, lx, key_w, lw, ly, "BIOS", b);
    }
    if let Some(a) = &d.achievements {
        ly = row(c, text, lx, key_w, lw, ly, "Unlocked", a);
    }

    // Across the page, under both columns: the consoles before and after, and what the sales figure means.
    let full_w = c.w - 2 * MARGIN;
    let mut y = ly.max(ry) + 34;
    if con.predecessor.is_some() || con.successor.is_some() {
        heading(c, text, lx, y, "Family");
        y += 46 + crate::type_scale::grow(37);
        if let Some(p) = &con.predecessor {
            y = row(c, text, lx, key_w, full_w, y, "Preceded by", p);
        }
        if let Some(s) = &con.successor {
            y = row(c, text, lx, key_w, full_w, y, "Followed by", s);
        }
        y += 34;
    }
    if let Some(note) = con.sold_note() {
        heading(c, text, lx, y, "Sales figure");
        y += 46 + crate::type_scale::grow(37);
        y = small(c, text, lx, full_w, y, &note) + 20;
    }
    y - y0
}

/// Y: where the facts come from, every page in full.
fn paint_sources(c: &mut Canvas, text: &mut Text, con: &Console, y0: i32) -> i32 {
    let w = c.w - 2 * MARGIN - 40;
    let mut y = y0 + 34;
    if let Some(l) = consoles::license() {
        for line in text.wrap_prose(Face::Body, 21, l, w) {
            text.draw(c, Face::Body, 21, MARGIN, y, pal().dust, &line);
            y += small_line();
        }
        y += 30;
    }
    for url in &con.sources {
        // The steps grow with the type (`type_scale::line`: 34 and 32 at the design's size; Large on the 720x720 square ran
        // the name into its address).
        text.draw(c, Face::Body, 21, MARGIN, y, pal().dust, consoles::source_name(url));
        y += crate::type_scale::line(24, 10);
        let shown = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")).unwrap_or(url);
        for line in wrap_url(text, shown, w) {
            text.draw(c, Face::Body, 24, MARGIN, y, pal().chalk, &line);
            y += crate::type_scale::line(24, 8);
        }
        y += 22;
    }
    y - y0
}

/// An address broken into lines of at most `max` pixels, after a '/', '?', '&' or '=' where one is close.
pub fn wrap_url(text: &mut Text, url: &str, max: i32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for ch in url.chars() {
        line.push(ch);
        if text.width(Face::Body, 24, &line) > max && line.chars().count() > 1 {
            let last = line.pop().unwrap_or_default();
            let cut = line.rfind(['/', '?', '&', '=']).filter(|&i| i > line.len() / 2).map_or(line.len(), |i| i + 1);
            let rest = line.split_off(cut);
            lines.push(std::mem::take(&mut line));
            line = rest;
            line.push(last);
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// The hint keys at the bottom left, as on the shelf; returns where each key can be tapped (`kit::page_hints`).
pub fn paint_hints(c: &mut Canvas, text: &mut Text, hints: &[(&str, &str)]) -> Vec<(Area, Button)> {
    crate::kit::page_hints(c, text, hints)
}

/// Row height of the short facts on the shelf.
pub const FACT_ROW: i32 = 46;
/// Width of their label column.
const FACT_KEY: i32 = 190;

/// The short facts under a selected system (the Split look): label/value rows from `first` (the first baseline)
/// down to `bottom` (the lowest a baseline may be), as many as fit (`consoles::rows_that_fit`), each value at 28 px, or 24 when it doesn't fit,
/// or shortened. Returns the number of rows drawn.
#[allow(clippy::too_many_arguments)]
pub fn paint_facts(c: &mut Canvas, text: &mut Text, rows: &[Row], x: i32, first: i32, w: i32, bottom: i32, label: u32, value: u32) -> usize {
    // Taller rows and a wider label column with larger text (Settings → Text size, `type_scale`).
    let regular = crate::type_scale::row(FACT_ROW, 28);
    // The Brick's larger minimum must not cost a fact when one smaller line keeps more whole rows in the same band.
    let compact = crate::type_scale::line(24, 12);
    let regular_rows = ((bottom - first + regular) / regular).max(0) as usize;
    let compact_rows = ((bottom - first + compact) / compact).max(0) as usize;
    #[cfg(feature = "brick")]
    let brick = crate::device::brick();
    #[cfg(not(feature = "brick"))]
    let brick = false;
    // Still a fact short (the Shelf look's spines in the Plus's share, 0.6.1): the same letters a little closer, before
    // a fact goes.
    let tight = crate::type_scale::line(24, 7);
    let tight_rows = ((bottom - first + tight) / tight).max(0) as usize;
    let smaller = brick && rows.len() > regular_rows && compact_rows > regular_rows;
    // Only where the frame is in 960's share (the Brick's 768 lines, `kit::chrome`): the Smart Pro's 720 keeps its facts as they were.
    let scaled = crate::kit::chrome(960, c.h) < 960;
    let closer = brick && scaled && rows.len() > regular_rows.max(compact_rows) && tight_rows > regular_rows.max(compact_rows);
    let (font, step) = if closer { (24, tight) } else if smaller { (24, compact) } else { (28, regular) };
    let key = crate::type_scale::wide(FACT_KEY, 28);
    let room = bottom - first + step;
    let shown = consoles::rows_that_fit(rows, room, step);
    for (i, r) in shown.iter().enumerate() {
        let y = first + i as i32 * step;
        let (label_px, label_text) = text.fit_sizes(Face::Body, &[font, 24, 21], r.label, key - 16);
        text.draw(c, Face::Body, label_px, x, y, label, &label_text);
        let (v, px) = fact_value(text, &r.values, w - key, font);
        text.draw_name(c, Face::Body, px, x + key, y, value, &v);
    }
    shown.len()
}

/// A fact's value as `paint_facts` paints it in `room` pixels (`consoles::pick_value`), in the interface's language before it
/// is measured and cut: cut first, "PCSX ReARMed on pocket-c…" matched no line of the table and stood in English on a German
/// page (Android's Mini V2 at the Brick's millimetres). Painted as it is (`Text::draw_name`).
fn fact_value(text: &mut Text, values: &[String], room: i32, font: u32) -> (String, u32) {
    let values: Vec<String> = values.iter().map(|v| text.translated(v).to_string()).collect();
    text.literal(|t| consoles::pick_value(&values, room, font, 24, |s, px| t.width(Face::Body, px, s)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fact too long for its room is cut in the interface's language, never in English (every language with a line for
    /// "{s} on pocket-core").
    #[test]
    fn a_cut_fact_stays_in_the_page_s_language() {
        let mut text = Text::new();
        let values = vec!["PCSX ReARMed on pocket-core".to_string()];
        let whole = fact_value(&mut text, &values, 2000, 28).0;
        assert_eq!(whole, "PCSX ReARMed on pocket-core");
        {
            let _l = crate::i18n::for_this_thread(crate::i18n::Lang::De);
            let mut text = Text::new();
            let (whole, _) = fact_value(&mut text, &values, 2000, 28);
            assert_eq!(whole, "PCSX ReARMed auf pocket-core");
            let room = text.width(Face::Body, 24, "PCSX ReARMed auf pock");
            let (cut, _) = fact_value(&mut text, &values, room, 28);
            assert!(cut.starts_with("PCSX ReARMed auf") && cut.ends_with('…'), "{cut}");
        }
    }

    fn data(id: &str) -> PageData {
        PageData {
            console: consoles::for_system(id).unwrap(),
            stripe: crate::bezel::system_colour(id),
            games: 1,
            played_secs: 3600,
            last: Some(("Sonic Adventure 2".into(), 0)),
            runs_on: Some("Flycast on pocket-core".into()),
            bios: None,
            achievements: None,
            colour: None,
        }
    }

    fn paint(page: &mut Page) -> (Vec<u32>, Hits) {
        let (w, h) = (1240, 1080);
        let mut px = vec![0u32; (w * h) as usize];
        let mut text = Text::new();
        let hits = page.paint(&mut Canvas::new(&mut px, w as u32, h as u32), &mut text, None, Some(&crate::status_corner::Corner::battery_only("64%")), Look::plain());
        (px, hits)
    }

    /// A 1024 px screen's Game Boy Advance page, 2026-11-03: "US$99.99" one character a line down a strip beside "North America".
    /// No console's hardware, launch price or release may tear a word across lines, at any width the page meets and any
    /// text size, in any column (`row_layout` gives the label column way, then stacks the value under its label).
    #[test]
    fn no_row_of_any_console_tears_a_word_whatever_the_width_and_the_text_size() {
        use crate::type_scale::{self, TextSize};
        let mut text = Text::builtin();
        text.set_translate(false);
        for size in TextSize::ALL {
            type_scale::set(size);
            for w in [1024, 1152, 1240, 1440, 1920] {
                let rx = RIGHT_X.min(w - MARGIN - ART_W);
                let (lw, rw) = (rx - 28 - MARGIN, w - MARGIN - rx);
                for con in consoles::all() {
                    let mut rows: Vec<(i32, i32, String, String)> = Vec::new();
                    for (k, v) in con.hardware() {
                        rows.push((150, rw, k.to_string(), v));
                    }
                    for (region, price) in &con.launch_price {
                        let label = region_label(&mut text, region, 230);
                        rows.push((230, rw, label, price.to_string()));
                    }
                    for (region, date) in con.releases() {
                        let label = region_label(&mut text, &region, 200);
                        rows.push((200, lw, label, consoles::readable_date(&date)));
                    }
                    for (key_w, room, label, value) in rows {
                        let (_, lines, _) = row_layout(&mut text, key_w, room, &label, &value);
                        let got: Vec<&str> = lines.iter().flat_map(|l| l.split_whitespace()).collect();
                        let want: Vec<&str> = value.split_whitespace().collect();
                        assert_eq!(got, want, "{} at {w} px, {size:?}: {label:?} = {value:?} broke a word: {lines:?}", con.name);
                    }
                }
            }
        }
        type_scale::set(TextSize::Normal);
        // The strip of the console photo on a 1024 px screen: 252 px beside a 230 px label column left 22 px for the price.
        let mut text = Text::builtin();
        text.set_translate(false);
        assert!(text.wrap_prose(Face::Body, 28, "US$99.99", 22).len() > 3, "that was the fault: a character a line");
        let (_, lines, _) = row_layout(&mut text, 230, 252, "North America", "US$99.99");
        assert_eq!(lines, ["US$99.99"], "the label column gives way and the price stays on one line");
    }

    #[test]
    fn b_goes_back_a_opens_the_games_y_the_sources() {
        let mut page = Page::new(data("dreamcast"));
        assert_eq!(page.press(Button::East), Out::Games);
        assert_eq!(page.press(Button::South), Out::Back);
        assert_eq!(page.press(Button::Start), Out::Emulator, "START: Runs on");
        assert_eq!(page.press(Button::West), Out::None);
        assert_eq!(page.sources, Some(0));
        assert_eq!(page.hints()[0], ("B", "Back"));
        assert_eq!(page.press(Button::East), Out::None, "A does nothing over the sources");
        assert_eq!(page.press(Button::South), Out::None, "B closes the sources, not the page");
        assert!(page.sources.is_none());
        page.press(Button::West);
        page.press(Button::West);
        assert!(page.sources.is_none(), "Y closes them too");
        assert_eq!(crate::kit::top_hints(&page.hints(), crate::kit::MAX_HINTS), [("B", "Back"), ("A", "Games"), ("X", "Credits"), ("START", "Runs on")], "START Runs on stays in the bar; Y gives way");
        assert!(page.hints().contains(&("Y", "Sources")), "a wider bar and a TV remote's sheet still offer the sources");
    }

    /// Choosing the emulator was "extremely hidden". Every console page's bar names START Runs on, also with
    /// Credits (the bar's four places dropped START there before), and Y Sources can still be tapped on the line of sources.
    #[test]
    fn every_console_page_names_start_runs_on() {
        for con in consoles::all() {
            let mut page = Page::new(data(&con.id));
            let shown = crate::kit::top_hints(&page.hints(), crate::kit::MAX_HINTS);
            assert!(shown.contains(&("START", "Runs on")), "{}: {shown:?}", con.id);
            let (_, hits) = paint(&mut page);
            assert!(hits.buttons.iter().any(|(_, b)| *b == Button::Start), "{}: START can be tapped", con.id);
        }
    }

    fn credits(id: &str) -> CreditsData {
        CreditsData {
            credits: crate::console_credits::for_system(id).unwrap(),
            console_name: "Dreamcast".into(),
            stripe: 0xe2711d,
            same_chip: Vec::new(),
            family_links: vec![credits_page::LinkRow {
                name: "Sega Saturn".into(),
                note: "before".into(),
                stripe: 0x334455,
                link: Link::Console(3),
            }],
            family_text: Vec::new(),
            games: Vec::new(),
            games_more: 0,
            games_ready: true,
        }
    }

    #[test]
    fn x_opens_credits_and_b_or_x_comes_back_to_the_facts() {
        let mut page = Page::new(data("dreamcast"));
        assert_eq!(page.press(Button::North), Out::Credits, "the App finds the links, then opens them");
        page.open_credits(credits("dreamcast"));
        let (_, hits) = paint(&mut page);
        assert_eq!(page.hints()[0], ("B", "Back"));
        assert!(page.hints().contains(&("A", "Open")), "the one link is on the first screen and selected");
        assert_eq!(hits.rows.len(), 1, "it can be tapped");
        assert_eq!(page.press(Button::East), Out::Open(Link::Console(3)));
        assert_eq!(page.press(Button::South), Out::None, "B closes Credits, not the page");
        assert!(page.credits.is_none());
        page.open_credits(credits("dreamcast"));
        assert_eq!(page.press(Button::North), Out::None);
        assert!(page.credits.is_none(), "X closes it too");
        assert_eq!(page.press(Button::South), Out::Back);
    }

    #[test]
    fn every_console_page_paints_and_scrolls_within_its_length() {
        for con in consoles::all() {
            let mut page = Page::new(data(&con.id));
            let (_, hits) = paint(&mut page);
            assert!(hits.buttons.iter().any(|(_, b)| *b == Button::West), "{}: Y can be tapped", con.id);
            for _ in 0..40 {
                page.press(Button::R1);
            }
            assert_eq!(page.scroll, page.max_scroll, "{}", con.id);
            paint(&mut page);
            page.press(Button::West);
            let (_, hits) = paint(&mut page);
            let (row, rows, _) = hits.scroll.unwrap();
            assert!(row < rows, "{}", con.id);
        }
    }

    #[test]
    fn the_stripe_runs_down_the_left_edge() {
        let mut page = Page::new(data("dreamcast"));
        let (px, _) = paint(&mut page);
        for y in [0, 540, 1079] {
            assert_eq!(px[y * 1240 + 4], 0xe2711d, "row {y}");
        }
    }

    #[test]
    fn long_addresses_break_into_lines_that_fit() {
        let mut text = Text::new();
        let url = "en.wikipedia.org/w/api.php?action=parse&page=Atari_2600&prop=wikitext&section=0&format=json";
        let lines = wrap_url(&mut text, url, 400);
        assert!(lines.len() > 1);
        assert_eq!(lines.concat(), url, "nothing lost or added");
        for l in &lines {
            assert!(text.width(Face::Body, 24, l) <= 400, "{l}");
        }
    }

    #[test]
    fn the_short_facts_keep_to_their_room() {
        let (w, h) = (1240, 1080);
        let mut px = vec![0u32; (w * h) as usize];
        let mut text = Text::new();
        let here = consoles::Here {
            games: 1,
            last: Some("Sonic Adventure 2".into()),
            runs_on: Some("Flycast on pocket-core".into()),
        };
        let rows = consoles::shelf_rows(consoles::for_system("dreamcast").unwrap(), &here);
        let mut c = Canvas::new(&mut px, w as u32, h as u32);
        assert_eq!(
            paint_facts(&mut c, &mut text, &rows, 588, 728, 604, 970, 0x777777, 0xdddddd),
            6,
            "all six in the Split look"
        );
        assert_eq!(paint_facts(&mut c, &mut text, &rows, 588, 728, 604, 830, 0x777777, 0xdddddd), 3);
    }

    #[test]
    fn left_and_right_choose_the_colour_only_on_a_console_that_comes_in_more() {
        let mut one = Page::new(data("snes"));
        assert_eq!((one.press(Button::Left), one.press(Button::Right)), (Out::None, Out::None), "one colour: nothing to choose");
        let mut many = Page::new(PageData { colour: Some("Original"), ..data("gba") });
        assert_eq!((many.press(Button::Left), many.press(Button::Right)), (Out::Colour(-1), Out::Colour(1)));
        // Sources and Credits are other pages: Left/Right do not change the colour behind them.
        many.press(Button::West);
        assert_eq!(many.press(Button::Right), Out::None);
    }

    #[test]
    fn the_colour_is_named_under_the_picture_and_a_tap_on_either_half_is_left_or_right() {
        let art = crate::system_art::Sprite { w: 120, h: 80, px: vec![0xff80_8080; 120 * 80] };
        let paint_with = |colour: Option<&'static str>| {
            let mut page = Page::new(PageData { colour, ..data("gba") });
            let (w, h) = (1240, 1080);
            let mut px = vec![0u32; (w * h) as usize];
            let mut text = Text::new();
            let hits = page.paint(&mut Canvas::new(&mut px, w as u32, h as u32), &mut text, Some(&art), None, Look::plain());
            (px, hits)
        };
        let (plain, plain_hits) = paint_with(None);
        let (named, hits) = paint_with(Some("Milky Blue"));
        let (x0, y0) = (1240 - MARGIN - ART_W, BODY_TOP + ART_H);
        let differs = (y0..y0 + COLOUR_ROW).any(|y| (x0..x0 + ART_W).any(|x| plain[(y * 1240 + x) as usize] != named[(y * 1240 + x) as usize]));
        assert!(differs, "the colour's name is painted under the picture");
        let tap = |hits: &Hits, x: i32| hits.buttons.iter().find(|(a, _)| x >= a.x && x < a.x + a.w && y0 + 10 >= a.y && y0 + 10 < a.y + a.h).map(|(_, b)| *b);
        assert_eq!((tap(&hits, x0 + 20), tap(&hits, x0 + ART_W - 20)), (Some(Button::Left), Some(Button::Right)));
        assert_eq!(tap(&plain_hits, x0 + 20), None, "nothing to tap without a colour");
    }
}
