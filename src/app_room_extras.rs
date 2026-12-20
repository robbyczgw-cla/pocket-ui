//! Part of the pocket-ui binary: the App's side of `pocket_ui::room_light` (light by time of day) and
//! `pocket_ui::room_deco` (decorations that grow with play) on the Shelf and the Cabinet, each switched by its row in
//! Settings → Look → Cozy extras (`cozy_extras::Extra::TimeOfDayLight`, `Extra::Decorations`).
//!
//! No work per frame: the light is read from the clock at most every [`LOOK_AGAIN`], the milestones from the library
//! when its case stickers changed or every [`LOOK_AGAIN`]; when either changed, the wood and the Shelf look's tiles are
//! made again once (`CabinetUi::room_changed`). While a Shelf or the Cabinet is on screen the app wakes once a minute
//! to look (`room_tick`) and asks for a frame only when something changed; with Motion off it doesn't wake by itself.

use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use pocket_ui::cabinet_art::Pic;
use pocket_ui::cozy_extras::{self, Extra};
use pocket_ui::gfx::Canvas;
use pocket_ui::media::Prop;
use pocket_ui::palette::*;
use pocket_ui::room_deco::Earned;
use pocket_ui::room_light::{self, Light};

use super::{App, Screen, Theme};

/// How long a reading of the clock or the library holds.
const LOOK_AGAIN: Duration = Duration::from_secs(20);

/// What the room's light and decorations were read as, and the framed "100 %" per scale.
#[derive(Default)]
pub(crate) struct Room {
    light: Option<(Instant, Light)>,
    /// Polling is independent of the optional light cache: Decorations can stay on with the light off.
    next_poll: Option<Instant>,
    earned: Option<(Instant, u64, Rc<Earned>)>,
    /// What the wood and tiles in the caches were made for (`Room::key`), and the light they are made in.
    pub(crate) made_for: Option<u64>,
    pub(crate) lit: Light,
    /// The evening TV glow's darkness when last looked at (`tv_glow::darkness`), and the one this frame's room is in
    /// (0: no glow; `App::tv_dark`).
    dark: Option<(Instant, f32)>,
    pub(crate) tv_dark: f32,
    /// The decorations' pictures per (prop, scale × 100), the framed "100 %" with its words on.
    pics: HashMap<(Prop, i32), Rc<Pic>>,
    /// The kept RetroAchievements tallies, read again only where a console's folder changed (`trophies::Kept`).
    kept: std::cell::RefCell<pocket_ui::trophies::Kept>,
    /// The cups' key when last read (`trophies::key`): not cleared by the poll, so a change is always seen.
    pub(crate) cups_key: Option<u64>,
    /// The season and Settings → Look → Seasons as last read (`App::room_seasons`), and the pieces placed and
    /// painted for them (`app_seasons`), per layout.
    pub(crate) seasons: Option<(Instant, Option<(pocket_ui::seasons::Season, pocket_ui::seasons::Mode)>)>,
    pub(crate) season_art: Option<(u64, Rc<super::app_seasons::SeasonArt>)>,
    /// The player's shelf props as drawn, per (prop, largest width, largest height, read generation).
    user_pics: HashMap<(usize, i32, i32, u64), Rc<Pic>>,
}

impl Room {
    /// Whether the minute poll is due, and its next deadline. A disabled or invalidated light cache must never
    /// make the library's milestone scan run on every input or animation frame.
    fn poll(&mut self, now: Instant) -> (bool, Instant) {
        if let Some(next) = self.next_poll.filter(|next| now < *next) {
            return (false, next);
        }
        let next = now + Duration::from_secs(60);
        self.next_poll = Some(next);
        (true, next)
    }

    /// The cups as last read (`App::room_earned`); none before that or with Trophies off.
    pub(crate) fn cups(&self) -> &[pocket_ui::trophies::Cup] {
        self.earned.as_ref().map_or(&[], |(_, _, e)| e.cups.as_slice())
    }

    /// Whether the cups were read and there are none (Trophies on, nothing earned yet).
    pub(crate) fn cups_known_empty(&self) -> bool {
        self.earned.as_ref().is_some_and(|(_, gen, e)| gen >> 63 == 1 && e.cups.is_empty())
    }

    /// Light, milestones, decorations switch, seasons (with the lamp's light, `app_seasons::key`) and the player's
    /// shelf props (switched on, and which set was read) together, for the caches.
    pub(crate) fn key(light: Light, earned: &Earned, seasons: u64) -> u64 {
        let props = if cozy_extras::on(Extra::ShelfProps) { pocket_ui::shelf_props::generation() + 1 } else { 0 };
        let deco = u64::from(cozy_extras::on(Extra::Decorations));
        light.key().wrapping_mul(0x9e37_79b9_7f4a_7c15)
            ^ earned.key()
            ^ seasons.wrapping_mul(0xc4ce_b9fe_1a85_ec53)
            ^ props.wrapping_mul(0x2545_f491_4f6c_dd1d)
            ^ deco.wrapping_mul(0x94d0_49bb_1331_11eb)
    }
}

/// With Decorations off: zero earned decorations (empty, no plant or milestone props).
fn empty_earned() -> Earned {
    Earned::default()
}

impl App {
    /// The room's light now (neutral with the extra off).
    pub(crate) fn room_light(&mut self) -> Light {
        if !cozy_extras::on(Extra::TimeOfDayLight) {
            return Light::NEUTRAL;
        }
        let now = Instant::now();
        let light_page = pal().void != 0;
        match self.cabinet.room.light {
            Some((at, l)) if now.duration_since(at) < LOOK_AGAIN && self.cabinet.room.made_for.is_some() => l,
            _ => {
                let l = room_light::at(room_light::minute_now(), light_page);
                self.cabinet.room.light = Some((now, l));
                l
            }
        }
    }

    /// How dark it is for the evening TV glow (0: no glow): the Cabinet with its TV place (not the look step's sample), the
    /// extra on, after dark by the clock (`tv_glow::darkness`), looked at every [`LOOK_AGAIN`] as the light is. The same
    /// whether the TV or a handheld game's handheld stands there: the room's light is part of the cached wood and tiles
    /// (`Room::key`), and changing it with every move between a handheld and a console game rebuilt them each time
    /// (RG35XX Plus, 19.11.: a move in the evening 77 ms instead of 14). The glow itself is the TV's only (`paint_cabinet_tv`).
    pub(crate) fn tv_dark(&mut self) -> f32 {
        let tv_on = self.theme == Theme::Cabinet && cozy_extras::on(Extra::CabinetTv) && self.sample_cover.is_none();
        if !tv_on || !cozy_extras::on(Extra::EveningGlow) {
            return 0.0;
        }
        let now = Instant::now();
        match self.cabinet.room.dark {
            Some((at, d)) if now.duration_since(at) < LOOK_AGAIN => d,
            _ => {
                let d = pocket_ui::tv_glow::darkness(room_light::minute_now());
                self.cabinet.room.dark = Some((now, d));
                d
            }
        }
    }

    /// The room's light `light` with the TV's evening on it: a little dimmer after dark (`tv_glow::dimmed`).
    fn tv_lit(&mut self, light: Light) -> Light {
        let dark = self.tv_dark();
        self.cabinet.room.tv_dark = dark;
        if dark > 0.0 { pocket_ui::tv_glow::dimmed(light, dark) } else { light }
    }

    /// What the player has earned, as the shelves show it.
    /// With Trophies on, the cups too (`trophies`: the kept RetroAchievements tallies, read again every [`LOOK_AGAIN`]
    /// like the rest, so a game's new tally after playing shows within that time); with Decorations off and Trophies on,
    /// the classic shelf plus the cups.
    /// The cups and mementos read again at the next frame instead of after [`LOOK_AGAIN`] (back from a game or the other
    /// view, which may have kept new tallies).
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub(crate) fn room_look_again(&mut self) {
        self.cabinet.room.earned = None;
        self.cabinet.dirty = true;
    }

    pub(crate) fn room_earned(&mut self) -> Rc<Earned> {
        let (deco, cups) = (cozy_extras::on(Extra::Decorations), cozy_extras::on(Extra::Trophies));
        if !deco && !cups {
            thread_local!(static EMPTY: Rc<Earned> = Rc::new(empty_earned()));
            return EMPTY.with(Rc::clone);
        }
        let now = Instant::now();
        let gen = self.library.case_generation() ^ ((deco as u64) << 62) ^ ((cups as u64) << 63);
        match &self.cabinet.room.earned {
            Some((at, g, e)) if *g == gen && now.duration_since(*at) < LOOK_AGAIN => e.clone(),
            _ => {
                let mut e = if deco { self.library.earned() } else { empty_earned() };
                if cups {
                    e.cups = self.trophy_cups();
                }
                // A new or grown cup: the Cabinet's Trophies shelf is made again, and its open list with it. Compared with a
                // key kept apart from the cache, which the minute's poll clears before reading again.
                let key = pocket_ui::trophies::key(&e.cups);
                let changed = self.cabinet.room.cups_key.is_some_and(|k| k != key);
                self.cabinet.room.cups_key = Some(key);
                let e = Rc::new(e);
                self.cabinet.room.earned = Some((now, gen, e.clone()));
                if changed {
                    self.cabinet.dirty = true;
                    self.trophy_items_again(&e.cups);
                }
                e
            }
        }
    }

    /// Every game's cup from the kept tallies (`trophies::kept`: one folder read per console with tallies).
    pub(crate) fn trophy_cups(&self) -> Vec<pocket_ui::trophies::Cup> {
        let kept = self.cabinet.room.kept.borrow_mut().again(&self.data_dir);
        if kept.is_empty() {
            return Vec::new();
        }
        let games = self.systems.iter().flat_map(|s| s.games.iter().map(move |g| (s.name.as_str(), g.path.as_path(), g.name.as_str())));
        pocket_ui::trophies::cups(&kept, games)
    }

    /// At the start of a Shelf or Cabinet frame: the light and milestones, the cached wood and tiles
    /// made again when any changed since they were made.
    pub(crate) fn room_sync(&mut self) -> (Light, Rc<Earned>) {
        let (light, earned) = (self.room_light(), self.room_earned());
        let light = self.tv_lit(light);
        let key = Room::key(light, &earned, super::app_seasons::key(self.room_seasons()));
        if self.cabinet.room.made_for != Some(key) {
            if self.cabinet.room.made_for.is_some() {
                self.cabinet.room_changed();
            }
            self.cabinet.room.made_for = Some(key);
            self.cabinet.room.lit = light;
        }
        (light, earned)
    }

    /// Once a minute while a Shelf or the Cabinet is on screen with either extra on: a frame when the light or the
    /// milestones changed. None otherwise (and with Motion off: the light follows the next frame painted anyway).
    pub(crate) fn room_tick(&mut self, now: Instant) -> Option<Instant> {
        let shown = matches!(self.theme, Theme::Shelf | Theme::Cabinet)
            && self.screen == Screen::Home
            && self.running.is_none()
            && self.settings_page.is_none()
            && self.sleep.state() == pocket_ui::sleep::State::Awake;
        let on = cozy_extras::on(Extra::TimeOfDayLight)
            || cozy_extras::on(Extra::Decorations)
            || cozy_extras::on(Extra::Trophies)
            || cozy_extras::on(Extra::EveningGlow)
            || self.seasons != pocket_ui::seasons::Mode::Off;
        if !shown || !on || pocket_ui::motion::level() == pocket_ui::motion::Motion::Off {
            return None;
        }
        let (due, next) = self.cabinet.room.poll(now);
        if !due {
            return Some(next);
        }
        let before = self.cabinet.room.made_for;
        self.cabinet.room.light = None;
        self.cabinet.room.earned = None;
        self.cabinet.room.dark = None;
        self.cabinet.room.seasons = None;
        let (light, earned) = (self.room_light(), self.room_earned());
        let light = self.tv_lit(light);
        let seasons = super::app_seasons::key(self.room_seasons());
        if before != Some(Room::key(light, &earned, seasons)) {
            self.request_redraw();
        }
        Some(next)
    }

    /// The picture of `prop` at scale `f` (screen pixels a template pixel) with what was earned: the plant at its
    /// stage; the framed "100 %" with its words. Made once.
    pub(crate) fn room_prop_pic(&mut self, prop: Prop, earned: &Earned, f: f32) -> Rc<Pic> {
        pocket_ui::room_props::prop_pic(&mut self.cabinet.room.pics, &mut self.text, prop, earned, f)
    }
}

pub(crate) use pocket_ui::room_props::deco_for;

impl App {
    /// The player's shelf props for the shelf with the number `seed` (`shelf_props::for_shelf`), each as large as fits
    /// `max_w` x `max_h` at a whole scale (`shelf_props::pic`); none with the extra off or no picture read. Made once.
    pub(crate) fn shelf_user_props(&mut self, seed: u32, max_w: i32, max_h: i32) -> Vec<Rc<Pic>> {
        if !cozy_extras::on(Extra::ShelfProps) {
            return Vec::new();
        }
        let (props, gen) = (pocket_ui::shelf_props::loaded(), pocket_ui::shelf_props::generation());
        let pics = &mut self.cabinet.room.user_pics;
        pocket_ui::shelf_props::for_shelf(seed, props.len())
            .into_iter()
            .filter_map(|i| {
                let key = (i, max_w, max_h, gen);
                if let Some(p) = pics.get(&key) {
                    return Some(p.clone());
                }
                let pic = Rc::new(pocket_ui::shelf_props::pic(&props[i], max_w, max_h)?);
                if pics.len() > 32 {
                    pics.clear();
                }
                pics.insert(key, pic.clone());
                Some(pic)
            })
            .collect()
    }

    /// The largest a shelf prop stands at a shelf scale `f` in `room` lines: about a built-in figurine's height (a
    /// quarter more), never over two thirds of the room, at most twice as wide as high.
    pub(crate) fn shelf_user_prop_box(&mut self, earned: &Earned, f: f32, room: i32) -> (i32, i32) {
        let figure = self.room_prop_pic(Prop::Figure(pocket_ui::room_deco::Figure::Robot), earned, f).h;
        let h = (figure * 5 / 4).min(room * 2 / 3).max(1);
        (h * 2, h)
    }
}

/// The lamp's glow behind it: a soft warm light round its shade, `strength` 0-255 (`Light::lamp`), inside `clip`
/// (x0, y0, x1, y1: the shelf's compartment, so it never spills onto the board above). The light's shape is made once
/// per lamp size and strength (`glow_mask`) and painted into a picture that is kept (the Cabinet's back wall,
/// `lit_wall`; the Shelf look's tile), never per frame.
pub(crate) fn lamp_glow(c: &mut Canvas, lamp: &Pic, x: i32, y: i32, strength: u8, clip: (i32, i32, i32, i32)) {
    lamp_glow_as(c, lamp, x, y, strength, clip, false)
}

/// [`lamp_glow`], `soft` (Cozy extras → Soft lamp light, the Cabinet's lamp): the light falls from the shade's opening
/// in dithered steps, brightest under and over the shade, onto the floor and the cases beside it, no rings
/// (`soft_mask`).
pub(crate) fn lamp_glow_as(c: &mut Canvas, lamp: &Pic, x: i32, y: i32, strength: u8, clip: (i32, i32, i32, i32), soft: bool) {
    if strength == 0 {
        return;
    }
    let mask = if soft { soft_mask(lamp.w, lamp.h, strength) } else { glow_mask(lamp.w, lamp.h, strength) };
    let (mw, mh) = if soft { soft_size(lamp.w, lamp.h) } else { (lamp.w * 4, lamp.h * 3 / 2) };
    let (left, top) = if soft { (x + lamp.w / 2 - mw / 2, y + lamp.h * 3 / 10 - mh / 2) } else { (x + lamp.w / 2 - mw / 2, y + lamp.h / 4 - mh / 2) };
    let (x0, x1) = (left.max(clip.0).max(0), (left + mw).min(clip.2).min(c.w));
    let (y0, y1) = (top.max(clip.1).max(0), (top + mh).min(clip.3).min(c.h));
    let (gr, gg, gb) = (room_light::LAMP_GLOW >> 16 & 0xff, room_light::LAMP_GLOW >> 8 & 0xff, room_light::LAMP_GLOW & 0xff);
    if c.n() != 1 {
        // Painted natively (docs/dev/native-paint.md): the four design pixels of each screen pixel as below, averaged.
        return pocket_ui::cabinet_art::cells_over(c, x0, x1, y0, y1, |xx, yy, d| {
            let a = mask[((yy - top) * mw + xx - left) as usize] as u32;
            if a == 0 {
                return d;
            }
            let mixc = |dc: u32, gc: u32| (dc * (256 - a) + gc * a) >> 8;
            mixc(d >> 16 & 0xff, gr) << 16 | mixc(d >> 8 & 0xff, gg) << 8 | mixc(d & 0xff, gb)
        });
    }
    let c_w = c.w;
    for yy in y0..y1 {
        let m = &mask[((yy - top) * mw) as usize..][..mw as usize];
        let row = &mut c.pixels_mut()[(yy * c_w) as usize..][..c_w as usize];
        for xx in x0..x1 {
            let a = m[(xx - left) as usize] as u32;
            if a == 0 {
                continue;
            }
            let d = row[xx as usize];
            let mixc = |dc: u32, gc: u32| (dc * (256 - a) + gc * a) >> 8;
            // The alpha byte stays (the glow is also painted into the wood's pictures, `lit_wall`).
            row[xx as usize] = d & 0xff00_0000 | mixc(d >> 16 & 0xff, gr) << 16 | mixc(d >> 8 & 0xff, gg) << 8 | mixc(d & 0xff, gb);
        }
    }
}

/// The soft light's size for a lamp `w` x `h`: five lamps wide, two and a half high.
fn soft_size(w: i32, h: i32) -> (i32, i32) {
    (w * 5, h * 5 / 2)
}

/// The soft light's shape (`lamp_glow_as`): from the bulb inside the shade (three tenths down the lamp), falling off as
/// 1 / (1 + r²)^1.5 with r in shade widths, a little stronger up and down (the shade's open ends) than sideways, the
/// lower half a little brighter (the floor); nine steps with a 4x4 Bayer dither between them, 0-100 (two fifths of the
/// light at most). Kept per size and strength, like [`glow_mask`].
fn soft_mask(w: i32, h: i32, strength: u8) -> Rc<Vec<u8>> {
    thread_local!(static MASKS: std::cell::RefCell<HashMap<(i32, i32, u8), Rc<Vec<u8>>>> = Default::default());
    const BAYER: [[f32; 4]; 4] = [[0.0, 8.0, 2.0, 10.0], [12.0, 4.0, 14.0, 6.0], [3.0, 11.0, 1.0, 9.0], [15.0, 7.0, 13.0, 5.0]];
    MASKS.with(|m| {
        let mut m = m.borrow_mut();
        if let Some(v) = m.get(&(w, h, strength)) {
            return v.clone();
        }
        let (mw, mh) = soft_size(w, h);
        let (cx, cy) = (mw as f32 / 2.0, mh as f32 / 2.0);
        let shade = (w as f32 * 0.8).max(1.0);
        let max = strength as f32 / 255.0 * 0.40;
        let mut v = vec![0u8; (mw * mh) as usize];
        for y in 0..mh {
            for x in 0..mw {
                let (dx, dy) = ((x as f32 + 0.5 - cx) / shade, (y as f32 + 0.5 - cy) / shade);
                let r2 = dx * dx + dy * dy;
                let ang = dy.abs().atan2(dx.abs());
                let cone = 0.5 + 0.5 * ((ang - 0.45) / 0.6).clamp(0.0, 1.0).powf(1.5);
                let down = 0.85 + 0.15 * (dy * 3.0).tanh();
                let l = (1.5 / (1.0 + r2 * 0.35).powf(1.5) * cone * down - 0.05).max(0.0).min(1.0);
                // the mask's edge fades to nothing: no step where it ends
                let edge = (1.0 - ((x as f32 + 0.5 - cx) / cx).abs().max(((y as f32 + 0.5 - cy) / cy).abs())).clamp(0.0, 0.15) / 0.15;
                let t = (BAYER[(y & 3) as usize][(x & 3) as usize] + 0.5) / 16.0;
                let q = ((l * edge * 9.0 + t).floor() / 9.0).min(1.0);
                v[(y * mw + x) as usize] = (max * q * 256.0) as u8;
            }
        }
        if m.len() > 8 {
            m.clear();
        }
        let v = Rc::new(v);
        m.insert((w, h, strength), v.clone());
        v
    })
}

/// The glow's shape for a lamp `w` x `h`: an ellipse twice the lamp's width each side and three quarters of its height
/// up and down, in eight soft steps, strongest by the shade; 0-82 (a third of the light at most). Kept per size and
/// strength (a handful at most).
fn glow_mask(w: i32, h: i32, strength: u8) -> Rc<Vec<u8>> {
    thread_local!(static MASKS: std::cell::RefCell<HashMap<(i32, i32, u8), Rc<Vec<u8>>>> = Default::default());
    MASKS.with(|m| {
        let mut m = m.borrow_mut();
        if let Some(v) = m.get(&(w, h, strength)) {
            return v.clone();
        }
        let (mw, mh) = (w * 4, h * 3 / 2);
        let (rx, ry) = (mw as f32 / 2.0, mh as f32 / 2.0);
        let max = strength as f32 / 255.0 * 0.32;
        let mut v = vec![0u8; (mw * mh) as usize];
        for y in 0..mh {
            let dy = (y as f32 + 0.5 - ry) / ry;
            for x in 0..mw {
                let dx = (x as f32 + 0.5 - rx) / rx;
                let d = dx * dx + dy * dy;
                if d < 1.0 {
                    let step = ((1.0 - d) * 8.0).ceil() / 8.0;
                    v[(y * mw + x) as usize] = (max * step * step * 256.0) as u8;
                }
            }
        }
        if m.len() > 8 {
            m.clear();
        }
        let v = Rc::new(v);
        m.insert((w, h, strength), v.clone());
        v
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decorations_poll_once_a_minute_even_with_the_light_off() {
        let mut room = Room::default();
        let start = Instant::now();
        let next = start + Duration::from_secs(60);
        assert_eq!(room.poll(start), (true, next));
        // Time-of-day light off leaves this cache empty. At 60 Hz, none of the intervening animation/input
        // turns may trigger another full-library milestone scan or postpone the existing wake-up.
        for frame in 1..3600 {
            assert!(room.light.is_none());
            assert_eq!(room.poll(start + Duration::from_secs_f64(frame as f64 / 60.0)), (false, next));
        }
        assert_eq!(room.poll(next), (true, next + Duration::from_secs(60)));
        // Rebuilding the light for a palette change also leaves the polling deadline alone.
        room.light = Some((next, Light::NEUTRAL));
        assert_eq!(room.poll(next + Duration::from_secs(1)), (false, next + Duration::from_secs(60)));
    }

    #[test]
    fn the_glow_stays_in_its_compartment() {
        let mut buf = vec![0u32; 200 * 120];
        let mut c = Canvas::new(&mut buf, 200, 120);
        let lamp = Pic::new(30, 50, 0xff00_0000);
        lamp_glow(&mut c, &lamp, 80, 60, 255, (20, 40, 180, 110));
        for y in 0..120 {
            for x in 0..200 {
                let lit = buf[y * 200 + x] != 0;
                if lit {
                    assert!((20..180).contains(&x) && (40..110).contains(&y), "{x},{y}");
                }
            }
        }
        assert!(buf.iter().filter(|p| **p != 0).count() > 500);
    }
}
