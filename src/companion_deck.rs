//! The companion deck: the lower display of a dual-screen handheld while a one-screen game of our player runs on the
//! upper one (docs/ANDROID-DUAL-SCREEN.md, "The companion deck"). It is the home of the lower screen's companion
//! (`LowerManualView.java`) in both While playing modes:
//!
//! - **Deck**: the first four save slots as cards (the save's own picture, when it was saved, Save and Load) and large
//!   touch buttons for Fast-forward, Screenshot, Mute, Pause menu and Screen off. Every button acts through the player's
//!   own functions (`android/player/src/player_lower.rs`) and the deck shows what the player says back: Fast-forward
//!   and Mute are lit while they are on, a slot shows its new picture once saved.
//! - **Achievements**: the running game's RetroAchievements as the session keeps them (`achievements/running.json`,
//!   written by the session, never fetched here), else the list kept for the account, page by page.
//! - The tab for the game's reading (its manual, map, box back or the Guide with the player's note) hands over to
//!   `LowerManualView`, which shows those itself.
//!
//! A tap never loses progress: Save into an empty slot saves at once; Load, and Save over a filled slot, light the button
//! first and act only on a second tap within [`ARM_FOR`], on the slots as they were when it lit ([`decide`]).
//!
//! DS, 3DS and GBA DS games never get the deck: their second screen is the game's own (`ds_dual`).
//!
//! Everything here is plain data, layout and painting, so the host tests and the snapshots run it as the player does.

use crate::{
    achievements::snapshot::{Entry, GameSet, Snapshot, State},
    gfx::{mix, Canvas},
    image::Image,
    palette::pal,
    retro,
    text::{Face, Text},
    type_scale,
};
use std::{sync::Arc, time::Duration};

/// The slots the deck shows, as the paused deck (`lower_deck::SLOTS`).
pub const SLOTS: usize = crate::lower_deck::SLOTS;

/// How long a lit Load or Save waits for its second tap.
pub const ARM_FOR: Duration = Duration::from_secs(4);

/// The smallest touch target, in millimetres on the panel (as the paused deck's controls, `console_deck::TOUCH_MM`).
pub const TOUCH_MM: f32 = 9.0;

/// The page the deck shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Page {
    #[default]
    Deck,
    Achievements,
}

/// What the tab of the game's reading is called: the first thing `LowerManualView` has for the game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reading {
    Manual,
    Map,
    Box,
    /// The Guide: controls, the player's own note and about the game.
    Notes,
}

impl Reading {
    /// `LowerManualPager`'s tab index (MANUAL 0, MAP 1, BOX 2, GUIDE 3); None for anything else.
    pub fn from_tab(tab: i32) -> Option<Reading> {
        match tab {
            0 => Some(Reading::Manual),
            1 => Some(Reading::Map),
            2 => Some(Reading::Box),
            3 => Some(Reading::Notes),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Reading::Manual => "Manual & notes",
            Reading::Map => "Map",
            Reading::Box => "Box",
            Reading::Notes => "Notes",
        }
    }
}

/// One slot card.
#[derive(Clone, Debug, Default)]
pub struct SlotCard {
    pub filled: bool,
    /// The save's own picture (`slots::own_preview`); None for an empty slot or a save without one.
    pub picture: Option<Arc<Image>>,
    /// When it was saved, Unix seconds.
    pub saved_at: Option<u64>,
}

/// The slots as they are on disk: whether each holds a save, its own picture and when it was written.
pub fn read_slots(base: &std::path::Path) -> [SlotCard; SLOTS] {
    std::array::from_fn(|i| {
        let state = crate::slots::state_path(base, i);
        if !state.is_file() {
            return SlotCard::default();
        }
        let picture = crate::slots::own_preview(&state).and_then(|p| crate::image::load_png(&p)).map(Arc::new);
        let saved_at = crate::slots::saved_at(base, i).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs());
        SlotCard { filled: true, picture, saved_at }
    })
}

/// A Load or Save lit by a first tap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Armed {
    pub slot: usize,
    pub load: bool,
    /// The slots' fingerprint when it lit (`lower_deck::slot_fingerprint`): the second tap acts only on these.
    pub print: u64,
    /// When it lit, in the caller's milliseconds.
    pub at_ms: u64,
}

impl Armed {
    pub fn live(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.at_ms) < ARM_FOR.as_millis() as u64
    }
}

/// The running game's achievements for the Achievements page.
#[derive(Clone, Debug, PartialEq)]
pub enum Trophies {
    /// The session's list (`Snapshot`): live progress, or what the session says instead (loading, offline, no set).
    Live(Snapshot),
    /// The list kept for the account (`GameSet`), when no session runs (offline start, or the set from an earlier day).
    Kept(GameSet),
}

impl Trophies {
    /// The list to show, earned last: what is still to do first, in the set's order.
    fn entries(&self) -> Vec<Entry> {
        let mut all: Vec<Entry> = match self {
            Trophies::Live(s) => s.achievements.clone(),
            Trophies::Kept(set) => set
                .achievements
                .iter()
                .map(|t| Entry { id: t.id, title: t.title.clone(), description: t.description.clone(), points: t.points, unlocked: t.is_unlocked(), ..Default::default() })
                .collect(),
        };
        all.sort_by_key(|e| e.unlocked);
        all
    }

    /// Earned of all, and points earned of all; None while there is no list.
    pub fn tally(&self) -> Option<(u32, u32, u32, u32)> {
        match self {
            Trophies::Live(s) if s.state == State::Ready && s.total > 0 => Some((s.unlocked, s.total, s.points_unlocked, s.points)),
            Trophies::Live(_) => None,
            Trophies::Kept(set) if set.has_set() => {
                let (mut u, mut p, mut pu) = (0, 0, 0);
                for t in &set.achievements {
                    p += t.points;
                    if t.is_unlocked() {
                        u += 1;
                        pu += t.points;
                    }
                }
                Some((u, set.achievements.len() as u32, pu, p))
            }
            Trophies::Kept(_) => None,
        }
    }

    /// What the page says without a list (the session's own sentence), None with one.
    pub fn waiting(&self) -> Option<String> {
        match self {
            _ if self.tally().is_some() => None,
            Trophies::Live(s) => Some(s.state_text()),
            Trophies::Kept(_) => Some("This game has no achievements yet.".into()),
        }
    }
}

/// Everything the deck shows.
#[derive(Clone, Debug, Default)]
pub struct Model {
    pub page: Page,
    pub title: String,
    pub slots: [SlotCard; SLOTS],
    /// The slots' fingerprint (`lower_deck::slot_fingerprint`) taken just before the cards were read: what the cards
    /// show. A slot's Save or Load acts only on these (`tap`); None before the first read.
    pub print: Option<u64>,
    pub fast_forward: bool,
    pub muted: bool,
    /// Why saves and loads can't be made now (Hardcore, a core without states, Kids mode...); None: they can.
    pub no_states: Option<String>,
    pub armed: Option<Armed>,
    /// The last thing a button did, or why it didn't ("Saved to slot 2", "Slot 3 is empty").
    pub message: String,
    pub reading: Option<Reading>,
    /// None: no RetroAchievements for this game (no account, no list kept), and no tab for them.
    pub trophies: Option<Trophies>,
    /// The Achievements page's first row.
    pub trophy_top: usize,
    /// Now, Unix seconds (for "saved 2 h ago").
    pub now_secs: u64,
}

/// What a place on the deck does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Tab(Page),
    Reading,
    Save(usize),
    Load(usize),
    FastForward,
    Screenshot,
    Mute,
    PauseMenu,
    ScreenOff,
    TrophiesUp,
    TrophiesDown,
}

/// What the player is asked to do (`decide`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Save into slot `.0`; the slots must still have fingerprint `.1`.
    Save(usize, u64),
    /// Load slot `.0`; the slots must still have fingerprint `.1`.
    Load(usize, u64),
    FastForward,
    Screenshot,
    Mute,
    PauseMenu,
}

/// What a tap comes to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// The player acts (`Action`).
    Act(Action),
    /// Light this Load or Save and say what the second tap does.
    Arm(Armed),
    /// Say why nothing happens.
    Refuse(String),
    Show(Page),
    /// Scroll the Achievements page by this many rows.
    Scroll(i32),
    /// The game's reading (`LowerManualView`).
    Reading,
    /// Black until a tap (`LowerManualView`).
    ScreenOff,
    Nothing,
}

/// What a tap on `hit` does with the deck as `model` shows it (`now_ms` the caller's clock). Save into an empty slot acts
/// at once; Load and Save over a save act only on a second tap while the first one's light is on and on the same slots;
/// a tap anywhere else puts the light out. Every slot action carries the fingerprint of the slots as the cards show them
/// (`Model::print`), never one read at the tap: the player then refuses it when the files changed since (`tap` reads
/// the cards again first, so the guard sees the slot as it is now).
pub fn decide(model: &Model, hit: Hit, now_ms: u64) -> Decision {
    let print = model.print.unwrap_or(0);
    let slot_hit = match hit {
        Hit::Save(i) => Some((i, false)),
        Hit::Load(i) => Some((i, true)),
        _ => None,
    };
    if let Some((slot, load)) = slot_hit {
        if slot >= SLOTS {
            return Decision::Nothing;
        }
        if let Some(why) = &model.no_states {
            return Decision::Refuse(why.clone());
        }
        let filled = model.slots[slot].filled;
        if load && !filled {
            return Decision::Refuse(format!("Slot {} is empty", slot + 1));
        }
        if !load && !filled {
            return Decision::Act(Action::Save(slot, print));
        }
        let again = model.armed.is_some_and(|a| a.slot == slot && a.load == load && a.live(now_ms) && a.print == print);
        if again {
            return Decision::Act(if load { Action::Load(slot, print) } else { Action::Save(slot, print) });
        }
        return Decision::Arm(Armed { slot, load, print, at_ms: now_ms });
    }
    match hit {
        Hit::Tab(page) => Decision::Show(page),
        Hit::Reading => Decision::Reading,
        Hit::FastForward => Decision::Act(Action::FastForward),
        Hit::Screenshot => Decision::Act(Action::Screenshot),
        Hit::Mute => Decision::Act(Action::Mute),
        Hit::PauseMenu => Decision::Act(Action::PauseMenu),
        Hit::ScreenOff => Decision::ScreenOff,
        Hit::TrophiesUp => Decision::Scroll(-1),
        Hit::TrophiesDown => Decision::Scroll(1),
        Hit::Save(_) | Hit::Load(_) => Decision::Nothing,
    }
}

/// Reads the slots into the model when their files changed since the cards were read (or were never read): the
/// fingerprint first, then the cards, so a save that lands in between shows as a change at the next look. True when
/// the cards were read again.
pub fn look_at_slots(model: &mut Model, base: &std::path::Path) -> bool {
    let print = crate::lower_deck::slot_fingerprint(base);
    if model.print == Some(print) {
        return false;
    }
    model.print = Some(print);
    model.slots = read_slots(base);
    true
}

/// A finger lifted at (`x`, `y`) on the deck picture of generation `tapped`, the picture last painted being generation
/// `painted` with places `layout`: what it comes to (`decide`). A tap on an older picture (one painted before a resize,
/// or before the light of a first tap was on the panel) does nothing: its places and its question are not the ones the
/// deck stands by now. A tap on a slot first reads the cards again when the slots' files changed since they were shown
/// (a save that came after the last look), and decides on the slots as they are: Save on a slot that was shown empty
/// but holds a save now asks first.
pub fn tap(model: &mut Model, layout: &Layout, painted: u64, tapped: u64, (x, y): (f32, f32), base: &std::path::Path, now_ms: u64) -> Option<(Hit, Decision)> {
    if painted == 0 || tapped != painted {
        return None;
    }
    let hit = layout.hit_at(x as i32, y as i32)?;
    if matches!(hit, Hit::Save(_) | Hit::Load(_)) {
        // An asynchronous repaint may still be showing the previous question (or no question).
        if layout.armed != model.armed {
            return None;
        }
        look_at_slots(model, base);
    }
    Some((hit, decide(model, hit, now_ms)))
}

/// What a lit button says under the slots.
pub fn armed_line(a: &Armed) -> String {
    if a.load {
        format!("Tap Load again to go back to slot {}.", a.slot + 1)
    } else {
        format!("Tap Save again to replace slot {}.", a.slot + 1)
    }
}

/// A rectangle: x, y, w, h.
pub type Rect = (i32, i32, i32, i32);

/// Where each place of the deck was painted, for the taps.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    /// Exactly the question painted alongside these hit targets.
    armed: Option<Armed>,
    pub hits: Vec<(Hit, Rect)>,
    /// The smallest touch target asked for, in pixels.
    pub touch: i32,
    /// How many achievements the Achievements page shows at once (0 on the Deck).
    pub page_rows: usize,
}

impl Layout {
    /// The place under (x, y), or the nearest one within a thumb's slack (a quarter of the touch target) around it.
    pub fn hit_at(&self, x: i32, y: i32) -> Option<Hit> {
        let slack = self.touch / 4;
        let dist = |(rx, ry, rw, rh): Rect| {
            let dx = (rx - x).max(x - (rx + rw - 1)).max(0);
            let dy = (ry - y).max(y - (ry + rh - 1)).max(0);
            dx.max(dy)
        };
        self.hits.iter().map(|&(h, r)| (dist(r), h)).filter(|(d, _)| *d <= slack).min_by_key(|(d, _)| *d).map(|(_, h)| h)
    }

    pub fn rect(&self, hit: Hit) -> Option<Rect> {
        self.hits.iter().find(|(h, _)| *h == hit).map(|(_, r)| *r)
    }
}

/// The smallest touch target on a panel of `ppi` pixels an inch with Android's density class `density_dpi`: the larger
/// of `TOUCH_MM` and Android's 48 dp. Unknown density: a ninth of the panel's height.
pub fn touch_px(ppi: Option<f32>, density_dpi: f32, h: i32) -> i32 {
    let mm = ppi.filter(|p| p.is_finite() && *p > 0.0).map(|p| (p / 25.4 * TOUCH_MM).round() as i32);
    let dp = (density_dpi.is_finite() && density_dpi > 0.0).then(|| (48.0 * density_dpi / 160.0).round() as i32);
    match (mm, dp) {
        (None, None) => (h / 9).max(48),
        (a, b) => a.unwrap_or(0).max(b.unwrap_or(0)),
    }
}

/// The face for the deck's quieter words: Barlow Medium, and in Retro the title letters, as Departure Mono's body steps
/// fall a whole step under the tabs on a 1920x1080 panel (under a millimetre there).
fn body() -> Face {
    if retro::on() { Face::Title } else { Face::Body }
}

fn panel(c: &mut Canvas, (x, y, w, h): Rect, fill: u32) {
    if retro::on() {
        retro::window(c, x, y, w, h, 14, fill);
    } else {
        c.round_rect(x, y, w, h, (h / 6).clamp(8, 20), fill);
    }
}

fn button(c: &mut Canvas, (x, y, w, h): Rect, fill: u32) {
    if retro::on() {
        retro::pill(c, x, y, w, h, (h / 4).min(16), fill);
    } else {
        c.round_rect(x, y, w, h, (h / 4).clamp(8, 22), fill);
    }
}

/// A word centred in `r`, fitted to its width.
fn centred(c: &mut Canvas, text: &mut Text, face: Face, px: u32, (x, y, w, h): Rect, color: u32, words: &str) {
    let fitted = text.fit(face, px, words, w - 16);
    let tw = text.width(face, px, &fitted);
    text.draw(c, face, px, x + (w - tw) / 2, y + h / 2 + type_scale::mid(px), color, &fitted);
}

/// The glyph of an action button, `s` pixels square at (x, y): plain shapes on whole pixels, crisp in both styles.
fn glyph(c: &mut Canvas, hit: Hit, model: &Model, x: i32, y: i32, s: i32, color: u32, back: u32) {
    let u = (s / 12).max(2);
    let tri = |c: &mut Canvas, x0: i32, w: i32| {
        // A play triangle pointing right, `w` wide and `s` high.
        for row in 0..s {
            let half = s / 2;
            let reach = w * (half - (row - half).abs()) / half.max(1);
            if reach > 0 {
                c.rect(x0, y + row, reach, 1, color);
            }
        }
    };
    match hit {
        Hit::FastForward => {
            tri(c, x, s / 2);
            tri(c, x + s / 2, s / 2);
        }
        Hit::PauseMenu => {
            c.rect(x + s / 5, y, s / 4, s, color);
            c.rect(x + s - s / 5 - s / 4, y, s / 4, s, color);
        }
        Hit::Screenshot => {
            c.rect(x + s / 3, y + s / 8, s / 3, s / 8, color);
            c.rect(x, y + s / 4, s, s * 5 / 8, color);
            let r = s / 5;
            c.disc(x + s / 2, y + s / 4 + s * 5 / 16, r + u, back);
            c.disc(x + s / 2, y + s / 4 + s * 5 / 16, r - u / 2, color);
        }
        Hit::Mute => {
            c.rect(x, y + s / 3, s / 4, s / 3, color);
            for i in 0..s / 3 {
                c.rect(x + s / 4 + i, y + s / 3 - i, 1, s / 3 + 2 * i, color);
            }
            let ox = x + s * 2 / 3;
            if model.muted {
                for i in 0..s / 3 {
                    c.rect(ox + i, y + s / 3 + i, u, u, color);
                    c.rect(ox + s / 3 - i - u, y + s / 3 + i, u, u, color);
                }
            } else {
                c.rect(ox, y + s * 3 / 8, u, s / 4, color);
                c.rect(ox + 2 * u + 1, y + s / 4, u, s / 2, color);
            }
        }
        Hit::ScreenOff => {
            c.disc(x + s / 2, y + s / 2, s / 2 - u, color);
            c.disc(x + s / 2 + s / 5, y + s / 2 - s / 6, s / 2 - u, back);
        }
        _ => {}
    }
}

/// Paints the deck at the canvas's size (the panel's own pixels, 1:1) and says where each place went. `touch`: the
/// smallest touch target in pixels (`touch_px`). `now_ms`: the caller's clock, for a lit button's light.
pub fn paint(c: &mut Canvas, text: &mut Text, model: &Model, touch: i32, now_ms: u64) -> Layout {
    let p = pal();
    c.clear(p.void);
    let (w, h) = (c.w, c.h);
    let pad = (w.min(h) / 36).clamp(16, 40);
    let gap = (pad * 2 / 3).max(10);
    let touch = touch.max(40);
    let mut layout = Layout { touch, ..Layout::default() };

    // The tabs, and Screen off at the right.
    let tab_px = 26;
    let mut tabs: Vec<(Hit, String)> = vec![(Hit::Tab(Page::Deck), "Deck".into())];
    if let Some(r) = model.reading {
        tabs.push((Hit::Reading, r.label().into()));
    }
    if model.trophies.is_some() {
        tabs.push((Hit::Tab(Page::Achievements), "Achievements".into()));
    }
    let off_w = (text.width(Face::Title, tab_px, "Screen off") + touch * 3 / 4 + 32).max(touch * 2);
    let off = (w - pad - off_w, pad, off_w, touch);
    let room = (off.0 - gap - pad).max(touch);
    let wanted: Vec<i32> = tabs.iter().map(|(_, l)| (text.width(Face::Title, tab_px, l) + 48).max(touch * 3 / 2)).collect();
    let total: i32 = wanted.iter().sum::<i32>() + gap * (tabs.len() as i32 - 1).max(0);
    let shrink = if total > room { room as f32 / total as f32 } else { 1.0 };
    let mut x = pad;
    for ((hit, label), want) in tabs.iter().zip(&wanted) {
        let tw = ((*want as f32 * shrink) as i32).max(touch);
        let r = (x, pad, tw, touch);
        let on = match hit {
            Hit::Tab(page) => *page == model.page,
            _ => false,
        };
        button(c, r, if on { p.select } else { p.pill });
        centred(c, text, Face::Title, tab_px, r, if on { p.ink } else { p.chalk }, label);
        layout.hits.push((*hit, r));
        x += tw + gap;
    }
    button(c, off, p.pill);
    let gs = (touch * 2 / 5).max(18);
    glyph(c, Hit::ScreenOff, model, off.0 + 20, off.1 + (touch - gs) / 2, gs, p.dust, p.pill);
    let label_r = (off.0 + 20 + gs, off.1, off.2 - 20 - gs, off.3);
    centred(c, text, Face::Title, tab_px, label_r, p.chalk, "Screen off");
    layout.hits.push((Hit::ScreenOff, off));

    let top = pad + touch + gap;
    match model.page {
        Page::Deck => paint_deck(c, text, model, &mut layout, (pad, top, w - 2 * pad, h - top - pad), gap, now_ms),
        Page::Achievements => paint_trophies(c, text, model, &mut layout, (pad, top, w - 2 * pad, h - top - pad), gap),
    }
    layout
}

fn paint_deck(c: &mut Canvas, text: &mut Text, model: &Model, layout: &mut Layout, (x0, y0, w, h): Rect, gap: i32, now_ms: u64) {
    let p = pal();
    let touch = layout.touch;
    // One size for the deck's words (26, as the tabs): Departure Mono paints whole steps only, and a smaller size
    // fell a whole step below the tabs on a 1920x1080 panel in Large.
    let head_px = 26;
    let line_px = 26;
    let msg_px = 26;
    let head_h = type_scale::line(head_px, 8);
    let msg_h = type_scale::line(msg_px, 10);
    let glyph_s = (touch * 2 / 5).max(22);
    let action_px = 26;
    let action_h = touch.max(glyph_s + type_scale::line(action_px, 6) + 28);

    // The cards as tall as their picture, name and buttons need; what is left goes above them, between them and the
    // actions, and under the actions, in thirds.
    let card_w = (w - gap * (SLOTS as i32 - 1)) / SLOTS as i32;
    let inset = (gap * 2 / 3).max(8);
    let name_px = 26;
    let name_h = type_scale::line(name_px, 4) + type_scale::line(line_px, 6);
    let fixed = 2 * inset + 8 + name_h + 10 + touch;
    let room = (h - msg_h - gap - action_h) - gap - (head_h + gap / 2);
    let pic_w = card_w - 2 * inset;
    let pic_h = (pic_w * 3 / 4).min(room - fixed).max(0);
    let card_h = fixed + pic_h;
    let shift = (room - card_h).max(0) / 3;
    let cards_top = y0 + shift + head_h + gap / 2;
    let actions_top = cards_top + card_h + gap + shift;

    // "Save slots" and the game's name.
    let base = y0 + shift + type_scale::px(head_px) as i32;
    let said = text.width(body(), head_px, "Save slots");
    text.draw(c, body(), head_px, x0 + 4, base, p.dust, "Save slots");
    if !model.title.is_empty() {
        let room = w - said - 40;
        let t = text.literal(|t| t.fit(body(), head_px, &model.title, room));
        let tw = text.literal(|tx| tx.width(body(), head_px, &t));
        text.literal(|tx| tx.draw(c, body(), head_px, x0 + w - tw - 4, base, p.dust, &t));
    }

    // A button on a card: lighter than the card, so it reads as one.
    layout.armed = model.armed.filter(|a| a.live(now_ms) && a.print == model.print.unwrap_or_default());
    let raised = mix(p.spine, p.chalk, 36);
    for i in 0..SLOTS {
        let slot = &model.slots[i];
        let cx = x0 + i as i32 * (card_w + gap);
        let armed = layout.armed.filter(|a| a.slot == i);
        panel(c, (cx, cards_top, card_w, card_h), if armed.is_some() { mix(p.spine, p.amber, 60) } else { p.spine });
        let pic = (cx + inset, cards_top + inset, pic_w, pic_h);
        if pic_h > 0 {
            c.rect(pic.0, pic.1, pic.2, pic.3, if slot.filled { 0 } else { mix(p.spine, p.void, 110) });
            match &slot.picture {
                Some(img) if img.w > 0 && img.h > 0 => {
                    let k = (pic.2 as f32 / img.w as f32).min(pic.3 as f32 / img.h as f32);
                    let (dw, dh) = ((img.w as f32 * k) as i32, (img.h as f32 * k) as i32);
                    c.blit_scaled(img, pic.0 + (pic.2 - dw) / 2, pic.1 + (pic.3 - dh) / 2, dw, dh);
                }
                _ => {
                    let words = if slot.filled { "Saved" } else { "Empty" };
                    centred(c, text, body(), line_px, pic, p.quiet, words);
                }
            }
        }
        let name_base = cards_top + inset + pic_h + 8 + type_scale::px(name_px) as i32;
        let name = format!("Slot {}", i + 1);
        text.draw(c, Face::Title, name_px, cx + inset, name_base, p.chalk, &name);
        // "Saved 3 days ago", or only "3 days ago" where the whole line doesn't fit (German "Gespeichert vor 3 Tagen").
        let when = match (slot.filled, slot.saved_at) {
            (true, Some(t)) => {
                let ago = crate::play_time::ago_from(t, model.now_secs);
                let full = format!("Saved {ago}");
                if text.width(body(), line_px, &full) <= card_w - 2 * inset { full } else { ago }
            }
            (true, None) => "Saved".into(),
            (false, _) => "Empty".into(),
        };
        let when = text.fit(body(), line_px, &when, card_w - 2 * inset);
        text.draw(c, body(), line_px, cx + inset, name_base + type_scale::line(line_px, 6), p.dust, &when);

        // Save and Load side by side.
        let by = cards_top + card_h - inset - touch;
        let bw = (card_w - 3 * inset) / 2;
        let save = (cx + inset, by, bw, touch);
        let load = (cx + 2 * inset + bw, by, card_w - 3 * inset - bw, touch);
        let blocked = model.no_states.is_some();
        let lit_save = armed.is_some_and(|a| !a.load);
        let lit_load = armed.is_some_and(|a| a.load);
        // Save stands out where it is the thing to do (an empty slot); Load is there only for a slot that holds a save.
        let sunk = mix(p.spine, p.void, 90);
        let (save_fill, save_ink) = if blocked {
            (sunk, p.quiet)
        } else if lit_save {
            (p.amber, p.ink)
        } else if slot.filled {
            (raised, p.chalk)
        } else {
            (p.select, p.ink)
        };
        let (load_fill, load_ink) = if blocked || !slot.filled { (sunk, p.quiet) } else if lit_load { (p.amber, p.ink) } else { (raised, p.chalk) };
        button(c, save, save_fill);
        button(c, load, load_fill);
        centred(c, text, Face::Title, 26, save, save_ink, if lit_save { "Replace?" } else { "Save" });
        centred(c, text, Face::Title, 26, load, load_ink, if lit_load { "Load?" } else { "Load" });
        layout.hits.push((Hit::Save(i), save));
        layout.hits.push((Hit::Load(i), load));
    }

    // The actions.
    let actions = [Hit::FastForward, Hit::Screenshot, Hit::Mute, Hit::PauseMenu];
    let aw = (w - gap * (actions.len() as i32 - 1)) / actions.len() as i32;
    for (i, hit) in actions.iter().enumerate() {
        let r = (x0 + i as i32 * (aw + gap), actions_top, aw, action_h);
        let on = match hit {
            Hit::FastForward => model.fast_forward,
            Hit::Mute => model.muted,
            _ => false,
        };
        let (fill, ink) = if on { (p.amber, p.ink) } else { (p.pill, p.chalk) };
        button(c, r, fill);
        let label = match hit {
            Hit::FastForward => "Fast-forward",
            Hit::Screenshot => "Screenshot",
            Hit::Mute if model.muted => "Muted",
            Hit::Mute => "Mute",
            _ => "Pause menu",
        };
        let label_h = type_scale::line(action_px, 6);
        let block = glyph_s + 10 + label_h;
        let gy = r.1 + (r.3 - block) / 2;
        glyph(c, *hit, model, r.0 + (r.2 - glyph_s) / 2, gy, glyph_s, ink, fill);
        centred(c, text, Face::Title, action_px, (r.0, gy + glyph_s + 10, r.2, label_h), ink, label);
        layout.hits.push((*hit, r));
    }

    // The line: a lit button's question, else what the last tap did.
    let line = match layout.armed {
        Some(a) => armed_line(&a),
        None if !model.message.is_empty() => model.message.clone(),
        None => model.no_states.clone().unwrap_or_default(),
    };
    if !line.is_empty() {
        let fitted = text.fit(body(), msg_px, &line, w - 8);
        let tw = text.width(body(), msg_px, &fitted);
        let color = if layout.armed.is_some() { p.amber } else { p.soft };
        text.draw(c, body(), msg_px, x0 + (w - tw) / 2, y0 + h - msg_h / 2 + type_scale::mid(msg_px), color, &fitted);
    }
}

/// How many achievement rows fit `h` pixels.
fn trophy_rows(h: i32) -> usize {
    let row = type_scale::line(26, 6) + type_scale::line(26, 6) + 22;
    (h / row.max(1)).max(1) as usize
}

fn paint_trophies(c: &mut Canvas, text: &mut Text, model: &Model, layout: &mut Layout, (x0, y0, w, h): Rect, gap: i32) {
    let p = pal();
    let Some(trophies) = &model.trophies else { return };
    let touch = layout.touch;
    let head_px = 30;
    let head_h = type_scale::line(head_px, 8);
    let sub_px = 26;

    // The tally and its bar.
    let box_h = head_h + type_scale::line(sub_px, 8) + 46;
    panel(c, (x0, y0, w, box_h), p.pill);
    let tally = trophies.tally();
    let head = match tally {
        Some((u, t, _, _)) => format!("{u} / {t}"),
        None => "Achievements".into(),
    };
    let base = y0 + 14 + type_scale::px(head_px) as i32;
    let hw = text.width(Face::Title, head_px, &head);
    text.draw(c, Face::Title, head_px, x0 + 24, base, p.chalk, &head);
    let sub = match tally {
        Some((_, _, pu, pt)) => format!("{pu} of {pt} points"),
        None => String::new(),
    };
    if !sub.is_empty() {
        let fitted = text.fit(body(), sub_px, &sub, (w - hw - 72).max(40));
        text.draw(c, body(), sub_px, x0 + 24 + hw + 24, base, p.dust, &fitted);
    }
    let pct = tally.map_or(0, |(u, t, _, _)| crate::achievements::case_line::percent(u, t));
    let bar_y = base + type_scale::line(sub_px, 8) - 4;
    crate::trophy_browser::paint_progress_bar(c, x0 + 24, bar_y, w - 48, 12, pct, p.amber, mix(p.void, p.chalk, 30));

    let list_top = y0 + box_h + gap;
    if let Some(waiting) = trophies.waiting() {
        let mut ly = list_top + 40;
        for line in text.wrap_prose(body(), 26, &waiting, w - 40).into_iter().take(4) {
            text.draw(c, body(), 26, x0 + 20, ly, p.dust, &line);
            ly += type_scale::line(26, 8);
        }
        return;
    }
    let entries = trophies.entries();
    let rows = trophy_rows(y0 + h - list_top);
    let first = model.trophy_top.min(entries.len().saturating_sub(1));
    let title_px = 26;
    let desc_px = 26;
    let row_h = type_scale::line(title_px, 6) + type_scale::line(desc_px, 6) + 22;
    let nav_w = touch * 3 / 2;
    let list_w = w - nav_w - gap;
    let mut y = list_top;
    for e in entries.iter().skip(first).take(rows) {
        panel(c, (x0, y, list_w, row_h - 8), p.spine);
        let mark = (row_h - 8) / 3;
        let (mx, my) = (x0 + 18 + mark / 2, y + (row_h - 8) / 2);
        if e.unlocked {
            c.disc(mx, my, mark / 2, p.amber);
        } else {
            c.ring(mx, my, mark / 2, 3, p.quiet);
        }
        let tx = x0 + 36 + mark;
        let pts = crate::trophy_browser::points_label(e.points);
        let pw = text.width(body(), desc_px, &pts);
        text.draw(c, body(), desc_px, x0 + list_w - 18 - pw, y + 10 + type_scale::px(title_px) as i32, p.dust, &pts);
        let room = list_w - (tx - x0) - pw - 40;
        let t = text.literal(|t| t.fit(Face::Title, title_px, &e.title, room));
        text.literal(|tx_| tx_.draw(c, Face::Title, title_px, tx, y + 10 + type_scale::px(title_px) as i32, if e.unlocked { p.chalk } else { p.text }, &t));
        let about = if e.progress.is_empty() { e.description.clone() } else { format!("{} · {}", e.progress, e.description) };
        let d = text.literal(|t| t.fit(body(), desc_px, &about, list_w - (tx - x0) - 20));
        text.literal(|tx_| tx_.draw(c, body(), desc_px, tx, y + 10 + type_scale::line(title_px, 6) + type_scale::px(desc_px) as i32, p.dust, &d));
        y += row_h;
    }
    // Up and Down beside the list, while it is longer than the page.
    if entries.len() > rows {
        let nx = x0 + w - nav_w;
        let up = (nx, list_top, nav_w, touch.max((y0 + h - list_top - gap) / 2));
        let down = (nx, list_top + up.3 + gap, nav_w, y0 + h - list_top - up.3 - gap);
        for (r, hit, can) in [(up, Hit::TrophiesUp, first > 0), (down, Hit::TrophiesDown, first + rows < entries.len())] {
            button(c, r, if can { p.pill } else { mix(p.pill, p.void, 50) });
            let s = touch / 3;
            let (cx, cy) = (r.0 + r.2 / 2, r.1 + r.3 / 2);
            let ink = if can { p.chalk } else { p.quiet };
            for row in 0..s / 2 {
                let reach = row * 2 + 2;
                let yy = if hit == Hit::TrophiesUp { cy - s / 4 + row } else { cy + s / 4 - row };
                c.rect(cx - reach / 2, yy, reach, 1, ink);
            }
            layout.hits.push((hit, r));
        }
    }
    layout.page_rows = rows;
}

/// The Achievements page's first row after scrolling `by` pages from where it is, `rows` a page (`Layout::page_rows`):
/// never past the page that shows the last one.
pub fn scrolled(model: &Model, by: i32, rows: usize) -> usize {
    let n = model.trophies.as_ref().map_or(0, |t| if t.waiting().is_some() { 0 } else { t.entries().len() });
    let rows = rows.max(1);
    let last = n.saturating_sub(rows);
    let next = model.trophy_top as i64 + by as i64 * rows as i64;
    next.clamp(0, last as i64) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        font_style::{FontStyle, RetroLetters},
        settings::TextSize,
    };

    fn filled(which: [bool; SLOTS]) -> Model {
        Model { slots: std::array::from_fn(|i| SlotCard { filled: which[i], picture: None, saved_at: Some(1_000) }), now_secs: 4_600, title: "Golden Sun".into(), ..Model::default() }
    }

    fn with_print(m: &Model, print: u64) -> Model {
        Model { print: Some(print), ..m.clone() }
    }

    /// A tap never loses progress: an empty slot saves at once, a filled one asks first (Load and Save alike) and acts
    /// only on a second tap within the light, on the very slots it lit on.
    #[test]
    fn load_and_replacing_a_save_take_two_taps_and_an_empty_slot_saves_at_once() {
        let mut m = filled([true, false, true, false]);
        assert_eq!(decide(&with_print(&m, 7), Hit::Save(1), 0), Decision::Act(Action::Save(1, 7)), "empty slot: saved at once");
        assert_eq!(decide(&with_print(&m, 7), Hit::Load(1), 0), Decision::Refuse("Slot 2 is empty".into()));

        let Decision::Arm(lit) = decide(&with_print(&m, 7), Hit::Load(0), 1_000) else { panic!("first Load tap only lights") };
        m.armed = Some(lit);
        assert_eq!(decide(&with_print(&m, 7), Hit::Load(0), 3_000), Decision::Act(Action::Load(0, 7)), "second tap loads");
        assert!(matches!(decide(&with_print(&m, 7), Hit::Load(0), 1_000 + ARM_FOR.as_millis() as u64), Decision::Arm(_)), "too late: lights again");
        assert!(matches!(decide(&with_print(&m, 8), Hit::Load(0), 2_000), Decision::Arm(_)), "the slots changed since: lights again");
        assert!(matches!(decide(&with_print(&m, 7), Hit::Load(2), 2_000), Decision::Arm(_)), "another slot's light is its own");
        assert!(matches!(decide(&with_print(&m, 7), Hit::Save(0), 2_000), Decision::Arm(_)), "a lit Load never saves");

        let Decision::Arm(lit) = decide(&with_print(&m, 7), Hit::Save(2), 5_000) else { panic!("Save over a save lights first") };
        assert!(!lit.load);
        m.armed = Some(lit);
        assert!(armed_line(&lit).contains("replace slot 3"));
        assert_eq!(decide(&with_print(&m, 7), Hit::Save(2), 6_000), Decision::Act(Action::Save(2, 7)));
        assert!(matches!(decide(&with_print(&m, 7), Hit::Load(2), 6_000), Decision::Arm(_)), "a lit Save never loads");
    }

    #[test]
    fn hardcore_or_a_core_without_states_refuses_every_slot_and_says_why() {
        let mut m = filled([true, false, false, false]);
        m.no_states = Some("Hardcore is on: no saves or loads.".into());
        for hit in [Hit::Save(0), Hit::Load(0), Hit::Save(1)] {
            assert_eq!(decide(&with_print(&m, 1), hit, 0), Decision::Refuse("Hardcore is on: no saves or loads.".into()), "{hit:?}");
        }
        assert_eq!(decide(&with_print(&m, 1), Hit::FastForward, 0), Decision::Act(Action::FastForward), "the rest still works");
    }

    fn paint_at(w: u32, h: u32, model: &Model, touch: i32) -> (Vec<u32>, Layout) {
        let mut px = vec![0u32; (w * h) as usize];
        let mut c = Canvas::new(&mut px, w, h);
        let mut text = Text::new();
        let layout = paint(&mut c, &mut text, model, touch, 0);
        (px, layout)
    }

    fn overlaps((ax, ay, aw, ah): Rect, (bx, by, bw, bh): Rect) -> bool {
        ax < bx + bw && bx < ax + aw && ay < by + bh && by < ay + ah
    }

    fn trophies(n: u32, earned: u32) -> Trophies {
        let achievements = (0..n)
            .map(|i| Entry { id: i, title: format!("Trophy {i}"), description: "Find the hidden room in the old mill.".into(), points: 5 + i, unlocked: i < earned, ..Default::default() })
            .collect::<Vec<_>>();
        Trophies::Live(Snapshot { state: State::Ready, unlocked: earned, total: n, points: 100, points_unlocked: 25, achievements, ..Default::default() })
    }

    /// Every place a finger goes on the Retroid Pocket Duo's lower panel (1280x960 at 320 dpi) and on a 1920x1080 one
    /// is at least the touch target in both directions, inside the panel and clear of the others, in Normal and Large
    /// type and both styles, on both pages.
    #[test]
    fn every_button_is_a_whole_thumb_target_on_both_panels_in_every_style_and_size() {
        for (w, h) in [(1280u32, 960u32), (1920, 1080)] {
            let touch = touch_px(Some(320.0), 320.0, h as i32);
            assert!(touch >= 96, "48 dp at 320 dpi is 96 px");
            for style in [FontStyle::Barlow, FontStyle::Retro] {
                let _s = crate::font_style::for_this_thread(style, RetroLetters::Departure);
                for size in [TextSize::Normal, TextSize::Large] {
                    type_scale::set(size);
                    for page in [Page::Deck, Page::Achievements] {
                        let mut m = filled([true, false, true, false]);
                        m.page = page;
                        m.reading = Some(Reading::Manual);
                        m.trophies = Some(trophies(30, 4));
                        let (_, l) = paint_at(w, h, &m, touch);
                        let what = format!("{w}x{h} {style:?} {size:?} {page:?}");
                        assert!(l.hits.len() >= if page == Page::Deck { 3 + 2 * SLOTS + 4 + 1 } else { 6 }, "{what}: {:?}", l.hits);
                        for (i, &(hit, r)) in l.hits.iter().enumerate() {
                            assert!(r.2 >= touch && r.3 >= touch, "{what}: {hit:?} {r:?} under {touch} px");
                            assert!(r.0 >= 0 && r.1 >= 0 && r.0 + r.2 <= w as i32 && r.1 + r.3 <= h as i32, "{what}: {hit:?} {r:?} off the panel");
                            for &(other, o) in &l.hits[i + 1..] {
                                assert!(!overlaps(r, o), "{what}: {hit:?} {r:?} overlaps {other:?} {o:?}");
                            }
                            let (cx, cy) = (r.0 + r.2 / 2, r.1 + r.3 / 2);
                            assert_eq!(l.hit_at(cx, cy), Some(hit), "{what}: a tap in the middle of {hit:?}");
                        }
                    }
                }
            }
        }
        type_scale::set(TextSize::Normal);
    }

    /// The deck shows the player's state: Fast-forward and Mute light up while they are on, and Mute then says Muted.
    #[test]
    fn fast_forward_and_mute_light_up_while_they_are_on() {
        let touch = 113;
        let off = filled([false; SLOTS]);
        let on = Model { fast_forward: true, muted: true, ..off.clone() };
        let (a, la) = paint_at(1280, 960, &off, touch);
        let (b, lb) = paint_at(1280, 960, &on, touch);
        assert_eq!(la, lb, "same places");
        let p = pal();
        let count = |px: &[u32], r: Rect, colour: u32| {
            let mut n = 0;
            for y in r.1..r.1 + r.3 {
                for x in r.0..r.0 + r.2 {
                    n += (px[(y * 1280 + x) as usize] & 0xffffff == colour & 0xffffff) as usize;
                }
            }
            n
        };
        for hit in [Hit::FastForward, Hit::Mute] {
            let r = la.rect(hit).unwrap();
            let area = (r.2 * r.3) as usize;
            assert!(count(&a, r, p.amber) < area / 10, "{hit:?} off: not lit");
            assert!(count(&b, r, p.amber) > area / 2, "{hit:?} on: lit");
        }
        let r = la.rect(Hit::Screenshot).unwrap();
        assert_eq!(count(&a, r, p.amber), count(&b, r, p.amber), "Screenshot has no state");
    }

    /// The live list counts what the session counts, still-to-do first; without a list the page says why, and without
    /// RetroAchievements for the game there is no tab for it.
    #[test]
    fn achievements_show_the_sessions_tally_or_why_there_is_none() {
        let t = trophies(12, 3);
        assert_eq!(t.tally(), Some((3, 12, 25, 100)));
        assert!(!t.entries()[0].unlocked && t.entries()[11].unlocked, "still to do first");
        let loading = Trophies::Live(Snapshot { state: State::Loading, ..Default::default() });
        assert_eq!(loading.tally(), None);
        assert!(loading.waiting().unwrap().contains("Looking up"));
        let no_set = Trophies::Live(Snapshot { state: State::NoSet, ..Default::default() });
        assert!(no_set.waiting().unwrap().contains("no achievements"));

        let mut m = filled([false; SLOTS]);
        let (_, l) = paint_at(1280, 960, &m, 113);
        assert!(l.rect(Hit::Tab(Page::Achievements)).is_none(), "no RetroAchievements: no tab");
        assert!(l.rect(Hit::Reading).is_none(), "nothing to read: no tab");
        m.trophies = Some(t);
        m.reading = Some(Reading::Notes);
        let (_, l) = paint_at(1280, 960, &m, 113);
        assert!(l.rect(Hit::Tab(Page::Achievements)).is_some() && l.rect(Hit::Reading).is_some());
    }

    #[test]
    fn the_achievements_page_scrolls_a_page_at_a_time_and_stops_at_the_ends() {
        let mut m = filled([false; SLOTS]);
        m.page = Page::Achievements;
        m.trophies = Some(trophies(30, 4));
        let (_, l) = paint_at(1280, 960, &m, 113);
        let rows = l.page_rows;
        assert!((3..30).contains(&rows), "{rows} rows a page");
        assert_eq!(decide(&m, Hit::TrophiesDown, 0), Decision::Scroll(1));
        m.trophy_top = scrolled(&m, 1, rows);
        assert_eq!(m.trophy_top, rows);
        for _ in 0..10 {
            m.trophy_top = scrolled(&m, 1, rows);
        }
        assert_eq!(m.trophy_top, 30 - rows, "the last page ends with the last one");
        m.trophy_top = scrolled(&m, -20, rows);
        assert_eq!(m.trophy_top, 0);
    }

    fn centre(layout: &Layout, hit: Hit) -> (f32, f32) {
        let (x, y, w, h) = layout.rect(hit).unwrap_or_else(|| panic!("{hit:?} is painted"));
        ((x + w / 2) as f32, (y + h / 2) as f32)
    }

    /// A save that lands after the cards were read (between two looks) never lets the first tap on the slot that was
    /// shown empty overwrite it: the tap reads the cards again, the slot is filled now and Save asks first. The second
    /// tap carries the fingerprint of the slots as they are, so the player's own check lets it through.
    #[test]
    fn a_save_that_lands_after_the_last_look_makes_the_first_tap_ask_instead_of_overwriting() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("gba").join("Golden Sun");
        std::fs::create_dir_all(base.parent().unwrap()).unwrap();
        let mut m = Model { title: "Golden Sun".into(), ..Model::default() };
        assert!(look_at_slots(&mut m, &base));
        assert!(!m.slots[1].filled, "shown empty");
        let shown = m.print;
        let (_, layout) = paint_at(1280, 720, &m, 60);
        let at = centre(&layout, Hit::Save(1));

        // The pause menu's save (or the hotkey's) writes slot 2 before the deck looks again.
        std::fs::write(crate::slots::state_path(&base, 1), b"state").unwrap();

        let Some((Hit::Save(1), first)) = tap(&mut m, &layout, 5, 5, at, &base, 100) else { panic!("Save on slot 2 hit") };
        let Decision::Arm(lit) = first else { panic!("the first tap must not save over the new save: {first:?}") };
        assert!(m.slots[1].filled, "the card shows the save now");
        assert_ne!(m.print, shown);
        m.armed = Some(lit);
        let (_, layout) = paint_at(1280, 720, &m, 60);
        let Some((_, second)) = tap(&mut m, &layout, 6, 6, centre(&layout, Hit::Save(1)), &base, 900) else { panic!("hit") };
        assert_eq!(second, Decision::Act(Action::Save(1, crate::lower_deck::slot_fingerprint(&base))), "the second tap replaces it, on the slots as they are");
    }

    /// Every tap names the picture it was made on. A tap on an older picture (before a resize, or before the first
    /// tap's light reached the panel) does nothing: it never hits a place that moved, nor confirms a question that was
    /// not on the panel yet.
    #[test]
    fn a_tap_on_an_older_picture_does_nothing_and_never_confirms() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("gba").join("Golden Sun");
        std::fs::create_dir_all(base.parent().unwrap()).unwrap();
        std::fs::write(crate::slots::state_path(&base, 0), b"state").unwrap();
        let mut m = Model { title: "Golden Sun".into(), ..Model::default() };
        look_at_slots(&mut m, &base);
        let (_, layout) = paint_at(1280, 720, &m, 60);
        let load = centre(&layout, Hit::Load(0));

        assert_eq!(tap(&mut m, &layout, 3, 2, load, &base, 0), None, "a tap on the picture before this one");
        let Some((_, Decision::Arm(lit))) = tap(&mut m, &layout, 3, 3, load, &base, 0) else { panic!("the first Load tap lights") };
        m.armed = Some(lit);
        let (_, lit_layout) = paint_at(1280, 720, &m, 60);
        // The lit picture is generation 4; the panel still shows 3 when the finger comes down again.
        assert_eq!(tap(&mut m, &lit_layout, 4, 3, load, &base, 200), None, "a second tap before the light was shown never loads");
        assert_eq!(tap(&mut m, &lit_layout, 4, 4, centre(&lit_layout, Hit::Load(0)), &base, 300).map(|t| t.1), Some(Decision::Act(Action::Load(0, m.print.unwrap()))), "on the lit picture it loads");
    }

    /// The cards read the slots from disk: which hold a save, the save's own picture and when it was written.
    #[test]
    fn the_cards_show_each_saves_own_picture_and_leave_empty_slots_empty() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("gba").join("Golden Sun");
        std::fs::create_dir_all(base.parent().unwrap()).unwrap();
        let state = crate::slots::state_path(&base, 1);
        std::fs::write(&state, b"state").unwrap();
        let file = std::fs::File::create(crate::slots::preview_path(&state)).unwrap();
        let mut enc = png::Encoder::new(file, 4, 3);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&[200u8; 36]).unwrap();
        let cards = read_slots(&base);
        assert!(!cards[0].filled && cards[0].picture.is_none());
        assert!(cards[1].filled);
        assert_eq!(cards[1].picture.as_ref().map(|p| (p.w, p.h)), Some((4, 3)));
        assert!(cards[1].saved_at.is_some());
    }
}
