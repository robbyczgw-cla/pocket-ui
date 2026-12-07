//! Part of the pocket-ui binary: the window on the second screen (`pocket_ui::second_screen`, docs/DUAL-SCREEN.md): the
//! RG DS Plus's lower panel, or an explicitly named test output.
//!
//! After the first frame a controller thread watches the outputs (on the RG DS Plus it logs the panel table's line
//! too). Only with a second screen is a second window made; elsewhere nothing here runs. The window shows the console
//! deck (`app_console_deck`): the game the shelf rests on, its console on a table and its cartridge in front of it, made
//! once the selection has rested `FOLLOW_MS`, so scrolling paints nothing below. A system row shows its console, any
//! other row a short line. A on that game plays its start here (the medium goes into the console, the screen fades),
//! then the screen is switched off (output and backlight) for the game, but for DS and 3DS, whose emulator uses it: our
//! window goes to sway's scratchpad then. Settings → Screen & sound → Lower screen: Off keeps it off; Kids mode too.
//!
//! The other states: a game card or the game switcher above shows that game's deck below; the pause menu over a
//! one-screen game lights the screen with the game in its console and a Continue pill; when the game ends, its medium
//! comes back out of the console onto the table (the eject). Touch here acts on lift and only does what a button does:
//! a tap on the deck opens that game's card above, a tap while the card is open closes it, a tap on Continue resumes.

use std::rc::Rc;
use std::time::{Duration, Instant};

use pocket_ui::gfx::Canvas;
use pocket_ui::second_screen::{self, Power};
use pocket_ui::touch::{self, Gesture, TouchEvent};
use winit::event_loop::ActiveEventLoop;
use winit::window::{Window, WindowId};

use super::app_console_deck::{Deck, Scene};
use super::{App, Item, UserEvent};

pub(crate) struct Second {
    window: Rc<Window>,
    surface: pocket_ui::frame::Presenter<softbuffer::Surface<Rc<Window>, Rc<Window>>>,
    /// What the shelf rests on, and since when.
    wanted: Option<Option<Item>>,
    wanted_since: Instant,
    /// What the window shows.
    shown: Option<Option<Item>>,
    deck: Option<Deck>,
    /// Repaints after a new game, for its pictures, which come from threads (`AGAIN_MS`).
    again: usize,
    again_from: Instant,
    visible: std::collections::HashSet<pocket_ui::picture_loader::Key>,
    power: Power,
    /// The first power change was sent (`second_screen_tick`).
    powered: bool,
    /// The game going into its console here: since when, and whether Cozy's way (`second_screen_launch`).
    start: Option<(Instant, bool)>,
    /// The game that runs or ran last (its ROM): the pause shows it in its console, the eject takes it out.
    played: Option<std::path::PathBuf>,
    /// The pause menu is open over that game: the deck shows it in its console (`console_deck::IN_SLOT`).
    paused: bool,
    /// The game ended: its medium comes out of the console, since when and Cozy's way (`console_deck::eject_moment`).
    eject: Option<(Instant, bool)>,
    /// Touches on this screen, and where the pause's Continue pill was painted last (x, y, w, h).
    touch_rec: touch::Recognizer,
    pub(crate) pill: Option<(i32, i32, i32, i32)>,
    /// The pause menu's main page is in front (nothing over it): only then the Continue pill shows and takes a tap.
    pill_on: bool,
}

/// After a game appears below: painted again this long after, for the cover and the label still being read.
const AGAIN_MS: [u64; 5] = [150, 400, 900, 2000, 4000];

/// Animation frames on the second window: the start below.
const FRAME: Duration = Duration::from_millis(16);

impl App {
    /// The controller that watches the two outputs (`after_first_frame`).
    pub(crate) fn second_screen_start(&mut self) {
        #[cfg(target_os = "linux")]
        {
            let proxy = std::sync::Mutex::new(self.proxy.clone());
            self.second_control = second_screen::Controller::start(move |outputs| {
                proxy.lock().is_ok_and(|p| p.send_event(UserEvent::SecondScreen(outputs)).is_ok())
            });
        }
    }

    /// A second screen is there: the second window, which sway's rule puts on its output (`second_screen::rule_cmd`).
    pub(crate) fn second_screen_found(&mut self, el: &ActiveEventLoop, _main: String, _output: String) {
        if self.second.is_some() {
            return;
        }
        println!("second screen: on {_output}, the shelf on {_main} (placed)");
        let attrs = Window::default_attributes().with_title(second_screen::TITLE);
        #[cfg(target_os = "linux")]
        let attrs = {
            use winit::platform::wayland::WindowAttributesExtWayland;
            attrs.with_name(second_screen::APP_ID, second_screen::APP_ID)
        };
        let window = match el.create_window(attrs) {
            Ok(w) => Rc::new(w),
            Err(e) => {
                eprintln!("second screen: no window ({e})");
                return;
            }
        };
        let mut surface = pocket_ui::frame::Presenter::empty();
        let for_surface = window.clone();
        surface.set_factory(move || {
            let context = softbuffer::Context::new(for_surface.clone()).map_err(|e| pocket_ui::frame::FrameError(format!("context: {e}")))?;
            softbuffer::Surface::new(&context, for_surface.clone()).map_err(|e| pocket_ui::frame::FrameError(format!("surface: {e}")))
        });
        window.request_redraw();
        self.second = Some(Second {
            window,
            surface,
            wanted: None,
            wanted_since: Instant::now(),
            shown: None,
            deck: None,
            again: AGAIN_MS.len(),
            again_from: Instant::now(),
            visible: Default::default(),
            // Lit or not from the first tick on: ROCKNIX leaves the lower panel powered off or on, depending on its
            // rules, so the first change powers it as it should be.
            power: Power::Off,
            powered: false,
            start: None,
            played: None,
            paused: false,
            eject: None,
            touch_rec: Default::default(),
            pill: None,
            pill_on: false,
        });
    }

    pub(crate) fn is_second_window(&self, id: WindowId) -> bool {
        self.second.as_ref().is_some_and(|s| s.window.id() == id)
    }

    /// The lower screen shows the deck: Settings → Screen & sound → Lower screen is Game info, and Kids mode is not on (a child's
    /// shelf keeps the lower screen dark, nothing there to tap or watch).
    fn second_screen_wanted(&self) -> bool {
        self.second_screen_on && !self.kids_live()
    }

    /// A game is starting at `path`: when the deck below is on, its medium goes into its console there and the shelf
    /// above plays no start of its own and does not hold the game (`launch_animation`). True when it plays below. A press
    /// before the deck has followed the selection (`FOLLOW_MS`) makes the deck of that game at once.
    pub(crate) fn second_screen_launch(&mut self, path: &std::path::Path, hosted: bool) -> bool {
        if !self.second_screen_wanted() || self.second.as_ref().is_none_or(|s| s.power != Power::Lit) {
            return false;
        }
        let shows = self.second.as_ref().and_then(|s| s.deck.as_ref()).is_some_and(|d| d.path.as_deref() == Some(path));
        let item = match shows {
            true => self.second.as_ref().and_then(|s| s.deck.as_ref()).and_then(|d| d.item),
            false => self.items.get(self.sel).copied().filter(|i| self.card_game(*i).is_some_and(|g| g.2 == path)),
        };
        let Some(item) = item else { return false };
        if !shows {
            let deck = self.make_deck(Some(item));
            let Some(sec) = self.second.as_mut() else { return false };
            sec.deck = Some(deck);
            sec.shown = Some(Some(item));
            sec.wanted = Some(Some(item));
        }
        let cozy = pocket_ui::cabinet::starts_cozy(self.cozy(), pocket_ui::motion::level());
        self.deck_start_sounds(self.deck_start_parts(item), cozy, hosted);
        let Some(sec) = self.second.as_mut() else { return false };
        sec.start = Some((Instant::now(), cozy));
        sec.window.request_redraw();
        println!("second screen: the start plays below ({})", if cozy { "cozy" } else { "quick" });
        true
    }

    /// Follows the shelf and the game (from `about_to_wait`); the next time it needs to look again.
    pub(crate) fn second_screen_tick(&mut self, now: Instant) -> Option<Instant> {
        // One screen: nothing here, not even a look at the game or sleep (`second_screen_start` made no controller).
        if self.second.is_none() && self.second_control.is_none() {
            return None;
        }
        // The start below has played (or its game ended first): the screen goes as the game wants it.
        // The game's process starts after A (`pending_launch`), `running` only once it has.
        let launching = self.running.is_some() || self.pending_launch.is_some();
        let starting = self.second.as_mut().is_some_and(|sec| {
            let playing = launching && sec.start.is_some_and(|(at, cozy)| now < at + pocket_ui::console_deck::start_len(cozy));
            if !playing && !launching && sec.start.take().is_some() {
                // The game ended or never came (a failed start, a quick quit) while the screen stayed lit: the deck is
                // made again (play time, slots) and painted, not left on the last frame of the start.
                sec.shown = None;
                sec.wanted_since = now.checked_sub(Duration::from_millis(second_screen::FOLLOW_MS)).unwrap_or(now);
                sec.window.request_redraw();
            }
            playing
        });
        // The pause menu over the game (not an app); also after its Quit while the game saves and ends (`quit`), so the
        // screen stays lit and the eject follows straight on.
        let paused = (self.menu.is_some() || self.quit.is_some()) && self.running.as_ref().is_some_and(|r| !r.is_app());
        let no_game = self.running.is_none();
        let running = self.running.as_ref().map(|r| second_screen::running_key(&r.system, r.hosted()));
        let power = second_screen::power_now(running, self.second_screen_wanted(),
            self.sleep.state() == pocket_ui::sleep::State::Awake, starting, paused);
        if let Some(control) = self.second_control.as_mut() { control.set_power(power); }
        let ran = self.running.as_ref().filter(|r| !r.is_app() && !r.path.as_os_str().is_empty()).map(|r| r.path.clone());
        // Screenshots and the pause menu's picture: both screens while the game's emulator has both (DraStic), from the
        // game itself, so the start and the way back never leave the choice a step behind (`second_screen::grim_output`).
        second_screen::set_game_on_both(running.is_some_and(second_screen::emulator_owns_both));
        let sec = self.second.as_mut()?;
        let was = sec.power;
        if ran.is_some() { sec.played = ran.clone(); }
        if power != sec.power || !sec.powered {
            sec.power = power;
            sec.powered = true;
            if power == Power::Lit && !starting {
                // Made again after playing: the player's time and save slots may have changed.
                sec.start = None;
                sec.shown = None;
                sec.wanted_since = now.checked_sub(Duration::from_millis(second_screen::FOLLOW_MS)).unwrap_or(now);
                sec.window.request_redraw();
            }
        }
        if power != Power::Lit {
            sec.paused = false;
            sec.eject = None;
            // A game that ended while this screen stays dark (Off, Kids mode, asleep) has nothing to come out of.
            if no_game { sec.played = None; }
            return None;
        }
        if starting {
            sec.window.request_redraw();
            return Some(now + FRAME);
        }
        // The pause menu: the game in its console, made once as the menu opens.
        if paused {
            let front = self.second_pause_in_front();
            let sec = self.second.as_mut()?;
            if sec.pill_on != front {
                sec.pill_on = front;
                sec.window.request_redraw();
            }
            if !sec.paused {
                sec.paused = true;
                sec.eject = None;
                // HOME while the start below was still playing: the start is over, the pause shows.
                sec.start = None;
                let item = ran.as_deref().and_then(|p| self.second_item_of(p));
                let deck = self.make_deck(item);
                let sec = self.second.as_mut()?;
                sec.deck = Some(deck);
                sec.shown = None;
                sec.again = 0;
                sec.again_from = now;
                sec.window.request_redraw();
            }
            return self.second_again(now);
        }
        // The game ended with the screen dark, under the emulator or paused: its medium comes back out (`eject`).
        let ended = self.running.is_none() && (sec.paused || matches!(was, Power::Off | Power::Emulator) && sec.powered);
        if ended && sec.eject.is_none() && sec.start.is_none() {
            let played = sec.played.take();
            sec.paused = false;
            if let Some(item) = played.as_deref().and_then(|p| self.second_item_of(p)) {
                let cozy = pocket_ui::cabinet::starts_cozy(self.cozy(), pocket_ui::motion::level());
                let deck = self.make_deck(Some(item));
                let sec = self.second.as_mut()?;
                sec.deck = Some(deck);
                sec.shown = Some(Some(item));
                sec.wanted = Some(Some(item));
                sec.wanted_since = now;
                sec.eject = Some((now, cozy));
                sec.again = 0;
                sec.again_from = now;
                println!("second screen: the game comes out of its console ({})", if cozy { "cozy" } else { "quick" });
            }
        }
        let sec = self.second.as_mut()?;
        sec.paused = false;
        // Only the game that just ended comes out, once: a later Off → on (Settings, Kids mode, a wake) ejects nothing.
        if no_game { sec.played = None; }
        if let Some((at, cozy)) = sec.eject {
            if now < at + pocket_ui::console_deck::eject_len(cozy) {
                sec.window.request_redraw();
                return Some(now + FRAME);
            }
            sec.eject = None;
            sec.window.request_redraw();
        }
        // What the screen above shows a game of: the shelf's selection, an open card's game, the switcher's card. Settings,
        // a menu or a page over the shelf keep the screen below as it is.
        let want = if let Some(open) = self.card.as_ref() {
            Some(self.second_item_of(&open.path).or(Some(open.item)))
        } else if let Some(sw) = self.switcher.as_ref() {
            sw.entries.get(sw.sel).map(|e| self.second_item_of(&e.path))
        } else if self.menu.is_none() && self.settings_page.is_none() {
            Some(self.items.get(self.sel).copied())
        } else {
            None
        };
        if let Some(want) = want {
            let sec = self.second.as_mut()?;
            if sec.wanted != Some(want) {
                sec.wanted = Some(want);
                sec.wanted_since = now;
            }
        }
        let sec = self.second.as_mut()?;
        if sec.wanted.is_some() && sec.wanted != sec.shown {
            let due = sec.wanted_since + Duration::from_millis(second_screen::FOLLOW_MS);
            if now < due {
                return Some(due);
            }
            let want = sec.wanted.flatten();
            sec.shown = sec.wanted;
            sec.again = 0;
            sec.again_from = now;
            let deck = self.make_deck(want);
            let sec = self.second.as_mut()?;
            sec.deck = Some(deck);
            sec.window.request_redraw();
        }
        self.second_again(now)
    }

    /// The repaints after a new deck, for its pictures (`AGAIN_MS`), and the presenter's retry: when to look again.
    fn second_again(&mut self, now: Instant) -> Option<Instant> {
        let sec = self.second.as_mut()?;
        let mut wake: Option<Instant> = sec.surface.retry_at().map(|at| {
            if now >= at { sec.window.request_redraw(); }
            at.max(now + FRAME)
        });
        if let Some(ms) = AGAIN_MS.get(sec.again) {
            let at = sec.again_from + Duration::from_millis(*ms);
            if now >= at {
                sec.again += 1;
                sec.window.request_redraw();
            }
            if let Some(at) = AGAIN_MS.get(sec.again).map(|ms| sec.again_from + Duration::from_millis(*ms)) {
                wake = Some(wake.map_or(at, |w| w.min(at)));
            }
        }
        wake
    }

    /// The shelf's item of the game at `path`: its place on the shelf, else its line in the recent games; None for a
    /// game on neither (the deck then shows the line for no game).
    fn second_item_of(&self, path: &std::path::Path) -> Option<Item> {
        self.item_of_path(path).or_else(|| self.recents.list.iter().position(|r| r.path == path).map(Item::Recent))
    }

    /// The pause menu's main page is what the upper screen shows, nothing over it (the switcher, quick settings, a
    /// notice): the Continue pill below may show and resume the game.
    fn second_pause_in_front(&self) -> bool {
        let w = self.where_now();
        // `Pause(None)`: the Big look's own pause, its main screen.
        matches!(w.place, super::app_where::Place::Pause(Some(super::Page::Main) | None)) && w.covers.is_empty()
            && self.menu.as_ref().is_some_and(|m| !m.quitting && m.saving.is_none())
    }

    /// What the screen below plays now: the start, the eject, the game in its console under the pause menu, or the deck at rest.
    fn second_scene(sec: &Second) -> Scene {
        match (sec.start, sec.eject) {
            (Some((at, cozy)), _) => Scene::Start(at.elapsed(), cozy),
            (None, Some((at, cozy))) => Scene::Eject(at.elapsed(), cozy),
            _ if sec.paused => Scene::Paused(sec.pill_on),
            _ => Scene::Rest,
        }
    }

    /// A touch on the lower screen (the RG DS Plus's touch screen lies on it): it acts on lift and only as a button would.
    /// On the deck of the shelf's game: that game's card above (X). With a card open: closed (B). Under the pause menu's
    /// main page: Continue, on its pill only. Anything else, a game or a dark screen: dropped, as before.
    pub(crate) fn second_touch(&mut self, el: &ActiveEventLoop, ev: TouchEvent) -> Option<touch::Ignored> {
        let lit = self.second.as_ref().is_some_and(|s| s.power == Power::Lit && s.start.is_none() && s.eject.is_none());
        // A start fading above (`launch_at`) counts only off a game: it stays set while the game it started runs.
        let launching = self.launch_at.is_some() && self.running.is_none();
        if !lit || self.kids_live() || launching || self.sys.is_open() || self.setup.is_some() {
            return Some(touch::Ignored::LowerScreen);
        }
        if !self.sleep.touched() {
            return Some(touch::Ignored::Asleep);
        }
        let sec = self.second.as_mut()?;
        let size = sec.window.inner_size();
        let (x, y) = touch::to_px((ev.x, ev.y), size.width, size.height);
        let Some(Gesture::Tap { x, y }) = sec.touch_rec.feed(ev.phase, x, y, Instant::now(), (64.0, 64.0)) else { return None };
        let (paused, pill) = (sec.paused, sec.pill);
        let deck = sec.deck.as_ref().and_then(|d| d.item.zip(d.path.clone()));
        if paused {
            let on_pill = pill.is_some_and(|(px, py, pw, ph)| (x as i32) >= px && (x as i32) < px + pw && (y as i32) >= py && (y as i32) < py + ph);
            if on_pill && self.second_pause_in_front() {
                println!("second screen: Continue tapped below");
                self.resume_game(None);
                return None;
            }
            return Some(touch::Ignored::PauseMenu);
        }
        if self.running.is_some() {
            return Some(touch::Ignored::Game);
        }
        // The card in front, nothing over it (a notice would take the B).
        if self.card.is_some() && self.where_now().covers.is_empty() {
            println!("second screen: tap below closes the card");
            self.tap_button(el, super::CANCEL);
            return None;
        }
        // The shelf itself in front, nothing over it (not Search, a console page or a notice over a selected game).
        let on_shelf = {
            let w = self.where_now();
            matches!(w.place, super::app_where::Place::Shelf(_)) && w.covers.is_empty()
        };
        let selected = self.items.get(self.sel).copied();
        match deck {
            Some((item, path)) if on_shelf && selected == Some(item) && self.card_game(item).is_some_and(|g| g.2 == path) => {
                println!("second screen: tap below opens the card");
                self.open_card();
                self.request_redraw();
                None
            }
            _ => Some(touch::Ignored::NothingToTouch),
        }
    }

    /// A frame of the second window.
    pub(crate) fn draw_second(&mut self) {
        let Some(sec) = self.second.as_mut() else { return };
        if sec.power != Power::Lit {
            return;
        }
        let size = sec.window.inner_size();
        let (Some(w), Some(h)) = (std::num::NonZeroU32::new(size.width), std::num::NonZeroU32::new(size.height)) else { return };
        let mut surface = std::mem::replace(&mut sec.surface, pocket_ui::frame::Presenter::empty());
        let mut deck = sec.deck.take();
        let scene = Self::second_scene(sec);
        // Each window keeps its own image dependencies: a late cover updates only the window showing it.
        let primary_visible = std::mem::take(&mut self.pictures.visible);
        let drawn = surface.draw_scaled(w, h, &mut |c| {
            self.paint_in_appearance(c, &mut |app, c| app.paint_second(c, &mut deck, scene));
        });
        let visible = std::mem::replace(&mut self.pictures.visible, primary_visible);
        if let Some(sec) = self.second.as_mut() {
            sec.surface = surface;
            sec.deck = deck;
            if drawn {
                sec.visible = visible;
                pocket_ui::mark!("second-frame");
            }
        }
    }

    /// A picture came: the screen below is painted again when it shows it.
    pub(crate) fn second_picture_changed(&self, key: &pocket_ui::picture_loader::Key) {
        if let Some(sec) = self.second.as_ref().filter(|s| s.power == Power::Lit && s.visible.contains(key)) {
            sec.window.request_redraw();
        }
    }

    /// The language changed: the deck's words are made again in it.
    pub(crate) fn second_language_changed(&mut self) {
        if let Some(sec) = self.second.as_mut() {
            sec.shown = None;
            sec.wanted_since = Instant::now().checked_sub(Duration::from_millis(second_screen::FOLLOW_MS)).unwrap_or_else(Instant::now);
            sec.window.request_redraw();
        }
    }

    /// Something the strip shows came from a thread (what a case knows, a real label, a cover): painted again.
    pub(crate) fn second_redraw(&self) {
        if let Some(sec) = self.second.as_ref().filter(|s| s.power == Power::Lit) {
            sec.window.request_redraw();
        }
    }

    /// What the screen below shows: the deck in its `scene`, or the line for a row that is no game.
    fn paint_second(&mut self, c: &mut Canvas, deck: &mut Option<Deck>, scene: Scene) {
        // A rescan or a card taken out can renumber the shelf while something keeps the deck on screen: made again.
        if deck.as_ref().is_some_and(|d| d.item.is_some_and(|i| d.path.is_some() && self.card_game(i).map(|g| g.2) != d.path)) {
            *deck = None;
            if let Some(sec) = self.second.as_mut() { sec.shown = None; }
        }
        let deck = deck.get_or_insert_with(|| self.make_deck(None));
        let pill = self.paint_deck(c, deck, scene);
        if let Some(sec) = self.second.as_mut() { sec.pill = pill; }
    }

    /// `--snapshot second:game:<system>:<name>`, `second:start:<system>:<name>:<ms>`, `second:pause:<system>:<name>`,
    /// `second:eject:<system>:<name>:<ms>`, `second:system:<system>` or `second:none`: the screen below as it shows that
    /// game, its start that long after A, the game in its console under the pause menu, its eject that long after the
    /// game ended, a system, or a row that is no game.
    pub(crate) fn second_snapshot(&mut self, rest: &str, c: &mut Canvas) {
        let parts: Vec<&str> = rest.split(':').collect();
        let system = |app: &App| parts.get(1).and_then(|n| app.systems.iter().position(|s| s.name == *n));
        let item = match parts.first().copied() {
            Some("game" | "start" | "pause" | "eject") => system(self).and_then(|s| {
                let name = parts.get(2)?.to_lowercase();
                let g = self.systems[s].games.iter().position(|g| g.name.to_lowercase().contains(&name))?;
                Some(Item::Game(s, g))
            }),
            Some("system") => system(self).map(Item::System),
            _ => None,
        };
        let ms: u64 = parts.get(3).and_then(|m| m.parse().ok()).unwrap_or(0);
        let cozy = pocket_ui::cabinet::starts_cozy(self.cozy(), pocket_ui::motion::level());
        let scene = match parts.first().copied() {
            Some("start") => Scene::Start(Duration::from_millis(ms), cozy),
            Some("eject") => Scene::Eject(Duration::from_millis(ms), cozy),
            Some("pause") => Scene::Paused(true),
            _ => Scene::Rest,
        };
        let mut deck = Some(self.make_deck(item));
        // Twice, as a running window does (`AGAIN_MS`): the first frame asks for the pictures, the second has them.
        for _ in 0..2 {
            self.paint_in_appearance(c, &mut |app, c| app.paint_second(c, &mut deck, scene));
        }
    }
}
