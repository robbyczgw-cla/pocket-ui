//! Android's player runs fast-forward and rewind with Linux's code (`play_speed`, `hotkeys`, `rewind`): its glue, tested here.
#[path = "../android/player/src/player_speed.rs"]
mod player_speed;

use player_speed::{Outcome, Speed, BACK_DEDUPE_WINDOW_MS, BACK_KEY, HOME_KEY};

/// Faithful GL-thread simulation of `PlayerActivity` + `Player` pause/back/chord/analog trigger routing.
#[derive(Default)]
struct SimPlayer {
    speed: Speed,
    triggers: [crate::pad::android::Trigger; 2],
    stick_buttons: u16,
    paused: bool,
    in_submenu: bool,
    pause_opens: usize,
    pause_closes: usize,
    submenu_exits: usize,
}

impl SimPlayer {
    fn pause(&mut self, on: bool) {
        self.paused = on;
        self.in_submenu = false;
        self.stick_buttons = 0;
        self.speed.release_all();
        if on {
            self.pause_opens += 1;
        } else {
            self.pause_closes += 1;
        }
    }

    fn back_or_pause(&mut self) {
        if self.paused && self.in_submenu {
            self.in_submenu = false;
            self.submenu_exits += 1;
        } else {
            self.pause(!self.paused);
        }
    }

    fn key(&mut self, device: i32, key: i32, down: bool, now_ms: u64) {
        if !self.paused {
            match self.speed.in_game_key(device, key, down, now_ms) {
                Outcome::Pause => {
                    self.pause(true);
                    return;
                }
                Outcome::Consumed => return,
                Outcome::Pass => (),
            }
        } else {
            self.speed.note_handled_key(device, key, down, now_ms);
        }
        if matches!(key, BACK_KEY | 82 | HOME_KEY) && down {
            self.back_or_pause();
        }
    }

    fn trigger(&mut self, right: bool, down: bool) {
        if !self.paused {
            self.speed.trigger(right, down);
        } else {
            self.speed.paused_trigger(right, down);
        }
    }

    /// Mirrors `Player::analog` trigger latching and `Player::frame` trigger suppression masking.
    fn analog_triggers(&mut self, values: [f32; 2]) -> u16 {
        for (i, (latch, value)) in self.triggers.iter_mut().zip(values).enumerate() {
            if let Some(down) = latch.update(value) {
                if !self.paused {
                    self.speed.trigger(i == 1, down);
                } else {
                    self.speed.paused_trigger(i == 1, down);
                }
            }
        }
        self.stick_buttons = (if self.triggers[0].down() && !self.speed.trigger_consumed(false) { 1 << 12 } else { 0 })
            | (if self.triggers[1].down() && !self.speed.trigger_consumed(true) { 1 << 13 } else { 0 });
        if self.paused || self.speed.home_held() {
            0
        } else {
            self.stick_buttons & !self.speed.suppressed_trigger_bits()
        }
    }

    fn controller_disconnect(&mut self) {
        self.stick_buttons = 0;
        self.triggers = Default::default();
        self.speed.release_all();
        self.speed.reset_trigger_suppression();
    }

    fn back_canceled(&mut self, now_ms: u64) {
        self.speed.back_canceled(now_ms);
    }

    fn back_gesture_progress(&mut self) {
        self.speed.back_gesture_progress();
    }

    fn system_back(&mut self, now_ms: u64) {
        if self.speed.system_back(now_ms) == Outcome::Pause {
            self.back_or_pause();
        }
    }

    fn focus_lost(&mut self) {
        self.speed.release_all();
        self.stick_buttons &= !self.speed.suppressed_trigger_bits();
    }
}

#[test]
fn android_chord_keys_distinguish_physical_back_from_edge_swipe_and_system_home() {
    // Physical BACK (device >= 0) and BUTTON_MODE (110) act as pause/chord keys;
    // system Back / edge-swipe (device < 0) and Android's system Home (3) do not.
    assert_eq!(HOME_KEY, 110);
    assert_eq!(BACK_KEY, 4);
    assert!(player_speed::is_chord_key(5, 110));
    assert!(player_speed::is_chord_key(-1, 110));
    assert!(player_speed::is_chord_key(0, 4));
    assert!(player_speed::is_chord_key(5, 4));
    assert!(!player_speed::is_chord_key(-1, 4));
    assert!(!player_speed::is_chord_key(5, 3));
    assert!(player_speed::button_of(4).is_none() && player_speed::button_of(3).is_none());
}

#[test]
fn case1_android16_missing_action_up_tap_pauses_and_chord_does_not() {
    // Tap: ACTION_DOWN -> no ACTION_UP -> OnBackInvokedCallback opens pause.
    let mut p = SimPlayer::default();
    p.key(14, BACK_KEY, true, 1000);
    assert!(!p.paused && p.speed.home_held());
    p.system_back(1040);
    assert!(p.paused, "Android 16 physical BACK tap without ACTION_UP must open pause via OnBackInvokedCallback");
    assert!(!p.speed.home_held());
    assert_eq!(p.pause_opens, 1);

    // Chord BACK + R2: ACTION_DOWN -> R2 -> no ACTION_UP -> OnBackInvokedCallback must NOT pause.
    p.pause(false);
    p.key(14, BACK_KEY, true, 2000);
    p.key(14, 105, true, 2010);
    p.key(14, 105, false, 2020);
    assert!(p.speed.ff_on);
    p.system_back(2050);
    assert!(!p.paused, "BACK + R2 without ACTION_UP must not open pause on OnBackInvokedCallback");
    assert!(!p.speed.home_held());

    // Chord BACK + L2 (analog): ACTION_DOWN -> L2 held -> no ACTION_UP -> OnBackInvokedCallback stops rewind without pausing.
    p.key(14, BACK_KEY, true, 3000);
    p.trigger(false, true);
    assert!(p.speed.rewind_held());
    p.system_back(3080);
    assert!(!p.paused, "BACK + L2 without ACTION_UP must not open pause on OnBackInvokedCallback");
    assert!(!p.speed.rewind_held() && !p.speed.home_held());
    p.trigger(false, false);
}

#[test]
fn case2_android16_canceled_action_up_tap_pauses_and_chord_suppresses_callback() {
    // Pure tap: ACTION_DOWN -> ACTION_UP(isCanceled=true) -> 2 ms later OnBackInvokedCallback opens pause.
    let mut p = SimPlayer::default();
    p.key(14, BACK_KEY, true, 1000);
    p.back_canceled(1040);
    assert!(!p.paused && !p.speed.home_held(), "canceled UP alone clears hold without pausing");
    p.system_back(1042);
    assert!(p.paused, "OnBackInvokedCallback right after canceled pure-tap BACK must open pause");
    assert_eq!(p.pause_opens, 1);

    // Pure tap interrupted with NO following callback (e.g. notification shade): game keeps running, nothing sticks.
    p.pause(false);
    p.key(14, BACK_KEY, true, 2000);
    p.back_canceled(2040);
    assert!(!p.paused && !p.speed.home_held());

    // Chord BACK + R2: ACTION_DOWN -> R2 -> ACTION_UP(isCanceled=true) -> 2 ms later OnBackInvokedCallback is suppressed.
    p.key(14, BACK_KEY, true, 3000);
    p.key(14, 105, true, 3010);
    p.key(14, 105, false, 3020);
    assert!(p.speed.ff_on);
    p.back_canceled(3050);
    assert!(!p.paused && !p.speed.home_held());
    p.system_back(3052);
    assert!(!p.paused, "OnBackInvokedCallback after canceled BACK + R2 chord must not open pause");
    // 1-shot suppression was consumed, so a real edge-swipe right after opens pause.
    p.system_back(3100);
    assert!(p.paused, "intentional edge-swipe after consumed chord suppression must open pause");

    // Chord BACK + L2: ACTION_DOWN -> L2 -> canceled UP -> trailing callback suppressed.
    p.pause(false);
    p.key(14, BACK_KEY, true, 4000);
    p.trigger(false, true);
    assert!(p.speed.rewind_held());
    p.back_canceled(4050);
    assert!(!p.speed.rewind_held() && !p.speed.home_held());
    p.system_back(4052);
    assert!(!p.paused, "OnBackInvokedCallback after canceled BACK + L2 chord must not open pause");
    p.trigger(false, false);
}

#[test]
fn case3_classic_android_clean_action_up_suppresses_single_duplicate_callback() {
    // Tap: clean ACTION_DOWN + ACTION_UP opens pause; duplicate callback 5 ms later is suppressed once.
    let mut p = SimPlayer::default();
    p.key(14, BACK_KEY, true, 1000);
    p.key(14, BACK_KEY, false, 1040);
    assert!(p.paused && p.pause_opens == 1);
    p.system_back(1045);
    assert!(p.paused && p.pause_closes == 0, "duplicate OnBackInvokedCallback after clean tap UP must not close pause");
    // 1-shot consumed: a real edge-swipe right after closes pause.
    p.system_back(1090);
    assert!(!p.paused && p.pause_closes == 1);

    // Chord BACK + R2: clean ACTION_UP does not pause; duplicate callback 5 ms later is suppressed once.
    p.key(14, BACK_KEY, true, 2000);
    p.key(14, 105, true, 2010);
    p.key(14, 105, false, 2020);
    p.key(14, BACK_KEY, false, 2060);
    assert!(p.speed.ff_on && !p.paused);
    p.system_back(2065);
    assert!(!p.paused, "duplicate OnBackInvokedCallback after clean chord UP must not open pause");
    p.system_back(2110);
    assert!(p.paused, "intentional edge-swipe after consumed duplicate opens pause");
}

#[test]
fn case4_system_back_arriving_before_late_action_up_does_not_double_toggle() {
    // Tap: OnBackInvokedCallback arrives before late clean ACTION_UP.
    let mut p = SimPlayer::default();
    p.key(14, BACK_KEY, true, 1000);
    p.system_back(1030);
    assert!(p.paused && p.pause_opens == 1);
    p.key(14, BACK_KEY, false, 1032);
    assert!(p.paused && p.pause_closes == 0, "late clean ACTION_UP must not toggle pause");
    // Late UP must not have re-armed suppression, so an immediate edge-swipe closes pause.
    p.system_back(1070);
    assert!(!p.paused && p.pause_closes == 1);

    // Tap: OnBackInvokedCallback arrives before late canceled ACTION_UP.
    p.key(14, BACK_KEY, true, 2000);
    p.system_back(2030);
    assert!(p.paused);
    p.back_canceled(2032);
    assert!(p.paused);
    p.system_back(2070);
    assert!(!p.paused);

    // Chord: OnBackInvokedCallback arrives before late clean ACTION_UP.
    p.key(14, BACK_KEY, true, 3000);
    p.key(14, 105, true, 3010);
    p.key(14, 105, false, 3020);
    p.system_back(3040);
    assert!(!p.paused && p.speed.ff_on);
    p.key(14, BACK_KEY, false, 3042);
    assert!(!p.paused);
    p.system_back(3080);
    assert!(p.paused, "late UP after chord callback must not swallow a following edge-swipe");
}

#[test]
fn case5_paused_physical_back_suppresses_duplicate_and_rapid_double_tap_still_pauses() {
    // Closing pause menu with physical BACK suppresses trailing OnBackInvokedCallback and ignores stray UP.
    let mut p = SimPlayer::default();
    p.pause(true);
    p.key(14, BACK_KEY, true, 1000);
    assert!(!p.paused);
    p.key(14, BACK_KEY, false, 1030);
    p.system_back(1035);
    assert!(!p.paused, "trailing OnBackInvokedCallback after closing pause menu must be suppressed");

    // Slow release (> 300 ms) of physical BACK after closing pause menu still suppresses trailing callback.
    p.pause(true);
    p.key(14, BACK_KEY, true, 2000);
    assert!(!p.paused);
    p.back_canceled(2500);
    p.system_back(2502);
    assert!(!p.paused, "slow canceled release after closing pause menu must still suppress trailing callback");

    // Stepping back from a submenu inside pause suppresses trailing callback (must not also resume game).
    p.pause(true);
    p.in_submenu = true;
    p.key(14, BACK_KEY, true, 3000);
    assert!(p.paused && !p.in_submenu && p.submenu_exits == 1);
    p.key(14, BACK_KEY, false, 3030);
    p.system_back(3035);
    assert!(p.paused, "trailing callback after submenu back must not close pause menu");

    // Rapid Resume -> Pause double-tap (180 ms later, no trailing callback for first press) on Android 16:
    // the fresh in-game ACTION_DOWN must clear any still-open suppression so the second tap opens pause!
    p.pause(true);
    p.key(14, BACK_KEY, true, 4000);
    assert!(!p.paused);
    p.key(14, BACK_KEY, false, 4030);
    // 150 ms later (still inside 300 ms window): user taps physical BACK again on Android 16 (canceled UP + callback).
    p.key(14, BACK_KEY, true, 4180);
    p.back_canceled(4210);
    p.system_back(4212);
    assert!(p.paused, "rapid Resume -> Pause double-tap on Android 16 (canceled UP) must not be swallowed");

    // Same rapid Resume -> Pause double-tap when Android 16 delivers no ACTION_UP at all.
    p.key(14, BACK_KEY, true, 5000);
    assert!(!p.paused);
    p.key(14, BACK_KEY, false, 5030);
    p.key(14, BACK_KEY, true, 5180);
    p.system_back(5212);
    assert!(p.paused, "rapid Resume -> Pause double-tap on Android 16 (missing UP) must not be swallowed");
}

#[test]
fn case6_edge_swipe_works_standalone_and_immediately_after_physical_back_with_gesture_progress() {
    // Pure edge-swipe with no prior physical BACK works even at uptime 0 and 50.
    let mut p = SimPlayer::default();
    p.system_back(0);
    assert!(p.paused);
    p.system_back(50);
    assert!(!p.paused);

    // Physical BACK clean UP arms suppression, no duplicate arrives; API 34+ onBackProgressed clears it immediately.
    p.key(14, BACK_KEY, true, 1000);
    p.key(14, BACK_KEY, false, 1040);
    assert!(p.paused);
    p.back_gesture_progress();
    p.system_back(1100);
    assert!(!p.paused, "onBackProgressed must clear pending suppression so an immediate edge-swipe fires");

    // Without onBackProgressed (API 33) and with no duplicate callback, suppression expires at BACK_DEDUPE_WINDOW_MS.
    p.key(14, BACK_KEY, true, 2000);
    p.key(14, BACK_KEY, false, 2040);
    assert!(p.paused);
    p.system_back(2040 + BACK_DEDUPE_WINDOW_MS);
    assert!(!p.paused, "expired suppression must allow edge-swipe at WINDOW_MS");
}

#[test]
fn case7_two_second_rewind_hold_across_android16_and_classic_variants() {
    // Variant A: Classic Android (clean ACTION_UP at t=2000 + OnBackInvokedCallback at t=2020).
    let mut a = SimPlayer::default();
    a.key(14, BACK_KEY, true, 0);
    a.trigger(false, true);
    assert!(a.speed.rewind_held());
    a.key(14, BACK_KEY, false, 2000);
    assert!(!a.speed.rewind_held() && !a.speed.home_held() && !a.paused);
    a.system_back(2020);
    assert!(!a.paused, "classic 2 s rewind hold trailing callback must not pause");
    a.trigger(false, false);
    a.system_back(2060);
    assert!(a.paused, "edge-swipe after 2 s rewind hold must still open pause");

    // Variant B: Android 16 canceled ACTION_UP at t=12000 + OnBackInvokedCallback at t=12020.
    let mut b = SimPlayer::default();
    b.key(14, BACK_KEY, true, 10000);
    b.trigger(false, true);
    assert!(b.speed.rewind_held());
    b.back_canceled(12000);
    assert!(!b.speed.rewind_held() && !b.speed.home_held() && !b.paused);
    b.system_back(12020);
    assert!(!b.paused, "Android 16 canceled-UP 2 s rewind hold callback must not pause");
    b.trigger(false, false);
    b.system_back(12060);
    assert!(b.paused, "edge-swipe after Android 16 canceled-UP rewind hold must still open pause");

    // Variant C: Android 16 missing ACTION_UP, only OnBackInvokedCallback at t=22020.
    let mut c = SimPlayer::default();
    c.key(14, BACK_KEY, true, 20000);
    c.key(14, 104, true, 20050);
    assert!(c.speed.rewind_held());
    c.system_back(22020);
    assert!(!c.speed.rewind_held() && !c.speed.home_held() && !c.paused, "Android 16 missing-UP 2 s rewind hold must stop rewind without pausing");
    c.key(14, 104, false, 22040);
    c.system_back(22060);
    assert!(c.paused, "edge-swipe after Android 16 missing-UP rewind hold must still open pause");
}

#[test]
fn case8_focus_loss_releases_held_keys_without_sticking_or_pausing() {
    let mut p = SimPlayer::default();
    p.key(14, BACK_KEY, true, 1000);
    p.trigger(false, true);
    assert!(p.speed.home_held() && p.speed.rewind_held());
    p.focus_lost();
    assert!(!p.speed.home_held() && !p.speed.rewind_held() && !p.paused);
    p.key(14, BACK_KEY, false, 1100);
    assert!(!p.paused);

    // Pure BACK held when focus is lost: no sticky key, late release does not pause.
    p.key(14, BACK_KEY, true, 2000);
    assert!(p.speed.home_held());
    p.focus_lost();
    assert!(!p.speed.home_held() && !p.paused);
    p.key(14, BACK_KEY, false, 2100);
    assert!(!p.paused);
}

#[test]
fn case9_android16_virtual_back_dedupes_trailing_system_back_in_game_and_in_pause_menu() {
    // In gameplay: virtual KEYCODE_BACK (device = -1, e.g. Android 3-button navbar or ADB keyevent)
    // opens pause immediately; the trailing OnBackInvokedCallback 1 ms later is suppressed once so pause stays open.
    let mut p = SimPlayer::default();
    p.key(-1, BACK_KEY, true, 1000);
    assert!(p.paused && p.pause_opens == 1 && p.pause_closes == 0);
    p.key(-1, BACK_KEY, false, 1001);
    p.system_back(1002);
    assert!(
        p.paused && p.pause_opens == 1 && p.pause_closes == 0,
        "trailing OnBackInvokedCallback after virtual KEYCODE_BACK in gameplay must not immediately close pause"
    );

    // 1-shot suppression was consumed, so a following intentional edge-swipe still works.
    p.system_back(1050);
    assert!(!p.paused && p.pause_closes == 1);

    // In gameplay when OnBackInvokedCallback arrives BEFORE ACTION_UP: late UP must not re-arm suppression.
    p.key(-1, BACK_KEY, true, 1500);
    assert!(p.paused && p.pause_opens == 2);
    p.system_back(1501);
    assert!(p.paused && p.pause_closes == 1, "trailing callback before UP must be suppressed");
    p.key(-1, BACK_KEY, false, 1503);
    p.system_back(1550);
    assert!(!p.paused && p.pause_closes == 2, "late virtual UP must not re-arm suppression");

    // In pause submenu (e.g. Options > Picture): one virtual KEYCODE_BACK steps back exactly one level
    // and suppresses its trailing OnBackInvokedCallback so it does not also close the pause menu.
    p.pause(true);
    p.in_submenu = true;
    let opens_before = p.pause_opens;
    let closes_before = p.pause_closes;
    p.key(-1, BACK_KEY, true, 2000);
    assert!(p.paused && !p.in_submenu && p.submenu_exits == 1);
    p.key(-1, BACK_KEY, false, 2001);
    p.system_back(2002);
    assert!(
        p.paused && p.pause_opens == opens_before && p.pause_closes == closes_before && p.submenu_exits == 1,
        "virtual KEYCODE_BACK in submenu followed by OnBackInvokedCallback must step back exactly once"
    );

    // From top-level pause menu: one virtual KEYCODE_BACK closes pause and suppresses its trailing callback
    // (including when Android 16 delivers a canceled UP) so pause does not immediately re-open.
    p.key(-1, BACK_KEY, true, 3000);
    assert!(!p.paused && p.pause_closes == closes_before + 1);
    p.back_canceled(3001);
    p.system_back(3002);
    assert!(
        !p.paused && p.pause_opens == opens_before,
        "virtual KEYCODE_BACK closing pause menu must suppress trailing OnBackInvokedCallback"
    );

    // Rapid virtual Resume -> Pause double-tap (150 ms later with no trailing callback from the first press):
    // fresh virtual KEYCODE_BACK down still opens pause immediately and suppresses its own trailing callback.
    p.pause(true);
    let opens_rapid = p.pause_opens;
    p.key(-1, BACK_KEY, true, 4000);
    assert!(!p.paused);
    p.key(-1, BACK_KEY, false, 4001);
    p.key(-1, BACK_KEY, true, 4150);
    assert!(p.paused && p.pause_opens == opens_rapid + 1, "rapid virtual double-tap must open pause");
    p.key(-1, BACK_KEY, false, 4151);
    p.system_back(4152);
    assert!(p.paused, "rapid virtual double-tap must still suppress its own trailing callback");
}

#[test]
fn case10_hardware_centre_key_acts_as_pause_and_chord_default_on_classic_and_rotate() {
    use crate::handheld_profile::HandheldCaps;
    use player_speed::{is_centre_pause_key, is_chord_key_for, ASSIST_KEY, FUNCTION_KEY, MENU_KEY};

    let rotate = HandheldCaps::from_android("Anbernic", "RG Rotate", "rgrotate", (720, 720));
    let classic = HandheldCaps::from_android("Retroid", "Retroid Pocket Classic", "rp_classic", (1240, 1080));
    let duo = HandheldCaps::from_android("Retroid", "Retroid Pocket Duo", "", (1920, 1080));
    let unknown = HandheldCaps::from_android("Google", "Pixel 9", "", (2424, 1080));

    assert!(rotate.centre_pause_key && classic.centre_pause_key);
    assert!(!duo.centre_pause_key && !unknown.centre_pause_key);

    for key in [MENU_KEY, FUNCTION_KEY, ASSIST_KEY] {
        assert!(is_centre_pause_key(key));
        assert!(is_chord_key_for(5, key, rotate.centre_pause_key), "RG Rotate accepts centre key {key}");
        assert!(is_chord_key_for(5, key, classic.centre_pause_key), "Retroid Classic accepts centre key {key}");
        assert!(!is_chord_key_for(5, key, duo.centre_pause_key), "Retroid Duo leaves centre key {key} untouched");
        assert!(!is_chord_key_for(5, key, unknown.centre_pause_key), "unknown device leaves centre key {key} untouched");
        // DPAD_CENTER (23) and Android system HOME (3) are never stolen even with centre_pause_key enabled.
        assert!(!is_chord_key_for(5, 23, true));
        assert!(!is_chord_key_for(5, 3, true));

        let mut s = Speed::with_centre_pause(classic.centre_pause_key);
        // Clean tap pauses on release while holding back game buttons during press.
        assert_eq!(s.in_game_key(5, key, true, 100), Outcome::Consumed);
        assert!(s.home_held());
        assert_eq!(s.in_game_key(5, key, false, 140), Outcome::Pause, "centre key {key} tap opens pause");
        assert!(!s.home_held());

        // Centre key + R2 toggles fast-forward without opening pause.
        assert_eq!(s.in_game_key(5, key, true, 200), Outcome::Consumed);
        assert_eq!(s.in_game_key(5, 105, true, 210), Outcome::Pass);
        assert_eq!(s.in_game_key(5, 105, false, 220), Outcome::Pass);
        assert!(s.ff_on, "centre key {key} + R2 toggles fast-forward");
        assert_eq!(s.in_game_key(5, key, false, 240), Outcome::Consumed, "no pause after shortcut");

        // Centre key + L2 axis rewinds while held without opening pause.
        assert_eq!(s.in_game_key(5, key, true, 300), Outcome::Consumed);
        s.trigger(false, true);
        assert!(s.rewind_held(), "centre key {key} + L2 rewinds");
        s.trigger(false, false);
        assert_eq!(s.in_game_key(5, key, false, 340), Outcome::Consumed);

        // Standard BACK and BUTTON_MODE continue working unchanged alongside the centre key.
        assert_eq!(s.in_game_key(5, BACK_KEY, true, 400), Outcome::Consumed);
        assert_eq!(s.in_game_key(5, BACK_KEY, false, 440), Outcome::Pause);
        assert_eq!(s.in_game_key(5, HOME_KEY, true, 500), Outcome::Consumed);
        assert_eq!(s.in_game_key(5, HOME_KEY, false, 540), Outcome::Pause);

        // On an unknown device, FUNCTION_KEY and ASSIST_KEY pass straight through untouched.
        let mut std_speed = Speed::with_centre_pause(unknown.centre_pause_key);
        assert_eq!(std_speed.in_game_key(5, key, true, 100), Outcome::Pass);
        assert!(!std_speed.home_held());
    }
}

#[test]
fn configurable_ff_single_buttons_toggle_and_hold_consume_only_bound_key() {
    use crate::android_hotkeys::{FfMode, FfTrigger, HotkeyConfig, RwTrigger};
    use crate::play_speed::FastForward;

    let cases = [
        (FfTrigger::R2, 105),
        (FfTrigger::L2, 104),
        (FfTrigger::L3, 106),
        (FfTrigger::R3, 107),
    ];
    for (trigger, key) in cases {
        // Toggle mode: single press toggles on/off and consumes only the bound key.
        let mut s = Speed::default();
        s.set_config(HotkeyConfig { ff_trigger: trigger, ff_mode: FfMode::Toggle, rw_trigger: RwTrigger::Off });
        assert_eq!(s.in_game_key(5, key, true, 100), Outcome::Consumed, "{trigger:?} down consumed");
        assert!(s.ff_on && s.fast_forward(FastForward::Times(4)) == Some(FastForward::Times(4)));
        assert_eq!(s.in_game_key(5, key, false, 120), Outcome::Consumed, "{trigger:?} up consumed");
        assert!(s.ff_on, "{trigger:?} Toggle stays active after release");
        // Other buttons still pass to the game untouched.
        for &(other_trigger, other_key) in &cases {
            if other_key != key {
                assert_eq!(s.in_game_key(5, other_key, true, 140), Outcome::Pass, "{other_trigger:?} passes when {trigger:?} bound");
                assert_eq!(s.in_game_key(5, other_key, false, 150), Outcome::Pass);
            }
        }
        assert_eq!(s.in_game_key(5, 96, true, 160), Outcome::Pass, "face button A passes");
        assert_eq!(s.in_game_key(5, 96, false, 170), Outcome::Pass);
        // Second press toggles off.
        assert_eq!(s.in_game_key(5, key, true, 200), Outcome::Consumed);
        assert!(!s.ff_on && s.fast_forward(FastForward::Times(4)).is_none());
        assert_eq!(s.in_game_key(5, key, false, 220), Outcome::Consumed);

        // Hold mode: active while held, off immediately on release.
        s.set_config(HotkeyConfig { ff_trigger: trigger, ff_mode: FfMode::Hold, rw_trigger: RwTrigger::Off });
        assert_eq!(s.in_game_key(5, key, true, 300), Outcome::Consumed);
        assert!(s.ff_on, "{trigger:?} Hold active while pressed");
        // Repeated key-down reports do not flicker Hold mode off.
        assert_eq!(s.in_game_key(5, key, true, 310), Outcome::Consumed);
        assert!(s.ff_on);
        assert_eq!(s.in_game_key(5, key, false, 350), Outcome::Consumed);
        assert!(!s.ff_on, "{trigger:?} Hold turns off immediately on release");
    }
}

#[test]
fn configurable_ff_menu_hold_select_chord_and_off() {
    use crate::android_hotkeys::{FfMode, FfTrigger, HotkeyConfig, RwTrigger};

    // 1. Menu + R2 in Hold mode: active while held, releasing either R2 or Menu ends FF without opening pause.
    let mut s = Speed::default();
    s.set_config(HotkeyConfig { ff_trigger: FfTrigger::MenuR2, ff_mode: FfMode::Hold, rw_trigger: RwTrigger::MenuL2 });
    assert_eq!(s.in_game_key(5, BACK_KEY, true, 100), Outcome::Consumed);
    assert_eq!(s.in_game_key(5, 105, true, 110), Outcome::Pass);
    assert!(s.ff_on, "BACK + R2 Hold turns FF on");
    assert_eq!(s.in_game_key(5, 105, false, 150), Outcome::Pass);
    assert!(!s.ff_on, "releasing R2 ends BACK + R2 Hold");
    assert_eq!(s.in_game_key(5, BACK_KEY, false, 180), Outcome::Consumed, "no pause after BACK + R2 Hold");
    // Releasing Menu first also ends Hold FF cleanly.
    assert_eq!(s.in_game_key(5, HOME_KEY, true, 200), Outcome::Consumed);
    assert_eq!(s.in_game_key(5, 105, true, 210), Outcome::Pass);
    assert!(s.ff_on);
    assert_eq!(s.in_game_key(5, HOME_KEY, false, 240), Outcome::Consumed);
    assert!(!s.ff_on, "releasing HOME ends Menu + R2 Hold");
    assert_eq!(s.in_game_key(5, 105, false, 250), Outcome::Pass);

    // 2. Select + R2 Toggle & Hold: R2 alone passes; Select + R2 consumes R2 even if Select lifts first.
    s.set_config(HotkeyConfig { ff_trigger: FfTrigger::SelectR2, ff_mode: FfMode::Toggle, rw_trigger: RwTrigger::Off });
    assert_eq!(s.in_game_key(5, 105, true, 300), Outcome::Pass, "R2 alone goes to game");
    assert!(!s.ff_on && !s.trigger_consumed(true));
    assert_eq!(s.in_game_key(5, 109, true, 310), Outcome::Pass, "Select pressed while R2 already down does not fire");
    assert!(!s.ff_on);
    assert_eq!(s.in_game_key(5, 105, false, 320), Outcome::Pass);
    assert_eq!(s.in_game_key(5, 109, false, 330), Outcome::Pass);
    // Select first, then R2: toggles FF on and consumes R2.
    assert_eq!(s.in_game_key(5, 109, true, 400), Outcome::Pass);
    assert_eq!(s.in_game_key(5, 105, true, 410), Outcome::Consumed);
    assert!(s.ff_on && s.trigger_consumed(true));
    assert_eq!(s.in_game_key(5, 109, false, 420), Outcome::Pass, "Select lifts before R2");
    assert_eq!(s.in_game_key(5, 105, false, 430), Outcome::Consumed, "R2 release stays consumed so it never leaks");
    assert!(!s.trigger_consumed(true));

    // Switching from latched Toggle FF to Hold or Off immediately clears ff_on (never trapped on).
    s.set_config(HotkeyConfig { ff_trigger: FfTrigger::SelectR2, ff_mode: FfMode::Hold, rw_trigger: RwTrigger::Off });
    assert!(!s.ff_on, "switching Toggle -> Hold clears latched FF");
    assert_eq!(s.in_game_key(5, 109, true, 500), Outcome::Pass);
    assert_eq!(s.in_game_key(5, 105, true, 510), Outcome::Consumed);
    assert!(s.ff_on, "Select + R2 Hold active");
    assert_eq!(s.in_game_key(5, 109, false, 520), Outcome::Pass);
    assert!(!s.ff_on, "releasing Select ends Select + R2 Hold");
    assert_eq!(s.in_game_key(5, 105, false, 530), Outcome::Consumed, "R2 release still consumed");

    // 3. FfTrigger::Off disables fast-forward completely and passes all buttons to the game.
    s.set_config(HotkeyConfig { ff_trigger: FfTrigger::R2, ff_mode: FfMode::Toggle, rw_trigger: RwTrigger::Off });
    assert_eq!(s.in_game_key(5, 105, true, 600), Outcome::Consumed);
    assert_eq!(s.in_game_key(5, 105, false, 610), Outcome::Consumed);
    assert!(s.ff_on);
    s.set_config(HotkeyConfig { ff_trigger: FfTrigger::Off, ff_mode: FfMode::Toggle, rw_trigger: RwTrigger::Off });
    assert!(!s.ff_on, "switching FF trigger to Off clears latched FF");
    assert_eq!(s.in_game_key(5, BACK_KEY, true, 620), Outcome::Consumed);
    assert_eq!(s.in_game_key(5, 105, true, 630), Outcome::Pass);
    assert!(!s.ff_on);
    assert_eq!(s.in_game_key(5, 105, false, 640), Outcome::Pass);
    assert_eq!(s.in_game_key(5, BACK_KEY, false, 650), Outcome::Consumed);
    assert_eq!(s.in_game_key(5, 105, true, 660), Outcome::Pass);
    assert!(!s.ff_on && !s.trigger_consumed(true));
}

#[test]
fn configurable_analog_triggers_and_dual_digital_analog_dedupe() {
    use crate::android_hotkeys::{FfMode, FfTrigger, HotkeyConfig, RwTrigger};

    // Single R2 Toggle with analog trigger: suppresses R2 bit only, leaves L2 bit free for the game.
    let mut s = Speed::default();
    s.set_config(HotkeyConfig { ff_trigger: FfTrigger::R2, ff_mode: FfMode::Toggle, rw_trigger: RwTrigger::MenuL2 });
    assert!(s.trigger_consumed(true) && !s.trigger_consumed(false));
    assert_eq!(s.suppressed_trigger_bits(), 1 << 13);
    s.trigger(true, true);
    assert!(s.ff_on, "analog R2 toggles FF on");
    s.trigger(true, false);
    assert!(s.ff_on, "Toggle stays on after analog release");
    // Analog L2 alone is not consumed and does not rewind when rw_trigger is MenuL2.
    s.trigger(false, true);
    assert!(!s.rewind_held() && !s.trigger_consumed(false));
    s.trigger(false, false);

    // Dual-reporting controller (both digital 105 and analog R2 for one physical pull) toggles ONCE, never twice.
    assert_eq!(s.in_game_key(5, 105, true, 100), Outcome::Consumed);
    assert!(!s.ff_on, "digital 105 toggles FF off");
    s.trigger(true, true);
    assert!(!s.ff_on, "overlapping analog R2 must not double-toggle FF back on");
    assert_eq!(s.in_game_key(5, 105, false, 120), Outcome::Consumed);
    s.trigger(true, false);
    assert!(!s.ff_on);

    // Dual-reporting controller in Hold mode stays on until BOTH digital and analog release.
    s.set_config(HotkeyConfig { ff_trigger: FfTrigger::R2, ff_mode: FfMode::Hold, rw_trigger: RwTrigger::L2 });
    assert_eq!(s.suppressed_trigger_bits(), (1 << 12) | (1 << 13));
    assert_eq!(s.in_game_key(5, 105, true, 200), Outcome::Consumed);
    s.trigger(true, true);
    assert!(s.ff_on);
    assert_eq!(s.in_game_key(5, 105, false, 220), Outcome::Consumed);
    assert!(s.ff_on, "still held while analog axis is down");
    s.trigger(true, false);
    assert!(!s.ff_on, "turns off once both sources release");

    // Analog L2 single-button rewind.
    s.trigger(false, true);
    assert!(s.rewind_held() && s.trigger_consumed(false));
    s.trigger(false, false);
    assert!(!s.rewind_held());

    // Select + analog R2 Hold: consumed only while chord is active, never leaks when Select releases first.
    s.set_config(HotkeyConfig { ff_trigger: FfTrigger::SelectR2, ff_mode: FfMode::Hold, rw_trigger: RwTrigger::SelectL2 });
    assert_eq!(s.suppressed_trigger_bits(), 0);
    s.trigger(true, true);
    assert!(!s.ff_on && !s.trigger_consumed(true), "analog R2 alone passes to game");
    s.trigger(true, false);
    assert_eq!(s.in_game_key(5, 109, true, 300), Outcome::Pass);
    s.trigger(true, true);
    assert!(s.ff_on && s.trigger_consumed(true) && s.suppressed_trigger_bits() == (1 << 13));
    assert_eq!(s.in_game_key(5, 109, false, 320), Outcome::Pass);
    assert!(!s.ff_on && s.trigger_consumed(true), "Select release stops Hold FF while keeping R2 suppressed until release");
    s.trigger(true, false);
    assert!(!s.trigger_consumed(true) && s.suppressed_trigger_bits() == 0);
}

#[test]
fn configurable_rewind_triggers_and_conflict_resolution() {
    use crate::android_hotkeys::{FfMode, FfTrigger, HotkeyConfig, RwTrigger};

    // Single-button rewind triggers: L2, L3, R3.
    for (rw, key) in [(RwTrigger::L2, 104), (RwTrigger::L3, 106), (RwTrigger::R3, 107)] {
        let mut s = Speed::default();
        s.set_config(HotkeyConfig { ff_trigger: FfTrigger::Off, ff_mode: FfMode::Toggle, rw_trigger: rw });
        assert_eq!(s.in_game_key(5, key, true, 100), Outcome::Consumed);
        assert!(s.rewind_held(), "{rw:?} activates rewind");
        assert_eq!(s.in_game_key(5, key, false, 150), Outcome::Consumed);
        assert!(!s.rewind_held(), "{rw:?} stops rewind on release");
    }

    // Select + L2 rewind chord.
    let mut s = Speed::default();
    s.set_config(HotkeyConfig { ff_trigger: FfTrigger::Off, ff_mode: FfMode::Toggle, rw_trigger: RwTrigger::SelectL2 });
    assert_eq!(s.in_game_key(5, 104, true, 100), Outcome::Pass);
    assert!(!s.rewind_held());
    assert_eq!(s.in_game_key(5, 104, false, 110), Outcome::Pass);
    assert_eq!(s.in_game_key(5, 109, true, 200), Outcome::Pass);
    assert_eq!(s.in_game_key(5, 104, true, 210), Outcome::Consumed);
    assert!(s.rewind_held() && s.trigger_consumed(false));
    assert_eq!(s.in_game_key(5, 109, false, 220), Outcome::Pass);
    assert!(!s.rewind_held() && s.trigger_consumed(false));
    assert_eq!(s.in_game_key(5, 104, false, 230), Outcome::Consumed);
    assert!(!s.trigger_consumed(false));

    // Rewind Off disables Menu + L2 as well.
    s.set_config(HotkeyConfig { ff_trigger: FfTrigger::MenuR2, ff_mode: FfMode::Toggle, rw_trigger: RwTrigger::Off });
    assert_eq!(s.in_game_key(5, HOME_KEY, true, 300), Outcome::Consumed);
    assert_eq!(s.in_game_key(5, 104, true, 310), Outcome::Pass);
    assert!(!s.rewind_held(), "RwTrigger::Off disables Menu + L2");
    assert_eq!(s.in_game_key(5, 104, false, 320), Outcome::Pass);
    assert_eq!(s.in_game_key(5, HOME_KEY, false, 330), Outcome::Consumed);

    // Conflict resolution: when FF and Rewind share the same button (L2, L3, or R3), FF wins cleanly and Rewind never fires.
    for (ff, rw, key) in [
        (FfTrigger::L2, RwTrigger::L2, 104),
        (FfTrigger::L3, RwTrigger::L3, 106),
        (FfTrigger::R3, RwTrigger::R3, 107),
    ] {
        let mut c = Speed::default();
        c.set_config(HotkeyConfig { ff_trigger: ff, ff_mode: FfMode::Hold, rw_trigger: rw });
        assert_eq!(c.in_game_key(5, key, true, 400), Outcome::Consumed);
        assert!(c.ff_on, "shared {key} runs fast-forward");
        assert!(!c.rewind_held(), "shared {key} must not also trigger rewind");
        assert_eq!(c.in_game_key(5, key, false, 450), Outcome::Consumed);
        assert!(!c.ff_on && !c.rewind_held());
    }
}

#[test]
fn configurable_hotkeys_clean_reset_on_pause_resume_and_focus_loss() {
    use crate::android_hotkeys::{FfMode, FfTrigger, HotkeyConfig, RwTrigger};

    let mut p = SimPlayer::default();
    p.speed.set_config(HotkeyConfig { ff_trigger: FfTrigger::R2, ff_mode: FfMode::Hold, rw_trigger: RwTrigger::L3 });

    // Holding single-button R2 (Hold FF) and tapping physical BACK opens pause and resets FF cleanly.
    p.key(14, 105, true, 1000);
    p.speed.badge = "FF 4x".into();
    assert!(p.speed.ff_on);
    p.key(14, BACK_KEY, true, 1020);
    p.key(14, BACK_KEY, false, 1060);
    assert!(p.paused, "tapping BACK while holding single-button R2 still opens pause");
    assert!(!p.speed.ff_on, "pause resets Hold FF cleanly");
    assert!(p.speed.badge.is_empty(), "pause clears stale Hold FF badge");
    // Late R2 release after resume does not stick or re-trigger.
    p.pause(false);
    p.key(14, 105, false, 1100);
    assert!(!p.speed.ff_on);

    // Focus loss while holding L3 Rewind clears rewind_held without sticking.
    p.key(14, 106, true, 2000);
    assert!(p.speed.rewind_held());
    p.focus_lost();
    assert!(!p.speed.rewind_held() && !p.paused);
    p.key(14, 106, false, 2050);
    assert!(!p.speed.rewind_held());

    // Focus loss during Select + R2 Hold keeps R2 suppressed while still physically held, then allows
    // R2 alone to pass to the game once physically released and pressed fresh.
    p.speed.set_config(HotkeyConfig { ff_trigger: FfTrigger::SelectR2, ff_mode: FfMode::Hold, rw_trigger: RwTrigger::SelectL2 });
    p.key(14, 109, true, 3000);
    p.trigger(true, true);
    assert!(p.speed.ff_on && p.speed.trigger_consumed(true));
    p.focus_lost();
    assert!(!p.speed.ff_on && p.speed.trigger_consumed(true), "held analog R2 stays suppressed until released");
    p.trigger(true, false);
    assert!(!p.speed.trigger_consumed(true), "real release clears suppression");
    p.trigger(true, true);
    assert!(!p.speed.ff_on && !p.speed.trigger_consumed(true), "after real release, fresh R2 alone passes to the game");
    p.trigger(true, false);
}

#[test]
fn held_analog_trigger_stays_suppressed_after_pause_and_focus_loss_until_released() {
    use crate::android_hotkeys::{FfMode, FfTrigger, HotkeyConfig, RwTrigger};

    // 1. Select + analog R2 -> focus loss -> R2 still held (>= 0.5) must NEVER leak bit 13 to game!
    let mut p = SimPlayer::default();
    p.speed.set_config(HotkeyConfig { ff_trigger: FfTrigger::SelectR2, ff_mode: FfMode::Hold, rw_trigger: RwTrigger::SelectL2 });
    p.key(14, 109, true, 100);
    assert_eq!(p.analog_triggers([0.0, 1.0]), 0, "Select + R2 consumes R2");
    assert!(p.speed.ff_on);

    p.focus_lost();
    assert!(!p.speed.ff_on, "Hold FF stops on focus loss");
    // Player still physically holds R2 at 1.0, 0.8, 0.5 (all >= RELEASE 0.5): latch stays down, game gets 0!
    assert_eq!(p.analog_triggers([0.0, 1.0]), 0, "still-held R2 at 1.0 must not leak after focus loss");
    assert_eq!(p.analog_triggers([0.0, 0.8]), 0, "still-held R2 at 0.8 must not leak after focus loss");
    assert_eq!(p.analog_triggers([0.0, 0.5]), 0, "still-held R2 at 0.5 boundary must not leak");
    // Release below 0.5 clears suppression; subsequent fresh pull > 0.75 passes to the game normally.
    assert_eq!(p.analog_triggers([0.0, 0.49]), 0);
    assert_eq!(p.analog_triggers([0.0, 0.8]), 1 << 13, "fresh R2 pull after real release reaches game");
    assert_eq!(p.analog_triggers([0.0, 0.0]), 0);

    // 2. Select + analog R2 -> pause(true) -> pause(false) while still holding R2 -> never leaks!
    p.key(14, 109, true, 200);
    assert_eq!(p.analog_triggers([0.0, 1.0]), 0);
    assert!(p.speed.ff_on);
    p.pause(true);
    assert_eq!(p.analog_triggers([0.0, 1.0]), 0);
    p.pause(false);
    assert_eq!(p.analog_triggers([0.0, 1.0]), 0, "held R2 across pause/resume must stay suppressed");
    assert_eq!(p.analog_triggers([0.0, 0.6]), 0, "held R2 at 0.6 across pause/resume must stay suppressed");
    assert_eq!(p.analog_triggers([0.0, 0.2]), 0, "release below 0.5 lifts suppression");
    assert_eq!(p.analog_triggers([0.0, 0.9]), 1 << 13, "fresh R2 pull after release reaches game");
    assert_eq!(p.analog_triggers([0.0, 0.0]), 0);

    // 3. Releasing R2 WHILE paused lifts suppression immediately so a fresh pull after resume works.
    p.key(14, 109, true, 300);
    assert_eq!(p.analog_triggers([0.0, 1.0]), 0);
    p.pause(true);
    assert_eq!(p.analog_triggers([0.0, 0.0]), 0, "R2 physically released while paused");
    p.pause(false);
    assert_eq!(p.analog_triggers([0.0, 0.9]), 1 << 13, "fresh R2 after releasing during pause reaches game");
    assert_eq!(p.analog_triggers([0.0, 0.0]), 0);

    // 4. Single-button R2 held -> pause -> rebind to Off while still holding R2 -> resume: still suppressed until < 0.5!
    p.speed.set_config(HotkeyConfig { ff_trigger: FfTrigger::R2, ff_mode: FfMode::Hold, rw_trigger: RwTrigger::Off });
    assert_eq!(p.analog_triggers([0.0, 1.0]), 0);
    assert!(p.speed.ff_on);
    p.pause(true);
    p.speed.set_config(HotkeyConfig { ff_trigger: FfTrigger::Off, ff_mode: FfMode::Toggle, rw_trigger: RwTrigger::Off });
    p.pause(false);
    assert_eq!(p.analog_triggers([0.0, 1.0]), 0, "previously bound R2 still held after rebind to Off must stay suppressed");
    assert_eq!(p.analog_triggers([0.0, 0.1]), 0);
    assert_eq!(p.analog_triggers([0.0, 0.9]), 1 << 13);
    assert_eq!(p.analog_triggers([0.0, 0.0]), 0);

    // 5. Select + analog L2 -> focus loss -> L2 stays suppressed until < 0.5; controller disconnect resets cleanly.
    p.speed.set_config(HotkeyConfig { ff_trigger: FfTrigger::SelectR2, ff_mode: FfMode::Hold, rw_trigger: RwTrigger::SelectL2 });
    p.key(14, 109, true, 400);
    assert_eq!(p.analog_triggers([1.0, 0.0]), 0);
    assert!(p.speed.rewind_held());
    p.focus_lost();
    assert!(!p.speed.rewind_held());
    assert_eq!(p.analog_triggers([0.9, 0.0]), 0, "still-held L2 must not leak bit 12 after focus loss");
    p.controller_disconnect();
    assert_eq!(p.analog_triggers([0.9, 0.0]), 1 << 12, "new controller after disconnect starts fresh");
}

/// L2 alone for fast-forward and Select + L2 for rewind: the chord rewinds and leaves fast-forward alone, as on Linux.
#[test]
fn a_select_chord_wins_over_the_single_button_inside_it() {
    use crate::android_hotkeys::{FfMode, FfTrigger, HotkeyConfig, RwTrigger};
    for mode in [FfMode::Toggle, FfMode::Hold] {
        let mut s = Speed::default();
        s.set_config(HotkeyConfig { ff_trigger: FfTrigger::L2, ff_mode: mode, rw_trigger: RwTrigger::SelectL2 });
        s.in_game_key(5, 109, true, 100);
        s.in_game_key(5, 104, true, 110);
        assert!(s.rewind_held() && !s.ff_on, "{mode:?}");
    }
}
