//! The low-battery safeguard: a device left dark in light sleep (a suspend that keeps
//! failing, or `<data>/no-autosuspend` while testing) or played on until the cell is empty used to run until the
//! battery browned out, with the game in memory lost. Now a reading every [`EVERY`]:
//!
//! - at [`Limits::warn`] % or less on battery: one warning (a notice on the shelf, the level pill over a pocket-core
//!   game), again only after the battery has been charged above it;
//! - at [`Limits::critical`] % or less on battery, [`CONFIRM`] readings in a row without a voltage veto: the game is saved and quit,
//!   the resume note left and the device powered off, as the power menu's Power off does (`Sleep::shut_down`).
//!
//! On external power nothing happens, so a device on the charger stays up as long as it likes
//! (`no-autosuspend` overnight on the charger). The guard uses the same reading as the Battery page.
//!
//! The reading runs on its own thread; the UI thread only hears of a crossing.
//!
//! The levels per handheld ([`limits_for`], `Device::battery_limits`): 5 % and 2 % ([`HANDHELD`]) as always, and on the
//! RG Rotate 10 % and 5 % ([`SMALL_CELL`], 0.8.3, only there since 03.12.2026). At 2 % the gauge of its small cell
//! (1900 mAh) can already be past the PMIC's hard cut, which loses the game in memory and can leave the ext4 card
//! unclean. The idea of these two levels comes from plorpOS v2.0.1 (Thwonp, MIT, https://github.com/thwonp/plorpOS); the
//! code here is our own. Android's player keeps [`ANDROID_PLAYER`] (5 % / 2 %): an app can't switch the handheld off,
//! it only closes the game, and Android itself shuts down cleanly at 0 %.

#[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
use std::path::Path;
use std::time::Duration;

/// The two levels a guard acts on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// At or below this percentage (on battery) the player is warned once.
    pub warn: u8,
    /// At or below this percentage (on battery) the game is saved and the device switched off (Android's player: closed).
    pub critical: u8,
}

/// The Linux handhelds pocket-ui reads the battery on (ROCKNIX, the Brick's card, dArkOS), as until 0.8.2.
pub const HANDHELD: Limits = Limits { warn: 5, critical: 2 };
/// A small cell whose gauge runs past the PMIC's cut near 2 %: the RG Rotate (1900 mAh).
pub const SMALL_CELL: Limits = Limits { warn: 10, critical: 5 };
/// Android's player (`android/player/src/player_battery.rs`): it closes the game, Android switches off by itself.
pub const ANDROID_PLAYER: Limits = Limits { warn: 5, critical: 2 };

/// The levels of a handheld model (`None`: unknown, the usual ones).
pub fn limits_for(model: Option<crate::device::Model>) -> Limits {
    match model {
        Some(crate::device::Model::RgRotate) => SMALL_CELL,
        _ => HANDHELD,
    }
}

/// The levels of this handheld (`device::current`, read once).
#[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
pub fn limits() -> Limits {
    crate::device::current().battery_limits()
}

/// Android's player (its own library, no `device::current`): its levels.
#[cfg(all(target_os = "android", not(feature = "handheld")))]
pub fn limits() -> Limits {
    ANDROID_PLAYER
}
/// How often the battery is read.
pub const EVERY: Duration = Duration::from_secs(30);
/// Critical readings in a row before switching off: one stray reading of the gauge is no reason.
pub const CONFIRM: u32 = 2;
/// The warning comes again only after the battery was above `Limits::warn` by this much.
const REARM: u8 = 2;
/// The Brick and RG35XX Plus logged at most 3.425 V and 3.427 V at 2% or less on battery.
/// The Mini V2's ROCKNIX device tree gives 3.60 V as its design minimum. Leave margin above
/// these values and use the voltage only to veto a critical reading (see docs/SLEEP.md).
const CRITICAL_VETO_UV: u32 = 3_700_000;
/// An R36S V22 on ROCKNIX 20261101 reported 3.598 V (voltage_avg) at 48 % while discharging at 375 mA.
/// The R36S device tree's open-circuit table puts 3.30 V between 10 % (3.28 V) and 15 % (3.33 V).
const R36S_CRITICAL_VETO_UV: u32 = 3_300_000;

/// One reading of the battery.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Level {
    pub percent: u8,
    /// A charger or other supply is connected (the battery may still be full or not charging).
    pub external_power: bool,
}

impl Level {
    /// The battery in a status corner (Android's player's pause menu, `player_battery::last`): on a charger and not full
    /// it charges. Android's `EXTRA_PLUGGED` says a supply is there, not whether the battery takes from it: a full battery
    /// on the charger says no more than its figure.
    pub fn corner(self) -> crate::status_corner::Battery {
        crate::status_corner::Battery { percent: self.percent, charging: self.external_power && self.percent < 100 }
    }
}

/// A reading for the guard on a Linux handheld ([`read_for_guard`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    pub level: Level,
    /// The cell voltage contradicts a critical percentage: no switch-off on this reading (the warning still comes).
    pub vetoed: bool,
}

/// What a reading calls for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Alert {
    /// Warn the player: the battery is at this percentage.
    Low(u8),
    /// Save the game and switch off now.
    Critical(u8),
}

/// The decision from one reading to the next (unit-tested; no I/O). `Guard::default()` is the usual Linux handheld's ([`HANDHELD`]); the RG Rotate's comes from [`limits_for`].
#[derive(Debug)]
pub struct Guard {
    limits: Limits,
    warned: bool,
    critical_in_a_row: u32,
    fired: bool,
}

impl Default for Guard {
    fn default() -> Guard {
        Guard::new(HANDHELD)
    }
}

impl Guard {
    pub fn new(limits: Limits) -> Guard {
        Guard { limits, warned: false, critical_in_a_row: 0, fired: false }
    }

    /// One reading (None: the battery couldn't be read, which never counts as low).
    pub fn observe(&mut self, level: Option<Level>) -> Option<Alert> {
        self.observe_reading(level.map(|level| Reading { level, vetoed: false }))
    }

    /// One reading with the voltage's word on it. A vetoed reading never counts toward the switch-off and breaks a run of
    /// critical readings, but it warns as any low reading does (starting at 3 to 5 % with the voltage
    /// still high used to give no warning at all, then "Battery empty" out of the blue). A vetoed 0 % is the gauge's
    /// known false zero (the Brick at 4.10 V, the Plus at 3.70 V, the Mini V2 at 4.135 V): no warning for it.
    pub fn observe_reading(&mut self, reading: Option<Reading>) -> Option<Alert> {
        let Some(Reading { level, vetoed }) = reading else {
            self.critical_in_a_row = 0;
            return None;
        };
        if vetoed {
            self.critical_in_a_row = 0;
            if level.external_power || level.percent == 0 {
                return None;
            }
            if level.percent <= self.limits.warn && !self.warned {
                self.warned = true;
                return Some(Alert::Low(level.percent));
            }
            return None;
        }
        if level.external_power {
            *self = Guard::new(self.limits);
            return None;
        }
        if level.percent > self.limits.warn.saturating_add(REARM) {
            self.warned = false;
        }
        if level.percent <= self.limits.critical {
            self.critical_in_a_row += 1;
            if self.critical_in_a_row >= CONFIRM && !self.fired {
                self.fired = true;
                return Some(Alert::Critical(level.percent));
            }
        } else {
            self.critical_in_a_row = 0;
            self.fired = false;
        }
        if level.percent <= self.limits.warn && !self.warned {
            self.warned = true;
            return Some(Alert::Low(level.percent));
        }
        None
    }
}

/// Reads the device battery's capacity and whether it has external power.
#[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
pub fn read(dir: &Path) -> Option<Level> {
    let capacity = std::fs::read_to_string(dir.join("capacity")).ok()?;
    let percent = capacity.trim().parse::<u8>().ok().filter(|&percent| percent <= 100)?;
    Some(Level {
        percent,
        external_power: crate::battery::read_charge(dir) != crate::system_ctl::Charge::Discharging,
    })
}

/// The battery for the guard; a critical percentage contradicted by the cell voltage is marked vetoed (`Reading`).
#[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
pub fn read_for_guard(dir: &Path, model: Option<crate::device::Model>) -> Option<Reading> {
    let level = read(dir)?;
    if level.external_power || level.percent > limits_for(model).critical {
        return Some(Reading { level, vetoed: false });
    }
    let threshold = if model.is_some_and(crate::device::Model::is_rk3326) {
        R36S_CRITICAL_VETO_UV
    } else {
        CRITICAL_VETO_UV
    };

    let voltage_uv = |name| {
        let value = std::fs::read_to_string(dir.join(name)).ok()?.trim().parse::<u32>().ok()?;
        // power_supply uses µV. Accept mV as well in the plausible range for a single cell.
        match value {
            2_000_000..=5_000_000 => Some(value),
            2_000..=5_000 => Some(value * 1_000),
            _ => None,
        }
    };
    // The RK817 driver exports voltage_avg on ROCKNIX.
    let voltage = voltage_uv("voltage_now").or_else(|| voltage_uv("voltage_avg"));
    Some(Reading { level, vetoed: voltage.is_some_and(|uv| uv >= threshold) })
}

/// Whether the switch-off the guard asked for still goes ahead, from a reading taken right before it starts: a charger
/// plugged in since the critical reading (up to [`EVERY`] old, or older after a suspend) keeps the device on. An
/// unreadable battery doesn't stop it.
pub fn still_switch_off(fresh: Option<Level>) -> bool {
    !fresh.is_some_and(|level| level.external_power)
}

/// What the shelf says at the warning, with this handheld's switch-off level.
pub fn warning_text(percent: u8) -> String {
    warning_text_at(percent, limits().critical)
}

/// The warning for a switch-off at `critical` %. Already at or under it (switched on with an empty battery and no
/// charger): it says to connect the charger; the switch-off needs CONFIRM critical readings in a row without a voltage veto.
pub fn warning_text_at(percent: u8, critical: u8) -> String {
    if percent <= critical {
        // No "in a minute": a reading the voltage vetoes warns too and doesn't switch off.
        format!("Battery empty ({percent}%). Connect the charger.")
    } else {
        format!("Battery low ({percent}%). At {critical}% the game is saved and the Pocket switches off.")
    }
}

/// The last words before the guard's switch-off (`Sleep::shut_down_for`), instead of "Switching off…".
pub const EMPTY_OFF_TEXT: &str = "Battery empty. Connect the charger.";

/// The warning in Android's player: an app can't switch the handheld off, so at [`ANDROID_PLAYER`]'s critical level the
/// game is saved and the player goes back to the shelf (`android/player/src/player_battery.rs`).
pub fn closing_warning_text(percent: u8) -> String {
    let critical = ANDROID_PLAYER.critical;
    format!("Battery low ({percent}%). At {critical}% the game is saved and closed.")
}

/// What the player says over the game in the moment before it saves and closes at its critical level (the words
/// pocket-core says before it switches off, `sleep.rs`).
pub const EMPTY_TEXT: &str = "Battery empty. Saving…";

/// A guard's news from its reading thread to the thread that acts on it (Android's player: the GL thread takes it once
/// a frame, one atomic swap). The newest alert wins; `clear` drops one not yet taken (a charger plugged in meanwhile).
#[derive(Debug, Default)]
pub struct News(std::sync::atomic::AtomicU32);

impl News {
    const LOW: u32 = 0x100;
    const CRITICAL: u32 = 0x200;

    pub const fn new() -> News {
        News(std::sync::atomic::AtomicU32::new(0))
    }

    pub fn put(&self, alert: Alert) {
        let word = match alert {
            Alert::Low(p) => Self::LOW | p as u32,
            Alert::Critical(p) => Self::CRITICAL | p as u32,
        };
        self.0.store(word, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn clear(&self) {
        self.0.store(0, std::sync::atomic::Ordering::SeqCst);
    }

    /// The alert put since the last `take`, once.
    pub fn take(&self) -> Option<Alert> {
        let word = self.0.swap(0, std::sync::atomic::Ordering::SeqCst);
        let percent = (word & 0xff) as u8;
        match word & !0xff {
            Self::LOW => Some(Alert::Low(percent)),
            Self::CRITICAL => Some(Alert::Critical(percent)),
            _ => None,
        }
    }
}

/// What Android's player does with an alert (`android/player/src/player_battery.rs`).
#[derive(Debug, PartialEq)]
pub enum PlayerAct {
    /// pocket-core's pill over the game says this.
    Say(String),
    /// The pill says [`EMPTY_TEXT`]; at the next frame the game is saved and the player goes back to the shelf.
    SaveAndClose,
}

pub fn player_act(alert: Alert) -> PlayerAct {
    match alert {
        Alert::Low(p) => PlayerAct::Say(closing_warning_text(p)),
        Alert::Critical(_) => PlayerAct::SaveAndClose,
    }
}

/// Android's reading (`PlayerActivity.batteryLevel`: `"<percent>,<plugged>"`, from the sticky `ACTION_BATTERY_CHANGED`;
/// `plugged` is 1 for any `EXTRA_PLUGGED` source). `None` for no battery (`-1`) or an answer it can't read, which
/// never counts as low.
pub fn parse_android(text: &str) -> Option<Level> {
    let (percent, plugged) = text.trim().split_once(',')?;
    let percent = percent.trim().parse::<u8>().ok().filter(|&p| p <= 100)?;
    let external_power = match plugged.trim() {
        "0" => false,
        "1" => true,
        _ => return None,
    };
    Some(Level { percent, external_power })
}

/// Over a pocket-core game at [`WARN_AT`] %: how to save now, the pause menu's Save (it is there whatever shortcuts are
/// switched on), beside the level pill.
pub fn save_now_text(percent: u8) -> String {
    format!("Battery low ({percent}%). To save now, press HOME and choose Save.")
}

/// Left by the switch-off at [`CRITICAL_AT`] % (`sleep::shut_down_for`, `Why::BatteryEmpty`) for the next start, which
/// says why the Pocket was off and that the game was saved first (`Sleep::take_switched_off`, `app_auto_off`).
pub const EMPTY_NOTE: &str = "battery-empty.json";
/// How its line begins (`EmptyNote::text`): the shelf's SELECT then opens the manual about the battery.
pub const EMPTY_SAID: &str = "The battery ran out, so the Pocket switched off.";

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Default)]
pub struct EmptyNote {
    /// The game whose save of the moment was confirmed on the way (its name).
    #[serde(default)]
    pub game: Option<String>,
    /// A game ran; with `game` None its save wasn't confirmed, and the line claims nothing about it.
    #[serde(default)]
    pub ran: bool,
}

impl EmptyNote {
    pub fn text(&self) -> String {
        match &self.game {
            Some(game) => format!("{EMPTY_SAID} {game} was saved first, right where you were."),
            None if self.ran => EMPTY_SAID.to_string(),
            None => format!("{EMPTY_SAID} Your saves are safe."),
        }
    }
}

pub fn write_empty_note(data_dir: &std::path::Path, note: &EmptyNote) {
    if let Ok(json) = serde_json::to_vec(note) {
        let _ = crate::fsutil::write_atomic(&data_dir.join(EMPTY_NOTE), &json);
    }
}

pub fn clear_empty_note(data_dir: &std::path::Path) {
    let _ = std::fs::remove_file(data_dir.join(EMPTY_NOTE));
}

/// The note of the last switch-off at an empty battery, once (it is removed). A damaged one is dropped.
pub fn take_empty_note(data_dir: &std::path::Path) -> Option<EmptyNote> {
    let path = data_dir.join(EMPTY_NOTE);
    let bytes = std::fs::read(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    serde_json::from_slice(&bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    /// 0.9 (#8): the start after the switch-off at 2 % says why the Pocket was off and that the game was saved first;
    /// the note is read once. Red before: the next start said nothing at all.
    #[test]
    fn the_start_after_an_empty_battery_says_the_game_was_saved_first_once() {
        let d = TestDir::new("battery-empty-note");
        write_empty_note(&d, &EmptyNote { game: Some("Metroid Fusion".into()), ran: true });
        let note = take_empty_note(&d).unwrap();
        assert_eq!(note.text(), "The battery ran out, so the Pocket switched off. Metroid Fusion was saved first, right where you were.");
        assert!(take_empty_note(&d).is_none(), "said once");
        write_empty_note(&d, &EmptyNote::default());
        assert!(take_empty_note(&d).unwrap().text().contains("Your saves are safe"));
        // A game ran but its save wasn't confirmed (RetroArch, a write that failed): nothing claimed.
        assert_eq!(EmptyNote { game: None, ran: true }.text(), EMPTY_SAID);
        std::fs::write(d.join(EMPTY_NOTE), "garbage").unwrap();
        assert!(take_empty_note(&d).is_none() && !d.join(EMPTY_NOTE).exists(), "a damaged note is dropped");
        assert_eq!(save_now_text(5), "Battery low (5%). To save now, press HOME and choose Save.");
    }

    fn bat(percent: u8) -> Option<Level> {
        Some(Level {
            percent,
            external_power: false,
        })
    }

    fn plugged(percent: u8) -> Option<Level> {
        Some(Level {
            percent,
            external_power: true,
        })
    }

    #[test]
    fn reads_androids_battery_line() {
        assert_eq!(parse_android("5,0"), bat(5));
        assert_eq!(parse_android("2,1\n"), plugged(2));
        assert_eq!(parse_android("100,0"), bat(100));
        for unreadable in ["", "-1,0", "101,0", "5", "5,2", "x,0", "5,"] {
            assert_eq!(parse_android(unreadable), None, "{unreadable:?}");
        }
    }

    /// Android's player shows the battery in its pause menu's corner from the guard's reading: sysfs is closed to an app
    /// there, and the corner stood without a battery on every modern Android (an Android analysis 02.12.2026).
    #[test]
    fn androids_player_corner_shows_the_guards_reading() {
        use crate::status_corner::Battery;
        assert_eq!(parse_android("87,0").unwrap().corner(), Battery { percent: 87, charging: false });
        assert_eq!(parse_android("87,1").unwrap().corner().label(), "87%, charging");
        assert_eq!(parse_android("100,1").unwrap().corner().label(), "100%", "full on the charger charges no more");
        let player = include_str!("../android/player/src/player.rs");
        let corner = &player[player.find("fn player_corner()").expect("player_corner")..];
        let corner = &corner[..corner.find("\n}\n").unwrap()];
        assert!(!corner.contains("/sys/class/power_supply"), "Android closes sysfs to the app:\n{corner}");
        assert!(corner.contains("player_battery::last()"), "the guard's last reading:\n{corner}");
    }

    #[test]
    fn androids_player_warns_at_5_and_saves_and_closes_at_2_percent() {
        // The whole way of Android's player: readings as Java gives them, the guard, the news to the GL thread, the act.
        let news = News::new();
        let mut guard = Guard::new(ANDROID_PLAYER);
        let mut acts = Vec::new();
        for line in ["40,0", "6,0", "5,0", "4,0", "3,0", "2,0", "2,0", "1,0"] {
            if let Some(alert) = guard.observe(parse_android(line)) {
                news.put(alert);
            }
            if let Some(alert) = news.take() {
                acts.push((line, player_act(alert)));
            }
        }
        assert_eq!(acts, vec![
            ("5,0", PlayerAct::Say("Battery low (5%). At 2% the game is saved and closed.".into())),
            ("2,0", PlayerAct::SaveAndClose),
        ]);
        assert_eq!(news.take(), None, "taken once");
        // A charger plugged in before the GL thread took the news: nothing closes.
        let mut guard = Guard::new(ANDROID_PLAYER);
        for line in ["2,0", "2,0"] {
            if let Some(alert) = guard.observe(parse_android(line)) { news.put(alert); }
        }
        if parse_android("2,1").is_some_and(|l| l.external_power) { news.clear(); }
        assert_eq!(news.take(), None);
    }

    #[test]
    fn androids_warning_says_the_game_closes_not_that_the_pocket_switches_off() {
        let line = closing_warning_text(ANDROID_PLAYER.warn);
        assert!(line.contains("5%") && line.contains("2%") && line.contains("closed"), "{line}");
        assert!(!line.contains("switches off"), "{line}");
    }

    #[test]
    fn warns_once_then_switches_off_at_the_critical_level() {
        let mut g = Guard::new(SMALL_CELL);
        assert_eq!(g.observe(bat(40)), None);
        assert_eq!(g.observe(bat(11)), None);
        assert_eq!(g.observe(bat(10)), Some(Alert::Low(10)));
        assert_eq!(g.observe(bat(8)), None, "warned once");
        assert_eq!(g.observe(bat(6)), None);
        // One critical reading is not enough (the gauge can dip under load).
        assert_eq!(g.observe(bat(5)), None);
        assert_eq!(g.observe(bat(5)), Some(Alert::Critical(5)));
        assert_eq!(g.observe(bat(4)), None, "asked once");
    }

    /// 03.12.2026: the RG Rotate (1900 mAh, its gauge past the PMIC's cut near 2 %) warns at 10 % and saves and
    /// switches off at 5 %; every other Linux handheld keeps 5 % and 2 % as until 0.8.2 (many players, no reason to
    /// change there). Until then no test asked for the levels themselves, only for the order warn-then-off.
    #[test]
    fn the_rg_rotate_warns_at_10_and_switches_off_at_5_and_every_other_handheld_at_5_and_2() {
        use crate::device::Model;
        let others = [Model::Rg556, Model::MiniV2, Model::PocketClassic, Model::Pocket5].into_iter().map(Some).chain([None]);
        let cases = [(Some(Model::RgRotate), (10, 5))].into_iter().chain(others.map(|m| (m, (5, 2))));
        for (model, (warn, critical)) in cases {
            assert_eq!(limits_for(model), Limits { warn, critical }, "{model:?}");
            let root = TestDir::new("lowbat-levels");
            let battery = root.join("battery");
            std::fs::create_dir(&battery).unwrap();
            std::fs::write(battery.join("type"), "Battery").unwrap();
            std::fs::write(battery.join("status"), "Discharging").unwrap();
            // A cell nearly empty: no voltage veto.
            std::fs::write(battery.join("voltage_now"), "3450000").unwrap();
            let mut guard = Guard::new(limits_for(model));
            let mut alerts = Vec::new();
            for percent in [12, 11, 10, 9, 6, 5, 5, 4, 3, 2, 2] {
                std::fs::write(battery.join("capacity"), percent.to_string()).unwrap();
                if let Some(alert) = guard.observe_reading(read_for_guard(&battery, model)) {
                    alerts.push(alert);
                }
            }
            assert_eq!(alerts, vec![Alert::Low(warn), Alert::Critical(critical)], "{model:?}");
            // The veto watches the same switch-off level: 4 % at 3.80 V is vetoed on the Rotate only.
            std::fs::write(battery.join("capacity"), "4").unwrap();
            std::fs::write(battery.join("voltage_now"), "3800000").unwrap();
            assert_eq!(read_for_guard(&battery, model).unwrap().vetoed, critical >= 4, "{model:?}");
        }
        let line = warning_text_at(10, 5);
        assert!(line.contains("(10%)") && line.contains("At 5%") && line.contains("switches off"), "{line}");
        let line = warning_text_at(5, 2);
        assert!(line.contains("(5%)") && line.contains("At 2%"), "{line}");
    }

    /// Switched on with an empty battery and no charger: the first reading is already at the
    /// switch-off level. The note says so and asks for the charger, not "At 2% it switches off" at 1 %.
    #[test]
    fn switched_on_empty_the_note_asks_for_the_charger() {
        for limits in [HANDHELD, SMALL_CELL] {
            let mut g = Guard::new(limits);
            let first = g.observe(bat(1));
            assert_eq!(first, Some(Alert::Low(1)));
            let line = warning_text_at(1, limits.critical);
            assert!(line.contains("Battery empty") && line.contains("Connect the charger"), "{line}");
            assert_eq!(g.observe(bat(1)), Some(Alert::Critical(1)), "the switch-off follows at the second reading");
        }
        assert!(EMPTY_OFF_TEXT.contains("Connect the charger"));
    }

    #[test]
    fn a_stray_critical_reading_does_not_switch_off() {
        let mut g = Guard::new(SMALL_CELL);
        assert_eq!(g.observe(bat(5)), Some(Alert::Low(5)));
        assert_eq!(g.observe(bat(6)), None);
        assert_eq!(g.observe(bat(5)), None);
        assert_eq!(g.observe(None), None, "an unreadable gauge breaks the run");
        assert_eq!(g.observe(bat(5)), None);
        assert_eq!(g.observe(bat(4)), Some(Alert::Critical(4)));
    }

    #[test]
    fn on_the_charger_nothing_happens_however_low() {
        let mut g = Guard::default();
        for _ in 0..10 {
            assert_eq!(g.observe(plugged(0)), None);
            assert_eq!(g.observe(plugged(1)), None);
        }
        // Unplugged at 1 %: warned, then switched off after the second reading.
        assert_eq!(g.observe(bat(1)), Some(Alert::Low(1)));
        assert_eq!(g.observe(bat(1)), Some(Alert::Critical(1)));
        // Plugged in during the power-off: everything starts over.
        assert_eq!(g.observe(plugged(1)), None);
        assert_eq!(g.observe(bat(1)), Some(Alert::Low(1)));
    }

    #[test]
    fn the_warning_comes_again_after_charging_above_it() {
        let mut g = Guard::new(SMALL_CELL);
        assert_eq!(g.observe(bat(10)), Some(Alert::Low(10)));
        assert_eq!(g.observe(bat(12)), None, "a gauge wobbling around the line warns once");
        assert_eq!(g.observe(bat(10)), None);
        assert_eq!(g.observe(bat(13)), None);
        assert_eq!(g.observe(bat(10)), Some(Alert::Low(10)));
    }

    #[test]
    fn reads_the_level_and_the_charger_from_sysfs() {
        let root = TestDir::new("lowbat");
        let battery = root.join("battery");
        let usb = root.join("usb");
        std::fs::create_dir_all(&battery).unwrap();
        std::fs::create_dir_all(&usb).unwrap();
        std::fs::write(battery.join("type"), "Battery\n").unwrap();
        std::fs::write(battery.join("capacity"), "3\n").unwrap();
        std::fs::write(battery.join("status"), "Discharging\n").unwrap();
        std::fs::write(usb.join("type"), "USB\n").unwrap();
        std::fs::write(usb.join("online"), "0\n").unwrap();
        assert_eq!(read(&battery), bat(3));
        // A charger the battery doesn't say "Charging" for (full, too warm): still external power.
        std::fs::write(usb.join("online"), "1\n").unwrap();
        assert_eq!(read(&battery), plugged(3));
        std::fs::write(usb.join("online"), "0\n").unwrap();
        for status in ["Charging", "Full", "Not charging"] {
            std::fs::write(battery.join("status"), status).unwrap();
            assert_eq!(read(&battery), bat(3), "{status} with the charger offline");
        }
        std::fs::write(battery.join("status"), "Charging").unwrap();
        for invalid in [b"".as_slice(), b"16", b"\xff"] {
            std::fs::write(usb.join("online"), invalid).unwrap();
            assert_eq!(read(&battery), bat(3), "invalid online value {invalid:?}");
        }
        std::fs::remove_file(usb.join("online")).unwrap();
        for status in ["Charging", "Full", "Not charging"] {
            std::fs::write(battery.join("status"), status).unwrap();
            assert_eq!(read(&battery), plugged(3), "{status} without an online attribute");
        }
        for invalid in ["garbage", "-1", "101"] {
            std::fs::write(battery.join("capacity"), invalid).unwrap();
            assert_eq!(read(&battery), None, "{invalid}");
        }
        assert_eq!(read(&root.join("nothing")), None);
    }

    fn check_voltage_veto(
        battery_name: &str, usb_name: &str, model: Option<crate::device::Model>,
        voltage_file: &str, high: &str, low: &str,
    ) {
        let root = TestDir::new("lowbat-voltage");
        let battery = root.join(battery_name);
        let usb = root.join(usb_name);
        std::fs::create_dir(&battery).unwrap();
        std::fs::create_dir(&usb).unwrap();
        std::fs::write(battery.join("type"), "Battery").unwrap();
        std::fs::write(battery.join("status"), "Discharging").unwrap();
        std::fs::write(usb.join("type"), "USB").unwrap();
        std::fs::write(usb.join("online"), "0").unwrap();

        let voltage = battery.join(voltage_file);
        if voltage_file == "voltage_avg" {
            std::fs::write(battery.join("voltage_now"), "0").unwrap();
        }
        let mut guard = Guard::default();
        std::fs::write(battery.join("capacity"), "0").unwrap();
        std::fs::write(&voltage, high).unwrap();
        let alerts: Vec<_> = (0..CONFIRM)
            .filter_map(|_| guard.observe_reading(read_for_guard(&battery, model)))
            .collect();
        assert!(!alerts.contains(&Alert::Critical(0)),
            "{battery_name}: false 0% at {high} triggered shutdown");
        assert!(alerts.is_empty(), "{battery_name}: false 0% at {high} warned");

        std::fs::write(battery.join("capacity"), "1").unwrap();
        std::fs::write(&voltage, low).unwrap();
        assert_eq!(guard.observe_reading(read_for_guard(&battery, model)), Some(Alert::Low(1)));
        // A high-voltage reading breaks the sequence of critical readings.
        std::fs::write(&voltage, high).unwrap();
        assert_eq!(guard.observe_reading(read_for_guard(&battery, model)), None);
        std::fs::write(&voltage, low).unwrap();
        assert_eq!(guard.observe_reading(read_for_guard(&battery, model)), None);
        assert_eq!(guard.observe_reading(read_for_guard(&battery, model)), Some(Alert::Critical(1)));

        std::fs::remove_file(voltage).unwrap();
        let mut guard = Guard::default();
        assert_eq!(guard.observe_reading(read_for_guard(&battery, model)), Some(Alert::Low(1)));
        assert_eq!(guard.observe_reading(read_for_guard(&battery, model)), Some(Alert::Critical(1)));
    }

    #[test]
    fn brick_ignores_a_false_zero_at_4_10_volts() {
        // The standalone card also needs the safeguard without a device profile.
        check_voltage_veto("axp2202-battery", "axp2202-usb", None, "voltage_now", "4100000", "3400000");
    }

    #[test]
    fn rg35xx_plus_and_sp_ignore_a_false_zero_at_3_70_volts() {
        for (name, compatible) in [
            ("Anbernic RG35XX Plus", b"anbernic,rg35xx-plus\0".as_slice()),
            ("Anbernic RG35XX SP", b"anbernic,rg35xx-sp\0".as_slice()),
        ] {
            let model = crate::device::identify(name, compatible).model;
            check_voltage_veto("battery", "axp20x-usb", model, "voltage_avg", "3700", "3699");
        }
    }

    #[test]
    fn mini_v2_ignores_a_false_zero_at_4_135_volts() {
        let model = crate::device::identify("Retroid Pocket Mini V2", b"retroidpocket,rpminiv2\0").model;
        check_voltage_veto("battery", "pm8150b-charger", model, "voltage_now", "4135000", "3400000");
    }

    #[test]
    fn r36s_does_not_switch_off_when_critical_percent_disagrees_with_voltage() {
        let root = TestDir::new("lowbat-r36s");
        let battery = root.join("battery");
        std::fs::create_dir(&battery).unwrap();
        std::fs::write(battery.join("status"), "Discharging\n").unwrap();
        let model = crate::device::identify("Game Console R36S", b"gameconsole,r36s\0").model;
        let mut guard = Guard::default();
        for (percent, voltage_file) in [(0, "voltage_avg"), (1, "voltage_now"), (2, "voltage_avg")] {
            std::fs::write(battery.join("capacity"), percent.to_string()).unwrap();
            std::fs::write(battery.join(voltage_file), "4000000\n").unwrap();
            for _ in 0..CONFIRM {
                let alert = guard.observe_reading(read_for_guard(&battery, model));
                assert!(!matches!(alert, Some(Alert::Critical(_))), "{percent}% at 4.0 V triggered shutdown");
            }
            std::fs::remove_file(battery.join(voltage_file)).unwrap();
        }
        std::fs::write(battery.join("voltage_avg"), "4000000\n").unwrap();
        for invalid in [b"".as_slice(), b"0", b"400", b"-4000000", b"400?", b"\xff"] {
            std::fs::write(battery.join("voltage_now"), invalid).unwrap();
            assert!(read_for_guard(&battery, model).unwrap().vetoed, "fall back to the high average voltage");
        }
        std::fs::remove_file(battery.join("voltage_now")).unwrap();
        std::fs::write(battery.join("voltage_avg"), "3240000\n").unwrap();
        // Warned already at the vetoed 1 % and 2 % (a vetoed reading still warns, only 0 % doesn't).
        assert_eq!(guard.observe_reading(read_for_guard(&battery, model)), None);
        assert_eq!(guard.observe_reading(read_for_guard(&battery, model)), Some(Alert::Critical(2)));
        std::fs::remove_file(battery.join("voltage_avg")).unwrap();
        assert_eq!(read_for_guard(&battery, model), bat(2).map(|level| Reading { level, vetoed: false }));
    }

    #[test]
    fn r36s_distinguishes_a_false_zero_from_a_nearly_empty_battery() {
        let root = TestDir::new("lowbat-r36s-voltage-avg");
        let battery = root.join("battery");
        std::fs::create_dir(&battery).unwrap();
        std::fs::write(battery.join("status"), "Discharging\n").unwrap();
        let model = crate::device::identify("Game Console R36S", b"gameconsole,r36s\0").model;
        let mut guard = Guard::default();

        std::fs::write(battery.join("capacity"), "0\n").unwrap();
        std::fs::write(battery.join("voltage_avg"), "3600000\n").unwrap();
        for _ in 0..CONFIRM {
            let alert = guard.observe_reading(read_for_guard(&battery, model));
            assert!(!matches!(alert, Some(Alert::Critical(_))), "0% at 3.60 V triggered shutdown");
        }

        std::fs::write(battery.join("capacity"), "1\n").unwrap();
        std::fs::write(battery.join("voltage_avg"), "3200000\n").unwrap();
        assert_eq!(guard.observe_reading(read_for_guard(&battery, model)), Some(Alert::Low(1)));
        assert_eq!(guard.observe_reading(read_for_guard(&battery, model)), Some(Alert::Critical(1)));
    }

    /// The 10 %/5 % levels: a Pocket started at 4 % with the cell still at 3.75 V gave
    /// no warning at all, the veto dropped the whole reading; later, the voltage down, it switched off with nothing said
    /// before. Now the veto only holds the switch-off back: the warning comes. A vetoed 0 % stays silent (false zero).
    #[test]
    fn a_vetoed_low_reading_still_warns_but_never_switches_off() {
        let root = TestDir::new("lowbat-veto-warns");
        let battery = root.join("battery");
        std::fs::create_dir(&battery).unwrap();
        std::fs::write(battery.join("type"), "Battery").unwrap();
        std::fs::write(battery.join("status"), "Discharging").unwrap();
        let model = Some(crate::device::Model::RgRotate);
        let mut guard = Guard::new(SMALL_CELL);
        std::fs::write(battery.join("capacity"), "4").unwrap();
        std::fs::write(battery.join("voltage_now"), "3750000").unwrap();
        let alerts: Vec<_> = (0..4).filter_map(|_| guard.observe_reading(read_for_guard(&battery, model))).collect();
        assert_eq!(alerts, vec![Alert::Low(4)], "warned once, never switched off at 3.75 V");
        // The voltage falls: two readings in a row and the switch-off.
        std::fs::write(battery.join("voltage_now"), "3550000").unwrap();
        assert_eq!(guard.observe_reading(read_for_guard(&battery, model)), None);
        assert_eq!(guard.observe_reading(read_for_guard(&battery, model)), Some(Alert::Critical(4)));
        // A false zero at a full cell says nothing.
        let mut fresh = Guard::default();
        std::fs::write(battery.join("capacity"), "0").unwrap();
        std::fs::write(battery.join("voltage_now"), "4100000").unwrap();
        assert_eq!((0..4).filter_map(|_| fresh.observe_reading(read_for_guard(&battery, model))).count(), 0);
    }

    /// A charger plugged in after the critical reading but before the switch-off starts keeps the
    /// handheld on; an unreadable battery doesn't stop the switch-off.
    #[test]
    fn a_charger_plugged_in_before_the_switch_off_starts_keeps_the_handheld_on() {
        assert!(!still_switch_off(plugged(4)));
        assert!(still_switch_off(bat(4)));
        assert!(still_switch_off(None));
        // The guard never saw that charger (plugged in and out between two readings): it said Critical once and stays
        // quiet. Started over (`Sleep`'s and the player's re-arm), it asks again after CONFIRM readings.
        let mut g = Guard::default();
        assert_eq!((0..CONFIRM).filter_map(|_| g.observe(bat(1))).last(), Some(Alert::Critical(1)));
        assert_eq!(g.observe(bat(1)), None, "asked once");
        let mut g = Guard::default();
        assert_eq!((0..CONFIRM).filter_map(|_| g.observe(bat(1))).last(), Some(Alert::Critical(1)), "asks again");
    }
}
