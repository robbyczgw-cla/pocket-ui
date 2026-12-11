//! Android's player runs fast-forward and rewind with Linux's code (`play_speed`, `hotkeys`, `rewind`): its glue, tested here.
#[path = "../android/player/src/player_speed.rs"]
mod player_speed;

use player_speed::{Outcome, Speed, BACK_DEDUPE_WINDOW_MS, BACK_KEY, HOME_KEY};

/// Faithful GL-thread simulation of `PlayerActivity` + `Player` pause/back/chord routing.
#[derive(Default)]
struct SimPlayer {
    speed: Speed,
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
        }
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
