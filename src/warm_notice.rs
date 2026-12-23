//! A gentle "getting warm" notice on fanless handhelds.
//!
//! Reads the hottest thermal zone from `perf_fan::hottest_zone` off the UI thread every [`EVERY`].
//! Only fanless Linux handhelds have a threshold ([`threshold_for`]); fanned handhelds, desktop
//! builds, and Android never monitor or warn.
//!
//! Guard rails so the notice stays calm and trustworthy:
//! - Requires [`CONFIRM`] consecutive readings at or above the chip's threshold (ignoring invalid
//!   or out-of-range readings).
//! - Never fires during a game's first [`GAME_GRACE`] seconds (or while launching or asleep), so
//!   initial loading spikes never interrupt the start of a game.
//! - Fires at most once per session.

use std::time::Duration;

use crate::device::Model;

/// The gentle note shown once per session when a fanless handheld runs hot.
pub const NOTE: &str = "Getting warm. A short break helps it cool down.";

/// How often the background thread reads `perf_fan::hottest_zone`.
pub const EVERY: Duration = Duration::from_secs(20);

/// Never fire during a game's first seconds (initial load / shader warm-up).
pub const GAME_GRACE: Duration = Duration::from_secs(30);

/// Consecutive readings at or above the threshold required before notifying.
pub const CONFIRM: u32 = 2;

/// Plausible Linux thermal zone range in millidegrees Celsius (0.001 °C ..= 130 °C).
/// Values outside this range come from uninitialized or broken sensors and are ignored.
const MIN_VALID_MC: i64 = 1;
const MAX_VALID_MC: i64 = 130_000;

/// Chip thresholds in millidegrees Celsius for fanless handhelds.
///
/// The Brick's aluminum backplate conducts heat straight to the player's hands, so its threshold
/// sits slightly lower than plastic-bodied Allwinner H700 / Rockchip RK3326 handhelds, while the
/// higher-headroom RK3566/RK3568 and Unisoc T618 fanless chips sit at 78 °C.
#[cfg(feature = "brick")]
pub const BRICK_THRESHOLD_MC: i64 = 72_000;
pub const H700_THRESHOLD_MC: i64 = 75_000;
pub const RK3326_THRESHOLD_MC: i64 = 75_000;
pub const RK3566_THRESHOLD_MC: i64 = 78_000;
pub const UNISOC_FANLESS_THRESHOLD_MC: i64 = 78_000;

/// The warm-notice threshold (millidegrees Celsius) for a handheld model, or `None` on fanned
/// handhelds and unknown/desktop targets.
pub fn threshold_for(model: Option<Model>) -> Option<i64> {
    match model? {
        #[cfg(feature = "brick")]
        Model::Brick(b) => (!b.has_fan()).then_some(BRICK_THRESHOLD_MC),
        Model::H700(_) => Some(H700_THRESHOLD_MC),
        Model::Rk3326(_) => Some(RK3326_THRESHOLD_MC),
        // The RG Vita Pro's RK3576 has no fan node in ROCKNIX's tree: the RK3566's headroom until measured on the device.
        Model::Rk3566(_) | Model::RgDsPlus | Model::RgVitaPro => Some(RK3566_THRESHOLD_MC),
        Model::RgRotate => Some(UNISOC_FANLESS_THRESHOLD_MC),
        Model::MiniV2
        | Model::MiniV1
        | Model::Pocket5
        | Model::PocketClassic
        | Model::Flip2
        | Model::Pocket6
        | Model::Nova
        | Model::Odin2
        | Model::Odin2Mini
        | Model::Odin2Portal
        | Model::Rg556 => None,
    }
}

/// The warm-notice threshold for the running device (`None` on Android, desktop, or fanned handhelds).
pub fn threshold() -> Option<i64> {
    if cfg!(not(target_os = "linux")) || crate::device::android_profile() {
        return None;
    }
    threshold_for(crate::device::current().model)
}

/// Pure session state machine deciding whether a temperature sample should trigger the gentle notice.
#[derive(Debug, Clone)]
pub struct Guard {
    threshold_mc: i64,
    hot_in_a_row: u32,
    fired: bool,
}

impl Guard {
    pub fn new(threshold_mc: i64) -> Self {
        Self { threshold_mc, hot_in_a_row: 0, fired: false }
    }

    pub fn threshold_mc(&self) -> i64 {
        self.threshold_mc
    }

    pub fn fired(&self) -> bool {
        self.fired
    }

    /// Clears any in-progress confirmation streak (for example when entering sleep).
    pub fn reset_streak(&mut self) {
        self.hot_in_a_row = 0;
    }

    /// Evaluates one temperature sample (millidegrees Celsius from `perf_fan::hottest_zone`).
    ///
    /// - `game_elapsed`: `Some(d)` while a game is launching or running, `None` on the shelf.
    /// - `asleep`: `true` while the handheld is in light/deep sleep or powering off.
    ///
    /// Returns `true` at most once per session when the handheld has been consistently warm outside
    /// a game's initial grace window.
    pub fn observe(&mut self, temp_mc: Option<i64>, game_elapsed: Option<Duration>, asleep: bool) -> bool {
        if self.fired {
            return false;
        }
        if asleep || game_elapsed.is_some_and(|e| e < GAME_GRACE) {
            self.hot_in_a_row = 0;
            return false;
        }
        let Some(t) = temp_mc.filter(|t| (MIN_VALID_MC..=MAX_VALID_MC).contains(t)) else {
            self.hot_in_a_row = 0;
            return false;
        };
        if t >= self.threshold_mc {
            self.hot_in_a_row = self.hot_in_a_row.saturating_add(1);
            if self.hot_in_a_row >= CONFIRM {
                self.fired = true;
                return true;
            }
        } else {
            self.hot_in_a_row = 0;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::{Device, H700_BOARDS, RK3326_BOARDS, RK3566_BOARDS};

    fn device_for(model: Option<Model>) -> Device {
        let mut d = Device::unknown("");
        d.model = model;
        d
    }

    #[test]
    fn thresholds_match_fanless_handhelds_only() {
        let mut all = vec![
            Model::MiniV2,
            Model::MiniV1,
            Model::Pocket5,
            Model::PocketClassic,
            Model::Flip2,
            Model::Pocket6,
            Model::Nova,
            Model::Odin2,
            Model::Odin2Mini,
            Model::Odin2Portal,
            Model::Rg556,
            Model::H700(&H700_BOARDS[0]),
            Model::Rk3326(&RK3326_BOARDS[0]),
            Model::Rk3566(&RK3566_BOARDS[0]),
            Model::RgDsPlus,
            Model::RgRotate,
            Model::RgVitaPro,
        ];
        #[cfg(feature = "brick")]
        for board in crate::brick_profile::Board::ALL {
            all.push(Model::Brick(board));
        }

        assert_eq!(threshold_for(None), None, "unknown/desktop devices do not warn");
        for model in all {
            let has_fan = device_for(Some(model)).has_fan();
            assert_eq!(
                threshold_for(Some(model)).is_some(),
                !has_fan,
                "warm notice threshold must exist iff {:?} is fanless",
                model
            );
        }

        assert_eq!(threshold_for(Some(Model::H700(&H700_BOARDS[0]))), Some(75_000));
        assert_eq!(threshold_for(Some(Model::Rk3326(&RK3326_BOARDS[0]))), Some(75_000));
        assert_eq!(threshold_for(Some(Model::Rk3566(&RK3566_BOARDS[0]))), Some(78_000));
        assert_eq!(threshold_for(Some(Model::RgDsPlus)), Some(78_000));
        assert_eq!(threshold_for(Some(Model::RgRotate)), Some(78_000));
        assert_eq!(threshold_for(Some(Model::RgVitaPro)), Some(78_000));
        #[cfg(feature = "brick")]
        assert_eq!(threshold_for(Some(Model::Brick(crate::brick_profile::Board::Brick))), Some(72_000));
    }

    #[test]
    fn guard_requires_consecutive_readings_and_fires_once_per_session() {
        let mut g = Guard::new(75_000);
        // Single hot reading is not enough; a cooler reading resets the streak.
        assert!(!g.observe(Some(76_000), None, false));
        assert!(!g.observe(Some(74_999), None, false));
        assert!(!g.observe(Some(75_000), None, false));
        assert!(!g.fired());
        // Second consecutive reading at or above threshold triggers once.
        assert!(g.observe(Some(75_000), None, false));
        assert!(g.fired());
        // Never triggers again in the same session, even if hotter.
        assert!(!g.observe(Some(85_000), None, false));
        assert!(!g.observe(Some(90_000), Some(Duration::from_secs(120)), false));
    }

    #[test]
    fn guard_never_fires_during_game_first_seconds() {
        let mut g = Guard::new(75_000);
        // Even with a hot shelf reading beforehand, launching a game resets the streak during grace.
        assert!(!g.observe(Some(78_000), None, false));
        assert!(!g.observe(Some(80_000), Some(Duration::ZERO), false));
        assert!(!g.observe(Some(80_000), Some(Duration::from_secs(10)), false));
        assert!(!g.observe(Some(80_000), Some(Duration::from_secs(29)), false));
        assert!(!g.fired());
        // First reading after the grace window starts confirming; second triggers.
        assert!(!g.observe(Some(80_000), Some(GAME_GRACE), false));
        assert!(g.observe(Some(80_000), Some(GAME_GRACE + EVERY), false));
        assert!(g.fired());
    }

    #[test]
    fn guard_ignores_sleep_missing_and_bogus_sensor_values() {
        let mut g = Guard::new(75_000);
        assert!(!g.observe(Some(76_000), None, false));
        // Sleep resets the confirmation streak.
        assert!(!g.observe(Some(80_000), None, true));
        assert!(!g.observe(Some(76_000), None, false));
        // Missing or bogus readings also reset the streak.
        assert!(!g.observe(None, None, false));
        assert!(!g.observe(Some(0), None, false));
        assert!(!g.observe(Some(-5_000), None, false));
        assert!(!g.observe(Some(250_000), None, false));
        assert!(!g.fired());
        // Two valid readings now confirm cleanly.
        assert!(!g.observe(Some(76_000), None, false));
        assert!(g.observe(Some(76_000), None, false));
    }

    #[test]
    fn guard_reads_hottest_thermal_zone_end_to_end() {
        let root = crate::testutil::TestDir::new("warm-notice");
        let z0 = root.join("sys/class/thermal/thermal_zone0");
        let z1 = root.join("sys/class/thermal/thermal_zone1");
        std::fs::create_dir_all(&z0).unwrap();
        std::fs::create_dir_all(&z1).unwrap();
        std::fs::write(z0.join("temp"), "61000\n").unwrap();
        std::fs::write(z1.join("temp"), "76500\n").unwrap();

        let mut g = Guard::new(H700_THRESHOLD_MC);
        let t1 = crate::perf_fan::hottest_zone(&root);
        assert_eq!(t1, Some(76_500));
        assert!(!g.observe(t1, Some(Duration::from_secs(45)), false));
        let t2 = crate::perf_fan::hottest_zone(&root);
        assert!(g.observe(t2, Some(Duration::from_secs(65)), false));
        assert!(g.fired());
    }
}
