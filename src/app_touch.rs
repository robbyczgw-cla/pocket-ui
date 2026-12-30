//! Part of the pocket-ui binary: what the touch screen does on the shelf, the game lists, Settings and the
//! game switcher. The logic (mapping, taps and swipes, what a tap on a row means) is `pocket_ui::touch`;
//! this only decides when it applies and turns it into the button presses the menus already understand,
//! so touch can't do anything a button can't.
//!
//! A game owns the screen while it runs: pocket-core reads the touch screen itself then (the Nintendo DS's
//! stylus), and nothing here acts. Touching still counts as activity for the idle timer, and never wakes
//! the screen.

use std::time::Instant;

use pocket_ui::keyboard::Keyboard;
use pocket_ui::pad::{Button, PadEvent};
use pocket_ui::touch::{self, Gesture, TapAction, TouchEvent};
use winit::application::ApplicationHandler;
use winit::event_loop::ActiveEventLoop;

use super::app_where::Place;
use super::{App, SettingsPage, UserEvent, CONFIRM};

impl App {
    /// Why the menus on screen are not ours to touch, if they are not: a game, a launch fading out, the pause menu or
    /// quick settings over them, or the last frame left nothing to touch.
    fn touch_blocked(&self) -> Option<touch::Ignored> {
        if self.running.is_some() {
            Some(touch::Ignored::Game)
        } else if self.launch_at.is_some() {
            Some(touch::Ignored::Launching)
        } else if self.menu.is_some() {
            Some(touch::Ignored::PauseMenu)
        } else if self.setup.as_ref().is_some_and(|s| !s.takes_touch()) {
            // Linux keeps the first start pad-only outside the pages for games and downloads.
            Some(touch::Ignored::Setup)
        } else if self.sys.is_open() {
            Some(touch::Ignored::SystemPanel)
        } else if self.hits.is_empty() {
            Some(touch::Ignored::NothingToTouch)
        } else {
            None
        }
    }

    /// A touch that did nothing on purpose: one log line for the first of a spell (`touch::IgnoreLog`), so that a report
    /// of "touch didn't work" shows whether the touch screen was read and why the touch was dropped.
    pub(crate) fn touch_ignored(&mut self, why: touch::Ignored) {
        self.touch_rec.reset();
        if let Some(line) = self.ignore_log.ignored(why) {
            println!("{line}");
        }
    }

    /// When the touch being handled happened: now, or the time a journey gave its finger (`UserEvent::TestFinger`).
    fn touch_time(&self) -> Instant {
        self.test_finger_at.unwrap_or_else(Instant::now)
    }

    pub(crate) fn touch_event(&mut self, el: &ActiveEventLoop, ev: TouchEvent) {
        self.box_key.disarm();
        self.curator.clear_key.disarm();
        // The picture is on a TV and the panel is dark: a touch there would tap blindly (`app_display_out`).
        if self.on_tv() {
            return self.touch_ignored(touch::Ignored::TvOutput);
        }
        // Two screens: the touch screen lies on the lower one; a tap there never reaches the shelf, quick settings or a
        // menu above. The console deck takes it (`second_touch`: the card, Continue), as a button would.
        if self.touch_on_lower_screen() {
            match self.second_touch(el, ev) {
                Some(why) => self.touch_ignored(why),
                None => self.ignore_log.accepted(),
            }
            return;
        }
        // Quick settings and the power menu (also over a paused game) have their own map (`Sys::hits`).
        if self.sys.quick_open() || self.sys.power_menu_open() {
            self.ignore_log.accepted();
            self.sys_touch(el, ev);
            return;
        }
        // Activity for the idle timer, also while a game is played by touch; asleep, a touch does nothing.
        if !self.sleep.touched() {
            return self.touch_ignored(touch::Ignored::Asleep);
        }
        // Kids Mode: a tap on the shelf or the pause menu; its pages and a game keep their own (`app_kids`).
        if self.kids_live() {
            return self.kids_touch(ev);
        }
        // The Big look's Continue, Stop or More.
        if self.big_pause() {
            return self.big_pause_touch(ev);
        }
        if let Some(why) = self.touch_blocked() {
            return self.touch_ignored(why);
        }
        self.ignore_log.accepted();
        let (w, h) = self.screen_size();
        let (x, y) = touch::to_px((ev.x, ev.y), w, h);
        // The page in front takes the finger (`app_where`, the page `paint` painted): never one under it.
        let place = self.where_now().place;
        // 3D Box: a finger on the box turns it, as on the lower screen (`app_box_spin::inspect_touch`); one on the
        // hint bar is the bar's. In fullscreen back reading mode, normal vertical touch scrolling takes over.
        if place == Place::Box && self.card.as_ref().is_some_and(|o| o.card.inspect().is_some_and(|i| !i.reading()))
            && self.inspect_touch(ev.phase, (x, y), (w, h), std::time::Instant::now()) {
            return self.request_redraw();
        }
        // A finger on Pocket Media's bar moves it (`app_media::media_touch`).
        if matches!(place, Place::Settings { page: SettingsPage::Media, .. }) && self.media_touch(ev.phase, (x, y)) {
            return self.request_redraw();
        }
        // The game's manual swipes sideways by pages (`ManualView::touch`), every other page by its rows.
        let pitch = if place == Place::GameManual { pocket_ui::manual_view::ManualView::swipe_pitch(w) } else { self.hits.pitch() };
        // The 3D box turns with the finger, pixel by pixel (`touch::box_pitch`), only while the box itself is in front.
        let box_drag = place == Place::Box
            && self.card.as_ref().is_some_and(|o| {
                matches!(o.card.mode, pocket_ui::game_card::Mode::View)
                    && o.card.boxed.as_ref().is_some_and(|bx| bx.album.is_none() && !bx.zoomed())
            });
        let pitch = if box_drag { touch::box_pitch(pitch) } else { pitch };
        let gesture = self.touch_rec.feed(ev.phase, x, y, self.touch_time(), pitch);
        // The game's manual: its hints are buttons; a swipe or a tap on a half of the page turns the page.
        if place == Place::GameManual {
            if ev.phase == touch::Phase::Down {
                self.game_manual_finger_down();
            }
            match gesture {
                Some(Gesture::Tap { x, y }) => match self.hits.tap(x, y) {
                    TapAction::Press(b) => self.tap_button(el, b),
                    _ if (y as i32) < pocket_ui::kit::hint_bar_top(h as i32) => self.game_manual_touch(Gesture::Tap { x, y }, w as i32),
                    _ => {}
                },
                Some(g) => self.game_manual_touch(g, w as i32),
                None => {}
            }
            return;
        }
        // The search: keys, result rows and its list's swipe (`app_search`); its hints go the usual way below.
        if place == Place::Search && self.search_touch(el, gesture) {
            return;
        }
        // The cabinet: a tap pulls out the case under it (and plays the one already out), a swipe moves along
        // the shelf sideways and between the shelves up and down.
        if matches!(place, Place::Shelf(_)) && self.cabinet_in_front() {
            match gesture {
                Some(Gesture::Tap { x, y }) => match self.cabinet_tap(x, y) {
                    Some(true) => return self.tap_button(el, CONFIRM),
                    Some(false) => return self.request_redraw(),
                    None => {}
                },
                Some(Gesture::Scroll { steps, vertical }) => {
                    let button = match (vertical, steps < 0) {
                        (true, true) => Button::Down,
                        (true, false) => Button::Up,
                        (false, true) => Button::Right,
                        (false, false) => Button::Left,
                    };
                    for _ in 0..steps.unsigned_abs().min(60) {
                        self.tap_button(el, button);
                    }
                    return;
                }
                None => {}
            }
        }
        if place == Place::Box {
            if let Some(Gesture::Scroll { steps, vertical: false }) = gesture {
                if let Some(bx) = self.card.as_mut()
                    .filter(|o| matches!(o.card.mode, pocket_ui::game_card::Mode::View))
                    .and_then(|o| o.card.boxed.as_mut())
                    .filter(|bx| bx.album.is_none() && !bx.zoomed())
                {
                    bx.drag(steps as f32 * touch::BOX_PITCH_PX, w as f32);
                    self.request_redraw();
                    return;
                }
            }
        }
        // The card's Curator rows: a tap selects one, a tap on the selected one opens it (`app_curator`).
        if let Some(Gesture::Tap { x, y }) = gesture.filter(|_| matches!(place, Place::Card(_))) {
            match self.curator_card_tap(x, y, w as i32) {
                Some(true) => return self.tap_button(el, CONFIRM),
                Some(false) => return self.request_redraw(),
                None => {}
            }
        }
        // Per-game achievements browser: a tap on a filter pill or trophy card acts immediately.
        if let Some(Gesture::Tap { x, y }) = gesture.filter(|_| place == Place::Trophies) {
            if self.trophies_touch_tap(x, y) {
                return self.request_redraw();
            }
        }
        // An on-screen keyboard: a tap on a key types it.
        if let Some(Gesture::Tap { x, y }) = gesture {
            if self.keyboard_tap(el, &place, x, y) {
                return;
            }
        }
        // The manual: a tap on a link to another page opens it.
        if let Some(Gesture::Tap { x, y }) = gesture.filter(|_| matches!(place, Place::Settings { page: crate::SettingsPage::Manual, .. })) {
            if self.manual.tap_link(x, y) {
                return self.request_redraw();
            }
        }
        // Empty Home screen: tapping either action pill activates that exact button regardless of D-pad focus.
        if let Some(Gesture::Tap { x, y }) = gesture.filter(|_| matches!(place, Place::Shelf(_)) && self.showing_starter_screen()) {
            if let Some(button) = self.starter_home_tap(x, y) {
                return self.tap_button(el, button);
            }
        }
        match gesture {
            Some(Gesture::Tap { x, y }) => match self.setup.as_mut().filter(|_| matches!(place, Place::Setup { .. }))
                .map_or_else(|| self.hits.tap(x, y), |s| s.touch_tap(&self.hits, x, y)) {
                TapAction::Nothing if matches!(place, Place::Setup { .. }) => self.request_redraw(),
                TapAction::Nothing if self.big_live() => self.tap_button(el, super::app_big_shelf::tap_button(x, w)),
                TapAction::Nothing => {}
                TapAction::Activate => self.tap_button(el, CONFIRM),
                TapAction::Press(b) => self.tap_button(el, b),
                // A tab two steps away (History's Year from Week): both steps in this tap.
                TapAction::Presses(b, n) => (0..n).for_each(|_| self.tap_button(el, b)),
                TapAction::Steps(n) => self.steps(el, n),
            },
            // On the Big shelf the case follows the finger sideways.
            Some(Gesture::Scroll { steps, vertical: false }) if self.big_live() => {
                let button = if steps < 0 { Button::Right } else { Button::Left };
                (0..steps.unsigned_abs().min(60)).for_each(|_| self.tap_button(el, button));
            }
            // The list follows the finger: a swipe up shows what is further down, so the selection goes down.
            Some(Gesture::Scroll { steps, .. }) => self.steps(el, self.hits.clamp_steps(-steps)),
            None => {}
        }
    }

    /// The keyboard of the page in front, whose keys `keyboard::register_touch` put into the map.
    fn front_keyboard(&mut self, place: &Place) -> Option<&mut Keyboard> {
        match place {
            Place::Setup { .. } => self.setup.as_mut()?.keyboard(),
            Place::Settings { page: SettingsPage::Achievements, .. } => self.achievements.get_mut().keyboard(),
            Place::Settings { page: SettingsPage::Romm, .. } => self.romm.get_mut().keyboard(),
            Place::Settings { page: SettingsPage::AndroidApps, .. } => self.android_apps_keyboard(),
            _ => self.curator_keyboard(),
        }
    }

    /// A tap on a key of the on-screen keyboard types it: as if the cursor were on it and A pressed (with its sound and
    /// tick). False when no key is there.
    fn keyboard_tap(&mut self, el: &ActiveEventLoop, place: &Place, x: f32, y: f32) -> bool {
        let Some((row, col)) = self.hits.key_at(x, y) else { return false };
        let on_key = self.front_keyboard(place).is_some_and(|kb| kb.point(row, col));
        if on_key {
            self.tap_button(el, CONFIRM);
        }
        on_key
    }

    /// The hint keys under a full-page keyboard, each a button to touch too.
    pub(crate) fn keyboard_hints(&mut self, c: &mut pocket_ui::gfx::Canvas, hints: &[(&str, &str)]) {
        for (area, button) in pocket_ui::setup::hints(c, &mut self.text, hints) {
            self.hits.button(area, button);
        }
    }

    /// The window's pointer moved (winit pixels of the window's inside). Only a drag counts, as a finger would.
    pub(crate) fn mouse_moved(&mut self, el: &ActiveEventLoop, pos: (f64, f64), size: (u32, u32)) {
        self.cursor = Some(pos);
        if self.mouse_down {
            if let Some(ev) = self.mouse_touch(touch::Phase::Move, size) {
                self.touch_event(el, ev);
            }
        }
    }

    /// The pointer's left button: a click is a tap where it is, a drag the swipe it makes — the same rules as a
    /// finger (`touch_event`), so a trackpad can do nothing a touch couldn't.
    pub(crate) fn mouse_button(&mut self, el: &ActiveEventLoop, pressed: bool, size: (u32, u32)) {
        self.box_key.disarm();
        self.curator.clear_key.disarm();
        self.mouse_down = pressed;
        let phase = if pressed { touch::Phase::Down } else { touch::Phase::Up };
        if let Some(ev) = self.mouse_touch(phase, size) {
            // A click on a notice closes it, as a tap does (`close_notice_touch`): with the page's hint keys gone under
            // it, a pointer has no other way past it.
            if self.close_notice_touch(&ev) {
                if let Some(b) = self.notice_tap.take() {
                    self.tap_button(el, b);
                }
                return;
            }
            self.touch_event(el, ev);
        }
    }

    fn mouse_touch(&self, phase: touch::Phase, size: (u32, u32)) -> Option<TouchEvent> {
        let (x, y) = self.cursor?;
        if size.0 == 0 || size.1 == 0 {
            return None;
        }
        Some(TouchEvent { phase, x: (x / size.0 as f64).clamp(0.0, 0.999) as f32, y: (y / size.1 as f64).clamp(0.0, 0.999) as f32 })
    }

    /// The wheel (a circling trackpad, the left pad of the shipped layout): the selection follows it, as far as
    /// this page's rows reach; a game, the pause menu and the other blocked screens keep theirs (`touch_blocked`).
    pub(crate) fn mouse_wheel(&mut self, el: &ActiveEventLoop, lines: f32) {
        self.box_key.disarm();
        self.curator.clear_key.disarm();
        let n = touch::wheel_steps(lines, &mut self.wheel_carry);
        if n == 0 || self.touch_blocked().is_some() || self.sys.quick_open() || self.sys.power_menu_open() {
            return;
        }
        if !self.sleep.touched() {
            return;
        }
        let n = self.hits.clamp_steps(n);
        if n != 0 {
            self.steps(el, n);
        }
    }

    /// A tap or a swipe on the quick settings or the power menu: their rows, the arrows of a row that changes with
    /// Left/Right, their hints. The panel is pocket-ui's window, so a paused game under it never sees the finger.
    fn sys_touch(&mut self, el: &ActiveEventLoop, ev: TouchEvent) {
        if !self.sleep.touched() || self.sys.hits.is_empty() {
            self.touch_rec.reset();
            return;
        }
        let (w, h) = self.screen_size();
        let (x, y) = touch::to_px((ev.x, ev.y), w, h);
        match self.touch_rec.feed(ev.phase, x, y, self.touch_time(), self.sys.hits.pitch()) {
            Some(Gesture::Tap { x, y }) => match self.sys.hits.tap(x, y) {
                TapAction::Nothing => {}
                TapAction::Activate => self.tap_button(el, CONFIRM),
                TapAction::Press(b) => self.tap_button(el, b),
                TapAction::Presses(b, n) => (0..n).for_each(|_| self.tap_button(el, b)),
                TapAction::Steps(n) => self.steps(el, n),
            },
            Some(Gesture::Scroll { steps, .. }) => self.steps(el, self.sys.hits.clamp_steps(-steps)),
            None => {}
        }
    }

    /// A button pressed and let go, as the command FIFO does it: it goes the way a real press goes.
    pub(crate) fn tap_button(&mut self, el: &ActiveEventLoop, button: Button) {
        for pressed in [true, false] {
            self.user_event(el, UserEvent::Pad(PadEvent::Button { source: usize::MAX, button, pressed }));
        }
    }

    /// The selection moves by `n` rows (negative: up).
    fn steps(&mut self, el: &ActiveEventLoop, n: i32) {
        let button = if n < 0 { Button::Up } else { Button::Down };
        for _ in 0..n.unsigned_abs().min(60) {
            self.tap_button(el, button);
        }
    }
}
