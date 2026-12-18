//! The keepsake card for a finished game: when the player sets a game to Completed on its card (Y, the status picker),
//! a framed card in the page's colours and gold comes up over it with the game's cover (or its printed title card),
//! its name and system, and what is known of the play: the day it was finished, the time played, the player's stars
//! and the RetroAchievements tally. A or B puts it away. It opens by itself only on the change to Completed, never
//! for a game that already was; X in the status picker of a completed game shows it again.
//!
//! Everything on it is already in memory: the card's data, the play log's status changes (`play_log::view`) and the
//! kept RetroAchievements tally (`ra_badge`). Nothing is read from the card or asked for on the network. The same code
//! paints it on Linux and in Android's handheld view.

use crate::gfx::{mix, Canvas};
use crate::image::Image;
use crate::library_meta::Status;
use crate::pad::Button;
use crate::palette::pal;
use crate::ra_badge::Badge;
use crate::system_art::Sprite;
use crate::text::{Face, Text};
use crate::touch::{Area, HitMap};
use crate::type_scale;

/// The words over the game's name.
pub const HEADING: &str = "Completed!";
/// Said instead of the facts when none is known (a game finished before anything was counted).
pub const NO_FACTS: &str = "Well played!";

/// What the keepsake shows besides the card's own data, taken when it opens.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Keepsake {
    /// The day the game was set to Completed, (year, month, day) in local time; None when the play log doesn't know.
    pub finished: Option<(i32, u32, u32)>,
    /// Today, (year, month, day): "Today" and "Yesterday" instead of the date.
    pub today: (i32, u32, u32),
    /// Seconds played in all; None or 0 when nothing was counted.
    pub played: Option<u64>,
    /// The player's stars, 1 to 5; 0 while they have given none.
    pub rating: u8,
    /// The kept RetroAchievements tally, when the game has a set and something is unlocked.
    pub badge: Option<Badge>,
    /// It came up by itself on the change to Completed (not from the picker's X).
    pub fresh: bool,
}

/// One line of the keepsake's facts.
#[derive(Clone, Debug, PartialEq)]
pub enum Fact {
    /// "Finished": "Today", "Yesterday" or "24 October 2026".
    Finished(String),
    /// "Time played": "14 h 22 min".
    Played(String),
    /// "My rating": the stars.
    Rating(u8),
    /// "Achievements": the badge (gold when every one is unlocked).
    Achievements(Badge),
}

impl Fact {
    pub fn label(&self) -> &'static str {
        match self {
            Fact::Finished(_) => "Finished",
            Fact::Played(_) => "Time played",
            Fact::Rating(_) => "My rating",
            Fact::Achievements(_) => "Achievements",
        }
    }
}

/// Whether a status change brings the keepsake up by itself: only the change to Completed from another status.
pub fn opens_on(before: Status, after: Status) -> bool {
    after == Status::Completed && before != Status::Completed
}

impl Keepsake {
    /// The facts known, in the order they are shown; empty when none is known.
    pub fn facts(&self) -> Vec<Fact> {
        let mut out = Vec::with_capacity(4);
        if let Some(day) = self.finished {
            out.push(Fact::Finished(crate::gallery::day_label(day, self.today)));
        }
        if let Some(secs) = self.played.filter(|s| *s >= 60) {
            out.push(Fact::Played(crate::play_time::duration(secs)));
        }
        if self.rating > 0 {
            out.push(Fact::Rating(self.rating.min(crate::library_meta::RATING_MAX)));
        }
        if let Some(b) = self.badge {
            out.push(Fact::Achievements(b));
        }
        out
    }

    /// A button on the keepsake: true when it closes (A or B). Every other button does nothing while it is up.
    pub fn press(&mut self, b: Button) -> bool {
        matches!(b, Button::East | Button::South)
    }

    /// The hint bar's keys while it is up.
    pub fn hints(&self) -> Vec<(&'static str, &'static str)> {
        vec![("A", "Close")]
    }
}

/// Where the parts of the keepsake go on a canvas `w` x `h`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    /// The framed card.
    pub panel: (i32, i32, i32, i32),
    /// The room the cover is fitted into (its top left corner and size).
    pub cover: (i32, i32, i32, i32),
    /// The words under the cover instead of beside it (a square or tall screen).
    pub stacked: bool,
    /// The padding inside the frame.
    pub pad: i32,
}

/// The card's frame width in design pixels: the gold edge and the inner line.
const EDGE: i32 = 5;

/// The keepsake's layout on a canvas `w` x `h`: a card in the middle of the space above the hint bar, the cover on its
/// left (on a square or tall screen above the words), at most 4:3 of the cover room's height wide.
pub fn layout(w: i32, h: i32) -> Layout {
    let bottom = crate::kit::content_bottom(h);
    let stacked = w * 100 < h * 118;
    let side = (w / 22).max(32);
    let vpad = (h / 26).max(24);
    let pad = type_scale::wide(44, 28).min(w / 20).max(24);
    let pw = (w - 2 * side).min(type_scale::wide(1280, 28)).min(w - 2 * side);
    let room_h = bottom - 2 * vpad;
    let ph = if stacked { room_h.min(pw * 3 / 2) } else { room_h.min(pw * 2 / 3) };
    let (px, py) = ((w - pw) / 2, ((bottom - ph) / 2).max(vpad / 2));
    let cover = if stacked {
        let ch = ph * 2 / 5;
        (px + pad, py + pad, pw - 2 * pad, ch)
    } else {
        // Narrower screens give the words more of the card: a third for the cover under 1600 columns, a quarter in Large
        // text there (the facts' labels and values stay whole at the words' full size).
        let cw = match (w < 1600, type_scale::is_large_scaled()) {
            (false, _) => pw * 2 / 5,
            (true, false) => pw / 3,
            (true, true) => pw / 4,
        };
        (px + pad, py + pad, cw, ph - 2 * pad)
    };
    Layout { panel: (px, py, pw, ph), cover, stacked, pad }
}

/// The cover room on a canvas `w` x `h` (the app fits the box art into it before painting).
pub fn cover_room(w: i32, h: i32) -> (i32, i32) {
    let l = layout(w, h);
    (l.cover.2, l.cover.3)
}

/// The sizes of the words, chosen so that all of them fit in `room` lines: (heading, name, body) design px and the
/// name's lines. The largest sizes at which the whole name fits in two lines and everything in `room`; else the name in
/// up to three lines at the smallest size (a name is never cut short on its keepsake).
fn sizes_for(text: &mut Text, d: &crate::game_card_model::CardData, k: &Keepsake, width: i32, room: i32) -> (u32, u32, u32, Vec<String>) {
    let tries: [(u32, u32, u32); 4] = [(60, 42, 28), (50, 37, 28), (42, 33, 24), (37, 28, 21)];
    let facts = k.facts().len().max(1);
    let whole = |lines: &[String], max: usize| lines.len() <= max && !lines.last().is_some_and(|l| l.ends_with('…'));
    for (hp, np, bp) in tries {
        let lines = text.literal(|t| t.wrap_at_most(Face::Title, np, &d.title, width, 3));
        if whole(&lines, 2) && words_height(hp, np, bp, lines.len(), facts) <= room && facts_width(text, k, bp) <= width {
            return (hp, np, bp, lines);
        }
    }
    let (hp, np, bp) = tries[tries.len() - 1];
    let lines = text.literal(|t| t.wrap_at_most(Face::Title, np, &d.title, width, 3));
    (hp, np, bp, lines)
}

/// The width the facts take at body size `bp`: the widest label, the gap and the widest value.
fn facts_width(text: &mut Text, k: &Keepsake, bp: u32) -> i32 {
    let facts = k.facts();
    let label = facts.iter().map(|f| text.width(Face::Body, bp, f.label())).max().unwrap_or(0);
    let value = facts.iter().map(|f| value_width(text, f, bp)).max().unwrap_or(0);
    label + type_scale::wide(28, 28) + value
}

/// The width a fact's value takes at body size `bp`.
fn value_width(text: &mut Text, f: &Fact, bp: u32) -> i32 {
    match f {
        Fact::Finished(v) | Fact::Played(v) => text.width(Face::Body, bp, v),
        Fact::Rating(_) => {
            let r = star_r(bp);
            crate::library_meta::RATING_MAX as i32 * (2 * r + 8) - 8
        }
        Fact::Achievements(b) => crate::ra_badge::paint_width(text, *b, badge_px(bp)),
    }
}

fn star_r(bp: u32) -> i32 {
    type_scale::wide(11, bp).min(fact_row(bp) / 3).max(6)
}

/// The badge's type beside facts in body size `bp`: the words' own size.
fn badge_px(bp: u32) -> u32 {
    bp
}

/// The height the words take: the heading, the name's lines, the system, the gold rule and the facts.
fn words_height(hp: u32, np: u32, bp: u32, name_lines: usize, facts: usize) -> i32 {
    let heading = type_scale::px(hp) as i32 + type_scale::line(bp, 14);
    let name = name_lines as i32 * type_scale::line(np, 8);
    let system = type_scale::line(bp, 10);
    let rule = rule_h();
    heading + name + system + rule + facts as i32 * fact_row(bp)
}

fn rule_h() -> i32 {
    type_scale::row(34, 28)
}

fn fact_row(bp: u32) -> i32 {
    type_scale::row(bp as i32 * 12 / 7, bp)
}

/// The colours of the card: (fill, gold, a deeper gold for edges, the gold's shadow side).
fn colours() -> (u32, u32, u32) {
    let p = pal();
    let fill = mix(p.void, p.star, if p.is_light() { 30 } else { 22 });
    let deep = mix(p.star, if p.is_light() { p.chalk } else { 0 }, 70);
    (fill, p.star, deep)
}

/// A pixel sparkle: a plus of gold squares `u` wide, `arm` units long each way, centred at (cx, cy).
fn sparkle(c: &mut Canvas, cx: i32, cy: i32, u: i32, arm: i32, color: u32) {
    c.rect(cx - u / 2, cy - u / 2 - arm * u, u, (2 * arm + 1) * u, color);
    c.rect(cx - u / 2 - arm * u, cy - u / 2, (2 * arm + 1) * u, u, color);
}

/// The gold seal on the cover's top right corner: a deeper gold rim, the gold face and a star pressed into it.
fn seal(c: &mut Canvas, cx: i32, cy: i32, r: i32) {
    let (_, gold, deep) = colours();
    let rim = (r / 9).max(2);
    if crate::retro::on() {
        crate::retro::disc(c, cx, cy, r, deep);
        crate::retro::disc(c, cx, cy, r - crate::retro::U, gold);
    } else {
        c.disc(cx + rim / 2, cy + rim, r, mix(deep, 0, 90));
        c.disc(cx, cy, r, deep);
        c.disc(cx, cy, r - rim, gold);
        c.ring(cx, cy, r - 2 * rim, (rim / 2).max(1), mix(gold, deep, 150));
    }
    crate::rating::star(c, cx, cy, r * 11 / 20, deep);
}

/// The framed card: a gold edge, the warm fill and a thin gold line inside it with small corner marks.
fn frame(c: &mut Canvas, (x, y, w, h): (i32, i32, i32, i32)) {
    let (fill, gold, deep) = colours();
    if crate::retro::on() {
        crate::retro::frame(c, x, y, w, h, fill);
        let u = crate::retro::U;
        let i = crate::retro::frame_inset(u) + u;
        c.frame(x + i, y + i, w - 2 * i, h - 2 * i, (u / 2).max(1), gold);
        for (cx, cy) in [(x + i, y + i), (x + w - i, y + i), (x + i, y + h - i), (x + w - i, y + h - i)] {
            c.rect(cx - u, cy - u, 2 * u, 2 * u, gold);
        }
        crate::retro::frame_lines_are_no_text(c, x, y, w, h);
        return;
    }
    if pal().t > 0 {
        crate::game_card_model::lift_shadow(c, x + 12, y + h, w - 24, pal().t);
    }
    c.round_rect(x, y, w, h, 22, deep);
    c.round_rect(x + 2, y + 2, w - 4, h - 4, 20, gold);
    c.round_rect(x + EDGE, y + EDGE, w - 2 * EDGE, h - 2 * EDGE, 18, fill);
    let i = EDGE + 10;
    let line = mix(gold, fill, 120);
    c.frame(x + i, y + i, w - 2 * i, h - 2 * i, 2, line);
    // A small diamond on each corner of the inner line.
    for (cx, cy) in [(x + i, y + i), (x + w - i, y + i), (x + i, y + h - i), (x + w - i, y + h - i)] {
        for k in 0..5 {
            let half = 5 - k;
            c.rect(cx - half, cy - 5 + k, 2 * half, 1, gold);
            c.rect(cx - half, cy + 5 - k, 2 * half, 1, gold);
        }
    }
}

/// Paints the keepsake over the card: the page dimmed, the framed card, the cover (`cover`, fitted into
/// [`cover_room`]; without one the printed title card with `console`), the words and the hint bar. Registers the hint
/// keys and the card itself (a tap on it closes it, as A) in `hits`.
pub fn paint(c: &mut Canvas, text: &mut Text, k: &Keepsake, d: &crate::game_card_model::CardData, cover: Option<&Image>, console: Option<&Sprite>, hits: &mut HitMap) {
    let p = pal();
    c.shade_rect(0, 0, c.w, c.h, p.void, 250);
    // For the text checks: the card under it is dimmed, not read.
    crate::text::boxes::covered();
    let mut l = layout(c.w, c.h);
    let (_, gold, deep) = colours();
    // The cover's size: the picture fitted into its room, or a printed title card in a case's shape.
    let (cw, ch) = (l.cover.2, l.cover.3);
    let (iw, ih) = match cover {
        Some(img) => (img.w as i32, img.h as i32),
        None if l.stacked => ((ch * 5 / 7).min(cw), ch),
        None => (cw.min(ch * 5 / 7), (cw * 7 / 5).min(ch)),
    };
    let r = (iw.min(ih) / 6).clamp(type_scale::wide(22, 28), type_scale::wide(46, 28));
    let facts = k.facts();
    // A stacked card is as tall as the cover and the words need, in the middle of the space above the hint bar.
    let gap = l.pad.max(r);
    if l.stacked {
        let tw = l.panel.2 - 2 * l.pad;
        let room = l.panel.3 - 2 * l.pad - ih - gap;
        let (hp, np, bp, lines) = sizes_for(text, d, k, tw, room);
        let ph = (2 * l.pad + ih + gap + words_height(hp, np, bp, lines.len(), facts.len().max(1))).min(l.panel.3);
        let py = ((crate::kit::content_bottom(c.h) - ph) / 2).max(l.panel.1);
        l.cover.1 += py - l.panel.1;
        l.panel = (l.panel.0, py, l.panel.2, ph);
    }
    frame(c, l.panel);
    let (px, py, pw, ph) = l.panel;
    // The cover, centred in its room on a stacked card, in the middle of its height beside the words otherwise.
    let (cx, cy) = (l.cover.0, l.cover.1);
    let ix = if l.stacked { cx + (cw - iw) / 2 } else { cx };
    let iy = if l.stacked { cy } else { cy + (ch - ih) / 2 };
    match cover {
        Some(img) => c.blit_scaled(img, ix, iy, iw, ih),
        None => crate::game_info::paint_title_card(c, text, d, console, (ix, iy, iw, ih)),
    }
    // A thin gold edge round the cover, as a photo in a frame.
    c.frame(ix - 3, iy - 3, iw + 6, ih + 6, 3, deep);
    let (sx, sy) = (ix + iw - r / 3, iy + r / 3);
    seal(c, sx, sy, r);
    // The words: beside the cover, or under it.
    let (tx, ty, tw, th) = if l.stacked {
        let top = iy + ih + gap;
        (px + l.pad, top, pw - 2 * l.pad, py + ph - l.pad - top)
    } else {
        let left = ix + iw + (l.pad + r * 2 / 3).max(l.pad * 3 / 2);
        (left, py + l.pad, px + pw - l.pad - left, ph - 2 * l.pad)
    };
    let (hp, np, bp, name_lines) = sizes_for(text, d, k, tw, th);
    let need = words_height(hp, np, bp, name_lines.len(), facts.len().max(1));
    let mut y = ty + ((th - need) / 2).max(0);
    // The heading in gold with two sparkles after it.
    let (hp, heading) = text.fit_sizes(Face::Title, &[hp, 42, 37, 33, 28], HEADING, tw - type_scale::wide(48, 28));
    y += type_scale::px(hp) as i32;
    let hw = text.draw(c, Face::Title, hp, tx, y, gold, &heading);
    let u = (type_scale::px(hp) as i32 / 14).max(2);
    sparkle(c, tx + hw + 4 * u, y - type_scale::px(hp) as i32 * 2 / 3, u, 2, gold);
    sparkle(c, tx + hw + 9 * u, y - type_scale::px(hp) as i32 / 5, u, 1, mix(gold, p.chalk, 90));
    y += type_scale::line(bp, 14);
    // The game's name (as it is: a name, never looked up) and its system.
    for line in &name_lines {
        y += type_scale::line(np, 8);
        text.draw_name(c, Face::Title, np, tx, y - type_scale::line(np, 8) + type_scale::px(np) as i32, p.chalk, line);
    }
    y += type_scale::line(bp, 10);
    let system = text.fit(Face::Body, bp, &d.system, tw);
    text.draw(c, Face::Body, bp, tx, y - 4, p.dust, &system);
    // A gold rule with a small star in its middle.
    let rule_y = y + rule_h() / 2;
    let rule_w = tw.min(type_scale::wide(520, 28));
    c.rect(tx, rule_y, rule_w, 2, mix(gold, colours().0, 70));
    crate::rating::star(c, tx + rule_w / 2, rule_y, 7, gold);
    y += rule_h();
    // The facts: a label column in dust, the values in chalk.
    if facts.is_empty() {
        y += fact_row(bp);
        let line = text.fit(Face::Body, bp, NO_FACTS, tw);
        text.draw(c, Face::Body, bp, tx, y - fact_row(bp) / 2 + type_scale::mid(bp), p.chalk, &line);
    } else {
        let label_w = facts.iter().map(|f| text.width(Face::Body, bp, f.label())).max().unwrap_or(0).min(tw * 3 / 5);
        let vx = tx + label_w + type_scale::wide(28, 28);
        let room = (tx + tw - vx).max(0);
        for f in &facts {
            let mid = y + fact_row(bp) / 2;
            let base = mid + type_scale::mid(bp);
            let label = text.fit(Face::Body, bp, f.label(), label_w);
            text.draw(c, Face::Body, bp, tx, base, p.dust, &label);
            match f {
                Fact::Finished(v) | Fact::Played(v) => {
                    let (vp, v) = text.fit_sizes(Face::Body, &[bp, bp * 6 / 7, bp * 5 / 7], v, room);
                    text.draw(c, Face::Body, vp, vx, base, p.chalk, &v);
                }
                Fact::Rating(n) => {
                    let sr = star_r(bp);
                    crate::game_card_model::paint_stars(c, vx + sr, mid, sr, *n, gold, mix(p.dust, colours().0, 120));
                }
                Fact::Achievements(b) => {
                    let size = badge_px(bp);
                    let bh = crate::ra_badge::paint_height(size);
                    crate::ra_badge::paint(c, text, *b, size, vx, mid - bh / 2);
                }
            }
            y += fact_row(bp);
        }
    }
    // The hint bar, alone on the dimmed page.
    let bottom = crate::kit::content_bottom(c.h);
    c.rect(0, bottom, c.w, c.h - bottom, p.void);
    hits.clear();
    hits.button(Area::new(px, py, pw, ph), Button::East);
    for (area, button) in crate::kit::page_hints(c, text, &k.hints()) {
        hits.button(area, button);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_card_model::CardData;

    fn data(title: &str) -> CardData {
        CardData { title: title.into(), system: "Game Boy Advance".into(), stripe: 0x5b4aa6, status: Status::Completed, ..Default::default() }
    }

    fn keepsake() -> Keepsake {
        Keepsake {
            finished: Some((2026, 12, 14)),
            today: (2026, 12, 17),
            played: Some(14 * 3600 + 22 * 60),
            rating: 4,
            badge: Some(Badge { unlocked: 38, total: 40 }),
            fresh: true,
        }
    }

    #[test]
    fn it_opens_only_on_the_change_to_completed() {
        for before in Status::ALL {
            for after in Status::ALL {
                let want = after == Status::Completed && before != Status::Completed;
                assert_eq!(opens_on(before, after), want, "{before:?} -> {after:?}");
            }
        }
    }

    #[test]
    fn a_or_b_puts_it_away_and_nothing_else_does() {
        let mut k = keepsake();
        for b in [Button::Up, Button::Down, Button::Left, Button::Right, Button::North, Button::West, Button::Start, Button::Select, Button::L1, Button::R1] {
            assert!(!k.press(b), "{b:?} keeps it up");
        }
        assert!(k.press(Button::East));
        assert!(k.press(Button::South));
    }

    #[test]
    fn the_facts_are_the_real_ones_and_only_the_known_ones() {
        let k = keepsake();
        assert_eq!(
            k.facts(),
            vec![Fact::Finished("14 December 2026".into()), Fact::Played("14 h 22 min".into()), Fact::Rating(4), Fact::Achievements(Badge { unlocked: 38, total: 40 })]
        );
        let today = Keepsake { finished: Some((2026, 12, 17)), ..k.clone() };
        assert_eq!(today.facts()[0], Fact::Finished("Today".into()));
        // Nothing counted: no row says "0" or "Not rated".
        let bare = Keepsake { finished: None, played: Some(20), rating: 0, badge: None, ..k };
        assert!(bare.facts().is_empty());
    }

    /// Paints the keepsake and returns what was painted where, and the canvas' pixels.
    fn painted(w: i32, h: i32, k: &Keepsake, d: &CardData) -> (Vec<((i32, i32, i32, i32), bool, String)>, Vec<u32>) {
        let mut px = vec![0u32; (w * h) as usize];
        let mut text = Text::new();
        let mut hits = HitMap::default();
        let (_, drawn) = crate::text::boxes::capture_drawn(|| {
            paint(&mut Canvas::new(&mut px, w as u32, h as u32), &mut text, k, d, None, None, &mut hits);
        });
        (drawn, px)
    }

    #[test]
    fn the_card_shows_the_game_and_its_facts_inside_its_frame_on_every_screen_and_size() {
        let k = keepsake();
        let d = data("The Legend of Zelda - The Minish Cap");
        use crate::font_style::{FontStyle, RetroLetters};
        for (style, letters) in [(FontStyle::Barlow, RetroLetters::Departure), (FontStyle::Retro, RetroLetters::Departure), (FontStyle::Retro, RetroLetters::Pixelify)] {
        let _style = crate::font_style::for_this_thread(style, letters);
        for size in [type_scale::TextSize::Normal, type_scale::TextSize::Large] {
            type_scale::set(size);
            for (w, h) in [(1280, 960), (1440, 1440), (1280, 720), (1920, 1080), (1024, 768), (1728, 1080)] {
                let (drawn, px) = painted(w, h, &k, &d);
                let words: Vec<&str> = drawn.iter().map(|(_, _, s)| s.as_str()).collect();
                for want in [HEADING, "Finished", "14 December 2026", "Time played", "14 h 22 min", "My rating", "Achievements", "38/40", "Game Boy Advance", "Close"] {
                    assert!(words.contains(&want), "{w}x{h} {size:?}: {want} missing in {words:?}");
                }
                assert!(!words.iter().any(|s| s.ends_with('…')), "{w}x{h} {size:?} {style:?}: something is cut short: {words:?}");
                assert!(words.iter().any(|s| s.contains("Minish")), "{w}x{h} {size:?}: the name is shown: {words:?}");
                // Every word of the card inside the card, above the hint bar, none over another.
                let l = layout(w, h);
                let (x0, y0, x1, y1) = (l.panel.0, l.panel.1, l.panel.0 + l.panel.2, l.panel.1 + l.panel.3);
                let inside: Vec<_> = drawn.iter().filter(|(_, _, s)| s != "Close" && s != "A" && !s.contains('/')).collect();
                for (r, _, s) in &inside {
                    assert!(r.0 >= x0 && r.2 <= x1 && r.1 >= y0 && r.3 <= y1, "{w}x{h} {size:?}: {s:?} at {r:?} leaves the card {:?}", l.panel);
                    assert!(r.3 <= crate::kit::content_bottom(h), "{w}x{h} {size:?}: {s:?} runs into the hint bar");
                }
                for (i, (a, _, sa)) in inside.iter().enumerate() {
                    for (b, _, sb) in &inside[i + 1..] {
                        let overlap = a.0 < b.2 && b.0 < a.2 && a.1 < b.3 && b.1 < a.3;
                        assert!(!overlap, "{w}x{h} {size:?}: {sa:?} {a:?} runs into {sb:?} {b:?}");
                    }
                }
                // The gold of the frame, the seal and the heading is there.
                let gold = pal().star & 0xffffff;
                let n = px.iter().filter(|&&p| p & 0xffffff == gold).count();
                assert!(n > 2000, "{w}x{h} {size:?} {style:?}: only {n} gold pixels");
            }
        }
        }
        type_scale::set(type_scale::TextSize::Normal);
    }

    #[test]
    fn a_game_with_nothing_counted_still_gets_a_warm_line() {
        let k = Keepsake { finished: None, played: None, rating: 0, badge: None, ..keepsake() };
        let (drawn, _) = painted(1280, 960, &k, &data("Tetris"));
        let words: Vec<&str> = drawn.iter().map(|(_, _, s)| s.as_str()).collect();
        assert!(words.contains(&NO_FACTS) && words.contains(&HEADING) && words.contains(&"Tetris"), "{words:?}");
        assert!(!words.contains(&"Finished") && !words.contains(&"My rating"), "no empty rows: {words:?}");
    }

    #[test]
    fn its_words_are_translated_in_every_language() {
        let tables = [
            ("de", include_str!("../assets/i18n/de.tsv")), ("es", include_str!("../assets/i18n/es.tsv")),
            ("pt", include_str!("../assets/i18n/pt.tsv")), ("fr", include_str!("../assets/i18n/fr.tsv")),
            ("it", include_str!("../assets/i18n/it.tsv")), ("ja", include_str!("../assets/i18n/ja.tsv")),
            ("ko", include_str!("../assets/i18n/ko.tsv")), ("vi", include_str!("../assets/i18n/vi.tsv")),
            ("zh", include_str!("../assets/i18n/zh.tsv")),
        ];
        for (lang, table) in tables {
            for s in [HEADING, NO_FACTS, "Finished", "Time played", "My rating", "Achievements", "Keepsake", "Close"] {
                let line = table.lines().find_map(|l| l.strip_prefix(s).and_then(|r| r.strip_prefix('\t')));
                assert!(line.is_some_and(|t| !t.trim().is_empty() && !t.contains('\u{2014}') && !t.contains('\u{2013}')), "{lang} has no line for {s:?}");
            }
        }
    }
}
