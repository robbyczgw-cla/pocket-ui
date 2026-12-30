//! Is the system clock clearly wrong? After a flat battery or a long time off, the Pocket's clock can be far in the
//! past until a time server sets it. Play history, the night light, the dates on saves and Sync's ordering all follow
//! that clock, so Settings → System → Advanced → Time says so, and the shelf says so once ([`SHELF_NOTICE`]).
//!
//! The rule is pure, so the page and the tests share it:
//! - **Wrong**: before 1 January 2026, or before the day this version was built (a clock can't be behind the software
//!   running on it). Needs nothing but the clock.
//! - **Unsynced**: the clock looks plausible, but network time hasn't set it since the start and Wi-Fi is off, so it
//!   may have drifted. Only the Time page says this; the shelf stays quiet for a Pocket that is simply offline. A
//!   clock set by hand since the start (Settings › System › Advanced › Time › Date and time, `manual_time`) is not Unsynced:
//!   the player has just said what time it is.
//!
//! Both lines name the way forward that works offline, the Date and time row, as well as Wi-Fi.

use crate::system_ctl::NtpState;

/// 1 January 2026, 00:00 UTC: no clock of a working Pocket is earlier.
pub const FLOOR_UNIX: i64 = 1_767_225_600;
const DAY: i64 = 86_400;

/// When this was built (build.rs), 0 if unknown.
pub fn built_unix() -> i64 {
    option_env!("POCKETUI_BUILD_UNIX").and_then(|s| s.parse().ok()).unwrap_or(0)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Clock {
    Fine,
    Wrong,
    Unsynced,
}

/// The earliest time that can be right: the floor, or the build day (less a day for the zone) if that is later and a
/// believable date (a build machine with a broken clock must not make every Pocket complain).
pub fn earliest(built: i64) -> i64 {
    if built > FLOOR_UNIX && built < FLOOR_UNIX + 20 * 365 * DAY {
        FLOOR_UNIX.max(built - DAY)
    } else {
        FLOOR_UNIX
    }
}

/// Only the clock: before the earliest possible time is wrong.
pub fn looks_wrong(now: i64, built: i64) -> bool {
    now < earliest(built)
}

/// The clock against network time and Wi-Fi (`wifi`: None where the Pocket has no switch to ask). `by_hand`: set by
/// hand since pocket-ui started.
pub fn check(now: i64, built: i64, ntp: NtpState, wifi: Option<bool>, by_hand: bool) -> Clock {
    if looks_wrong(now, built) {
        Clock::Wrong
    } else if matches!(ntp, NtpState::Waiting | NtpState::Off) && wifi == Some(false) && !by_hand {
        Clock::Unsynced
    } else {
        Clock::Fine
    }
}

/// The line on the Time page; None when the clock is fine. `wifi`: Wi-Fi is on (a time server may answer soon).
pub fn page_line(clock: Clock, wifi: Option<bool>) -> Option<&'static str> {
    let no_chip = crate::device::no_wifi_chip();
    if crate::device::hides_here("set_clock") {
        return page_line_network(clock, wifi, no_chip);
    }
    page_line_in(clock, wifi, no_chip)
}

/// [`page_line`] where only network time sets the clock (no Date and time row to name).
fn page_line_network(clock: Clock, wifi: Option<bool>, no_chip: bool) -> Option<&'static str> {
    match (clock, wifi) {
        (Clock::Fine, _) => None,
        (Clock::Wrong, _) if no_chip => Some("The clock looks wrong. Play history, the night light and the dates on saves follow it."),
        (Clock::Unsynced, _) if no_chip => None,
        (Clock::Wrong, Some(true)) => Some("The clock looks wrong. Play history, the night light and the dates on saves follow it. Network time will set it over Wi-Fi."),
        (Clock::Wrong, _) => Some("The clock looks wrong. Play history, the night light and the dates on saves follow it. Turn Wi-Fi on so network time can set it."),
        (Clock::Unsynced, _) => Some("Wi-Fi is off, and no time server has set the clock since it started, so it may be a little off. Turn Wi-Fi on."),
    }
}

/// [`page_line`] with the handheld's lack of Wi-Fi given (`device::no_wifi_chip`): there the clock is set by hand only,
/// and "turn Wi-Fi on" would send the player looking for something it doesn't have.
pub fn page_line_in(clock: Clock, wifi: Option<bool>, no_chip: bool) -> Option<&'static str> {
    match (clock, wifi) {
        (Clock::Fine, _) => None,
        (Clock::Wrong, _) if no_chip => Some("The clock looks wrong. Play history, the night light and the dates on saves follow it. Set it under Date and time."),
        (Clock::Unsynced, _) if no_chip => Some("No Wi-Fi here, so set the clock manually."),
        (Clock::Wrong, Some(true)) => Some("The clock looks wrong. Play history, the night light and the dates on saves follow it. Set it under Date and time, or wait for network time to set it over Wi-Fi."),
        (Clock::Wrong, _) => Some("The clock looks wrong. Play history, the night light and the dates on saves follow it. Set it under Date and time, or turn Wi-Fi on."),
        (Clock::Unsynced, _) => Some("Wi-Fi is off, and no time server has set the clock since it started, so it may be a little off. Set it under Date and time, or turn Wi-Fi on."),
    }
}

/// The notice on the shelf, once, when the clock is wrong.
/// A goes to the Time page (`notice::Go::Time`), so the line names no menu.
pub const SHELF_NOTICE: &str = "The clock looks wrong, so play history and save dates will be off. Connect to Wi-Fi or set it now.";
/// [`SHELF_NOTICE`] on a handheld without Wi-Fi (`device::no_wifi_chip`).
pub const SHELF_NOTICE_NO_WIFI: &str = "The clock looks wrong, so play history and save dates will be off. Set it now.";

/// [`SHELF_NOTICE`] where only network time sets the clock.
pub const SHELF_NOTICE_NETWORK: &str = "The clock looks wrong, so play history and save dates will be off. Connect to Wi-Fi.";

/// [`SHELF_NOTICE`] in the dArkOS port: the clock is dArkOS's (no Time row there, `darkos::LEAVES_OUT`).
pub const SHELF_NOTICE_DARKOS: &str = "The clock looks wrong, so play history and save dates will be off. Set it in dArkOS.";

/// The shelf's notice on this handheld.
pub fn shelf_notice() -> Option<&'static str> {
    let no_wifi = crate::device::no_wifi_chip();
    if crate::device::hides_here("set_clock") {
        // Without Wi-Fi there is nothing the player could do.
        return (!no_wifi).then_some(SHELF_NOTICE_NETWORK);
    }
    let keeps_time = !no_wifi || persistent_clock(crate::device::current().model, crate::rtc::for_time(std::path::Path::new(crate::rtc::SYSFS)).is_some());
    shelf_notice_in(crate::device::darkos_port(), no_wifi, keeps_time)
}

fn persistent_clock(model: Option<crate::device::Model>, rtc: bool) -> bool {
    // The R36S can expose the RK817's RTC for wake alarms without a separate battery to keep time. Every RK3326 row has the same
    // RK817 PMIC in its ROCKNIX tree (G350, EE clone, RGB20S, RGB10X); none is known to have a cell for it, so they count the same.
    rtc && !model.is_some_and(crate::device::Model::is_rk3326)
}

fn shelf_notice_in(darkos: bool, no_wifi: bool, keeps_time: bool) -> Option<&'static str> {
    if no_wifi && !keeps_time {
        return None;
    }
    Some(if darkos { SHELF_NOTICE_DARKOS } else if no_wifi { SHELF_NOTICE_NO_WIFI } else { SHELF_NOTICE })
}

/// Whether a game goes by the clock for its day and night (berries that grow, shops that open, a town that sleeps): the
/// Pokémon games with a clock on the Game Boy Color, Game Boy Advance, DS and 3DS, Animal Crossing and Boktai. By its
/// name (`search::fold`, tags in brackets left out), on the systems these games are for.
pub fn keeps_time(system: &str, name: &str) -> bool {
    const POKEMON: &[&str] = &[
        "gold", "silver", "crystal", "ruby", "sapphire", "emerald", "diamond", "pearl", "platinum", "heartgold", "soulsilver",
        "black", "white", "x", "y", "sun", "moon", "ultra", "omega", "alpha",
    ];
    if !matches!(system, "gb" | "gbc" | "gba" | "nds" | "3ds" | "gamecube" | "gc" | "n64") {
        return false;
    }
    let title = crate::search::fold(&crate::search::clean_title(name).0);
    let words: Vec<&str> = title.split(' ').collect();
    // Pinball Ruby & Sapphire has no clock.
    let pokemon = words.first() == Some(&"pokemon") && !words.contains(&"pinball") && words.iter().skip(1).any(|w| POKEMON.contains(w));
    pokemon || title.contains("animal crossing") || title.contains("doubutsu no mori") || title.starts_with("boktai")
}

/// The question before such a game when the clock looks wrong (`App::clock_first`): A sets the clock, B plays anyway.
pub fn before_game(name: &str) -> String {
    format!("The clock isn't set yet. {name} uses it for day and night. Set it first?")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 0.9 (#7): the games that go by the clock, by the names players' files have.
    #[test]
    fn games_that_go_by_the_clock_are_known_by_their_names() {
        for (system, name) in [
            ("gbc", "Pokemon - Crystal Version (USA, Europe) (Rev 1)"),
            ("gbc", "Pokémon Gold"),
            ("gb", "Pokemon - Silver Version (USA, Europe) (SGB Enhanced) (GB Compatible)"),
            ("gba", "Pokemon - Emerald Version (USA, Europe)"),
            ("gba", "0902 - Pokemon Ruby (USA)"),
            ("gba", "Boktai - The Sun Is in Your Hand (USA)"),
            ("nds", "Pokemon - HeartGold Version (USA)"),
            ("nds", "Animal Crossing - Wild World (USA, Australia)"),
            ("3ds", "Pokemon X"),
            ("gamecube", "Animal Crossing (USA)"),
        ] {
            assert!(keeps_time(system, name), "{system}: {name}");
        }
        for (system, name) in [
            ("gba", "Pokemon - FireRed Version (USA, Europe)"),
            ("gb", "Pokemon - Red Version (USA, Europe)"),
            ("gbc", "Pokemon Pinball (USA)"),
            ("nds", "Pokemon Mystery Dungeon - Explorers of Sky (USA)"),
            ("snes", "Pokemon Gold"),
            ("gba", "Golden Sun (USA)"),
            ("gba", "Pokemon Pinball - Ruby & Sapphire (USA)"),
        ] {
            assert!(!keeps_time(system, name), "{system}: {name}");
        }
    }

    #[test]
    fn r36s_test7_a_clock_that_cannot_stay_set_does_not_interrupt_the_shelf() {
        for board in crate::device::RK3326_BOARDS {
            assert!(!persistent_clock(Some(crate::device::Model::Rk3326(board)), true), "{}", board.key);
        }
        assert!(persistent_clock(None, true));
        assert!(!persistent_clock(None, false));
        assert_eq!(shelf_notice_in(false, true, false), None);
        assert_eq!(shelf_notice_in(false, true, true), Some(SHELF_NOTICE_NO_WIFI));
        assert_eq!(shelf_notice_in(false, false, false), Some(SHELF_NOTICE));
        assert_eq!(shelf_notice_in(true, true, true), Some(SHELF_NOTICE_DARKOS));
        assert!(page_line_in(Clock::Wrong, None, true).unwrap().contains("Date and time"));
    }

    // 2026-10-25 12:00 UTC
    const BUILT: i64 = 1_792_929_600;

    #[test]
    fn a_clock_before_2026_or_before_the_build_is_wrong() {
        assert!(looks_wrong(0, BUILT), "the epoch: a dead RTC");
        assert!(looks_wrong(FLOOR_UNIX - 1, 0), "2025 without a build date");
        assert!(!looks_wrong(FLOOR_UNIX, 0));
        assert!(looks_wrong(BUILT - 2 * DAY, BUILT), "older than the software");
        assert!(!looks_wrong(BUILT - DAY / 2, BUILT), "the zone's slack: not complained about");
        assert!(!looks_wrong(BUILT + 400 * DAY, BUILT));
    }

    #[test]
    fn a_build_date_that_cannot_be_right_is_ignored() {
        assert_eq!(earliest(0), FLOOR_UNIX);
        assert_eq!(earliest(5), FLOOR_UNIX, "a build computer whose clock was at the start of 1970");
        assert_eq!(earliest(FLOOR_UNIX + 30 * 365 * DAY), FLOOR_UNIX, "or in 2056");
        assert_eq!(earliest(BUILT), BUILT - DAY);
    }

    #[test]
    fn offline_with_a_plausible_clock_is_only_unsynced() {
        let now = BUILT + 3 * DAY;
        assert_eq!(check(now, BUILT, NtpState::Synced, Some(true), false), Clock::Fine);
        assert_eq!(check(now, BUILT, NtpState::Synced, Some(false), false), Clock::Fine, "it was set; Wi-Fi off now is fine");
        assert_eq!(check(now, BUILT, NtpState::Waiting, Some(true), false), Clock::Fine, "Wi-Fi is on: it will be set");
        assert_eq!(check(now, BUILT, NtpState::Waiting, Some(false), false), Clock::Unsynced);
        assert_eq!(check(now, BUILT, NtpState::Off, Some(false), false), Clock::Unsynced);
        assert_eq!(check(now, BUILT, NtpState::Unknown, None, false), Clock::Fine, "nothing known: nothing said");
        assert_eq!(check(5, BUILT, NtpState::Synced, Some(true), false), Clock::Wrong, "wrong wins over everything");
    }

    #[test]
    fn a_clock_set_by_hand_is_fine_offline_unless_it_is_still_wrong() {
        let now = BUILT + 3 * DAY;
        assert_eq!(check(now, BUILT, NtpState::Waiting, Some(false), true), Clock::Fine, "the player said what time it is");
        assert_eq!(check(now, BUILT, NtpState::Off, Some(false), true), Clock::Fine);
        assert_eq!(check(5, BUILT, NtpState::Waiting, Some(false), true), Clock::Wrong, "set by hand, but still before the build");
    }

    #[test]
    fn every_problem_has_a_line_with_a_way_forward_offline() {
        assert_eq!(page_line(Clock::Fine, Some(false)), None);
        for wifi in [Some(false), None, Some(true)] {
            assert!(page_line(Clock::Wrong, wifi).unwrap().contains("Set it under Date and time"), "{wifi:?}");
        }
        assert!(page_line(Clock::Wrong, Some(false)).unwrap().contains("turn Wi-Fi on"));
        assert!(!page_line(Clock::Wrong, Some(true)).unwrap().contains("turn Wi-Fi on"), "it is on already");
        let unsynced = page_line(Clock::Unsynced, Some(false)).unwrap();
        assert!(unsynced.contains("Wi-Fi is off") && unsynced.contains("Date and time"));
        // A on the card goes to the Time page: the line names Wi-Fi and setting it, no menu path.
        assert!(SHELF_NOTICE.contains("Wi-Fi") && SHELF_NOTICE.contains("set it now") && !SHELF_NOTICE.contains("Settings ›"));
    }
}
