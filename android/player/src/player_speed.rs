//! Fast-forward and rewind in Android's player, run as pocket-core runs them (`pocket_ui::play_speed`): the pad's HOME
//! (Android's BUTTON_MODE, 110) and a physical BACK key (KEYCODE_BACK, 4, `device >= 0`) act as Linux's HOME. A tap opens
//! the pause menu when it is let go, HOME/BACK + R2 turns fast-forward on and off, HOME/BACK + L2 held plays backwards
//! (`hotkeys`, the same code as Linux's); while the chord key is down the game gets no buttons.
//!
//! Android 14-16 can also fire `OnBackInvokedCallback` (`system_back`) alongside or instead of a physical `KEYCODE_BACK`
//! `ACTION_UP` (including canceling `ACTION_UP` via Android 16's `KeyGestureController`). All physical Back, cancel,
//! gesture-progress, and system Back events are serialized on the GL thread and resolved here with monotonic timestamps.
use pocket_ui::hotkeys::{home_tap_step, Action, Enabled, Hotkeys};
use pocket_ui::pad::{Button, PadEvent};
use pocket_ui::play_speed::{FastForward, RewindHold, REWIND_BYTES, REWIND_FRAMES};
use pocket_ui::rewind::Rewind;

/// Android's key code of the pad's HOME (KEYCODE_BUTTON_MODE): the Mini V2's HOME and a controller's guide button.
pub const HOME_KEY: i32 = 110;
/// Android's key code of Back (KEYCODE_BACK): the pause key on handhelds without BUTTON_MODE.
pub const BACK_KEY: i32 = 4;
/// Window (ms) in which one trailing `OnBackInvokedCallback` after a handled `KEYCODE_BACK` is suppressed.
pub const BACK_DEDUPE_WINDOW_MS: u64 = 300;

/// Whether `(device, key)` acts as a physical pause/chord key in gameplay: `KEYCODE_BUTTON_MODE` (110), or a physical
/// `KEYCODE_BACK` (4) with `device >= 0` (which delivers `ACTION_DOWN` and `ACTION_UP`). System back / edge-swipe events
/// (`device < 0`, no `ACTION_UP`) are not chord keys and open the pause menu immediately on press.
pub fn is_chord_key(device: i32, key: i32) -> bool {
    key == HOME_KEY || (key == BACK_KEY && device >= 0)
}

/// What an in-game key event does to the pause menu (`player.rs::key` when `!self.paused`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Not a pause/chord key: continue with normal key handling.
    Pass,
    /// Consumed by the pause/chord layer (modifier pressed, released after a shortcut, or stray release).
    Consumed,
    /// Open the pause menu now (tapped physical HOME/BACK released, or system Back / edge-swipe pressed).
    Pause,
}

/// The shortcuts the player has: Linux's fast-forward and rewind.
pub fn enabled() -> Enabled {
    Enabled { fast_forward: true, rewind: true, ..Enabled::none() }
}

/// The button a key code is for the shortcuts (`hotkeys` needs L2/R2; any other key only ends a chord tap).
pub fn button_of(key: i32) -> Option<Button> {
    Some(match key {
        HOME_KEY => Button::Mode,
        102 => Button::L1,
        103 => Button::R1,
        104 => Button::L2,
        105 => Button::R2,
        96 => Button::South,
        97 => Button::East,
        99 => Button::West,
        100 => Button::North,
        19 => Button::Up,
        20 => Button::Down,
        21 => Button::Left,
        22 => Button::Right,
        108 => Button::Start,
        109 => Button::Select,
        _ => return None,
    })
}

pub struct Speed {
    hotkeys: Hotkeys,
    /// `HOME_KEY` (`KEYCODE_BUTTON_MODE`) is currently held down.
    home_down: bool,
    /// Physical `BACK_KEY` (`KEYCODE_BACK`, `device >= 0`) is currently held down.
    back_down: bool,
    /// Pause chord key is down and nothing else was pressed yet: letting go opens the pause menu (`home_tap_step`).
    tap: bool,
    /// Monotonic timestamp (ms, Java `SystemClock.uptimeMillis`) of a handled `KEYCODE_BACK` event (physical or
    /// virtual `device < 0`) whose single trailing `OnBackInvokedCallback` should be suppressed within
    /// `BACK_DEDUPE_WINDOW_MS`.
    suppress_system_back_at: Option<u64>,
    /// Fast-forward is on (HOME/BACK + R2).
    pub ff_on: bool,
    pub hold: RewindHold,
    pub history: Rewind,
    /// The buffer `retro_serialize` writes into each refresh while Rewind is on.
    pub scratch: Vec<u8>,
    /// What the top right corner says now (`play_speed::badge`): the overlay is painted again when it changes.
    pub badge: String,
    /// Samples of one ordinary frame: the silence queued while fast-forwarding or rewinding.
    pub nominal_samples: usize,
}

impl Default for Speed {
    fn default() -> Self {
        Speed {
            hotkeys: Hotkeys::new(enabled()),
            home_down: false,
            back_down: false,
            tap: false,
            suppress_system_back_at: None,
            ff_on: false,
            hold: RewindHold::default(),
            history: Rewind::new(REWIND_BYTES, REWIND_FRAMES),
            scratch: Vec::new(),
            badge: String::new(),
            nominal_samples: 0,
        }
    }
}

impl Speed {
    /// A key event while the game runs (`!paused`), with Android's input device id (`device >= 0` for a physical key,
    /// `< 0` for system back / edge-swipe) and monotonic Java `uptimeMs`.
    pub fn in_game_key(&mut self, device: i32, key: i32, down: bool, now_ms: u64) -> Outcome {
        if is_chord_key(device, key) {
            let is_physical_back = key == BACK_KEY;
            let was_held = self.home_down || self.back_down;
            let slot = if key == HOME_KEY { &mut self.home_down } else { &mut self.back_down };
            let was_this = std::mem::replace(slot, down);
            let now_held = self.home_down || self.back_down;
            if down {
                if is_physical_back {
                    // A fresh in-game physical BACK press supersedes any still-open suppression from an earlier press
                    // (for example, rapid Resume -> Pause double-tap on Android 16).
                    self.suppress_system_back_at = None;
                }
                if was_this {
                    return Outcome::Consumed;
                }
                if was_held {
                    // Pressing the second chord key while the first is already held cancels a tap.
                    self.tap = false;
                    return Outcome::Consumed;
                }
                let _ = self.button(Button::Mode, true);
                return Outcome::Consumed;
            }
            if !was_this {
                // Stray release (for example, BACK released right after closing the pause menu).
                // Extend an already-armed suppression window for a slow release without re-arming one already consumed.
                if is_physical_back && self.suppress_system_back_at.is_some() {
                    self.suppress_system_back_at = Some(now_ms);
                }
                return Outcome::Consumed;
            }
            if is_physical_back {
                // Clean ACTION_UP of a tracked physical BACK press: arm 1-shot suppression for a trailing callback.
                self.suppress_system_back_at = Some(now_ms);
            }
            if now_held {
                return Outcome::Consumed;
            }
            return if self.button(Button::Mode, false) { Outcome::Pause } else { Outcome::Consumed };
        }
        if key == BACK_KEY {
            if down {
                // Virtual `KEYCODE_BACK` (`device < 0`, e.g. Android 3-button navbar or ADB keyevent) pauses
                // immediately and arms 1-shot suppression for a trailing Android 16 `OnBackInvokedCallback`.
                self.release_all();
                self.suppress_system_back_at = Some(now_ms);
                return Outcome::Pause;
            }
            if self.suppress_system_back_at.is_some() {
                self.suppress_system_back_at = Some(now_ms);
            }
            return Outcome::Consumed;
        }
        let Some(button) = button_of(key) else {
            if down {
                self.tap = false;
            }
            return Outcome::Pass;
        };
        let _ = self.button(button, down);
        Outcome::Pass
    }

    /// Records a key event handled outside gameplay (pause menu, save fill, reminder).
    /// Any `KEYCODE_BACK` (physical `device >= 0` or virtual `device < 0`, such as Android's 3-button navbar or ADB)
    /// arms 1-shot suppression on `down == true` for a trailing `OnBackInvokedCallback`, and extends an already-armed
    /// window on `down == false` (for slow releases) without re-arming one already consumed.
    pub fn note_handled_key(&mut self, device: i32, key: i32, down: bool, now_ms: u64) {
        let _ = device;
        if key == BACK_KEY && (down || self.suppress_system_back_at.is_some()) {
            self.suppress_system_back_at = Some(now_ms);
        }
    }

    /// `KEYCODE_BACK` arrived with `ACTION_UP && isCanceled()` (Android 16 `KeyGestureController` or system interrupt).
    pub fn back_canceled(&mut self, now_ms: u64) {
        if self.back_down {
            let was_chord = !self.tap;
            self.release_all();
            // After a chord (BACK + R2 / BACK + L2), suppress the trailing OnBackInvokedCallback so no pause menu opens.
            // After a pure tap, leave suppression cleared so a following OnBackInvokedCallback opens the pause menu,
            // while a genuine cancellation with no callback (e.g. notification shade) leaves no key stuck.
            self.suppress_system_back_at = was_chord.then_some(now_ms);
        } else if self.suppress_system_back_at.is_some() {
            // Canceled release of a physical BACK pressed in the pause menu: keep covering a trailing callback.
            self.suppress_system_back_at = Some(now_ms);
        }
    }

    /// Clears pending physical-key duplicate suppression once a touch edge-swipe progresses (`onBackProgressed`, API 34+).
    pub fn back_gesture_progress(&mut self) {
        self.suppress_system_back_at = None;
    }

    /// `OnBackInvokedCallback` (or `onBackPressed` on API < 33) at monotonic `now_ms`.
    /// Returns `Outcome::Pause` when the back action should fire (pause in gameplay, or step back / resume in menu),
    /// or `Outcome::Consumed` when suppressed as a duplicate or as the release of a chord.
    pub fn system_back(&mut self, now_ms: u64) -> Outcome {
        if self.back_down {
            // Android 16 can invoke OnBackInvokedCallback without delivering ACTION_UP first (or before a late UP).
            let was_tap = self.tap && !self.home_down;
            self.release_all();
            self.suppress_system_back_at = None;
            return if was_tap { Outcome::Pause } else { Outcome::Consumed };
        }
        if let Some(at) = self.suppress_system_back_at {
            if now_ms >= at && now_ms - at < BACK_DEDUPE_WINDOW_MS {
                self.suppress_system_back_at = None;
                return Outcome::Consumed;
            }
            if now_ms >= at {
                self.suppress_system_back_at = None;
            }
        }
        Outcome::Pause
    }

    /// L2/R2 reported as axes (`pad::android::Trigger`), as they change.
    pub fn trigger(&mut self, right: bool, down: bool) {
        self.button(if right { Button::R2 } else { Button::L2 }, down);
    }

    fn button(&mut self, button: Button, down: bool) -> bool {
        let (tap, open) = home_tap_step(self.tap, button, down);
        self.tap = tap;
        self.hotkeys.feed(&PadEvent::Button { source: 0, button, pressed: down });
        for action in self.hotkeys.take() {
            if action == Action::ToggleFastForward {
                self.ff_on = !self.ff_on;
            }
        }
        open
    }

    /// The chord key was used with a key the player takes elsewhere (HOME + Vol, the brightness): letting it go opens no menu.
    pub fn combo_used(&mut self) {
        self.tap = false;
    }

    /// HOME or physical BACK is down: the game's buttons are held back.
    pub fn home_held(&self) -> bool {
        self.hotkeys.home_held()
    }

    /// HOME/BACK + L2 is held.
    pub fn rewind_held(&self) -> bool {
        self.hotkeys.rewind_held()
    }

    /// The pause menu opened, focus was lost, or the game went to the background: what was held is let go.
    /// Deliberately preserves `suppress_system_back_at` so a pause/resume transition still suppresses its trailing callback.
    pub fn release_all(&mut self) {
        self.home_down = false;
        self.back_down = false;
        for b in [Button::Mode, Button::L2, Button::R2] {
            self.hotkeys.feed(&PadEvent::Button { source: 0, button: b, pressed: false });
        }
        self.hotkeys.take();
        self.tap = false;
    }

    /// Rewind was switched off, or a state was loaded: the history is no longer the game's past.
    pub fn forget(&mut self) {
        self.history.clear();
    }

    /// Fast-forward while it is on, at the chosen speed.
    pub fn fast_forward(&self, speed: FastForward) -> Option<FastForward> {
        self.ff_on.then_some(speed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_tap_opens_on_release_and_a_shortcut_does_not() {
        let mut s = Speed::default();
        assert_eq!(s.in_game_key(5, HOME_KEY, true, 100), Outcome::Consumed);
        assert!(s.home_held());
        assert_eq!(s.in_game_key(5, HOME_KEY, false, 140), Outcome::Pause, "a tap opens the menu when HOME is let go");
        assert!(!s.home_held());
        assert_eq!(s.in_game_key(5, HOME_KEY, true, 200), Outcome::Consumed);
        assert_eq!(s.in_game_key(5, 105, true, 210), Outcome::Pass);
        assert_eq!(s.in_game_key(5, 105, false, 220), Outcome::Pass);
        assert!(s.ff_on, "HOME + R2 turns fast-forward on");
        assert_eq!(s.in_game_key(5, HOME_KEY, false, 240), Outcome::Consumed, "no menu after a shortcut");
        assert_eq!(s.in_game_key(5, HOME_KEY, true, 300), Outcome::Consumed);
        s.trigger(false, true);
        assert!(s.rewind_held(), "HOME + L2 as an axis rewinds");
        s.trigger(false, false);
        assert!(!s.rewind_held());
        assert_eq!(s.in_game_key(5, HOME_KEY, false, 340), Outcome::Consumed);
        assert_eq!(s.in_game_key(5, 105, true, 400), Outcome::Pass);
        assert!(s.ff_on, "R2 alone is the game's");
    }

    #[test]
    fn physical_back_tap_opens_on_release_and_supports_fast_forward_and_rewind_chords() {
        let mut s = Speed::default();
        // Physical BACK (device >= 0) tap: pauses only on release.
        assert_eq!(s.in_game_key(5, BACK_KEY, true, 1000), Outcome::Consumed, "BACK press holds for chord, does not pause immediately");
        assert!(s.home_held(), "game buttons are suppressed while physical BACK is held");
        assert_eq!(s.in_game_key(5, BACK_KEY, false, 1040), Outcome::Pause, "releasing a clean BACK tap opens the pause menu");
        assert!(!s.home_held());

        // Physical BACK + R2 (digital) toggles fast-forward on and off without opening the pause menu.
        assert_eq!(s.in_game_key(5, BACK_KEY, true, 2000), Outcome::Consumed);
        assert_eq!(s.in_game_key(5, 105, true, 2010), Outcome::Pass);
        assert_eq!(s.in_game_key(5, 105, false, 2020), Outcome::Pass);
        assert!(s.ff_on, "BACK + R2 turns fast-forward on");
        assert_eq!(s.in_game_key(5, BACK_KEY, false, 2040), Outcome::Consumed, "releasing BACK after R2 chord must not open pause menu");

        // Physical BACK + analog R2 toggles fast-forward back off.
        assert_eq!(s.in_game_key(5, BACK_KEY, true, 3000), Outcome::Consumed);
        s.trigger(true, true);
        s.trigger(true, false);
        assert!(!s.ff_on, "BACK + analog R2 turns fast-forward off");
        assert_eq!(s.in_game_key(5, BACK_KEY, false, 3040), Outcome::Consumed);

        // Physical BACK + L2 (digital and analog) rewinds while held, without opening the pause menu.
        assert_eq!(s.in_game_key(5, BACK_KEY, true, 4000), Outcome::Consumed);
        assert_eq!(s.in_game_key(5, 104, true, 4010), Outcome::Pass);
        assert!(s.rewind_held(), "BACK + L2 digital rewinds");
        assert_eq!(s.in_game_key(5, 104, false, 4020), Outcome::Pass);
        assert!(!s.rewind_held());
        s.trigger(false, true);
        assert!(s.rewind_held(), "BACK + L2 axis rewinds");
        assert_eq!(s.in_game_key(5, BACK_KEY, false, 4040), Outcome::Consumed, "releasing BACK ends rewind without pausing");
        assert!(!s.rewind_held());
        s.trigger(false, false);
    }

    #[test]
    fn edge_swipe_back_pauses_immediately_on_press() {
        let mut s = Speed::default();
        assert_eq!(s.system_back(0), Outcome::Pause, "pure edge-swipe pauses even at uptime 0");
        assert_eq!(s.in_game_key(-1, BACK_KEY, true, 50), Outcome::Pause, "system Back / edge-swipe (device < 0) pauses on press");
        assert!(!s.home_held());
        assert_eq!(s.in_game_key(-1, BACK_KEY, false, 60), Outcome::Consumed);
    }

    #[test]
    fn release_all_and_stray_back_release_never_stick_or_reopen_pause() {
        let mut s = Speed::default();
        // Stray BACK release (e.g. released right after closing pause menu on ACTION_DOWN) must not re-open pause.
        assert_eq!(s.in_game_key(5, BACK_KEY, false, 100), Outcome::Consumed);
        assert!(!s.home_held());

        // Focus loss while BACK + L2 are held resets state cleanly; a late release does not pause.
        assert_eq!(s.in_game_key(5, BACK_KEY, true, 200), Outcome::Consumed);
        s.trigger(false, true);
        assert!(s.home_held() && s.rewind_held());
        s.release_all();
        assert!(!s.home_held() && !s.rewind_held());
        assert_eq!(s.in_game_key(5, BACK_KEY, false, 250), Outcome::Consumed);
    }

    #[test]
    fn only_linux_s_speed_shortcuts() {
        let e = enabled();
        assert!(e.fast_forward && e.rewind);
        assert!(!e.save && !e.load && !e.slot && !e.screenshot && !e.over_game && !e.zoom);
    }
}
