//! Configurable fast-forward and rewind hotkeys for Android's player and pocket-core, saved per console or per game in
//! `game_settings` (`android_ff_key`, `android_ff_mode`, `android_rw_key`; the keys keep the names Android gave them).
//! The "Menu" key is Linux's HOME.
//!
//! Defaults stay 100 % backwards-compatible with the built-in chords (`Menu + R2` toggle for fast-forward,
//! `Menu + L2` hold for rewind). Single-button triggers (`R2`, `L2`, `L3`, `R3`) reserve that button for the
//! shortcut layer so it is not forwarded to the game; if both actions point at the same single button,
//! fast-forward takes priority deterministically and rewind yields until reassigned.

use std::collections::BTreeMap;

use crate::pad::Button;

/// `game_settings` key for the Android player's fast-forward button or chord.
pub const FF_TRIGGER_KEY: &str = "android_ff_key";
/// `game_settings` key for the Android player's fast-forward mode (`toggle` or `hold`).
pub const FF_MODE_KEY: &str = "android_ff_mode";
/// `game_settings` key for the Android player's rewind button or chord.
pub const RW_TRIGGER_KEY: &str = "android_rw_key";
/// All `game_settings` keys belonging to configurable Android player hotkeys.
pub const KEYS: [&str; 3] = [FF_TRIGGER_KEY, FF_MODE_KEY, RW_TRIGGER_KEY];

/// A trigger as buttons: `key`, pressed while `modifier` is held, or alone (never with Menu) without one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chord {
    pub modifier: Option<Button>,
    pub key: Button,
}

impl Chord {
    /// `button` going down completes the trigger, with Menu and Select held or not.
    pub fn completed_by(self, button: Button, menu: bool, select: bool) -> bool {
        button == self.key
            && match self.modifier {
                Some(Button::Select) => !menu && select,
                Some(_) => menu,
                None => !menu,
            }
    }
}

/// Button or chord that activates fast-forward.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FfTrigger {
    /// Physical Menu key (HOME, physical BACK, or hardware centre key) + R2.
    #[default]
    MenuR2,
    /// Single R2 button (digital key or analog trigger).
    R2,
    /// Single L2 button (digital key or analog trigger).
    L2,
    /// Single L3 (left stick press).
    L3,
    /// Single R3 (right stick press).
    R3,
    /// Select + R2 chord.
    SelectR2,
    /// Disabled.
    Off,
}

impl FfTrigger {
    pub const ALL: [Self; 7] = [
        Self::MenuR2,
        Self::R2,
        Self::L2,
        Self::L3,
        Self::R3,
        Self::SelectR2,
        Self::Off,
    ];

    pub fn parse(value: &str) -> Self {
        match value.trim() {
            "menu_r2" => Self::MenuR2,
            "r2" => Self::R2,
            "l2" => Self::L2,
            "l3" => Self::L3,
            "r3" => Self::R3,
            "select_r2" => Self::SelectR2,
            "off" => Self::Off,
            _ => Self::MenuR2,
        }
    }

    pub fn value(self) -> &'static str {
        match self {
            Self::MenuR2 => "menu_r2",
            Self::R2 => "r2",
            Self::L2 => "l2",
            Self::L3 => "l3",
            Self::R3 => "r3",
            Self::SelectR2 => "select_r2",
            Self::Off => "off",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::MenuR2 => "Menu + R2",
            Self::R2 => "R2",
            Self::L2 => "L2",
            Self::L3 => "L3",
            Self::R3 => "R3",
            Self::SelectR2 => "Select + R2",
            Self::Off => "Off",
        }
    }

    pub fn step(self, delta: i32) -> Self {
        let idx = Self::ALL.iter().position(|&v| v == self).unwrap_or(0) as i32;
        Self::ALL[(idx + delta).rem_euclid(Self::ALL.len() as i32) as usize]
    }

    /// The buttons that fire it; None when off.
    pub fn chord(self) -> Option<Chord> {
        let (modifier, key) = match self {
            Self::MenuR2 => (Some(Button::Mode), Button::R2),
            Self::SelectR2 => (Some(Button::Select), Button::R2),
            Self::R2 => (None, Button::R2),
            Self::L2 => (None, Button::L2),
            Self::L3 => (None, Button::L3),
            Self::R3 => (None, Button::R3),
            Self::Off => return None,
        };
        Some(Chord { modifier, key })
    }

    /// Dedicated single button consumed by this trigger, if any.
    pub fn single_button(self) -> Option<Button> {
        self.chord().filter(|c| c.modifier.is_none()).map(|c| c.key)
    }

    /// Shortcut key label for the controls help card, substituting `menu_key` (e.g. `BACK` or `HOME`).
    pub fn shortcut_key(self, menu_key: &str) -> Option<String> {
        match self {
            Self::MenuR2 => Some(format!("{menu_key} + R2")),
            Self::R2 => Some("R2".into()),
            Self::L2 => Some("L2".into()),
            Self::L3 => Some("L3".into()),
            Self::R3 => Some("R3".into()),
            Self::SelectR2 => Some("Select + R2".into()),
            Self::Off => None,
        }
    }
}

/// How fast-forward behaves when its trigger is pressed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FfMode {
    /// Press once to turn fast-forward on, press again to turn it off.
    #[default]
    Toggle,
    /// Fast-forward stays active only while the trigger is held.
    Hold,
}

impl FfMode {
    pub const ALL: [Self; 2] = [Self::Toggle, Self::Hold];

    pub fn parse(value: &str) -> Self {
        match value.trim() {
            "hold" => Self::Hold,
            _ => Self::Toggle,
        }
    }

    pub fn value(self) -> &'static str {
        match self {
            Self::Toggle => "toggle",
            Self::Hold => "hold",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Toggle => "Toggle",
            Self::Hold => "Hold",
        }
    }

    pub fn step(self, delta: i32) -> Self {
        let idx = Self::ALL.iter().position(|&v| v == self).unwrap_or(0) as i32;
        Self::ALL[(idx + delta).rem_euclid(Self::ALL.len() as i32) as usize]
    }
}

/// Button or chord held to rewind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RwTrigger {
    /// Physical Menu key (HOME, physical BACK, or hardware centre key) + L2.
    #[default]
    MenuL2,
    /// Single L2 button (digital key or analog trigger).
    L2,
    /// Single L3 (left stick press).
    L3,
    /// Single R3 (right stick press).
    R3,
    /// Select + L2 chord.
    SelectL2,
    /// Disabled.
    Off,
}

impl RwTrigger {
    pub const ALL: [Self; 6] = [
        Self::MenuL2,
        Self::L2,
        Self::L3,
        Self::R3,
        Self::SelectL2,
        Self::Off,
    ];

    pub fn parse(value: &str) -> Self {
        match value.trim() {
            "menu_l2" => Self::MenuL2,
            "l2" => Self::L2,
            "l3" => Self::L3,
            "r3" => Self::R3,
            "select_l2" => Self::SelectL2,
            "off" => Self::Off,
            _ => Self::MenuL2,
        }
    }

    pub fn value(self) -> &'static str {
        match self {
            Self::MenuL2 => "menu_l2",
            Self::L2 => "l2",
            Self::L3 => "l3",
            Self::R3 => "r3",
            Self::SelectL2 => "select_l2",
            Self::Off => "off",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::MenuL2 => "Menu + L2",
            Self::L2 => "L2",
            Self::L3 => "L3",
            Self::R3 => "R3",
            Self::SelectL2 => "Select + L2",
            Self::Off => "Off",
        }
    }

    pub fn step(self, delta: i32) -> Self {
        let idx = Self::ALL.iter().position(|&v| v == self).unwrap_or(0) as i32;
        Self::ALL[(idx + delta).rem_euclid(Self::ALL.len() as i32) as usize]
    }

    /// The buttons that are held for it; None when off.
    pub fn chord(self) -> Option<Chord> {
        let (modifier, key) = match self {
            Self::MenuL2 => (Some(Button::Mode), Button::L2),
            Self::SelectL2 => (Some(Button::Select), Button::L2),
            Self::L2 => (None, Button::L2),
            Self::L3 => (None, Button::L3),
            Self::R3 => (None, Button::R3),
            Self::Off => return None,
        };
        Some(Chord { modifier, key })
    }

    /// Dedicated single button consumed by this trigger, if any.
    pub fn single_button(self) -> Option<Button> {
        self.chord().filter(|c| c.modifier.is_none()).map(|c| c.key)
    }

    /// Shortcut key label for the controls help card, substituting `menu_key` (e.g. `BACK` or `HOME`).
    pub fn shortcut_key(self, menu_key: &str) -> Option<String> {
        match self {
            Self::MenuL2 => Some(format!("{menu_key} + L2")),
            Self::L2 => Some("L2".into()),
            Self::L3 => Some("L3".into()),
            Self::R3 => Some("R3".into()),
            Self::SelectL2 => Some("Select + L2".into()),
            Self::Off => None,
        }
    }
}

/// Complete fast-forward and rewind hotkey configuration.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HotkeyConfig {
    pub ff_trigger: FfTrigger,
    pub ff_mode: FfMode,
    pub rw_trigger: RwTrigger,
}

impl HotkeyConfig {
    /// Parses configuration from a `game_settings` map, defaulting any absent or unknown key.
    pub fn from_values(values: &BTreeMap<String, String>) -> Self {
        Self::from_lookup(|k| values.get(k).map(String::as_str))
    }

    /// Parses configuration from a key lookup closure, defaulting any absent or unknown key.
    pub fn from_lookup<'a>(get: impl Fn(&str) -> Option<&'a str>) -> Self {
        Self {
            ff_trigger: get(FF_TRIGGER_KEY).map(FfTrigger::parse).unwrap_or_default(),
            ff_mode: get(FF_MODE_KEY).map(FfMode::parse).unwrap_or_default(),
            rw_trigger: get(RW_TRIGGER_KEY).map(RwTrigger::parse).unwrap_or_default(),
        }
    }

    /// Resolves configuration key-by-key across `game` -> `console` -> built-in default so overriding
    /// a single key for one game never shadows console-level changes to the other keys.
    pub fn from_layers(
        game: Option<&BTreeMap<String, String>>,
        console: Option<&BTreeMap<String, String>>,
    ) -> Self {
        Self::from_lookup(|k| {
            game.and_then(|g| g.get(k))
                .or_else(|| console.and_then(|c| c.get(k)))
                .map(String::as_str)
        })
    }

    /// True when both fast-forward and rewind are assigned to the same single button (`L2`, `L3`, or `R3`).
    pub fn has_conflict(self) -> bool {
        self.ff_trigger.single_button().is_some()
            && self.ff_trigger.single_button() == self.rw_trigger.single_button()
    }

    /// Fast-forward's and rewind's chords as a button meets them with Select held or not: a single button gives way to
    /// the other's Select chord on it.
    pub fn chords(self, select: bool) -> (Option<Chord>, Option<Chord>) {
        let (ff, rw) = (self.ff_trigger.chord(), self.effective_rw_trigger().chord());
        let gives_way = |own: Chord, other: Option<Chord>| {
            select && own.modifier.is_none() && other == Some(Chord { modifier: Some(Button::Select), key: own.key })
        };
        (ff.filter(|&c| !gives_way(c, rw)), rw.filter(|&c| !gives_way(c, ff)))
    }

    /// Effective rewind trigger after deterministic conflict resolution: when fast-forward and rewind share the same
    /// single button, fast-forward takes priority and rewind yields (`RwTrigger::Off`).
    pub fn effective_rw_trigger(self) -> RwTrigger {
        if self.has_conflict() {
            RwTrigger::Off
        } else {
            self.rw_trigger
        }
    }

    /// Controls-card key string for fast-forward (prefixed with `"Hold "` in Hold mode), or `None` when `Off`.
    pub fn ff_card_key(self, menu_key: &str) -> Option<String> {
        let key = self.ff_trigger.shortcut_key(menu_key)?;
        Some(match self.ff_mode {
            FfMode::Toggle => key,
            FfMode::Hold => format!("Hold {key}"),
        })
    }

    /// Controls-card key string for rewind (`"Hold ..."`), or `None` when disabled or overridden by a conflict.
    pub fn rw_card_key(self, menu_key: &str) -> Option<String> {
        let key = self.effective_rw_trigger().shortcut_key(menu_key)?;
        Some(format!("Hold {key}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_roundtrips_stay_backwards_compatible() {
        let def = HotkeyConfig::default();
        assert_eq!(def.ff_trigger, FfTrigger::MenuR2);
        assert_eq!(def.ff_mode, FfMode::Toggle);
        assert_eq!(def.rw_trigger, RwTrigger::MenuL2);
        assert!(!def.has_conflict());
        assert_eq!(def.ff_card_key("BACK").as_deref(), Some("BACK + R2"));
        assert_eq!(def.rw_card_key("BACK").as_deref(), Some("Hold BACK + L2"));

        let empty = BTreeMap::new();
        assert_eq!(HotkeyConfig::from_values(&empty), def);

        let unknown = BTreeMap::from([
            (FF_TRIGGER_KEY.into(), "bogus".into()),
            (FF_MODE_KEY.into(), "bogus".into()),
            (RW_TRIGGER_KEY.into(), "bogus".into()),
        ]);
        assert_eq!(HotkeyConfig::from_values(&unknown), def);

        for t in FfTrigger::ALL {
            assert_eq!(FfTrigger::parse(t.value()), t);
            assert_eq!(t.step(1).step(-1), t);
        }
        for m in FfMode::ALL {
            assert_eq!(FfMode::parse(m.value()), m);
            assert_eq!(m.step(1).step(-1), m);
        }
        for t in RwTrigger::ALL {
            assert_eq!(RwTrigger::parse(t.value()), t);
            assert_eq!(t.step(1).step(-1), t);
        }
    }

    #[test]
    fn shared_single_button_conflict_resolves_deterministically_to_fast_forward() {
        for (ff, rw) in [
            (FfTrigger::L2, RwTrigger::L2),
            (FfTrigger::L3, RwTrigger::L3),
            (FfTrigger::R3, RwTrigger::R3),
        ] {
            let cfg = HotkeyConfig { ff_trigger: ff, ff_mode: FfMode::Hold, rw_trigger: rw };
            assert!(cfg.has_conflict(), "{ff:?} vs {rw:?}");
            assert_eq!(cfg.effective_rw_trigger(), RwTrigger::Off);
            assert!(cfg.ff_card_key("BACK").is_some());
            assert_eq!(cfg.rw_card_key("BACK"), None);
        }
        // Non-overlapping combinations never conflict.
        let clean = HotkeyConfig { ff_trigger: FfTrigger::R2, ff_mode: FfMode::Hold, rw_trigger: RwTrigger::L2 };
        assert!(!clean.has_conflict());
        assert_eq!(clean.effective_rw_trigger(), RwTrigger::L2);
        assert_eq!(clean.ff_card_key("BACK").as_deref(), Some("Hold R2"));
        assert_eq!(clean.rw_card_key("BACK").as_deref(), Some("Hold L2"));
    }

    #[test]
    fn layer_resolution_inherits_unoverridden_console_hotkey_keys() {
        let console = BTreeMap::from([
            (FF_TRIGGER_KEY.into(), "r2".into()),
            (FF_MODE_KEY.into(), "hold".into()),
            (RW_TRIGGER_KEY.into(), "l3".into()),
        ]);
        let game = BTreeMap::from([(FF_TRIGGER_KEY.into(), "r3".into())]);
        let resolved = HotkeyConfig::from_layers(Some(&game), Some(&console));
        assert_eq!(resolved.ff_trigger, FfTrigger::R3);
        assert_eq!(resolved.ff_mode, FfMode::Hold);
        assert_eq!(resolved.rw_trigger, RwTrigger::L3);

        // Changing console mode/rewind immediately takes effect for the game that only overrode ff_key.
        let updated_console = BTreeMap::from([
            (FF_TRIGGER_KEY.into(), "r2".into()),
            (FF_MODE_KEY.into(), "toggle".into()),
            (RW_TRIGGER_KEY.into(), "select_l2".into()),
        ]);
        let resolved2 = HotkeyConfig::from_layers(Some(&game), Some(&updated_console));
        assert_eq!(resolved2.ff_trigger, FfTrigger::R3);
        assert_eq!(resolved2.ff_mode, FfMode::Toggle);
        assert_eq!(resolved2.rw_trigger, RwTrigger::SelectL2);
    }
}
