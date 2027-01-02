//! The update tour (0.9.0): what is new since the version last seen, once after an update, over the shelf, in a few
//! short pages ("one consistent tour, short, skippable, nothing
//! switches on silently").
//!
//! It reads only the feature registry (`features::FEATURES`, docs/dev/tour.md): a feature with a switch or several values
//! is a *choice*, one without is a line on "Also new". The news named in `CARDS` come first, one to a page with its
//! picture; those pages are apart from the three below.
//!
//! 1. **The showpiece**: the first choice (the one named in `SHOWPIECE` when it is new, else the newest), its preview large,
//!    its values as pills, a line for the value chosen.
//! 2. **More choices**: the next two choices as rows, each with a small preview.
//! 3. **Also new**: up to `MAX_ALSO` lines, title and what it does; choices that didn't fit come here as lines too.
//!
//! A page without anything is left out, so the tour is never an empty page. Every choice starts on what is set, A only
//! goes on, Left/Right change the choice in focus (at once, as a Settings row does), B and START close the tour. The App
//! takes the switches as each Settings page saves them (`App::adopt_switches`).

use std::collections::HashMap;

use crate::features::{self, Feature, Hits, Out, Switches, FEATURES};
use crate::gfx::Canvas;
use crate::image::Image;
use crate::pad::Button;
use crate::palette::*;
use crate::text::{Face, Text};
use crate::touch::Area;

/// The feature shown large on the first page when it is among the new ones, in priority order.
pub const SHOWPIECE: &[&str] = &["look_100", "pocket_tv_100", "while_playing", "headphone_pause", "companion", "lower_screen", "tv_played", "seasons"];

/// Choices of the registry the tour names as a line only: ScreenScraper is switched on with what it sends in view, on its
/// own page (Settings › Games › Box art & downloads, the first start's Your games).
pub const LINE_ONLY: &[&str] = &["screenscraper"];

/// Choices whose preview is the player's own Home with the value chosen, painted by the App (`App::tour_live_preview`),
/// not a picture of the registry: Your look shows that Home in the look chosen; Seasons shows exactly what the shelf will show, in the look, style and library in use
/// (on the Mini V2: "the Seasons preview doesn't go along correctly": it showed the decorated sample
/// cabinet for Off, Lights only and On alike). Without the App's picture (a look Seasons doesn't decorate) the registry's.
pub const LIVE: &[&str] = &["look_100", "seasons"];

/// Choices whose picture shows the value chosen, painted here (`value_picture` / direct adaptive painter): Room
/// companion's pet, While playing's three lower-screen modes, Headphone pause's On/Off state, Pocket TV's three modes, and
/// Your look where the App has no picture of Home.
pub const BY_VALUE: &[&str] = &["look_100", "pocket_tv_100", "companion", "while_playing", "headphone_pause"];

/// Choices painted directly into the available preview rectangle at native pixels (proportional to every screen
/// aspect ratio instead of fixed to 620x540).
pub fn adaptive_preview(id: &str) -> bool {
    matches!(id, "while_playing" | "headphone_pause")
}

/// What a dual-screen handheld's lower display shows live while the update tour is open above.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LowerTourPreview {
    /// Focused on "While playing": live lower-screen preview matching the currently chosen `LowerPlayMode`.
    WhilePlaying(crate::lower_deck::LowerPlayMode),
    /// Focused on another update-tour card (e.g. "Headphone pause", "Also new", "Lower screen"): a calm matching
    /// companion view so the lower panel never shows a stale shelf game underneath.
    Companion {
        version: String,
        feature_id: Option<&'static str>,
        title: &'static str,
        detail: Option<&'static str>,
        enabled: Option<bool>,
        step: usize,
        total: usize,
    },
}

/// The news of 1.1 that get a card of their own, the most important first: a picture, the name and one line. The ones
/// a device does not have are left out, and the next move up.
pub const CARDS: &[&str] = &["night_express_110", "pocket_media_110", "lens_110", "box_art_110", "saturn_cheats_110", "restart_110", "fast_forward_110", "box_backs_110", "romm_110"];
/// At most this many cards; the rest of `CARDS` is left out.
pub const MAX_CARDS: usize = 6;

/// At most this many choices (one large, two as rows).
pub const MAX_CHOICES: usize = 3;
/// At most this many lines on "Also new".
pub const MAX_ALSO: usize = 6;

/// What each value of a choice does, one short line under its pills, by feature id (the values' order).
pub const VALUE_LINES: &[(&str, &[&str])] = &[
    (
        "look_100",
        &[
            "Cases lined up on a wooden shelf. Up and Down switch consoles.",
            "Games lined up on a shelf, showing the selected game's box art.",
            "One big case at a time, zero clutter.",
            "List on the left, details on the right.",
        ],
    ),
    ("pocket_tv_100", &["Your handheld sleeps as usual.", "Starts when idle on the charger.", "Starts when idle, on battery for a short while too."]),
    ("lower_screen", &["The lower screen stays dark.", "Shows the game's console and cartridge below, and both DS screens.", "Shows the selected game's box below, to turn with your finger.", "Shows the selected game's achievements."]),
    ("tv_played", &["Shows your saved screenshot on the cabinet TV.", "Shows gameplay previews on the cabinet TV, like unplayed games."]),
    ("seasons", &["Your room stays as it is.", "Only the warm lights, no decorations.", "Lights, a wreath and candles for the season."]),
    ("text_size", &["The size the menus were made for.", "Bigger menus and game info, easier to read."]),
    (
        "companion",
        &[
            "No pet. Your plants, lamps and candles stay.",
            "A tabby cat naps on your Firefly shelves and desk.",
            "A Jack Russell naps on your Firefly shelves and desk.",
            "A Maltese naps on your Firefly shelves and desk.",
        ],
    ),
    ("firefly", &["Your theme stays as it is.", "Cherry wood shelves by a lake full of fireflies."]),
    ("desk_charge_mode", &["Your shelf stays as it is while charging.", "While charging idle on the shelf, shows a dark desk clock with battery and your last game."]),
    (
        "while_playing",
        &[
            "The lower screen stays dark while you play.",
            "Four save slots with pictures, Fast-forward, Screenshot, Mute and Screen off.",
            "Read the game's manual, map, box back and notes while you play.",
        ],
    ),
    ("headphone_pause", &["Your game keeps playing if headphones disconnect.", "Mutes and pauses right away when headphones disconnect."]),
];

/// The picture of choice `f` with value `v` (`BY_VALUE`) at the design size, or None to show the registry's.
pub fn value_picture(f: &Feature, v: usize, light: bool) -> Option<Image> {
    if !BY_VALUE.contains(&f.id) {
        return None;
    }
    let (w, h) = features::SCREEN;
    let mut px = vec![0u32; (w * h) as usize];
    match f.id {
        "look_100" => {
            let theme = *crate::look_settings::Theme::ALL.get(v)?;
            let mut text = Text::builtin();
            crate::palette::scoped(if light { 255 } else { 0 }, || {
                let mut c = Canvas::new(&mut px, w, h);
                crate::feature_previews::look_choice_with(&mut c, &mut text, theme);
            });
        }
        "pocket_tv_100" => {
            let mode = *crate::pocket_tv::Mode::ALL.get(v)?;
            let mut text = Text::builtin();
            crate::palette::scoped(if light { 255 } else { 0 }, || {
                let mut c = Canvas::new(&mut px, w, h);
                crate::feature_previews::pocket_tv_with(&mut c, &mut text, mode);
            });
        }
        "companion" => {
            let pet = crate::room_props::Pet::CHOICES.get(v)?.animal();
            crate::palette::scoped(if light { 255 } else { 0 }, || {
                let mut c = Canvas::new(&mut px, w, h);
                crate::feature_previews::companion_with(&mut c, pet);
            });
        }
        "while_playing" => {
            let mode = *crate::lower_deck::LowerPlayMode::ALL.get(v)?;
            let mut text = Text::builtin();
            crate::palette::scoped(if light { 255 } else { 0 }, || {
                let mut c = Canvas::new(&mut px, w, h);
                crate::feature_previews::while_playing_in(&mut c, &mut text, (0, 0, w as i32, h as i32), mode);
            });
        }
        "headphone_pause" => {
            let mut text = Text::builtin();
            crate::palette::scoped(if light { 255 } else { 0 }, || {
                let mut c = Canvas::new(&mut px, w, h);
                crate::feature_previews::headphone_pause_in(&mut c, &mut text, (0, 0, w as i32, h as i32), v != 0);
            });
        }
        _ => return None,
    }
    Some(Image { w, h, px })
}

/// Computes the preview rectangle `(x, y, w, h)` for `paint_big` inside a `cw`-wide canvas between `top` and
/// `limit - under`. Adaptive previews (`while_playing`, `headphone_pause`) expand proportionally to fill wide
/// screens (1920x1080, 1280x720) cleanly instead of shrinking into a 620:540 postage stamp.
pub fn big_preview_rect(cw: i32, top: i32, limit: i32, under: i32, id: &str) -> (i32, i32, i32, i32) {
    let w = cw - 2 * MARGIN;
    let room_h = limit - under - top;
    if room_h < 120 || w < 120 {
        return (0, 0, 0, 0);
    }
    let (pw, ph) = if adaptive_preview(id) {
        let ph = room_h.min(w * 3 / 4);
        let pw = w.min((ph as f32 * 3.15).round() as i32);
        (pw, ph)
    } else {
        let (pw, ph) = if w * 540 > room_h * 620 { (room_h * 620 / 540, room_h) } else { (w, w * 540 / 620) };
        if id == "text_size" && ph > 0 {
            (w.min(pw * 3 / 2), ph.min(w * 2 / 5).max(120))
        } else {
            (pw, ph)
        }
    };
    let spare = (limit - under - top - ph).max(0);
    let py = top + spare / 3;
    let px = MARGIN + (w - pw) / 2;
    (px, py, pw, ph)
}

/// One page of the tour.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Page {
    /// One piece of news (`CARDS`): its picture, name and line.
    Card(usize),
    /// A choice with its preview large.
    Big(usize),
    /// One or two choices as rows.
    Pair(Vec<usize>),
    /// Lines, no choice.
    Also(Vec<usize>),
}

/// Whether a feature is a choice in the tour (a switch or several values, not `LINE_ONLY`).
pub fn is_choice(f: &Feature) -> bool {
    (f.switch.is_some() || f.values.is_some()) && !LINE_ONLY.contains(&f.id)
}

/// The pages for the features due (`features::due_all`, newest first), never an empty one: the cards first (`CARDS`, at
/// most `MAX_CARDS`), then at most three pages for everything else.
pub fn pages(due: &[usize]) -> Vec<Page> {
    // Each feature once, registry indices only.
    let mut due_once: Vec<usize> = Vec::new();
    for &i in due {
        if i < FEATURES.len() && !due_once.contains(&i) {
            due_once.push(i);
        }
    }
    let mut out: Vec<Page> = CARDS.iter().filter_map(|id| due_once.iter().copied().find(|&i| FEATURES[i].id == *id)).take(MAX_CARDS).map(Page::Card).collect();
    due_once.retain(|&i| !CARDS.contains(&FEATURES[i].id));
    out.extend(grouped(&due_once));
    out
}

/// The pages of what has no card of its own: never more than three.
fn grouped(due: &[usize]) -> Vec<Page> {
    let mut choices: Vec<usize> = due.iter().copied().filter(|i| is_choice(&FEATURES[*i])).collect();
    if let Some(p) = SHOWPIECE.iter().find_map(|id| choices.iter().position(|i| FEATURES[*i].id == *id)) {
        let s = choices.remove(p);
        choices.insert(0, s);
    }
    let spill: Vec<usize> = choices.split_off(choices.len().min(MAX_CHOICES));
    let mut also: Vec<usize> = due.iter().copied().filter(|i| !is_choice(&FEATURES[*i])).collect();
    also.extend(spill);
    // When the whole update is news, use the space normally reserved for choices.
    // Three items leave room for their descriptions even on a small square panel.
    if choices.is_empty() && also.len() > MAX_ALSO {
        return also.chunks(3).take(3).map(|rows| Page::Also(rows.to_vec())).collect();
    }
    also.truncate(MAX_ALSO);
    let mut out = Vec::new();
    if let Some(first) = choices.first() {
        out.push(Page::Big(*first));
    }
    if choices.len() > 1 {
        out.push(Page::Pair(choices[1..].to_vec()));
    }
    if !also.is_empty() {
        out.push(Page::Also(also));
    }
    out
}

/// The names of a choice's values, the start value first: a switch is Off, On.
pub fn names(f: &Feature) -> Vec<&'static str> {
    match (f.values, f.switch) {
        (Some(v), _) => v.names.to_vec(),
        (None, Some(_)) => vec!["Off", "On"],
        _ => Vec::new(),
    }
}

/// Label the static preview only when it shows a different value from the selected one.
fn preview_label(f: &Feature, selected: usize) -> Option<&'static str> {
    if BY_VALUE.contains(&f.id) {
        return None;
    }
    match (f.values, f.switch) {
        (Some(v), _) => {
            let shown = v.preview_value?;
            v.names.get(shown).copied().filter(|_| shown != selected)
        }
        (None, Some(_)) if selected == 0 => Some("On"),
        _ => None,
    }
}

/// The value a choice stands at (a switch: 1 when on).
pub fn value(f: &Feature, s: &Switches) -> usize {
    match (f.values, f.switch) {
        (Some(v), _) => (v.get)(s).min(v.names.len().saturating_sub(1)),
        (None, Some(w)) => usize::from((w.get)(s)),
        _ => 0,
    }
}

pub fn set_value(f: &Feature, s: &mut Switches, i: usize) {
    // A value the choice doesn't have is ignored (never Off by accident).
    if i >= names(f).len() {
        return;
    }
    match (f.values, f.switch) {
        (Some(v), _) => (v.set)(s, i),
        (None, Some(w)) => (w.set)(s, i == 1),
        _ => {}
    }
}

/// The line under a choice's pills for the value chosen (`VALUE_LINES`), if it has one.
pub fn value_line(f: &Feature, i: usize) -> Option<&'static str> {
    VALUE_LINES.iter().find(|(id, _)| *id == f.id).and_then(|(_, l)| l.get(i).copied())
}

pub struct UpdateTour {
    pub version: String,
    pages: Vec<Page>,
    at: usize,
    /// The row in focus on a page of two choices.
    row: usize,
    pub switches: Switches,
    changed: bool,
    /// The previews painted so far: (feature, value shown, light, width, height); a registry picture's value is
    /// `usize::MAX` (it shows the feature on whatever is chosen).
    previews: HashMap<(usize, usize, bool, i32, i32), Image>,
    /// The App's pictures of a `LIVE` choice at the screen's size, by (feature, value, light): `None` where the App has
    /// none (the registry's picture is shown).
    live: HashMap<(usize, usize, bool), Option<Image>>,
    /// What the App's pictures were painted from (`live_for`): the library, the screen, the look and its type.
    live_stamp: u64,
}

impl UpdateTour {
    /// The tour of `due` (registry indices, newest first); None when there is nothing to show.
    pub fn new(version: &str, due: &[usize], switches: Switches) -> Option<UpdateTour> {
        let pages = pages(due);
        (!pages.is_empty()).then(|| UpdateTour { version: version.to_string(), pages, at: 0, row: 0, switches, changed: false, previews: HashMap::new(), live: HashMap::new(), live_stamp: 0 })
    }

    pub fn pages(&self) -> &[Page] {
        &self.pages
    }

    pub fn at(&self) -> usize {
        self.at
    }

    /// The choice in focus: the large one, or the row in focus.
    fn focus(&self) -> Option<usize> {
        match self.pages.get(self.at)? {
            Page::Big(i) => Some(*i),
            Page::Pair(l) => l.get(self.row).copied(),
            Page::Card(_) | Page::Also(_) => None,
        }
    }

    /// The switches after a change, once.
    pub fn take_switches(&mut self) -> Option<Switches> {
        std::mem::take(&mut self.changed).then(|| self.switches.clone())
    }

    /// What a dual-screen handheld's lower display should show live for the currently focused tour page and choice.
    pub fn lower_preview(&self) -> LowerTourPreview {
        let total = self.pages.len();
        let step = self.at.min(total.saturating_sub(1));
        if let Some(i) = self.focus() {
            let f = &FEATURES[i];
            if f.id == "while_playing" {
                return LowerTourPreview::WhilePlaying(self.switches.lower_play);
            }
            let now = value(f, &self.switches);
            let enabled = (f.id == "headphone_pause").then_some(now != 0);
            return LowerTourPreview::Companion {
                version: self.version.clone(),
                feature_id: Some(f.id),
                title: f.title,
                detail: value_line(f, now),
                enabled,
                step,
                total,
            };
        }
        let card = match self.pages.get(self.at) {
            Some(Page::Card(i)) => Some(&FEATURES[*i]),
            _ => None,
        };
        LowerTourPreview::Companion {
            version: self.version.clone(),
            feature_id: card.map(|f| f.id),
            title: card.map_or("Also new", |f| f.title),
            detail: None,
            enabled: None,
            step,
            total,
        }
    }

    /// What the screen shows, for the App's redraw check.
    pub fn mark(&self) -> (usize, usize, usize) {
        let values = self.focus().map(|i| value(&FEATURES[i], &self.switches)).unwrap_or(0);
        (self.at, self.row << 8 | values, 0)
    }

    /// One step of the value in focus, `right` up; the ends stay (no wrap: Off is never one press from On).
    fn step(&mut self, right: bool) {
        let Some(i) = self.focus() else { return };
        let f = &FEATURES[i];
        let (now, n) = (value(f, &self.switches), names(f).len());
        let to = if right { (now + 1).min(n.saturating_sub(1)) } else { now.saturating_sub(1) };
        if to != now {
            set_value(f, &mut self.switches, to);
            self.changed = true;
            // Another choice (Text size, Trophies) changes the Home the App's pictures show: made again when next shown.
            if !LIVE.contains(&f.id) {
                self.live.clear();
                self.previews.retain(|k, _| k.1 == usize::MAX);
            }
            // A theme changes every picture's colours: all painted again.
            if f.id == "firefly" {
                self.previews.clear();
            }
        }
    }

    pub fn press(&mut self, b: Button) -> Out {
        let rows = match self.pages.get(self.at) {
            Some(Page::Pair(l)) => l.len(),
            _ => 0,
        };
        match b {
            Button::Left => self.step(false),
            Button::Right => self.step(true),
            Button::Up if rows > 0 => self.row = self.row.saturating_sub(1),
            Button::Down if rows > 0 => self.row = (self.row + 1).min(rows - 1),
            // On: nothing changes with A (clicking through never switches anything).
            Button::East => {
                if self.at + 1 >= self.pages.len() {
                    return Out::Done;
                }
                self.at += 1;
                self.row = 0;
            }
            // B: back a page; on the first it skips the tour, as START does on every page.
            Button::South if self.at > 0 => {
                self.at -= 1;
                self.row = 0;
            }
            Button::South | Button::Start => return Out::Done,
            _ => {}
        }
        Out::Stay
    }

    /// The `LIVE` choices on the page now whose picture for the value chosen the App has not given yet (`give_live`):
    /// (feature, value). Asked before every frame, so the picture changes in the frame the choice does.
    pub fn wants_live(&self) -> Vec<(usize, usize)> {
        let light = pal().is_light();
        let on_page: Vec<usize> = match self.pages.get(self.at) {
            Some(Page::Big(i)) => vec![*i],
            Some(Page::Pair(l)) => l.clone(),
            _ => Vec::new(),
        };
        on_page
            .into_iter()
            .filter(|&i| LIVE.contains(&FEATURES[i].id))
            .map(|i| (i, value(&FEATURES[i], &self.switches)))
            .filter(|&(i, v)| !self.live.contains_key(&(i, v, light)))
            .collect()
    }

    /// What Home is painted from now (the library, the screen size, the look, its type): the App's pictures of another
    /// one are dropped and made again (a library read in the background while the tour is open).
    pub fn live_for(&mut self, stamp: u64) {
        if stamp != self.live_stamp {
            self.live_stamp = stamp;
            self.live.clear();
            self.previews.retain(|k, _| k.1 == usize::MAX);
        }
    }

    /// The App's picture of choice `i` with value `v` (the whole screen), or None to show the registry's.
    pub fn give_live(&mut self, i: usize, v: usize, img: Option<Image>) {
        self.live.insert((i, v, pal().is_light()), img);
    }

    /// Whether choice `i`'s picture shows the value chosen (the App's), not the feature on (the registry's).
    fn shows_live(&self, i: usize) -> bool {
        self.live.get(&(i, value(&FEATURES[i], &self.switches), pal().is_light())).is_some_and(|img| img.is_some())
    }

    /// A feature's preview scaled into `w` x `h`, kept: the App's picture of the value chosen for a `LIVE` choice (the
    /// screen's shape kept, the rest of the box the page's colour), else the registry's painted at the screen's design size
    /// (1240 x 1080). `small`: the registry's picture beside a row, whose words a preview may paint larger to stay readable
    /// (`feature_previews::shown_at`).
    fn preview(&mut self, i: usize, text: &mut Text, w: i32, h: i32, small: bool) -> &Image {
        let light = pal().is_light();
        let v = value(&FEATURES[i], &self.switches);
        if let Some(Some(full)) = self.live.get(&(i, v, light)) {
            let full = &*full;
            return self.previews.entry((i, v, light, w, h)).or_insert_with(|| fitted(full, w, h, pal().void));
        }
        if BY_VALUE.contains(&FEATURES[i].id) {
            return self.previews.entry((i, v, light, w, h)).or_insert_with(|| {
                value_picture(&FEATURES[i], v, light).map_or_else(|| Image { w: w.max(1) as u32, h: h.max(1) as u32, px: vec![pal().void; (w.max(1) * h.max(1)) as usize] }, |img| img.resized(w, h))
            });
        }
        let paint = |text: &mut Text| features::render_preview_full(&FEATURES[i], text, light);
        self.previews.entry((i, usize::MAX, light, w, h)).or_insert_with(|| {
            crate::type_scale::unscaled(|| (if small { crate::feature_previews::shown_at(w, || paint(text)) } else { paint(text) }).resized(w, h))
        })
    }

    pub fn paint(&mut self, c: &mut Canvas, text: &mut Text) -> Hits {
        c.clear(pal().void);
        let mut hits = Hits::default();
        let Some(page) = self.pages.get(self.at).cloned() else { return hits };
        let short_big = c.h <= 768 && matches!(page, Page::Big(_) | Page::Card(_));
        let header_y = if short_big { 54 } else { 72 };
        text.draw(c, Face::Body, 28, MARGIN, header_y, pal().dust, &format!("New in pocket-ui {}", self.version));
        if self.pages.len() > 1 {
            text.draw_right(c, Face::Body, 28, c.w - MARGIN, header_y, pal().dust, &format!("{} of {}", self.at + 1, self.pages.len()));
        }
        let last = self.at + 1 >= self.pages.len();
        let a = if last { "Done" } else { "Next" };
        // B skips on the first page and goes back a page after it; START skips from anywhere (named where B is Back).
        // On a pair page `< > Change` comes before `Up/Down Choose`, so narrow/Large screens keep the toggle key in the
        // core four hints instead of dropping it behind `Up/Down`.
        let mut keys: Vec<(&str, &str)> = match &page {
            Page::Big(_) => vec![("< >", "Change"), ("A", a)],
            Page::Pair(l) if l.len() > 1 => vec![("< >", "Change"), ("Up/Down", "Choose"), ("A", a)],
            Page::Pair(_) => vec![("< >", "Change"), ("A", a)],
            Page::Card(_) | Page::Also(_) => vec![("A", a)],
        };
        if self.at == 0 {
            keys.push(("B", "Skip"));
        } else {
            keys.push(("B", "Back"));
            if !last {
                keys.push(("START", "Skip"));
            }
        }
        let limit = crate::kit::hint_bar_top(c.h) - 16;
        match page {
            Page::Card(i) => self.paint_card(c, text, i, limit),
            Page::Big(i) => self.paint_big(c, text, i, limit, &mut hits),
            // Alone on a square screen a row left the lower half of the page empty: the choice stands large there too.
            Page::Pair(l) if l.len() == 1 && c.h >= c.w => self.paint_big(c, text, l[0], limit, &mut hits),
            Page::Pair(l) => self.paint_pair(c, text, &l, limit, &mut hits),
            Page::Also(l) => paint_also(c, text, &l, limit, "Also new"),
        }
        hits.buttons.extend(crate::setup::hints(c, text, &keys));
        hits
    }

    /// The showpiece: title, line, the preview as large as the page allows, the pills and the value's line under it.
    fn paint_big(&mut self, c: &mut Canvas, text: &mut Text, i: usize, limit: i32, hits: &mut Hits) {
        let f = &FEATURES[i];
        let w = c.w - 2 * MARGIN;
        let short = c.h <= 768;
        let title_y = if short { 136 } else { 160 };
        let title_sizes: &[u32] = if short { &[56, 48, 42] } else { &[67, 56, 48] };
        let tpx = title_px(text, Face::Title, f.title, w, title_sizes);
        let title = text.fit(Face::Title, tpx, f.title, w);
        text.draw(c, Face::Title, tpx, MARGIN, title_y, pal().chalk, &title);
        let step = crate::type_scale::line(28, if short { 8 } else { 12 });
        let lines = text.wrap_prose_at_most(Face::Body, 28, features::line_in(f, crate::device::android_profile()), w, 2);
        let mut y = title_y + if short { 12 } else { 18 } + crate::type_scale::px(28) as i32;
        for l in &lines {
            text.draw(c, Face::Body, 28, MARGIN, y, pal().dust, l);
            y += step;
        }
        let top = y - crate::type_scale::px(28) as i32 + if short { 14 } else { 20 };
        // Under the picture: the pills, the value's line (it can wrap), the way to the setting.
        let now = value(f, &self.switches);
        let note_px = 26;
        let note_step = crate::type_scale::line(note_px, if short { 6 } else { 10 });
        let note = value_line(f, now).map(|l| text.wrap_prose_at_most(Face::Body, note_px, l, w, 2)).unwrap_or_default();
        let place = format!("Change it later in {}.", f.place_here());
        let place_lines = text.wrap_prose_at_most(Face::Body, 22, &place, w, 2);
        let pill_h = crate::type_scale::row(if short { 44 } else { 48 }, 26);
        let gap_below = if short { 14 } else { 20 };
        let under = gap_below + pill_h + if short { 10 } else { 14 } + note.len() as i32 * note_step + if short { 6 } else { 8 } + place_lines.len() as i32 * crate::type_scale::line(22, if short { 6 } else { 8 });
        let room_h = (limit - under - top).max(0);
        // The player's own Home keeps its screen's shape and takes the whole room: in the previews' box a wide one was small.
        let own_home = match self.live.get(&(i, now, pal().is_light())) {
            Some(Some(full)) if f.id == "look_100" && full.w > 0 && full.h > 0 => Some((full.w as i32, full.h as i32)),
            _ => None,
        };
        let (px, py, pw, ph) = match own_home {
            Some((sw, sh)) if room_h >= 120 => {
                let (pw, ph) = if w * sh > room_h * sw { (room_h * sw / sh, room_h) } else { (w, w * sh / sw) };
                (MARGIN + (w - pw) / 2, top + (room_h - ph) / 3, pw, ph)
            }
            _ => big_preview_rect(c.w, top, limit, under, f.id),
        };
        crate::shares::mark("tour-preview-room", MARGIN, top, w, room_h);
        if ph > 0 {
            crate::shares::mark("tour-preview", px, py, pw, ph);
        }
        if ph > 0 && f.id == "text_size" {
            // The two sizes themselves, the one chosen bright (a scaled screen shows type too small to judge).
            paint_sizes(c, text, (px, py, pw, ph), now);
        } else if ph > 0 && f.id == "while_playing" {
            let mode = crate::lower_deck::LowerPlayMode::ALL.get(now).copied().unwrap_or_default();
            crate::feature_previews::while_playing_in(c, text, (px, py, pw, ph), mode);
        } else if ph > 0 && f.id == "headphone_pause" {
            crate::feature_previews::headphone_pause_in(c, text, (px, py, pw, ph), now != 0);
        } else if ph > 0 {
            // Home has the page's own ground: a frame says where that screen ends.
            let edge = if own_home.is_some() { 3 } else { 0 };
            if edge > 0 {
                c.rect(px, py, pw, ph, pal().quiet);
            }
            let img = self.preview(i, text, pw - 2 * edge, ph - 2 * edge, false).clone();
            c.blit_scaled(&img, px + edge, py + edge, pw - 2 * edge, ph - 2 * edge);
        }
        if let Some(label) = preview_label(f, now).filter(|_| ph > 0 && !self.shows_live(i)) {
            let badge = format!("Preview: {label}");
            let bw = text.width(Face::Body, 22, &badge) + 28;
            let bh = crate::type_scale::row(36, 22);
            crate::retro::pill(c, px + 14, py + 14, bw, bh, bh / 2, pal().void);
            text.draw(c, Face::Body, 22, px + 28, py + 14 + bh / 2 + crate::type_scale::mid(22), pal().soft, &badge);
        }
        let mut y = if ph > 0 { py + ph + gap_below } else { top + 10 };
        let (areas, _) = pills(c, text, MARGIN, y, &names(f), now, pill_h, w);
        push_pill_buttons(hits, &areas, now);
        crate::nav_probe::row(c, (MARGIN, y, w, pill_h));
        y += pill_h + if short { 10 } else { 14 } + crate::type_scale::px(note_px) as i32;
        for l in &note {
            text.draw(c, Face::Body, note_px, MARGIN, y, pal().soft, l);
            y += note_step;
        }
        y += if short { 6 } else { 8 } + crate::type_scale::px(22) as i32 - crate::type_scale::px(note_px) as i32;
        for l in &place_lines {
            text.draw(c, Face::Body, 22, MARGIN, y, pal().quiet, l);
            y += crate::type_scale::line(22, if short { 6 } else { 8 });
        }
    }

    /// One piece of news: its name, one line, its picture as large as the page allows and where to find it.
    fn paint_card(&mut self, c: &mut Canvas, text: &mut Text, i: usize, limit: i32) {
        let f = &FEATURES[i];
        let w = c.w - 2 * MARGIN;
        let short = c.h <= 768;
        let title_y = if short { 136 } else { 160 };
        let title_sizes: &[u32] = if short { &[56, 48, 42] } else { &[67, 56, 48] };
        let tpx = title_px(text, Face::Title, f.title, w, title_sizes);
        let title = text.fit(Face::Title, tpx, f.title, w);
        text.draw(c, Face::Title, tpx, MARGIN, title_y, pal().chalk, &title);
        let line = features::line_in(f, crate::device::android_profile());
        // Whole, in smaller type before it is cut.
        let (px, lines) = [28u32, 24]
            .into_iter()
            .find_map(|px| Some((px, text.wrap_prose(Face::Body, px, line, w))).filter(|(_, l)| l.len() <= 3))
            .unwrap_or_else(|| (21, text.wrap_prose_at_most(Face::Body, 21, line, w, 3)));
        let step = crate::type_scale::line(px, if short { 8 } else { 12 });
        let mut y = title_y + if short { 12 } else { 18 } + crate::type_scale::px(px) as i32;
        for l in &lines {
            text.draw(c, Face::Body, px, MARGIN, y, pal().soft, l);
            y += step;
        }
        let top = y - crate::type_scale::px(px) as i32 + if short { 14 } else { 20 };
        let place_lines = text.wrap_prose_at_most(Face::Body, 22, f.place_here(), w, 2);
        let place_step = crate::type_scale::line(22, if short { 6 } else { 8 });
        let gap = if short { 10 } else { 16 };
        let under = gap + place_lines.len() as i32 * place_step;
        let (x, py, pw, ph) = big_preview_rect(c.w, top, limit, under, f.id);
        crate::shares::mark("tour-preview-room", MARGIN, top, w, (limit - under - top).max(0));
        let mut y = top;
        if ph > 0 {
            crate::shares::mark("tour-preview", x, py, pw, ph);
            let img = self.preview(i, text, pw, ph, false).clone();
            c.blit_scaled(&img, x, py, pw, ph);
            y = py + ph;
        }
        y += gap + crate::type_scale::px(22) as i32;
        for l in &place_lines {
            text.draw(c, Face::Body, 22, MARGIN, y, pal().dust, l);
            y += place_step;
        }
    }

    /// Two choices as rows: title, line, pills on the left, a small preview on the right.
    fn paint_pair(&mut self, c: &mut Canvas, text: &mut Text, list: &[usize], limit: i32, hits: &mut Hits) {
        let w = c.w - 2 * MARGIN;
        let heading = if list.len() > 1 { "Two more choices" } else { "One more choice" };
        // As the other pages: a heading closer to the top line touched it in the taller CJK letters of Pixelify.
        let title_y = 160;
        let title = text.fit(Face::Title, 67, heading, w);
        text.draw(c, Face::Title, 67, MARGIN, title_y, pal().chalk, &title);
        let top = title_y + if c.h <= 768 { 32 } else { 40 };
        let single = list.len() == 1;
        let rh = (limit - top) / list.len().max(1) as i32;
        // The preview beside each row: a third of the width for two rows, nearly half when one choice has the page to itself.
        let share = if single { 46 } else { 34 };
        let pw = (w * share / 100).min((rh - 24) * 620 / 540).max(80);
        let ph = pw * 540 / 620;
        let pill_h = crate::type_scale::row(44, 24);
        let single_offset = if single { ((limit - top - ph) / 4).clamp(0, (limit - top) / 5) } else { 0 };
        for (k, &i) in list.iter().enumerate() {
            let f = &FEATURES[i];
            let y0 = top + single_offset + k as i32 * rh;
            let now = value(f, &self.switches);
            // The preview, or for Text size the two sizes themselves, the one chosen bright: half again as wide as a screen's
            // shape, so Large's game line fits whole (RG556 QA 06.12.2026: it was left out); the row's text beside it narrower.
            let bw = if f.id == "text_size" { (pw * 3 / 2).min(w / 2) } else { pw };
            let tw = w - bw - 32;
            let (bx, by) = (c.w - MARGIN - bw, y0);
            if f.id == "text_size" {
                paint_sizes(c, text, (bx, by, bw, ph), now);
            } else if f.id == "while_playing" {
                let mode = crate::lower_deck::LowerPlayMode::ALL.get(now).copied().unwrap_or_default();
                crate::feature_previews::while_playing_in(c, text, (bx, by, pw, ph), mode);
            } else if f.id == "headphone_pause" {
                crate::feature_previews::headphone_pause_in(c, text, (bx, by, pw, ph), now != 0);
            } else {
                let img = self.preview(i, text, pw, ph, !single).clone();
                c.blit_scaled(&img, bx, by, pw, ph);
            }
            let tpx = title_px(text, Face::Title, f.title, tw, &[37, 32, 28]);
            let tfit = text.fit(Face::Title, tpx, f.title, tw);
            let mut y = y0 + crate::type_scale::px(37) as i32;
            text.draw(c, Face::Title, tpx, MARGIN, y, pal().chalk, &tfit);
            y += 10;
            // As many lines as leave the pills inside the row (three at most); step down the type size before cutting with "…".
            let line = features::line_in(f, crate::device::android_profile());
            let row_end = if single { limit } else { y0 + rh };
            let avail_h = row_end - 16 - pill_h - 18 - y;
            let mut chosen = None;
            for px in [24u32, 22, 20, 18] {
                let step = crate::type_scale::line(px, 8);
                let fit = (avail_h / step).clamp(0, 3) as usize;
                let wrapped = text.wrap_prose(Face::Body, px, line, tw);
                if wrapped.len() <= fit {
                    chosen = Some((px, step, wrapped));
                    break;
                }
            }
            let (desc_px, desc_step, desc_lines) = chosen.unwrap_or_else(|| {
                let step = crate::type_scale::line(18, 8);
                let fit = (avail_h / step).clamp(0, 3) as usize;
                (18, step, text.wrap_prose_at_most(Face::Body, 18, line, tw, fit))
            });
            for l in desc_lines {
                y += desc_step;
                text.draw(c, Face::Body, desc_px, MARGIN, y, pal().soft, &l);
            }
            y += 18;
            let (areas, _) = pills(c, text, MARGIN, y, &names(f), now, pill_h, tw);
            let mut row_bottom = y + pill_h;
            if single {
                // With one choice on the page, show the chosen value's line and Settings path under the pills if they fit.
                let mut ny = row_bottom + 14;
                if let Some(vl) = value_line(f, now) {
                    let vstep = crate::type_scale::line(22, 8);
                    let vlines = text.wrap_prose_at_most(Face::Body, 22, vl, tw, 2);
                    if ny + vlines.len() as i32 * vstep <= limit {
                        for l in &vlines {
                            ny += vstep;
                            text.draw(c, Face::Body, 22, MARGIN, ny, pal().soft, l);
                        }
                        row_bottom = ny;
                        ny += 8;
                    }
                }
                let place = format!("Change it later in {}.", f.place_here());
                let pstep = crate::type_scale::line(20, 6);
                let plines = text.wrap_prose_at_most(Face::Body, 20, &place, tw, 3);
                if ny + plines.len() as i32 * pstep <= limit {
                    for l in &plines {
                        ny += pstep;
                        text.draw(c, Face::Body, 20, MARGIN, ny, pal().quiet, l);
                    }
                    row_bottom = ny;
                }
            }
            if k == self.row {
                push_pill_buttons(hits, &areas, now);
                // The focus: a bar beside the whole row (title to pills), as the first start's rows have.
                let (ft, fb) = (y0, row_bottom);
                crate::retro::pill(c, MARGIN - 28, ft + 6, 8, fb - ft - 12, 4, pal().chalk);
                crate::nav_probe::focus(c, (MARGIN - 28, ft, w + 28, fb - ft));
            }
            crate::nav_probe::row(c, (MARGIN, y0, w, row_bottom - y0));
            hits.choices.push((Area::new(MARGIN, y0, w, row_bottom - y0), k));
        }
        hits.sel = self.row;
    }

}

/// "Also new": a dot, the title, what it does. Every entry with its line or every entry without one (never some with
/// and some without), a line whole or not at all (never cut); where even the titles don't all fit, the last ones are
/// left out.
fn paint_also(c: &mut Canvas, text: &mut Text, list: &[usize], limit: i32, heading: &str) {
    let w = c.w - 2 * MARGIN;
    let title = text.fit(Face::Title, 67, heading, w);
    text.draw(c, Face::Title, 67, MARGIN, 160, pal().chalk, &title);
    let footer = "Change any of it in Settings.";
    let footer_h = crate::type_scale::line(22, 8) + 12;
    let indent = 34;
    // An entry's name: smaller before it is cut with "…" (a long name in Pixelify), the same size for every entry.
    let name_px = list.iter().map(|&i| title_px(text, Face::Body, FEATURES[i].title, w - indent, &[28, 24, 22])).min().unwrap_or(28);
    // The lines that fit whole, measured first: on a tall page the block stands a little above the middle of the room under
    // the title, not at its top.
    // The height the loop below paints for an entry of `n` lines of `dp` pixels with `gap` under it.
    // Tall glyphs can extend past the nominal body size, especially in translated
    // console names. Reserve the same extra leading when measuring and painting.
    let leading = |dp: u32| crate::type_scale::line(dp, if list.len() <= 3 { 12 } else { 6 });
    let after = |dp: u32| crate::type_scale::line(dp, 6) - crate::type_scale::px(dp) as i32;
    let item_h = |n: usize, gap: i32, dp: u32| crate::type_scale::px(name_px) as i32 + 6 + n as i32 * leading(dp) + gap + after(dp);
    // An entry's line whole in `most` lines, or not at all (never a line cut with "…").
    let lines_of = |text: &mut Text, f: &Feature, most: usize, dp: u32| {
        let all = text.wrap_prose(Face::Body, dp, features::line_in(f, crate::device::android_profile()), w - indent);
        if all.len() <= most { all } else { Vec::new() }
    };
    let top = 160 + 30;
    // How many entries fit in `most` lines each of `dp` pixels with `gap` under them and `foot` kept for the footer, the
    // block's height, and whether every one of them kept its line (an entry whose line needs more than `most` lines has none).
    let fits = |text: &mut Text, most: usize, gap: i32, foot: i32, dp: u32| {
        let mut block = 0;
        let mut shown = 0;
        let mut every_line = true;
        for &i in list {
            let f = &FEATURES[i];
            let lines = lines_of(text, f, most, dp);
            every_line &= !lines.is_empty() || features::line_in(f, crate::device::android_profile()).is_empty();
            let h = item_h(lines.len(), gap, dp);
            // (the gap under an entry is room only when another follows: the last one may end at the limit)
            if top + block + h - gap > limit - foot {
                break;
            }
            block += h;
            shown += 1;
        }
        (shown, block, every_line)
    };
    // (lines at most, the gap under an entry, the footer shown, the lines' size), in this order: up to two lines each, the
    // same closer together, the same closer still without the footer, then in smaller type (a six-line page on a 720-line
    // screen, Large text, longer languages); the first where every entry fits with its line wins. Else the names alone.
    let tiers = [(2usize, 16, true, 24u32), (2, 8, true, 24), (2, 0, false, 24), (2, 0, false, 21), (2, 0, false, 18), (0, 6, true, 24)];
    let (mut most, mut gap, mut foot, mut shown, mut block, mut dp) = (0, 6, footer_h, 0, 0, 24);
    for (m, g, with_footer, d) in tiers {
        let f = if with_footer { footer_h } else { 0 };
        let (n, b, every_line) = fits(text, m, g, f, d);
        (most, gap, foot, shown, block, dp) = (m, g, f, n, b, d);
        if n == list.len() && (m == 0 || every_line) {
            break;
        }
    }
    // Never a page of only its title: the first entry's title, however short the screen.
    if shown == 0 && !list.is_empty() {
        (shown, most, gap, foot, dp) = (1, 0, 6, footer_h, 24);
        block = item_h(0, 6, dp);
    }
    // A tall page with few entries: they stand a little apart (up to two lines more each), then the block sinks.
    let spread = ((limit - foot - top - block) / (shown as i32 + 1)).clamp(0, crate::type_scale::line(24, 6) * 2);
    let block = block + spread * shown as i32;
    let mut y = top + ((limit - foot - top - block) * 2 / 5).max(0);
    for &i in &list[..shown] {
        let f = &FEATURES[i];
        let name = text.fit(Face::Body, name_px, f.title, w - indent);
        let lines = lines_of(text, f, most, dp);
        y += crate::type_scale::px(name_px) as i32;
        let dot = (crate::type_scale::px(name_px) as i32 / 3).max(8);
        crate::retro::pill(c, MARGIN, y - crate::type_scale::px(name_px) as i32 / 2 - dot / 2 + 2, dot, dot, dot / 2, pal().amber);
        text.draw(c, Face::Body, name_px, MARGIN + indent, y, pal().chalk, &name);
        y += 6;
        for l in &lines {
            y += leading(dp);
            text.draw(c, Face::Body, dp, MARGIN + indent, y, pal().soft, l);
        }
        y += gap + after(dp) + spread;
    }
    if foot > 0 {
        text.draw(c, Face::Body, 22, MARGIN, y + crate::type_scale::px(22) as i32 + 4, pal().quiet, footer);
    }
}

/// The largest of `sizes` (largest first) at which `title` fits in `w` whole; the smallest when none does.
fn title_px(text: &mut Text, face: Face, title: &str, w: i32, sizes: &[u32]) -> u32 {
    sizes.iter().copied().find(|&px| text.width(face, px, title) <= w).unwrap_or(sizes[sizes.len() - 1])
}

/// The game names Text size's picture can show, longest first.
const SIZE_GAMES: [&str; 3] = ["Super Metroid", "Metroid", "Tetris"];

/// Text size's own picture in a box: Normal and Large side by side as the menus show them ("Aa", a line, a game's name),
/// drawn at their real sizes (not scaled), the one chosen bright.
fn paint_sizes(c: &mut Canvas, text: &mut Text, (x, y, w, h): (i32, i32, i32, i32), now: usize) {
    crate::retro::pill(c, x, y, w, h, 16, pal().keycap);
    // The sizes: Large is the design's next step up, as `type_scale` grows Body 28 and Title 67.
    let large = crate::type_scale::grown_in(crate::settings::TextSize::Large, 28);
    let big = h > 300;
    let col_w = w / 2 - 40;
    // "Continue" over the game line where Large has room for both, in both columns alike; in a short box "Aa" gives way
    // before the game line does.
    let both = big && y + 40 + 24 + 100 + 30 + large as i32 * 5 / 2 < y + h - 16;
    let with_aa = big || y + 16 + 24 + 60 + 14 + (large as i32) < y + h - 16;
    for (k, (name, aa, body)) in [("Normal", if big { 67 } else { 40 }, 28u32), ("Large", if big { 100 } else { 60 }, large)].into_iter().enumerate() {
        let cx = x + w * k as i32 / 2 + 28;
        let col = if k == now { pal().chalk } else { pal().off };
        crate::type_scale::unscaled(|| {
            // A game's name in both columns, the longest that fits Large's whole (never "Super Me…").
            let game = SIZE_GAMES.into_iter().find(|g| text.width(Face::Body, large, g) <= col_w).unwrap_or(SIZE_GAMES[2]);
            let top = y + if big { 40 } else { 16 } + 24;
            text.draw(c, Face::Body, 24, cx, top, pal().dust, name);
            let mut by = top + 12 + body as i32;
            if with_aa {
                text.draw(c, Face::Title, aa, cx, top + aa as i32 + 16, col, "Aa");
                by = top + aa as i32 + if big { 30 } else { 14 } + body as i32;
            }
            // The game line always (RG556 QA 06.12.2026: Large's was left out).
            let lines = if both { vec!["Continue", game] } else { vec![game] };
            for line in lines {
                if by < y + h - 16 && text.width(Face::Body, body, line) <= col_w {
                    text.draw(c, Face::Body, body, cx, by, col, line);
                }
                by += body as i32 * 3 / 2;
            }
        });
    }
}

/// The pills of a choice from (x, top): the values on one keycap strip, the chosen one lit. Returns each pill's area and the
/// strip's right end. Steps down type size and padding when needed to stay inside `max_w`.
fn pills(c: &mut Canvas, text: &mut Text, x: i32, top: i32, names: &[&str], on: usize, h: i32, max_w: i32) -> (Vec<Area>, i32) {
    let tiers = [(24u32, 40i32), (24, 24), (21, 20), (18, 16)];
    let (px, pad, widths, total) = tiers
        .into_iter()
        .find_map(|(px, pad)| {
            let widths: Vec<i32> = names.iter().map(|n| text.width(Face::Body, px, n) + pad).collect();
            let total: i32 = widths.iter().sum::<i32>() + 8;
            (total <= max_w).then_some((px, pad, widths, total))
        })
        .unwrap_or_else(|| {
            let (px, pad) = (18, 14);
            let widths: Vec<i32> = names.iter().map(|n| text.width(Face::Body, px, n) + pad).collect();
            let total: i32 = widths.iter().sum::<i32>() + 8;
            (px, pad, widths, total)
        });
    crate::retro::pill(c, x, top, total, h, h / 2, pal().keycap);
    let base = top + h / 2 + crate::type_scale::mid(px);
    let mut cx = x + 4;
    let mut areas = Vec::new();
    for (k, (n, w)) in names.iter().zip(&widths).enumerate() {
        if k == on {
            crate::retro::pill(c, cx, top + 4, *w, h - 8, (h - 8) / 2, pal().label);
        }
        text.draw(c, Face::Body, px, cx + pad / 2, base, if k == on { pal().ink } else { pal().chalk }, n);
        areas.push(Area::new(cx, top, *w, h));
        cx += w;
    }
    (areas, x + total)
}

/// A finger on a pill left of the chosen one is Left, right of it Right (one step, as the pad).
fn push_pill_buttons(hits: &mut Hits, areas: &[Area], on: usize) {
    for (k, a) in areas.iter().enumerate() {
        if k < on {
            hits.buttons.push((*a, Button::Left));
        } else if k > on {
            hits.buttons.push((*a, Button::Right));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::TextSize;

    fn ids(list: &[usize]) -> Vec<&'static str> {
        list.iter().map(|i| FEATURES[*i].id).collect()
    }

    fn idx(id: &str) -> usize {
        FEATURES.iter().position(|f| f.id == id).unwrap_or_else(|| panic!("{id} in the registry"))
    }

    /// 0.9: "Also new" names Your year first; the old computers' floppy line comes after the earlier 0.9 lines, and stays on
    /// the page even when armGBA is also in the build (Brick, Smart Pro, Android: six lines).
    #[test]
    fn your_year_leads_also_new_and_the_floppy_line_follows() {
        let due = features::due_all(Some("0.8.3"), "0.9.0");
        let also = pages(&due).into_iter().find_map(|p| if let Page::Also(l) = p { Some(l) } else { None }).unwrap();
        let at = |id: &str| also.iter().position(|i| FEATURES[*i].id == id);
        assert_eq!(at("your_year"), Some(0), "{:?}", also.iter().map(|i| FEATURES[*i].id).collect::<Vec<_>>());
        assert!(at("computer_media").is_some_and(|f| f >= 3), "{:?}", also.iter().map(|i| FEATURES[*i].id).collect::<Vec<_>>());

        let with_armgba = [idx("seasons"), idx("trophies"), idx("text_size"), idx("your_year"), idx("tv_era"), idx("search_cue"), idx("armgba"), idx("computer_media")];
        let also_all = pages(&with_armgba).into_iter().find_map(|p| if let Page::Also(l) = p { Some(l) } else { None }).unwrap();
        assert!(also_all.contains(&idx("armgba")) && also_all.contains(&idx("computer_media")), "{:?}", ids(&also_all));
    }

    /// Page 2 keeps `< > Change` in its hint bar whenever five hints don't all fit (e.g. Brick German Large).
    #[test]
    fn pair_page_keeps_change_hint_when_hints_are_tight() {
        let _lang = crate::i18n::for_this_thread(crate::i18n::Lang::De);
        let mut text = crate::text::Text::new();
        let keys = [("< >", "Change"), ("Up/Down", "Choose"), ("A", "Next"), ("B", "Back"), ("START", "Skip")];
        for w in [768, 900, 1024] {
            let shown = crate::kit::shown_hints(&mut text, (w, 768), &keys);
            assert!(shown.iter().any(|(k, _)| *k == "< >"), "w={w} DE must keep < > Change: {shown:?}");
        }
    }

    #[test]
    fn the_pages_are_never_empty_and_at_most_three() {
        assert!(pages(&[]).is_empty(), "nothing new: no tour at all");
        assert!(UpdateTour::new("0.9.0", &[], Switches::default()).is_none());
        // Lines only: one page.
        let lines = [idx("search"), idx("runs_on")];
        assert_eq!(pages(&lines), vec![Page::Also(lines.to_vec())]);
        // Many choices: one large, two as rows, the rest as lines; never more than MAX_ALSO lines.
        let all: Vec<usize> = (0..FEATURES.len()).filter(|i| FEATURES[*i].todo.is_none()).collect();
        let p = pages(&all);
        let cards = p.iter().filter(|p| matches!(p, Page::Card(_))).count();
        assert!(cards <= MAX_CARDS && p.len() - cards <= 3, "{p:?}");
        for page in &p {
            match page {
                Page::Card(_) | Page::Big(_) => {}
                Page::Pair(l) => assert!((1..=2).contains(&l.len())),
                Page::Also(l) => assert!((1..=MAX_ALSO).contains(&l.len())),
            }
        }
        // ScreenScraper is never a choice here (what it sends is said on its own page).
        let ss = idx("screenscraper");
        assert!(!p.iter().any(|pg| matches!(pg, Page::Big(i) if *i == ss) || matches!(pg, Page::Pair(l) if l.contains(&ss))));
    }

    #[test]
    fn a_through_every_page_changes_nothing_and_b_closes() {
        let due = [idx("text_size"), idx("frames"), idx("echoes"), idx("search"), idx("runs_on")];
        for start in [TextSize::Normal, TextSize::Large] {
            let s = Switches { text_size: start, ..Switches::default() };
            let mut t = UpdateTour::new("0.9.0", &due, s.clone()).expect("pages");
            assert_eq!(t.pages().len(), 3, "{:?}", t.pages());
            let mut outs = Vec::new();
            for _ in 0..3 {
                outs.push(t.press(Button::East));
            }
            assert_eq!(outs, vec![Out::Stay, Out::Stay, Out::Done]);
            assert!(t.take_switches().is_none(), "A alone switched something");
            assert_eq!(t.switches, s);
        }
        let mut t = UpdateTour::new("0.9.0", &due, Switches::default()).unwrap();
        assert_eq!(t.press(Button::South), Out::Done, "B on the first page skips the tour");
        let mut t = UpdateTour::new("0.9.0", &due, Switches::default()).unwrap();
        t.press(Button::East);
        assert_eq!((t.press(Button::South), t.at()), (Out::Stay, 0), "B after it: back a page");
        let mut t = UpdateTour::new("0.9.0", &due, Switches::default()).unwrap();
        assert_eq!(t.press(Button::Start), Out::Done);
    }

    #[test]
    fn left_and_right_change_the_choice_in_focus_and_stop_at_the_ends() {
        let due = [idx("text_size"), idx("frames"), idx("echoes")];
        let mut t = UpdateTour::new("0.9.0", &due, Switches::default()).unwrap();
        assert_eq!(t.pages()[0], Page::Big(idx("text_size")), "{:?}", t.pages());
        t.press(Button::Left);
        assert!(t.take_switches().is_none(), "already at the first value");
        t.press(Button::Right);
        assert_eq!(t.take_switches().map(|s| s.text_size), Some(TextSize::Large));
        t.press(Button::Right);
        assert!(t.take_switches().is_none(), "no wrap past the last value");
        // The second page: Down moves the focus, Right switches only that row's choice.
        t.press(Button::East);
        let before = t.switches.clone();
        t.press(Button::Down);
        t.press(Button::Right);
        let after = t.take_switches().expect("changed");
        let (f0, f1) = (&FEATURES[idx("frames")], &FEATURES[idx("echoes")]);
        let page = t.pages()[1].clone();
        let Page::Pair(l) = page else { panic!("{page:?}") };
        let (first, second) = (&FEATURES[l[0]], &FEATURES[l[1]]);
        assert_eq!(value(first, &after), value(first, &before), "the row out of focus stays");
        assert_ne!(value(second, &after), value(second, &before));
        let _ = (f0, f1);
    }

    #[test]
    fn the_showpiece_comes_first_when_it_is_new() {
        // Without a seasons entry yet, the newest choice leads; with one, it would (SHOWPIECE).
        let due = [idx("frames"), idx("text_size")];
        assert_eq!(pages(&due)[0], Page::Big(idx("frames")));
        if let Some(s) = FEATURES.iter().position(|f| SHOWPIECE.contains(&f.id) && f.todo.is_none()) {
            assert_eq!(pages(&[idx("frames"), s])[0], Page::Big(s));
        }
        assert_eq!(ids(&[idx("frames")]), vec!["frames"]);
    }

    #[test]
    fn static_previews_name_the_value_in_the_picture() {
        for (id, label) in [("lower_screen", "Game info"), ("tv_played", "Playing"), ("seasons", "On"), ("frames", "On")] {
            let f = &FEATURES[idx(id)];
            assert!(names(f).contains(&label));
            for (i, chosen) in names(f).iter().enumerate() {
                assert_eq!(preview_label(f, i), (*chosen != label).then_some(label), "{id}: {chosen}");
            }
        }
        for i in [0, 1] {
            assert_eq!(preview_label(&FEATURES[idx("text_size")], i), None);
        }
    }

    #[test]
    fn every_value_line_belongs_to_a_value() {
        for (id, lines) in VALUE_LINES {
            if let Some(f) = FEATURES.iter().find(|f| f.id == *id) {
                assert_eq!(names(f).len(), lines.len(), "{id}: one line per value");
            }
        }
    }

    /// The six lines of 0.11.0's "Also new", in their order.
    const SIX_011: [&str; 6] = ["game_details_011", "art_011", "romm_011", "lower_table_011", "card_achievements_011", "discs_011"];

    fn shown(t: &UpdateTour, id: &str) -> &'static str {
        let f = &FEATURES[idx(id)];
        names(f)[value(f, &t.switches)]
    }

    /// 0.10.0 to 0.11.0: Room companion large, Firefly theme and Desk charge mode as rows, the six lines last; every choice
    /// starts on what is set and A through every page changes nothing.
    #[test]
    fn upgrade_from_0_10_0_to_0_11_0_starts_every_choice_on_what_is_set() {
        use crate::palette::Colours;
        use crate::room_props::Pet;
        let due = features::due_all(Some("0.10.0"), "0.11.0");
        assert_eq!(
            pages(&due),
            vec![Page::Big(idx("companion")), Page::Pair(vec![idx("firefly"), idx("desk_charge_mode")]), Page::Also(SIX_011.map(idx).to_vec())],
            "{:?}",
            ids(&due)
        );
        for (pet, colours, desk, want) in [
            (Pet::default(), Colours::BlueStation, false, ["Cat", "Keep current", "Off"]),
            (Pet::Maltese, Colours::Eighties, true, ["Maltese", "Keep current", "On"]),
            (Pet::Off, Colours::Cocoa, false, ["Off", "Keep current", "Off"]),
        ] {
            let s = Switches { companion: pet, colours, colours_before: colours, desk_charge: desk, ..Switches::default() };
            let mut t = UpdateTour::new("0.11.0", &due, s.clone()).expect("0.11.0 tour");
            assert_eq!([shown(&t, "companion"), shown(&t, "firefly"), shown(&t, "desk_charge_mode")], want);
            let outs: Vec<Out> = (0..3).map(|_| t.press(Button::East)).collect();
            assert_eq!(outs, vec![Out::Stay, Out::Stay, Out::Done]);
            assert!(t.take_switches().is_none(), "A alone switched something");
            assert_eq!(t.switches, s);
        }
        assert_eq!(Switches::default().companion, Pet::Cat, "a new device keeps the cat");
    }

    /// Room companion's Off takes only the pet away: the tour's value, the Firefly shelves (the mug stands in its place)
    /// and the picture, where only the pet's place changes and the lamp, the plant and the mug stay.
    #[test]
    fn companion_off_takes_only_the_pet_away() {
        use crate::room_props::{Breath, Pet};
        let due = features::due_all(Some("0.10.0"), "0.11.0");
        let mut t = UpdateTour::new("0.11.0", &due, Switches::default()).unwrap();
        t.press(Button::Left);
        assert_eq!(t.take_switches().map(|s| s.companion), Some(Pet::Off));
        t.press(Button::Left);
        assert!(t.take_switches().is_none(), "Off is the first value: no wrap to Maltese");
        for want in [Pet::Cat, Pet::JackRussell, Pet::Maltese] {
            t.press(Button::Right);
            assert_eq!(t.take_switches().map(|s| s.companion), Some(want));
        }
        assert_eq!((Pet::Off.animal(), Pet::Off.visible()), (None, None));
        for seed in 0..64 {
            let prop = crate::media::Prop::beside_in(Some(crate::era_room::Era::Firefly), seed, 10_000, Pet::Off, Breath::Rest);
            assert_eq!(prop, Some(crate::media::Prop::CocoaMug), "seed {seed}: the shelf keeps its decoration");
        }
        let f = &FEATURES[idx("companion")];
        let off = value_picture(f, 0, false).expect("Off's picture");
        let cat = value_picture(f, 1, false).expect("Cat's picture");
        let w = off.w as usize;
        let changed: Vec<usize> = off.px.iter().zip(&cat.px).enumerate().filter(|(_, (a, b))| a != b).map(|(i, _)| i % w).collect();
        let (left, right) = (changed.iter().min().copied().unwrap_or(0), changed.iter().max().copied().unwrap_or(0));
        assert!(changed.len() > 5_000, "the cat is in the picture: {} pixels", changed.len());
        assert!(right - left < w / 3, "only the pet's place changes: columns {left}..{right} of {w}");
        for v in 2..4 {
            assert_ne!(value_picture(f, v, false).unwrap().px, cat.px, "value {v} has its own pet");
        }
    }

    /// Firefly theme: Right puts Firefly on, Left gives back the theme the tour started on; Desk charge mode below it
    /// switches only itself.
    #[test]
    fn firefly_goes_on_with_right_and_left_gives_back_the_theme() {
        use crate::palette::Colours;
        let due = features::due_all(Some("0.10.0"), "0.11.0");
        let s = Switches { colours: Colours::Nineties, colours_before: Colours::Nineties, ..Switches::default() };
        let mut t = UpdateTour::new("0.11.0", &due, s).unwrap();
        t.press(Button::East);
        t.press(Button::Right);
        assert_eq!(t.take_switches().map(|s| s.colours), Some(Colours::Firefly));
        t.press(Button::Right);
        assert!(t.take_switches().is_none(), "no wrap past Firefly");
        t.press(Button::Left);
        assert_eq!(t.take_switches().map(|s| s.colours), Some(Colours::Nineties), "the theme from before");
        t.press(Button::Down);
        t.press(Button::Right);
        let after = t.take_switches().expect("Desk charge mode on");
        assert!(after.desk_charge && after.colours == Colours::Nineties && after.companion == crate::room_props::Pet::Cat, "{after:?}");
        t.press(Button::Left);
        assert_eq!(t.take_switches().map(|s| s.desk_charge), Some(false));
    }

    #[test]
    fn upgrade_from_0_9_1_to_0_10_0_shows_platform_aware_pages() {
        use crate::look_settings::TvPlayed;
        use crate::update::newer;

        // Linux (non-Android default test profile): lower_screen stays hidden by in_this_build;
        // tv_played leads as Showpiece, followed by all 6 Linux "Also new" entries.
        let due_linux = features::due_all(Some("0.9.1"), "0.10.0");
        assert!(
            !due_linux.is_empty(),
            "upgrading from 0.9.1 to 0.10.0 must present an update tour"
        );
        let linux_pages = pages(&due_linux);
        assert_eq!(linux_pages.len(), 2, "Linux 0.10.0 tour pages: {linux_pages:?}");
        assert_eq!(linux_pages[0], Page::Big(idx("tv_played")));
        let Page::Also(ref linux_also) = linux_pages[1] else {
            panic!("expected Also page on Linux: {linux_pages:?}");
        };
        assert_eq!(
            ids(linux_also),
            vec!["game_table", "rom_hacks", "romm_shelf", "console_colours_010", "import_saves", "frames_polish_010"]
        );

        // Stepping tv_played in UpdateTour changes Switches::tv_played cleanly; A changes nothing.
        let mut tour = UpdateTour::new("0.10.0", &due_linux, Switches::default()).expect("Linux 0.10.0 tour");
        assert_eq!(tour.switches.tv_played, TvPlayed::Saved);
        tour.press(Button::Left);
        assert!(tour.take_switches().is_none(), "already at default Saved");
        tour.press(Button::Right);
        assert_eq!(tour.take_switches().map(|s| s.tv_played), Some(TvPlayed::Playing));
        tour.press(Button::Left);
        assert_eq!(tour.take_switches().map(|s| s.tv_played), Some(TvPlayed::Saved));

        // Android single-screen: import_saves, game_table and lower_screen are hidden; tv_played leads + 4 Also lines.
        let android_single: Vec<usize> = features::available_in(true, false, true)
            .filter(|(_, f)| newer(f.since, "0.9.1") && !newer(f.since, "0.10.0"))
            .map(|(i, _)| i)
            .collect();
        let single_pages = pages(&android_single);
        assert_eq!(single_pages.len(), 2, "Android single-screen pages: {single_pages:?}");
        assert_eq!(single_pages[0], Page::Big(idx("tv_played")));
        let Page::Also(ref android_also) = single_pages[1] else {
            panic!("expected Also page on Android: {single_pages:?}");
        };
        assert_eq!(
            ids(android_also),
            vec!["rom_hacks", "romm_shelf", "console_colours_010", "frames_polish_010"]
        );
        assert!(!android_also.contains(&idx("import_saves")) && !android_also.contains(&idx("game_table")));

        // Android dual-screen: lower_screen wins SHOWPIECE priority over tv_played -> 3 pages (Big, Pair, Also).
        let mut android_dual = vec![idx("lower_screen")];
        android_dual.extend(android_single);
        let dual_pages = pages(&android_dual);
        assert_eq!(dual_pages.len(), 3, "Android dual-screen pages: {dual_pages:?}");
        assert_eq!(dual_pages[0], Page::Big(idx("lower_screen")));
        assert_eq!(dual_pages[1], Page::Pair(vec![idx("tv_played")]));
        let Page::Also(ref dual_also) = dual_pages[2] else {
            panic!("expected Also page on Android dual-screen: {dual_pages:?}");
        };
        assert_eq!(ids(dual_also), vec!["rom_hacks", "romm_shelf", "console_colours_010", "frames_polish_010"]);

        let mut dual_tour = UpdateTour::new("0.10.0", &android_dual, Switches::default()).expect("Dual-screen tour");
        let lower = &FEATURES[idx("lower_screen")];
        let selected = |s: &Switches| names(lower)[value(lower, s)];
        assert_eq!(selected(&dual_tour.switches), "Game info");
        for (button, label) in [(Button::Left, "Off"), (Button::Right, "Game info"), (Button::Right, "Game box"), (Button::Right, "Achievements")] {
            dual_tour.press(button);
            let saved = dual_tour.take_switches().expect("lower screen changed");
            assert_eq!(selected(&saved), label);
            let reopened = UpdateTour::new("0.10.0", &android_dual, saved).unwrap();
            assert_eq!(selected(&reopened.switches), label);
        }
    }

    #[test]
    fn upgrade_from_0_11_2_to_0_12_0_pages_and_choices_per_platform() {
        use crate::lower_deck::LowerPlayMode;
        use crate::update::newer;

        let due_for = |android: bool, android_second: bool, lower_play: bool, two_screens_linux: bool, has_bt: bool| -> Vec<usize> {
            features::available_in(true, false, android)
                .filter(|(_, f)| {
                    newer(f.since, "0.11.2")
                        && !newer(f.since, "0.12.0")
                        && features::in_this_build_for(f, android, android_second, lower_play, two_screens_linux, has_bt, false)
                })
                .map(|(i, _)| i)
                .collect()
        };

        // Single-screen Linux (with Bluetooth): Headphone pause leads, then 6 Linux "Also new" lines.
        let linux_due = due_for(false, false, false, false, true);
        assert_eq!(
            pages(&linux_due),
            vec![
                Page::Big(idx("headphone_pause")),
                Page::Also(
                    ["spin_the_box_012", "game_details_pages_012", "pick_several_012", "bluetooth", "card_import", "night_volume_012"]
                        .map(idx)
                        .to_vec()
                ),
            ]
        );

        // Single-screen Linux without Bluetooth: 5 lines, Bluetooth omitted.
        let linux_no_bt = due_for(false, false, false, false, false);
        assert_eq!(
            pages(&linux_no_bt),
            vec![
                Page::Big(idx("headphone_pause")),
                Page::Also(
                    ["spin_the_box_012", "game_details_pages_012", "pick_several_012", "card_import", "night_volume_012"]
                        .map(idx)
                        .to_vec()
                ),
            ]
        );

        // Single-screen Android: Headphone pause leads, then 6 Android "Also new" lines (no Linux-only items).
        let android_single = due_for(true, false, false, false, false);
        assert_eq!(
            pages(&android_single),
            vec![
                Page::Big(idx("headphone_pause")),
                Page::Also(
                    ["web_android_012", "android_media_012", "spin_the_box_012", "game_details_pages_012", "pick_several_012", "night_volume_012"]
                        .map(idx)
                        .to_vec()
                ),
            ]
        );

        // Dual-screen Android: While playing leads, Pair holds Headphone pause, Also holds 6 dual+Android lines.
        let android_dual = due_for(true, true, true, false, false);
        assert_eq!(
            pages(&android_dual),
            vec![
                Page::Big(idx("while_playing")),
                Page::Pair(vec![idx("headphone_pause")]),
                Page::Also(
                    ["lower_box_and_keys_012", "web_android_012", "android_media_012", "spin_the_box_012", "game_details_pages_012", "pick_several_012"]
                        .map(idx)
                        .to_vec()
                ),
            ]
        );

        // Dual-screen Android walkthrough: clicking A through every page keeps defaults unchanged.
        // Both While playing and Headphone pause paint value-reactive previews (no static "Preview: ..." badge).
        let start = Switches::default();
        let mut t = UpdateTour::new("0.12.0", &android_dual, start.clone()).expect("0.12 dual-screen tour");
        assert_eq!([shown(&t, "while_playing"), shown(&t, "headphone_pause")], ["Off", "On"]);
        for v in 0..3 {
            assert_eq!(preview_label(&FEATURES[idx("while_playing")], v), None);
        }
        for v in 0..2 {
            assert_eq!(preview_label(&FEATURES[idx("headphone_pause")], v), None);
        }
        assert_eq!(vec![t.press(Button::East), t.press(Button::East), t.press(Button::East)], vec![Out::Stay, Out::Stay, Out::Done]);
        assert!(t.take_switches().is_none(), "A through every page must change nothing");
        assert_eq!(t.switches, start);

        // Choosing on While playing and Headphone pause persists cleanly with no wrap at the ends, and live
        // lower-screen preview state follows every step immediately.
        let mut t = UpdateTour::new("0.12.0", &android_dual, Switches::default()).unwrap();
        assert_eq!(t.lower_preview(), LowerTourPreview::WhilePlaying(LowerPlayMode::Off));
        t.press(Button::Left);
        assert!(t.take_switches().is_none(), "Off is the first value of While playing");
        t.press(Button::Right);
        assert_eq!(t.take_switches().map(|s| s.lower_play), Some(LowerPlayMode::ConsoleDesk));
        assert_eq!(t.lower_preview(), LowerTourPreview::WhilePlaying(LowerPlayMode::ConsoleDesk));
        t.press(Button::Right);
        assert_eq!(t.take_switches().map(|s| s.lower_play), Some(LowerPlayMode::ManualNotes));
        assert_eq!(t.lower_preview(), LowerTourPreview::WhilePlaying(LowerPlayMode::ManualNotes));
        t.press(Button::Right);
        assert!(t.take_switches().is_none(), "Manual & notes is the last value of While playing");
        t.press(Button::East); // to Pair(headphone_pause)
        assert!(matches!(
            t.lower_preview(),
            LowerTourPreview::Companion { feature_id: Some("headphone_pause"), enabled: Some(true), step: 1, total: 3, .. }
        ));
        t.press(Button::Right);
        assert!(t.take_switches().is_none(), "On is the last value of Headphone pause");
        t.press(Button::Left);
        assert_eq!(t.take_switches().map(|s| s.headphone_pause), Some(false));
        assert!(matches!(
            t.lower_preview(),
            LowerTourPreview::Companion { feature_id: Some("headphone_pause"), enabled: Some(false), step: 1, total: 3, .. }
        ));
        t.press(Button::Right);
        assert_eq!(t.take_switches().map(|s| s.headphone_pause), Some(true));
        t.press(Button::East); // to Also new
        assert!(matches!(
            t.lower_preview(),
            LowerTourPreview::Companion { feature_id: None, title: "Also new", step: 2, total: 3, .. }
        ));
    }

    /// 0.12 to 1.0: Your look large, Pocket TV as the row, six lines at most; every choice starts on what is set and A through
    /// every page changes nothing, so a Shelf stays a Shelf.
    #[test]
    fn upgrade_to_1_0_0_keeps_the_look_and_pocket_tv_until_they_are_changed() {
        use crate::look_settings::Theme;
        use crate::pocket_tv::Mode;
        let due = features::due_all(Some("0.12.1"), "1.0.0");
        let p = pages(&due);
        assert_eq!(p[..2], [Page::Big(idx("look_100")), Page::Pair(vec![idx("pocket_tv_100")])], "{:?}", ids(&due));
        assert!(matches!(&p[2..], [Page::Also(l)] if (4..=MAX_ALSO).contains(&l.len())), "{p:?}");
        for (theme, tv, want) in [
            (Theme::Shelf, Mode::Off, ["Shelf", "Off"]),
            (Theme::Split, Mode::Charging, ["Split", "While charging"]),
            (Theme::Big, Mode::Always, ["Easy", "Always"]),
            (Theme::Cabinet, Mode::Off, ["Cabinet", "Off"]),
        ] {
            let s = Switches { theme, pocket_tv: tv, ..Switches::default() };
            let mut t = UpdateTour::new("1.0.0", &due, s.clone()).expect("the 1.0.0 tour");
            assert_eq!([shown(&t, "look_100"), shown(&t, "pocket_tv_100")], want);
            assert_eq!([t.press(Button::East), t.press(Button::East), t.press(Button::East)], [Out::Stay, Out::Stay, Out::Done]);
            assert!(t.take_switches().is_none(), "A alone switched something");
            assert_eq!(t.switches, s);
        }
        // A choice changes only itself, and the ends stay.
        let mut t = UpdateTour::new("1.0.0", &due, Switches { theme: Theme::Shelf, ..Switches::default() }).unwrap();
        t.press(Button::Left);
        assert_eq!(t.take_switches().map(|s| (s.theme, s.pocket_tv)), Some((Theme::Cabinet, Mode::Off)));
        t.press(Button::Left);
        assert!(t.take_switches().is_none(), "Cabinet is the first look");
        t.press(Button::East);
        t.press(Button::Left);
        assert!(t.take_switches().is_none(), "Off is Pocket TV's first value");
        t.press(Button::Right);
        assert_eq!(t.take_switches().map(|s| (s.theme, s.pocket_tv)), Some((Theme::Cabinet, Mode::Charging)));
        // Coming from an older version the two still lead, and there are never more than three choices.
        let old = pages(&features::due_all(Some("0.8.3"), "1.0.0"));
        assert_eq!(old[0], Page::Big(idx("look_100")));
        assert!(matches!(&old[1], Page::Pair(l) if l.len() == 2 && l[0] == idx("pocket_tv_100")), "{old:?}");
    }

    /// The cards stand first in `CARDS`' order, six at most; what an older version missed follows them.
    #[test]
    fn the_1_1_cards_come_first_in_their_order_and_six_at_most() {
        let all: Vec<usize> = CARDS.iter().rev().map(|id| idx(id)).collect();
        assert_eq!(pages(&all), CARDS[..MAX_CARDS].iter().map(|id| Page::Card(idx(id))).collect::<Vec<_>>());
        let older = [idx("look_100"), idx("night_express_110"), idx("search")];
        assert_eq!(pages(&older), vec![Page::Card(idx("night_express_110")), Page::Big(idx("look_100")), Page::Also(vec![idx("search")])]);
        let mut t = UpdateTour::new("1.1.0", &[idx("restart_110"), idx("night_express_110")], Switches::default()).expect("cards");
        assert_eq!([t.press(Button::East), t.press(Button::East)], [Out::Stay, Out::Done]);
        assert!(t.take_switches().is_none(), "a card switches nothing");
    }

    /// The names and lines of the 1.0 choices are those of their Settings pages, in their order, and each value has a picture
    /// of its own.
    #[test]
    fn the_1_0_choices_say_and_show_what_their_settings_do() {
        use crate::look_settings::Theme;
        use crate::pocket_tv::Mode;
        let (look, tv) = (&FEATURES[idx("look_100")], &FEATURES[idx("pocket_tv_100")]);
        assert_eq!(names(look), Theme::ALL.map(|t| t.name()));
        assert_eq!((0..4).filter_map(|i| value_line(look, i)).collect::<Vec<_>>(), Theme::ALL.map(|t| t.blurb()));
        assert_eq!(names(tv), Mode::ALL.map(|m| m.label()));
        for f in [look, tv] {
            for light in [false, true] {
                let pics: Vec<Image> = (0..names(f).len()).map(|v| value_picture(f, v, light).expect("a picture")).collect();
                for (a, b) in (0..pics.len()).flat_map(|a| (0..a).map(move |b| (a, b))) {
                    let differ = pics[a].px.iter().zip(&pics[b].px).filter(|(p, q)| p != q).count();
                    assert!(differ > pics[a].px.len() / 200, "{}: {} and {} look alike ({differ} pixels)", f.id, names(f)[a], names(f)[b]);
                }
            }
        }
    }

    /// Geometry & pixel guard: on 1920x1080 and 1280x720, the adaptive previews for `while_playing` and
    /// `headphone_pause` fill a generous share of the preview zone (never a tiny 620:540 postage stamp), render
    /// visibly distinct images for every selectable option, and paint no "Preview: ..." overlap badge.
    #[test]
    fn adaptive_tour_previews_fill_wide_screens_and_react_to_every_option() {
        // 1920x1080 normal preview room: w=1800, room_h=560 -> must cover >= 70% of the preview room area.
        let (x, _y, pw, ph) = big_preview_rect(1920, 240, 984, 184, "while_playing");
        let room_w = 1920 - 2 * MARGIN;
        let room_h = 984 - 184 - 240;
        let area_pct = (pw as u64 * ph as u64 * 100) / (room_w as u64 * room_h as u64);
        assert!(pw >= room_w * 75 / 100 && ph >= room_h * 90 / 100 && area_pct >= 75, "1080p while_playing too small: {pw}x{ph} in {room_w}x{room_h} ({area_pct}%)");
        assert!(x >= MARGIN && x + pw <= 1920 - MARGIN);

        let (_hx, _hy, hpw, hph) = big_preview_rect(1920, 240, 984, 184, "headphone_pause");
        let h_area_pct = (hpw as u64 * hph as u64 * 100) / (room_w as u64 * room_h as u64);
        assert!(hpw >= room_w * 75 / 100 && h_area_pct >= 75, "1080p headphone_pause too small: {hpw}x{hph} ({h_area_pct}%)");

        // 1280x720 large preview room: w=1160, room_h=245 -> must cover >= 55% of width (was ~15% before!).
        let (_x7, _y7, pw7, ph7) = big_preview_rect(1280, 200, 624, 179, "while_playing");
        assert!(pw7 >= (1280 - 2 * MARGIN) * 55 / 100 && ph7 >= 220, "720p while_playing too small: {pw7}x{ph7}");

        // Value-reactive rendering: Off, Console desk, and Manual & notes each produce distinct previews.
        let mut text = Text::builtin();
        let render_wp = |mode: crate::lower_deck::LowerPlayMode, t: &mut Text| {
            let mut px = vec![0u32; 1200 * 440];
            let mut c = Canvas::new(&mut px, 1200, 440);
            crate::feature_previews::while_playing_in(&mut c, t, (0, 0, 1200, 440), mode);
            px
        };
        let off = render_wp(crate::lower_deck::LowerPlayMode::Off, &mut text);
        let desk = render_wp(crate::lower_deck::LowerPlayMode::ConsoleDesk, &mut text);
        let manual = render_wp(crate::lower_deck::LowerPlayMode::ManualNotes, &mut text);
        let diff = |a: &[u32], b: &[u32]| a.iter().zip(b).filter(|(p, q)| p != q).count();
        assert!(diff(&off, &desk) > 50_000, "Off vs Console desk must look unmistakably different");
        assert!(diff(&desk, &manual) > 50_000, "Console desk vs Manual & notes must look unmistakably different");
        assert!(diff(&off, &manual) > 50_000, "Off vs Manual & notes must look unmistakably different");

        // Headphone pause On vs Off must produce visibly distinct previews (dimmed paused vs bright playing).
        let render_hp = |on: bool, t: &mut Text| {
            let mut px = vec![0u32; 1200 * 440];
            let mut c = Canvas::new(&mut px, 1200, 440);
            crate::feature_previews::headphone_pause_in(&mut c, t, (0, 0, 1200, 440), on);
            px
        };
        let hp_on = render_hp(true, &mut text);
        let hp_off = render_hp(false, &mut text);
        assert!(diff(&hp_on, &hp_off) > 50_000, "Headphone pause On vs Off must differ clearly");

        // Live lower-screen tour preview renders distinct images for Off, Console desk, Manual & notes, and Companion.
        let render_lower = |p: &LowerTourPreview, t: &mut Text| {
            let mut px = vec![0u32; 640 * 480];
            let mut c = Canvas::new(&mut px, 640, 480);
            crate::feature_previews::paint_lower_tour_preview(&mut c, t, p);
            px
        };
        let l_off = render_lower(&LowerTourPreview::WhilePlaying(crate::lower_deck::LowerPlayMode::Off), &mut text);
        let l_desk = render_lower(&LowerTourPreview::WhilePlaying(crate::lower_deck::LowerPlayMode::ConsoleDesk), &mut text);
        let l_manual = render_lower(&LowerTourPreview::WhilePlaying(crate::lower_deck::LowerPlayMode::ManualNotes), &mut text);
        let l_comp = render_lower(
            &LowerTourPreview::Companion {
                version: "0.12.0".into(),
                feature_id: None,
                title: "Also new",
                detail: None,
                enabled: None,
                step: 2,
                total: 3,
            },
            &mut text,
        );
        assert!(diff(&l_off, &l_desk) > 50_000);
        assert!(diff(&l_desk, &l_manual) > 50_000);
        assert!(diff(&l_manual, &l_comp) > 50_000);
        // Lower-screen Off preview must be predominantly pure OLED black (>75% pure black pixels).
        let pure_black = l_off.iter().filter(|&&p| (p & 0x00ff_ffff) == 0).count();
        assert!(pure_black * 100 >= l_off.len() * 75, "lower Off preview must stay dark OLED black ({pure_black}/{})", l_off.len());
    }
}

/// `img` scaled to fit `w` x `h` with its shape kept, centred, the rest `bg`.
fn fitted(img: &Image, w: i32, h: i32, bg: u32) -> Image {
    let (iw, ih) = (img.w.max(1) as i64, img.h.max(1) as i64);
    let (fw, fh) = if iw * h as i64 > ih * w as i64 { (w, (ih * w as i64 / iw) as i32) } else { ((iw * h as i64 / ih) as i32, h) };
    let small = img.resized(fw.max(1), fh.max(1));
    let (w, h) = (w.max(1) as u32, h.max(1) as u32);
    let mut px = vec![bg; (w * h) as usize];
    let (ox, oy) = ((w - small.w) / 2, (h - small.h) / 2);
    for y in 0..small.h {
        let row = &small.px[(y * small.w) as usize..((y + 1) * small.w) as usize];
        let at = ((oy + y) * w + ox) as usize;
        px[at..at + small.w as usize].copy_from_slice(row);
    }
    Image { w, h, px }
}
