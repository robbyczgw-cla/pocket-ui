//! The steps of Android's media volume (`AudioManager`, STREAM_MUSIC), shared by the handheld view's Quick settings row
//! (`android_controls`) and the device's volume keys in the Android player: Android has few steps (15 is usual, some
//! devices 25 or 7), so a 5 % press must still move at least one of them (`index_for`). With START or HOME held the
//! player's keys move the brightness instead (`key_moves`, `brightness_key_step`), as on Linux. Pure rounding, so a host
//! test covers it; who asks Android is the caller's.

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
        // Which key is held is PlayerActivity's (`VolumeCombo`, its cases a JVM test: scripts/android/test/VolumeComboTest.java),
        // decided before the media volume's own checks; the step is this file's.
        let player = include_str!("../android/player/src/player.rs");
        let keys = &player[player.find("fn Java_xyz_pocketui_app_PlayerActivity_nativeBrightnessKey").expect("the player's brightness keys")..];
        let keys = &keys[..keys.find("\n}\n").unwrap()];
        assert!(keys.contains("brightness_key_step(") && keys.contains("combo_used()") && keys.contains("p.brightness = Some(pct)"), "steps from its own last level, HOME no tap");
        let activity = include_str!("../android/java/xyz/pocketui/app/PlayerActivity.java");
        let combo = activity.find("if(ready&&volumeCombo.brightness())").expect("the combo goes to the brightness");
        assert!(combo < activity.find("audio.isVolumeFixed()").unwrap(), "before the media volume's checks");
        assert!(activity.contains("if(!focused)volumeCombo.reset()") && activity.contains("onPause(){volumeCombo.reset()"), "no key stays held over a lost focus");
        assert!(activity.contains("public String setBrightness(String percent,String keep)") && activity.contains("ATOMIC_MOVE"), "the player sets its window and hands the level back whole");
        let shelf = include_str!("../android/java/xyz/pocketui/app/PocketBase.java");
        assert!(shelf.contains("adoptGameBrightness()"), "the shelf takes the game's level when it is back");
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
}
