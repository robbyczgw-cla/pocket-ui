//! In-game shortcuts of pocket-core: HOME held plus another button of the same controller.
//!
//! While HOME is down the game gets no buttons, so a shortcut never presses anything in the game.
//! A HOME tap with nothing else pressed is not ours: pocket-ui sees the same events and opens the
//! pause menu on release (it treats every other button as "this was a shortcut").
//!
//! The Mini V2's L2/R2 are analog triggers; they count as pressed from half travel. The d-pad
//! arrives as buttons (hat events are turned into Left/Right/Up/Down by `pad`).

use crate::android_hotkeys::{Chord, FfMode, FfTrigger, HotkeyConfig, RwTrigger};
use crate::pad::{Button, Mux, PadEvent};
#[cfg(test)]
use crate::pad::Axis;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Save,
    Load,
    SlotPrev,
    SlotNext,
    ToggleFastForward,
    /// HOME + Y: Over the game goes on to its next level (`over_game`).
    NextOverGame,
    /// HOME + A: a screenshot of the game's picture (`screenshot`).
    Screenshot,
    /// Brick F1/F2: cycle picture Looks (Clean, LCD grid, Pixel Transparency, Old TV).
    SwitchLook,
}

/// Which shortcuts are switched on (Options > Shortcuts).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Enabled {
    pub save: bool,
    pub load: bool,
    pub slot: bool,
    pub fast_forward: bool,
    pub rewind: bool,
    /// HOME + Y, Over the game (`over_game::SHORTCUT_KEY`).
    pub over_game: bool,
    pub screenshot: bool,
    /// HOME + X, Zoom (`hk_zoom`): off unless switched on. pocket-ui acts on it (the pause menu opens on Zoom, `app_zoom`);
    /// it is here so that the settings are one set and Kids Mode's `none` covers it.
    pub zoom: bool,
    /// HOME + START, Quick quit (`hk_quit`): off unless switched on. pocket-ui acts on it (`app_quick_quit`); it is here for the
    /// same reasons as `zoom`, and because RetroArch's own quit on these keys follows it (`ra_hotkeys`).
    pub quick_quit: bool,
}

impl Default for Enabled {
    fn default() -> Self {
        Enabled { save: true, load: true, slot: true, fast_forward: true, rewind: true, over_game: true, screenshot: true, zoom: false, quick_quit: false }
    }
}

impl Enabled {
    /// Kids Mode: nothing but the HOME tap, which is pocket-ui's.
    pub fn none() -> Self {
        Enabled { save: false, load: false, slot: false, fast_forward: false, rewind: false, over_game: false, screenshot: false, zoom: false, quick_quit: false }
    }
}

#[derive(Default)]
pub struct Hotkeys {
    pub enabled: Enabled,
    /// Which buttons fast-forward and rewind (Options > Speed, rumble, fan); [`Enabled`] switches each off.
    pub speed: HotkeyConfig,
    /// The R2 or L2 that completed a SELECT chord, kept from the game until let go.
    latched: u32,
    /// Single buttons of fast-forward and rewind that went down on their own and joined no combination since: a held one
    /// acts from that press only, as on Android.
    alone: u32,
    /// What every controller holds, each on its own: HOME on one and a button on another are no shortcut.
    pads: Mux,
    /// What the Brick's F1 and F2 (`brick_hw`) do (set from the player's choice; none elsewhere).
    #[cfg(feature = "brick")]
    f_action: [Option<Action>; 2],
    #[cfg(feature = "brick")]
    f_rewind: [bool; 2],
    pending: Vec<Action>,
    suppressed: bool,
}

impl Hotkeys {
    pub fn new(enabled: Enabled) -> Self {
        Hotkeys { enabled, ..Default::default() }
    }

    /// Commands gathered while the game is paused, asleep or dark are discarded.
    pub fn suppress(&mut self, on: bool) {
        self.suppressed = on;
        if on { self.pending.clear(); }
    }

    /// Feeds one input event of one device; completed shortcuts are queued for `take`. The devices of one controller
    /// (`Connected`) count together, one never introduced as the handheld's own.
    pub fn feed(&mut self, e: &PadEvent) {
        match *e {
            PadEvent::Button { button, pressed, source } => {
                let before = self.pads.held_with(source);
                self.pads.feed(e.clone());
                // A shortcut fires when its button goes down: not on a repeat, nor from the controller's second device.
                if pressed && before & button.bit() == 0 && !self.suppressed {
                    self.pressed(button, before);
                }
                self.unlatch();
            }
            PadEvent::Connected { .. } | PadEvent::Disconnected { .. } => {
                self.pads.feed(e.clone());
                self.unlatch();
            }
            // pad has already thresholded (with hysteresis) and remapped triggers as buttons.
            // Reading the raw axis here too would fire the old shortcut after a device remap.
            _ => {}
        }
    }

    /// What F1 and F2 do (`brick_hw::FKeys`); an action the Shortcuts page has switched off stays off.
    #[cfg(feature = "brick")]
    pub fn set_f_keys(&mut self, actions: [Option<Action>; 2]) {
        self.f_action = actions;
        self.f_rewind = [false; 2];
    }

    /// Configures F1 and F2 directly from the saved [`crate::brick_hw::FKeys`], including hold-to-rewind.
    #[cfg(feature = "brick")]
    pub fn set_f_keys_from(&mut self, keys: crate::brick_hw::FKeys) {
        self.f_action = [action_of(keys.f1), action_of(keys.f2)];
        self.f_rewind = [keys.f1 == crate::brick_hw::FKey::Rewind, keys.f2 == crate::brick_hw::FKey::Rewind];
    }

    #[cfg(feature = "brick")]
    fn f_key(&mut self, i: usize) {
        let e = self.enabled;
        match self.f_action[i] {
            Some(a @ Action::Save) if e.save => self.pending.push(a),
            Some(a @ Action::Load) if e.load => self.pending.push(a),
            Some(a @ Action::ToggleFastForward) if e.fast_forward => self.pending.push(a),
            Some(a @ Action::Screenshot) if e.screenshot => self.pending.push(a),
            Some(a @ Action::SwitchLook) if e != Enabled::none() => self.pending.push(a),
            _ => {}
        }
    }

    /// After every event: a button let go is free again, and one that is part of a combination no longer acts alone.
    fn unlatch(&mut self) {
        let speed = self.active();
        let chords = [speed.ff_trigger.chord(), speed.rw_trigger.chord()];
        for button in [Button::L2, Button::R2, Button::L3, Button::R3] {
            let held_with = |modifier: Button| self.pads.one_controller_holds(modifier.bit() | button.bit());
            let select_chord = Some(Chord { modifier: Some(Button::Select), key: button });
            if !self.pads.is_pressed(button) {
                self.latched &= !button.bit();
                self.alone &= !button.bit();
            } else if held_with(Button::Mode) || (chords.contains(&select_chord) && held_with(Button::Select)) {
                self.alone &= !button.bit();
            }
        }
    }

    /// The triggers as they act now: a switched-off shortcut has none.
    fn active(&self) -> HotkeyConfig {
        let mut c = self.speed;
        if !self.enabled.fast_forward {
            c.ff_trigger = FfTrigger::Off;
        }
        if !self.enabled.rewind {
            c.rw_trigger = RwTrigger::Off;
        }
        c
    }

    /// `button` went down on a controller, which held `before` already.
    fn pressed(&mut self, button: Button, before: u32) {
        #[cfg(feature = "brick")]
        if matches!(button, Button::F1 | Button::F2) {
            return self.f_key((button == Button::F2) as usize);
        }
        let (home, select) = (before & Button::Mode.bit() != 0, before & Button::Select.bit() != 0);
        let speed = self.active();
        let (ff, rw) = speed.chords(select);
        let completes = |c: Option<Chord>| c.is_some_and(|c| c.completed_by(button, home, select));
        if [ff, rw].into_iter().any(|c| completes(c) && c.is_some_and(|c| c.modifier == Some(Button::Select))) {
            self.latched |= button.bit();
        }
        for chord in [ff, rw] {
            if completes(chord) && chord.is_some_and(|c| c.modifier.is_none()) {
                self.alone |= button.bit();
            }
        }
        if completes(ff) && speed.ff_mode == FfMode::Toggle {
            self.pending.push(Action::ToggleFastForward);
        }
        if !home {
            return;
        }
        let e = self.enabled;
        let action = match button {
            Button::R1 if e.save => Action::Save,
            Button::L1 if e.load => Action::Load,
            Button::Left if e.slot => Action::SlotPrev,
            Button::Right if e.slot => Action::SlotNext,
            Button::West if e.over_game => Action::NextOverGame,
            Button::East if e.screenshot => Action::Screenshot,
            _ => return,
        };
        self.pending.push(action);
    }

    /// HOME is down on any controller: the game's buttons are held back.
    pub fn home_held(&self) -> bool {
        self.pads.is_pressed(Button::Mode)
    }

    /// The RetroPad bits the game never gets: a single button chosen for fast-forward or rewind, and the R2 or L2 of a
    /// SELECT chord. The player's choice wins over a game that uses the button too.
    pub fn reserved(&self) -> u16 {
        let speed = self.active();
        let single = [speed.ff_trigger.single_button(), speed.effective_rw_trigger().single_button()];
        crate::controls::retropad(single.into_iter().flatten().fold(self.latched, |bits, b| bits | b.bit()))
    }

    /// The trigger's buttons are down on one controller; a single button also went down on its own (`alone`).
    fn down(&self, chord: Option<Chord>) -> bool {
        chord.is_some_and(|c| match c.modifier {
            Some(m) => self.pads.one_controller_holds(m.bit() | c.key.bit()),
            None => self.alone & c.key.bit() != 0,
        })
    }

    /// Fast-forward in Hold mode: its button or chord is held.
    pub fn ff_held(&self) -> bool {
        !self.suppressed && self.speed.ff_mode == FfMode::Hold && self.down(self.active().ff_trigger.chord())
    }

    /// The rewind button or chord (HOME + L2 unless chosen otherwise, or a Brick F-key bound to Rewind) is held and the
    /// shortcut is on.
    pub fn rewind_held(&self) -> bool {
        if self.suppressed || !self.enabled.rewind {
            return false;
        }
        #[cfg(feature = "brick")]
        if (self.f_rewind[0] && self.pads.is_pressed(Button::F1)) || (self.f_rewind[1] && self.pads.is_pressed(Button::F2)) {
            return true;
        }
        self.down(self.active().effective_rw_trigger().chord())
    }

    /// The shortcuts completed since the last call.
    pub fn take(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.pending)
    }
}

/// What a button event does to "HOME is down and nothing else has been pressed yet" (a tap), in pocket-ui while a game
/// runs: returns the new state and whether the pause menu opens now. HOME going down starts a tap, HOME coming up
/// ends it (the menu opens if it was still a tap), and any other button going down while HOME is held makes it a
/// shortcut instead (HOME + A is the screenshot, HOME + R1 saves ...): no menu on release.
pub fn home_tap_step(tap: bool, button: Button, pressed: bool) -> (bool, bool) {
    match (button, pressed) {
        (Button::Mode, true) => (true, false),
        (Button::Mode, false) => (false, tap),
        (_, true) => (false, false),
        _ => (tap, false),
    }
}

/// The action of pocket-core a Brick F key choice stands for; shelf/UI actions and `Rewind` (hold) return `None`.
#[cfg(feature = "brick")]
pub fn action_of(k: crate::brick_hw::FKey) -> Option<Action> {
    use crate::brick_hw::FKey;
    match k {
        FKey::Save => Some(Action::Save),
        FKey::Load => Some(Action::Load),
        FKey::FastForward => Some(Action::ToggleFastForward),
        FKey::SwitchLook => Some(Action::SwitchLook),
        FKey::Screenshot => Some(Action::Screenshot),
        FKey::Rewind
        | FKey::Leds
        | FKey::NightLight
        | FKey::Recent
        | FKey::Pause
        | FKey::Favorites
        | FKey::Search
        | FKey::QuickSettings
        | FKey::Brightness
        | FKey::Settings
        | FKey::Nothing => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(h: &mut Hotkeys, b: Button, pressed: bool) {
        h.feed(&PadEvent::Button { source: 0, button: b, pressed });
    }

    fn tap(h: &mut Hotkeys, b: Button) {
        press(h, b, true);
        press(h, b, false);
    }

    #[test]
    fn save_safety_shortcuts_during_menu_sleep_and_dark_never_replay() {
        for blocked in ["menu", "sleep", "dark"] {
            let mut h = Hotkeys::new(Enabled::default());
            press(&mut h, Button::Mode, true);
            tap(&mut h, Button::R1); // queued just before the pause was taken
            h.suppress(true);
            tap(&mut h, Button::L1);
            tap(&mut h, Button::R2);
            h.suppress(false);
            assert!(h.take().is_empty(), "{blocked}: no deferred save, load or speed action");
            tap(&mut h, Button::R1);
            assert_eq!(h.take(), vec![Action::Save], "a fresh gameplay press still works");
        }
    }

    #[test]
    fn home_plus_button_fires_once_per_press() {
        let mut h = Hotkeys::default();
        press(&mut h, Button::Mode, true);
        tap(&mut h, Button::R1);
        tap(&mut h, Button::L1);
        tap(&mut h, Button::Left);
        tap(&mut h, Button::Right);
        tap(&mut h, Button::R2);
        tap(&mut h, Button::West);
        tap(&mut h, Button::East);
        assert_eq!(h.take(), [Action::Save, Action::Load, Action::SlotPrev, Action::SlotNext, Action::ToggleFastForward, Action::NextOverGame, Action::Screenshot]);
        assert!(h.take().is_empty());
    }

    #[test]
    fn a_button_alone_or_pressed_before_home_does_nothing() {
        let mut h = Hotkeys::default();
        tap(&mut h, Button::R1);
        press(&mut h, Button::L1, true); // already down when HOME arrives
        press(&mut h, Button::Mode, true);
        press(&mut h, Button::L1, false);
        assert!(h.take().is_empty());
        press(&mut h, Button::Mode, false);
        tap(&mut h, Button::R1);
        assert!(h.take().is_empty(), "HOME released");
    }

    /// The handheld's pad (1) and its keys (3), and another player's controller (2).
    fn two_controllers() -> Hotkeys {
        use crate::pad::Controller;
        let mut h = Hotkeys::default();
        let other = Controller { key: "bt:a".into(), name: "Pro Controller".into(), gamepad: true, node: String::new() };
        for (source, controller) in [(1, Controller::builtin()), (2, other), (3, Controller::builtin())] {
            h.feed(&PadEvent::Connected { source, controller });
        }
        h
    }

    const EVERY: [(Button, Action); 7] = [
        (Button::R1, Action::Save),
        (Button::L1, Action::Load),
        (Button::Left, Action::SlotPrev),
        (Button::Right, Action::SlotNext),
        (Button::R2, Action::ToggleFastForward),
        (Button::West, Action::NextOverGame),
        (Button::East, Action::Screenshot),
    ];

    /// HOME on one controller and the button on another are two players' own buttons, whichever has HOME: no shortcut and no
    /// rewind. The game still gets no buttons while HOME is down anywhere.
    #[test]
    fn home_and_the_button_on_two_controllers_are_no_shortcut() {
        for (home, other) in [(1, 2), (2, 1), (2, 3)] {
            let mut h = two_controllers();
            h.feed(&PadEvent::Button { source: home, button: Button::Mode, pressed: true });
            for (button, _) in EVERY.into_iter().chain([(Button::L2, Action::Save)]) {
                h.feed(&PadEvent::Button { source: other, button, pressed: true });
                assert!(!h.rewind_held(), "HOME on {home}, {button:?} on {other}");
                assert!(h.take().is_empty(), "HOME on {home}, {button:?} on {other}");
            }
            assert!(h.home_held());
            // The other player still holds them all: HOME's own controller gets its shortcuts, once each.
            for (button, action) in EVERY {
                h.feed(&PadEvent::Button { source: home, button, pressed: true });
                assert_eq!(h.take(), [action], "{button:?} on {home}");
            }
            h.feed(&PadEvent::Button { source: home, button: Button::L2, pressed: true });
            assert!(h.rewind_held());
        }
    }

    /// One controller read as two devices (the handheld's pad and its keys): HOME on one and the button on the other work.
    #[test]
    fn home_and_the_button_on_two_devices_of_one_controller_are_a_shortcut() {
        for (home, other) in [(1, 3), (3, 1)] {
            let mut h = two_controllers();
            h.feed(&PadEvent::Button { source: home, button: Button::Mode, pressed: true });
            for (button, action) in EVERY {
                h.feed(&PadEvent::Button { source: other, button, pressed: true });
                assert_eq!(h.take(), [action], "HOME on {home}, {button:?} on {other}");
                // The same button on the first device too: still that one press.
                h.feed(&PadEvent::Button { source: home, button, pressed: true });
                assert!(h.take().is_empty(), "{button:?} on {home} as well");
            }
            h.feed(&PadEvent::Button { source: other, button: Button::L2, pressed: true });
            assert!(h.rewind_held());
        }
    }

    /// A controller that goes away lets go of its HOME, and only of its own.
    #[test]
    fn a_controller_that_leaves_lets_go_of_its_home() {
        let mut h = two_controllers();
        h.feed(&PadEvent::Button { source: 2, button: Button::Mode, pressed: true });
        h.feed(&PadEvent::Button { source: 1, button: Button::Mode, pressed: true });
        h.feed(&PadEvent::Disconnected { source: 2 });
        assert!(h.home_held(), "the handheld's HOME is still down");
        h.feed(&PadEvent::Button { source: 1, button: Button::Mode, pressed: false });
        assert!(!h.home_held());
        h.feed(&PadEvent::Button { source: 1, button: Button::East, pressed: true });
        assert!(h.take().is_empty());
    }

    #[test]
    fn home_blocks_the_game_only_while_held() {
        let mut h = Hotkeys::default();
        assert!(!h.home_held());
        press(&mut h, Button::Mode, true);
        assert!(h.home_held());
        press(&mut h, Button::Mode, false);
        assert!(!h.home_held());
    }

    #[test]
    fn analog_reports_do_not_bypass_a_controllers_remapped_trigger() {
        let mut h = Hotkeys::default();
        press(&mut h, Button::Mode, true);
        for v in [0.2, 0.6, 0.8, 0.45, 0.56] {
            h.feed(&PadEvent::Axis { source: 0, axis: Axis::R2, value: v });
        }
        assert!(h.take().is_empty());
        press(&mut h, Button::R2, true);
        press(&mut h, Button::R2, true);
        assert_eq!(h.take(), [Action::ToggleFastForward]);
    }

    /// A button chosen instead of HOME + R2 / HOME + L2: it does the job alone, HOME's chord no longer does, and the
    /// game doesn't get the button.
    #[test]
    fn a_chosen_button_replaces_the_home_chord_and_is_kept_from_the_game() {
        let mut h = Hotkeys::new(Enabled::default());
        assert_eq!(h.reserved(), 0, "the standard takes nothing from the game");
        h.speed = HotkeyConfig { ff_trigger: FfTrigger::R2, ff_mode: FfMode::Toggle, rw_trigger: RwTrigger::L3 };
        tap(&mut h, Button::R2);
        assert_eq!(h.take(), [Action::ToggleFastForward]);
        press(&mut h, Button::Mode, true);
        tap(&mut h, Button::R2);
        press(&mut h, Button::Mode, false);
        assert_eq!(h.take(), [], "HOME + R2 is nothing now");
        press(&mut h, Button::L3, true);
        assert!(h.rewind_held());
        press(&mut h, Button::L3, false);
        assert!(!h.rewind_held());
        assert_eq!(h.reserved(), crate::controls::retropad(Button::R2.bit() | Button::L3.bit()));

        h.speed.ff_mode = FfMode::Hold;
        press(&mut h, Button::R2, true);
        assert!(h.ff_held());
        assert_eq!(h.take(), [], "held, not toggled");
        h.suppress(true);
        assert!(!h.ff_held(), "not behind the pause menu");
        h.suppress(false);
        press(&mut h, Button::R2, false);
        assert!(!h.ff_held());

        h.enabled = Enabled::none();
        assert_eq!(h.reserved(), 0, "Kids Mode: the game keeps every button");
    }

    /// L2 alone for fast-forward and SELECT + L2 for rewind: the chord rewinds and leaves fast-forward alone.
    #[test]
    fn a_select_chord_wins_over_the_single_button_inside_it() {
        let mut h = Hotkeys::new(Enabled::default());
        h.speed = HotkeyConfig { ff_trigger: FfTrigger::L2, ff_mode: FfMode::Toggle, rw_trigger: RwTrigger::SelectL2 };
        tap(&mut h, Button::L2);
        assert_eq!(h.take(), [Action::ToggleFastForward], "L2 alone");
        press(&mut h, Button::Select, true);
        press(&mut h, Button::L2, true);
        assert!(h.rewind_held());
        assert_eq!(h.take(), [], "SELECT + L2 is rewind's alone");
        press(&mut h, Button::L2, false);
        h.speed.ff_mode = FfMode::Hold;
        press(&mut h, Button::L2, true);
        assert!(h.rewind_held() && !h.ff_held());
        press(&mut h, Button::L2, false);
        press(&mut h, Button::Select, false);
        press(&mut h, Button::L2, true);
        assert!(h.ff_held() && !h.rewind_held());
    }

    /// L2 as fast-forward's own button and in rewind's combination: still held after the combination it does nothing on its
    /// own, whichever of the two went down or up first; a new press does.
    #[test]
    fn a_key_from_a_combination_acts_alone_only_after_a_new_press() {
        for (rewind, modifier) in [(RwTrigger::SelectL2, Button::Select), (RwTrigger::MenuL2, Button::Mode)] {
            for (down, up) in [([modifier, Button::L2], [modifier, Button::L2]), ([modifier, Button::L2], [Button::L2, modifier]),
                ([Button::L2, modifier], [modifier, Button::L2]), ([Button::L2, modifier], [Button::L2, modifier])] {
                let case = format!("{rewind:?}, down {down:?}, up {up:?}");
                let mut h = Hotkeys::new(Enabled::default());
                h.speed = HotkeyConfig { ff_trigger: FfTrigger::L2, ff_mode: FfMode::Hold, rw_trigger: rewind };
                for b in down {
                    press(&mut h, b, true);
                }
                assert!(h.rewind_held() && !h.ff_held(), "{case}: the combination");
                press(&mut h, up[0], false);
                assert!(!h.ff_held(), "{case}: no fast-forward without a new press");
                press(&mut h, up[1], false);
                press(&mut h, Button::L2, true);
                assert!(h.ff_held() && !h.rewind_held(), "{case}: a new press");
                press(&mut h, Button::L2, false);
                assert!(!h.ff_held(), "{case}");
            }
        }
    }

    /// SELECT + R2 and SELECT + L2: the second button stays out of the game until it is let go, also after SELECT.
    #[test]
    fn a_select_chord_keeps_its_trigger_from_the_game_until_let_go() {
        let mut h = Hotkeys::new(Enabled::default());
        h.speed = HotkeyConfig { ff_trigger: FfTrigger::SelectR2, ff_mode: FfMode::Hold, rw_trigger: RwTrigger::SelectL2 };
        tap(&mut h, Button::R2);
        assert_eq!(h.reserved(), 0, "R2 alone is the game's");
        for (button, fires) in [(Button::R2, Hotkeys::ff_held as fn(&Hotkeys) -> bool), (Button::L2, Hotkeys::rewind_held)] {
            press(&mut h, Button::Select, true);
            press(&mut h, button, true);
            assert!(fires(&h));
            press(&mut h, Button::Select, false);
            assert!(!fires(&h), "letting SELECT go ends it");
            assert_eq!(h.reserved(), crate::controls::retropad(button.bit()));
            press(&mut h, button, false);
            assert_eq!(h.reserved(), 0);
        }
    }

    #[test]
    fn rewind_is_held_not_toggled() {
        let mut h = Hotkeys::default();
        press(&mut h, Button::Mode, true);
        assert!(!h.rewind_held());
        press(&mut h, Button::L2, true);
        assert!(h.rewind_held());
        press(&mut h, Button::L2, false);
        assert!(!h.rewind_held());
        // The button form of L2 (a virtual pad) works too, and letting go of HOME stops it.
        press(&mut h, Button::L2, true);
        assert!(h.rewind_held());
        press(&mut h, Button::Mode, false);
        assert!(!h.rewind_held());
        assert!(h.take().is_empty());
    }

    #[test]
    fn switched_off_shortcuts_stay_quiet() {
        let mut h = Hotkeys::new(Enabled { save: false, rewind: false, ..Default::default() });
        press(&mut h, Button::Mode, true);
        tap(&mut h, Button::R1);
        tap(&mut h, Button::L1);
        press(&mut h, Button::L2, true);
        assert_eq!(h.take(), [Action::Load]);
        assert!(!h.rewind_held());
        h.enabled.rewind = true;
        assert!(h.rewind_held());
    }

    #[test]
    fn other_buttons_are_ignored() {
        let mut h = Hotkeys::default();
        press(&mut h, Button::Mode, true);
        tap(&mut h, Button::South);
        tap(&mut h, Button::Start);
        tap(&mut h, Button::Up);
        assert!(h.take().is_empty());
    }

    #[test]
    fn home_plus_a_is_the_screenshot_and_only_with_home_held_first() {
        let mut h = Hotkeys::default();
        tap(&mut h, Button::East);
        assert!(h.take().is_empty(), "A alone is the game's");
        press(&mut h, Button::East, true); // A already down when HOME arrives
        press(&mut h, Button::Mode, true);
        press(&mut h, Button::East, false);
        assert!(h.take().is_empty());
        tap(&mut h, Button::East);
        assert_eq!(h.take(), [Action::Screenshot]);
        assert!(h.home_held(), "the game gets no A while HOME is down");
        // Held down, it fires once, not on every report.
        press(&mut h, Button::East, true);
        press(&mut h, Button::East, true);
        press(&mut h, Button::East, true);
        assert_eq!(h.take(), [Action::Screenshot]);
    }

    #[test]
    fn the_screenshot_can_be_switched_off_like_the_other_shortcuts() {
        let mut h = Hotkeys::new(Enabled { screenshot: false, ..Enabled::default() });
        press(&mut h, Button::Mode, true);
        tap(&mut h, Button::East);
        assert!(h.take().is_empty());
        tap(&mut h, Button::R1);
        assert_eq!(h.take(), [Action::Save], "the others still work");
    }

    /// Plays events through `home_tap_step` the way pocket-ui's `in_game_input` does; returns how often the pause menu opened.
    fn menus_opened(events: &[(Button, bool)]) -> usize {
        let mut tap = false;
        let mut opened = 0;
        for &(b, pressed) in events {
            let (t, open) = home_tap_step(tap, b, pressed);
            tap = t;
            opened += open as usize;
        }
        opened
    }

    #[test]
    fn a_home_tap_opens_the_pause_menu_but_home_plus_a_does_not() {
        use Button::{East, Mode};
        assert_eq!(menus_opened(&[(Mode, true), (Mode, false)]), 1, "a tap");
        // The screenshot: HOME down, A down and up, HOME up.
        assert_eq!(menus_opened(&[(Mode, true), (East, true), (East, false), (Mode, false)]), 0);
        // HOME released first, A still down.
        assert_eq!(menus_opened(&[(Mode, true), (East, true), (Mode, false), (East, false)]), 0);
        // Two screenshots in one HOME hold.
        assert_eq!(menus_opened(&[(Mode, true), (East, true), (East, false), (East, true), (East, false), (Mode, false)]), 0);
        // The next tap works again.
        assert_eq!(menus_opened(&[(Mode, true), (East, true), (East, false), (Mode, false), (Mode, true), (Mode, false)]), 1);
        // A alone never opens it.
        assert_eq!(menus_opened(&[(East, true), (East, false)]), 0);
    }

    #[test]
    #[cfg(feature = "brick")]
    fn brick_fkeys_after_pause_sleep_and_dark_require_a_fresh_press() {
        for blocked in ["pause", "sleep", "dark"] {
            let mut h = Hotkeys::new(Enabled::default());
            h.set_f_keys([Some(Action::Save), Some(Action::Load)]);
            tap(&mut h, Button::F1);
            h.suppress(true);
            press(&mut h, Button::F1, true);
            press(&mut h, Button::F2, true);
            h.suppress(false);
            assert!(h.take().is_empty(), "{blocked}: no queued or suspended save/load replays");
            press(&mut h, Button::F1, true);
            press(&mut h, Button::F2, true);
            assert!(h.take().is_empty(), "{blocked}: held keys do not act on resume");
            press(&mut h, Button::F1, false);
            press(&mut h, Button::F2, false);
            tap(&mut h, Button::F1);
            tap(&mut h, Button::F2);
            assert_eq!(h.take(), [Action::Save, Action::Load], "{blocked}: new gameplay presses still work");
        }
    }

    #[test]
    #[cfg(feature = "brick")]
    fn the_brick_f_keys_do_what_they_were_given_without_home_and_on_the_press_only() {
        let mut h = Hotkeys::new(Enabled::default());
        let press = |h: &mut Hotkeys, b: Button, down: bool| h.feed(&PadEvent::Button { source: 0, button: b, pressed: down });
        press(&mut h, Button::F1, true);
        assert!(h.take().is_empty(), "nothing is set yet: a plain Brick does nothing");
        h.set_f_keys([Some(Action::Save), Some(Action::Load)]);
        press(&mut h, Button::F1, false);
        press(&mut h, Button::F1, true);
        press(&mut h, Button::F1, true);
        press(&mut h, Button::F2, true);
        assert_eq!(h.take(), [Action::Save, Action::Load], "one action per press, no HOME needed");
        // Held: no repeat.
        press(&mut h, Button::F2, true);
        assert!(h.take().is_empty());
        // The Shortcuts page (and Kids Mode) still switch them off.
        let mut kids = Hotkeys::new(Enabled::none());
        kids.set_f_keys([Some(Action::Save), Some(Action::Screenshot)]);
        press(&mut kids, Button::F1, true);
        press(&mut kids, Button::F2, true);
        assert!(kids.take().is_empty());
        // F keys do not disturb HOME shortcuts.
        let mut both = Hotkeys::new(Enabled::default());
        both.set_f_keys([Some(Action::Screenshot), None]);
        press(&mut both, Button::Mode, true);
        press(&mut both, Button::R1, true);
        press(&mut both, Button::F1, true);
        assert_eq!(both.take(), [Action::Save, Action::Screenshot]);
    }

    #[test]
    #[cfg(feature = "brick")]
    fn brick_fkeys_support_fast_forward_rewind_hold_and_switch_look() {
        use crate::brick_hw::{FKey, FKeys};
        let mut h = Hotkeys::new(Enabled::default());
        h.set_f_keys_from(FKeys { f1: FKey::FastForward, f2: FKey::Rewind });
        tap(&mut h, Button::F1);
        assert_eq!(h.take(), [Action::ToggleFastForward]);
        assert!(!h.rewind_held());
        press(&mut h, Button::F2, true);
        assert!(h.rewind_held(), "holding F2 bound to Rewind activates rewind without HOME");
        h.suppress(true);
        assert!(!h.rewind_held(), "suppressed pause/sleep/dark disables F-key rewind");
        h.suppress(false);
        assert!(h.rewind_held());
        press(&mut h, Button::F2, false);
        assert!(!h.rewind_held());

        h.set_f_keys_from(FKeys { f1: FKey::SwitchLook, f2: FKey::Nothing });
        tap(&mut h, Button::F1);
        assert_eq!(h.take(), [Action::SwitchLook]);

        // Kids Mode disables all F-key in-game actions including SwitchLook and Rewind.
        let mut kids = Hotkeys::new(Enabled::none());
        kids.set_f_keys_from(FKeys { f1: FKey::SwitchLook, f2: FKey::Rewind });
        tap(&mut kids, Button::F1);
        press(&mut kids, Button::F2, true);
        assert!(kids.take().is_empty() && !kids.rewind_held());
    }
}
