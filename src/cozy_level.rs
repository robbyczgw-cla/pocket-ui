//! "How cozy should it be?": one page of the first start (after the look) that sets the cozy switches together, instead
//! of each new touch hiding in Settings (0.6 brings many of them). Three levels:
//!
//! - **Plain**: Quick starts, none of the cozy extras that are seen or heard (sounds of the cases, light by time of day,
//!   the evening TV glow, decorations, stickers, printed discs, playful cases, sealed new games, the old-TV switch-on and
//!   switch-off, the handhelds' switch-on and power lights). What informs stays (game connections, progress from saves, Rediscover).
//! - **Cozy**: as pocket-ui ships: Cozy starts, every extra on except the TV that plays a game (it costs power), the
//!   shelf tidy.
//! - **Everything**: Cozy, every extra on (the cabinet's TV playing games too).
//!
//! The lived-in shelf is off in every level (a messy shelf is a choice of its own, Settings › Look ›
//! Lived-in shelf only).
//!
//! Every switch stays in Settings on its own (Look › Cozy extras, Look › Game start animation);
//! the page only sets them together, once. The level the switches stand at now is `of`, so the page opens on it.
//!
//! New 0.6 touches join here as they land on main (shelf space, RomM, photo album off, the ritual's switches): one line in
//! `apply` and `of` each, and their word in `includes`.

use crate::cozy_extras::{Extra, Extras};
use crate::settings::Animations;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CozyLevel {
    Plain,
    Cozy,
    Everything,
}

/// The page's title and the sentence under it.
pub const TITLE: &str = "How cozy should it be?";
/// The row under the levels while the switches are a mix of the player's own (`CozyLevel::of` is None): selected as the
/// page opens, A on it keeps every switch as it is (A pressed through the first start, run again,
/// never overwrites a setting).
pub const AS_NOW: &str = "As now";
pub const AS_NOW_LINE: &str = "Every touch stays as you set it.";
pub const SENTENCE: &str = "One choice for all the little touches. Each one stays in Settings › Look.";

/// The extras that are only seen or heard (Plain leaves them out); the others inform and stay on in every level.
/// The Window is not among them: it is taken off for 0.6 (`Extra::built`), and a level leaves a choice made for it alone.
/// Nor are Trophies: off until the player switches them on themselves (0.9: nothing new starts by itself, not even with
/// "Everything"). Nor are Shelf props: the player's own pictures, which no level puts away. Nor are Letter tabs: an
/// alphabetical navigation aid on large shelves that keeps its own switch.
const SEEN_OR_HEARD: [Extra; 14] = [
    Extra::CaseSounds,
    Extra::CrtOn,
    Extra::CabinetTv,
    Extra::Stickers,
    Extra::PrintedDiscs,
    Extra::TimeOfDayLight,
    Extra::Decorations,
    Extra::Playful,
    Extra::ShrinkWrap,
    Extra::TvPlaysGame,
    Extra::CrtOff,
    Extra::EveningGlow,
    Extra::HandheldOn,
    Extra::PowerLights,
];

/// What a level sets: the start's animation, the lived-in shelf and the cozy extras.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cozy {
    pub animations: Animations,
    pub lived_in: bool,
    pub extras: Extras,
}

impl CozyLevel {
    pub const ALL: [CozyLevel; 3] = [CozyLevel::Plain, CozyLevel::Cozy, CozyLevel::Everything];

    pub fn name(self) -> &'static str {
        match self {
            CozyLevel::Plain => "Plain",
            CozyLevel::Cozy => "Cozy",
            CozyLevel::Everything => "Everything",
        }
    }

    pub fn blurb(self) -> &'static str {
        match self {
            CozyLevel::Plain => "Quick starts, no sounds or decorations: just your games.",
            CozyLevel::Cozy => "Cases open, games go in with a sound, the room follows the day.",
            CozyLevel::Everything => "All of it, plus a TV in the Cabinet that plays new games.",
        }
    }

    /// What it brings, in the touches' own names, for the line under the rows: the new ones first, so they are seen.
    pub fn includes(self) -> &'static str {
        match self {
            CozyLevel::Plain => "Nothing extra. Game connections and progress from your saves stay on.",
            CozyLevel::Cozy => "Light by time of day, a warm TV glow after dark, case sounds, stickers, printed discs, sealed new games, an old TV switching on and off.",
            CozyLevel::Everything => "Cozy's touches, plus the Cabinet's TV playing games you haven't tried (uses more power).",
        }
    }

    /// The switches of this level, the others of `extras` as they are.
    pub fn apply(self, extras: Extras) -> Cozy {
        let mut x = extras;
        for e in SEEN_OR_HEARD {
            let on = match self {
                CozyLevel::Plain => false,
                CozyLevel::Cozy => e != Extra::TvPlaysGame,
                CozyLevel::Everything => true,
            };
            x.set(e, on);
        }
        // Playful cases follow the start's animation unless the level turns them off (`Extras::playful_animations`).
        if self != CozyLevel::Plain {
            x.playful_animations = None;
        }
        Cozy {
            animations: if self == CozyLevel::Plain { Animations::Quick } else { Animations::Cozy },
            // Never by a level: only Settings › Look › Lived-in shelf turns it on.
            lived_in: false,
            extras: x,
        }
    }

    /// The level the switches stand at exactly, else None (the player's own mix).
    pub fn of(now: &Cozy) -> Option<CozyLevel> {
        // By what each extra reads as (`Extras::get`): Playful following Animations counts as the value it follows.
        let same = |a: &Cozy, b: &Cozy| a.animations == b.animations && a.lived_in == b.lived_in && Extra::ALL.iter().all(|e| a.extras.get(*e) == b.extras.get(*e));
        CozyLevel::ALL.into_iter().find(|l| same(&l.apply(now.extras), now))
    }

    /// The row the page opens on: the level the switches stand at; a mix of the player's own, the "As now" row after the
    /// levels (`AS_NOW`), so A as the page opens changes nothing.
    pub fn start_row(now: &Cozy) -> usize {
        CozyLevel::of(now).and_then(|l| CozyLevel::ALL.iter().position(|x| *x == l)).unwrap_or(CozyLevel::ALL.len())
    }
}

// ---- the page ---------------------------------------------------------------------------------------------------------

use crate::features::Hits;
use crate::gfx::Canvas;
use crate::touch::Area;
use crate::palette::{pal, MARGIN};
use crate::text::{Face, Text};

/// The page, `sel` the selected row: the title, its sentence, a row a level (name and line), "As now" after them while
/// `as_now` (a mix of the player's own), and what the selected level brings. Rows as "How do you like to play?" has them
/// (`features::paint_profiles`), so the two read as one family.
/// `extra_h`: the height of a row the caller paints under the page (the first start's Seasons row; 0 for none). It stands
/// where three lines of what a level brings would end, the same place whichever level is chosen, and never lower than the
/// hint bar allows; the level's lines stay above it. Returns the hits and that row's top.
pub fn paint(c: &mut Canvas, text: &mut Text, sel: usize, as_now: bool, extra_h: i32) -> (Hits, i32) {
    c.clear(pal().void);
    let mut hits = Hits { sel, ..Default::default() };
    let short = crate::kit::short_screen(c.h);
    // On a short screen the title stands under the first start's top right (L2 Aa and the dots, `Setup::paint_step_count`),
    // not beside it; every word whole in the column's full width, the sentence on two lines where it needs them.
    let (head, pitch, row_h) = if short && c.h < 768 { (120, 90, 82) } else if short { (128, 96, 86) } else { (140, 136, 118) };
    // Large text grows the name and the line: the row grows with them, so the name never touches the row's top.
    let extra = crate::type_scale::grow(46) / 2 + crate::type_scale::grow(24);
    let (pitch, row_h) = (pitch + extra, row_h + extra);
    let full = c.w - 2 * MARGIN;
    let (px, title) = text.fit_sizes(Face::Title, &[67, 60, 54, 46], TITLE, full);
    // Keep the title clear of the first start's top-right strip (L2 Aa + dots, `Setup::paint_step_count`) even in Large text.
    let head = head.max(crate::setup::STEP_COUNT_BOTTOM + 6 + crate::type_scale::px(px) as i32 * 3 / 4);
    text.draw(c, Face::Title, px, MARGIN, head, pal().chalk, &title);
    let mut y = head + if short { 36 } else { 52 };
    for l in text.wrap_prose_at_most(Face::Body, 25, SENTENCE, full, 2) {
        text.draw(c, Face::Body, 25, MARGIN, y, pal().dust, &l);
        y += crate::type_scale::line(25, 8);
    }
    let first = y + if short { 6 } else { 24 };
    let rows: Vec<(&str, &str)> = CozyLevel::ALL.iter().map(|l| (l.name(), l.blurb())).chain(as_now.then_some((AS_NOW, AS_NOW_LINE))).collect();
    // Four rows (a mix of one's own): each row its name only, as tall as the three rows were together; the selected row's
    // line comes under them (Large text on 1280x720 ran the fourth full row into the hint bar).
    let (row_h, pitch) = if as_now {
        let pitch = pitch * 3 / 4;
        (pitch - (pitch - row_h).max(6), pitch)
    } else {
        (row_h, pitch)
    };
    // The caller's row under the page (`extra_h`) is kept first: where the levels and it would not fit above the hint bar
    // (the Smart Pro in Large text), the levels stand closer and get lower, never under it.
    let gap = if short { 12 } else { 30 };
    let mut names_only = as_now;
    // Rows lower than a name's usual height needs (`least` below): names a size smaller.
    let mut squeezed = false;
    let (row_h, pitch) = if extra_h > 0 {
        // Two lines of what the chosen level brings stay between the levels and that row (with only the
        // levels reserved, the lines were cut with "…" on the Brick).
        let lines = 2 * crate::type_scale::line(24, 8) + 24;
        let room = crate::kit::hint_bar_top(c.h) - 8 - extra_h - 12 - gap - first - lines;
        let n = rows.len().max(1) as i32;
        let most = room / n;
        if pitch > most {
            // Rows lower than their name and line need show their names only, as the four rows of "As now" do (the chosen
            // level's lines come under them); a row's line ran into its name (Brick in Large).
            names_only = true;
            // Where even rows of names don't fit with those two lines kept, the lines give way (they are whole or not at
            // all, below): the rows never reach into the row under them (nightly 06.12.2026: the four rows of "As now" ran
            // 31 px into Seasons in your room, 1280x720 in Large text).
            let floor = crate::type_scale::row(56, 46) + 6;
            // Never lower than a name of the smallest size below needs (an unusual canvas).
            let least = crate::type_scale::px(34) as i32 + 18;
            // The lowest the rows may reach: 8 px above that row at its lowest (`extra_top`), a row's 6-px gap under it.
            let fits = (crate::kit::hint_bar_top(c.h) - 8 - extra_h - 8 - first + 6) / n;
            let pitch = if most >= floor { most } else { floor.min(fits).max(least) };
            squeezed = pitch < floor;
            (pitch - 6, pitch)
        } else {
            (row_h, pitch)
        }
    } else {
        (row_h, pitch)
    };
    for (i, &(name, line)) in rows.iter().enumerate() {
        let y = first + i as i32 * pitch;
        let selected = i == sel;
        c.rect(MARGIN, y, full, row_h, if selected { pal().label } else { pal().spine });
        if selected {
            crate::game_card::lift_shadow(c, MARGIN, y + row_h, full, pal().t);
        }
        let (fg, dim) = if selected { (pal().ink, pal().label_dust) } else { (pal().chalk, pal().dust) };
        if names_only {
            // In a row lower than the name's size needs, a size smaller: its capitals stay inside the row.
            let sizes: Vec<u32> = if squeezed {
                [46u32, 40, 34].into_iter().filter(|&p| p == 34 || crate::type_scale::px(p) as i32 * 3 / 4 + 8 <= row_h * 70 / 100).collect()
            } else {
                vec![46, 40]
            };
            let (npx, shown) = text.fit_sizes(Face::Title, &sizes, name, full - 56);
            text.draw(c, Face::Title, npx, MARGIN + 28, y + row_h * 70 / 100, fg, &shown);
        } else {
            text.draw(c, Face::Title, 46, MARGIN + 28, y + (row_h - extra) * 50 / 112 + extra / 2, fg, name);
            let (bpx, blurb) = text.fit_sizes(Face::Body, &[24, 22, 20], line, full - 56);
            text.draw(c, Face::Body, bpx, MARGIN + 28, y + row_h * 90 / 112 + crate::type_scale::grow(24), dim, &blurb);
        }
        hits.choices.push((Area::new(MARGIN, y, full, row_h), i));
        crate::nav_probe::row(c, (MARGIN, y, full, row_h));
        if selected {
            crate::nav_probe::focus(c, (MARGIN, y, full, row_h));
        }
    }
    // What the selected level brings, in three lines at most above the hint bar (Large text in German needs them): whole,
    // a size smaller where it would not fit. The lines that ran under the bar were left out, the sentence broken off with
    // no sign of it ("…Spiele in Folie, alter", German in Large on the Brick). With four rows the selected
    // row's own line first ("As now" says only that), then a level's lines where they fit whole.
    let mut y = first + rows.len() as i32 * pitch + gap;
    let extra_top = if extra_h > 0 { (y + 3 * crate::type_scale::line(24, 8) + 24 + 20).min(crate::kit::hint_bar_top(c.h) - 8 - extra_h) } else { crate::kit::hint_bar_top(c.h) };
    let bottom = if extra_h > 0 { extra_top - 12 } else { crate::kit::hint_bar_top(c.h) - 8 };
    if as_now {
        let line = rows.get(sel).map_or("", |r| r.1);
        let lines = text.wrap_prose_at_most(Face::Body, 24, line, full, 2);
        let step = crate::type_scale::line(24, 8);
        // Only lines that end above the room's bottom (the caller's row under them on a short screen).
        for l in &lines {
            if y + 24 + step / 3 > bottom {
                break;
            }
            text.draw(c, Face::Body, 24, MARGIN, y + 24, pal().chalk, l);
            y += step;
        }
    }
    let Some(level) = CozyLevel::ALL.get(sel) else { return (hits, extra_top) };
    let (px, lines) = includes_lines(text, level.includes(), full, bottom - y);
    // Whole or not at all where the page has more than the three levels (As now, the caller's row under them): the level
    // is named in its row, and a sentence broken off with "…" says less than none.
    if (as_now || extra_h > 0) && lines.last().is_none_or(|l| l.ends_with('…')) {
        return (hits, extra_top);
    }
    let step = crate::type_scale::line(px, 8);
    for (i, l) in lines.iter().enumerate() {
        text.draw(c, Face::Body, px, MARGIN, y + i as i32 * step + 24, pal().chalk, l);
    }
    (hits, extra_top)
}

/// What a level brings, `room` pixels high and `width` wide: the largest of the sizes at which it is whole in three lines at
/// most, each line a step of its size high; where none is, the smallest, its last line cut short with "…".
fn includes_lines(text: &mut Text, s: &str, width: i32, room: i32) -> (u32, Vec<String>) {
    let fits = |px: u32| (room / crate::type_scale::line(px, 8)).clamp(0, 3) as usize;
    for px in [24, 22, 20] {
        let lines = text.wrap_prose(Face::Body, px, s, width);
        if lines.len() <= fits(px) {
            return (px, lines);
        }
    }
    (20, text.wrap_prose_at_most(Face::Body, 20, s, width, fits(20)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shipped() -> Cozy {
        Cozy { animations: Animations::Cozy, lived_in: false, extras: Extras::default() }
    }

    #[test]
    fn each_level_sets_the_cozy_switches_together_and_is_read_back() {
        let plain = CozyLevel::Plain.apply(Extras::default());
        assert_eq!(plain.animations, Animations::Quick);
        assert!(!plain.lived_in);
        for e in SEEN_OR_HEARD {
            assert!(!plain.extras.get(e), "{e:?} off in Plain");
        }
        // What informs stays in every level.
        for e in [Extra::Connections, Extra::ProgressFromSaves, Extra::Rediscover] {
            for l in CozyLevel::ALL {
                assert!(l.apply(Extras::default()).extras.get(e), "{l:?} keeps {e:?}");
            }
        }
        let cozy = CozyLevel::Cozy.apply(Extras::default());
        assert_eq!(cozy.animations, Animations::Cozy);
        assert!(cozy.extras.get(Extra::EveningGlow) && cozy.extras.get(Extra::CrtOff) && !cozy.extras.get(Extra::TvPlaysGame) && !cozy.lived_in);
        let all = CozyLevel::Everything.apply(Extras::default());
        assert!(all.extras.get(Extra::TvPlaysGame) && all.extras.get(Extra::EveningGlow));
        // The messy shelf is no level's, not even Everything's.
        for l in CozyLevel::ALL {
            assert!(!l.apply(Extras::default()).lived_in, "{l:?} leaves the lived-in shelf off");
        }
        for l in CozyLevel::ALL {
            assert_eq!(CozyLevel::of(&l.apply(Extras::default())), Some(l), "{l:?} is read back");
        }
    }

    /// A new device stands at Cozy (the page opens there); a mix of the player's own opens there too and is no level.
    /// The page says only what a level really switches (19.11.2026: Cozy still promised the Window after it was taken off
    /// for 0.6): no extra that isn't built is named or set, and every seen-or-heard extra that is built is one a level sets.
    #[test]
    fn the_levels_name_and_set_only_extras_that_are_there() {
        for e in Extra::ALL.into_iter().filter(|e| !e.built()) {
            assert!(!SEEN_OR_HEARD.contains(&e), "{e:?} is not built: no level sets it");
            let word = e.label().to_lowercase();
            for l in CozyLevel::ALL {
                for line in [l.blurb(), l.includes()] {
                    assert!(!line.to_lowercase().contains(&word), "{l:?} names {e:?}, which isn't there: {line}");
                }
            }
            // A choice made for it before stays as it was, whatever the level.
            let mut x = Extras::default();
            x.set(e, false);
            for l in CozyLevel::ALL {
                assert!(!l.apply(x).extras.get(e), "{l:?} leaves {e:?} alone");
            }
        }
        // Trophies and Desk charge mode too: only the player's own switch turns them on (`SEEN_OR_HEARD`). Shelf props
        // are the player's own pictures, and Letter tabs are a large-shelf index aid: only their own switch toggles them.
        let informs = [Extra::Connections, Extra::Rediscover, Extra::ProgressFromSaves, Extra::Trophies, Extra::DeskCharge, Extra::ShelfProps, Extra::LetterTabs];
        for e in Extra::ALL.into_iter().filter(|e| e.built() && !informs.contains(e)) {
            assert!(SEEN_OR_HEARD.contains(&e), "{e:?} is seen or heard: the levels set it");
        }
    }

    #[test]
    fn a_new_device_is_cozy_and_a_mix_of_ones_own_opens_on_as_now() {
        assert_eq!(CozyLevel::of(&shipped()), Some(CozyLevel::Cozy));
        let mut mix = shipped();
        mix.extras.set(Extra::EveningGlow, false);
        assert_eq!(CozyLevel::of(&mix), None);
        assert_eq!(CozyLevel::start_row(&mix), CozyLevel::ALL.len(), "a mix of one's own opens on As now");
        assert_eq!(CozyLevel::start_row(&shipped()), 1, "a new device on Cozy");
        let quick = Cozy { animations: Animations::Quick, ..shipped() };
        assert_eq!(CozyLevel::of(&quick), None, "Quick with every extra on is the player's own");
    }

    #[test]
    fn every_word_of_the_page_is_translated() {
        let mut words = vec![TITLE, SENTENCE, AS_NOW, AS_NOW_LINE];
        for l in CozyLevel::ALL {
            words.extend([l.name(), l.blurb(), l.includes()]);
        }
        for lang in crate::i18n::Lang::ALL.into_iter().filter(|l| *l != crate::i18n::Lang::En && l.complete()) {
            for w in &words {
                assert_ne!(&crate::i18n::tr_in(lang, w), w, "{lang:?}: {w}");
            }
        }
    }
}
