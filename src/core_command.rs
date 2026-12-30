//! The existing line FIFO grammar, decoded once before dispatch. Unknown input remains a no-op.
//! Keep its permissive numeric defaults and literal-space payloads: old and new processes overlap.
use std::num::NonZeroU64;

/// What a game is asked to end with. All but the last two are wishes: a game whose save isn't confirmed on the card stays,
/// paused, and says so (`exit_receipt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quit {
    /// Battery save and a new Continue (the pause menu, window close, SELECT + START).
    Save,
    /// Battery save only, Continue is off: the moment this game went on from is Load's, not the next start's.
    SkipResume,
    /// As `Save`, then the switcher's next game may start beside the teardown (`fast_switch`).
    ForSwitch,
    /// The power off's.
    Confirm,
    /// Save here and end so that a new start of the same game goes on from here (`core_reload`): refused as well wherever the
    /// next start couldn't come back to this moment (Hardcore, a core without save states, a moment that wasn't written).
    Relaunch,
    /// The player chose to lose what isn't saved. Only a numbered order says that.
    Discard,
    /// Nothing can wait any longer (an empty battery, heat, SIGTERM): one try at saving, then the end.
    Forced,
}

impl Quit {
    const WORDS: [(Quit, &'static str); 7] = [(Quit::Save, "save"), (Quit::SkipResume, "battery"), (Quit::ForSwitch, "handoff"), (Quit::Confirm, "confirm"),
        (Quit::Relaunch, "relaunch"), (Quit::Discard, "nosave"), (Quit::Forced, "forced")];

    pub fn word(self) -> &'static str {
        Self::WORDS.iter().find(|(q, _)| *q == self).map_or("", |(_, w)| w)
    }

    /// Whether the game ends whatever became of its save.
    pub fn ends_anyway(self) -> bool {
        matches!(self, Quit::Discard | Quit::Forced)
    }
}

/// One wish for a game's end, with the number its answer carries. The same number again asks for the same answer, never for
/// another try.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Order {
    pub kind: Quit,
    /// None: from a sender that doesn't number (a script, a pocket-ui from before). Such an order may save and end, never
    /// discard, hand over or be answered for.
    pub token: Option<NonZeroU64>,
}

impl Order {
    /// `quit <kind> <token>`.
    pub fn line(kind: Quit, token: NonZeroU64) -> String {
        ["quit", kind.word(), &token.to_string()].join(" ")
    }

    fn from_words(words: &[&str]) -> Option<Order> {
        let kind = |word: &str| Quit::WORDS.iter().find(|(_, w)| *w == word).map(|(q, _)| *q);
        match words {
            ["quit", word, token] => Some(Order { kind: kind(word)?, token: Some(token.parse().ok()?) }),
            ["quit"] | ["quit", "handoff" | "confirm" | "relaunch"] => Some(Order { kind: Quit::Save, token: None }),
            ["quit", "nosave"] => Some(Order { kind: Quit::SkipResume, token: None }),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Load<'a> { Slot(Option<usize>), Named(&'a str), Earlier(&'a str, Option<u64>) }
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command<'a> {
    Unknown, AudioStats, Pause, Resume, Sleep, ScreenOff, Wake,
    /// `autosave [token]`: the sleep save; its receipt carries the token (`exit_receipt`), so a late answer to an earlier
    /// request is never taken for this one's.
    Autosave(Option<u64>),
    PixelPath(u32), Shot(u32), Preview(u32, u32, u32), Save(Option<usize>), Load(Load<'a>),
    Restart, Slot(usize), Reload, Players, Cheats, Look(i8, i8, u16, u8), Note(&'a str), Osd(&'a str),
    Disc(&'a str), Press(u16, u64), AchievementDemo, Peek(usize), Axis(crate::pad::Axis, f32),
    Option(&'a str, &'a str), Control(&'a str, &'a str), Set(&'a str, &'a str), Quit(Order),
    /// `hardcore on|off`: RetroAchievements' Hardcore switched during the game (`achievements::hardcore`).
    Hardcore(bool),
    /// `night-volume <step>`: sub-floor software attenuation step (`0..=volume_steps::NIGHT_STEPS`).
    NightVolume(u8),
    /// `audio route`: Bluetooth headphones were connected or disconnected from the pause menu; the game looks at its
    /// output again at once (`audio_route::Keeper::wake`) instead of at its next check.
    AudioRoute,
    /// `ff-switch on|off`: hardware FN switch fast-forward overlay (orthogonal to pad hotkeys).
    FastForwardSwitch(bool),
}

/// The FIFO line for `Command::AudioRoute`.
pub const AUDIO_ROUTE: &str = "audio route";
/// The FIFO lines for `Command::FastForwardSwitch`.
pub const FF_SWITCH_ON: &str = "ff-switch on";
pub const FF_SWITCH_OFF: &str = "ff-switch off";

pub fn ff_switch_command(on: bool) -> &'static str {
    if on { FF_SWITCH_ON } else { FF_SWITCH_OFF }
}

impl<'a> Command<'a> {
    pub fn parse(line: &'a str, test: bool) -> Self {
        let cmd = line.trim();
        let words: Vec<&str> = cmd.split_whitespace().collect();
        let slot = || words.get(1).and_then(|n| n.parse::<usize>().ok())
            .and_then(|n| n.checked_sub(1)).filter(|n| *n < crate::slots::SLOTS);
        let rest = |prefix: &str| cmd.strip_prefix(prefix).and_then(|r| r.split_once(' '))
            .map(|(k, v)| (k, v.trim()));
        match words.as_slice() {
            ["audio", "stats"] => Self::AudioStats,
            ["audio", "route"] => Self::AudioRoute,
            ["ff-switch", "on"] => Self::FastForwardSwitch(true),
            ["ff-switch", "off"] => Self::FastForwardSwitch(false),
            ["pause"] => Self::Pause, ["resume"] => Self::Resume, ["sleep"] => Self::Sleep,
            ["screen", "off"] => Self::ScreenOff, ["wake"] => Self::Wake, ["autosave"] => Self::Autosave(None),
            ["autosave", token] => token.parse().map(|t| Self::Autosave(Some(t))).unwrap_or(Self::Unknown),
            ["pixelpath", seq] => Self::PixelPath(seq.parse().unwrap_or(0)),
            ["shot", seq] => Self::Shot(seq.parse().unwrap_or(0)),
            ["preview", ..] => {
                let n: Vec<u32> = words[1..].iter().filter_map(|v| v.parse().ok()).collect();
                match n.as_slice() { [w, h, more @ ..] => Self::Preview(*w, *h, more.first().copied().unwrap_or(0)), _ => Self::Unknown }
            }
            ["save", ..] => Self::Save(slot()),
            ["load", name @ ("auto" | "undo" | "prev")] => Self::Load(Load::Named(name)),
            ["restart"] => Self::Restart,
            ["load", name, listed @ ..] if crate::timeline::Name::parse(name).is_some() =>
                Self::Load(Load::Earlier(name, listed.first().and_then(|t| t.parse().ok()))),
            ["load", ..] => Self::Load(Load::Slot(slot())),
            ["slot", ..] => slot().map(Self::Slot).unwrap_or(Self::Unknown),
            ["reload"] => Self::Reload, [crate::players::COMMAND] => Self::Players, ["cheats"] => Self::Cheats,
            [crate::achievements::hardcore::COMMAND, "on"] => Self::Hardcore(true),
            [crate::achievements::hardcore::COMMAND, "off"] => Self::Hardcore(false),
            ["night-volume", step] => step.parse::<u8>().ok().filter(|&s| s <= crate::volume_steps::NIGHT_STEPS).map(Self::NightVolume).unwrap_or(Self::Unknown),
            ["look", w, c, rest @ ..] => Self::Look(w.parse().unwrap_or(0), c.parse().unwrap_or(0), rest.first().and_then(|n| n.parse().ok()).unwrap_or(0), rest.get(1).and_then(|n| n.parse().ok()).unwrap_or(0)),
            ["note", ..] => cmd.strip_prefix("note ").map(|s| Self::Note(s.trim())).unwrap_or(Self::Unknown),
            ["osd", ..] => cmd.strip_prefix("osd ").map(|s| Self::Osd(s.trim())).unwrap_or(Self::Unknown),
            ["disc", which] => Self::Disc(which),
            ["press", name, ..] if test => {
                let names = ["B", "Y", "SELECT", "START", "UP", "DOWN", "LEFT", "RIGHT", "A", "X", "L", "R", "L2", "R2", "L3", "R3"];
                names.iter().position(|n| n.eq_ignore_ascii_case(name)).map(|bit|
                    Self::Press(1 << bit, words.get(2).and_then(|m| m.parse().ok()).unwrap_or(100))).unwrap_or(Self::Unknown)
            }
            ["achievement-demo"] if test => Self::AchievementDemo,
            ["peek", at] if test => Self::Peek(usize::from_str_radix(at.trim_start_matches("0x"), 16).unwrap_or(0)),
            ["axis", name, value] if test => {
                use crate::pad::Axis;
                let axis = match *name { "lx" => Some(Axis::LeftX), "ly" => Some(Axis::LeftY), "rx" => Some(Axis::RightX), "ry" => Some(Axis::RightY), _ => None };
                match (axis, value.parse::<f32>()) { (Some(a), Ok(v)) => Self::Axis(a, v), _ => Self::Unknown }
            }
            ["opt", ..] => rest("opt ").map(|(k,v)| Self::Option(k,v)).unwrap_or(Self::Unknown),
            ["ctl", ..] => rest("ctl ").map(|(k,v)| Self::Control(k,v)).unwrap_or(Self::Unknown),
            ["set", key, value] => Self::Set(key,value),
            ["quit", ..] => Order::from_words(&words).map(Self::Quit).unwrap_or(Self::Unknown),
            _ => Self::Unknown,
        }
    }

    /// The FIFO reader interrupts a long frame only for these existing urgent requests.
    pub fn urgent(self) -> bool { matches!(self, Self::Pause | Self::Quit(_)) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn core_command_legacy_numeric_defaults_and_arity() {
        for (line, want) in [("save", Command::Save(None)), ("save 0", Command::Save(None)),
            ("save 8 extra", Command::Save(Some(7))), ("load auto", Command::Load(Load::Named("auto"))), ("load prev", Command::Load(Load::Named("prev"))),
            ("load auto extra", Command::Load(Load::Slot(None))), ("slot 2 extra", Command::Slot(1)),
            ("preview bad 640 480 ignored 7 99", Command::Preview(640,480,7)),
            ("shot invalid", Command::Shot(0)), ("shot 4294967296", Command::Shot(0)), ("shot 1 extra", Command::Unknown),
            ("look 999 -2 bad extra", Command::Look(0,-2,0,0)), ("look 3 0 0 2", Command::Look(3,0,0,2)), ("look 0 0 4400", Command::Look(0,0,4400,0)), ("set frame x extra", Command::Unknown)] {
            assert_eq!(Command::parse(line, false), want, "{line}");
        }
    }
    #[test]
    fn core_command_existing_control_words_and_timeline_names() {
        for (line, want) in [("pause", Command::Pause), ("resume",Command::Resume), ("sleep",Command::Sleep),
            ("screen off",Command::ScreenOff), ("wake",Command::Wake), ("autosave",Command::Autosave(None)), ("autosave 42",Command::Autosave(Some(42))),
            ("reload",Command::Reload), ("restart",Command::Restart), (crate::players::COMMAND,Command::Players),
            ("cheats",Command::Cheats), ("audio\tstats",Command::AudioStats), ("disc next",Command::Disc("next")),
            ("disc bad",Command::Disc("bad")), ("pixelpath 7",Command::PixelPath(7)),
            ("load earlier3 42 extra",Command::Load(Load::Earlier("earlier3",Some(42)))),
            ("load started1 invalid",Command::Load(Load::Earlier("started1",None))),
            ("load earlier0 42",Command::Load(Load::Slot(None))), ("hardcore on",Command::Hardcore(true)),
            ("hardcore off",Command::Hardcore(false)), ("hardcore",Command::Unknown), ("hardcore maybe",Command::Unknown),
            (AUDIO_ROUTE,Command::AudioRoute), ("audio route extra",Command::Unknown)] {
            assert_eq!(Command::parse(line,false),want,"{line}");
            assert_eq!(Command::parse(line,false).urgent(),matches!(want,Command::Pause));
        }
        for line in ["resume extra", "sleep extra", "wake extra", "screen off extra", "autosave extra",
            "reload extra", "restart extra", "players extra", "cheats extra", "audio stats extra", "disc next extra"] {
            assert_eq!(Command::parse(line,false),Command::Unknown,"{line}");
        }
    }
    #[test]
    fn core_command_literal_space_payloads_are_unchanged() {
        for (line, want) in [("note  a  b  ", Command::Note("a  b")), ("note\ta", Command::Unknown),
            ("opt key value with spaces", Command::Option("key","value with spaces")),
            ("opt key\tvalue", Command::Unknown), ("opt  key value", Command::Option("","key value")),
            ("ctl A none", Command::Control("A","none")), ("osd a|b|1|0", Command::Osd("a|b|1|0"))] {
            assert_eq!(Command::parse(line,false), want, "{line}");
        }
    }
    #[test]
    fn core_command_quit_and_test_inputs_are_strict() {
        // Without a number: a script's or an older pocket-ui's. It may save and end, nothing else.
        for (line, kind) in [("quit", Quit::Save), ("quit\tnosave", Quit::SkipResume), ("quit handoff", Quit::Save), ("quit confirm", Quit::Save), ("quit relaunch", Quit::Save)] {
            assert_eq!(Command::parse(line, false), Command::Quit(Order { kind, token: None }), "{line}");
            assert!(Command::parse(line, false).urgent());
        }
        for kind in [Quit::Save, Quit::SkipResume, Quit::ForSwitch, Quit::Confirm, Quit::Relaunch, Quit::Discard, Quit::Forced] {
            for token in [1, 77, u64::MAX] {
                let token = NonZeroU64::new(token).unwrap();
                assert_eq!(Command::parse(&Order::line(kind, token), false), Command::Quit(Order { kind, token: Some(token) }));
            }
        }
        for line in ["quit save 0", "quit save -1", "quit save 18446744073709551616", "quit save x", "quit save", "quit forced", "quit battery", "quit nosave 0", "quit save 1 2", "quit later 5", "quitnosave"] {
            assert_eq!(Command::parse(line, false), Command::Unknown, "{line}");
        }
        for line in ["quit extra", "quit nosave extra", "quit confirm extra", "pause extra", "press A 25", "peek 0x10", "achievement-demo", "axis lx 1"] {
            assert_eq!(Command::parse(line,false),Command::Unknown, "{line}");
        }
        assert_eq!(Command::parse("press a bad",true),Command::Press(256,100));
        assert_eq!(Command::parse("peek 0X10",true),Command::Peek(0));
        assert_eq!(Command::parse("peek 0x10",true),Command::Peek(16));
        assert!(matches!(Command::parse("axis lx NaN",true),Command::Axis(_,v) if v.is_nan()));
        assert_eq!(Command::parse("night-volume 0", false), Command::NightVolume(0));
        assert_eq!(Command::parse("night-volume 1", false), Command::NightVolume(1));
        assert_eq!(Command::parse("night-volume 3", false), Command::NightVolume(3));
        assert_eq!(Command::parse("night-volume 4", false), Command::Unknown);
        assert_eq!(Command::parse("night-volume nope", false), Command::Unknown);
        assert_eq!(Command::parse(FF_SWITCH_ON, false), Command::FastForwardSwitch(true));
        assert_eq!(Command::parse(FF_SWITCH_OFF, false), Command::FastForwardSwitch(false));
        assert_eq!(Command::parse(ff_switch_command(true), false), Command::FastForwardSwitch(true));
        assert_eq!(Command::parse(ff_switch_command(false), false), Command::FastForwardSwitch(false));
        assert_eq!(Command::parse("ff-switch maybe", false), Command::Unknown);
        assert_eq!(Command::parse("ff-switch on extra", false), Command::Unknown);
    }
}
