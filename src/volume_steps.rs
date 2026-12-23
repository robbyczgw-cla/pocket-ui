//! The steps of Android's media volume (`AudioManager`, STREAM_MUSIC) and the shared sub-floor night volume steps,
//! shared by the handheld view's Quick settings row (`android_controls`, `quick`), Linux/Brick controls, and the
//! device's volume keys in the Android player: Android has few steps (15 is usual, some devices 25 or 7), so a 5 %
//! press must still move at least one of them (`index_for`). Below the lowest audible hardware step (step 1 on
//! Android, 5 % on Linux/Brick), three fine software-attenuation night steps (`NIGHT_GAINS`: 50 %, 25 %, 10 %) keep
//! late-night play gentle before reaching silence (0 / Muted); they apply to pocket-ui's own player (`audio`) and
//! UI sounds (`ui_sound`), while external Android standalone emulators manage their own mixers. With START or HOME
//! held the player's keys move the brightness instead (`key_moves`, `brightness_key_step`), as on Linux. Pure rounding
//! and step math, so host tests cover it; who asks Android is the caller's.

use std::path::{Path, PathBuf};

/// Sub-floor software attenuation steps below the lowest audible hardware volume step.
pub const NIGHT_STEPS: u8 = 3;
/// Linear PCM gain for each night step: 0 = full hardware step (100 %), 1 = 50 %, 2 = 25 %, 3 = 10 %.
pub const NIGHT_GAINS: [f32; NIGHT_STEPS as usize + 1] = [1.0, 0.50, 0.25, 0.10];
/// Display percentages shown for each night step (step 0 = normal).
pub const NIGHT_PERCENTS: [u8; NIGHT_STEPS as usize + 1] = [100, 50, 25, 10];
/// Lowest audible hardware volume percent on Linux and Brick (matches `system_ctl::STEP`).
pub const LINUX_FLOOR: u8 = 5;
/// Small file persisting the active night volume step across shelf and player processes.
pub const NIGHT_VOLUME_FILE: &str = "night-volume";

/// Linear PCM gain (0.0..=1.0) for night volume step `step` (0 = 1.0, 1 = 0.50, 2 = 0.25, 3 = 0.10).
pub fn night_gain(step: u8) -> f32 {
    NIGHT_GAINS[step.min(NIGHT_STEPS) as usize]
}

/// Level label shown on the OSD and volume rows while in sub-floor night steps (e.g. "Night 50%"), or `None` at step 0.
pub fn night_label(step: u8) -> Option<String> {
    (step > 0).then(|| format!("Night {}%", NIGHT_PERCENTS[step.min(NIGHT_STEPS) as usize]))
}

/// Bar fill fraction (strictly > 0.0, below normal 5 %) for night steps so the level bar stays distinct from Muted (0.0).
pub fn night_frac(step: u8) -> f32 {
    if step == 0 { 0.0 } else { 0.05 * night_gain(step) }
}

/// Shared directory for `NIGHT_VOLUME_FILE`: on Android's handheld view (`<files>/handheld`), use `<files>` so the
/// shelf process and the `:player` process share one file; everywhere else `data_dir` itself is shared.
pub fn night_volume_dir(data_dir: &Path) -> PathBuf {
    #[cfg(target_os = "android")]
    if data_dir.file_name().is_some_and(|n| n == "handheld") {
        if let Some(parent) = data_dir.parent() {
            return parent.to_path_buf();
        }
    }
    data_dir.to_path_buf()
}

/// Parses a persisted night volume step; missing, empty, invalid, or out-of-range contents fall back to 0 (normal).
pub fn parse_night_step(text: &str) -> u8 {
    text.trim().parse::<u8>().ok().filter(|&s| s <= NIGHT_STEPS).unwrap_or(0)
}

/// Loads the persisted night volume step from `dir` (0 when absent or unreadable).
pub fn load_night_step(dir: &Path) -> u8 {
    let path = dir.join(NIGHT_VOLUME_FILE);
    std::fs::read_to_string(&path).ok().map_or(0, |s| parse_night_step(&s))
}

/// Persists the active night volume step in `dir` (removes the file when 0 so normal volume leaves no extra file).
pub fn save_night_step(dir: &Path, step: u8) {
    let step = step.min(NIGHT_STEPS);
    let path = dir.join(NIGHT_VOLUME_FILE);
    if step == 0 {
        if path.exists() && std::fs::remove_file(&path).is_err() {
            let _ = crate::fsutil::write_atomic(&path, b"0");
        }
        return;
    }
    let _ = crate::fsutil::write_atomic(&path, step.to_string().as_bytes());
}

/// Whether sub-floor software night volume steps (50 %, 25 %, 10 % below the lowest hardware step) are allowed on
/// `model` over audio output `route`.
///
/// On ROCKNIX H700 handhelds, the built-in speaker amplifier's noise floor under PipeWire sits above the sub-5 %
/// software steps, leaving only hiss; built-in speaker playback therefore steps directly between 5 % and 0 % (Muted)
/// so the amplifier powers down cleanly. On BaseOS H700 (`baseos_host()`), direct ALSA avoids PipeWire's noise
/// floor so all three sub-5 % night steps work cleanly on every output. Headphones (wired 3.5 mm, Bluetooth, USB),
/// external HDMI displays, and all non-H700 handhelds keep all three night steps unchanged.
#[cfg(any(target_os = "linux", target_os = "emscripten", all(target_os = "android", feature = "handheld")))]
pub fn allow_subfloor_night_steps(
    model: Option<crate::device::Model>,
    route: crate::audio_route::RouteKind,
) -> bool {
    allow_subfloor_night_steps_for(model, route, crate::device::baseos_host())
}

/// Pure host-aware check behind [`allow_subfloor_night_steps`].
#[cfg(any(target_os = "linux", target_os = "emscripten", all(target_os = "android", feature = "handheld")))]
pub fn allow_subfloor_night_steps_for(
    model: Option<crate::device::Model>,
    route: crate::audio_route::RouteKind,
    baseos: bool,
) -> bool {
    if baseos {
        return true;
    }
    if model.is_some_and(crate::device::Model::is_h700) {
        !matches!(route, crate::audio_route::RouteKind::Speaker | crate::audio_route::RouteKind::Unknown)
    } else {
        true
    }
}

/// Loads the persisted night volume step from `dir` and clears it to 0 (removing the file) if `model` + `route`
/// disallows sub-floor night steps (such as a ROCKNIX H700 booting or returning to its built-in speaker after headphones).
#[cfg(any(target_os = "linux", target_os = "emscripten", all(target_os = "android", feature = "handheld")))]
pub fn reconcile_night_volume(
    dir: &Path,
    model: Option<crate::device::Model>,
    route: crate::audio_route::RouteKind,
) -> u8 {
    reconcile_night_volume_for(dir, model, route, crate::device::baseos_host())
}

/// Pure host-aware check behind [`reconcile_night_volume`].
#[cfg(any(target_os = "linux", target_os = "emscripten", all(target_os = "android", feature = "handheld")))]
pub fn reconcile_night_volume_for(
    dir: &Path,
    model: Option<crate::device::Model>,
    route: crate::audio_route::RouteKind,
    baseos: bool,
) -> u8 {
    let saved = load_night_step(dir);
    if saved > 0 && !allow_subfloor_night_steps_for(model, route, baseos) {
        save_night_step(dir, 0);
        0
    } else {
        saved
    }
}

/// Reconciles a stored night step against Android's live hardware levels: active only on unmuted hardware step 1.
pub fn reconcile_android_night(now: Levels, night: u8) -> u8 {
    if !now.muted && now.index == 1 { night.min(NIGHT_STEPS) } else { 0 }
}

/// Reconciles a stored night step against a Linux/Brick percentage: active only when sub-floor night steps are
/// allowed (`allow_subfloor_night_steps`) and the sink is unmuted at `1..=LINUX_FLOOR`.
pub fn reconcile_percent_night(pct: u8, muted: bool, night: u8, allow_night: bool) -> u8 {
    if allow_night && !muted && (1..=LINUX_FLOOR).contains(&pct) { night.min(NIGHT_STEPS) } else { 0 }
}

/// One press of Vol+/Vol- on Android with seamless sub-floor night steps between hardware step 1 and silence (0):
/// down: `2 -> 1 (100%) -> 1 (Night 50%) -> 1 (Night 25%) -> 1 (Night 10%) -> 0 (Muted)`,
/// up:   `0 (Muted) -> 1 (Night 10%) -> 1 (Night 25%) -> 1 (Night 50%) -> 1 (100%) -> 2`.
pub fn step_android_with_night(now: Levels, night: u8, up: bool) -> (Levels, u8) {
    let night = reconcile_android_night(now, night);
    if up {
        if now.muted || now.index == 0 {
            let index = 1u32.min(now.max);
            return (Levels { index, max: now.max, muted: false }, if index == 1 { NIGHT_STEPS } else { 0 });
        }
        if now.index == 1 && night > 0 {
            return (Levels { index: 1, max: now.max, muted: false }, night - 1);
        }
        return (key_step(now, true), 0);
    }
    if now.muted || now.index == 0 {
        return (Levels { index: 0, max: now.max, muted: now.muted }, 0);
    }
    if now.index == 1 {
        if night < NIGHT_STEPS {
            return (Levels { index: 1, max: now.max, muted: false }, night + 1);
        }
        return (Levels { index: 0, max: now.max, muted: false }, 0);
    }
    (key_step(now, false), 0)
}

/// One step of a Linux/Brick percentage volume (`dir` +1 louder, -1 quieter) with seamless sub-floor night steps
/// between `LINUX_FLOOR` (5 %) and silence (0 %); respects Kids mode `cap`, `fine` stepping, and `allow_night`
/// (`allow_subfloor_night_steps`). When `allow_night` is `false` (H700 built-in speaker), stepping down from 5 %
/// goes directly to 0 % (Muted) and stepping up from 0 % goes directly to 5 % with night step 0.
pub fn step_percent_with_night(
    pct: u8,
    night: u8,
    dir: i32,
    fine: bool,
    cap: u8,
    allow_night: bool,
    step_fn: fn(u8, i32, bool) -> u8,
) -> (u8, u8) {
    let pct = pct.min(100);
    let cap = cap.min(100);
    if !allow_night {
        let next = match dir.signum() {
            1 => if cap == 0 { 0 } else { step_fn(pct, 1, fine).min(cap) },
            -1 => if pct == 0 { 0 } else { step_fn(pct, -1, fine).min(cap) },
            _ => pct.min(cap),
        };
        return (next, 0);
    }
    let floor = LINUX_FLOOR.min(cap);
    let night = if (1..=LINUX_FLOOR).contains(&pct) && pct <= cap { night.min(NIGHT_STEPS) } else { 0 };
    match dir.signum() {
        1 => {
            if cap == 0 {
                return (0, 0);
            }
            if pct == 0 {
                return (floor, if floor > 0 { NIGHT_STEPS } else { 0 });
            }
            if pct <= LINUX_FLOOR && night > 0 {
                return (pct, night - 1);
            }
            (step_fn(pct, 1, fine).min(cap), 0)
        }
        -1 => {
            if pct == 0 {
                return (0, 0);
            }
            if pct <= LINUX_FLOOR && floor > 0 {
                if night < NIGHT_STEPS {
                    return (pct, night + 1);
                }
                return (0, 0);
            }
            (step_fn(pct, -1, fine).min(cap), 0)
        }
        _ => (pct.min(cap), night),
    }
}

/// What the Activity said for the media volume: "index,max,muted", for example "7,15,false".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Levels {
    pub index: u32,
    pub max: u32,
    pub muted: bool,
}

impl Levels {
    /// Anything unreadable, or a device with no volume steps (`max` 0), is nothing known: the row is not shown then.
    pub fn parse(line: &str) -> Option<Levels> {
        let mut parts = line.trim().split(',').map(str::trim);
        let index = parts.next()?.parse::<u32>().ok()?;
        let max = parts.next()?.parse::<u32>().ok().filter(|m| *m > 0)?;
        let muted = parts.next().is_some_and(|m| m == "true");
        Some(Levels { index: index.min(max), max, muted })
    }

    /// The row's figure: the step's share of the whole, rounded to the nearest percent (7 of 15 is 47).
    pub fn percent(&self) -> u8 {
        ((self.index * 100 + self.max / 2) / self.max).min(100) as u8
    }
}

/// The step to set for the wish `pct` when the volume stands at `now`: the nearest step; on a device with fewer than twelve
/// steps never the same one while the wish differs from where it stands (7 steps: 5 % is a third of a step; the key still
/// has to move). Louder wishes go up,
/// quieter ones down, by at least one step; 0 % is step 0 and 100 % the last.
pub fn index_for(pct: u8, now: Levels) -> u32 {
    let pct = u32::from(pct.min(100));
    let target = ((pct * now.max + 50) / 100).min(now.max);
    // From twelve steps up a 5 % press rounds to the next step by itself, and the row's own count (it adds 5 % to what it showed
    // a moment ago) stays within a step of Android's: no extra step, so no snapping when the row reads Android again.
    if now.max >= 12 {
        return target;
    }
    let shown = u32::from(now.percent());
    match pct.cmp(&shown) {
        std::cmp::Ordering::Greater if target <= now.index => (now.index + 1).min(now.max),
        std::cmp::Ordering::Less if target >= now.index => now.index.saturating_sub(1),
        _ => target,
    }
}

/// The step one press of the device's volume key makes in a game (the Android player): the quick settings' 5 % press
/// (`quick.rs` STEP) from where Android stands, through `index_for`, so it moves at least one of Android's steps and never
/// skips one. Returns the levels after it; the player shows them in pocket-ui's level bar instead of Android's panel.
pub fn key_step(now: Levels, up: bool) -> Levels {
    let shown = now.percent();
    let wish = if up { shown.saturating_add(5).min(100) } else { shown.saturating_sub(5) };
    Levels { index: index_for(wish, now), ..now }
}

/// What a volume key moves with START and HOME as they are held: the brightness, as Linux's combos do
/// (`quick::Sys::mode_for_volume_key`), else the media volume. Android's player decides it in Java (`VolumeCombo`, the same rule).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyMoves {
    Volume,
    Brightness,
}

pub fn key_moves(start_held: bool, home_held: bool) -> KeyMoves {
    if start_held || home_held { KeyMoves::Brightness } else { KeyMoves::Volume }
}

/// One press on the brightness: the quick settings' step (`system_ctl::STEP`), never under their floor
/// (`system_ctl::MIN_BRIGHTNESS`: a black screen can't be undone with a pad). The player has no `system_ctl`.
pub const BRIGHTNESS_STEP: u8 = 5;
pub const BRIGHTNESS_FLOOR: u8 = 5;

pub fn brightness_key_step(now: u8, up: bool) -> u8 {
    let now = now.clamp(BRIGHTNESS_FLOOR, 100);
    if up { now.saturating_add(BRIGHTNESS_STEP).min(100) } else { now.saturating_sub(BRIGHTNESS_STEP).max(BRIGHTNESS_FLOOR) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// START + Vol in an Android game (29.11.2026): Linux's START + Vol (and HOME + Vol) is the brightness everywhere
    /// (`quick::Sys::mode_for_volume_key`), Android's player only ever stepped the volume, so the brightness chosen on the shelf
    /// could not be changed in a game. No test compared the player's volume keys with Linux's combos. The player's keys move
    /// what Linux's move, by the same step and floor, and the shelf gets the level back.
    #[test]
    fn start_or_home_with_a_volume_key_is_the_brightness_in_android_s_player() {
        assert_eq!(key_moves(false, false), KeyMoves::Volume, "Vol alone: the volume");
        assert_eq!(key_moves(true, false), KeyMoves::Brightness, "START + Vol");
        assert_eq!(key_moves(false, true), KeyMoves::Brightness, "HOME + Vol");
        assert_eq!((BRIGHTNESS_STEP, BRIGHTNESS_FLOOR), (crate::system_ctl::STEP, crate::system_ctl::MIN_BRIGHTNESS), "Linux's step and floor");
        assert_eq!(brightness_key_step(50, true), 55);
        assert_eq!(brightness_key_step(50, false), 45);
        assert_eq!(brightness_key_step(98, true), 100, "never above 100");
        assert_eq!(brightness_key_step(7, false), BRIGHTNESS_FLOOR, "never a black screen");
        assert_eq!(brightness_key_step(0, true), 10, "an unreadable 0 starts at the floor");
    }

    fn at(index: u32, max: u32) -> Levels {
        Levels { index, max, muted: false }
    }

    #[test]
    fn the_row_shows_the_nearest_percent() {
        assert_eq!(at(0, 15).percent(), 0);
        assert_eq!(at(7, 15).percent(), 47);
        assert_eq!(at(15, 15).percent(), 100);
        assert_eq!(at(1, 7).percent(), 14);
        assert_eq!(at(50, 100).percent(), 50);
    }

    #[test]
    fn every_press_of_the_row_moves_the_volume_one_step_at_least_and_never_skips() {
        // Whatever Android's number of steps: from the bottom to the top every press moves it, it arrives within as many
        // presses as there are steps, and no press moves it by more than 5 % and a step and a half (no skipped step).
        for max in [3u32, 7, 10, 11, 12, 14, 15, 16, 25, 30, 100] {
            let mut now = at(0, max);
            let mut presses = 0;
            while now.index < max {
                let wish = (now.percent() + 5).min(100);
                let to = index_for(wish, now);
                assert!(to > now.index, "max {max}: press up from {} did not move (wish {wish})", now.index);
                let by = to - now.index;
                assert!(f64::from(by) <= f64::from(max) * 0.05 + 1.5, "max {max}: jumped {by} steps from {}", now.index);
                now = at(to, max);
                presses += 1;
                assert!(presses <= max + 1, "max {max}: never arrives");
            }
            while now.index > 0 {
                let wish = now.percent().saturating_sub(5);
                let to = index_for(wish, now);
                assert!(to < now.index, "max {max}: press down from {} did not move (wish {wish})", now.index);
                now = at(to, max);
            }
        }
    }


    #[test]
    fn a_volume_key_in_a_game_moves_one_step_each_press_from_silent_to_full_and_back() {
        // The player's Vol+ / Vol-: every press is heard (one of Android's steps at least), the ends stay the ends, and the
        // level bar shows where it went.
        for max in [7u32, 15, 25] {
            let mut now = at(0, max);
            let mut presses = 0;
            while now.index < max {
                let next = key_step(now, true);
                assert!(next.index > now.index, "max {max}: Vol+ from {} did nothing", now.index);
                now = next;
                presses += 1;
                assert!(presses <= max, "max {max}: Vol+ never reaches the top");
            }
            assert_eq!(key_step(now, true), now, "max {max}: Vol+ at the top stays there");
            while now.index > 0 {
                let next = key_step(now, false);
                assert!(next.index < now.index, "max {max}: Vol- from {} did nothing", now.index);
                now = next;
            }
            assert_eq!(key_step(now, false).percent(), 0, "max {max}: Vol- at the bottom is silent");
        }
    }


    #[test]
    fn the_ends_are_the_ends_and_a_wish_that_is_where_it_stands_changes_nothing() {
        assert_eq!(index_for(100, at(14, 15)), 15);
        assert_eq!(index_for(0, at(1, 15)), 0);
        assert_eq!(index_for(100, at(15, 15)), 15, "already at the top");
        assert_eq!(index_for(0, at(0, 15)), 0, "already silent");
        assert_eq!(index_for(47, at(7, 15)), 7, "the wish is what it shows");
        assert_eq!(index_for(60, at(0, 15)), 9, "a big wish (a jump) goes to its own step");
        assert_eq!(index_for(30, at(15, 15)), 5);
    }


    #[test]
    fn the_rows_own_count_stays_within_a_step_of_androids() {
        // The row adds 5 % to what it showed a moment ago while Android moves its steps: three quick presses from 7 % on a
        // 15-step device must not leave Android a whole step ahead of the row (it used to: 22 % shown, 27 % real).
        let mut shown = 7u32;
        let mut real = at(1, 15);
        for _ in 0..3 {
            shown += 5;
            real = at(index_for(shown as u8, real), 15);
        }
        assert!((i64::from(real.percent()) - i64::from(shown)).abs() <= 4, "row {shown} %, Android {} %", real.percent());
    }

    #[test]
    fn night_volume_steps_smoothly_below_android_step_1_and_wakes_gently() {
        for max in [7u32, 15, 25] {
            // Down from step 2 -> step 1 full -> Night 50% -> Night 25% -> Night 10% -> Muted (step 0).
            let (lv, n) = step_android_with_night(at(2, max), 0, false);
            assert_eq!((lv.index, n), (1, 0), "max {max}: 2 -> 1 full");
            let (lv, n) = step_android_with_night(lv, n, false);
            assert_eq!((lv.index, n), (1, 1), "max {max}: 1 full -> Night 50%");
            assert_eq!((night_gain(n), night_label(n).as_deref()), (0.50, Some("Night 50%")));
            let (lv, n) = step_android_with_night(lv, n, false);
            assert_eq!((lv.index, n), (1, 2), "max {max}: Night 50% -> Night 25%");
            assert_eq!((night_gain(n), night_label(n).as_deref()), (0.25, Some("Night 25%")));
            let (lv, n) = step_android_with_night(lv, n, false);
            assert_eq!((lv.index, n), (1, 3), "max {max}: Night 25% -> Night 10%");
            assert_eq!((night_gain(n), night_label(n).as_deref()), (0.10, Some("Night 10%")));
            let (lv, n) = step_android_with_night(lv, n, false);
            assert_eq!((lv.index, n), (0, 0), "max {max}: Night 10% -> Muted");
            assert_eq!(step_android_with_night(lv, n, false), (lv, 0), "max {max}: muted stays muted");

            // Up from Muted -> wakes gently at Night 10% -> 25% -> 50% -> step 1 full -> step 2.
            let (lv, n) = step_android_with_night(at(0, max), 0, true);
            assert_eq!((lv.index, n), (1, 3), "max {max}: wake gently into Night 10%");
            let (lv, n) = step_android_with_night(lv, n, true);
            assert_eq!((lv.index, n), (1, 2), "max {max}: Night 10% -> Night 25%");
            let (lv, n) = step_android_with_night(lv, n, true);
            assert_eq!((lv.index, n), (1, 1), "max {max}: Night 25% -> Night 50%");
            let (lv, n) = step_android_with_night(lv, n, true);
            assert_eq!((lv.index, n), (1, 0), "max {max}: Night 50% -> step 1 full");
            let (lv, n) = step_android_with_night(lv, n, true);
            assert_eq!((lv.index, n), (2, 0), "max {max}: step 1 full -> step 2");

            // External move off step 1 or mute clears any stale night step.
            assert_eq!(reconcile_android_night(at(1, max), 2), 2);
            assert_eq!(reconcile_android_night(Levels { index: 1, max, muted: true }, 2), 0);
            assert_eq!(reconcile_android_night(at(0, max), 2), 0);
            assert_eq!(reconcile_android_night(at(2, max), 2), 0);
        }
    }

    #[test]
    fn night_volume_steps_smoothly_below_linux_floor_and_respects_kids_cap() {
        let step_fn = |cur: u8, dir: i32, fine: bool| -> u8 {
            let delta = if fine { 1 } else { 5 };
            if dir >= 0 { cur.saturating_add(delta).min(100) } else { cur.saturating_sub(delta) }
        };
        let (p, n) = step_percent_with_night(10, 0, -1, false, 100, true, step_fn);
        assert_eq!((p, n), (5, 0));
        let (p, n) = step_percent_with_night(p, n, -1, false, 100, true, step_fn);
        assert_eq!((p, n), (5, 1));
        let (p, n) = step_percent_with_night(p, n, -1, false, 100, true, step_fn);
        assert_eq!((p, n), (5, 2));
        let (p, n) = step_percent_with_night(p, n, -1, false, 100, true, step_fn);
        assert_eq!((p, n), (5, 3));
        let (p, n) = step_percent_with_night(p, n, -1, false, 100, true, step_fn);
        assert_eq!((p, n), (0, 0));
        // Gentle wake from 0% -> 5% at Night 10%, then 25%, 50%, 5% full, 10%.
        let (p, n) = step_percent_with_night(0, 0, 1, false, 100, true, step_fn);
        assert_eq!((p, n), (5, 3));
        let (p, n) = step_percent_with_night(p, n, 1, false, 100, true, step_fn);
        assert_eq!((p, n), (5, 2));
        let (p, n) = step_percent_with_night(p, n, 1, false, 100, true, step_fn);
        assert_eq!((p, n), (5, 1));
        let (p, n) = step_percent_with_night(p, n, 1, false, 100, true, step_fn);
        assert_eq!((p, n), (5, 0));
        let (p, n) = step_percent_with_night(p, n, 1, false, 100, true, step_fn);
        assert_eq!((p, n), (10, 0));
        // Kids cap of 0 keeps audio muted.
        assert_eq!(step_percent_with_night(0, 0, 1, false, 0, true, step_fn), (0, 0));
        // External volume > floor or muted clears stale night step.
        assert_eq!(reconcile_percent_night(5, false, 2, true), 2);
        assert_eq!(reconcile_percent_night(5, true, 2, true), 0);
        assert_eq!(reconcile_percent_night(0, false, 2, true), 0);
        assert_eq!(reconcile_percent_night(15, false, 2, true), 0);
        // Night bar fractions stay strictly positive and decreasing, distinct from muted 0.0.
        assert!(night_frac(1) > night_frac(2) && night_frac(2) > night_frac(3) && night_frac(3) > 0.0);
        assert_eq!(night_frac(0), 0.0);
    }

    #[cfg(any(target_os = "linux", target_os = "emscripten", all(target_os = "android", feature = "handheld")))]
    #[test]
    fn h700_speaker_disables_subfloor_night_steps_while_headphones_and_other_devices_keep_them() {
        use crate::audio_route::RouteKind;
        use crate::device::{Model, H700_BOARDS, RK3566_BOARDS};

        let step_fn = |cur: u8, dir: i32, fine: bool| -> u8 {
            let delta = if fine { 1 } else { 5 };
            if dir >= 0 { cur.saturating_add(delta).min(100) } else { cur.saturating_sub(delta) }
        };

        // Every H700 board (including RG40XX V) skips sub-floor night steps on built-in speaker and unknown route,
        // while keeping all three night steps on wired, Bluetooth, USB headphones and HDMI.
        let rg40xxv = H700_BOARDS.iter().find(|b| b.key == "rg40xx-v").expect("RG40XX V board row");
        for board in H700_BOARDS.iter() {
            let model = Some(Model::H700(board));
            assert!(!allow_subfloor_night_steps(model, RouteKind::Speaker), "{}: built-in speaker", board.key);
            assert!(!allow_subfloor_night_steps(model, RouteKind::Unknown), "{}: unknown route", board.key);
            for route in [
                RouteKind::WiredHeadphones,
                RouteKind::BluetoothHeadphones,
                RouteKind::UsbHeadphones,
                RouteKind::ExternalDisplay,
            ] {
                assert!(allow_subfloor_night_steps(model, route), "{}: {route:?} keeps night steps", board.key);
            }
        }

        // H700 Speaker: 5% -> down -> 0% (night=0), 0% -> up -> 5% (night=0), stale night=2 cleared to 0.
        let allow_speaker = allow_subfloor_night_steps(Some(Model::H700(rg40xxv)), RouteKind::Speaker);
        assert!(!allow_speaker);
        assert_eq!(step_percent_with_night(5, 0, -1, false, 100, allow_speaker, step_fn), (0, 0));
        assert_eq!(step_percent_with_night(0, 0, 1, false, 100, allow_speaker, step_fn), (5, 0));
        assert_eq!(step_percent_with_night(5, 2, -1, false, 100, allow_speaker, step_fn), (0, 0));
        assert_eq!(step_percent_with_night(5, 2, 1, false, 100, allow_speaker, step_fn), (10, 0));
        assert_eq!(step_percent_with_night(0, 0, 1, false, 0, allow_speaker, step_fn), (0, 0));
        assert_eq!(reconcile_percent_night(5, false, 2, allow_speaker), 0);
        assert_eq!(reconcile_percent_night(5, false, 3, allow_speaker), 0);

        // H700 Headphones (wired, Bluetooth, USB): all 3 night steps remain active.
        for route in [RouteKind::WiredHeadphones, RouteKind::BluetoothHeadphones, RouteKind::UsbHeadphones] {
            let allow = allow_subfloor_night_steps(Some(Model::H700(rg40xxv)), route);
            assert!(allow, "H700 {route:?} must allow night steps");
            assert_eq!(step_percent_with_night(5, 0, -1, false, 100, allow, step_fn), (5, 1));
            assert_eq!(step_percent_with_night(5, 1, -1, false, 100, allow, step_fn), (5, 2));
            assert_eq!(step_percent_with_night(5, 2, -1, false, 100, allow, step_fn), (5, 3));
            assert_eq!(step_percent_with_night(5, 3, -1, false, 100, allow, step_fn), (0, 0));
            assert_eq!(step_percent_with_night(0, 0, 1, false, 100, allow, step_fn), (5, 3));
            assert_eq!(reconcile_percent_night(5, false, 2, allow), 2);
        }

        // Non-H700 handhelds (Mini V2, Odin 2, RK3566, Brick, generic/Android) keep all 3 night steps on Speaker.
        #[allow(unused_mut)]
        let mut non_h700 = vec![
            None,
            Some(Model::MiniV2),
            Some(Model::Odin2),
            Some(Model::Rk3566(&RK3566_BOARDS[0])),
        ];
        #[cfg(feature = "brick")]
        non_h700.push(Some(Model::Brick(crate::brick_profile::Board::Brick)));
        for model in non_h700 {
            let allow = allow_subfloor_night_steps(model, RouteKind::Speaker);
            assert!(allow, "{model:?} speaker must keep night volume steps");
            assert_eq!(step_percent_with_night(5, 0, -1, false, 100, allow, step_fn), (5, 1));
            assert_eq!(step_percent_with_night(0, 0, 1, false, 100, allow, step_fn), (5, 3));
            assert_eq!(reconcile_percent_night(5, false, 2, allow), 2);
        }

        // Persisted night-volume file is cleared on H700 Speaker, preserved on H700 Headphones and Mini V2 Speaker.
        let dir = crate::testutil::TestDir::new("night-vol-h700");
        save_night_step(&dir, 2);
        assert_eq!(reconcile_night_volume(&dir, Some(Model::H700(rg40xxv)), RouteKind::WiredHeadphones), 2);
        assert_eq!(load_night_step(&dir), 2);
        assert_eq!(reconcile_night_volume(&dir, Some(Model::MiniV2), RouteKind::Speaker), 2);
        assert_eq!(load_night_step(&dir), 2);
        assert_eq!(reconcile_night_volume(&dir, Some(Model::H700(rg40xxv)), RouteKind::Speaker), 0);
        assert_eq!(load_night_step(&dir), 0);
        assert!(!dir.join(NIGHT_VOLUME_FILE).exists());

        // On BaseOS H700 (direct ALSA without PipeWire floor), all 3 sub-floor night steps are enabled on Speaker & Unknown,
        // while ROCKNIX H700 (baseos = false) stays disabled.
        for board in H700_BOARDS.iter() {
            let model = Some(Model::H700(board));
            for route in [RouteKind::Speaker, RouteKind::Unknown, RouteKind::WiredHeadphones, RouteKind::ExternalDisplay] {
                assert!(allow_subfloor_night_steps_for(model, route, true), "BaseOS {}: {route:?} must allow night steps", board.key);
            }
            assert!(!allow_subfloor_night_steps_for(model, RouteKind::Speaker, false), "ROCKNIX {}: speaker stays off", board.key);
            assert!(!allow_subfloor_night_steps_for(model, RouteKind::Unknown, false), "ROCKNIX {}: unknown stays off", board.key);
        }
        let allow_baseos_spk = allow_subfloor_night_steps_for(Some(Model::H700(rg40xxv)), RouteKind::Speaker, true);
        assert!(allow_baseos_spk);
        assert_eq!(step_percent_with_night(5, 0, -1, false, 100, allow_baseos_spk, step_fn), (5, 1));
        assert_eq!(step_percent_with_night(5, 1, -1, false, 100, allow_baseos_spk, step_fn), (5, 2));
        assert_eq!(step_percent_with_night(5, 2, -1, false, 100, allow_baseos_spk, step_fn), (5, 3));
        assert_eq!(step_percent_with_night(5, 3, -1, false, 100, allow_baseos_spk, step_fn), (0, 0));
        assert_eq!(step_percent_with_night(0, 0, 1, false, 100, allow_baseos_spk, step_fn), (5, 3));
        save_night_step(&dir, 3);
        assert_eq!(reconcile_night_volume_for(&dir, Some(Model::H700(rg40xxv)), RouteKind::Speaker, true), 3);
        assert_eq!(load_night_step(&dir), 3, "BaseOS H700 speaker preserves persisted night step");
        assert_eq!(reconcile_night_volume_for(&dir, Some(Model::H700(rg40xxv)), RouteKind::Speaker, false), 0);
        assert_eq!(load_night_step(&dir), 0, "ROCKNIX H700 speaker still clears persisted night step");
    }

    #[test]
    fn night_volume_file_faults_and_roundtrip() {
        let dir = crate::testutil::TestDir::new("night-vol");
        let path = dir.join(NIGHT_VOLUME_FILE);
        // Missing file -> 0.
        assert_eq!(load_night_step(&dir), 0);
        // Empty, truncated, out-of-range, and invalid UTF-8 bytes -> 0 (never panics).
        for bad in [&b""[..], b"   \n", b"4\n", b"99", b"-1", b"abc", &[0xff, 0xfe, 0x00]] {
            std::fs::write(&path, bad).unwrap();
            assert_eq!(load_night_step(&dir), 0, "bad input {bad:?} must default to 0");
        }
        // Valid steps roundtrip cleanly, and step 0 removes the file.
        for step in 1..=NIGHT_STEPS {
            save_night_step(&dir, step);
            assert_eq!(load_night_step(&dir), step);
        }
        save_night_step(&dir, 0);
        assert!(!path.exists(), "step 0 removes the night-volume file");
        assert_eq!(load_night_step(&dir), 0);
    }
}
