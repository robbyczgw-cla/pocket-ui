//! Fast-forward and rewind in Android's player, run as pocket-core runs them (`pocket_ui::play_speed`): the pad's HOME
//! (Android's BUTTON_MODE, 110) and a physical BACK key (KEYCODE_BACK, 4, `device >= 0`) act as Linux's HOME. A tap opens
//! the pause menu when it is let go; by default HOME/BACK + R2 toggles fast-forward and HOME/BACK + L2 held plays
//! backwards, while players can also configure single-button (`R2`, `L2`, `L3`, `R3`), `Select + R2/L2`, `Off`, and
//! fast-forward `Toggle` vs. `Hold` mode per console or per game (`pocket_ui::android_hotkeys`).
//!
//! Android 14-16 can also fire `OnBackInvokedCallback` (`system_back`) alongside or instead of a physical `KEYCODE_BACK`
//! `ACTION_UP` (including canceling `ACTION_UP` via Android 16's `KeyGestureController`). All physical Back, cancel,
//! gesture-progress, and system Back events are serialized on the GL thread and resolved here with monotonic timestamps.
use pocket_ui::android_hotkeys::{FfMode, FfTrigger, HotkeyConfig, RwTrigger};
use pocket_ui::hotkeys::{home_tap_step, Enabled};
use pocket_ui::pad::Button;
use pocket_ui::play_speed::{FastForward, RewindHold};
use pocket_ui::rewind_recorder::Recorder;

/// Android's key code of the pad's HOME (KEYCODE_BUTTON_MODE): the Mini V2's HOME and a controller's guide button.
pub const HOME_KEY: i32 = 110;
/// Android's key code of Back (KEYCODE_BACK): the pause key on handhelds without BUTTON_MODE.
pub const BACK_KEY: i32 = 4;
/// Dedicated hardware centre/menu key codes used on handhelds with a front centre key
/// (such as Retroid Pocket Classic and Anbernic RG Rotate): KEYCODE_MENU (82), KEYCODE_FUNCTION (119),
/// KEYCODE_ASSIST (219).
pub const MENU_KEY: i32 = 82;
pub const FUNCTION_KEY: i32 = 119;
pub const ASSIST_KEY: i32 = 219;
/// Window (ms) in which one trailing `OnBackInvokedCallback` after a handled `KEYCODE_BACK` is suppressed.
pub const BACK_DEDUPE_WINDOW_MS: u64 = 300;

/// True for the dedicated hardware centre/menu keys enabled by `HandheldCaps::centre_pause_key`.
pub fn is_centre_pause_key(key: i32) -> bool {
    matches!(key, MENU_KEY | FUNCTION_KEY | ASSIST_KEY)
}

/// Whether `(device, key)` acts as a physical pause/chord key in gameplay: `KEYCODE_BUTTON_MODE` (110), or a physical
/// `KEYCODE_BACK` (4) with `device >= 0` (which delivers `ACTION_DOWN` and `ACTION_UP`). System back / edge-swipe events
/// (`device < 0`, no `ACTION_UP`) are not chord keys and open the pause menu immediately on press.
#[allow(dead_code)]
pub fn is_chord_key(device: i32, key: i32) -> bool {
    is_chord_key_for(device, key, false)
}

/// [`is_chord_key`] with `centre_pause` enabled for handhelds that expose a dedicated hardware centre key.
pub fn is_chord_key_for(device: i32, key: i32, centre_pause: bool) -> bool {
    key == HOME_KEY || (key == BACK_KEY && device >= 0) || (centre_pause && device >= 0 && is_centre_pause_key(key))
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

/// The button a key code is for the shortcuts (L2/R2/L3/R3/Select drive configurable hotkeys; any other key only ends a chord tap).
pub fn button_of(key: i32) -> Option<Button> {
    Some(match key {
        HOME_KEY => Button::Mode,
        102 => Button::L1,
        103 => Button::R1,
        104 => Button::L2,
        105 => Button::R2,
        106 => Button::L3,
        107 => Button::R3,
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
    /// Active configurable hotkey bindings (defaults to Menu + R2 toggle FF and Menu + L2 hold rewind).
    config: HotkeyConfig,
    /// Dedicated hardware centre key acts as a pause/chord key on handhelds with `centre_pause_key`.
    centre_pause: bool,
    /// `HOME_KEY` (`KEYCODE_BUTTON_MODE`) is currently held down.
    home_down: bool,
    /// Physical `BACK_KEY` (`KEYCODE_BACK`, `device >= 0`) is currently held down.
    back_down: bool,
    /// Physical hardware centre pause key (`MENU_KEY` / `FUNCTION_KEY` / `ASSIST_KEY`) is currently held down.
    centre_down: bool,
    /// `Select` (`KEYCODE_BUTTON_SELECT`, 109) is currently held down.
    select_down: bool,
    /// Digital L2 (`104`) and analog L2 axis states, combined so dual-reporting controllers never double-toggle.
    l2_key_down: bool,
    l2_axis_down: bool,
    /// Digital R2 (`105`) and analog R2 axis states, combined so dual-reporting controllers never double-toggle.
    r2_key_down: bool,
    r2_axis_down: bool,
    /// Digital L3 (`106`) and R3 (`107`) press states.
    l3_down: bool,
    r3_down: bool,
    /// Active shortcut consumption flags for L2/R2 so releasing `Select` before releasing L2/R2 never leaks to the game.
    l2_consumed: bool,
    r2_consumed: bool,
    /// Latched analog trigger suppression carried across `release_all()` (pause/focus loss) or pressed while paused,
    /// keeping the trigger blocked from the game until it physically drops below release (`< 0.5`).
    l2_axis_suppressed: bool,
    r2_axis_suppressed: bool,
    /// Pause chord key is down and nothing else was pressed yet: letting go opens the pause menu (`home_tap_step`).
    tap: bool,
    /// Monotonic timestamp (ms, Java `SystemClock.uptimeMillis`) of a handled `KEYCODE_BACK` event (physical or
    /// virtual `device < 0`) whose single trailing `OnBackInvokedCallback` should be suppressed within
    /// `BACK_DEDUPE_WINDOW_MS`.
    suppress_system_back_at: Option<u64>,
    /// Fast-forward is currently held in `FfMode::Hold`.
    ff_hold_active: bool,
    /// Rewind is currently held via its configured trigger.
    rewind_active: bool,
    /// Fast-forward is currently active (toggled on in `Toggle` mode, or held in `Hold` mode).
    pub ff_on: bool,
    pub hold: RewindHold,
    /// Takes the game's states and plays them backwards, as pocket-core's (`rewind_recorder`).
    pub rewind: Recorder,
    /// What the top right corner says now (`play_speed::badge`): the overlay is painted again when it changes.
    pub badge: String,
    /// Samples of one ordinary frame: the silence queued while fast-forwarding or rewinding.
    pub nominal_samples: usize,
}

impl Default for Speed {
    fn default() -> Self {
        Self::with_centre_pause(false)
    }
}

impl Speed {
    /// Creates speed/pause hotkey state, enabling dedicated hardware centre keys when `centre_pause` is true.
    pub fn with_centre_pause(centre_pause: bool) -> Self {
        Speed {
            config: HotkeyConfig::default(),
            centre_pause,
            home_down: false,
            back_down: false,
            centre_down: false,
            select_down: false,
            l2_key_down: false,
            l2_axis_down: false,
            r2_key_down: false,
            r2_axis_down: false,
            l3_down: false,
            r3_down: false,
            l2_consumed: false,
            r2_consumed: false,
            l2_axis_suppressed: false,
            r2_axis_suppressed: false,
            tap: false,
            suppress_system_back_at: None,
            ff_hold_active: false,
            rewind_active: false,
            ff_on: false,
            hold: RewindHold::default(),
            rewind: Recorder::default(),
            badge: String::new(),
            nominal_samples: 0,
        }
    }

    /// Returns the active hotkey configuration.
    #[allow(dead_code)]
    pub fn config(&self) -> HotkeyConfig {
        self.config
    }

    /// Applies updated hotkey settings cleanly, clearing active holds and disabling latched fast-forward when
    /// switching to `Off` or `Hold` mode so fast-forward can never become trapped on.
    pub fn set_config(&mut self, config: HotkeyConfig) {
        if self.config == config {
            return;
        }
        self.config = config;
        if self.config.ff_trigger == FfTrigger::Off || self.config.ff_mode == FfMode::Hold {
            self.ff_on = false;
        }
        self.ff_hold_active = false;
        self.rewind_active = false;
        self.l2_consumed = false;
        self.r2_consumed = false;
        if !self.ff_on {
            self.badge.clear();
        }
    }

    /// True when this handheld profile routes dedicated hardware centre keys to pause/chords.
    pub fn centre_pause_enabled(&self) -> bool {
        self.centre_pause
    }

    fn menu_held(&self) -> bool {
        self.home_down || self.back_down || self.centre_down
    }

    fn l2_down(&self) -> bool {
        self.l2_key_down || self.l2_axis_down
    }

    fn r2_down(&self) -> bool {
        self.r2_key_down || self.r2_axis_down
    }

    fn is_single_bound(&self, button: Button) -> bool {
        self.config.ff_trigger.single_button() == Some(button)
            || self.config.effective_rw_trigger().single_button() == Some(button)
    }

    /// True when analog trigger `right` (`true` = R2, `false` = L2) is currently consumed by the shortcut layer
    /// or suppressed after pause/focus loss until physically released (`< 0.5`), and must not be forwarded to the game.
    pub fn trigger_consumed(&self, right: bool) -> bool {
        if right {
            self.r2_consumed || self.r2_axis_suppressed || self.is_single_bound(Button::R2)
        } else {
            self.l2_consumed || self.l2_axis_suppressed || self.is_single_bound(Button::L2)
        }
    }

    /// RetroPad trigger bits (`1 << 12` for L2, `1 << 13` for R2) currently reserved by the shortcut layer.
    pub fn suppressed_trigger_bits(&self) -> u16 {
        (if self.trigger_consumed(false) { 1 << 12 } else { 0 })
            | (if self.trigger_consumed(true) { 1 << 13 } else { 0 })
    }

    /// A key event while the game runs (`!paused`), with Android's input device id (`device >= 0` for a physical key,
    /// `< 0` for system back / edge-swipe) and monotonic Java `uptimeMs`.
    pub fn in_game_key(&mut self, device: i32, key: i32, down: bool, now_ms: u64) -> Outcome {
        if is_chord_key_for(device, key, self.centre_pause) {
            let is_physical_back = key == BACK_KEY;
            let was_held = self.menu_held();
            let slot = if key == HOME_KEY {
                &mut self.home_down
            } else if is_physical_back {
                &mut self.back_down
            } else {
                &mut self.centre_down
            };
            let was_this = std::mem::replace(slot, down);
            let now_held = self.menu_held();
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
                let (tap, _) = home_tap_step(self.tap, Button::Mode, true);
                self.tap = tap;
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
            if self.config.ff_trigger == FfTrigger::MenuR2 && self.config.ff_mode == FfMode::Hold && self.ff_hold_active {
                self.ff_hold_active = false;
                self.ff_on = false;
            }
            if self.config.effective_rw_trigger() == RwTrigger::MenuL2 && self.rewind_active {
                self.rewind_active = false;
            }
            let (tap, open) = home_tap_step(self.tap, Button::Mode, false);
            self.tap = tap;
            return if open { Outcome::Pause } else { Outcome::Consumed };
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
        if self.handle_button(button, down, false) {
            Outcome::Consumed
        } else {
            Outcome::Pass
        }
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
            let was_tap = self.tap && !self.home_down && !self.centre_down;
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

    /// L2/R2 reported as axes (`pad::android::Trigger`), as they change while unpaused.
    pub fn trigger(&mut self, right: bool, down: bool) {
        if right {
            self.r2_axis_suppressed = false;
        } else {
            self.l2_axis_suppressed = false;
        }
        let button = if right { Button::R2 } else { Button::L2 };
        let _ = self.handle_button(button, down, true);
    }

    /// L2/R2 analog latch edge observed while the pause menu is open: releasing clears carried suppression,
    /// while pressing keeps the trigger suppressed upon resume until physically released (`< 0.5`).
    #[allow(dead_code)]
    pub fn paused_trigger(&mut self, right: bool, down: bool) {
        if right {
            self.r2_axis_suppressed = down;
        } else {
            self.l2_axis_suppressed = down;
        }
    }

    /// Clears carried analog trigger suppression after a controller disconnect resets `Player.triggers`.
    #[allow(dead_code)]
    pub fn reset_trigger_suppression(&mut self) {
        self.l2_axis_suppressed = false;
        self.r2_axis_suppressed = false;
    }

    /// Processes a non-menu gameplay button or analog trigger edge and returns `true` when the shortcut layer
    /// consumes this button so it is not sent to the game.
    fn handle_button(&mut self, button: Button, down: bool, from_axis: bool) -> bool {
        let (tap, _) = home_tap_step(self.tap, button, down);
        self.tap = tap;

        let (was, now) = match button {
            Button::Select => {
                self.select_down = down;
                if !down {
                    if self.config.ff_trigger == FfTrigger::SelectR2 && self.config.ff_mode == FfMode::Hold && self.ff_hold_active {
                        self.ff_hold_active = false;
                        self.ff_on = false;
                    }
                    if self.config.effective_rw_trigger() == RwTrigger::SelectL2 && self.rewind_active {
                        self.rewind_active = false;
                    }
                }
                return false;
            }
            Button::L2 => {
                let was = self.l2_down();
                if from_axis {
                    self.l2_axis_down = down;
                } else {
                    self.l2_key_down = down;
                }
                (was, self.l2_down())
            }
            Button::R2 => {
                let was = self.r2_down();
                if from_axis {
                    self.r2_axis_down = down;
                } else {
                    self.r2_key_down = down;
                }
                (was, self.r2_down())
            }
            Button::L3 => {
                let was = std::mem::replace(&mut self.l3_down, down);
                (was, down)
            }
            Button::R3 => {
                let was = std::mem::replace(&mut self.r3_down, down);
                (was, down)
            }
            _ => return false,
        };

        let rising = !was && now;
        let falling = was && !now;
        let menu = self.menu_held();
        let ff_trig = self.config.ff_trigger;
        let rw_trig = self.config.effective_rw_trigger();

        let ff_rising = rising && match ff_trig {
            FfTrigger::MenuR2 => button == Button::R2 && menu,
            FfTrigger::SelectR2 => button == Button::R2 && !menu && self.select_down,
            FfTrigger::R2 => button == Button::R2 && !menu,
            FfTrigger::L2 => button == Button::L2 && !menu,
            FfTrigger::L3 => button == Button::L3 && !menu,
            FfTrigger::R3 => button == Button::R3 && !menu,
            FfTrigger::Off => false,
        };
        if ff_rising {
            match self.config.ff_mode {
                FfMode::Toggle => self.ff_on = !self.ff_on,
                FfMode::Hold => {
                    self.ff_hold_active = true;
                    self.ff_on = true;
                }
            }
        }
        let ff_falling = falling && match ff_trig {
            FfTrigger::MenuR2 | FfTrigger::SelectR2 | FfTrigger::R2 => button == Button::R2,
            FfTrigger::L2 => button == Button::L2,
            FfTrigger::L3 => button == Button::L3,
            FfTrigger::R3 => button == Button::R3,
            FfTrigger::Off => false,
        };
        if ff_falling && self.ff_hold_active {
            self.ff_hold_active = false;
            self.ff_on = false;
        }

        let rw_rising = rising && match rw_trig {
            RwTrigger::MenuL2 => button == Button::L2 && menu,
            RwTrigger::SelectL2 => button == Button::L2 && !menu && self.select_down,
            RwTrigger::L2 => button == Button::L2 && !menu,
            RwTrigger::L3 => button == Button::L3 && !menu,
            RwTrigger::R3 => button == Button::R3 && !menu,
            RwTrigger::Off => false,
        };
        if rw_rising {
            self.rewind_active = true;
        }
        let rw_falling = falling && match rw_trig {
            RwTrigger::MenuL2 | RwTrigger::SelectL2 | RwTrigger::L2 => button == Button::L2,
            RwTrigger::L3 => button == Button::L3,
            RwTrigger::R3 => button == Button::R3,
            RwTrigger::Off => false,
        };
        if rw_falling {
            self.rewind_active = false;
        }

        if self.is_single_bound(button) {
            if button == Button::L2 {
                self.l2_consumed = now;
            } else if button == Button::R2 {
                self.r2_consumed = now;
            }
            return true;
        }
        if button == Button::R2 && ff_trig == FfTrigger::SelectR2 {
            if ff_rising {
                self.r2_consumed = true;
            }
            let consumed = self.r2_consumed;
            if !now {
                self.r2_consumed = false;
            }
            return consumed;
        }
        if button == Button::L2 && rw_trig == RwTrigger::SelectL2 {
            if rw_rising {
                self.l2_consumed = true;
            }
            let consumed = self.l2_consumed;
            if !now {
                self.l2_consumed = false;
            }
            return consumed;
        }
        false
    }

    /// The chord key was used with a key the player takes elsewhere (HOME + Vol, the brightness): letting it go opens no menu.
    pub fn combo_used(&mut self) {
        self.tap = false;
    }

    /// HOME or physical BACK is down: the game's buttons are held back.
    pub fn home_held(&self) -> bool {
        self.menu_held()
    }

    /// Configured rewind trigger is held.
    pub fn rewind_held(&self) -> bool {
        self.rewind_active
    }

    /// The pause menu opened, focus was lost, or the game went to the background: what was held is let go.
    /// Deliberately preserves `suppress_system_back_at` so a pause/resume transition still suppresses its trailing callback,
    /// and carries suppression for any already-latched analog trigger until it physically releases (`< 0.5`).
    pub fn release_all(&mut self) {
        self.l2_axis_suppressed |= self.l2_axis_down;
        self.r2_axis_suppressed |= self.r2_axis_down;
        self.home_down = false;
        self.back_down = false;
        self.centre_down = false;
        self.select_down = false;
        self.l2_key_down = false;
        self.l2_axis_down = false;
        self.r2_key_down = false;
        self.r2_axis_down = false;
        self.l3_down = false;
        self.r3_down = false;
        self.l2_consumed = false;
        self.r2_consumed = false;
        self.tap = false;
        self.rewind_active = false;
        if self.ff_hold_active || self.config.ff_mode == FfMode::Hold {
            self.ff_hold_active = false;
            self.ff_on = false;
        }
        if !self.ff_on {
            self.badge.clear();
        }
    }

    /// A state was loaded or the game began again: the history is no longer the game's past.
    pub fn forget(&mut self) {
        self.rewind.clear();
    }

    /// Fast-forward on or off from a button of its own (the lower display's companion deck), as the hotkey's toggle: a
    /// hold that was running ends with it.
    pub fn toggle_fast_forward(&mut self) {
        self.ff_hold_active = false;
        self.ff_on = !self.ff_on;
        if !self.ff_on {
            self.badge.clear();
        }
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
    fn the_companion_decks_button_toggles_fast_forward_and_ends_a_hold() {
        let mut s = Speed::default();
        s.toggle_fast_forward();
        assert!(s.ff_on, "on");
        s.toggle_fast_forward();
        assert!(!s.ff_on, "off again");
        s.ff_hold_active = true;
        s.ff_on = true;
        s.toggle_fast_forward();
        assert!(!s.ff_on && !s.ff_hold_active, "a running hold ends with the button");
    }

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

/// The Android side's rules that need no Android: this file is the one the host's tests include, so they come along here.
#[cfg(test)]
#[path = "menu_pad.rs"]
mod menu_pad;
#[cfg(test)]
#[path = "../../handheld/pad_once.rs"]
mod pad_once;
#[cfg(test)]
#[path = "../../handheld/direct_document.rs"]
mod direct_document;
