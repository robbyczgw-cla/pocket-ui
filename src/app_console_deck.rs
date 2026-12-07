//! Part of the pocket-ui binary: the console deck on a two-screen handheld's lower screen (`pocket_ui::console_deck`,
//! docs/DUAL-SCREEN.md, Variant C). The game the shelf rests on: its console standing on a wooden table, its cartridge,
//! card or disc on the table in front of it, and a strip with where you are. A plays the start right here: the medium
//! goes into the console's slot (the shelf start's pictures, slot and clock: `insert_scene`, `cabinet::insert_at`), the
//! slot lights up, the screen fades, and the screen goes off (or to the DS emulator). The upper screen keeps the shelf.
//!
//! Nothing here runs on a handheld with one screen: the deck is only made for the second window (`app_second_screen`).

use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use pocket_ui::cabinet::FormFactor;
use pocket_ui::cabinet_art::{self as art, Pic};
use pocket_ui::console_deck::{self, Layout};
use pocket_ui::gfx::{mix, Canvas};
use pocket_ui::insert_scene::{self, SlotAt};
use pocket_ui::media::Game;
use pocket_ui::palette::pal;
use pocket_ui::system_art::Sprite;
use pocket_ui::text::Face;

use super::app_cabinet::DeckGame;
use super::{App, Item};

/// What the deck plays: at rest, the start `.0` after A, the eject `.0` after the game ended, or the game in its console
/// under the pause menu (Cozy's way or Quick's: `.1`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Scene {
    Rest,
    Start(Duration, bool),
    Eject(Duration, bool),
    /// Under the pause menu; with the Continue pill when the menu's main page is in front.
    Paused(bool),
}

/// What the deck below shows: made once the selection has rested (`app_second_screen`), its pictures at the screen's
/// size on the first frame.
pub(crate) struct Deck {
    pub(crate) item: Option<Item>,
    /// The game's ROM, to find it again (a rescan renumbers the shelf).
    pub(crate) path: Option<PathBuf>,
    /// The console shown: the game's (`insert_scene::scene_system`) or the selected system's.
    console_system: Option<String>,
    title: String,
    /// Its slots as the card counts them (filled, all), read once when the deck is made.
    slots: Option<(usize, usize)>,
    /// Pictures at `made_at`'s size.
    made_at: (i32, i32),
    console: Option<Rc<Sprite>>,
    game: Option<DeckGame>,
    table: Option<Rc<Pic>>,
}

/// Where the console stands and its slot is, at rest.
struct Stand {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    slot: (i32, i32),
    /// The console's body width (what the medium is sized by going in).
    body: f32,
    /// The slot bar's colour: the console's own surface, darker.
    bar: u32,
}

impl App {
    /// The deck for `item` (None: a row that is no game or system).
    pub(crate) fn make_deck(&mut self, item: Option<Item>) -> Deck {
        let game = item.and_then(|i| self.card_game(i));
        let (title, console_system, path, slots) = match (item, game) {
            (Some(_), Some((system, name, path))) => {
                let slots = pocket_ui::game_card::CardSaves::of_core(&system, &path, super::stripe(&system), &self.core_for_path(&system, &path))
                    .map(|s| (s.filled.iter().filter(|f| **f).count(), s.filled.len()));
                let shown = insert_scene::scene_system(&system).to_string();
                (name, Some(shown), Some(path), slots)
            }
            (Some(Item::System(s)), _) => match self.systems.get(s) {
                Some(sys) => (sys.fullname.clone(), Some(insert_scene::scene_system(&sys.name).to_string()), None, None),
                None => (String::new(), None, None, None),
            },
            _ => (String::new(), None, None, None),
        };
        Deck { item, path, console_system, title, slots, made_at: (0, 0), console: None, game: None, table: None }
    }

    /// The deck's pictures at `w` x `h`: made on the first frame, again for a new size or a cover that came since.
    fn deck_pictures(&mut self, deck: &mut Deck, w: i32, h: i32) {
        let l = console_deck::layout(w, h);
        let case_h = deck_case_h(h);
        if deck.made_at != (w, h) {
            deck.made_at = (w, h);
            deck.console = deck.console_system.as_deref().and_then(|s| deck_console(s, &l));
            deck.game = None;
            deck.table = Some(self.deck_table_kept(w, h - l.table_top));
        }
        let Some(item) = deck.item.filter(|_| deck.path.is_some()) else { return };
        let stale = deck.game.as_ref().is_none_or(|g| !self.deck_game_current(item, case_h, g));
        if stale {
            deck.game = self.deck_game(item, case_h);
            // Sized from its console, as the real things are (`console_deck::medium_share`).
            if let (Some(game), Some(sp)) = (deck.game.as_mut(), deck.console.as_deref()) {
                let body = if pocket_ui::system_art::get(&game.shown).is_some() { insert_scene::slot_of(&game.shown).body } else { 1.0 };
                let handheld = matches!(game.ff, FormFactor::HandheldCart | FormFactor::CardBox | FormFactor::UmdCase);
                let want_w = (sp.w as f32 * body * console_deck::medium_share(game.kind, handheld)).round() as i32;
                if let Some(pic) = game.pic.as_ref().filter(|p| p.w > 0 && want_w > 0 && (p.w - want_w).abs() > 2) {
                    let want_h = (pic.h as f32 * want_w as f32 / pic.w as f32).round().max(1.0) as i32;
                    game.pic = Some(Rc::new(pic.scaled_smooth(want_w, want_h)));
                }
            }
        }
    }

    /// One frame of the deck in its `scene`; where the pause's Continue pill is, when it shows one (for a tap).
    pub(crate) fn paint_deck(&mut self, c: &mut Canvas, deck: &mut Deck, scene: Scene) -> Option<(i32, i32, i32, i32)> {
        let (w, h) = (c.w, c.h);
        // Covers and labels the shelf's reader has finished: taken in here too, so the deck never waits for a frame above;
        // the shelf then shows them as well.
        if self.cabinet_take_read() {
            self.request_redraw();
        }
        self.deck_pictures(deck, w, h);
        let l = console_deck::layout(w, h);
        c.clear(pal().void);
        // The table: its top from the back edge to the screen's foot, the strip lies over its front.
        if let Some(table) = &deck.table {
            art::blit(c, table, 0, l.table_top, 256, (0, h));
            // Darker towards the front: the light comes from above the shelf.
            art::dim(c, l.floor + (8.0 * l.k) as i32, h, 200);
        }
        let px = |n: f32| (n * l.k).round() as i32;
        // No header: the upper screen names the system right above.
        // A window too small to fit the console into (a moment of 1x1 while sway places it) paints no console.
        let stand = deck.console.clone().filter(|sp| sp.w > 0 && sp.h > 0).map(|sp| self.deck_stand(&l, &sp, deck));
        if let (Some(sp), Some(st)) = (deck.console.as_deref(), stand.as_ref()) {
            art::soft_shadow(c, st.x + st.w / 12, st.y + st.h - px(5.0), st.w - st.w / 6, px(9.0), px(12.0), 0.6, (0, h));
            c.blit_sprite(sp, st.x, st.y, 0);
        }
        let moment = match scene {
            Scene::Rest => None,
            Scene::Start(t, cozy) => Some(console_deck::moment(t, cozy)),
            Scene::Eject(t, cozy) => Some(console_deck::eject_moment(t, cozy)),
            Scene::Paused(_) => Some(console_deck::IN_SLOT),
        };
        if let (Some(game), Some(st)) = (deck.game.as_ref(), stand.as_ref()) {
            self.paint_deck_medium(c, &l, game, st, deck.console.as_deref(), moment);
        }
        let pill = self.paint_deck_strip(c, &l, deck, scene == Scene::Paused(true));
        if let Some(m) = moment.filter(|m| m.fade > 0.0) {
            c.fade((m.fade * 255.0) as u8);
        }
        pill
    }

    /// Where the console stands on the table (`l`) and where its slot is: the shelf start's slot (`insert_scene::slot_of`).
    fn deck_stand(&self, l: &Layout, sp: &Sprite, deck: &Deck) -> Stand {
        let (w, h) = (sp.w as i32, sp.h as i32);
        let foot = insert_scene::clear_rows_below(&sp.px, sp.w as usize);
        // Alone on the table (a system, no game): in the middle.
        let cx = if deck.path.is_some() { l.console_cx } else { l.strip.0 + l.strip.2 / 2 };
        let x = (cx - w / 2).min(cx + l.console_room.0 / 2 - w).max(0);
        let y = l.floor + foot - h;
        let system = deck.console_system.as_deref().unwrap_or(insert_scene::STAND_IN);
        let at = if pocket_ui::system_art::get(system).is_some() { insert_scene::slot_of(system) } else { SlotAt { x: 0.5, y: None, body: 1.0 } };
        let ff = deck.game.as_ref().map_or(FormFactor::ConsoleCart, |g| g.ff);
        let slot_y = y + at.y.map_or_else(
            || match ff {
                FormFactor::HandheldCart | FormFactor::CardBox => h / 14,
                FormFactor::ConsoleCart => h / 3,
                _ => h * 2 / 5,
            },
            |f| (f * h as f32) as i32,
        );
        let slot_x = x + (at.x * w as f32) as i32;
        let bar = {
            let (sx, sy) = (((slot_x - x).max(0) as u32).min(sp.w - 1), ((slot_y - y).max(0) as u32).min(sp.h - 1));
            let p = sp.px[(sy * sp.w + sx) as usize];
            if p >> 24 > 200 { mix(p & 0xffffff, 0x0c0c0d, 170) } else { 0x0c0c0d }
        };
        Stand { x, y, w, h, slot: (slot_x, slot_y), body: w as f32 * at.body, bar }
    }

    /// The medium: at rest on the table left of the console, or on its way in (`m`), as the shelf start sizes it at the slot.
    fn paint_deck_medium(&mut self, c: &mut Canvas, l: &Layout, game: &DeckGame, st: &Stand, console: Option<&Sprite>, m: Option<console_deck::Moment>) {
        if insert_scene::lights_up_only(&game.shown) {
            return;
        }
        let Some(pic) = game.pic.clone() else { return };
        let k = l.k;
        let px = |n: f32| (n * k).round() as i32;
        let m = m.unwrap_or(console_deck::Moment { fly: 0.0, sink: 0.0, glow: 0.0, fade: 0.0 });
        let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
        let (gw, gh) = (pic.w as f32, pic.h as f32);
        // Between the table's left edge and the console: close to it, never under it.
        let left = l.strip.0 as f32;
        let rest_x = ((left + st.x as f32) / 2.0).max(left + gw / 2.0).min(st.x as f32 - gw / 2.0 - 12.0 * k);
        let rest = (rest_x, l.floor as f32 - gh / 2.0);
        // Going into the slot (or coming up out of it): cut at the slot's edge. On its way between the table and the slot it
        // is whole, in front of the console (it vanished half way there before, and on the way back out).
        let clip_bottom = if console_deck::cut_at_slot(&m) { st.slot.1 } else { c.h };
        if m.fly == 0.0 {
            art::soft_shadow(c, rest.0 as i32 - pic.w * 2 / 5, l.floor - px(5.0), pic.w * 4 / 5, px(8.0), px(10.0), 0.5, (0, c.h));
        }
        if game.kind.is_round() {
            let r0 = gh / 2.0;
            let r1 = insert_scene::over_drive(game.kind, st.body, k);
            let end = (st.slot.0 as f32, st.slot.1 as f32 - r1);
            let r = lerp(r0, r1, m.fly);
            let (x, y) = (lerp(rest.0, end.0, m.fly), lerp(rest.1, end.1, m.fly) + m.sink * 2.0 * r1);
            if m.fly > 0.0 {
                c.round_rect(st.slot.0 - r1 as i32 - px(10.0), st.slot.1 - px(4.0), 2 * r1 as i32 + px(20.0), px(9.0), px(4.0), st.bar);
            }
            let (dh, dw) = (2.0 * r, 2.0 * r * gw / gh.max(1.0));
            if (dh as i32, dw as i32) == (pic.h, pic.w) {
                art::blit(c, &pic, (x - dw / 2.0) as i32, (y - dh / 2.0) as i32, 256, (0, clip_bottom));
            } else {
                art::blit_scaled(c, &pic, (x - dw / 2.0) as i32, (y - dh / 2.0) as i32, dw as i32, dh as i32, 256, (0, clip_bottom));
            }
        } else {
            // The cartridge shrinks onto the slot and sinks in partly, as in the real console; a game card and a floppy disk
            // all the way, an Amiga's disk into the machine's side (`insert_scene::way_in`).
            let end_w = if game.kind.is_disk_or_tape() {
                (st.body * insert_scene::slot_share(game.kind)).clamp(20.0 * k, 230.0 * k)
            } else {
                (st.body * insert_scene::slot_share(game.kind)).clamp(if game.kind == Game::Card { 60.0 * k } else { 90.0 * k }, 230.0 * k)
            };
            let end_h = end_w * gh / gw.max(1.0);
            let depth = insert_scene::slot_depth(game.kind, game.ff);
            let way = insert_scene::way_in(&game.shown, game.kind);
            let slot = (st.slot.0 as f32, st.slot.1 as f32);
            let end = insert_scene::sunk(slot, (end_w, end_h), way, depth, 0.0);
            let into = insert_scene::sunk(slot, (end_w, end_h), way, depth, m.sink);
            let (w, h) = (lerp(gw, end_w, m.fly), insert_scene::shown_h(way, lerp(gh, end_h, m.fly), m.fly));
            let (ax, ay) = insert_scene::flight(way, m.fly);
            let (cx, cy) = (lerp(rest.0, end.0, ax) + into.0 - end.0, lerp(rest.1, end.1, ay) + into.1 - end.1);
            // Into the side from the table left of the machine: up over it first, never across it.
            let cy = if way == insert_scene::Way::FromTheRight {
                let over = (lerp(rest.1, end.1, 0.5) - (st.y as f32 - h / 2.0 - 6.0 * k)).max(0.0);
                cy - over * (std::f32::consts::PI * m.fly).sin().powf(0.35)
            } else {
                cy
            };
            let (rows, left) = if way == insert_scene::Way::Down { ((0, clip_bottom), i32::MIN) } else { insert_scene::slot_clip(way, st.slot, c.h, m.fly >= 1.0) };
            // A home console's slot shows as a dark bar on its top; a handheld's is its back edge (no bar beside it).
            if m.fly > 0.0 && game.ff == FormFactor::ConsoleCart {
                c.round_rect(st.slot.0 - end_w as i32 / 2 - px(8.0), st.slot.1 - px(4.0), end_w as i32 + px(16.0), px(9.0), px(4.0), st.bar);
            }
            let (x, y) = ((cx - w / 2.0) as i32, (cy - h / 2.0) as i32);
            if m.fly == 0.0 {
                art::blit(c, &pic, x, y, 256, rows);
            } else if game.kind.is_disk_or_tape() {
                // Smoothly, so a written name stays writing as it shrinks; cut where it has gone into the drive.
                let shown = pic.scaled_smooth((w as i32).max(1), (h as i32).max(1));
                art::blit_cols(c, &shown, x, y, 256, rows, (left.saturating_sub(x).max(0), shown.w));
            } else {
                art::blit_scaled(c, &pic, x, y, w as i32, h as i32, 256, rows);
            }
            // Into the side: the console over the disk again, so it goes in behind its outline.
            if way == insert_scene::Way::FromTheRight && m.sink > 0.0 {
                if let Some(sp) = console {
                    c.blit_sprite(sp, st.x, st.y, 0);
                }
            }
        }
        // It is in: a small light at the slot for a moment, in the label's colour lifted towards white; small, so the
        // cartridge stays in sight and a DS's screen is not washed over (the shelf's large glow read as a flash).
        if m.glow > 0.0 {
            let light = mix(game.look.color, pocket_ui::palette::scheme().lamp, 170);
            art::glow(c, st.slot.0, st.slot.1, px(46.0), px(16.0), light, m.glow * 0.45);
        }
    }

    /// The strip under the table: the game's name, when you last played it and how long in all, and what its case knows
    /// and its save slots; a system's name and its count; else what this screen shows. Under the pause menu (`paused`) a
    /// Continue pill at its right end, as large as a thumb (its place is returned for a tap).
    fn paint_deck_strip(&mut self, c: &mut Canvas, l: &Layout, deck: &Deck, paused: bool) -> Option<(i32, i32, i32, i32)> {
        let (x, y, w, h) = l.strip;
        let px = |n: f32| (n * l.k).round() as i32;
        let p = pal();
        // The palette's pill: a light card in the light appearance, a dark one in the dark, its words in contrast either way.
        c.round_rect(x, y, w, h, px(14.0), p.band);
        c.round_rect(x + 1, y + 1, w - 2, h - 2, px(13.0), p.pill);
        let stripe = deck.game.as_ref().map(|g| super::stripe(&g.system));
        if let Some(s) = stripe {
            c.round_rect(x, y + px(14.0), px(6.0), h - px(28.0), px(3.0), s);
        }
        let left = x + px(30.0);
        let mut room = w - px(60.0);
        // Continue: a pill at the strip's right end, at least 72 px high on the 1024x768 panel; the lines keep left of it.
        let pill = (paused && deck.path.is_some()).then(|| {
            // `Text` translates as it measures and draws.
            let label = "Continue";
            let size = l.line_size as u32;
            let pw = self.text.width(Face::Title, size, &label) + px(56.0);
            let ph = px(76.0).min(h - px(20.0));
            (x + w - px(24.0) - pw, y + (h - ph) / 2, pw, ph, label, size)
        });
        if let Some((pxx, py, pw, ph, label, size)) = pill.as_ref() {
            room = (pxx - left - px(20.0)).max(px(120.0));
            c.round_rect(*pxx, *py, *pw, *ph, ph / 2, p.chalk);
            let tw = self.text.width(Face::Title, *size, label);
            self.text.draw(c, Face::Title, *size, pxx + (pw - tw) / 2, py + (ph + l.line_size) / 2 - px(5.0), p.pill, label);
        }
        let (ts, ls) = (l.title_size as u32, l.line_size as u32);
        let title_base = y + px(22.0) + l.title_size;
        let line1 = title_base + px(12.0) + l.line_size;
        let line2 = line1 + px(8.0) + l.line_size;
        match (deck.path.as_ref(), deck.title.is_empty()) {
            (Some(path), _) => {
                let title = self.text.fit(Face::Title, ts, &deck.title, room);
                self.text.draw(c, Face::Title, ts, left, title_base, p.chalk, &title);
                let played = pocket_ui::recents::played_line(self.recents.list.iter().find(|r| &r.path == path));
                let played = self.text.fit(Face::Body, ls, &played, room);
                self.text.draw(c, Face::Body, ls, left, line1, p.dust, &played);
                let system = deck.game.as_ref().map_or("", |g| g.system.as_str()).to_string();
                let case = self.case_or_achievements_line(&system, path);
                if let Some(knows) = console_deck::knows_line(case.as_deref(), deck.slots) {
                    let knows = self.text.fit(Face::Body, ls, &knows, room);
                    self.text.draw(c, Face::Body, ls, left, line2, p.amber, &knows);
                }
            }
            (None, false) => {
                let title = self.text.fit(Face::Title, ts, &deck.title, room);
                self.text.draw(c, Face::Title, ts, left, title_base, p.chalk, &title);
                let count = deck.item.and_then(|i| match i {
                    Item::System(s) => self.systems.get(s).map(|s| s.games.len()),
                    _ => None,
                });
                if let Some(n) = count {
                    let line = if n == 1 { "1 game".to_string() } else { format!("{n} games") };
                    self.text.draw(c, Face::Body, ls, left, line1, p.dust, &line);
                }
            }
            (None, true) => {
                let line = "Choose a game: its console shows here.";
                let fitted = self.text.fit(Face::Body, ls, line, room);
                let lw = self.text.width(Face::Body, ls, &fitted);
                self.text.draw(c, Face::Body, ls, x + (w - lw) / 2, y + (h + l.line_size) / 2 - px(4.0), p.dust, &fitted);
            }
        }
        pill.map(|(x, y, w, h, _, _)| (x, y, w, h))
    }
}

impl App {
    /// The table top at `w` x `h`, kept for the next deck of the same size and light (a deck is made for every game the
    /// selection rests on).
    fn deck_table_kept(&self, w: i32, h: i32) -> Rc<Pic> {
        thread_local! {
            static KEPT: std::cell::RefCell<Option<((i32, i32, u32, u32), Rc<Pic>)>> = const { std::cell::RefCell::new(None) };
        }
        let key = (w, h, pal().void, self.deck_light_key());
        if let Some(pic) = KEPT.with(|k| k.borrow().as_ref().filter(|(at, _)| *at == key).map(|(_, p)| p.clone())) {
            return pic;
        }
        let pic = Rc::new(self.deck_table(w, h));
        KEPT.with(|k| *k.borrow_mut() = Some((key, pic.clone())));
        pic
    }
}

/// The deck's console, fitted to its room on the table (`Layout::console_room`): larger than the shelf start's, which
/// shares its screen with the shelf; a system without a picture stands as the crate of games.
fn deck_console(system: &str, l: &Layout) -> Option<Rc<Sprite>> {
    let art = pocket_ui::system_art::scene_get(system).or_else(|| pocket_ui::system_art::get(insert_scene::STAND_IN))?;
    Some(Rc::new(art.fitted(l.console_room.0, l.console_room.1)))
}

/// The case height the deck's medium is sized from, on a screen `h` high: the medium stands about as tall as the shelf
/// start makes it beside its case.
fn deck_case_h(h: i32) -> i32 {
    (h as f32 * 0.40).round() as i32
}
