//! Settings → System → Sleep & power: when the screen goes off, when the Pocket sleeps and switches off, and what
//! the power button does (docs/SLEEP.md, "Sleep & power settings"). One page in the manner of NextUI's System
//! settings (Screen timeout, Suspend timeout): the times of the two sleep steps, the switch-off after sleeping, and
//! the power button's short press and hold.
//!
//! The choices live in `<data>/sleep.json` with `sleep.rs`, which acts on them (`Sleep::set_config`). Files from
//! before this page (2026-10-26) had only `light_after` (minutes: Off, 1, 3, 5) and `off_after`: `light_after` becomes
//! the screen-off time as it was (3 min stays 3 min, although the page's own choices go 30 s, 1, 2, 5 min), and it is
//! still written, rounded up to whole minutes, so an older pocket-ui (the rescue page's "previous version") reads the
//! same time. Nothing here touches the system: every path is a plain test; painting is in `app_sleep_power.rs`.

use serde::{Deserialize, Deserializer, Serialize};

use crate::pad::Button;

/// Screen off after (seconds without input; None = never).
pub const SCREEN_OFF_CHOICES: [Option<u32>; 5] = [None, Some(30), Some(60), Some(120), Some(300)];
/// 2 min. NextUI turns its screen off after 60 s, a phone after 30 s to a minute; but here a game pauses when the
/// screen goes off, and a long cutscene, a text to read or a race replay can go a minute without a button. Two
/// minutes keep those running and still save the battery a minute sooner than the 3 min of before.
pub const SCREEN_OFF_DEFAULT: Option<u32> = Some(120);
/// Sleep after (minutes with the screen off before the Pocket sleeps; None = never).
pub const SLEEP_AFTER_CHOICES: [Option<u32>; 5] = [None, Some(1), Some(2), Some(5), Some(15)];
/// 2 min, as it was fixed before the setting: long enough to pick the Pocket up again without waiting for a wake.
pub const SLEEP_AFTER_DEFAULT: Option<u32> = Some(2);

/// What a short press of the power button does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ShortPress {
    /// Save the game and suspend (handhelds and phones do this).
    #[default]
    Sleep,
    /// Only the screen goes dark: the game and its sound keep running (`sleep.rs`, `Sleep::screen_off_now`).
    ScreenOff,
}

/// What holding the power button (`powerkey::LONG_PRESS`) does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Hold {
    /// The power menu (Sleep, Restart, Power off, …), as on Android.
    #[default]
    Menu,
    /// Sleep, when the button is let go; the power menu stays in the quick settings ("Power…").
    Sleep,
}

/// What closing the RG Rotate's swivel does (`device::Model::lid_turns_screen`; its hall sensor's `SW_LID`, 1 = turned over
/// the buttons). 02.12.2026: "open = wake, close = sleep". Only that device shows the row (`rows`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Swivel {
    /// The screen goes dark and the game pauses, as after a while without input (`Sleep::on_lid`); opening it wakes.
    #[default]
    Sleep,
    /// The picture turns with the screen and everything goes on (the behaviour before this setting).
    Turn,
}

impl Swivel {
    pub const ALL: [Swivel; 2] = [Swivel::Sleep, Swivel::Turn];

    pub fn label(self) -> &'static str {
        match self {
            Swivel::Sleep => "Sleep",
            Swivel::Turn => "Rotate picture",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Swivel::Sleep => "sleep",
            Swivel::Turn => "turn",
        }
    }
}

impl ShortPress {
    pub const ALL: [ShortPress; 2] = [ShortPress::Sleep, ShortPress::ScreenOff];

    pub fn label(self) -> &'static str {
        match self {
            ShortPress::Sleep => "Sleep",
            ShortPress::ScreenOff => "Screen off",
        }
    }

    fn key(self) -> &'static str {
        match self {
            ShortPress::Sleep => "sleep",
            ShortPress::ScreenOff => "screen_off",
        }
    }
}

impl Hold {
    pub const ALL: [Hold; 2] = [Hold::Menu, Hold::Sleep];

    pub fn label(self) -> &'static str {
        match self {
            Hold::Menu => "Power menu",
            Hold::Sleep => "Sleep",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Hold::Menu => "menu",
            Hold::Sleep => "sleep",
        }
    }
}

/// Everything on the page, as `sleep.json` keeps it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "Stored", into = "Stored")]
pub struct Config {
    /// Seconds without input before the screen goes off (light sleep); None = never.
    pub screen_off: Option<u32>,
    /// Minutes with the screen off before the system suspends (deep sleep); None = never.
    pub sleep_after: Option<u32>,
    /// Minutes in deep sleep (or dark, where the screen only goes off) before the Pocket saves and switches off (`auto_off`); None = never.
    pub off_after: Option<u32>,
    pub short_press: ShortPress,
    pub hold: Hold,
    /// The RG Rotate's swivel closed (`Swivel`); kept on every device, acted on only where the lid turns the screen.
    pub swivel: Swivel,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            screen_off: SCREEN_OFF_DEFAULT,
            sleep_after: SLEEP_AFTER_DEFAULT,
            off_after: crate::auto_off::DEFAULT,
            short_press: ShortPress::default(),
            hold: Hold::default(),
            swivel: Swivel::default(),
        }
    }
}

/// `sleep.json` as written. The times are numbers with 0 for never, so that a missing key (a file from before) and
/// "never" are told apart; `light_after` is the old key, read when `screen_off_secs` is missing and still written.
#[derive(Serialize, Deserialize)]
struct Stored {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    screen_off_secs: Option<u32>,
    /// Some(None): written as null, "Off". None: not in the file.
    #[serde(default, deserialize_with = "present")]
    light_after: Option<Option<u32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sleep_after_min: Option<u32>,
    /// Hours, as every version before 15 and 30 min came wrote it (still written, rounded up, for an older version):
    /// 1, 3 or 8 is read as 60, 180 or 480 min; `off_after_min` wins where it is there.
    #[serde(default = "default_off")]
    off_after: Option<u32>,
    /// Minutes, 0 for never (15 and 30 min are choices: on the Brick first, then on every handheld).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    off_after_min: Option<u32>,
    /// Words, not an enum, so that a value of a newer version leaves the rest of the file readable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    short_press: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hold: Option<String>,
    /// The Brick's own card: the power button's short press as the player chose it ("sleep", "screen_off"). Apart from
    /// `short_press`, which 0.3.x wrote as "screen_off" for everyone (it was no choice then); missing = `BRICK_POWER_DEFAULT`.
    #[cfg(feature = "brick")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    power_button: Option<String>,
    /// The TrimUI card's own Sleep after (minutes, 0 for never). Apart from `sleep_after_min`, which every version without
    /// idle sleep on that card wrote as 0 for everyone; missing = `Stored::sleep_after_for`.
    #[cfg(feature = "brick")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    card_sleep_after_min: Option<u32>,
    /// `Swivel`'s word; missing = Sleep.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    swivel: Option<String>,
}

#[cfg(feature = "brick")]
impl Stored {
    /// The short press as kept: on the Brick's own card its own key (`power_button`), never 0.3.x's forced `short_press`.
    fn short_press_for(&self, brick_card: bool) -> ShortPress {
        let find = |k: &Option<String>| ShortPress::ALL.into_iter().find(|p| k.as_deref() == Some(p.key()));
        if brick_card {
            find(&self.power_button).unwrap_or(BRICK_POWER_DEFAULT)
        } else {
            find(&self.short_press).unwrap_or_default()
        }
    }

    /// Sleep after as kept: on the TrimUI card its own key. A file from before that key gets the default every handheld has,
    /// unless its player had chosen Screen off for the power button: someone who turned real sleep down keeps the dark
    /// screen until they set a time.
    fn sleep_after_for(&self, brick_card: bool) -> Option<u32> {
        if !brick_card {
            return self.sleep_after_min.map_or(SLEEP_AFTER_DEFAULT, never_is_zero);
        }
        match self.card_sleep_after_min {
            Some(minutes) => never_is_zero(minutes),
            None if self.short_press_for(true) == ShortPress::ScreenOff => None,
            None => SLEEP_AFTER_DEFAULT,
        }
    }
}

/// The Brick's power button before the player chooses (`Stored::power_button`).
#[cfg(feature = "brick")]
pub const BRICK_POWER_DEFAULT: ShortPress = ShortPress::Sleep;

/// The TrimUI handhelds' own card: it sleeps for real (`brick-suspend`), by the power button (which can also only turn the
/// screen off) and Sleep after a while in the dark. Under a host's card, and on every other device: false.
pub fn brick_choice() -> bool {
    #[cfg(feature = "brick")]
    return crate::device::brick() && crate::brick_profile::standalone();
    #[cfg(not(feature = "brick"))]
    false
}

/// What the Brick's short press does now, for the pages that only show it (power menu): set by `Sleep` with its config.
#[cfg(feature = "brick")]
static BRICK_SLEEPS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(feature = "brick")]
pub fn note_power_button(c: &Config) {
    BRICK_SLEEPS.store(brick_choice() && c.short_press == ShortPress::Sleep, std::sync::atomic::Ordering::Relaxed);
}

/// The power button (and the power menu's first entry) sleeps for real, though the device is screen-only otherwise.
pub fn power_sleeps() -> bool {
    #[cfg(feature = "brick")]
    return BRICK_SLEEPS.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(not(feature = "brick"))]
    false
}

fn default_off() -> Option<u32> {
    crate::auto_off::DEFAULT.map(|m| m.div_ceil(60))
}

/// A key that is there, even as null.
fn present<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Option<u32>>, D::Error> {
    Option::<u32>::deserialize(d).map(Some)
}

fn never_is_zero(v: u32) -> Option<u32> {
    (v > 0).then_some(v)
}

impl From<Stored> for Config {
    fn from(s: Stored) -> Config {
        let screen_off = match (s.screen_off_secs, s.light_after) {
            (Some(secs), _) => never_is_zero(secs),
            // Before this page: the minutes of Settings → System → Battery's "Sleep after".
            (None, Some(minutes)) => minutes.filter(|m| *m > 0).map(|m| m.saturating_mul(60)),
            (None, None) => SCREEN_OFF_DEFAULT,
        };
        Config {
            screen_off,
            #[cfg(feature = "brick")]
            sleep_after: s.sleep_after_for(brick_choice()),
            #[cfg(not(feature = "brick"))]
            sleep_after: s.sleep_after_min.map_or(SLEEP_AFTER_DEFAULT, never_is_zero),
            off_after: match s.off_after_min { Some(m) => never_is_zero(m), None => s.off_after.map(|h| h.saturating_mul(60)) },
            #[cfg(feature = "brick")]
            short_press: s.short_press_for(brick_choice()),
            #[cfg(not(feature = "brick"))]
            short_press: ShortPress::ALL.into_iter().find(|p| s.short_press.as_deref() == Some(p.key())).unwrap_or_default(),
            hold: Hold::ALL.into_iter().find(|h| s.hold.as_deref() == Some(h.key())).unwrap_or_default(),
            swivel: Swivel::ALL.into_iter().find(|w| s.swivel.as_deref() == Some(w.key())).unwrap_or_default(),
        }
    }
}

impl From<Config> for Stored {
    fn from(c: Config) -> Stored {
        Stored {
            screen_off_secs: Some(c.screen_off.unwrap_or(0)),
            light_after: Some(c.screen_off.map(|s| s.div_ceil(60))),
            sleep_after_min: Some(c.sleep_after.unwrap_or(0)),
            off_after: c.off_after.map(|m| m.div_ceil(60)),
            off_after_min: Some(c.off_after.unwrap_or(0)),
            short_press: Some(c.short_press.key().into()),
            hold: Some(c.hold.key().into()),
            #[cfg(feature = "brick")]
            power_button: brick_choice().then(|| c.short_press.key().into()),
            #[cfg(feature = "brick")]
            card_sleep_after_min: brick_choice().then(|| c.sleep_after.unwrap_or(0)),
            swivel: Some(c.swivel.key().into()),
        }
    }
}

/// "Never", "30 s", "1 min", "2 min"; a time from an older file that is no choice here as it is ("3 min", "90 s").
pub fn screen_off_label(secs: Option<u32>) -> String {
    match secs {
        None => "Never".into(),
        Some(s) if s % 60 == 0 => format!("{} min", s / 60),
        Some(s) => format!("{s} s"),
    }
}

/// "Never", "1 min", "15 min".
pub fn sleep_after_label(minutes: Option<u32>) -> String {
    minutes.map_or("Never".into(), |m| format!("{m} min"))
}

/// The next choice of `choices` from `now` in the direction of `delta`, stopping at the ends; `round` (A) goes on from
/// the last to the first. A value that is no choice (an older file's 3 min) goes to its neighbour on that side. Never
/// (None) is the first choice and counts as the lowest.
fn step_time(choices: &[Option<u32>], now: Option<u32>, delta: i32, round: bool) -> Option<u32> {
    let key = |v: Option<u32>| v.map_or(0u64, |n| n as u64 + 1);
    let next = if delta < 0 {
        choices.iter().rev().find(|c| key(**c) < key(now)).copied()
    } else {
        choices.iter().find(|c| key(**c) > key(now)).copied()
    };
    match next {
        Some(v) => v,
        None if round && delta > 0 => choices[0],
        None => now,
    }
}

fn step_of<T: Copy + PartialEq>(choices: &[T], now: T, delta: i32, round: bool) -> T {
    let n = choices.len() as i32;
    let i = choices.iter().position(|c| *c == now).unwrap_or(0) as i32;
    let j = i + delta.signum();
    if round {
        choices[j.rem_euclid(n) as usize]
    } else {
        choices[j.clamp(0, n - 1) as usize]
    }
}

/// A row of the page, top to bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Row {
    ScreenOff,
    SleepAfter,
    SwitchOff,
    ShortPress,
    Hold,
    /// The RG Rotate only (`ROTATE_ROWS`): what closing the swivel does.
    Swivel,
}

/// Kept short enough for the settings page in both languages.
pub const NO_SLEEP: &str = "System sleep isn't supported here; turns off the screen instead.";
/// Shown when the `no-autosuspend` testing marker disables idle deep sleep on a handheld that otherwise suspends.
pub const AUTOSUSPEND_OFF: &str = "Sleep is off for testing.";
/// The Brick's own card: the system could sleep, but it has not been proven on this firmware, and a game is never put at risk, so
/// the screen goes off instead. Said as what happens (under Screen off in the power menu too), in one line on the Sleep & power page:
/// at two the selected row's explanation was cut to one line with "…" (settings walk 06.11.).
#[cfg(feature = "brick")]
const NO_SLEEP_BRICK: &str = "Turns the screen off and pauses the game. Power wakes it.";

/// `NO_SLEEP` for this device.
#[cfg(feature = "brick")]
pub fn no_sleep() -> &'static str {
    #[cfg(feature = "brick")]
    if crate::device::brick() {
        return NO_SLEEP_BRICK;
    }
    NO_SLEEP
}
const SCREEN_ONLY_ROWS: [Row; 3] = [Row::ScreenOff, Row::SwitchOff, Row::ShortPress];
/// The TrimUI card: Sleep after too; holding the power key is always the power menu there.
const CARD_ROWS: [Row; 4] = [Row::ScreenOff, Row::SleepAfter, Row::SwitchOff, Row::ShortPress];
/// The RG Rotate (screen-only, with a swivel): its row after the times, before the power button's heading.
pub const ROTATE_ROWS: [Row; 4] = [Row::ScreenOff, Row::SwitchOff, Row::Swivel, Row::ShortPress];

pub fn rows() -> &'static [Row] {
    rows_on(crate::device::current(), brick_choice())
}

/// The page's rows on `device`: the Swivel closed row only where the lid switch turns the screen (the RG Rotate).
pub fn rows_for(device: &crate::device::Device) -> &'static [Row] {
    rows_on(device, false)
}

/// `rows_for`; `own_card`: `brick_choice`.
fn rows_on(device: &crate::device::Device, own_card: bool) -> &'static [Row] {
    if own_card {
        &CARD_ROWS
    } else if device.lid_turns_screen() && device.screen_off_only() {
        &ROTATE_ROWS
    } else if device.screen_off_only() {
        &SCREEN_ONLY_ROWS
    } else {
        &ROWS
    }
}

pub const ROWS: [Row; 5] = [Row::ScreenOff, Row::SleepAfter, Row::SwitchOff, Row::ShortPress, Row::Hold];


impl Row {
    pub fn label(self) -> &'static str {
        match self {
            Row::ScreenOff => "Screen off after",
            Row::SleepAfter => "Sleep after",
            Row::SwitchOff if crate::device::current().screen_off_only() => "Switch off after",
            Row::SwitchOff => "Switch off after sleeping",
            // Under the heading "Power button" (`starts_group`).
            Row::ShortPress => "Short press",
            Row::Hold => "Hold",
            Row::Swivel => "Swivel closed",
        }
    }

    /// Where the power button's rows begin: a heading line goes over them.
    pub fn starts_group(self) -> bool {
        self == Row::ShortPress
    }
}

impl Config {
    /// Ignore old suspend/button settings on SM8550; keep the user's explicit power-off time.
    pub fn for_device(self, screen_only: bool) -> Self {
        self.for_card(screen_only, brick_choice())
    }

    /// `for_device`; `own_card`: `brick_choice`. That card sleeps for real, so the player's Sleep after and short press stay.
    pub fn for_card(mut self, screen_only: bool, own_card: bool) -> Self {
        if screen_only {
            if !own_card {
                self.sleep_after = None;
                self.short_press = ShortPress::ScreenOff;
            }
            self.hold = Hold::Menu;
        }
        self
    }

    /// The row can be changed on this device (the power button's rows are fixed where it only turns the screen off).
    pub fn adjustable(row: Row) -> bool {
        let fixed = match row {
            Row::Hold => true,
            Row::SleepAfter | Row::ShortPress => !brick_choice(),
            _ => false,
        };
        !(fixed && crate::device::current().screen_off_only())
    }

    /// The value of `row` as the page shows it.
    pub fn value(&self, row: Row) -> String {
        match row {
            Row::ScreenOff => screen_off_label(self.screen_off),
            Row::SleepAfter => sleep_after_label(self.sleep_after),
            Row::SwitchOff => crate::auto_off::label(self.off_after),
            Row::ShortPress => self.short_press.label().into(),
            Row::Hold => self.hold.label().into(),
            Row::Swivel => self.swivel.label().into(),
        }
    }

    /// `row` one choice on: Left/Right (`delta`) stop at the ends, A (`round`) goes from the last to the first.
    pub fn step(&mut self, row: Row, delta: i32, round: bool) {
        if !Self::adjustable(row) {
            return;
        }
        match row {
            Row::ScreenOff => self.screen_off = step_time(&SCREEN_OFF_CHOICES, self.screen_off, delta, round),
            Row::SleepAfter => self.sleep_after = step_time(&SLEEP_AFTER_CHOICES, self.sleep_after, delta, round),
            Row::SwitchOff => self.off_after = step_time(&crate::auto_off::CHOICES, self.off_after, delta, round),
            Row::ShortPress => self.short_press = step_of(&ShortPress::ALL, self.short_press, delta, round),
            Row::Hold => self.hold = step_of(&Hold::ALL, self.hold, delta, round),
            Row::Swivel => self.swivel = step_of(&Swivel::ALL, self.swivel, delta, round),
        }
    }

    /// What the selected row does with its value now: the lines under the rows.
    pub fn explain(&self, row: Row) -> &'static str {
        if crate::device::current().screen_off_only() && row == Row::SwitchOff {
            return "Saves your game and powers off after this long with the screen off on battery.";
        }
        match row {
            Row::ScreenOff if self.screen_off.is_none() => {
                "Screen stays on. A short press of Power still sleeps or turns it off."
            }
            Row::ScreenOff => "Turns the screen off and pauses your game after this idle time. Press any button to wake.",
            Row::SleepAfter if self.sleep_after.is_none() => {
                "When the screen turns off by itself, the Pocket stays awake until you press a button (uses battery)."
            }
            Row::SleepAfter => "Wait time after screen-off before deep sleep. Saves your game first; Power wakes it.",
            Row::SwitchOff => crate::auto_off::explain(self.off_after),
            #[cfg(feature = "brick")]
            Row::ShortPress if brick_choice() => match self.short_press {
                ShortPress::Sleep => "Saves your game and puts the Brick to sleep. Power wakes it straight to the pause menu.",
                ShortPress::ScreenOff => "Turns off only the screen while pausing your game. Power turns it back on.",
            },
            Row::ShortPress => match self.short_press {
                ShortPress::Sleep => "Saves your game and sleeps the Pocket. Press Power to wake.",
                ShortPress::ScreenOff => "Turns off only the screen; game and audio keep running. Press any button to wake.",
            },
            Row::Swivel => match self.swivel {
                Swivel::Sleep => "Turns the screen off and pauses your game when closed. Open it to wake.",
                Swivel::Turn => "Only rotates the picture when closed; the screen stays on and your game keeps running.",
            },
            Row::Hold => match self.hold {
                Hold::Menu => "Hold ~1 s for the power menu: Sleep, Restart, Power off, Restart pocket-ui.",
                Hold::Sleep => "Holding Power also sleeps the Pocket. The power menu stays in Quick settings › Power…",
            },
        }
    }
}

/// What a press on the page asks the App to do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Nothing,
    Close,
    /// Keep and apply these choices.
    Save(Config),
}

/// The page: the selected row and the choices as shown.
#[derive(Clone, Copy, Debug)]
pub struct Page {
    pub sel: usize,
    pub config: Config,
}

impl Page {
    pub fn new(config: Config) -> Page {
        Page {
            sel: 0,
            config: config.for_device(crate::device::current().screen_off_only()),
        }
    }

    pub fn row(&self) -> Row {
        rows()[self.sel.min(rows().len() - 1)]
    }

    /// Up/Down move round, Left/Right change and stop at the ends, A goes on to the next choice (round), B closes.
    pub fn press(&mut self, b: Button, confirm: Button, cancel: Button) -> Action {
        let n = rows().len();
        let (delta, round) = match b {
            Button::Up => {
                self.sel = (self.sel + n - 1) % n;
                return Action::Nothing;
            }
            Button::Down => {
                self.sel = (self.sel + 1) % n;
                return Action::Nothing;
            }
            b if b == cancel => return Action::Close,
            Button::Left => (-1, false),
            Button::Right => (1, false),
            b if b == confirm => (1, true),
            _ => return Action::Nothing,
        };
        let before = self.config;
        self.config.step(self.row(), delta, round);
        if self.config == before {
            Action::Nothing
        } else {
            Action::Save(self.config)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Button = Button::East;
    const B: Button = Button::South;

    fn parse(json: &str) -> Config {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn screen_only_normalises_old_sleep_choices_but_keeps_the_explicit_off_timer() {
        let old = Config { sleep_after: Some(1), off_after: Some(480), short_press: ShortPress::Sleep, hold: Hold::Sleep, ..Config::default() };
        let safe = old.for_device(true);
        assert_eq!((safe.sleep_after, safe.short_press, safe.hold), (None, ShortPress::ScreenOff, Hold::Menu));
        assert_eq!(safe.off_after, Some(480));
        assert_eq!(old.for_device(false), old, "SM8250 settings stay exactly as before");
    }

    /// 02.12.2026 "open = wake, close = sleep": only the RG Rotate shows Swivel closed (Sleep by default), after the
    /// times and before the power button's heading; every other device keeps its rows exactly.
    #[test]
    fn only_the_rotate_has_the_swivel_row_and_it_sleeps_by_default() {
        use crate::device::from_override;
        assert_eq!(rows_for(&from_override("rgrotate")), &ROTATE_ROWS);
        assert_eq!(ROTATE_ROWS.iter().position(|r| *r == Row::Swivel), Some(2));
        assert!(ROTATE_ROWS[3].starts_group(), "the power button's rows stay under their heading");
        for other in ["rg556", "miniv2", "odin2mini", "flip2", "rg35xx-sp", ""] {
            assert!(!rows_for(&from_override(other)).contains(&Row::Swivel), "{other:?}");
        }
        assert_eq!(rows_for(&from_override("rg556")), &SCREEN_ONLY_ROWS);
        assert_eq!(rows_for(&from_override("miniv2")), &ROWS);
        let c = Config::default();
        assert_eq!((c.swivel, Row::Swivel.label(), c.value(Row::Swivel).as_str()), (Swivel::Sleep, "Swivel closed", "Sleep"));
        assert!(Config::adjustable(Row::Swivel), "a choice on every device that shows it");
        let mut c = c;
        c.step(Row::Swivel, 1, false);
        assert_eq!(c.value(Row::Swivel), "Rotate picture");
        assert!(c.explain(Row::Swivel).contains("rotates the picture"));
        c.step(Row::Swivel, 1, true);
        assert_eq!(c.swivel, Swivel::Sleep, "A goes round");
        assert!(c.explain(Row::Swivel).contains("Open it to wake"));
    }

    /// Files from before the setting (and a word of a newer version) read as Sleep; the choice is kept as a word.
    #[test]
    fn the_swivel_choice_is_kept_and_an_older_file_sleeps() {
        assert_eq!(parse(r#"{"screen_off_secs":60}"#).swivel, Swivel::Sleep);
        assert_eq!(parse(r#"{"swivel":"sideways"}"#).swivel, Swivel::Sleep);
        let turn = Config { swivel: Swivel::Turn, ..Config::default() };
        let json = serde_json::to_string(&turn).unwrap();
        assert!(json.contains(r#""swivel":"turn""#), "{json}");
        assert_eq!(parse(&json), turn);
        assert_eq!(turn.for_device(true).swivel, Swivel::Turn, "screen-only keeps it");
    }

    #[test]
    fn the_defaults_are_two_minutes_two_minutes_no_switch_off_sleep_and_the_power_menu() {
        let c = Config::default();
        assert_eq!(c.screen_off, Some(120));
        assert_eq!(c.sleep_after, Some(2));
        assert_eq!(c.off_after, None, "Switch off after sleeping is opt-in: a sleeping Pocket stays asleep");
        assert_eq!((c.short_press, c.hold), (ShortPress::Sleep, Hold::Menu), "what handhelds and phones do");
        assert_eq!(parse("{}"), c, "no file, or an empty one");
    }

    #[test]
    fn a_file_from_before_the_page_keeps_its_time() {
        // Settings → System → Battery's "Sleep after": Off, 1, 3 (the old default), 5 min.
        assert_eq!(parse(r#"{"light_after":3,"off_after":3}"#).screen_off, Some(180), "3 min stays 3 min");
        assert_eq!(parse(r#"{"light_after":1}"#).screen_off, Some(60));
        assert_eq!(parse(r#"{"light_after":5,"off_after":8}"#).screen_off, Some(300));
        assert_eq!(parse(r#"{"light_after":null}"#).screen_off, None, "Off is Never");
        let old = parse(r#"{"light_after":3,"off_after":null}"#);
        assert_eq!(old.off_after, None, "Switch off after sleeping: Off");
        assert_eq!(parse(r#"{"off_after":3}"#).off_after, Some(180), "a file that counted hours");
        assert_eq!(parse(r#"{"off_after":1,"off_after_min":15}"#).off_after, Some(15), "the minutes win");
        let v: serde_json::Value = serde_json::to_value(Config { off_after: Some(15), ..Config::default() }).unwrap();
        assert_eq!((v["off_after"].as_u64(), v["off_after_min"].as_u64()), (Some(1), Some(15)), "an older version finds 1 h");
        assert_eq!((old.sleep_after, old.short_press, old.hold), (Some(2), ShortPress::Sleep, Hold::Menu));
    }

    /// `sleep.json` as a ROCKNIX handheld's 0.11.0 wrote it: `off_after` in hours, no `off_after_min`. Every saved
    /// 1 h, 3 h and 8 h stays exactly that, Off stays Off, and the page shows it as before; 15 and 30 min are new choices.
    #[test]
    fn a_handhelds_file_that_counted_hours_keeps_its_switch_off_time() {
        let file = |h: &str| format!(r#"{{"screen_off_secs":300,"light_after":5,"sleep_after_min":15,"off_after":{h},"short_press":"sleep","hold":"menu","swivel":"sleep"}}"#);
        for (hours, minutes, label) in [("1", Some(60), "1 h"), ("3", Some(180), "3 h"), ("8", Some(480), "8 h"), ("null", None, "Off")] {
            let c = parse(&file(hours));
            assert_eq!((c.screen_off, c.sleep_after, c.off_after), (Some(300), Some(15), minutes), "off_after {hours}");
            assert_eq!(c.value(Row::SwitchOff), label);
            // Written again: the same minutes, and still the hours an older version reads.
            let v: serde_json::Value = serde_json::to_value(c).unwrap();
            assert_eq!(v["off_after_min"].as_u64(), Some(minutes.unwrap_or(0) as u64));
            assert_eq!(v["off_after"].as_u64(), minutes.map(|m| m as u64 / 60), "an older version finds {label}");
            assert_eq!(parse(&v.to_string()), c);
        }
        // 15 and 30 min read back, and an older version finds 1 h (rounded up, never Off).
        for m in [15, 30] {
            let v: serde_json::Value = serde_json::to_value(Config { off_after: Some(m), ..Config::default() }).unwrap();
            assert_eq!((v["off_after"].as_u64(), v["off_after_min"].as_u64()), (Some(1), Some(m as u64)));
            assert_eq!(parse(&v.to_string()).off_after, Some(m));
        }
    }

    #[test]
    fn what_is_written_reads_back_the_same_and_older_versions_still_find_their_minutes() {
        let all = [
            Config::default(),
            Config { screen_off: None, sleep_after: None, off_after: None, short_press: ShortPress::ScreenOff, hold: Hold::Sleep, swivel: Swivel::Sleep },
            Config { screen_off: Some(30), sleep_after: Some(15), off_after: Some(480), ..Config::default() },
            Config { off_after: Some(15), ..Config::default() },
            Config { screen_off: Some(180), ..Config::default() },
        ];
        for c in all {
            let json = serde_json::to_string(&c).unwrap();
            assert_eq!(parse(&json), c, "{json}");
            let v: serde_json::Value = serde_json::from_str(&json).unwrap();
            // An older pocket-ui reads `light_after` in minutes: 30 s is 1 min for it, never is null.
            let minutes = c.screen_off.map(|s| s.div_ceil(60));
            assert_eq!(v["light_after"], serde_json::to_value(minutes).unwrap(), "{json}");
        }
    }

    #[test]
    fn values_of_a_newer_version_leave_the_rest_readable() {
        let c = parse(r#"{"screen_off_secs":60,"short_press":"wink","hold":"dance","sleep_after_min":5}"#);
        assert_eq!((c.screen_off, c.sleep_after), (Some(60), Some(5)));
        assert_eq!((c.short_press, c.hold), (ShortPress::Sleep, Hold::Menu));
        let c = parse(r#"{"screen_off_secs":0,"sleep_after_min":0,"short_press":"screen_off","hold":"sleep"}"#);
        assert_eq!((c.screen_off, c.sleep_after, c.short_press, c.hold), (None, None, ShortPress::ScreenOff, Hold::Sleep));
    }

    #[test]
    fn the_choices_are_the_ones_on_the_page() {
        let mut c = Config { screen_off: None, ..Config::default() };
        let mut seen = vec![c.value(Row::ScreenOff)];
        for _ in 0..6 {
            c.step(Row::ScreenOff, 1, false);
            seen.push(c.value(Row::ScreenOff));
        }
        assert_eq!(seen, ["Never", "30 s", "1 min", "2 min", "5 min", "5 min", "5 min"], "Right stops at the end");
        c.step(Row::ScreenOff, 1, true);
        assert_eq!(c.value(Row::ScreenOff), "Never", "A goes round");
        c.step(Row::ScreenOff, -1, false);
        assert_eq!(c.value(Row::ScreenOff), "Never", "Left stops at the start");

        let mut c = Config { sleep_after: None, ..Config::default() };
        let mut seen = vec![c.value(Row::SleepAfter)];
        for _ in 0..4 {
            c.step(Row::SleepAfter, 1, false);
            seen.push(c.value(Row::SleepAfter));
        }
        assert_eq!(seen, ["Never", "1 min", "2 min", "5 min", "15 min"]);

        let mut c = Config { off_after: None, ..Config::default() };
        let mut seen = vec![c.value(Row::SwitchOff)];
        for _ in 0..5 {
            c.step(Row::SwitchOff, 1, false);
            seen.push(c.value(Row::SwitchOff));
        }
        assert_eq!(seen, ["Off", "15 min", "30 min", "1 h", "3 h", "8 h"]);

        let mut c = Config::default();
        assert_eq!((c.value(Row::ShortPress), c.value(Row::Hold)), ("Sleep".into(), "Power menu".into()));
        c.step(Row::ShortPress, 1, false);
        c.step(Row::Hold, 1, false);
        assert_eq!((c.value(Row::ShortPress), c.value(Row::Hold)), ("Screen off".into(), "Sleep".into()));
        c.step(Row::ShortPress, 1, true);
        assert_eq!(c.short_press, ShortPress::Sleep, "A goes round");
    }

    #[test]
    fn an_old_three_minutes_shows_as_it_is_and_steps_to_its_neighbours() {
        let mut c = parse(r#"{"light_after":3}"#);
        assert_eq!(c.value(Row::ScreenOff), "3 min");
        c.step(Row::ScreenOff, -1, false);
        assert_eq!(c.screen_off, Some(120));
        let mut c = parse(r#"{"light_after":3}"#);
        c.step(Row::ScreenOff, 1, false);
        assert_eq!(c.screen_off, Some(300));
        assert_eq!(screen_off_label(Some(90)), "90 s");
    }

    #[test]
    fn the_page_moves_round_changes_saves_and_closes() {
        let mut p = Page::new(Config::default());
        assert_eq!(p.press(Button::Up, A, B), Action::Nothing);
        assert_eq!(p.row(), Row::Hold, "Up from the top goes round");
        assert_eq!(p.press(Button::Down, A, B), Action::Nothing);
        assert_eq!(p.row(), Row::ScreenOff);
        let Action::Save(c) = p.press(Button::Left, A, B) else { panic!("a change is saved") };
        assert_eq!(c.screen_off, Some(60));
        assert_eq!(p.press(Button::Down, A, B), Action::Nothing);
        p.press(Button::Down, A, B);
        p.press(Button::Down, A, B);
        assert_eq!(p.row(), Row::ShortPress);
        let Action::Save(c) = p.press(A, A, B) else { panic!() };
        assert_eq!(c.short_press, ShortPress::ScreenOff);
        // Nothing to save at an end.
        p.sel = 0;
        p.config.screen_off = Some(300);
        assert_eq!(p.press(Button::Right, A, B), Action::Nothing);
        assert_eq!(p.press(B, A, B), Action::Close);
    }

    #[test]
    fn every_row_and_value_has_its_explanation() {
        for c in [
            Config::default(),
            Config { screen_off: None, sleep_after: None, off_after: None, short_press: ShortPress::ScreenOff, hold: Hold::Sleep, swivel: Swivel::Sleep },
        ] {
            for row in ROWS {
                assert!(!c.explain(row).is_empty(), "{row:?}");
            }
        }
        let never = Config { screen_off: None, ..Config::default() };
        assert!(never.explain(Row::ScreenOff).contains("stays on"));
        let screen = Config { short_press: ShortPress::ScreenOff, ..Config::default() };
        assert!(screen.explain(Row::ShortPress).contains("keep running"));
        assert!(Config { hold: Hold::Sleep, ..Config::default() }.explain(Row::Hold).contains("Quick settings"));
    }

    /// The TrimUI card sleeps from idle too: Sleep after is on its page and its choice stays; the other screen-only handhelds
    /// have no such row and no such time.
    #[test]
    fn the_trimui_card_has_sleep_after_and_keeps_its_choice() {
        let rotate = crate::device::from_override("rgrotate");
        assert_eq!(rows_on(&rotate, true), &[Row::ScreenOff, Row::SleepAfter, Row::SwitchOff, Row::ShortPress]);
        assert!(!rows_on(&rotate, false).contains(&Row::SleepAfter));
        let c = Config { sleep_after: Some(5), hold: Hold::Sleep, ..Config::default() };
        let card = c.for_card(true, true);
        assert_eq!((card.sleep_after, card.short_press, card.hold), (Some(5), ShortPress::Sleep, Hold::Menu));
        assert_eq!(c.for_card(true, false).sleep_after, None);
    }

    /// Every version without idle sleep on the TrimUI card wrote "sleep_after_min": 0 there: nobody chose that Never. Such a
    /// file gets the default, one whose player chose Screen off for the power button stays without, and a choice made on the
    /// row (Never too) is kept on its own key.
    #[cfg(feature = "brick")]
    #[test]
    fn an_older_trimui_file_sleeps_from_idle_unless_real_sleep_was_turned_down() {
        let after = |json: &str| serde_json::from_str::<Stored>(json).unwrap().sleep_after_for(true);
        assert_eq!(after(r#"{"screen_off_secs":120,"sleep_after_min":0,"short_press":"sleep","power_button":"sleep"}"#), SLEEP_AFTER_DEFAULT);
        assert_eq!(after(r#"{"screen_off_secs":120,"sleep_after_min":0,"short_press":"screen_off"}"#), SLEEP_AFTER_DEFAULT, "0.3.x: no choice");
        assert_eq!(after(r#"{"sleep_after_min":0,"power_button":"screen_off"}"#), None);
        assert_eq!(after(r#"{"power_button":"screen_off","card_sleep_after_min":5}"#), Some(5));
        assert_eq!(after(r#"{"power_button":"sleep","card_sleep_after_min":0}"#), None, "Never, chosen");
        let other: Stored = serde_json::from_str(r#"{"sleep_after_min":0}"#).unwrap();
        assert_eq!(other.sleep_after_for(false), None, "other handhelds read their own key");
    }

    /// 0.4: Sleep is the Brick's default (the power key wake was confirmed on a real Brick, 08.11.). A 0.3.x file, whose
    /// "screen_off" was forced on everyone, gets it too; a player's own choice of Screen off stays.
    #[cfg(feature = "brick")]
    #[test]
    fn a_brick_without_its_own_choice_sleeps_and_a_chosen_screen_off_stays() {
        let old: Stored = serde_json::from_str(r#"{"screen_off_secs":120,"short_press":"screen_off","hold":"menu"}"#).unwrap();
        assert_eq!(old.short_press_for(true), ShortPress::Sleep);
        let chosen: Stored = serde_json::from_str(r#"{"short_press":"screen_off","power_button":"screen_off"}"#).unwrap();
        assert_eq!(chosen.short_press_for(true), ShortPress::ScreenOff);
    }

    /// 0.3.x wrote "short_press": "screen_off" for every Brick (it was no choice then): that is no player's choice of
    /// Screen off, so the Brick's own default applies until the new row is used; the row's choice is kept on its own key.
    #[cfg(feature = "brick")]
    #[test]
    fn the_bricks_power_button_choice_is_its_own_key_and_old_files_get_the_default() {
        let old: Stored = serde_json::from_str(r#"{"screen_off_secs":120,"short_press":"screen_off","hold":"menu"}"#).unwrap();
        assert_eq!(old.short_press_for(true), BRICK_POWER_DEFAULT);
        assert_eq!(old.short_press_for(false), ShortPress::ScreenOff, "other devices read short_press as before");
        for (choice, key) in [(ShortPress::Sleep, "sleep"), (ShortPress::ScreenOff, "screen_off")] {
            let kept: Stored = serde_json::from_str(&format!(r#"{{"short_press":"screen_off","power_button":"{key}"}}"#)).unwrap();
            assert_eq!(kept.short_press_for(true), choice);
        }
    }

}
