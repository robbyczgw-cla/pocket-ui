//! Part of the pocket-ui binary: the console deck on a two-screen handheld's lower screen (`pocket_ui::console_deck`,
//! docs/DUAL-SCREEN.md, Variant C). The game the shelf rests on: its console standing on a wooden table, its cartridge,
//! card or disc on the table in front of it, and a strip with where you are. A plays the start right here: the medium
//! goes into the console's slot (the shelf start's pictures, slot and clock: `insert_scene`, `cabinet::insert_at`), the
//! slot lights up, the screen fades, and the screen goes off (or to the DS emulator). The upper screen keeps the shelf.
//!
//! The room is the upper screen's: in an era theme (Settings › Look › Theme: 80s, 90s, 2000s) the deck stands in front of
//! that room's wall, on its desk, with its lamp at the back and the lamp's light on the wall and the desk, so both screens
//! read as one room; Seasons adds the season's piece. The game's box stands beside its medium, and a game with a trophy
//! cup shows it at the strip's end.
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
use pocket_ui::media::{Game, Prop};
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
    /// Under the pause menu, with what of its controls it shows.
    Paused(Pause),
}

/// The paused deck's controls (`console_deck::pause_layout`, docs/ANDROID-DUAL-SCREEN.md): `controls` while the menu's
/// main page is in front (the Continue card, and the save slots where they are), `slots` in our Android player's picture
/// (the player loads and saves them; pocket-core's pause on the RG DS Plus has the Continue card alone), `swap` Swap
/// screens for a DS game our player splits over two displays. Every control painted works: a tap on it does what it says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Pause {
    pub controls: bool,
    pub slots: bool,
    pub swap: bool,
}

impl Pause {
    /// The Continue card alone, while the menu's main page is in front (`on`).
    pub(crate) fn card(on: bool) -> Pause {
        Pause { controls: on, ..Pause::default() }
    }
}

/// Where the paused deck painted its controls, for a tap (all None at rest): what our player's file keeps of them
/// (`lower_deck::Controls`).
pub(crate) type Places = pocket_ui::lower_deck::Controls;

/// What the deck below shows: made once the selection has rested (`app_second_screen`), its pictures at the screen's
/// size on the first frame.
pub(crate) struct Deck {
    pub(crate) item: Option<Item>,
    /// The game's ROM, to find it again (a rescan renumbers the shelf).
    pub(crate) path: Option<PathBuf>,
    /// The console shown: the game's (`insert_scene::scene_system`) or the selected system's.
    console_system: Option<String>,
    title: String,
    /// Its slots as the card reads them (which hold a save), once when the deck is made.
    slots: Option<Vec<bool>>,
    /// Pictures at `made_at`'s size.
    made_at: (i32, i32),
    /// Cached real-mechanism rig (`insert_scene::Rigged`) for this game/system and console room.
    rig: Option<Rc<insert_scene::Rigged>>,
    rig_key: Option<(Game, Option<&'static str>, (i32, i32))>,
    /// Fallback 2D console picture for systems without a rig.
    console: Option<Rc<Sprite>>,
    game: Option<DeckGame>,
    /// The room behind and under it: the era's wall (None: the page's colour), the desk, the lamp.
    room: Option<Rc<DeckRoom>>,
    /// The game's box at the deck's size, made from its case front (`DeckGame::front`).
    boxed: Option<Rc<Pic>>,
    /// Cached rig fitted to the paused deck's room (`console_deck::pause_layout`).
    paused_rig: Option<((i32, i32), Game, Option<&'static str>, Option<Rc<insert_scene::Rigged>>)>,
    /// Fallback console fitted to the paused deck's room (`console_deck::pause_layout`), and that room.
    paused_console: Option<((i32, i32), Rc<Sprite>)>,
}

/// What a kept room was made for: its size, the table's back edge, the page's colour, the room's light, the era and the
/// wall's block size.
type RoomKey = (i32, i32, i32, u32, u32, Option<pocket_ui::era_room::Era>, i32);
/// A season's piece and its scale.
type PieceKey = (pocket_ui::seasons::Piece, i32);

/// The room the deck stands in at one size, made once (`deck_room_kept`): the wall of the upper screen's era room with
/// its lamp's light (in the other themes the page's colour under a soft warm studio light over the console), the desk
/// top, and the era's lamp standing at its back.
pub(crate) struct DeckRoom {
    wall: Option<Pic>,
    table: Pic,
    lamp: Option<(Rc<Pic>, i32, i32)>,
}

/// Where the console stands and its slot is, at rest.
#[derive(Clone, Copy)]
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

/// Placement of a rigged console on the table: `origin` is where `base` is drawn and `stand` is its visible box.
struct RigStand {
    origin: (i32, i32),
    stand: Stand,
}

impl App {
    /// The deck for `item` (None: a row that is no game or system).
    pub(crate) fn make_deck(&mut self, item: Option<Item>) -> Deck {
        let game = item.and_then(|i| self.card_game(i));
        let (title, console_system, path, slots) = match (item, game) {
            (Some(_), Some((system, name, path))) => {
                let slots = pocket_ui::game_card::CardSaves::of_core(&system, &path, super::stripe(&system), &self.core_for_path(&system, &path))
                    .map(|s| s.filled.to_vec());
                let shown = insert_scene::scene_system(&system).to_string();
                (name, Some(shown), Some(path), slots)
            }
            (Some(Item::System(s)), _) => match self.systems.get(s) {
                Some(sys) => (sys.fullname.clone(), Some(insert_scene::scene_system(&sys.name).to_string()), None, None),
                None => (String::new(), None, None, None),
            },
            _ => (String::new(), None, None, None),
        };
        Deck {
            item,
            path,
            console_system,
            title,
            slots,
            made_at: (0, 0),
            rig: None,
            rig_key: None,
            console: None,
            game: None,
            room: None,
            boxed: None,
            paused_rig: None,
            paused_console: None,
        }
    }

    /// The deck's pictures at `w` x `h`: made on the first frame, again for a new size or a cover that came since.
    fn deck_pictures(&mut self, deck: &mut Deck, w: i32, h: i32) {
        let l = self.deck_layout(w, h);
        let case_h = deck_case_h(h);
        if deck.made_at != (w, h) {
            deck.made_at = (w, h);
            deck.rig = None;
            deck.rig_key = None;
            deck.console = None;
            deck.game = None;
            deck.boxed = None;
        }
        // The room follows the upper screen's theme, light and appearance: kept while they hold.
        deck.room = Some(self.deck_room_kept(&l, w, h));
        let mut rebuilt = false;
        if let Some(item) = deck.item.filter(|_| deck.path.is_some()) {
            let stale = deck.game.as_ref().is_none_or(|g| !self.deck_game_current(item, case_h, g));
            if stale {
                deck.game = self.deck_game(item, case_h);
                deck.boxed = deck.game.as_ref().map(|g| Rc::new(deck_box(&g.front, &l, w, h)));
                rebuilt = true;
            }
        }
        // Load and cache the console's real-mechanism rig once per game/system/colour/size; systems without a rig
        // fall back cleanly to their plain 2D console sprite.
        if let Some(sys) = deck.console_system.as_deref() {
            let kind = deck.game.as_ref().map_or_else(|| Game::of(sys, "x.rom"), |g| g.kind);
            let colour = pocket_ui::system_art::colour(sys).map(|c| c.id);
            let want_key = (kind, colour, l.console_room);
            if deck.rig_key != Some(want_key) {
                deck.rig_key = Some(want_key);
                deck.rig = deck_rig_in(sys, kind, l.console_room);
                deck.console = if deck.rig.is_none() { deck_console(sys, &l) } else { None };
            }
        }
        if rebuilt {
            // Sized from its console and game box, as the real things are (`console_deck::deck_medium_width`).
            let console_dims = if let Some(rig) = deck.rig.as_deref() {
                let (_, _, sw, sh) = rig.seen_rect();
                Some(((sw, sh), 1.0f32))
            } else {
                deck.console.as_deref().map(|sp| {
                    let shown = deck.game.as_ref().map_or("", |g| g.shown.as_str());
                    let body = if pocket_ui::system_art::get(shown).is_some() { insert_scene::slot_of(shown).body } else { 1.0 };
                    ((sp.w as i32, sp.h as i32), body)
                })
            };
            if let (Some(game), Some((dims, body))) = (deck.game.as_mut(), console_dims) {
                let handheld = matches!(game.ff, FormFactor::HandheldCart | FormFactor::CardBox | FormFactor::UmdCase);
                // Never more than its part of the box's lane: a GBA's cartridge sized from a GBA across the table left
                // the box no room (`Layout::lane`).
                let lane = (l.lane.1 - l.lane.0) as f32 * MEDIUM_LANE;
                let box_w = deck.boxed.as_ref().map(|b| b.w);
                let want_w = console_deck::deck_medium_width(game.kind, handheld, dims, body, box_w, lane);
                if let Some(pic) = game.pic.as_ref().filter(|p| p.w > 0 && want_w > 0 && (p.w - want_w).abs() > 2) {
                    let want_h = (pic.h as f32 * want_w as f32 / pic.w as f32).round().max(1.0) as i32;
                    game.pic = Some(Rc::new(pic.scaled_smooth(want_w, want_h)));
                }
            }
        }
    }

    /// One frame of the deck in its `scene`; where the pause's controls are, when it shows them (for a tap).
    pub(crate) fn paint_deck(&mut self, c: &mut Canvas, deck: &mut Deck, scene: Scene) -> Places {
        let (w, h) = (c.w, c.h);
        // Covers and labels the shelf's reader has finished: taken in here too, so the deck never waits for a frame above;
        // the shelf then shows them as well.
        if self.cabinet_take_read() {
            self.request_redraw();
        }
        self.deck_pictures(deck, w, h);
        if let Scene::Paused(pause) = scene {
            return self.paint_deck_paused(c, deck, pause);
        }
        let l = self.deck_layout(w, h);
        let px = |n: f32| (n * l.k).round() as i32;
        let shade = self.cabinet.room.lit.case_shade();
        // The wall: the era room's, or the page's colour. The table: its top from the back edge to the screen's foot, the
        // strip lies over its front.
        c.clear(pal().void);
        if let Some(wall) = deck.room.as_ref().and_then(|r| r.wall.as_ref()) {
            art::blit(c, wall, 0, 0, 256, (0, h));
        }
        if let Some(room) = deck.room.clone() {
            art::blit(c, &room.table, 0, l.table_top, 256, (0, h));
            // Darker towards the front: the light comes from above the shelf.
            art::dim(c, l.floor + (8.0 * l.k) as i32, h, 200);
            if let Some((lamp, x, y)) = room.lamp.as_ref() {
                art::soft_shadow(c, x + lamp.w / 6, y + lamp.h - px(4.0), lamp.w * 2 / 3, px(7.0), px(9.0), 0.5, (0, h));
                art::blit(c, lamp, *x, *y, shade, (0, h));
                // Down to its foot, without the clear rows under it (`POCKETUI_SHARES`, tests/second_screen.rs).
                pocket_ui::shares::mark("deck-lamp", *x, *y, lamp.w, lamp.h - insert_scene::clear_rows_below(&lamp.px, lamp.w as usize));
            }
        }
        // No header: the upper screen names the system right above.
        // A window too small to fit the console into (a moment of 1x1 while sway places it) paints no console.
        let rig_stand = deck.rig.as_deref().filter(|r| r.base.w > 0 && r.base.h > 0).map(|rig| {
            let cx = if deck.path.is_some() { l.console_cx } else { l.strip.0 + l.strip.2 / 2 };
            let lane_right = if deck.path.is_some() { l.lane.1 } else { 0 };
            deck_rig_stand_at(cx, l.console_room.0, l.floor, lane_right, rig)
        });
        let stand = rig_stand.as_ref().map(|rs| rs.stand).or_else(|| {
            deck.console.clone().filter(|sp| sp.w > 0 && sp.h > 0).map(|sp| self.deck_stand(&l, &sp, deck))
        });
        // The box keeps its whole cover in sight, its title too, beside the medium leaning against its edge
        // (`BOX_LEAN`): smaller where the table is short (a SNES cartridge or a PlayStation disc beside a wide console, a
        // 960x720 panel), never left out: the box's lane is the table's left part, which no console takes (`Layout::lane`;
        // the GBA's box vanished on the AYN Thor when a wide console's picture pushed it under the cut-off).
        let foot = l.floor - px(12.0);
        if let (Some(b), Some(st)) = (deck.boxed.clone(), stand.as_ref()) {
            let has_rig = rig_stand.is_some();
            let medium_w = deck
                .game
                .as_ref()
                .filter(|g| has_rig || !insert_scene::lights_up_only(&g.shown))
                .and_then(|g| g.pic.as_ref())
                .map_or(0, |p| p.w);
            let x = deck_box_x(&l, 1, st.x);
            let right = st.x.max(l.lane.1);
            let most = (((right - px(12.0) - medium_w - x) as f32 / (1.0 - BOX_LEAN)) as i32).max(box_least(w, &l));
            if b.w > most {
                deck.boxed = Some(Rc::new(b.scaled_smooth(most, ((b.h * most) as f32 / b.w.max(1) as f32).round().max(1.0) as i32)));
            }
        }
        // The era's lamp stands at the desk's back: the box's top never ends just at its foot (the lamp would seem to
        // stand on the box), it is either well in front of it or the whole lamp stands clear above it.
        if let (Some(b), Some((lamp, lx, ly))) = (deck.boxed.clone(), deck.room.as_ref().and_then(|r| r.lamp.clone())) {
            let x = deck_box_x(&l, b.w, stand.as_ref().map_or(w, |st| st.x));
            let lamp_foot = ly + lamp.h - insert_scene::clear_rows_below(&lamp.px, lamp.w as usize);
            let top = foot - b.h;
            if x < lx + lamp.w && lx < x + b.w && top > lamp_foot - h / 40 && top < lamp_foot + h / 100 {
                let want_h = (foot - lamp_foot - h / 100 - 1).max(1);
                deck.boxed = Some(Rc::new(b.scaled_smooth(((b.w * want_h) as f32 / b.h.max(1) as f32).round().max(1.0) as i32, want_h)));
            }
        }
        let box_at = deck.boxed.clone().zip(stand.as_ref()).map(|(b, st)| {
            let x = deck_box_x(&l, b.w, st.x);
            // Standing a little behind the medium, which leans against it.
            (b, x, foot)
        });
        self.paint_deck_season(c, &l, deck, stand.as_ref(), box_at.as_ref().map(|(b, x, _)| x + b.w));
        if let Some((b, x, foot)) = box_at.as_ref() {
            art::soft_shadow(c, x + b.w / 10, foot - px(4.0), b.w * 4 / 5, px(8.0), px(10.0), 0.55, (0, h));
            art::blit(c, b, *x, foot - b.h, shade, (0, h));
            pocket_ui::shares::mark("deck-box", *x, foot - b.h, b.w, b.h);
        }
        let after_box = box_at.as_ref().map(|(b, x, _)| x + (b.w as f32 * (1.0 - BOX_LEAN)).round() as i32);
        let fade = if let (Some(rig), Some(rs)) = (deck.rig.as_deref(), rig_stand.as_ref()) {
            let st = &rs.stand;
            art::soft_shadow(c, st.x + st.w / 12, st.y + st.h - px(5.0), st.w - st.w / 6, px(9.0), px(12.0), 0.6, (0, h));
            pocket_ui::shares::mark("deck-console", st.x, st.y, st.w, st.h);
            let has_front = rig.front.is_some();
            let (pose, clamshell_open, fade) = match scene {
                Scene::Rest | Scene::Paused(_) => {
                    let (pose, cl) = console_deck::rig_rest_pose(has_front);
                    (pose, cl, 0.0)
                }
                Scene::Start(t, cozy) => console_deck::rig_start_pose(&rig.rig, has_front, t, cozy),
                Scene::Eject(t, cozy) => console_deck::rig_eject_pose(&rig.rig, has_front, t, cozy),
            };
            let origin = (rs.origin.0 as f32, rs.origin.1 as f32 + pose.dip * rig.scale);
            let flying = pose.fly > 0.0 || pose.drop > 0.0;
            let medium = deck.game.as_ref().and_then(|game| {
                let pic = game.pic.as_ref()?;
                let (gw, gh) = (pic.w as f32, pic.h as f32);
                let left = after_box.unwrap_or(l.strip.0) as f32;
                let rest_x = ((left + st.x as f32) / 2.0).max(left + gw / 2.0).min(st.x as f32 - gw / 2.0 - 12.0 * l.k);
                let rest = (rest_x, l.floor as f32 - gh / 2.0);
                if !flying {
                    art::soft_shadow(c, rest.0 as i32 - pic.w * 2 / 5, l.floor - px(5.0), pic.w * 4 / 5, px(8.0), px(10.0), 0.5, (0, h));
                    pocket_ui::shares::mark("deck-medium", (rest.0 - gw / 2.0) as i32, (rest.1 - gh / 2.0) as i32, pic.w, pic.h);
                }
                let at = rig.deck_medium_at(rest, origin, (gw, gh), &pose);
                Some(insert_scene::DeckRigMedium {
                    pic,
                    back: game.back.as_deref(),
                    kind: game.kind,
                    at,
                    flying,
                    rest_exact: !flying,
                })
            });
            rig.paint_on_deck(c, origin, &pose, clamshell_open, l.k, true, medium);
            fade
        } else {
            if let (Some(sp), Some(st)) = (deck.console.as_deref(), stand.as_ref()) {
                art::soft_shadow(c, st.x + st.w / 12, st.y + st.h - px(5.0), st.w - st.w / 6, px(9.0), px(12.0), 0.6, (0, h));
                c.blit_sprite(sp, st.x, st.y, 0);
                pocket_ui::shares::mark("deck-console", st.x, st.y, st.w, st.h);
            }
            let moment = match scene {
                Scene::Rest | Scene::Paused(_) => None,
                Scene::Start(t, cozy) => Some(console_deck::moment(t, cozy)),
                Scene::Eject(t, cozy) => Some(console_deck::eject_moment(t, cozy)),
            };
            if let (Some(game), Some(st)) = (deck.game.as_ref(), stand.as_ref()) {
                self.paint_deck_medium(c, &l, game, st, deck.console.as_deref(), moment, after_box);
            }
            moment.map_or(0.0, |m| m.fade)
        };
        self.paint_deck_strip(c, &l, deck);
        if fade > 0.0 {
            c.fade((fade * 255.0) as u8);
        }
        Places::default()
    }

    /// Settings › Look › Seasons on the deck, as the upper room shows it: Christmas and New Year hang the small wreath on
    /// the wall over the box, Winter stands the snow globe on the desk between the box and the console. Nothing where it
    /// would cover the console, the box or the strip, nothing in Lights only (its string of lights is the upper room's).
    fn paint_deck_season(&mut self, c: &mut Canvas, l: &Layout, deck: &Deck, stand: Option<&Stand>, box_right: Option<i32>) {
        let Some((season, pocket_ui::seasons::Mode::On)) = self.room_seasons() else { return };
        let px = |n: f32| (n * l.k).round() as i32;
        let console_x = stand.map_or(c.w, |st| st.x);
        let shade = self.cabinet.room.lit.case_shade();
        let n = ((c.h as f32 / 768.0) * 3.0).round().max(1.0) as i32;
        match season {
            pocket_ui::seasons::Season::Christmas | pocket_ui::seasons::Season::NewYear => {
                let pic = season_piece(pocket_ui::seasons::Piece::WreathSmall, n);
                let lamp_right = deck.room.as_ref().and_then(|r| r.lamp.as_ref()).map_or(l.strip.0, |(p, x, _)| x + p.w);
                let x = (lamp_right + console_x) / 2 - pic.w / 2;
                let y = (l.table_top as f32 * 0.22) as i32;
                let free = x >= lamp_right + px(8.0) && x + pic.w <= console_x - px(8.0) && stand.is_none_or(|st| y + pic.h < st.y || x + pic.w < st.x);
                if free && y + pic.h < l.table_top - px(20.0) {
                    art::blit(c, &pic, x, y, shade, (0, c.h));
                }
            }
            pocket_ui::seasons::Season::Winter => {
                let pic = season_piece(pocket_ui::seasons::Piece::SnowGlobe, n);
                let left = box_right.unwrap_or(l.strip.0) + px(10.0);
                let x = console_x - px(14.0) - pic.w;
                let foot = l.floor - px(30.0);
                if x >= left {
                    art::soft_shadow(c, x + pic.w / 8, foot - px(3.0), pic.w * 3 / 4, px(6.0), px(8.0), 0.45, (0, c.h));
                    art::blit(c, &pic, x, foot - pic.h, shade, (0, c.h));
                }
            }
        }
    }

    /// Where the console stands on the table (`l`) and where its slot is: the shelf start's slot (`insert_scene::slot_of`).
    fn deck_stand(&self, l: &Layout, sp: &Sprite, deck: &Deck) -> Stand {
        // Alone on the table (a system, no game): in the middle.
        let cx = if deck.path.is_some() { l.console_cx } else { l.strip.0 + l.strip.2 / 2 };
        self.deck_stand_at(cx, l.console_room.0, l.floor, sp, deck)
    }

    /// `deck_stand` for a console centred on `cx` in a room `room_w` wide, standing on `floor`.
    fn deck_stand_at(&self, cx: i32, room_w: i32, floor: i32, sp: &Sprite, deck: &Deck) -> Stand {
        let (w, h) = (sp.w as i32, sp.h as i32);
        let foot = insert_scene::clear_rows_below(&sp.px, sp.w as usize);
        let x = (cx - w / 2).min(cx + room_w / 2 - w).max(0);
        let y = floor + foot - h;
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
    #[allow(clippy::too_many_arguments)]
    fn paint_deck_medium(&mut self, c: &mut Canvas, l: &Layout, game: &DeckGame, st: &Stand, console: Option<&Sprite>, m: Option<console_deck::Moment>, after_box: Option<i32>) {
        if insert_scene::lights_up_only(&game.shown) {
            return;
        }
        let Some(pic) = game.pic.clone() else { return };
        let k = l.k;
        let px = |n: f32| (n * k).round() as i32;
        let m = m.unwrap_or(console_deck::Moment { fly: 0.0, sink: 0.0, glow: 0.0, fade: 0.0 });
        let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
        let (gw, gh) = (pic.w as f32, pic.h as f32);
        // Between the table's left edge (or the box, which it leans against) and the console: close to it, never under it.
        let left = after_box.unwrap_or(l.strip.0) as f32;
        let rest_x = ((left + st.x as f32) / 2.0).max(left + gw / 2.0).min(st.x as f32 - gw / 2.0 - 12.0 * k);
        let rest = (rest_x, l.floor as f32 - gh / 2.0);
        // Going into the slot (or coming up out of it): cut at the slot's edge. On its way between the table and the slot it
        // is whole, in front of the console (it vanished half way there before, and on the way back out).
        let clip_bottom = if console_deck::cut_at_slot(&m) { st.slot.1 } else { c.h };
        if m.fly == 0.0 {
            art::soft_shadow(c, rest.0 as i32 - pic.w * 2 / 5, l.floor - px(5.0), pic.w * 4 / 5, px(8.0), px(10.0), 0.5, (0, c.h));
        }
        let mut glow_at = st.slot;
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
            if m.fly == 0.0 {
                pocket_ui::shares::mark("deck-medium", (x - dw / 2.0) as i32, (y - dh / 2.0) as i32, dw as i32, dh as i32);
            }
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
            let bottom_slot = insert_scene::bottom_slot_of(&game.shown, game.kind);
            let slot_behind = bottom_slot.is_none() && way == insert_scene::Way::Down && insert_scene::slot_behind(&game.shown, game.kind, game.ff);
            let (fw_now, fh_now) = (lerp(gw, end_w, m.fly), lerp(gh, end_h, m.fly));
            if let (Some(bs), Some(sp), Some(orig)) = (bottom_slot, console, pocket_ui::system_art::scene_get(&game.shown)) {
                // Bottom-slot clamshell handhelds (GBA SP and its colour variants): follow the rig's real seat and
                // angled lower-front slot geometry, flipping label-away as the cartridge turns connector-first and
                // sliding through the photographed aperture so the shell rim and controls stay untouched in front.
                let origin = (st.x as f32, st.y as f32);
                let scale = (sp.w as f32 / orig.w.max(1) as f32, sp.h as f32 / orig.h.max(1) as f32);
                if let Some(mid) = bs.slot_mid(origin, scale) {
                    glow_at = mid;
                }
                if m.fly == 0.0 && m.sink == 0.0 {
                    let (x, y) = ((rest.0 - gw / 2.0) as i32, (rest.1 - gh / 2.0) as i32);
                    pocket_ui::shares::mark("deck-medium", x, y, pic.w, pic.h);
                    art::blit(c, &pic, x, y, 256, (0, c.h));
                } else {
                    let pose = bs.pose(rest, (gw, gh), origin, scale, m.fly, m.sink);
                    insert_scene::paint_turning_medium(c, &pic, game.back.as_deref(), game.kind, &pose, (0, c.h));
                    insert_scene::paint_over_excluding_aperture(c, sp, (st.x, st.y), (orig.w, orig.h), &bs);
                }
            } else if slot_behind {
                // Rear-slot handhelds (DS, 3DS, GB, GBC, GBA, Game Gear, Lynx, NGPC, WonderSwan, Pokemon Mini, Virtual Boy,
                // PS Vita): align with the console's actual sloped top edge and glide behind the console's own silhouette
                // throughout flight and insertion with no horizontal scissor cut or mid-air front-to-back snap.
                let edge = console
                    .map(|sp| insert_scene::rear_edge(sp, st.slot.0 - st.x, (end_w * 0.45).round() as i32))
                    .unwrap_or(insert_scene::RearEdge { y_at_slot: (st.slot.1 - st.y) as f32, angle: 0.0, down: (0.0, 1.0), min_d: 0.0, max_d: 0.0 });
                let edge_pt = (st.slot.0 as f32, st.y as f32 + edge.y_at_slot);
                glow_at = (edge_pt.0.round() as i32, edge_pt.1.round() as i32);
                let hover_gap = 2.0 * k;
                let hover_d = edge.min_d - hover_gap - end_h / 2.0;
                let seated_d = if depth >= 1.0 {
                    // Game cards vanish completely behind the console silhouette even across a sloped top edge.
                    edge.max_d + 4.0 * k + end_h / 2.0
                } else {
                    (end_h * depth).max(edge.max_d + 6.0 * k) - end_h / 2.0
                };
                let end = (edge_pt.0 + edge.down.0 * hover_d, edge_pt.1 + edge.down.1 * hover_d);
                let seated = (edge_pt.0 + edge.down.0 * seated_d, edge_pt.1 + edge.down.1 * seated_d);
                let into = (lerp(end.0, seated.0, m.sink), lerp(end.1, seated.1, m.sink));
                let (ax, ay) = console_deck::rear_flight(m.fly);
                let clear_y = (st.y as f32 - fh_now * 0.35).max(fh_now / 2.0 + 4.0 * k);
                let lift = (end.1 - clear_y).clamp(0.0, 56.0 * k) * (std::f32::consts::PI * m.fly).sin();
                let (cx, cy) = (lerp(rest.0, end.0, ax) + into.0 - end.0, lerp(rest.1, end.1, ay) - lift + into.1 - end.1);
                if m.fly == 0.0 {
                    let (x, y) = ((cx - fw_now / 2.0) as i32, (cy - fh_now / 2.0) as i32);
                    pocket_ui::shares::mark("deck-medium", x, y, pic.w, pic.h);
                    art::blit(c, &pic, x, y, 256, (0, c.h));
                } else {
                    let a = edge.angle * m.fly;
                    let (sin, cos) = a.sin_cos();
                    let u = (fw_now / 2.0 * cos, fw_now / 2.0 * sin);
                    let v = (-fh_now / 2.0 * sin, fh_now / 2.0 * cos);
                    let rows = if m.sink > 0.0 { (0, (st.y + st.h).min(c.h)) } else { (0, c.h) };
                    insert_scene::paint_affine(c, &pic, (cx, cy), (u, v), rows, i32::MIN);
                }
                if console_deck::medium_behind_console(&m, true) {
                    if let Some(sp) = console {
                        c.blit_sprite(sp, st.x, st.y, 0);
                    }
                }
            } else {
                let slot = (st.slot.0 as f32, st.slot.1 as f32);
                let end = insert_scene::sunk(slot, (end_w, end_h), way, depth, 0.0);
                let into = insert_scene::sunk(slot, (end_w, end_h), way, depth, m.sink);
                let (w, h) = (fw_now, insert_scene::shown_h(way, fh_now, m.fly));
                let (ax, ay) = insert_scene::flight(way, m.fly);
                let (cx, cy) = (lerp(rest.0, end.0, ax) + into.0 - end.0, lerp(rest.1, end.1, ay) + into.1 - end.1);
                // Into the side from the table left of the machine: up over it first, never across it.
                let cy = if way == insert_scene::Way::FromTheRight {
                    let axes_mid = insert_scene::disk_axes(game.kind, way, (lerp(gw, end_w, 0.5), lerp(gh, end_h, 0.5)), 0.5);
                    let h_mid = 2.0 * (axes_mid.0 .1.abs() + axes_mid.1 .1.abs());
                    let over = (lerp(rest.1, end.1, 0.5) - (st.y as f32 - h_mid / 2.0 - 6.0 * k)).max(0.0);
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
                    pocket_ui::shares::mark("deck-medium", x, y, pic.w, pic.h);
                    art::blit(c, &pic, x, y, 256, rows);
                } else if game.kind.is_disk_or_tape() {
                    // Turned leading-edge first and scaled smoothly, so a written name stays legible as it shrinks.
                    let axes = insert_scene::disk_axes(game.kind, way, (fw_now, fh_now), m.fly);
                    insert_scene::paint_disk_or_tape(c, &pic, (cx, cy), axes, rows, left);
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
        }
        // It is in: a small light at the slot for a moment, in the label's colour lifted towards white; small, so the
        // cartridge stays in sight and a DS's screen is not washed over (the shelf's large glow read as a flash).
        if m.glow > 0.0 {
            let light = mix(game.look.color, pocket_ui::palette::scheme().lamp, 170);
            art::glow(c, glow_at.0, glow_at.1, px(46.0), px(16.0), light, m.glow * 0.45);
        }
    }

    /// The info card under the table (Variant B's one-glance card): the game's name, when you last played it and how long
    /// in all, and what its case knows; at its right end the game's save slots at a glance (a square a slot, lit where it
    /// holds a save) and its trophy cup (Settings › Cozy extras › Trophies), when it has one. A system's name and its
    /// count; else what this screen shows. A pixel window with notched corners in Retro (`retro::frame`), a rounded card
    /// in the other styles.
    /// Where the lower display's density is known (Android's lower panel, `type_scale::on_second_display`) the type is the
    /// design's sizes by that panel's density (the Brick's millimetres, never under the design); else it grows with the
    /// screen as the deck's pictures do (the RG DS Plus).
    fn paint_deck_strip(&mut self, c: &mut Canvas, l: &Layout, deck: &Deck) {
        let (x, y, w, h) = l.strip;
        let px = |n: f32| (n * l.k).round() as i32;
        let p = pal();
        let retro = pocket_ui::retro::on();
        let inset = card(c, (x, y, w, h), px(14.0), p.pill);
        pocket_ui::shares::mark("deck-card", x, y, w, h);
        if let Some(s) = deck.game.as_ref().map(|g| super::stripe(&g.system)) {
            if retro {
                c.rect(x + inset + pocket_ui::retro::U, y + inset + px(10.0), 2 * pocket_ui::retro::U, h - 2 * inset - px(20.0), s);
            } else {
                c.round_rect(x, y + px(14.0), px(6.0), h - px(28.0), px(3.0), s);
            }
        }
        let left = x + inset + px(30.0);
        let mut right = x + w - inset - px(24.0);
        let (ts, ls, title_px, line_px) = deck_strip_type(l);
        // The game's trophy cup at the card's right end.
        if let Some(cup) = deck.path.clone().and_then(|path| self.deck_cup(&path, h - 2 * inset - px(36.0))) {
            let cx = right - cup.w;
            art::blit(c, &cup, cx, y + (h - cup.h) / 2, 256, (0, c.h));
            right = cx - px(20.0);
        }
        // The slots at a glance, left of it, where the card is wide enough to keep the name's room.
        let marks = deck.path.as_ref().and(deck.slots.as_ref()).filter(|m| !m.is_empty());
        let mut glance = false;
        if let Some(marks) = marks {
            let n = marks.len().min(10) as i32;
            let u = if retro { pocket_ui::retro::U } else { 1 };
            let pip = ((line_px * 3 / 4).max(8) / u).max(1) * u;
            let gap = (pip / 3 / u).max(1) * u;
            let pips_w = n * pip + (n - 1) * gap;
            let caption = "Save slots";
            let cap_w = self.text.width(Face::Body, ls, caption);
            let block_w = pips_w.max(cap_w);
            if right - block_w - left >= w * 2 / 5 {
                let bx = right - block_w;
                let block_h = line_px + px(12.0) + pip;
                let cap_base = y + (h - block_h) / 2 + line_px;
                self.text.draw(c, Face::Body, ls, bx + block_w - cap_w, cap_base, p.dust, caption);
                let (py, mut pxx) = (cap_base + px(12.0), bx + block_w - pips_w);
                let off = mix(p.pill, p.chalk, 60);
                for filled in marks.iter().take(n as usize) {
                    let colour = if *filled { p.amber } else { off };
                    if retro {
                        c.rect(pxx, py, pip, pip, colour);
                    } else {
                        c.round_rect(pxx, py, pip, pip, (pip / 4).max(1), colour);
                    }
                    pxx += pip + gap;
                }
                pocket_ui::shares::mark("deck-slots", bx, cap_base - line_px, block_w, block_h);
                right = bx - px(20.0);
                glance = true;
            }
        }
        let room = (right - left).max(px(120.0));
        // The title and its lines as one block in the card's middle: two lines, or one when the second says nothing.
        // With the slots at a glance the line leaves them out (they show beside it).
        let second = deck.path.as_ref().and_then(|path| {
            let system = deck.game.as_ref().map_or("", |g| g.system.as_str()).to_string();
            let count = deck.slots.as_ref().filter(|_| !glance).map(|m| (m.iter().filter(|f| **f).count(), m.len()));
            console_deck::knows_line(self.case_or_achievements_line(&system, path).as_deref(), count)
        });
        let lines = if deck.path.is_some() { 1 + second.is_some() as i32 } else { 1 };
        let (gap, gap2) = (px(12.0), px(9.0));
        let block = title_px + lines * (gap + line_px) + (lines - 1) * (gap2 - gap);
        let title_base = y + ((h - block) / 2).max(px(14.0)) + title_px;
        let line1 = title_base + gap + line_px;
        let line2 = line1 + gap2 + line_px;
        match (deck.path.as_ref(), deck.title.is_empty()) {
            (Some(path), _) => {
                let title = self.text.fit(Face::Title, ts, &deck.title, room);
                self.text.draw(c, Face::Title, ts, left, title_base, p.chalk, &title);
                let played = pocket_ui::recents::played_line(self.recents.list.iter().find(|r| &r.path == path));
                let played = self.text.fit(Face::Body, ls, &played, room);
                self.text.draw(c, Face::Body, ls, left, line1, p.dust, &played);
                if let Some(knows) = second.clone() {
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
                let fitted = self.text.fit(Face::Body, ls, line, w - 2 * inset - px(60.0));
                let lw = self.text.width(Face::Body, ls, &fitted);
                self.text.draw(c, Face::Body, ls, x + (w - lw) / 2, y + (h + line_px) / 2 - px(4.0), p.dust, &fitted);
            }
        }
    }

    /// The game in its console under the pause menu (Variant B's calm pause with Variant C's save slots,
    /// `console_deck::pause_layout`): the console with the game in its slot under a soft light, the game's name and its
    /// play line, and while the menu's main page is in front its controls: the large Continue card, in our Android
    /// player's picture the first four save slots and, for a DS game split over two displays, Swap screens. Each slot is
    /// painted empty with its name under it: the player puts in the pictures of the slots that hold a save when the pause
    /// opens (`PlayerSecond.java`), as they are then.
    fn paint_deck_paused(&mut self, c: &mut Canvas, deck: &mut Deck, pause: Pause) -> Places {
        let (w, h) = (c.w, c.h);
        let l = self.deck_layout(w, h);
        let px = |n: f32| (n * l.k).round() as i32;
        let p = pal();
        let retro = pocket_ui::retro::on();
        let (ts, ls, title_px, line_px) = deck_strip_type(&l);
        let touch = match (pocket_ui::type_scale::second_ppi(), pocket_ui::type_scale::density()) {
            (Some(_), Some(d)) => (d * pocket_ui::type_scale::BRICK_PX_PER_MM * console_deck::TOUCH_MM).round() as i32,
            _ => 0,
        };
        let swap_label = if pause.swap { self.text.width(Face::Body, ls, "Swap screens") } else { 0 };
        let pl = console_deck::pause_layout(w, h, pause.slots, pause.swap, console_deck::PauseType { title: title_px, line: line_px, label: line_px, touch, swap_label });
        c.clear(p.void);
        art::blit(c, &pause_light(w, h, &pl), 0, 0, 256, (0, h));
        // The console with the game in it, fitted to its room above the name.
        if pl.console_room.1 > 0 {
            if let Some(sys) = deck.console_system.as_deref() {
                let kind = deck.game.as_ref().map_or_else(|| Game::of(sys, "x.rom"), |g| g.kind);
                let colour = pocket_ui::system_art::colour(sys).map(|c| c.id);
                if deck.paused_rig.as_ref().is_none_or(|(at, k, col, _)| *at != pl.console_room || *k != kind || *col != colour) {
                    deck.paused_rig = Some((pl.console_room, kind, colour, deck_rig_paused_in(sys, kind, pl.console_room)));
                }
            }
            if let Some(rig) = deck.paused_rig.as_ref().and_then(|(_, _, _, r)| r.clone()).filter(|r| r.base.w > 0 && r.base.h > 0) {
                let rs = deck_rig_stand_at(pl.console_cx, pl.console_room.0, pl.floor, 0, &rig);
                let st = &rs.stand;
                art::soft_shadow(c, st.x + st.w / 12, st.y + st.h - px(5.0), st.w - st.w / 6, px(9.0), px(12.0), 0.6, (0, h));
                pocket_ui::shares::mark("pause-console", st.x, st.y, st.w, st.h);
                let has_front = rig.front.is_some();
                let (pose, clamshell_open) = console_deck::rig_paused_pose(&rig.rig, has_front);
                let origin = (rs.origin.0 as f32, rs.origin.1 as f32);
                let medium = deck.game.as_ref().and_then(|game| {
                    let pic = game.pic.as_ref()?;
                    let at = rig.deck_medium_at((st.x as f32, st.y as f32), origin, (pic.w as f32, pic.h as f32), &pose);
                    Some(insert_scene::DeckRigMedium {
                        pic,
                        back: game.back.as_deref(),
                        kind: game.kind,
                        at,
                        flying: true,
                        rest_exact: false,
                    })
                });
                rig.paint_on_deck(c, origin, &pose, clamshell_open, l.k, true, medium);
            } else {
                if deck.paused_console.as_ref().is_none_or(|(at, _)| *at != pl.console_room) {
                    deck.paused_console = deck.console_system.as_deref().and_then(|s| deck_console_in(s, pl.console_room)).map(|sp| (pl.console_room, sp));
                }
                if let Some(sp) = deck.paused_console.as_ref().map(|(_, sp)| sp.clone()).filter(|sp| sp.w > 0 && sp.h > 0) {
                    let st = self.deck_stand_at(pl.console_cx, pl.console_room.0, pl.floor, &sp, deck);
                    art::soft_shadow(c, st.x + st.w / 12, st.y + st.h - px(5.0), st.w - st.w / 6, px(9.0), px(12.0), 0.6, (0, h));
                    c.blit_sprite(&sp, st.x, st.y, 0);
                    pocket_ui::shares::mark("pause-console", st.x, st.y, st.w, st.h);
                    if let Some(game) = deck.game.as_ref() {
                        self.paint_deck_medium(c, &l, game, &st, Some(&sp), Some(console_deck::IN_SLOT), None);
                    }
                }
            }
        }
        let side = px(32.0);
        if !deck.title.is_empty() {
            let title = self.text.fit(Face::Title, ts, &deck.title, w - 2 * side);
            let tw = self.text.width(Face::Title, ts, &title);
            self.text.draw(c, Face::Title, ts, (w - tw) / 2, pl.title_base, p.chalk, &title);
        }
        if let Some(path) = deck.path.as_ref() {
            let played = pocket_ui::recents::played_line(self.recents.list.iter().find(|r| &r.path == path));
            let played = self.text.fit(Face::Body, ls, &played, w - 2 * side);
            let lw = self.text.width(Face::Body, ls, &played);
            self.text.draw(c, Face::Body, ls, (w - lw) / 2, pl.line_base, p.dust, &played);
        }
        let mut places = Places::default();
        if !pause.controls || deck.path.is_none() {
            return places;
        }
        if let Some(win) = pl.window {
            card(c, win, px(18.0), p.pill);
            pocket_ui::shares::mark("pause-window", win.0, win.1, win.2, win.3);
        }
        // Continue: large, in the selection's colour, its pixel icon before it in Retro.
        let (cx, cy, cw, ch) = pl.cont;
        if retro {
            pocket_ui::retro::plain_bar(c, cx, cy, cw, ch, p.select);
        } else {
            c.round_rect(cx, cy, cw, ch, px(18.0), p.select);
        }
        let size = (ts + ls) / 2;
        let label = self.text.fit(Face::Title, size, "Continue", cw - px(40.0));
        let lw = self.text.width(Face::Title, size, &label);
        let icon = if retro { ((ch * 3 / 5) / pocket_ui::retro::ICON).max(1) * pocket_ui::retro::ICON } else { 0 };
        let icon = if icon > 0 && lw + icon + px(16.0) <= cw - px(40.0) { icon } else { 0 };
        let group = lw + if icon > 0 { icon + px(16.0) } else { 0 };
        let gx = cx + (cw - group) / 2;
        if icon > 0 {
            pocket_ui::retro::icon_sized(c, pocket_ui::retro::Icon::Continue, gx, cy + (ch - icon) / 2, icon);
        }
        let cont_px = pocket_ui::type_scale::px(size) as i32;
        self.text.draw(c, Face::Title, size, gx + group - lw, cy + (ch + cont_px) / 2 - px(4.0), p.ink, &label);
        pocket_ui::shares::mark("pause-continue", cx, cy, cw, ch);
        places.cont = Some(pl.cont);
        // The save slots: each empty, its name under it (the player puts in the saved pictures), and their caption.
        if let (Some(cards), Some(pics), Some((cap_base, cap_x))) = (pl.slots, pl.slot_pics, pl.caption) {
            let room = pl.swap.map_or(w, |s| s.0 - px(16.0)) - cap_x;
            let caption = self.text.fit(Face::Body, ls, "Save slots", room);
            self.text.draw(c, Face::Body, ls, cap_x, cap_base, p.dust, &caption);
            let fill = mix(p.pill, p.chalk, 22);
            let well = if p.is_light() { mix(p.void, p.chalk, 28) } else { mix(p.void, 0x000000, 100) };
            for (i, (slot, pic)) in cards.iter().zip(pics.iter()).enumerate() {
                card(c, *slot, px(12.0), fill);
                c.rect(pic.0, pic.1, pic.2, pic.3, well);
                let empty = self.text.fit(Face::Body, ls, "Empty", pic.2 - px(12.0));
                let ew = self.text.width(Face::Body, ls, &empty);
                self.text.draw(c, Face::Body, ls, pic.0 + (pic.2 - ew) / 2, pic.1 + (pic.3 + line_px) / 2 - px(3.0), p.dust, &empty);
                let name = self.text.fit(Face::Body, ls, &format!("Slot {}", i + 1), slot.2 - px(12.0));
                let nw = self.text.width(Face::Body, ls, &name);
                self.text.draw(c, Face::Body, ls, slot.0 + (slot.2 - nw) / 2, pl.slot_label_base, p.chalk, &name);
                pocket_ui::shares::mark(["pause-slot1", "pause-slot2", "pause-slot3", "pause-slot4"][i], slot.0, slot.1, slot.2, slot.3);
            }
            places.slots = Some(cards);
            places.slot_pics = Some(pics);
        }
        if let Some(sw) = pl.swap.filter(|_| pause.swap) {
            card(c, sw, sw.3 / 2, mix(p.pill, p.chalk, 22));
            let label = self.text.fit(Face::Body, ls, "Swap screens", sw.2 - px(24.0));
            let lw = self.text.width(Face::Body, ls, &label);
            self.text.draw(c, Face::Body, ls, sw.0 + (sw.2 - lw) / 2, sw.1 + (sw.3 + line_px) / 2 - px(3.0), p.chalk, &label);
            pocket_ui::shares::mark("pause-swap", sw.0, sw.1, sw.2, sw.3);
            places.swap = Some(sw);
        }
        places
    }

    /// The deck's layout at `w` x `h` with its info card as tall as its lines want in the type it is painted in.
    fn deck_layout(&self, w: i32, h: i32) -> Layout {
        let base = console_deck::layout(w, h);
        let (_, _, title_px, line_px) = deck_strip_type(&base);
        let px = |n: f32| (n * base.k).round() as i32;
        let frame = if pocket_ui::retro::on() { 2 * pocket_ui::retro::frame_inset(pocket_ui::retro::U) } else { 0 };
        let need = title_px + 2 * (px(12.0) + line_px) - px(3.0) + 2 * px(16.0) + frame;
        console_deck::layout_with(w, h, need)
    }
}

/// The info card's title and line sizes as `Text` takes them, and as the painter paints them in pixels
/// (`type_scale::px`): the design's sizes in the lower panel's millimetres where its density is known, else grown with
/// the screen (`Layout::title_size`).
fn deck_strip_type(l: &Layout) -> (u32, u32, i32, i32) {
    let in_mm = pocket_ui::type_scale::second_ppi().is_some();
    let (ts, ls) = if in_mm { (40, 27) } else { (l.title_size as u32, l.line_size as u32) };
    (ts, ls, pocket_ui::type_scale::px(ts) as i32, pocket_ui::type_scale::px(ls) as i32)
}

/// A card of the deck at `r` filled with `fill`: a pixel window with notched corners and its inner line in Retro
/// (`retro::frame`, its lines no place for text), else rounded with radius `radius` on a thin line of the page's band.
/// Returns how far inside its edge the frame ends (0 for the rounded card).
fn card(c: &mut Canvas, (x, y, w, h): console_deck::Rect, radius: i32, fill: u32) -> i32 {
    if pocket_ui::retro::on() {
        pocket_ui::retro::frame(c, x, y, w, h, fill);
        pocket_ui::retro::frame_lines_are_no_text(c, x, y, w, h);
        pocket_ui::retro::frame_inset(pocket_ui::retro::U)
    } else {
        c.round_rect(x, y, w, h, radius, pal().band);
        c.round_rect(x + 1, y + 1, w - 2, h - 2, (radius - 1).max(0), fill);
        0
    }
}

/// The paused deck's light: the page's colour with a soft warm light over the console's room, fading out towards the
/// screen's top (`era_room::light`, in the wall's blocks: Retro's pixels in Retro). Made once a size.
fn pause_light(w: i32, h: i32, pl: &console_deck::PauseLayout) -> Rc<Pic> {
    thread_local! {
        static KEPT: std::cell::RefCell<Option<((i32, i32, i32, u32, i32), Rc<Pic>)>> = const { std::cell::RefCell::new(None) };
    }
    let key = (w, h, pl.floor, pal().void, pocket_ui::retro::wall_block());
    if let Some(p) = KEPT.with(|k| k.borrow().as_ref().filter(|(at, _)| *at == key).map(|(_, p)| p.clone())) {
        return p;
    }
    let mut pic = Pic::new(w, h, 0xff00_0000 | pal().void);
    let room = pl.console_room.1.max(h / 4) as f32;
    let strength = if pal().t > 127 { 0.10 } else { 0.26 };
    pocket_ui::era_room::light(&mut pic, (w as f32 / 2.0, pl.floor as f32 - room * 0.35), (w as f32 * 0.30, room * 0.62), pocket_ui::palette::scheme().lamp, strength, pocket_ui::retro::wall_block(), (0, 0, w, h), (0, pl.floor / 2, 1.0));
    let pic = Rc::new(pic);
    KEPT.with(|k| *k.borrow_mut() = Some((key, pic.clone())));
    pic
}

impl App {
    /// The room at `w` x `h` (`DeckRoom`), kept for the next deck of the same size, theme, appearance and light (a deck is
    /// made for every game the selection rests on).
    fn deck_room_kept(&mut self, l: &Layout, w: i32, h: i32) -> Rc<DeckRoom> {
        thread_local! {
            static KEPT: std::cell::RefCell<Option<(RoomKey, Rc<DeckRoom>)>> = const { std::cell::RefCell::new(None) };
        }
        let era = pocket_ui::palette::era_now();
        let key = (w, h, l.table_top, pal().void, self.deck_light_key(), era, pocket_ui::retro::wall_block());
        if let Some(room) = KEPT.with(|k| k.borrow().as_ref().filter(|(at, _)| *at == key).map(|(_, r)| r.clone())) {
            return room;
        }
        let room = Rc::new(self.deck_room(l, w, h, era));
        KEPT.with(|k| *k.borrow_mut() = Some((key, room.clone())));
        room
    }

    /// The room for `deck_room_kept`: in an era theme the wall of that room (its board where the desk's back edge is,
    /// `era_room::wall`, in the room's light), the era's lamp standing at the desk's back left, and its light on the wall
    /// and the desk (`era_room::light`, baked in: nothing is painted per frame); else the desk alone.
    fn deck_room(&mut self, l: &Layout, w: i32, h: i32, era: Option<pocket_ui::era_room::Era>) -> DeckRoom {
        let mut table = self.deck_table(w, h - l.table_top);
        let light_page = pal().t > 127;
        let Some((era, spec)) = era.and_then(|e| pocket_ui::era_room::spec(e, light_page).map(|s| (e, s))) else {
            // The page's colour under a soft warm studio light between the box and the console, fading out towards the
            // screen's top: the wall over the table reads as the room the game stands in, not an empty band.
            let mut wall = Pic::new(w, l.table_top.max(1), 0xff00_0000 | pal().void);
            let strength = if light_page { 0.10 } else { 0.24 };
            let (cx, cy) = (w as f32 * 0.52, l.table_top as f32 * 0.78);
            pocket_ui::era_room::light(&mut wall, (cx, cy), (w as f32 * 0.30, l.table_top as f32 * 0.50), pocket_ui::palette::scheme().lamp, strength, pocket_ui::retro::wall_block(), (0, 0, w, l.table_top), (0, l.table_top * 2 / 3, 1.0));
            return DeckRoom { wall: Some(wall), table, lamp: None };
        };
        let k = pocket_ui::retro::wall_block();
        let mut wall = pocket_ui::era_room::wall(spec, w, h, l.table_top, None, None, k);
        self.cabinet.room.lit.tint_all(&mut wall.px);
        // The lamp: the era room's own (the Cabinet's on its top board), at a whole number of screen pixels a pixel of its
        // art, about two fifths of the screen high, standing on the desk's back edge at the left.
        let prop = match era {
            pocket_ui::era_room::Era::Eighties => Prop::Era80Lamp,
            pocket_ui::era_room::Era::Nineties => Prop::Era90Lamp,
            pocket_ui::era_room::Era::TwoThousands => Prop::Era00Lava,
        };
        let earned = self.room_earned();
        let template_h = prop.pic().h as f32 / pocket_ui::media::SHELF_SCALE;
        let n = ((h as f32 * 0.33) / template_h.max(1.0)).round().max(1.0);
        let lamp = self.room_prop_pic(prop, &earned, n);
        let (lx, ly) = (l.strip.0, l.table_top + (14.0 * l.k) as i32 - lamp.h);
        let lights = pocket_ui::era_room::lights(era);
        let s = if light_page { 0.5 } else { 1.0 };
        // Round the shade on the wall, fading out towards the screen's top; a pool on the desk under it.
        let (cx, cy) = (lx as f32 + lamp.w as f32 / 2.0, ly as f32 + lamp.h as f32 * 0.28);
        let fade = (0, l.table_top / 2, if light_page { 0.45 } else { 1.0 });
        pocket_ui::era_room::light(&mut wall, (cx, cy), (lamp.w as f32 * 2.0, lamp.h as f32 * 1.1), lights.lamp, 0.55 * s, k, (0, 0, w, l.table_top), fade);
        let table_h = table.h;
        pocket_ui::era_room::light(&mut table, (cx, 0.0), (lamp.w as f32 * 2.6, table_h as f32 * 0.55), lights.lamp, 0.35 * s, k, (0, 0, w, table_h), (0, 0, 1.0));
        DeckRoom { wall: Some(wall), table, lamp: Some((lamp, lx, ly)) }
    }
}

impl App {
    /// The trophy cup of the game at `rom` as the Trophies shelf shows it, `h` high at most at whole pixels of its art;
    /// None without one (or with Cozy extras › Trophies off: no cups are read).
    fn deck_cup(&mut self, rom: &std::path::Path, h: i32) -> Option<Rc<Pic>> {
        let earned = self.room_earned();
        let cup = self.cup_of(rom)?;
        let prop = Prop::Cup(cup.tier);
        let template_h = prop.pic().h as f32 / pocket_ui::media::SHELF_SCALE;
        let n = (h as f32 / template_h.max(1.0)).floor().clamp(1.0, 6.0);
        Some(self.room_prop_pic(prop, &earned, n))
    }
}

/// A season's piece at `n` screen pixels a pixel of its art, made once and kept (the start and the eject paint it every
/// frame).
fn season_piece(piece: pocket_ui::seasons::Piece, n: i32) -> Rc<Pic> {
    thread_local! {
        static KEPT: std::cell::RefCell<Vec<(PieceKey, Rc<Pic>)>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    if let Some(p) = KEPT.with(|k| k.borrow().iter().find(|(at, _)| *at == (piece, n)).map(|(_, p)| p.clone())) {
        return p;
    }
    let pic = Rc::new(pocket_ui::season_art::piece_pic(piece, n));
    KEPT.with(|k| {
        let mut k = k.borrow_mut();
        if k.len() > 6 {
            k.clear();
        }
        k.push(((piece, n), pic.clone()));
    });
    pic
}

/// The game's box on the deck (Variant B's proud cover): its case front (the shelf's own picture of it), up to two fifths
/// of the screen high and about a quarter of it wide, never more than its share of the box's lane, smoothly scaled (a
/// cover's own pixels, not pixel art).
fn deck_box(front: &Pic, l: &Layout, w: i32, h: i32) -> Pic {
    let (fw, fh) = (front.w.max(1) as f32, front.h.max(1) as f32);
    let lane = (l.lane.1 - l.lane.0) as f32;
    let (max_w, max_h) = ((w as f32 * 0.26).min(lane * 0.62), (h as f32 * 0.40).min(l.floor as f32 - h as f32 * 0.08));
    let f = (max_w / fw).min(max_h / fh);
    front.scaled_smooth((fw * f).round().max(1.0) as i32, (fh * f).round().max(1.0) as i32)
}

/// The most of the box's lane the medium on the table takes (`Layout::lane`): the box keeps the rest.
const MEDIUM_LANE: f32 = 0.45;

/// The narrowest the box gets beside a large medium: never so small it would read as nothing (it was left out below a
/// fourteenth of the screen before, the GBA's box on the AYN Thor).
fn box_least(w: i32, l: &Layout) -> i32 {
    (((l.lane.1 - l.lane.0) as f32 * 0.30) as i32).max(w / 14)
}

/// How much of the box's width the medium leaning against it covers: its edge only. A box's title runs nearly across
/// its whole front (the generated covers centre it), so more would cut its words.
const BOX_LEAN: f32 = 0.05;

/// Where the box stands: at the table's left edge, in front of the lamp's foot (the lamp stands further back), so the
/// medium leaning against its right edge leaves its cover in sight; never past the console.
fn deck_box_x(l: &Layout, box_w: i32, console_x: i32) -> i32 {
    let left = l.strip.0 + (8.0 * l.k) as i32;
    left.min(console_x - box_w - (12.0 * l.k) as i32).max(l.strip.0)
}

/// The deck's real-mechanism rig fitted to `room`, cached via `insert_scene::Rigged::cached_scaled`.
fn deck_rig_in(system: &str, kind: Game, room: (i32, i32)) -> Option<Rc<insert_scene::Rigged>> {
    let blocks = insert_scene::rig_blocks_in(system, kind, room)?;
    insert_scene::Rigged::cached_scaled(system, kind, blocks)
}

/// Rig fitted to the paused deck's room: closed lid/tray/door rigs with tall empty headroom above their closed body
/// (like the GameCube's open-lid margin) size to their visible closed body so they match other consoles in Pause.
fn deck_rig_paused_in(system: &str, kind: Game, room: (i32, i32)) -> Option<Rc<insert_scene::Rigged>> {
    let rig = deck_rig_in(system, kind, room)?;
    if rig.rig.clamshell.is_none() && rig.rig.kind() != pocket_ui::insert_rig::Kind::Cart {
        let (_, sy0, sw, sh) = rig.seen_rect();
        if sh > 0 && sw > 0 && sy0 > sh / 6 {
            let boost = (room.1 as f32 / sh as f32).min(room.0 as f32 / sw as f32);
            if boost > 1.08 {
                if let Some(larger) = insert_scene::Rigged::cached_scaled(system, kind, rig.scale * boost) {
                    return Some(larger);
                }
            }
        }
    }
    Some(rig)
}

/// Places a rigged console on `floor` centred around `cx` in `room_w`, clear of `lane_right`.
fn deck_rig_stand_at(cx: i32, room_w: i32, floor: i32, lane_right: i32, rig: &insert_scene::Rigged) -> RigStand {
    let (bw, bh) = (rig.base.w, rig.base.h);
    let (sx0, sy0, sw, sh) = rig.seen_rect();
    let ox = if rig.rig.clamshell.is_some() {
        (cx - bw / 2).min(cx + room_w / 2 - bw).max(lane_right - sx0).max(0)
    } else {
        let vis_cx = sx0 + sw / 2;
        (cx - vis_cx).min(cx + room_w / 2 - (sx0 + sw)).max(lane_right - sx0).max(0)
    };
    let oy = floor + rig.foot - bh;
    let stand = Stand {
        x: ox + sx0,
        y: oy + sy0,
        w: sw,
        h: sh,
        slot: (ox + sx0 + sw / 2, oy + sy0 + sh / 2),
        body: sw as f32,
        bar: 0x0c0c0d,
    };
    RigStand { origin: (ox, oy), stand }
}

/// The deck's console, fitted to its room on the table (`Layout::console_room`): larger than the shelf start's, which
/// shares its screen with the shelf; a system without a picture stands as the crate of games.
fn deck_console(system: &str, l: &Layout) -> Option<Rc<Sprite>> {
    deck_console_in(system, l.console_room)
}

/// `deck_console` fitted to a room of `w` x `h`.
fn deck_console_in(system: &str, (w, h): (i32, i32)) -> Option<Rc<Sprite>> {
    let art = pocket_ui::system_art::scene_get(system).or_else(|| pocket_ui::system_art::get(insert_scene::STAND_IN))?;
    Some(Rc::new(art.fitted(w, h)))
}

/// The case height the deck's medium is sized from, on a screen `h` high: the medium stands about as tall as the shelf
/// start makes it beside its case.
fn deck_case_h(h: i32) -> i32 {
    (h as f32 * 0.40).round() as i32
}
