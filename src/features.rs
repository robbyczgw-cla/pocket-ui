//! The feature registry: every optional part of pocket-ui, with the switch that turns it on (the same one its
//! Settings page sets), what the first start's profiles do with it, the version it came in and its card (title, one
//! line, a preview). The first start's "How do you like to play?", Settings → Tour and "New in this version" read
//! only this list, so a new feature adds one entry to `FEATURES` (docs/dev/tour.md, "Adding a feature to the tour").
//!
//! Nothing here touches a file: `Switches` is a copy of the App's own settings, the cards change the copy, and the App
//! takes it back and saves it the way each Settings page does (`app_tour.rs`). So a profile never keeps a state of its
//! own; every choice is a switch in Settings afterwards.
//!
//! The cards (`Cards`) are a small state machine with their painting. A card's preview is painted the first time the
//! card is shown (`feature_previews`), at the screen's size and scaled down, and kept while the cards are open.

use std::collections::HashMap;

use crate::curator::prefs::Prefs;
use crate::feature_previews as pv;
use crate::gfx::{mix, Canvas};
use crate::image::Image;
use crate::leds;
use crate::on_start::OnStart;
use crate::second_screen::LowerMode;
use crate::pad::Button;
use crate::palette::*;
use crate::font_style::FontStyle;
use crate::settings::{Frames, Motion, ShelfOrder, TextSize};
use crate::text::{Face, Text};
use crate::touch::Area;
use crate::ui_sound;
use crate::update::newer;

/// The switches the cards and profiles set: copies of what Settings keeps, each in its own file (settings.json,
/// curator.json, sounds.json, haptics.json, leds.json). The App fills it and takes it back (`App::adopt_switches`).
#[derive(Clone, Debug, PartialEq)]
pub struct Switches {
    pub motion: Motion,
    /// Settings › Look › Text size (settings.json's `text_size`).
    pub text_size: TextSize,
    /// Settings › Look › Style (settings.json's `font`); Retro is its fourth value.
    pub font: FontStyle,
    pub on_start: OnStart,
    /// Settings › Continue where I quit (settings.json's `forget_where_quit`, the other way round).
    pub remember_quit: bool,
    pub frames: Frames,
    /// Settings › Playing › Over the game (`over_game`).
    pub over_game: crate::over_game::Level,
    pub curator: Prefs,
    pub sound: ui_sound::Config,
    pub haptics: bool,
    pub leds: leds::Config,
    /// Settings › Games › Box art & downloads › ScreenScraper (settings.json's `screenscraper`): Off until the player
    /// switches it on; no profile ever does.
    pub screenscraper: bool,
    /// The four rows under it (Real spines, labels, box backs, manuals): what ScreenScraper fetches and shows. The Real box
    /// pictures card sets them with its START (`Cards::press_picker`).
    pub screenscraper_show: crate::screenscraper::Show,
    /// Settings › Look › Layout › Order (settings.json's `shelf_order`).
    pub shelf_order: ShelfOrder,
    /// Settings › Look › Cozy extras › Trophies (settings.json's `extras.trophies`): off until the player turns it on.
    pub trophies: bool,
    /// Settings › Look › Seasons (settings.json's `seasons`) as the index of [`crate::seasons::Mode::ALL`]: 0 Off, 1
    /// Lights only, 2 On. Off on a new device and after an update until the player chooses (nothing switches on by
    /// itself).
    pub seasons: u8,
    /// Settings › Look › Cozy extras › Played games on TV (settings.json's `tv_played`): saved spot by default.
    pub tv_played: crate::look_settings::TvPlayed,
    /// Settings › Screen & sound › Lower screen: Game info, Game box, Achievements or Off.
    pub lower_screen: LowerMode,
    /// Settings › Look › Cozy extras › Companion (settings.json's `companion`): Cat on a new device, Off hides only the pet.
    pub companion: crate::room_props::Pet,
    /// Settings › Look › Theme (settings.json's `colours`).
    pub colours: crate::palette::Colours,
    /// The theme when these switches were read: what the Firefly choice's "Keep current" gives back.
    pub colours_before: crate::palette::Colours,
    /// Settings › Look › Cozy extras › Desk charge mode: off until the player turns it on.
    pub desk_charge: bool,
    /// Settings › Screen & sound › While playing (settings.json's `lower_play`): Off, Console desk or Manual & notes.
    pub lower_play: crate::lower_deck::LowerPlayMode,
    /// Settings › Screen & sound › Headphone pause (settings.json's `headphone_pause_off` inverted): On by default.
    pub headphone_pause: bool,
    /// Settings › Look › Layout (settings.json's `theme`): how Home shows the games.
    pub theme: crate::look_settings::Theme,
    /// Settings › Look › Cozy extras › Pocket TV: Off until the player chooses it.
    pub pocket_tv: crate::pocket_tv::Mode,
}

impl Default for Switches {
    /// The start settings of a new device.
    fn default() -> Switches {
        Switches {
            motion: Motion::default(),
            text_size: TextSize::default(),
            font: FontStyle::default(),
            on_start: OnStart::default(),
            remember_quit: true,
            frames: Frames::default(),
            over_game: crate::over_game::Level::Off,
            curator: Prefs::default(),
            sound: ui_sound::Config::default(),
            haptics: false,
            leds: leds::Config::default(),
            screenscraper: false,
            screenscraper_show: crate::screenscraper::Show::default(),
            shelf_order: ShelfOrder::Console,
            trophies: false,
            seasons: 0,
            tv_played: crate::look_settings::TvPlayed::default(),
            lower_screen: LowerMode::GameInfo,
            companion: crate::room_props::Pet::default(),
            colours: crate::palette::Colours::default(),
            colours_before: crate::palette::Colours::default(),
            desk_charge: false,
            lower_play: crate::lower_deck::LowerPlayMode::Off,
            headphone_pause: true,
            theme: crate::look_settings::Theme::default(),
            pocket_tv: crate::pocket_tv::Mode::Off,
        }
    }
}

/// Whether Big text is on: Large text and a Motion that isn't Full. The Tour card's switch, and what puts Zoom
/// into the pause menu's main page (`app_zoom::zoom_row_on`).
pub fn reading_on(text_size: TextSize, motion: Motion) -> bool {
    text_size == TextSize::Large && motion != Motion::Full
}

/// A feature's switch: on or off, read from and written to `Switches`.
#[derive(Clone, Copy)]
pub struct Switch {
    pub get: fn(&Switches) -> bool,
    pub set: fn(&mut Switches, bool),
}

/// A setting with more than On and Off (Seasons: Off, Lights only, On), read from and written to `Switches` as the index
/// of its value in `names`. Its card offers the names and Later (`Cards::rows`); value 0 is what a new device has, so a
/// profile's `Pick::Off` sets it and `Pick::On` is not used (docs/dev/tour.md).
#[derive(Clone, Copy)]
pub struct Values {
    /// The values as the Settings row names them, the device's start value first.
    pub names: &'static [&'static str],
    /// Index in `names` shown by the static picture, or None when it shows all the choices.
    pub preview_value: Option<usize>,
    pub get: fn(&Switches) -> usize,
    pub set: fn(&mut Switches, usize),
}

/// What a profile does with a switch.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pick {
    On,
    Off,
    /// Leaves it as it is.
    Keep,
}

/// The first start's answer to "How do you like to play?".
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Profile {
    /// "The shelf": the look and switches as they ship.
    Simple,
    /// The start settings with the Easy look (`Profile::look`).
    JustPlay,
    Enthusiast,
    /// The cards, one by one.
    Choose,
    /// Kids Mode's own steps (`app_kids`): no switch of this list changes.
    Child,
}

impl Profile {
    pub const ALL: [Profile; 5] = [Profile::Simple, Profile::JustPlay, Profile::Enthusiast, Profile::Choose, Profile::Child];

    pub fn offered() -> Vec<Profile> {
        Profile::ALL.into_iter().filter(|p| *p != Profile::Child || !crate::device::hides_here("kids")).collect()
    }

    /// Settings › Help & tools › How you like to play: the first start's answers, without Kids Mode (it has its own row).
    pub fn offered_in_settings() -> Vec<Profile> {
        Profile::offered().into_iter().filter(|p| *p != Profile::Child).collect()
    }

    /// The profile the switches stand at: Simple or Enthusiast where they are exactly what it sets, otherwise the
    /// player's own choice.
    pub fn of(switches: &Switches) -> Profile {
        [Profile::Simple, Profile::Enthusiast]
            .into_iter()
            .find(|p| {
                let mut s = switches.clone();
                apply(*p, &mut s);
                s == *switches
            })
            .unwrap_or(Profile::Choose)
    }

    pub fn name(self) -> &'static str {
        match self {
            Profile::Simple => "The shelf",
            Profile::JustPlay => "Easy",
            Profile::Enthusiast => "Enthusiast",
            Profile::Choose => "Choose for yourself",
            Profile::Child => "For a child",
        }
    }

    /// The look this answer comes with.
    pub fn look(self) -> Option<crate::settings::Theme> {
        (self == Profile::JustPlay).then_some(crate::settings::Theme::Big)
    }

    pub fn blurb(self) -> &'static str {
        match self {
            Profile::Simple => "Clean shelf, ready out of the box.",
            Profile::JustPlay => "One big case at a time, zero clutter.",
            Profile::Enthusiast => "Curator picks, play stats, Pixel Path and frames.",
            Profile::Choose => "Pick each feature with a preview: on, off, or later.",
            Profile::Child => "One big, safe shelf with only the games you pick, PIN-locked.",
        }
    }
}

/// A feature's card painter: the feature's own screen (or the part of it that shows the feature) at the screen's
/// size, 1240 x 1080, in the palette in use, with made-up data. No file, no network.
pub type Preview = fn(&mut Canvas, &mut Text);

/// One entry of the registry.
pub struct Feature {
    /// Stable name, kept in settings.json (`tour_later`) and used by the snapshots.
    pub id: &'static str,
    /// The card's title.
    pub title: &'static str,
    /// What it does in everyday words, for the first start's summary; no feature names.
    pub plain: &'static str,
    /// One line under it.
    pub line: &'static str,
    /// Where it is changed or found later.
    pub place: &'static str,
    /// Its section in the user guide, `page.md#anchor` (checked by `doc_checks`).
    pub guide: &'static str,
    /// The version it came in; "New in this version" shows the entries newer than the last version seen.
    pub since: &'static str,
    /// None: nothing to switch, the card says where it is (Settings → Tour and "New in this version" only).
    pub switch: Option<Switch>,
    /// A setting with more than two values instead of `switch` (never both): the card offers each value.
    pub values: Option<Values>,
    pub simple: Pick,
    pub enthusiast: Pick,
    pub preview: Preview,
    /// Not wired yet: which branch brings it. Such entries are never shown.
    pub todo: Option<&'static str>,
    /// "New in this version" only: while the switch is off, A says this ("Try Retro") once the player chose On. The card
    /// itself starts on what is set, as every card (clicking through with A never changes
    /// anything). None: A says Next or Done.
    pub try_it: Option<&'static str>,
}

impl Feature {
    /// `place` as this device has it: on the Brick the lights row is called "Lights & buttons" (`app_settings_groups::row_name`).
    pub fn place_here(&self) -> &'static str {
        #[cfg(feature = "brick")]
        if self.id == "leds" && crate::device::brick() {
            return "Settings › Controls › Lights & buttons";
        }
        // Android has Pocket Media built in: a switch under System, nothing to add.
        if self.id == "pocket_media_110" && crate::device::android_profile() {
            return "Settings › System › Pocket Media";
        }
        self.place
    }

    pub fn pick(&self, p: Profile) -> Pick {
        match p {
            Profile::Simple | Profile::JustPlay => self.simple,
            Profile::Enthusiast => self.enthusiast,
            Profile::Choose | Profile::Child => Pick::Keep,
        }
    }

    pub fn is_on(&self, s: &Switches) -> Option<bool> {
        self.switch.map(|w| (w.get)(s))
    }
}

/// The version every device set up before the cards existed counts as having seen (`Settings::seen_version` unset):
/// the version of the first entries.
pub const BASELINE: &str = "0.1.0";

/// At most this many cards after an update.
pub const NEW_MAX: usize = 3;

fn curator(s: &mut Switches) -> &mut Prefs {
    &mut s.curator
}

/// Every feature, in the order of the cards. The switch cards come first: they are the first start's "Choose
/// yourself". Within each group the order is what a new player needs first (continuing a game, quitting, the feel of
/// the menus), the Curator's cards last: the first-start walk of 2026-11-04 opened the tour on "Lens & smart shelves".
pub static FEATURES: &[Feature] = &[
    Feature {
        // Was "Quit without saving", a pause-menu entry of its own (its id is kept: settings.json's `tour_later`).
        id: "quit_without_saving",
        title: "Continue where I quit",
        plain: "continue where you quit",
        line: "On: Quit auto-saves so you pick right back up. Off: only in-game saves are kept.",
        place: "Settings › Playing › Continue where I quit",
        guide: "settings-playing.md#continue-where-i-quit",
        since: "0.1.0",
        switch: Some(Switch { get: |s| s.remember_quit, set: |s, on| s.remember_quit = on }),
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::remember_quit,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "last_game",
        title: "Continue your last game",
        plain: "continue your last game at start",
        line: "Boots straight back into your last game, right where you left off.",
        place: "Settings › Playing › On start",
        guide: "settings-playing.md#on-start",
        since: "0.1.0",
        switch: Some(Switch {
            get: |s| s.on_start == OnStart::Continue,
            set: |s, on| s.on_start = if on { OnStart::Continue } else { OnStart::Home },
        }),
        values: None,
        simple: Pick::Off,
        enthusiast: Pick::On,
        preview: pv::last_game,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "motion",
        title: "Motion",
        plain: "gentle animations",
        line: "Smooth glides and sliding pages. Off makes every screen snap instantly.",
        place: "Settings › Look › Motion",
        guide: "settings.md#motion",
        since: "0.1.0",
        // Off is Motion Off; Reduced counts as not Full, and a card left on Off keeps it.
        switch: Some(Switch {
            get: |s| s.motion == Motion::Full,
            set: |s, on| s.motion = if on { Motion::Full } else { Motion::Off },
        }),
        values: None,
        simple: Pick::On,
        enthusiast: Pick::On,
        preview: pv::motion,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "easy_to_read",
        title: "Big text",
        plain: "larger text and calmer menus",
        line: "Bigger text, gentle fades, and pause-menu Zoom. Sets Text size and Motion together.",
        place: "Settings › Look › Text size, Settings › Look › Motion",
        guide: "big-text.md#big-text",
        since: "0.2.0",
        // On is Large text and Reduced motion (an Off motion stays Off); off is the design's Normal text and Full motion.
        switch: Some(Switch {
            get: |s| reading_on(s.text_size, s.motion),
            set: |s, on| {
                if on {
                    s.text_size = TextSize::Large;
                    if s.motion == Motion::Full {
                        s.motion = Motion::Reduced;
                    }
                } else {
                    s.text_size = TextSize::Normal;
                    s.motion = Motion::Full;
                }
            },
        }),
        // A choice of its own, not part of a profile: Simple is the defaults, and larger text is for whoever needs it.
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::easy_to_read,
        todo: None,
        try_it: None,
    },
    Feature {
        // The 0.9 update tour's choice of the two text sizes (Normal, Large): a setting of several values (`Values`). The
        // first start asks it on the welcome (`FIRST_START_ASKS`).
        id: "text_size",
        title: "Text size",
        plain: "larger text",
        line: "Text is now the same size on every handheld. Want it bigger? Choose Large.",
        place: "Settings › Look › Text size",
        guide: "settings.md#text-size",
        since: "0.9.0",
        switch: None,
        values: Some(Values {
            names: &["Normal", "Large"],
            preview_value: None,
            get: |s| usize::from(s.text_size == TextSize::Large),
            set: |s, i| s.text_size = if i == 1 { TextSize::Large } else { TextSize::Normal },
        }),
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::text_size,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "seasons",
        title: "Seasons in your room",
        plain: "decorations for the time of year",
        line: "Warm lights, a wreath and candles in winter: your room follows the seasons.",
        place: "Settings › Look › Seasons",
        guide: "settings.md#seasons",
        since: "0.9.0",
        switch: None,
        values: Some(Values {
            names: &["Off", "Lights only", "On"],
            preview_value: Some(2),
            get: |s| s.seasons as usize,
            set: |s, i| s.seasons = i.min(2) as u8,
        }),
        // A taste, not part of a profile (Off on every new device anyway: nothing switches on by itself).
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::seasons,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "lower_screen",
        title: "Lower screen",
        plain: "console deck and DS bottom screen below",
        line: "Shows your game's console, box and cartridge below the shelf, and both screens in DS games.",
        place: "Settings › Screen & sound › Lower screen",
        guide: "android-mvp.md#two-screens",
        since: "0.10.0",
        switch: None,
        values: Some(Values {
            names: &["Off", "Game info", "Game box", "Achievements"],
            preview_value: Some(1),
            get: |s| match s.lower_screen { LowerMode::Off => 0, LowerMode::GameInfo => 1, LowerMode::GameBox => 2, LowerMode::Achievements => 3 },
            set: |s, i| s.lower_screen = [LowerMode::Off, LowerMode::GameInfo, LowerMode::GameBox, LowerMode::Achievements][i],
        }),
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::lower_screen,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "tv_played",
        title: "Played games on TV",
        plain: "choose what the cabinet TV shows for played games",
        line: "Choose whether the cabinet TV shows where you left off or a gameplay preview.",
        place: "Settings › Look › Cozy extras › Played games on TV",
        guide: "settings.md#cozy-extras",
        since: "0.10.0",
        switch: None,
        values: Some(Values {
            names: &["Where you left off", "Playing"],
            preview_value: Some(1),
            get: |s| usize::from(s.tv_played == crate::look_settings::TvPlayed::Playing),
            set: |s, i| {
                s.tv_played = if i == 1 {
                    crate::look_settings::TvPlayed::Playing
                } else {
                    crate::look_settings::TvPlayed::Saved
                };
            },
        }),
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::tv_played,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "retro_look",
        title: "Retro",
        plain: "an old handheld's look for every menu",
        line: "Crisp pixel type, chunky frames, icons and menu blips. Your shelf and box art stay.",
        place: "Settings › Look › Style › Retro",
        guide: "theme.md#style",
        since: "0.3.0",
        // On is the Retro style; Off goes back to the default type (another style chosen before stays: Off only changes
        // anything while Retro is on).
        switch: Some(Switch {
            get: |s| s.font == FontStyle::Retro,
            set: |s, on| s.font = if on { FontStyle::Retro } else { FontStyle::Barlow },
        }),
        // A taste, not part of a profile.
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::retro_look,
        todo: None,
        try_it: Some("Try Retro"),
    },
    Feature {
        id: "sounds",
        title: "Menu sounds",
        plain: "soft clicks in the menus",
        line: "Subtle clicks as you browse menus. Silent in games.",
        place: "Settings › Screen & sound › Menu sounds",
        guide: "playing.md#menu-sounds",
        since: "0.1.0",
        switch: Some(Switch {
            get: |s| s.sound.on,
            set: |s, on| s.sound.on = on,
        }),
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::sounds,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "haptics",
        title: "Haptics",
        plain: "a light tick as you move",
        line: "A light tactile tick as you move through menus.",
        place: "Settings › Controls › Haptics",
        guide: "settings.md#open-settings",
        since: "0.1.0",
        switch: Some(Switch {
            get: |s| s.haptics,
            set: |s, on| s.haptics = on,
        }),
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::haptics,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "leds",
        title: "Stick lights",
        plain: "lights around the sticks",
        line: "Stick rings glow in a soft colour. Tune colour and brightness in Settings.",
        place: "Settings › Controls › LEDs",
        guide: "settings-sound.md#leds",
        since: "0.1.0",
        switch: Some(Switch {
            get: |s| s.leds.mode != leds::Mode::Off,
            set: |s, on| {
                // On keeps a choice made before (Battery, a colour); from Off it is the colour.
                if !on {
                    s.leds.mode = leds::Mode::Off;
                } else if s.leds.mode == leds::Mode::Off {
                    s.leds.mode = leds::Mode::Colour;
                }
            },
        }),
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::leds,
        todo: None,
        try_it: None,
    },
    // ---- nothing to switch: where it is ----
    Feature {
        id: "frames",
        title: "Screen frames on every console",
        plain: "frames around the picture on every console",
        line: "Adds matching screen frames to home consoles too, not just handhelds.",
        place: "Settings › Playing › Screen frames",
        guide: "settings-playing.md#screen-frames",
        since: "0.1.0",
        switch: Some(Switch {
            get: |s| s.frames == Frames::Every,
            set: |s, on| s.frames = if on { Frames::Every } else { Frames::Off },
        }),
        values: None,
        simple: Pick::Off,
        enthusiast: Pick::On,
        preview: pv::frames,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "echoes",
        title: "Similar games",
        plain: "suggestions for similar games",
        line: "On every game card: similar games you already own, with a short reason why.",
        place: "Settings › Games › Curator",
        guide: "curator.md#similar-games",
        since: "0.1.0",
        switch: Some(Switch {
            get: |s| s.curator.echoes,
            set: |s, on| curator(s).echoes = on,
        }),
        values: None,
        simple: Pick::Off,
        enthusiast: Pick::On,
        preview: pv::echoes,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "versions",
        title: "Versions",
        plain: "other versions of a game",
        line: "Multi-system games show once in mixed lists and launch your favourite version.",
        place: "Settings › Games › Curator",
        guide: "curator.md#versions",
        since: "0.1.0",
        switch: Some(Switch {
            get: |s| s.curator.merge_versions,
            set: |s, on| curator(s).merge_versions = on,
        }),
        values: None,
        simple: Pick::Off,
        enthusiast: Pick::On,
        preview: pv::versions,
        todo: None,
        try_it: None,
    },


    Feature {
        id: "play_history",
        title: "Play history",
        plain: "your play time by week and year",
        line: "Curator › History: your weekly, monthly and yearly play log, plus Year in review.",
        place: "Settings › Games › Curator",
        guide: "curator.md#play-history",
        since: "0.1.0",
        switch: Some(Switch {
            get: |s| s.curator.history,
            set: |s, on| curator(s).history = on,
        }),
        // On from the start for everyone: it takes no room until something was played, and never pops up.
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::On,
        preview: pv::play_history,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "echoes_elsewhere",
        title: "Similar games beyond this device",
        plain: "suggestions from games you don't own yet",
        line: "Similar games also lists a few games you don't have, from the offline game list. Names only.",
        place: "Settings › Games › Curator",
        guide: "curator.md#similar-games",
        since: "0.1.0",
        switch: Some(Switch {
            get: |s| s.curator.not_on_device,
            set: |s, on| curator(s).not_on_device = on,
        }),
        values: None,
        simple: Pick::Off,
        enthusiast: Pick::On,
        preview: pv::echoes_elsewhere,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "pixel_path",
        title: "Pixel Path",
        plain: "picture and sound details in the pause menu",
        line: "In the pause menu: how a game's picture and sound reach you, stage by stage, graded in colour.",
        place: "Settings › Games › Curator",
        guide: "pause-menu.md#pixel-path",
        since: "0.1.0",
        switch: Some(Switch {
            get: |s| s.curator.pixel_path,
            set: |s, on| curator(s).pixel_path = on,
        }),
        values: None,
        simple: Pick::Off,
        enthusiast: Pick::On,
        preview: pv::pixel_path,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "pixel_path_live",
        title: "Pixel Path over every game",
        plain: "a line of picture details over every game",
        line: "A clean live strip over the game: core, scale, FPS, latency and audio.",
        place: "Settings › System › Advanced › Over the game",
        guide: "pause-menu.md#pixel-path-over-the-game",
        since: "0.1.0",
        // Over the game's Pixel Path level (below a console's or a game's own choice); Off takes only that level
        // away, so the FPS line stays where it was chosen. It doesn't need the pause menu's Pixel Path (2026-10-25).
        switch: Some(Switch {
            get: |s| s.over_game == crate::over_game::Level::PixelPath && s.curator.pixel_path,
            set: |s, on| {
                use crate::over_game::Level;
                if on {
                    // The level comes with the pause menu's Pixel Path, as in the Enthusiast profile (`Level::offered`).
                    s.over_game = Level::PixelPath;
                    curator(s).pixel_path = true;
                } else if s.over_game == Level::PixelPath {
                    s.over_game = Level::Off;
                }
            },
        }),
        values: None,
        simple: Pick::Keep,
        // A line over every game is a choice of its own, not part of a profile (on the RG28XX).
        enthusiast: Pick::Keep,
        preview: pv::pixel_path_live,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "lens",
        title: "Lens & smart shelves",
        plain: "pick games by mood and length",
        line: "Combine mood, genre and length filters, then pin any mix as an auto-updating shelf.",
        place: "Settings › Games › Curator",
        guide: "curator.md#lens",
        since: "0.1.0",
        switch: Some(Switch {
            get: |s| s.curator.lens,
            set: |s, on| curator(s).lens = on,
        }),
        // On everywhere; how much of Curator Home shows is the profile's (`apply`).
        values: None,
        simple: Pick::On,
        enthusiast: Pick::On,
        preview: pv::lens,
        todo: None,
        try_it: None,
    },
    Feature {
        // 0.9.0: Off until the player switches it on (nothing new starts by itself); a Cozy extra, so its Settings row
        // and this card switch the same key (`cozy_extras::Extra::Trophies`).
        id: "trophies",
        title: "Trophies on the shelf",
        plain: "cups for your achievements",
        line: "Your RetroAchievements stand as bronze, silver and gold cups next to your games.",
        place: "Settings › Look › Cozy extras › Trophies",
        guide: "achievements.md#trophies-on-the-shelf",
        since: "0.9.0",
        switch: Some(Switch { get: |s| s.trophies, set: |s, on| s.trophies = on }),
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::trophies,
        todo: None,
        try_it: Some("Turn on"),
    },
    Feature {
        // 0.8.0: Off on every device until the player switches it on (a card's A or Settings), never by a profile. The
        // first start asks on its Box art step, so it is not one of "Choose for yourself" (`FIRST_START_ASKS`); after an
        // update it is a card once, with what it sends (`NOTES`). Only in builds that have it (`in_this_build`).
        id: "screenscraper",
        title: "Real box pictures",
        plain: "real box spines, labels and backs",
        line: "Real spines, labels, box backs and manuals.",
        place: "Settings › Games › Box art & downloads › ScreenScraper",
        guide: "extras.md#screenscraper",
        since: "0.8.0",
        switch: Some(Switch { get: |s| s.screenscraper, set: |s, on| s.screenscraper = on }),
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::screenscraper,
        todo: None,
        try_it: Some("Turn on"),
    },
    Feature {
        // 0.8.0: Order on the first start's look step, so also not one of "Choose for yourself" (`FIRST_START_ASKS`).
        id: "shelf_by_series",
        title: "Shelves by series",
        plain: "your games grouped by series",
        line: "Home groups your games by series, from every console, in release order.",
        place: "Settings › Look › Layout › Order",
        guide: "playing.md#shelves-by-series",
        since: "0.8.0",
        switch: Some(Switch {
            get: |s| s.shelf_order == ShelfOrder::Series,
            set: |s, on| s.shelf_order = if on { ShelfOrder::Series } else { ShelfOrder::Console },
        }),
        // A taste, not part of a profile.
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::shelf_by_series,
        todo: None,
        // No offer: the card starts on what is set (Off), so A clicking through the update's cards keeps Home by console;
        // Up to On turns it on (after reukiodo turned it on by chance).
        try_it: None,
    },
    Feature {
        // The 80s, 90s and 2000s rooms came in 0.9.0 with no word in its tour; 0.9.1 renames their row Theme and brings
        // them to Retro, so the update to it says where they are.
        id: "era_rooms",
        title: "80s, 90s and 2000s rooms",
        plain: "80s, 90s and 2000s rooms",
        line: "Put a full room behind your shelf in Settings › Look › Theme.",
        place: "Settings › Look › Theme",
        guide: "theme.md#theme",
        since: "0.9.1",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::era_rooms,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "search",
        title: "Search and the letter jump",
        plain: "Search and the letter jump",
        line: "Press SELECT on any shelf to search. Tap L2 or R2 to jump through any list by letter.",
        place: "SELECT on the shelf. L2 / R2 in any list",
        guide: "playing.md#finding-a-game",
        since: "0.1.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::search,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "console_credits",
        title: "Console credits",
        plain: "Console credits",
        line: "Console history, hardware specs and family tree, linked straight to your games.",
        place: "X on a console page (X on a system on Home)",
        guide: "console-pages.md#credits--links",
        since: "0.1.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::console_credits,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "players",
        title: "Players",
        plain: "Players",
        line: "Up to 4 players in pocket-ui's player; each new controller joins as the next player.",
        place: "Pause menu (HOME) › Players",
        guide: "pause-menu.md#players",
        since: "0.1.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::players,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "run_ahead",
        title: "Run-ahead",
        plain: "less input delay in older games",
        line: "Shaves 1-2 frames off input lag on lighter consoles.",
        place: "Pause menu › Options › Speed, rumble, fan",
        guide: "options.md#run-ahead",
        since: "0.1.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::run_ahead,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "runs_on",
        title: "Runs on",
        plain: "Runs on",
        line: "Pick the emulator per console or per game, plus RetroArch picture settings.",
        place: "START on a game card or a console page",
        guide: "options.md#runs-on",
        since: "0.1.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::runs_on,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "achievements",
        title: "RetroAchievements",
        plain: "RetroAchievements",
        line: "Sign in once to unlock RetroAchievements in pocket-ui's player.",
        place: "Settings › Playing › RetroAchievements",
        guide: "achievements.md#sign-in",
        since: "0.1.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::achievements,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "sync",
        title: "Syncthing",
        plain: "Syncthing",
        line: "Keeps saves and save states synced across your devices via Syncthing.",
        place: "Settings › Connections › Syncthing",
        guide: "sync.md#turn-it-on",
        since: "0.1.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::sync,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "tailscale",
        title: "Tailscale",
        plain: "Tailscale",
        line: "Access this Pocket from your phone or PC, even away from home.",
        place: "Settings › Connections › Tailscale",
        guide: "remote.md#turn-it-on-and-sign-in",
        since: "0.1.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::tailscale,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "tools",
        title: "Tools",
        plain: "Tools",
        line: "Emulator menus, controller test & calibration, file manager and terminal.",
        place: "Settings › System › Advanced › Tools",
        guide: "extras.md#tools",
        since: "0.1.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::tools,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "cozy_extras",
        title: "Cozy extras",
        plain: "Cozy extras",
        line: "Toggle each tactile detail: real cases, stickers, printed discs and more.",
        place: crate::cozy_extras::PAGE,
        guide: "settings.md#cozy-extras",
        since: "0.1.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::cozy_extras,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "perf_fan",
        title: "Performance & fan",
        plain: "Performance & fan",
        line: "Tune performance and a smooth fan curve that ramps gently instead of pulsing.",
        place: "Settings › System › Advanced › Performance & fan",
        guide: "performance.md#performance-and-fan",
        since: "0.1.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::perf_fan,
        todo: None,
        try_it: None,
    },
    Feature {
        // The tree of 2026-11-13 (SETTINGS-IA-DECISION, package 2): nothing to switch, the card says what moved.
        id: "settings_at_once",
        title: "Settings at once",
        plain: "Settings at once",
        line: "Press START for Settings. Use L1 and R1 to switch tabs.",
        place: "START, then L1 / R1",
        guide: "settings.md#open-settings",
        since: "0.4.1",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::settings_tabs,
        todo: None,
        try_it: None,
    },
    // ---- 0.9.0: new, nothing to switch (lines on the update tour's "Also new") ----
    // "Also new" shows the lines only when every entry's line fits (`update_tour::paint_also`): each `line` stays one line
    // on the Brick (1024x768) in Normal text in every language, where six entries have room for one line each.
    Feature {
        // "Your year on pocket-ui" (`year_shelf`): nothing to switch, the first line on the update tour's "Also new" (a
        // seasonal feature: on a screen with room for three lines it must not be the one left out). Its own
        // toast on Home comes from 15 December, never on the start the tour opened (`app_year::year_tick`).
        id: "your_year",
        title: "Your year on pocket-ui",
        plain: "Your year on pocket-ui",
        line: "Your year in review, card by card, in Curator.",
        place: "Curator › Your 2026",
        guide: "curator.md#your-year-on-pocket-ui",
        since: "0.9.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::search,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "tv_era",
        title: "The TV fits your console",
        plain: "The TV fits your console",
        line: "In the Cabinet look, the TV matches your console's era.",
        place: "Settings › Look › Layout › Cabinet",
        guide: "playing.md#the-tv-on-the-cabinet",
        since: "0.9.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::search,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "search_cue",
        title: "Search from the top shelf",
        plain: "Search from the top shelf",
        line: "In the Cabinet look, press Up on the top shelf to search.",
        place: "Home: Up on the top shelf",
        guide: "playing.md#finding-a-game",
        since: "0.9.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::search,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "armgba",
        title: "Game Boy Advance runs lighter",
        plain: "Game Boy Advance runs lighter",
        line: "Lighter than mGBA, with the same picture and in-game saves.",
        place: "Settings › Playing › Emulators › Game Boy Advance",
        guide: "systems.md#armgba",
        since: "0.9.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::search,
        todo: None,
        try_it: None,
    },
    // Old computers' games start with their floppy disk or tape (`media::floppy_of`, `insert_scene::Way`): a line on
    // "Also new", after Your year and the other 0.9 lines (Smart Pro Large shows three).
    Feature {
        id: "computer_media",
        title: "Old computer games start on disk",
        plain: "Old computer games start on disk",
        line: "Disks slide into the drive, ZX Spectrum tapes into the deck.",
        place: "Settings › Look › Game start animation",
        guide: "playing.md#cozy-launch-animations",
        since: "0.9.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::search,
        todo: None,
        try_it: None,
    },
    // ---- 0.9.1 ----
    // The Console screen frame (`frames_v2`): a line on "Also new" for 0.9.1.
    Feature {
        id: "console_frames",
        title: "Frames that look like your console",
        plain: "Frames that look like your console",
        line: "Pick Console under Screen frame.",
        place: "Options › Picture › Screen frame",
        guide: "options-screen.md#screen-frame",
        since: "0.9.1",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::search,
        todo: None,
        try_it: None,
    },
    // SELECT on the shelf opens the search, held it opens Recent games (`select_key`): the key changed, so a line on
    // "Also new" says so to everyone who had SELECT for Recent games.
    Feature {
        id: "select_search",
        title: "SELECT now opens Search",
        plain: "SELECT now opens Search",
        line: "Press SELECT on any shelf to find a game by name. Hold it for Recent games.",
        place: "SELECT on any shelf",
        guide: "playing.md#finding-a-game",
        since: "0.9.1",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::search,
        todo: None,
        try_it: None,
    },
    // ---- 0.10.0: new, nothing to switch (lines on the update tour's "Also new") ----
    Feature {
        id: "game_table",
        title: "Game Table",
        plain: "Game Table",
        line: "Read manuals, guides and notes in HOME › Manual & notes.",
        place: "Pause menu (HOME) › Manual & notes",
        guide: "pause-menu.md#the-pause-menu-home",
        since: "0.10.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::game_table,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "rom_hacks",
        title: "ROM hacks & patches",
        plain: "ROM hacks & patches",
        line: "Switch .ips, .bps and .ups patches per game, with own saves.",
        place: "Game card › Details › Patch",
        guide: "patches-msu1.md#way-1-soft-patch-on-your-pocket-recommended",
        since: "0.10.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::search,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "romm_shelf",
        title: "RomM shelf downloads & save sync",
        plain: "RomM shelf downloads & save sync",
        line: "Download a whole shelf quietly and sync saves per game.",
        place: "Quick settings › Download this shelf, or Game card › Sync saves",
        guide: "romm.md#playing-a-romm-game",
        since: "0.10.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::search,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "console_colours_010",
        title: "Ten new console colours",
        plain: "Ten new console colours",
        line: "New GBA SP, N64 and GameCube colours, plus SNES US art.",
        place: "X on a console › Left / Right",
        guide: "settings.md#console-colours",
        since: "0.10.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::search,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "import_saves",
        title: "Import saves from your card",
        plain: "Import saves from your card",
        line: "Copy saves/<system>/ folders next to your games in one press.",
        place: "Settings › Games › Import saves",
        guide: "bring-your-games.md#moving-your-saves",
        since: "0.10.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::search,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "frames_polish_010",
        title: "Sharper small screens & polished frames",
        plain: "Sharper small screens & polished frames",
        line: "Cleaner Console frames, crisp text on 640x480 and smoother 2000s room walls.",
        place: "Pause menu › Options › Picture › Screen frame",
        guide: "options-screen.md#screen-frame",
        since: "0.10.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::frames,
        todo: None,
        try_it: None,
    },
    // ---- 0.11.0: three choices (the update tour's first two pages), each starting on what is set ----
    // The room's pet, or none: Off hides only the pet, every other decoration stays (`room_props::Pet::visible`).
    Feature {
        id: "companion",
        title: "Room companion",
        plain: "a pet on your shelves and desk",
        line: "Pick a pet for your Firefly shelves and desk, or none at all.",
        place: "Settings › Look › Cozy extras › Companion",
        guide: "settings.md#cozy-extras",
        since: "0.11.0",
        switch: None,
        values: Some(Values {
            names: &["Off", "Cat", "Jack Russell", "Maltese"],
            preview_value: None,
            get: |s| crate::room_props::Pet::CHOICES.iter().position(|p| *p == s.companion).unwrap_or(1),
            set: |s, i| {
                if let Some(p) = crate::room_props::Pet::CHOICES.get(i) {
                    s.companion = *p;
                }
            },
        }),
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::companion,
        todo: None,
        try_it: None,
    },
    // The Firefly theme: Right puts it on, Left gives back the theme the tour started on (`Switches::colours_before`).
    Feature {
        id: "firefly",
        title: "Firefly theme",
        plain: "a lakeside cabin theme",
        line: "Cherry wood shelves by a lake full of fireflies, in Retro and Barlow.",
        place: "Settings › Look › Theme",
        guide: "theme.md#theme",
        since: "0.11.0",
        switch: None,
        values: Some(Values {
            names: &["Keep current", "Firefly"],
            preview_value: Some(1),
            get: |s| usize::from(s.colours == crate::palette::Colours::Firefly),
            set: |s, i| {
                s.colours = if i == 1 {
                    crate::palette::Colours::Firefly
                } else if s.colours_before != crate::palette::Colours::Firefly {
                    s.colours_before
                } else {
                    crate::palette::Colours::default()
                };
            },
        }),
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::firefly,
        todo: None,
        try_it: None,
    },
    // Cozy extras › Desk charge mode as two values, not a switch: the first start's "Choose for yourself" stays as it was.
    Feature {
        id: "desk_charge_mode",
        title: "Desk charge mode",
        plain: "a calm clock while charging",
        line: "A calm bedside clock while your handheld charges.",
        place: "Settings › Look › Cozy extras › Desk charge mode",
        guide: "settings.md#cozy-extras",
        since: "0.11.0",
        switch: None,
        values: Some(Values {
            names: &["Off", "On"],
            preview_value: Some(1),
            get: |s| usize::from(s.desk_charge),
            set: |s, i| s.desk_charge = i == 1,
        }),
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::desk_charge,
        todo: None,
        try_it: None,
    },
    // ---- 0.11.0: new, nothing to switch (the six lines of "Also new") ----
    Feature {
        id: "game_details_011",
        title: "Game Details & 3D Box",
        plain: "Game Details & 3D Box",
        line: "Press X for five clean cards, or SELECT or tap the box to spin it in 3D.",
        place: "Game card (X)",
        guide: "library.md#opening-a-card",
        since: "0.11.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::runs_on,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "art_011",
        title: "60 pixel-art consoles & 9 new colours",
        plain: "60 pixel-art consoles & 9 new colours",
        line: "Unified pixel-art consoles, polished launch animations and nine new colour variants.",
        place: "X on a console › Left / Right",
        guide: "settings.md#console-colours",
        since: "0.11.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::console_credits,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "romm_011",
        title: "RomM 5.5.2 save sync",
        plain: "RomM 5.5.2 save sync",
        line: "Native save channels and conflict-safe snapshots under Saves.",
        place: "Game card › Saves › Sync saves",
        guide: "romm.md#your-saves-on-every-pocket",
        since: "0.11.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::sync,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "lower_table_011",
        title: "Dual-screen console table",
        plain: "Dual-screen console table",
        line: "Every console and handheld now uses its animated rig on the lower screen.",
        place: "Settings › Screen & sound › Lower screen",
        guide: "android-mvp.md#two-screens",
        since: "0.11.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::lower_screen,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "card_achievements_011",
        title: "Achievements on the game card",
        plain: "Achievements on the game card",
        line: "Browse a game's full achievement list under Info, even before playing.",
        place: "Game card (X) › Info › Achievements",
        guide: "achievements.md#on-the-game-card-and-the-console-page",
        since: "0.11.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::achievements,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "discs_011",
        title: "Organize multi-disc games & DS mic",
        plain: "Organize multi-disc games & DS mic",
        line: "Group multi-disc games under Help & tools, and hold L3 to blow into the DS mic.",
        place: "Settings › Help & tools › Organize multi-disc games",
        guide: "settings-system.md#help--tools",
        since: "0.11.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::tools,
        todo: None,
        try_it: None,
    },
    // ---- 0.12.0: choices (platform-filtered) and up to six platform-tailored lines on "Also new" ----
    Feature {
        id: "while_playing",
        title: "While playing",
        plain: "a console desk or manual below while playing",
        line: "Keep save slots and quick buttons or your game's manual below while you play.",
        place: "Settings › Screen & sound › While playing",
        guide: "android-mvp.md#two-screens",
        since: "0.12.0",
        switch: None,
        values: Some(Values {
            names: &["Off", "Console desk", "Manual & notes"],
            preview_value: None,
            get: |s| crate::lower_deck::LowerPlayMode::ALL.iter().position(|m| *m == s.lower_play).unwrap_or(0),
            set: |s, i| {
                if let Some(m) = crate::lower_deck::LowerPlayMode::ALL.get(i) {
                    s.lower_play = *m;
                }
            },
        }),
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::while_playing,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "headphone_pause",
        title: "Headphone pause",
        plain: "pause and mute when headphones disconnect",
        line: "Mutes and pauses your game the moment headphones unplug. On by default.",
        place: "Settings › Screen & sound › Headphone pause",
        guide: "settings-sound.md#screen--sound",
        since: "0.12.0",
        switch: None,
        values: Some(Values {
            names: &["Off", "On"],
            preview_value: None,
            get: |s| usize::from(s.headphone_pause),
            set: |s, i| s.headphone_pause = i == 1,
        }),
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::headphone_pause,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "lower_box_and_keys_012",
        title: "Lower Game box & touch keyboard",
        plain: "Lower Game box & touch keyboard",
        line: "Turn 3D boxes under Lower screen and search with big lower keys.",
        place: "Settings › Screen & sound › Lower screen",
        guide: "android-mvp.md#two-screens",
        since: "0.12.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::lower_screen,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "web_android_012",
        title: "Web companion on Android",
        plain: "Web companion on Android",
        line: "Browse, rate and upload games from a browser on your home network.",
        place: "Settings › Connections › Web companion",
        guide: "web-companion.md#on-android",
        since: "0.12.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::web_android,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "android_media_012",
        title: "Memory card artwork & Save backup",
        plain: "Memory card artwork & Save backup",
        line: "Move covers to a memory card and mirror saves to pocket-ui/.",
        place: "Settings › System › Artwork storage",
        guide: "android-mvp.md#artwork-storage",
        since: "0.12.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::android_media,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "spin_the_box_012",
        title: "Spin the box",
        plain: "Spin the box",
        line: "Turn any game's 3D box under Game details › Manual & media.",
        place: "Game details › Manual & media › 3D Box",
        guide: "library.md#the-game-box",
        since: "0.12.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::spin_the_box,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "game_details_pages_012",
        title: "Calmer Game details & keepsakes",
        plain: "Calmer Game details & keepsakes",
        line: "Full-page sections with L1 and R1, plus a keepsake when finished.",
        place: "Game card (X)",
        guide: "library.md#your-keepsake-card",
        since: "0.12.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::keepsake_card,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "pick_several_012",
        title: "Pick several games at once",
        plain: "Pick several games at once",
        line: "Mark games under Cozy extras, then press START to edit them together.",
        place: "Game card (X) › Cozy extras › Pick several games",
        guide: "library.md#change-several-games-at-once",
        since: "0.12.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::pick_several,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "bluetooth",
        title: "Bluetooth in the pause menu",
        plain: "Bluetooth in the pause menu",
        line: "Connect paired audio and controllers under Options › Bluetooth.",
        place: "Pause menu › Options › Bluetooth",
        guide: "pause-menu.md#the-pause-menu-home",
        since: "0.12.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::pause_bluetooth,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "card_import",
        title: "Move from another card",
        plain: "Move from another card",
        line: "Copy games, saves, BIOS and covers from another card or USB drive.",
        place: "Settings › Games › Move from another card",
        guide: "bring-your-games.md#move-from-another-card",
        since: "0.12.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::card_import,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "night_volume_012",
        title: "Night volume",
        plain: "Night volume",
        line: "Three extra quiet steps below volume step 1 for late evenings.",
        place: "Volume down below step 1",
        guide: "settings-sound.md#screen--sound",
        since: "0.12.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::night_volume,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "look_100",
        title: "Your look",
        plain: "how your games are shown",
        line: "Pick how your games stand on Home. Your current look stays until you change it.",
        place: "Settings › Look › Layout",
        guide: "settings.md#choose-a-look",
        since: "1.0.0",
        switch: None,
        // In `Theme::ALL`'s order.
        values: Some(Values {
            names: &["Cabinet", "Shelf", "Easy", "Split"],
            preview_value: None,
            get: |s| crate::look_settings::Theme::ALL.iter().position(|t| *t == s.theme).unwrap_or(0),
            set: |s, i| s.theme = crate::look_settings::Theme::ALL.get(i).copied().unwrap_or(s.theme),
        }),
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::look_choice,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "pocket_tv_100",
        title: "Pocket TV",
        plain: "a little retro TV while your handheld rests",
        line: "Turn your idle handheld into a cozy little TV. It is off until you choose it.",
        place: "Settings › Look › Cozy extras › Pocket TV",
        guide: "settings.md#cozy-extras",
        since: "1.0.0",
        switch: None,
        // In `pocket_tv::Mode::ALL`'s order.
        values: Some(Values {
            names: &["Off", "While charging", "Always"],
            preview_value: None,
            get: |s| crate::pocket_tv::Mode::ALL.iter().position(|m| *m == s.pocket_tv).unwrap_or(0),
            set: |s, i| s.pocket_tv = crate::pocket_tv::Mode::ALL.get(i).copied().unwrap_or(s.pocket_tv),
        }),
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::pocket_tv,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "box_backs_100",
        title: "Living Box Backs",
        plain: "Living Box Backs",
        line: "Turn a box to see your progress in over 70 games.",
        place: "Game details › SELECT",
        guide: "library.md#the-game-box",
        since: "1.0.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::spin_the_box,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "cabinet_art_100",
        title: "Arcade cabinet & clear cases",
        plain: "Arcade cabinet & clear cases",
        line: "In Cabinet, arcade games get their own machine and PlayStation games clear cases.",
        place: "Settings › Look › Layout › Cabinet",
        guide: "playing.md#the-tv-on-the-cabinet",
        since: "1.0.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::era_rooms,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "custom_themes_100",
        title: "Your own themes",
        plain: "Your own themes",
        line: "Upload colour themes and screen frames in the Web companion.",
        place: "Settings › Connections › Web companion",
        guide: "web-companion.md#what-you-can-do",
        since: "1.0.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::frames,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "mystery_box_100",
        title: "Mystery Box",
        plain: "Mystery Box",
        line: "Press Y on Just Play and try an unplayed game for five minutes.",
        place: "Curator › Mystery Box",
        guide: "curator.md#just-play",
        since: "1.0.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::lens,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "pixel_looks_100",
        title: "Pixel Transparency strength",
        plain: "Pixel Transparency strength",
        line: "Choose Subtle, Authentic or Strong for your handheld games.",
        place: "Pause menu › Options › Picture",
        guide: "options.md#look",
        since: "1.0.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::frames,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "migrate_100",
        title: "Import existing library",
        plain: "Import existing library",
        line: "Bring over saves and favourites. Your original files stay as they are.",
        place: "Settings › System › Advanced › Import existing library",
        guide: "settings-system.md#advanced",
        since: "1.0.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::card_import,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "ambient_leds_100",
        title: "Lights that match your game",
        plain: "Lights that match your game",
        line: "Choose Cover & console and the lights follow your game.",
        place: "Settings › Controls › Lights & buttons",
        guide: "settings-sound.md#leds",
        since: "1.0.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::leds,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "dock_mode_100",
        title: "TV dock mode",
        plain: "TV dock mode",
        line: "Connect a TV for bigger text and a wireless controller as Player 1.",
        place: "Settings › Screen & sound › TV dock mode",
        guide: "settings-sound.md#screen--sound",
        since: "1.0.0",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::tools,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "night_express_110",
        title: "Night Express",
        plain: "Night Express",
        line: "Take a window seat on a mountain train with a working station clock.",
        place: "Settings › Look › Theme",
        guide: "theme.md#theme",
        since: "1.1.0-beta.3",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::night_express,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "pocket_media_110",
        title: "Pocket Media",
        plain: "Pocket Media",
        line: "Watch films, resume episodes or play music without changing your files.",
        place: "Settings › System › Add-ons",
        guide: "settings-system.md#add-ons",
        since: "1.1.0-beta.2",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::pocket_media,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "lens_110",
        title: "Lens & smart shelves",
        plain: "Lens & smart shelves",
        line: "Press X on a value to hide its games, or build a shelf in the Web companion.",
        place: "Settings › Games › Curator",
        guide: "curator.md#lens",
        since: "1.1.0-beta.1",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::lens,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "box_art_110",
        title: "Bigger covers on 4:3",
        plain: "Bigger covers on 4:3",
        line: "Covers are bigger in Cabinet, Split and Easy, and in Shelf with Large text.",
        place: "Settings › Look › Layout",
        guide: "playing.md#looks",
        since: "1.1.0-beta.1",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::bigger_covers,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "saturn_cheats_110",
        title: "Saturn cheats",
        plain: "Saturn cheats",
        line: "Turn cheats on or off in Saturn games right from the pause menu.",
        // The pause menu's row appears only once there are codes: the place is where Android gets them.
        place: "Settings › Games › Box art & downloads › Cheats",
        guide: "options-cheats.md#cheats",
        since: "1.1.0-beta.2",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::saturn_cheats,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "restart_110",
        title: "Restart game",
        plain: "Restart game",
        line: "Start over without losing your in-game save.",
        place: "Pause menu › Options",
        guide: "options.md#restart-game",
        since: "1.1.0-beta.2",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::restart_game,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "fast_forward_110",
        title: "Fast-forward & rewind",
        plain: "Fast-forward & rewind",
        line: "Pick buttons per game or console and turn on Rewind to use its button.",
        place: "Pause menu › Options › Speed, rumble, fan",
        guide: "options.md#fast-forward-and-rewind-buttons",
        since: "1.1.0-beta.2",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::fast_forward,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "box_backs_110",
        title: "More Living Box Backs",
        plain: "More Living Box Backs",
        line: "Wario Land 4, Sonic Advance and four more Game Boy Advance games show your progress.",
        place: "Game details › SELECT",
        guide: "library.md#where-you-are-in-the-game",
        since: "1.1.0-beta.1",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::spin_the_box,
        todo: None,
        try_it: None,
    },
    Feature {
        id: "romm_110",
        title: "RomM pairing & save choices",
        plain: "RomM pairing & save choices",
        line: "Pair RomM 5.0 or newer in the Web companion, and choose which save to keep on a save conflict.",
        place: "Settings › Games › RomM",
        guide: "romm.md#pair-the-pocket",
        since: "1.1.0-beta.1",
        switch: None,
        values: None,
        simple: Pick::Keep,
        enthusiast: Pick::Keep,
        preview: pv::sync,
        todo: None,
        try_it: None,
    },
];

/// The Settings row a card stands or falls with, where the card's id is not the row's own key: hidden there, the card is
/// too (`device::hides`).
fn row_key(id: &'static str) -> &'static str {
    match id {
        "pixel_looks_100" => "frames",
        "custom_themes_100" => "web",
        "migrate_100" => "migrate",
        "dock_mode_100" => "dock_mode",
        "lens_110" => "web",
        "romm_110" => "romm",
        id => id,
    }
}

/// Whether a card is hidden where `hides` answers for a Settings row: with its own row (`row_key`), and RomM's pairing in the
/// browser with the Web companion's too.
fn card_hidden(id: &'static str, hides: impl Fn(&str) -> bool) -> bool {
    hides(row_key(id)) || (id == "romm_110" && hides("web"))
}

/// The wired entries this device offers, as in Settings: no Stick lights without sticks, and services owned by
/// NextUI stay hidden (`device::hides`).
#[cfg(not(feature = "brick"))]
pub fn available() -> impl Iterator<Item = (usize, &'static Feature)> {
    available_on(crate::device::current().offers_stick_lights(), false)
}

#[cfg(feature = "brick")]
pub fn available() -> impl Iterator<Item = (usize, &'static Feature)> {
    available_with(crate::device::current(), crate::brick_profile::standalone(), crate::brick_profile::picture_rows_out())
}

/// [`available`] for device `d` (`device::hides_on`).
#[cfg(feature = "brick")]
pub fn available_with(d: &crate::device::Device, standalone: bool, pictures_out: bool) -> impl Iterator<Item = (usize, &'static Feature)> + '_ {
    FEATURES.iter().enumerate().filter(move |(_, f)| f.todo.is_none() && !card_hidden(f.id, |key| crate::device::hides_on(d, key, standalone, pictures_out)))
}

pub fn available_on(sticks: bool, nextui_owned: bool) -> impl Iterator<Item = (usize, &'static Feature)> {
    available_in(sticks, nextui_owned, crate::device::android_profile())
}

/// [`available_on`] with Android's profile given.
pub fn available_in(sticks: bool, nextui_owned: bool, android: bool) -> impl Iterator<Item = (usize, &'static Feature)> {
    // The fast-forward and rewind buttons are Linux's (`in_this_build_for`) and have no Settings row to go by.
    let linux_only = move |id: &str| android && id == "fast_forward_110";
    FEATURES.iter().enumerate().filter(move |(_, f)| f.todo.is_none() && !linux_only(f.id) && !card_hidden(f.id, |key| crate::device::hides_in(key, sticks, nextui_owned, android)))
}

pub fn by_id(id: &str) -> Option<usize> {
    available().find(|(_, f)| f.id == id).map(|(i, _)| i)
}

/// One of the Tour’s six basic cards, explained without a switch. The reading choice follows these.
#[derive(Clone, Copy, Debug)]
pub struct Basic {
    /// Stable name, used by the snapshots (`--snapshot tour:<id>`).
    pub id: &'static str,
    pub title: &'static str,
    /// What to know, in one or two sentences.
    pub text: &'static str,
    /// Where to press or look.
    pub place: &'static str,
    /// Its section in the user guide, `page.md#anchor` (checked by `doc_checks`).
    pub guide: &'static str,
}

/// The Tour's six basic cards, in order, before the reading choice.
pub static BASICS: &[Basic] = &[
    Basic {
        id: "play",
        title: "Play, and HOME is the menu",
        text: "Pick a game and press A. Tap HOME any time to pause: Continue, Save, Load, or Quit.",
        place: "Tap HOME in a game",
        guide: "pause-menu-saves.md#save-slots-where-i-quit-and-before-load",
    },
    Basic {
        id: "continue",
        title: "Continue where you stopped",
        text: "Home opens on your last game. Press A to jump right back in; quitting saves your exact spot.",
        place: "Home › Continue",
        guide: "playing.md#home",
    },
    Basic {
        id: "saving",
        title: "Saving",
        text: "Save and Load live in the pause menu. Earlier rewinds to an automatic backup if things go south.",
        place: "Pause menu › Save, Load, Earlier",
        guide: "pause-menu-saves.md#earlier",
    },
    Basic {
        id: "quick",
        title: "Quick settings",
        text: "Brightness, volume, Wi-Fi, Bluetooth, fan and power in one overlay, on Home or in-game.",
        place: "HOME on the shelf, START in the pause menu",
        guide: "quick-settings.md#quick-settings",
    },
    Basic {
        id: "add_games",
        title: "Add games",
        text: "Drop games in each system's folder on the SD card. Add games lists folders, BIOS files, and Wi-Fi sharing.",
        place: "START › Settings › Games › Add games",
        guide: "getting-started.md#5-add-games",
    },
    Basic {
        id: "settings",
        title: "Settings",
        text: "Every feature here, and everything else in pocket-ui, can be tweaked in START › Settings.",
        place: "START on the shelf",
        guide: "settings.md#settings",
    },
];

/// What the basics say instead on Android's handheld view, by id: `(id, text, place)`. Its quick settings are brightness and volume
/// on the shelf (`quick::android_rows`; the player's pause menu has none), its games are in `ROMs` folders read through Android,
/// with no file sharing (`android_handheld`). The Tour on the Odin 2 Mini promised Wi-Fi, Bluetooth, fan and power (13.11.).
pub const ANDROID_BASICS: &[(&str, &str, &str)] = &[
    ("quick", "Brightness and volume in one quick overlay.", "HOME on the shelf"),
    ("add_games", "Drop games in a ROMs folder, one per system, on device storage or memory card. Add games lists folders and BIOS.", "START › Settings › Games › Add games"),
];

/// The basics that promise Wi-Fi, as they read on a handheld without it (`device::no_wifi_chip`): no Wi-Fi tile in the
/// quick settings, no file sharing in Add games. The Add games line also on a card with Wi-Fi and no SMB server
/// (`wifi::has_file_sharing`).
pub const NO_WIFI_BASICS: &[(&str, &str)] = &[
    ("quick", "Brightness, volume, performance and power in one overlay, on Home or in-game."),
    ("add_games", "Drop games in each system's folder on the SD card. Add games lists the folders and BIOS files."),
];

/// A basic card as it reads on this device: Android's handheld view has its own words for some (`ANDROID_BASICS`), and
/// so has a handheld without Wi-Fi (`NO_WIFI_BASICS`).
pub fn basic_in(b: &Basic, android: bool) -> Basic {
    match ANDROID_BASICS.iter().find(|(id, _, _)| *id == b.id).filter(|_| android) {
        Some((_, text, place)) => Basic { text: *text, place: *place, ..*b },
        None => match NO_WIFI_BASICS.iter().find(|(id, _)| *id == b.id).filter(|(id, _)| !android && if *id == "add_games" { !crate::wifi::has_file_sharing() } else { crate::device::no_own_wifi() }) {
            Some((_, text)) => Basic { text: *text, ..*b },
            None => *b,
        },
    }
}

/// What a feature card's line says instead on Android's handheld view, by id: Zoom is pocket-core's pause menu, which the Android
/// player does not have (`device::ANDROID_HIDES` "zoom_pause").
pub const ANDROID_LINES: &[(&str, &str)] = &[
    ("easy_to_read", "Bigger text and gentle fades. Sets Text size and Motion together."),
    ("last_game", "Launches straight back into your last game, right where you left off."),
];

/// A feature card's line as it reads on this device (`ANDROID_LINES`).
pub fn line_in(f: &Feature, android: bool) -> &'static str {
    if f.id == "perf_fan" && crate::device::no_fan() {
        return "Processor speed, in games and in menus.";
    }
    ANDROID_LINES.iter().find(|(id, _)| *id == f.id).filter(|_| android).map_or(f.line, |(_, line)| *line)
}

/// The six basics followed by Big text. Tour indices after BASICS refer to FEATURES.
pub fn tour_list() -> Vec<usize> {
    (0..BASICS.len()).chain(std::iter::once(BASICS.len() + by_id("easy_to_read").expect("reading card"))).collect()
}

/// The Tour's heading: six basic cards followed by the reading choice.
pub const TOUR_TITLE: &str = "The basics in 7 cards";

pub fn basic_by_id(id: &str) -> Option<usize> {
    BASICS.iter().position(|b| b.id == id)
}

/// Sets every switch the profile has an answer for (Choose: none).
pub fn apply(profile: Profile, s: &mut Switches) {
    // The Lens is on in both: by itself on Home as a new Pocket has it, or with the whole Curator row, which a Pocket with
    // smart shelves keeps (`Prefs::curator_stays`): deleting the last one later must not take it away.
    match profile {
        Profile::Simple | Profile::JustPlay => s.curator.lens_row = s.curator.shelves.is_empty(),
        Profile::Enthusiast => s.curator.lens_row = false,
        Profile::Choose | Profile::Child => {}
    }
    for (_, f) in available() {
        if let Some(w) = f.switch {
            match f.pick(profile) {
                Pick::On => (w.set)(s, true),
                Pick::Off => (w.set)(s, false),
                Pick::Keep => {}
            }
        }
        // A setting of several values: Off is its start value; On has no meaning there (`Values`).
        if let (Some(v), Pick::Off) = (f.values, f.pick(profile)) {
            (v.set)(s, 0);
        }
    }
}

/// What a profile switches on, and off, in everyday words (`Feature::plain`; for the line under the profiles).
pub fn profile_summary(p: Profile) -> (Vec<&'static str>, Vec<&'static str>) {
    let titles = |want: Pick| {
        available()
            .filter(|(_, f)| f.switch.is_some() && f.pick(p) == want)
            .map(|(_, f)| f.plain)
            .collect()
    };
    (titles(Pick::On), titles(Pick::Off))
}

/// The switch cards the first start asks on a step of its own (Box art: ScreenScraper; the look: Order), so "Choose for
/// yourself" leaves them out and nothing is asked twice.
pub const FIRST_START_ASKS: &[&str] = &["screenscraper", "shelf_by_series", "text_size"];

/// The cards of the first start's "Choose for yourself": every feature with a switch that the first start doesn't ask
/// elsewhere (`FIRST_START_ASKS`).
pub fn choose_list() -> Vec<usize> {
    available().filter(|(_, f)| f.switch.is_some() && !FIRST_START_ASKS.contains(&f.id)).map(|(i, _)| i).collect()
}

/// Pure platform/hardware visibility check for `in_this_build` and release guards.
pub fn in_this_build_for(
    f: &Feature,
    android: bool,
    android_second_display: bool,
    lower_play: bool,
    two_screens_linux: bool,
    has_bluetooth: bool,
    trimui_leds: bool,
) -> bool {
    match f.id {
        "screenscraper" => crate::screenscraper::shown(),
        // Only where Game Boy Advance starts on armGBA: the Brick and the Smart Pro, Android (the H700 class keeps gpSP).
        // On Android as the start decides for Game Boy Advance with nobody's choice (`play_route::own_core_here`): the APK's
        // default, and its core among the phone's (`Phone::cores`, the APK's own and downloaded ones).
        "armgba" => crate::h700_gba::armgba_default()
            || (android
                && crate::play_route::armgba_default("gba")
                && crate::play_route::phone().is_some_and(|p| p.own_core("gba") == Some(crate::armgba::CORE))),
        // Two screens arrived on dual-screen Android handhelds in 0.10.0; Linux single-screen devices have no lower
        // panel and RG DS Plus already had it before 0.10.0.
        "lower_screen" => android && android_second_display,
        // While playing (Console desk / Manual & notes) is Android dual-screen built-in panel only.
        "while_playing" => android && lower_play,
        // Lower Game box & touch keyboard apply only on handhelds with a built-in lower touch panel.
        "lower_box_and_keys_012" => (android && lower_play) || (!android && two_screens_linux),
        // Web companion already existed on Linux; 0.12 brings it to Android.
        "web_android_012" => android,
        // Android microSD artwork storage & visible pocket-ui/ save backup mirror are Android only.
        "android_media_012" => android,
        // In-game Pause menu › Options › Bluetooth applies only to Linux handhelds with a Bluetooth radio.
        "bluetooth" => !android && has_bluetooth,
        // One line of 1.0 per platform. The lights follow the game on the TrimUI handhelds with lights of their own; TV dock
        // mode is Android's; the other Linux handhelds hear about bringing an older setup over.
        "ambient_leds_100" => !android && trimui_leds,
        "dock_mode_100" => android,
        "migrate_100" => !android && !trimui_leds,
        // 1.1: Saturn had its cheats on Linux already; the fast-forward and rewind buttons are Linux's news (Android's
        // player had its own before).
        "saturn_cheats_110" => android,
        "fast_forward_110" => !android,
        _ => true,
    }
}

/// Whether this build has the card's feature: ScreenScraper only with pocket-ui's developer id, as its Settings row
/// (`screenscraper::shown`). "New in this version" asks this; Settings › Tour shows no such card.
pub fn in_this_build(f: &Feature) -> bool {
    let android = crate::device::android_profile();
    let mock_second = crate::proc::mock() && std::env::var_os(crate::second_screen::ENV).is_some_and(|v| !v.is_empty());
    in_this_build_for(
        f,
        android,
        crate::device::android_second_display() || (android && mock_second),
        crate::second_display::lower_play_available() || (android && mock_second),
        crate::device::current().model.is_some_and(|m| m.two_screens()) || (!android && mock_second),
        !crate::system_ctl::no_bluetooth(),
        crate::device::trimui_leds(),
    )
}

/// A card's note under its line, across the page (the preview below gets smaller for it): what it sends where
/// (ScreenScraper's), by id.
pub const NOTES: &[(&str, &str)] = &[(
    "screenscraper",
    "Only while it is on, it sends each game's checksum, size and file name to screenscraper.fr, as a guest unless you sign in.",
)];

/// The card's note, if it has one (`NOTES`).
pub fn note(f: &Feature) -> Option<&'static str> {
    NOTES.iter().find(|(id, _)| *id == f.id).map(|(_, n)| *n)
}

/// Core release version without pre-release or platform build suffix (`0.11.0-rc.1` -> `0.11.0`,
/// `0.11.0-android.2` -> `0.11.0`), so beta/RC builds show their release's tour once and upgrading
/// from an RC to the final release does not repeat the same tour.
fn release_base(v: &str) -> &str {
    v.split(['-', '+']).next().unwrap_or(v)
}

/// Whether a feature of version `since` is news to a device that last saw `seen` and now runs `current`. A `since`
/// that names a beta (`1.1.0-beta.2`) is compared as it stands, so whoever had that beta hears at the release only what
/// came after it. Any other counts for its release and all that release's betas.
fn is_news(since: &str, seen: &str, current: &str) -> bool {
    let (seen, current) = if since.contains('-') { (seen, current) } else { (release_base(seen), release_base(current)) };
    newer(current, seen) && newer(since, seen) && !newer(since, current)
}

/// "New in this version": the features newer than the version last seen (`BASELINE` when none was noted) and not
/// newer than this one, the newest first, at most `NEW_MAX`. Empty when this version was seen already (also after
/// going back to an older one).
pub fn due(seen: Option<&str>, current: &str) -> Vec<usize> {
    let seen = seen.unwrap_or(BASELINE);
    let mut list: Vec<usize> = available()
        .filter(|(_, f)| is_news(f.since, seen, current) && in_this_build(f))
        .map(|(i, _)| i)
        .collect();
    // Newest first; the registry's order among the same version.
    list.sort_by(|a, b| {
        let (a, b) = (FEATURES[*a].since, FEATURES[*b].since);
        if newer(a, b) {
            std::cmp::Ordering::Less
        } else if newer(b, a) {
            std::cmp::Ordering::Greater
        } else {
            std::cmp::Ordering::Equal
        }
    });
    list.truncate(NEW_MAX);
    list
}

/// Every feature `due` would list, without its limit of `NEW_MAX`: the update tour groups them itself (`update_tour::pages`).
pub fn due_all(seen: Option<&str>, current: &str) -> Vec<usize> {
    let seen = seen.unwrap_or(BASELINE);
    let mut list: Vec<usize> = available().filter(|(_, f)| is_news(f.since, seen, current) && in_this_build(f)).map(|(i, _)| i).collect();
    // Newest first, the registry's order among the same version (a stable sort).
    list.sort_by(|a, b| {
        let (a, b) = (FEATURES[*a].since, FEATURES[*b].since);
        if newer(a, b) {
            std::cmp::Ordering::Less
        } else if newer(b, a) {
            std::cmp::Ordering::Greater
        } else {
            std::cmp::Ordering::Equal
        }
    });
    list
}

/// Whether this version is one the device has not noted yet (so `Settings::seen_version` is written once).
pub fn unseen(seen: Option<&str>, current: &str) -> bool {
    newer(current, seen.unwrap_or(BASELINE))
}

/// Structural release guard: every minor or major release `X.Y.0` (from `0.9.0` onwards) must ship at least one
/// visible update-tour entry on both Linux and Android so an upgrade from the previous version never skips the tour.
pub fn check_release_has_tour(version: &str) -> Result<(), String> {
    let core = release_base(version);
    let parts: Vec<u32> = core.split('.').filter_map(|p| p.parse().ok()).collect();
    if parts.len() < 3 {
        return Ok(());
    }
    let (major, minor, patch) = (parts[0], parts[1], parts[2]);
    if patch != 0 || (major == 0 && minor < 9) {
        return Ok(());
    }
    let prev = if minor > 0 {
        format!("{major}.{}.999", minor - 1)
    } else {
        format!("{}.999.999", major.saturating_sub(1))
    };
    for (platform, android) in [("Linux", false), ("Android", true)] {
        let due: Vec<usize> = available_in(true, false, android)
            .filter(|(_, f)| {
                newer(f.since, &prev)
                    && !newer(f.since, core)
                    // Build/hardware-gated entries that do not appear on every handheld of this platform do not count
                    // toward the guaranteed minimum.
                    && in_this_build_for(f, android, false, false, false, false, false)
                    && f.id != "armgba"
            })
            .map(|(i, _)| i)
            .collect();
        if crate::update_tour::pages(&due).is_empty() {
            return Err(format!(
                "pocket-ui {version} ({platform}): no update-tour entries in features::FEATURES with since == {version:?}. Add {version} entries (docs/dev/tour.md) before cutting this release."
            ));
        }
    }
    Ok(())
}

// ---- the cards ----------------------------------------------------------------------------------------------------

/// Which cards are open, and what B does there.
#[derive(Clone, Debug, PartialEq)]
pub enum Mode {
    /// The first start's "Choose for yourself": B goes back a card, from the first one back to the profiles.
    First,
    /// Settings → Tour: six basics and the reading choice; B goes back to Settings.
    Tour,
    /// After an update: B puts them all away.
    New { version: String },
    /// The first start's Real box pictures page (Your games › Real box pictures, `setup`): the same choice as the card
    /// after an update (`Cards::picker`); START or B goes back to Your games.
    Pictures,
}

/// The three choices of a switch card.
pub const CHOICES: [&str; 3] = ["On", "Off", "Later"];
const LATER: usize = 2;

/// What a press on the cards asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Out {
    Stay,
    /// A switch changed: the App takes `switches` (`take_switches`).
    Changed,
    /// The cards are done (the last card, START, B in the Tour or the new ones).
    Done,
    /// B on the first card of the first start: back to the profiles.
    Back,
}

/// The preview's size: the screen at half its size, so the scaling is one 2 x 2 average per pixel (`half`).
pub const PREVIEW: (i32, i32) = (620, 540);
pub const SCREEN: (u32, u32) = (1240, 1080);

pub struct Cards {
    pub mode: Mode,
    list: Vec<usize>,
    at: usize,
    choice: usize,
    pub switches: Switches,
    /// Ids put off with Later (settings.json `tour_later`).
    pub later: Vec<String>,
    changed: bool,
    /// The previews painted so far: (feature, light).
    previews: HashMap<(usize, bool), Image>,
    /// The Real box pictures card (`picker`): the kinds ticked so far, taken only with its START.
    picks: crate::screenscraper::Show,
    /// Its real examples, decoded and scaled once: (kind, width, height).
    samples: HashMap<(usize, i32, i32), Image>,
}

/// The real examples on the Real box pictures card, one per kind (`screenscraper::PICTURE_NAMES`): shipped with the app,
/// as the card comes before anything may be fetched. Sources and licence: assets/screenscraper-samples/SOURCES.md.
const SAMPLES: [&[u8]; 4] = [
    include_bytes!("../assets/screenscraper-samples/spine.jpg"),
    include_bytes!("../assets/screenscraper-samples/label.jpg"),
    include_bytes!("../assets/screenscraper-samples/back.jpg"),
    include_bytes!("../assets/screenscraper-samples/manual.jpg"),
];
/// The game the examples are of (a free game with a real release, `SAMPLES`); painted as it is.
pub const SAMPLE_GAME: &str = "Tobu Tobu Girl";
/// The Real box pictures page's promise under its rows: ticking sends nothing.
pub const NOTHING_BEFORE_START: &str = "Nothing is sent before START.";
/// Who holds the examples' art and its licence (CC BY 4.0 asks for both where they are shown); painted as it is.
pub const SAMPLE_CREDIT: &str = "Tangram Games 2017\u{a0}· CC\u{a0}BY\u{a0}4.0";

/// Example `i` (`SAMPLES`) as shipped.
pub fn sample(i: usize) -> Option<Image> {
    crate::image::read_jpeg(*SAMPLES.get(i)?)
}

impl Cards {
    pub fn new(mode: Mode, list: Vec<usize>, switches: Switches, later: Vec<String>) -> Cards {
        let mut c = Cards {
            mode,
            list,
            at: 0,
            choice: 0,
            switches,
            later,
            changed: false,
            previews: HashMap::new(),
            picks: crate::screenscraper::Show::default(),
            samples: HashMap::new(),
        };
        c.show(0);
        c
    }

    /// Opens at card `i` of the list.
    pub fn show(&mut self, i: usize) {
        self.at = i.min(self.list.len().saturating_sub(1));
        if self.picker() {
            // The kinds as they are now (the first time: spines, labels and manuals, no box backs), the first row chosen.
            (self.picks, self.choice) = (self.switches.screenscraper_show, 0);
            return;
        }
        // Every card starts on what is set: A on it as it opens changes nothing (after a
        // player clicked through the 0.8 cards and found Home by series).
        self.choice = match (self.feature().and_then(|f| f.values), self.feature().and_then(|f| f.is_on(&self.switches))) {
            (Some(v), _) => (v.get)(&self.switches).min(v.names.len().saturating_sub(1)),
            (None, Some(false)) => 1,
            _ => 0,
        };
    }

    /// `correct` on the switches here: the card refused a change these cards made, after they went on to the next one. That one
    /// opened on the refused change, so it opens again on what is set: A on it changes nothing.
    pub fn correct(&mut self, correct: impl FnOnce(&mut Switches)) {
        correct(&mut self.switches);
        self.show(self.at);
    }

    /// The Real box pictures card after an update (owner 27.11.2026): instead of On, Off and Later, the four kinds of
    /// picture one by one (Real spines, labels, box backs, manuals), each with a real example beside the list. A switches
    /// the chosen kind, START turns ScreenScraper on with the kinds ticked, B ("Not now") leaves it off; nothing is sent
    /// before START.
    pub fn picker(&self) -> bool {
        matches!(self.mode, Mode::New { .. } | Mode::Pictures) && self.feature().is_some_and(|f| f.id == "screenscraper")
    }

    /// The kinds ticked on the Real box pictures card (`picker`).
    pub fn picks(&self) -> crate::screenscraper::Show {
        self.picks
    }

    /// What START does on the Real box pictures card: "Turn on" while it is off and a kind is ticked; with none ticked it
    /// stays off and START only goes on.
    fn picker_start(&self) -> &'static str {
        match (self.switches.screenscraper, self.picks.any(), self.at + 1 >= self.list.len()) {
            (false, true, _) => "Turn on",
            (_, _, true) => "Done",
            _ => "Next",
        }
    }

    /// A press on the Real box pictures card (`picker`).
    fn press_picker(&mut self, b: Button) -> Out {
        let n = crate::screenscraper::PICTURE_NAMES.len();
        match b {
            Button::Up => self.choice = (self.choice + n - 1) % n,
            Button::Down => self.choice = (self.choice + 1) % n,
            Button::East => self.picks.flip(self.choice),
            Button::R1 | Button::Right => {
                if self.at + 1 < self.list.len() {
                    self.show(self.at + 1);
                }
            }
            // Back a card; on the first one nothing happens (the ticks stay).
            Button::L1 | Button::Left => {
                if self.at > 0 {
                    self.show(self.at - 1);
                }
            }
            // On with the kinds ticked; with none ticked nothing would be shown, so it stays as it is.
            Button::Start => {
                let id = self.feature().map(|f| f.id).unwrap_or_default();
                let on = self.switches.screenscraper || self.picks.any();
                let changed = on && (self.switches.screenscraper_show != self.picks || !self.switches.screenscraper);
                if changed {
                    self.switches.screenscraper_show = self.picks;
                    self.switches.screenscraper = true;
                    self.changed = true;
                    self.later.retain(|l| l != id);
                }
                let out = self.next();
                return if changed && out == Out::Stay { Out::Changed } else { out };
            }
            // Not now: off as it was, put off as Later does (after an update), and on to the next card.
            Button::South => {
                if let Some(f) = self.feature().filter(|_| matches!(self.mode, Mode::New { .. })) {
                    if !self.switches.screenscraper && !self.later.iter().any(|l| l == f.id) {
                        self.later.push(f.id.to_string());
                    }
                }
                return self.next();
            }
            _ => {}
        }
        Out::Stay
    }

    /// After an update, a new feature that is off and has a `try_it`: what A says while On is chosen.
    fn offer(&self) -> Option<&'static str> {
        let f = self.feature()?;
        let off = f.is_on(&self.switches) == Some(false);
        matches!(self.mode, Mode::New { .. }).then_some(()).filter(|_| off).and(f.try_it)
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// The index of the card shown, in the list.
    pub fn at(&self) -> usize {
        self.at
    }

    fn feature_index(&self) -> Option<usize> {
        let i = *self.list.get(self.at)?;
        if self.mode == Mode::Tour { i.checked_sub(BASICS.len()) } else { Some(i) }
    }

    /// The feature card shown (the Tour ends with Big text after its basics).
    pub fn feature(&self) -> Option<&'static Feature> {
        FEATURES.get(self.feature_index()?)
    }

    /// The basic card shown (the Tour only).
    pub fn basic(&self) -> Option<Basic> {
        if self.mode != Mode::Tour {
            return None;
        }
        self.list.get(self.at).and_then(|i| BASICS.get(*i)).map(|b| basic_in(b, crate::device::android_profile()))
    }

    pub fn choice(&self) -> usize {
        self.choice
    }

    /// Row `i` chosen (a finger on a row, `setup`'s Real box pictures page), within the rows there are.
    pub fn select(&mut self, i: usize) {
        let rows = if self.picker() { crate::screenscraper::PICTURE_NAMES.len() } else { self.rows().len() };
        self.choice = i.min(rows.saturating_sub(1));
    }

    /// The switches after a change, once.
    pub fn take_switches(&mut self) -> Option<Switches> {
        std::mem::take(&mut self.changed).then(|| self.switches.clone())
    }

    /// What the screen shows, for the App's redraw check.
    pub fn mark(&self) -> (usize, usize, usize) {
        // The Real box pictures card's ticks change the page too (`picker`): one bit per kind above the choice.
        let ticks = (0..crate::screenscraper::PICTURE_NAMES.len()).filter(|i| self.picks.get(*i)).fold(0, |m, i| m | 1 << (i + 8));
        (self.at, self.choice | if self.picker() { ticks } else { 0 }, self.later.len())
    }

    fn next(&mut self) -> Out {
        if self.at + 1 >= self.list.len() {
            return Out::Done;
        }
        self.show(self.at + 1);
        Out::Stay
    }

    /// The choice rows of the card shown: On, Off, Later for a switch; each value and Later for a setting of several
    /// values (`Values`); none for a card that says where a feature is.
    pub fn rows(&self) -> Vec<&'static str> {
        match self.feature() {
            Some(Feature { values: Some(v), .. }) => v.names.iter().copied().chain(std::iter::once(CHOICES[LATER])).collect(),
            Some(Feature { switch: Some(_), .. }) => CHOICES.to_vec(),
            _ => Vec::new(),
        }
    }

    /// The row that puts the card off (Later): the last one.
    fn later_row(&self) -> usize {
        self.rows().len().saturating_sub(1)
    }

    /// The row the card's setting stands at now ("Now" beside it).
    fn now_row(&self) -> Option<usize> {
        let f = self.feature()?;
        match (f.values, f.switch) {
            (Some(v), _) => Some((v.get)(&self.switches)),
            (None, Some(w)) => Some(if (w.get)(&self.switches) { 0 } else { 1 }),
            _ => None,
        }
    }

    /// Takes the choice on the card shown: switches it, or puts it off.
    fn take(&mut self) -> bool {
        if let Some(f) = self.feature().filter(|f| f.values.is_some()) {
            let v = f.values.expect("filtered");
            if self.choice >= self.later_row() {
                if !self.later.iter().any(|l| l == f.id) {
                    self.later.push(f.id.to_string());
                }
                return false;
            }
            self.later.retain(|l| l != f.id);
            if (v.get)(&self.switches) == self.choice {
                return false;
            }
            (v.set)(&mut self.switches, self.choice);
            self.changed = true;
            return true;
        }
        let Some(f) = self.feature() else { return false };
        let Some(w) = f.switch else { return false };
        if self.choice == LATER {
            if !self.later.iter().any(|l| l == f.id) {
                self.later.push(f.id.to_string());
            }
            return false;
        }
        self.later.retain(|l| l != f.id);
        let on = self.choice == 0;
        if (w.get)(&self.switches) == on {
            return false;
        }
        (w.set)(&mut self.switches, on);
        self.changed = true;
        true
    }

    pub fn press(&mut self, b: Button) -> Out {
        if self.picker() {
            return self.press_picker(b);
        }
        let n = self.rows().len();
        match b {
            Button::Up if n > 0 => self.choice = (self.choice + n - 1) % n,
            Button::Down if n > 0 => self.choice = (self.choice + 1) % n,
            Button::East => {
                let changed = self.take();
                let out = self.next();
                return if changed && out == Out::Stay { Out::Changed } else { out };
            }
            // Through the cards without choosing.
            Button::R1 | Button::Right => {
                if self.at + 1 < self.list.len() {
                    self.show(self.at + 1);
                }
            }
            Button::L1 | Button::Left => self.show(self.at.saturating_sub(1)),
            Button::South => match self.mode {
                Mode::First if self.at == 0 => return Out::Back,
                Mode::First => self.show(self.at - 1),
                _ => return Out::Done,
            },
            Button::Start => return Out::Done,
            _ => {}
        }
        Out::Stay
    }

    /// The preview of the card shown, painted the first time it is needed (in the appearance in use) and kept.
    fn preview(&mut self, text: &mut Text) -> Option<&Image> {
        let i = self.feature_index()?;
        let light = pal().is_light();
        // A picture of the screen at the design's sizes, scaled down onto the card: Text size doesn't change it.
        Some(self.previews.entry((i, light)).or_insert_with(|| crate::type_scale::unscaled(|| render_preview(&FEATURES[i], text, light))))
    }

    /// A basic card: the title, what to know, and where to press, on the page's own paper. No picture and no switch.
    fn paint_basic(&self, c: &mut Canvas, text: &mut Text, b: &Basic) -> Hits {
        let mut hits = Hits::default();
        text.draw(c, Face::Body, 28, MARGIN, 72, pal().dust, TOUR_TITLE);
        text.draw_right(c, Face::Body, 28, c.w - MARGIN, 72, pal().dust, &format!("{} of {}", self.at + 1, self.list.len()));
        let title = text.fit(Face::Title, 67, b.title, c.w - 2 * MARGIN);
        let lines: Vec<String> = text.wrap_prose(Face::Body, 32, b.text, c.w - 2 * MARGIN).into_iter().take(4).collect();
        let line_h = crate::type_scale::line(32, 14);
        let strip_h = crate::type_scale::row(72, 28);
        // The block (title, words, the strip) stands a little above the middle of the page, as an empty page's does.
        let block = 80 + 36 + lines.len() as i32 * line_h + 36 + strip_h;
        let mut y = ((c.h - block) * 2 / 5).max(150) + 80;
        text.draw(c, Face::Title, 67, MARGIN, y, pal().chalk, &title);
        y += 36 + line_h;
        for line in &lines {
            text.draw(c, Face::Body, 32, MARGIN, y, pal().chalk, line);
            y += line_h;
        }
        // Where, on a paper strip: the one thing to do with a finger or a thumb.
        y += 8;
        crate::retro::pill(c, MARGIN, y, c.w - 2 * MARGIN, strip_h, 16, pal().keycap);
        let place = text.fit(Face::Body, 28, b.place, c.w - 2 * MARGIN - 56);
        text.draw(c, Face::Body, 28, MARGIN + 28, y + strip_h / 2 + crate::type_scale::base(10, 28), pal().chalk, &place);
        let last = self.at + 1 >= self.list.len();
        hits.buttons = crate::setup::hints(c, text, &[("A", if last { "Done" } else { "Next" }), ("B", "Close")]);
        hits
    }

    /// The Real box pictures card below its title, line and what it sends (`picker`): the four kinds as rows with On or Off
    /// on the left, the chosen kind's real example on the right, the way to the setting under the rows. Rows and type get
    /// smaller before anything is cut; on a short screen with Large text the way goes first.
    fn paint_picker(&mut self, c: &mut Canvas, text: &mut Text, top: i32, mut hits: Hits) -> Hits {
        let names = crate::screenscraper::PICTURE_NAMES;
        let n = names.len() as i32;
        let f = self.feature().expect("the picker is a card");
        let limit = crate::kit::hint_bar_top(c.h) - 8;
        // The list takes what its longest name needs (German, Large text), from 46 up to 60 % of the width.
        let room = c.w - 2 * MARGIN - 44;
        // Each row ends in a tick box (ticked: fetched and shown), the same width in every language, so a long word for
        // Off (Desactivado) never squeezes the name.
        let box_w = |px: u32| (px as i32 * 3 / 4).max(16);
        // A narrow screen (640x480 is painted at its own size) gets tighter paddings and up to two thirds for the list.
        let narrow = c.w < 800;
        let (pad_l, pad_r, gap) = if narrow { (14, 12, 10) } else { (28, 24, 20) };
        let name_w = |text: &mut Text, px: u32| names.iter().map(|nm| text.width(Face::Title, px, nm)).max().unwrap_or(0);
        let need = |text: &mut Text, px: u32| name_w(text, px) + pad_l + pad_r + box_w(px) + gap;
        let lw = need(text, 37).clamp(room * 46 / 100, room * if narrow { 66 } else { 60 } / 100);
        let x = MARGIN;
        let lead = "Changed any time in";
        // Under the rows, always: the ticks send nothing, START does.
        let promise = text.wrap_prose(Face::Body, 24, NOTHING_BEFORE_START, lw);
        let promise_h = promise.len() as i32 * crate::type_scale::line(24, 10) + 10;
        let step = |px: u32| crate::type_scale::line(px, 12);
        // Rows of 88 or 72 with the way under them; when that is too tall the way goes first (the rows are the setting's
        // own), and only then do the rows get lower.
        let tiers = [(88, 14, 37, 24), (72, 10, 37, 24), (72, 10, 37, 21), (60, 8, 32, 21), (52, 6, 28, 21)];
        let high = |row: i32, gap: i32, way_lines: usize, way_px: u32| n * (row + gap) + 14 + promise_h + way_lines as i32 * step(way_px);
        let with_way = tiers[..3].iter().find_map(|&(row, gap, label_px, way_px)| {
            let way: Vec<String> = [text.wrap_prose(Face::Body, way_px, lead, lw), text.wrap_prose(Face::Body, way_px, f.place_here(), lw)].concat();
            (top + high(row, gap, way.len(), way_px) <= limit).then_some((row, gap, label_px, way_px, way))
        });
        let (row, gap, label_px, way_px, way) = with_way.unwrap_or_else(|| {
            match tiers.iter().find(|&&(row, gap, _, way_px)| top + high(row, gap, 0, way_px) <= limit) {
                Some(&(row, gap, label_px, way_px)) => (row, gap, label_px, way_px, Vec::new()),
                // Still too tall (Large text on 768 lines under a long note): the rows share what is left above the
                // promise, so it stays whole above the hint bar.
                None => {
                    let row = ((limit - top - 14 - promise_h) / n - 4).max(30);
                    (row, 4, (row as u32 * 9 / 20).clamp(16, 28), 21, Vec::new())
                }
            }
        });
        // Every name whole: its type gets smaller before a name is cut.
        // Tall rows (88) take a size bigger where the names fit (thin at 640x480 in Retro).
        let top_px = if row >= 88 { 44 } else { label_px };
        let label_px = [top_px, label_px, 32, 28, 24, 21, 18].into_iter().filter(|px| *px <= top_px).find(|px| need(text, *px) <= lw).unwrap_or(18);
        let mut y = top;
        for (k, name) in names.iter().enumerate() {
            let selected = k == self.choice;
            c.rect(x, y, lw, row, if selected { pal().label } else { pal().spine });
            if selected {
                crate::game_card::lift_shadow(c, x, y + row, lw, pal().t);
                crate::nav_probe::focus(c, (x, y, lw, row));
            }
            let (fg, dim) = if selected { (pal().ink, pal().label_dust) } else { (pal().chalk, pal().dust) };
            let bw = box_w(label_px);
            let label = text.fit(Face::Title, label_px, name, lw - pad_l - pad_r - bw - gap);
            text.draw(c, Face::Title, label_px, x + pad_l, y + row / 2 + crate::type_scale::base(13, label_px), fg, &label);
            tick_box(c, x + lw - pad_r - bw, y + (row - bw) / 2, bw, self.picks.get(k), if self.picks.get(k) { fg } else { dim });
            hits.choices.push((Area::new(x, y, lw, row), k));
            y += row + gap;
        }
        y += 14 + 24;
        for line in &promise {
            text.draw(c, Face::Body, 24, x, y, pal().chalk, line);
            y += crate::type_scale::line(24, 10);
        }
        y += 10 - 24 + way_px as i32;
        for line in &way {
            text.draw(c, Face::Body, way_px, x, y, pal().dust, line);
            y += step(way_px);
        }

        // The chosen kind's real example, whole, on the keycap paper; its game, the art's holder and licence under it.
        // Both whole, wrapped if the column is narrow (Large text): the credit is what the art's licence asks for.
        let caption = format!("Example: {SAMPLE_GAME}");
        let px = x + lw + 44;
        let bw = c.w - MARGIN - px;
        let cap_lines = text.wrap_prose(Face::Body, 21, &caption, bw);
        let credit_lines = text.literal(|t| t.wrap_prose(Face::Body, 21, SAMPLE_CREDIT, bw));
        let cap_step = crate::type_scale::line(21, 8);
        let cap_h = (cap_lines.len() + credit_lines.len()) as i32 * cap_step;
        let bh = (limit - top - cap_h - 8 - 12).max(64);
        crate::retro::pill(c, px, top, bw, bh, 16, pal().keycap);
        let (iw, ih) = (bw - 32, bh - 32);
        let key = (self.choice, iw, ih);
        if !self.samples.contains_key(&key) {
            if let Some(img) = sample(self.choice) {
                // Whole and in proportion: the long side fills the box.
                let (w, h) = (img.w as i32, img.h as i32);
                let (sw, sh) = if w * ih > h * iw { (iw, (h * iw / w.max(1)).max(1)) } else { ((w * ih / h.max(1)).max(1), ih) };
                self.samples.insert(key, img.resized(sw, sh));
            }
        }
        if let Some(img) = self.samples.get(&key) {
            let (w, h) = (img.w as i32, img.h as i32);
            c.blit_scaled(img, px + (bw - w) / 2, top + (bh - h) / 2, w, h);
        }
        let mut base = top + bh + 8 + 21;
        for line in &cap_lines {
            text.draw(c, Face::Body, 21, px, base, pal().dust, line);
            base += cap_step;
        }
        text.literal(|t| {
            for line in &credit_lines {
                t.draw(c, Face::Body, 21, px, base, pal().dust, line);
                base += cap_step;
            }
        });

        let h: Vec<(&str, &str)> = vec![("Up/Down", "Choose"), ("A", "Switch"), ("START", self.picker_start()), ("B", "Not now")];
        hits.buttons = crate::setup::hints(c, text, &h);
        hits.sel = self.choice;
        hits
    }

    /// The card page. Returns the choice rows and the hint pills for touch.
    pub fn paint(&mut self, c: &mut Canvas, text: &mut Text) -> Hits {
        c.clear(pal().void);
        let mut hits = Hits::default();
        if let Some(b) = self.basic() {
            return self.paint_basic(c, text, &b);
        }
        let Some(f) = self.feature() else { return hits };
        let heading = match &self.mode {
            Mode::First => "Choose for yourself".to_string(),
            Mode::Pictures => "Your games".to_string(),
            Mode::Tour => TOUR_TITLE.to_string(),
            Mode::New { version } => format!("New in pocket-ui {version}"),
        };
        text.draw(c, Face::Body, 28, MARGIN, 72, pal().dust, &heading);
        if self.list.len() > 1 {
            text.draw_right(
                c,
                Face::Body,
                28,
                c.w - MARGIN,
                72,
                pal().dust,
                &format!("{} of {}", self.at + 1, self.list.len()),
            );
        }
        let title = text.fit(Face::Title, 67, f.title, c.w - 2 * MARGIN);
        text.draw(c, Face::Title, 67, MARGIN, 160, pal().chalk, &title);
        let lines: Vec<String> = text.wrap_prose(Face::Body, 28, line_in(f, crate::device::android_profile()), c.w - 2 * MARGIN).into_iter().take(2).collect();
        // The Real box pictures page: a line with stacked marks (Vietnamese ẫ) goes down by their extra height, clear of
        // the title (`Text::tall_extra`, 0 for Latin letters).
        // On every card the line goes down, and its two lines apart, by what their letters need where they would meet the
        // title's or each other's (Vietnamese marks on the square's page at Large text; `Text::lower_under`,
        // `Text::line_step`, 0 and 38 elsewhere).
        let shown_title = text.translated(&title).to_string();
        let lower = lines.first().map_or(0, |l| text.lower_under((Face::Title, 67, &shown_title), (Face::Body, 28, l), 48));
        let rise = if self.picker() { text.tall_extra(Face::Body, 28, &lines) } else { 0 }.max(lower);
        let step = text.line_step(Face::Body, 28, &lines, 38);
        for (k, line) in lines.iter().enumerate() {
            text.draw(c, Face::Body, 28, MARGIN, 208 + rise + k as i32 * step, pal().dust, line);
        }
        let rise = rise + (step - 38) * (lines.len() as i32 - 1).max(0);
        // What the feature sends where (`NOTES`), whole, under its line across the page; the preview gives up the height
        // it takes beyond the line's two lines.
        let note_step = crate::type_scale::line(24, 10);
        let notes: Vec<String> = note(f).map(|n| text.wrap_prose(Face::Body, 24, n, c.w - 2 * MARGIN)).unwrap_or_default();
        let mut ny = 208 + rise + lines.len() as i32 * 38 + 4;
        for line in &notes {
            text.draw(c, Face::Body, 24, MARGIN, ny, pal().chalk, line);
            ny += note_step;
        }
        let taken = if notes.is_empty() { rise } else { (ny - note_step + 4 - (208 + 38)).max(0) };

        // On a short screen (768 lines) the preview is smaller and the choices lower-key, so that the card ends above the
        // hint bar; the column beside the preview gets the width the preview gave up.
        let short = crate::kit::short_screen(c.h);
        if self.picker() {
            let top = if short { 280 } else { 300 } + taken - 8;
            return self.paint_picker(c, text, top, hits);
        }
        let ph = if short { 360 } else { PREVIEW.1 } - taken;
        let (pw, ph) = (ph * PREVIEW.0 / PREVIEW.1, ph);
        let (px, py) = (MARGIN + 8, if short { 280 } else { 300 } + taken);
        crate::retro::pill(c, px - 8, py - 8, pw + 16, ph + 16, 16, pal().keycap);
        if let Some(img) = self.preview(text) {
            c.blit_scaled(img, px, py, pw, ph);
        }

        let x = px + pw + 8 + 44;
        let w = c.w - MARGIN - x;
        let f = self.feature().expect("shown above");
        let put_off = self.later.iter().any(|l| l == f.id);
        let choice_rows = self.rows();
        let later_row = self.later_row();
        let lead = match (!choice_rows.is_empty(), self.choice == later_row) {
            (false, _) => "Nothing to switch. Find it here:",
            (true, true) => "Unchanged for now. Tweak any time in",
            (true, false) => "Changed any time in",
        };
        // The way to the setting can be long (German, two settings, Large text) and must stay readable whole, above the hint
        // bar: when it doesn't fit, its type goes 28, 24, 21 px, and last the rows are lower, before anything is cut.
        let (mut lead_lines, rows) = (text.wrap_prose(Face::Body, 24, lead, w), choice_rows.len() as i32);
        let tiers = if short { [(72, 10, 20, 28), (72, 10, 20, 24), (72, 10, 20, 21), (60, 8, 22, 21)] } else { [(88, 14, 30, 28), (88, 14, 30, 24), (88, 14, 30, 21), (60, 8, 22, 21)] };
        let top = py - 8;
        let limit = crate::kit::hint_bar_top(c.h) - 8;
        let mut chosen = None;
        let mut fits = false;
        for (row, gap, extra, font) in tiers {
            let lines = text.wrap_prose(Face::Body, font, f.place_here(), w);
            let high = rows * (row + gap) + if rows > 0 { extra } else { 30 } + lead_lines.len() as i32 * crate::type_scale::line(24, 10) + 16
                + lines.len() as i32 * crate::type_scale::line(font, 12);
            chosen = Some((row, gap, extra, font, lines));
            fits = top + high <= limit;
            if fits {
                break;
            }
        }
        // Still too long (a note above took height, Large text on 768 lines): the way itself stays whole, its lead goes.
        if !fits {
            lead_lines.clear();
        }
        let (row, gap, extra, font, place_lines) = chosen.expect("tiers is not empty");
        let mut y = top;
        if let Some(now) = self.now_row() {
            for (k, label) in choice_rows.iter().enumerate() {
                let selected = k == self.choice;
                c.rect(x, y, w, row, if selected { pal().label } else { pal().spine });
                if selected {
                    crate::game_card::lift_shadow(c, x, y + row, w, pal().t);
                    crate::nav_probe::focus(c, (x, y, w, row));
                }
                let (fg, dim) = if selected { (pal().ink, pal().label_dust) } else { (pal().chalk, pal().dust) };
                text.draw(c, Face::Title, 37, x + 28, y + row / 2 + crate::type_scale::base(13, 37), fg, label);
                // What it is now, at the right end, as the status picker marks its rows.
                let note = match k {
                    _ if k == now => "Now",
                    _ if k == later_row && put_off => "Put off",
                    _ => "",
                };
                if !note.is_empty() {
                    text.draw_right(c, Face::Body, 24, x + w - 24, y + row / 2 + 9, dim, note);
                }
                hits.choices.push((Area::new(x, y, w, row), k));
                y += row + gap;
            }
            y += extra;
        } else {
            y += 30;
        }
        for line in &lead_lines {
            text.draw(c, Face::Body, 24, x, y, pal().dust, line);
            y += crate::type_scale::line(24, 10);
        }
        y += 16;
        for line in &place_lines {
            text.draw(c, Face::Body, font, x, y, pal().chalk, line);
            y += crate::type_scale::line(font, 12);
        }

        let last = self.at + 1 >= self.list.len();
        let a = match self.offer() {
            Some(t) if self.choice == 0 => t,
            _ if last => "Done",
            _ => "Next",
        };
        let mut h: Vec<(&str, &str)> = Vec::new();
        if !choice_rows.is_empty() {
            h.push(("Up/Down", "Choose"));
        }
        h.push(("A", a));
        h.push(("B", if self.mode == Mode::First { "Back" } else { "Close" }));
        // In the Tour and the new cards B closes already; START does the same there, without a hint of its own.
        if self.mode == Mode::First {
            h.push(("START", "Skip the rest"));
        }
        hits.buttons = crate::setup::hints(c, text, &h);
        hits.sel = self.choice;
        hits
    }
}

/// A tick box of `s` pixels at (x, y): its frame, and a tick in it when `on` (the Real box pictures rows).
fn tick_box(c: &mut Canvas, x: i32, y: i32, s: i32, on: bool, color: u32) {
    let t = (s / 9).max(2);
    c.rect(x, y, s, t, color);
    c.rect(x, y + s - t, s, t, color);
    c.rect(x, y, t, s, color);
    c.rect(x + s - t, y, t, s, color);
    if on {
        // The tick: a short stroke down to the right, then a long one up to the right, in squares of the frame's width.
        let (x0, y0) = (x + s * 2 / 9, y + s / 2);
        let (xm, ym) = (x + s * 4 / 9, y + s * 7 / 10);
        let (x1, y1) = (x + s * 7 / 9, y + s * 3 / 10);
        let stroke = |c: &mut Canvas, (ax, ay): (i32, i32), (bx, by): (i32, i32)| {
            let n = (bx - ax).abs().max((by - ay).abs()).max(1);
            for i in 0..=n {
                c.rect(ax + (bx - ax) * i / n - t / 2, ay + (by - ay) * i / n - t / 2, t + 1, t + 1, color);
            }
        };
        stroke(c, (x0, y0), (xm, ym));
        stroke(c, (xm, ym), (x1, y1));
    }
}

/// What a page of cards or the profiles offers to touch: rows (with their index) and hint pills.
#[derive(Default, Debug)]
pub struct Hits {
    pub choices: Vec<(Area, usize)>,
    pub sel: usize,
    pub buttons: Vec<(Area, Button)>,
}

/// A feature's preview: its painter at the screen's size, in the appearance asked for, scaled to `PREVIEW`.
pub fn render_preview(f: &Feature, text: &mut Text, light: bool) -> Image {
    let (w, h) = SCREEN;
    let mut px = vec![0u32; (w * h) as usize];
    crate::palette::scoped(if light { 255 } else { 0 }, || {
        let mut c = Canvas::new(&mut px, w, h);
        (f.preview)(&mut c, text);
    });
    half(&px, w as usize, h as usize)
}

/// `px` (`w` x `h`) at half the size, each pixel the average of four: red and blue are added in one word, green in
/// another, so a preview scales in about a millisecond instead of the three of `Image::resized`.
/// A feature's preview at the design's whole size (1240 x 1080), for a caller that scales it itself (the update tour).
pub fn render_preview_full(f: &Feature, text: &mut Text, light: bool) -> Image {
    let (w, h) = SCREEN;
    let mut px = vec![0u32; (w * h) as usize];
    crate::palette::scoped(if light { 255 } else { 0 }, || {
        let mut c = Canvas::new(&mut px, w, h);
        (f.preview)(&mut c, text);
    });
    Image { w, h, px }
}

fn half(px: &[u32], w: usize, h: usize) -> Image {
    let (hw, hh) = (w / 2, h / 2);
    let mut out = Vec::with_capacity(hw * hh);
    for y in 0..hh {
        let (r0, r1) = (&px[2 * y * w..2 * y * w + w], &px[(2 * y + 1) * w..(2 * y + 1) * w + w]);
        for x in 0..hw {
            let q = [r0[2 * x], r0[2 * x + 1], r1[2 * x], r1[2 * x + 1]];
            let rb = (q.iter().map(|p| p & 0xff00ff).sum::<u32>() >> 2) & 0xff00ff;
            let g = (q.iter().map(|p| p & 0x00ff00).sum::<u32>() >> 2) & 0x00ff00;
            out.push(rb | g);
        }
    }
    Image {
        w: hw as u32,
        h: hh as u32,
        px: out,
    }
}

// ---- the profiles (the first start) -------------------------------------------------------------------------------

/// Width of the preview beside the profiles on a large screen.
const PROFILE_PREVIEW_W: i32 = 320;

/// Where [`paint_profiles`] puts things: the baselines of the heading and its line, the rows, and in a row its name and line.
struct PlayLayout {
    head: i32,
    sub: i32,
    first: i32,
    pitch: i32,
    row_h: i32,
    name_y: i32,
    line_y: i32,
    /// The one size of every row's line.
    line_px: u32,
    /// The size of what the selected way sets, under the rows, and how far its first baseline is under the last row's pitch.
    words_px: u32,
    gap: i32,
}

/// What the selected way brings or sets back, a sentence each, with its colour; at most `most` things turned on, then "and more".
fn play_words(p: Profile, later: bool, most: usize) -> Vec<(String, u32)> {
    match p {
        Profile::Child => vec![
            ("Next: set a PIN, pick games, choose Blue or Pink, plus optional limits.".to_string(), pal().chalk),
            ("Your own settings and saves stay untouched until you exit Kids Mode.".to_string(), pal().dust),
        ],
        Profile::Choose => vec![
            (
                format!("{} cards, each with a small picture of what it does.", choose_list().len()),
                pal().chalk,
            ),
            ("Press START to skip the rest; what you haven't picked stays as it is.".to_string(), pal().dust),
        ],
        _ => {
            let (mut on, off) = profile_summary(p);
            if on.len() > most {
                on.truncate(most);
                on.push("and more");
            }
            let mut v = vec![(format!("On: {}.", on.join(", ")), pal().chalk)];
            // Not the same as skipping once the first start is over: it sets the switches back (On start and Screen frames
            // among them, which the Off line only counts as "and more").
            let back = later && p == Profile::Simple;
            if !off.is_empty() && !back {
                // Two of them, then "and more": a long list ran off the page on 480 lines.
                let mut shown: Vec<&str> = off.iter().copied().take(2).collect();
                if off.len() > 2 {
                    shown.push("and more");
                }
                v.push((format!("Off: {}.", shown.join(", ")), pal().dust));
            }
            if back {
                v.push(("Resets every extra (including On start and Screen frames) back to pocket-ui's defaults.".to_string(), pal().chalk));
            }
            v
        }
    }
}

/// From one line of [`play_words`] to the next, and what stands between two of its sentences: nothing on a short screen,
/// whose colours tell them apart.
fn play_step(px: u32) -> i32 {
    crate::type_scale::line(px, 10)
}

fn play_between(short: bool) -> i32 {
    if short { 0 } else { 10 }
}

/// The most things [`play_words`] can name as turned on (up to `usize::MAX`: all of them) with every sentence whole in `px`
/// from baseline `y` down to the hint bar, or how many sentences are whole if not even three of them leave room for the rest.
fn play_room(text: &mut Text, p: Profile, later: bool, (px, full): (u32, i32), y: i32, h: i32) -> Result<usize, usize> {
    let short = crate::kit::short_screen(h);
    let last = play_words_end(h, px);
    let mut whole = 0;
    for most in std::iter::once(usize::MAX).chain((3..profile_summary(p).0.len()).rev()) {
        let words = play_words(p, later, most);
        let mut y = y;
        whole = words
            .iter()
            .take_while(|(line, _)| {
                let end = y + (text.wrap_prose(Face::Body, px, line, full).len() as i32 - 1) * play_step(px);
                y = end + play_step(px) + play_between(short);
                end <= last
            })
            .count();
        if whole == words.len() {
            return Ok(most);
        }
    }
    Err(whole)
}

/// The lowest baseline of [`play_words`] over the hint bar.
fn play_words_end(h: i32, px: u32) -> i32 {
    crate::kit::hint_bar_top(h) - 10 - crate::type_scale::px(px) as i32 / 4
}

/// [`play_layout`]'s sentences: all whole, and all whole with a shorter list.
const ALL: usize = usize::MAX;
const LISTED: usize = usize::MAX - 1;

/// The page's places for these rows, `full` the page's width and `width` a row's. The same whichever row is selected.
fn play_layout(text: &mut Text, (full, width): (i32, i32), h: i32, profiles: &[Profile], later: bool) -> PlayLayout {
    let short = crate::kit::short_screen(h);
    let n = profiles.len().max(1) as i32;
    let grow = crate::type_scale::grow;
    // The largest of `sizes` in which every row's line is whole.
    let line_size = |text: &mut Text, sizes: &[u32]| {
        sizes.iter().copied().find(|&px| profiles.iter().all(|p| text.width(Face::Body, px, p.blurb()) <= width - 56)).unwrap_or(*sizes.last().unwrap())
    };
    // How well the sentences under the rows fit from baseline `y` on, for every way: all of them, all with a shorter list of
    // what is turned on, or the first few.
    let sentences = |text: &mut Text, px: u32, y: i32| {
        let one = |text: &mut Text, p: Profile| match play_room(text, p, later, (px, full), y, h) {
            Ok(usize::MAX) => ALL,
            Ok(_) => LISTED,
            Err(n) => n,
        };
        profiles.iter().map(|p| one(text, *p)).min().unwrap_or(0)
    };
    if short {
        let (head, sub, first, pitch, row_h) = if h < 768 { (88, 130, 150, 86, 80) } else { (96, 142, 162, 94, 86) };
        // Larger text grows the name and the line under it: the row grows with them, as the cozy page's rows do
        // (`cozy_level::paint`), so the name stays in its row (Large stood out of the Brick's 86-px rows). Half of each
        // one's growth is enough (the line has its own room under the name); the whole of it took 44 lines from what the
        // selected way turns on and off under the rows.
        let extra = grow(46) / 2 + grow(24) / 2;
        let (pitch, row_h) = (pitch + extra, row_h + extra);
        let line_px = line_size(text, &[24, 22, 20]);
        // The words' first line clears the last row, in hanzi and hangul too, which reach higher than Latin letters.
        let gap = |text: &mut Text, px: u32| {
            let top = profiles.iter().map(|p| { let line = text.translated(p.blurb()).to_string(); text.ink_top(Face::Body, px, &line) }).max().unwrap_or(0);
            22.max(top + 6 - (pitch - row_h))
        };
        let said = |text: &mut Text, px: u32| { let y = first + n * pitch + gap(text, px); sentences(text, px, y) };
        // A shorter list in 24 before the whole of it in letters too small to read.
        let words_px = [24, 22, 20].into_iter().find(|&px| said(text, px) >= LISTED);
        let words_px = words_px.unwrap_or_else(|| [24, 22, 20].into_iter().max_by_key(|&px| (said(text, px), px)).unwrap());
        let gap = gap(text, words_px);
        // Nearly all of what the row grew goes over the name: half was a line short on the Smart Pro's 80-line rows. The
        // line under it is lower by what Large text adds to it: the grown line touched the name (Retro, Spanish, 1024x768).
        return PlayLayout { head, sub, first, pitch, row_h, name_y: (row_h - extra) * 50 / 112 + extra * 7 / 8, line_y: row_h * 90 / 112 + grow(24), line_px, words_px, gap };
    }
    // A row is as tall as the name and the line under it are, in the type they are painted in, with the same room over and
    // under them: fixed rows of 112 left the grown name at the row's top edge (1920x1080 in Barlow's Large).
    let cap = |px: u32| crate::type_scale::px(px) as i32 * 72 / 100;
    let foot = |px: u32| crate::type_scale::px(px) as i32 / 4;
    let layout = |line_px: u32, words_px: u32, close: bool, pad: Option<i32>| {
        let (head, sub, first) = if close { (112, 160, 192) } else { (140, 192, 230) };
        let (room, apart) = if close { (10, 8) } else { (17, 12) };
        let pad = pad.unwrap_or(room);
        let words = cap(46) + foot(46) + 12 + cap(line_px);
        let row_h = pad + words + foot(line_px) + pad;
        PlayLayout { head, sub, first, pitch: row_h + apart, row_h, name_y: pad + cap(46), line_y: pad + words, line_px, words_px, gap: cap(words_px) + if close { 6 } else { 13 } }
    };
    // Large text is a size larger here than Normal's growth alone: Retro paints 24 on the pixel step under 28's, so only the
    // hint bar looked larger than in Normal. Where the page has no room for that, the rows stand closer, then the words
    // under them are smaller, then the rows' lines.
    let sizes: &[(u32, u32)] = if crate::type_scale::is_large_scaled() { &[(28, 28), (28, 24), (24, 24), (24, 22), (24, 20)] } else { &[(24, 24), (24, 22), (24, 20)] };
    let bottom = crate::kit::hint_bar_top(h) - 8;
    let mut best: Option<(usize, PlayLayout)> = None;
    for &(line_px, words_px) in sizes {
        // A shorter list in 24 before the whole of it in letters too small to read.
        if words_px < 24 && best.as_ref().is_some_and(|(said, _)| *said == LISTED) {
            break;
        }
        let line_px = line_size(text, &[line_px, 24, 22, 20]);
        for close in [false, true] {
            let l = layout(line_px, words_px, close, None);
            if l.first + n * l.pitch - (l.pitch - l.row_h) > bottom {
                continue;
            }
            let said = sentences(text, words_px, l.first + n * l.pitch + l.gap);
            if said == ALL {
                return l;
            }
            if best.as_ref().is_none_or(|(most, _)| said > *most) {
                best = Some((said, l));
            }
        }
    }
    best.map(|(_, l)| l).unwrap_or_else(|| {
        // No room for the rows as they should be: what is left over and under their words, evenly.
        let l = layout(24, 20, true, Some(0));
        layout(24, 20, true, Some((((bottom - l.first) / n - l.pitch) / 2).max(0)))
    })
}

/// "How do you like to play?": the three profiles as rows, the selected one paper, and under them what it turns on
/// and off (from the registry, so it can't say anything the switches don't do).
/// `later`: opened from Settings → Help & tools, where choosing a way sets its switches over what is there now.
pub fn paint_profiles(c: &mut Canvas, text: &mut Text, sel: usize, profiles: &[Profile], later: bool, previews: &[Image]) -> Hits {
    c.clear(pal().void);
    let mut hits = Hits { sel, ..Default::default() };
    // A short screen (768 lines) takes the heading and the five rows closer, so the last row clears the hint bar (the pill
    // is as tall as on 1080 lines: its top is at 648); the Smart Pro's 720 lines (pill top 600) closer again.
    let short = crate::kit::short_screen(c.h);
    let full = c.w - 2 * MARGIN;
    // A small live preview beside the rows (the look step's pictures: Easy's case for its row, the shelf for
    // The shelf and Enthusiast): shown on screens at least 1000x1000 and on native short screens (TrimUI Brick
    // 1024x768 and Smart Pro 1280x720). On small panels drawn at 960 lines (640x480), rows fill the full width
    // so descriptions stay uncut.
    let pw = if c.w < 1100 { 256 } else { PROFILE_PREVIEW_W };
    let ph = pw * c.h / c.w.max(1);
    let default_idx = crate::settings::Theme::ALL.iter().position(|t| *t == crate::settings::Theme::default()).unwrap_or(0);
    let easy_idx = crate::settings::Theme::ALL.iter().position(|t| *t == crate::settings::Theme::Big).unwrap_or(2);
    let mut preview = c.w >= 1000 && (c.h >= 1000 || short) && previews.len() > default_idx.max(easy_idx);
    // Beside it the rows may be too narrow for their lines: the words come before the picture. Large text keeps its size;
    // Normal may go down to 20, but not to letters a whole pixel step smaller (Departure Mono's).
    if preview {
        let room = full - (pw + 16) - 24 - 56;
        let sizes: &[u32] = if crate::type_scale::is_large_scaled() { &[24] } else { &[24, 22, 20] };
        let widest = |text: &mut Text, px: u32| profiles.iter().map(|p| text.width(Face::Body, px, p.blurb())).max().unwrap_or(0);
        let normal = widest(text, 24);
        preview = sizes.iter().map(|&px| widest(text, px)).find(|&w| w <= room).is_some_and(|w| w * 4 >= normal * 3);
    }
    let width = if preview { full - (pw + 16) - 24 } else { full };
    let PlayLayout { head, sub, first, pitch, row_h, name_y, line_y, line_px, words_px, gap } = play_layout(text, (full, width), c.h, profiles, later);
    // A little smaller where they would not fit: Retro's wider letters ran both off a 1024-wide screen (the Brick).
    let (title_px, title) = text.fit_sizes(Face::Title, &[67, 60, 54, 48, 42, 36], "How do you like to play?", full);
    text.draw(c, Face::Title, title_px, MARGIN, head, pal().chalk, &title);
    let (px, line) = text.fit_sizes(Face::Body, &[28, 25, 22, 20], "Pick a starting point. You can change every option in Settings.", full);
    // Hanzi are as tall as their line: with less than 8 between the two the line goes lower, at most halfway to the rows.
    let lower = text.lower_under_name((Face::Title, title_px, &title), (Face::Body, px, &line), sub - head - 8).min((first - sub) / 2);
    text.draw(c, Face::Body, px, MARGIN, sub + lower, pal().dust, &line);
    let (px, py) = (c.w - MARGIN - pw - 8, first + 8);
    if preview {
        crate::retro::pill(c, px - 8, py - 8, pw + 16, ph + 16, 12, pal().keycap);
        match profiles[sel.min(profiles.len() - 1)] {
            Profile::JustPlay => c.blit_scaled(&previews[easy_idx], px, py, pw, ph),
            Profile::Simple | Profile::Enthusiast => c.blit_scaled(&previews[default_idx], px, py, pw, ph),
            // Nothing to show for these two: the choice's own name, not an empty frame.
            other => {
                c.rect(px, py, pw, ph, pal().spine);
                // In the preview's frame, as small as the pictures: not a wide page's larger type (`type_scale::wide_page`).
                let _frame = crate::type_scale::drawing();
                // Whole, on two lines where one is too short for it ("Choose for yourself" in every letter but Barlow's).
                let wrap = |text: &mut Text, size: u32| text.wrap_prose(Face::Title, size, other.name(), pw - 24);
                let size = [37, 31, 26].into_iter().find(|&size| wrap(text, size).iter().all(|l| text.width(Face::Title, size, l) <= pw - 24)).unwrap_or(26);
                let (lines, step) = (wrap(text, size), crate::type_scale::line(size, 6));
                let mut y = py + ph / 2 - (lines.len() as i32 - 1) * step / 2;
                for l in lines {
                    text.draw(c, Face::Title, size, px + 12, y, pal().dust, &l);
                    y += step;
                }
            }
        }
    }
    // The rows' names, all in the largest size that stays under a row's top edge: hanzi, kana and hangul reach higher.
    let name_top = |text: &mut Text, px: u32| {
        profiles.iter().map(|p| { let name = text.translated(p.name()).to_string(); text.ink_top(Face::Title, px, &name) }).max().unwrap_or(0)
    };
    let name_px = [46, 42, 38, 34, 30].into_iter().find(|&px| name_top(text, px) <= name_y).unwrap_or(26);
    for (i, p) in profiles.iter().enumerate() {
        let y = first + i as i32 * pitch;
        let selected = i == sel;
        c.rect(MARGIN, y, width, row_h, if selected { pal().label } else { pal().spine });
        if selected {
            crate::game_card::lift_shadow(c, MARGIN, y + row_h, width, pal().t);
            crate::nav_probe::focus(c, (MARGIN, y, width, row_h));
        }
        let (fg, dim) = if selected { (pal().ink, pal().label_dust) } else { (pal().chalk, pal().dust) };
        text.draw(c, Face::Title, name_px, MARGIN + 28, y + name_y, fg, p.name());
        let blurb = text.fit(Face::Body, line_px, p.blurb(), width - 56);
        // Stacked Vietnamese marks (and hangul, hanzi) stand taller: down by the difference, clear of the name; the row
        // has the room below (`Text::cjk_rise`, 0 for Latin text).
        let rise = text.cjk_rise(Face::Body, line_px, &blurb);
        text.draw(c, Face::Body, line_px, MARGIN + 28, y + line_y + rise, dim, &blurb);
        hits.choices.push((Area::new(MARGIN, y, width, row_h), i));
    }
    let mut y = first + profiles.len() as i32 * pitch + gap;
    // Below the preview box, lines use the full page width. A sentence that would run into the hints is left out whole,
    // never broken off with "…": the rows say enough (five of them on 960 lines leave no room).
    let summary_w = if preview && y < py + ph + 16 { width } else { full };
    let last = play_words_end(c.h, words_px);
    let way = profiles[sel.min(profiles.len() - 1)];
    let most = play_room(text, way, later, (words_px, summary_w), y, c.h).unwrap_or(usize::MAX);
    for (line, colour) in play_words(way, later, most) {
        let lines = text.wrap_prose(Face::Body, words_px, &line, summary_w);
        if y + (lines.len() as i32 - 1) * play_step(words_px) > last {
            break;
        }
        for l in lines {
            text.draw(c, Face::Body, words_px, MARGIN, y, colour, &l);
            y += play_step(words_px);
        }
        y += play_between(short);
    }
    hits.buttons = crate::setup::hints(c, text, &[("Up/Down", "Choose"), ("A", "Take this"), ("B", "Back"), ("START", "Skip")]);
    hits
}

/// A spine row of the previews: the spine or, selected, the paper label with its lift and the stripe at the left.
/// Returns (text, secondary text) colours. As Curator's pages draw their rows (`app_curator::row_back`).
pub fn row_back(c: &mut Canvas, (x, y, w, h): (i32, i32, i32, i32), stripe: u32, selected: bool) -> (u32, u32) {
    crate::nav_probe::row(c, (x, y, w, h));
    if selected {
        crate::nav_probe::focus(c, (x, y, w, h));
    }
    c.rect(x, y, w, h, if selected { pal().label } else { pal().spine });
    if selected {
        crate::game_card::lift_shadow(c, x, y + h, w, pal().t);
    }
    c.rect(x, y, STRIPE, h, if selected { stripe } else { mix(stripe, pal().spine, 150) });
    if selected {
        (pal().ink, pal().label_dust)
    } else {
        (pal().chalk, pal().dust)
    }
}

#[cfg(test)]
mod tests {
    /// 0.10.0 to 0.11.0: on every platform the tour is the companion large, Firefly and Desk charge mode as rows, and the
    /// six highlights as lines; every choice starts on what is set and nothing is switched by clicking through.
    #[test]
    fn the_0_11_update_is_the_companion_two_choices_and_six_lines_on_every_platform() {
        use crate::update_tour::Page;
        check_release_has_tour("0.11.0").unwrap();
        let id = |i: usize| FEATURES[i].id;
        let at = |name: &str| FEATURES.iter().position(|f| f.id == name).unwrap();
        let six = ["game_details_011", "art_011", "romm_011", "lower_table_011", "card_achievements_011", "discs_011"];
        for android in [false, true] {
            let due: Vec<usize> = available_in(true, false, android)
                .filter(|(_, f)| newer(f.since, "0.10.0") && !newer(f.since, "0.11.0") && in_this_build(f))
                .map(|(i, _)| i)
                .collect();
            let pages = crate::update_tour::pages(&due);
            assert_eq!(
                pages,
                vec![Page::Big(at("companion")), Page::Pair(vec![at("firefly"), at("desk_charge_mode")]), Page::Also(six.iter().map(|n| at(n)).collect())],
                "android {android}: {:?}",
                due.iter().map(|i| id(*i)).collect::<Vec<_>>()
            );
        }
        for f in FEATURES.iter().filter(|f| f.since == "0.11.0") {
            assert!(f.simple == super::Pick::Keep && f.enthusiast == super::Pick::Keep, "{}: no profile switches it", f.id);
            assert!(f.switch.is_none(), "{}: not a first-start card", f.id);
            assert!(f.line.len() <= 120 && !f.line.contains('\u{2014}') && !f.line.contains('\u{2013}'), "{}: {}", f.id, f.line);
            for text in [f.title, f.line] {
                assert!(crate::i18n::german().translate(text).is_some(), "no German line: {text}");
            }
        }
        assert_eq!(due_all(Some("0.10.0"), "0.11.0"), due_all(Some("0.10.0"), "0.11.0-rc.1"));
        assert_eq!(due_all(Some("0.10.0"), "0.11.0"), due_all(Some("0.10.0"), "0.11.0-beta.1"));
        assert!(super::due_all(Some("0.11.0-rc.1"), "0.11.0").is_empty(), "upgrading from RC to final must not repeat the same tour");
        check_release_has_tour("0.11.0-rc.1").unwrap();
        // Seen 0.11 already: nothing again.
        assert!(super::due_all(Some("0.11.0"), "0.11.0").is_empty());
    }

    #[test]
    fn settings_tour_points_to_tabs_on_profiles_with_and_without_linux_services() {
        let card = super::FEATURES.iter().find(|card| card.id == "settings_at_once").unwrap();
        for android in [true, false] {
            let line = super::line_in(card, android);
            assert!(["START", "L1", "R1"].iter().all(|button| line.contains(button)), "{line}");
            for service in ["Tailscale", "SSH", "Sync"] {
                assert!(!line.contains(service), "{line}");
            }
        }
    }

    use super::*;

    #[test]
    fn the_plain_words_on_a_card_are_ordinary_words() {
        // A new player reads these first (finding 15 of the new-user test): no tool words, and the Lens one says what it does.
        let lens = FEATURES.iter().find(|f| f.id == "lens").unwrap();
        assert_eq!(lens.plain, "pick games by mood and length");
        for f in FEATURES {
            let p = f.plain.to_lowercase();
            assert!(!p.contains("filter") && !p.contains("signal"), "{}: {}", f.id, f.plain);
        }
    }

    /// What the pause menu reads to list Zoom (`app_zoom::zoom_row_on`) is what the Tour card shows as On: turning the card
    /// on puts Zoom on the main page, turning it off takes it away again.
    #[test]
    fn the_reading_card_decides_whether_the_pause_menu_lists_zoom() {
        let card = FEATURES.iter().find(|f| f.id == "easy_to_read").unwrap().switch.unwrap();
        let mut s = Switches::default();
        assert!(!(card.get)(&s) && !reading_on(s.text_size, s.motion), "a new device: no Zoom on the main page");
        (card.set)(&mut s, true);
        assert!(reading_on(s.text_size, s.motion) && (card.get)(&s));
        // Large text alone, or calmer motion alone, is not Big text.
        assert!(!reading_on(TextSize::Large, Motion::Full) && !reading_on(TextSize::Normal, Motion::Reduced));
        (card.set)(&mut s, false);
        assert!(!reading_on(s.text_size, s.motion));
    }

    #[test]
    fn ids_are_unique_and_every_entry_is_complete() {
        let mut ids: Vec<&str> = FEATURES.iter().map(|f| f.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), FEATURES.len(), "ids are unique");
        for f in FEATURES {
            assert!(!f.title.is_empty() && !f.line.is_empty() && !f.place.is_empty(), "{}", f.id);
            assert!(f.guide.contains(".md#"), "{}: a page and an anchor", f.id);
            assert!(f.since.replace("-beta.", ".").split('.').all(|p| p.parse::<u32>().is_ok()), "{}: a version", f.id);
            if f.switch.is_none() {
                assert_eq!(
                    (f.simple, f.enthusiast),
                    (Pick::Keep, Pick::Keep),
                    "{}: a profile can't set what has no switch",
                    f.id
                );
            }
            assert!(!f.line.ends_with(' ') && f.line.ends_with('.'), "{}: one sentence", f.id);
        }
        // Pixel Path over every game has a switch.
        for id in ["pixel_path_live"] {
            assert!(by_id(id).is_some_and(|i| FEATURES[i].switch.is_some()), "{id}");
        }
    }

    #[test]
    fn a_profile_sets_only_switches_and_each_one_reads_back() {
        let start = Switches::default();
        for (_, f) in available() {
            let Some(w) = f.switch else { continue };
            for on in [true, false] {
                let mut s = start.clone();
                (w.set)(&mut s, on);
                assert_eq!((w.get)(&s), on, "{}", f.id);
            }
        }
        let mut simple = start.clone();
        apply(Profile::Simple, &mut simple);
        let mut enthusiast = start.clone();
        apply(Profile::Enthusiast, &mut enthusiast);
        let mut chosen = start.clone();
        apply(Profile::Choose, &mut chosen);
        assert_eq!(chosen, start, "Choose yourself starts from what is there");
        let c = &enthusiast.curator;
        assert!(
            c.lens && !c.lens_row && c.echoes && c.merge_versions && c.not_on_device && c.pixel_path,
            "Curator in full"
        );
        assert_eq!(
            (enthusiast.frames, enthusiast.on_start, enthusiast.motion),
            (Frames::Every, OnStart::Continue, Motion::Full)
        );
        let c = &simple.curator;
        assert!(c.lens_alone() && !c.echoes && !c.merge_versions && !c.not_on_device && !c.pixel_path, "the Lens by itself; Curator's depth is Enthusiast's");
        assert_eq!((simple.over_game, enthusiast.over_game), (crate::over_game::Level::Off, crate::over_game::Level::Off), "no line over the game from a profile");
        assert_eq!(
            (simple.frames, simple.on_start, simple.motion),
            (Frames::Off, OnStart::Home, Motion::Full)
        );
        // Simple is the defaults: it changes nothing that START on the profiles (skip) leaves, and the other way round.
        assert_eq!(simple, start, "Simple = Skip = the defaults");
        // What no profile touches stays as it was.
        for s in [&simple, &enthusiast] {
            assert_eq!((s.sound, s.haptics, s.leds), (start.sound, start.haptics, start.leds));
        }
        // Profiles are idempotent and say exactly what they do.
        let mut again = simple.clone();
        apply(Profile::Simple, &mut again);
        assert_eq!(again, simple);
        let (on, off) = profile_summary(Profile::Enthusiast);
        assert!(!on.contains(&"a line of picture details over every game") && off.is_empty(), "{on:?} {off:?}");
    }

    /// "The shelf" over a Pocket with smart shelves keeps its Curator row, for good: the last shelf deleted later never
    /// swaps the row for the Lens by itself.
    #[test]
    fn the_shelf_profile_keeps_the_curator_row_of_a_pocket_with_smart_shelves() {
        for p in [Profile::Simple, Profile::JustPlay] {
            let mut s = Switches::default();
            s.curator.add_shelf("RPGs", Default::default());
            apply(p, &mut s);
            assert!(s.curator.lens && !s.curator.lens_row, "{p:?}");
            s.curator.shelves.clear();
            assert!(!s.curator.lens_alone(), "{p:?}: the last one deleted");
            // Taken again with no shelf left: the Lens by itself, as on a new Pocket.
            apply(p, &mut s);
            assert!(s.curator.lens_alone(), "{p:?}");
        }
    }

    #[test]
    fn the_first_starts_summary_speaks_plainly() {
        // The names a new user can't know yet: the summary says what a switch does, not what it is called.
        const JARGON: [&str; 10] =
            ["echoes", "lens", "pixel", "curator", "up next", "stickers", "haptics", "run-ahead", "shelves", "tour"];
        for (_, f) in available().filter(|(_, f)| f.switch.is_some()) {
            let p = f.plain;
            assert!(!p.is_empty() && p.len() <= 60, "{}: short", f.id);
            assert!(p.starts_with(|c: char| c.is_lowercase()) && !p.ends_with('.'), "{}: {p:?} is a lower-case phrase", f.id);
            assert_ne!(p, f.title, "{}: not just the title", f.id);
            for j in JARGON {
                assert!(!p.to_lowercase().contains(j), "{}: {p:?} uses the name {j:?}", f.id);
            }
        }
        for p in [Profile::Simple, Profile::Enthusiast] {
            let (on, off) = profile_summary(p);
            for t in on.iter().chain(&off) {
                assert!(FEATURES.iter().all(|f| f.title != *t), "{t:?} is a title");
            }
        }
    }

    #[test]
    fn pixel_path_over_every_game_is_over_the_games_pixel_path_level() {
        use crate::over_game::Level;
        let w = FEATURES[by_id("pixel_path_live").unwrap()].switch.unwrap();
        let mut s = Switches::default();
        (w.set)(&mut s, true);
        assert_eq!(s.over_game, Level::PixelPath);
        assert!(s.curator.pixel_path, "the level comes with the pause menu's Pixel Path (0.4: not offered without it)");
        (w.set)(&mut s, false);
        assert_eq!(s.over_game, Level::Off);
        s.over_game = Level::Sensors;
        assert!(!(w.get)(&s));
        (w.set)(&mut s, false);
        assert_eq!(s.over_game, Level::Sensors, "Off leaves a chosen FPS line alone");
    }

    #[test]
    fn new_cards_are_the_entries_newer_than_the_version_seen_at_most_three_newest_first() {
        // Big text came in 0.2.0, Retro in 0.3.0: an update shows what is newer than the version seen, once, newest first.
        let (easy, retro) = (by_id("easy_to_read").unwrap(), by_id("retro_look").unwrap());
        assert_eq!(due(None, "0.3.0"), vec![retro, easy]);
        assert_eq!(due(Some("0.1.14"), "0.2.0"), vec![easy]);
        assert!(due(None, "0.1.15").is_empty(), "not in a version before its own");
        for seen in ["0.2.0", "0.2.1", "0.2.2"] {
            assert_eq!(due(Some(seen), "0.3.0"), vec![retro], "from {seen}: only Retro");
        }
        assert!(due(Some("0.2.2"), "0.2.2").is_empty() && due(Some("0.3.0"), "0.3.1").is_empty(), "seen once, never again");
        assert!(unseen(None, "0.3.0") && unseen(Some("0.2.0"), "0.3.0"));
        assert!(
            !unseen(Some("0.3.0"), "0.3.0") && !unseen(Some("0.4.0"), "0.3.0"),
            "seen, or an older version again"
        );
        assert!(!unseen(None, BASELINE), "a dev build of the baseline");
    }

    /// After the update to 0.3.0 the Retro card starts on Off, what is set (A clicking through
    /// changes nothing); Up to On and A says "Try Retro" and switches the style at once; B leaves the style as it was.
    #[test]
    fn the_retro_card_after_an_update_starts_on_off_up_tries_retro_and_b_leaves_the_style() {
        let new = || Mode::New { version: "0.3.0".into() };
        let mut c = cards(new(), &["retro_look"]);
        assert_eq!(c.choice(), 1, "Off is chosen, as set");
        assert_eq!(c.press(Button::East), Out::Done);
        assert!(c.take_switches().is_none(), "A on the card as it opens changes nothing");
        let mut c = cards(new(), &["retro_look"]);
        c.press(Button::Up);
        assert_eq!((c.choice(), c.offer()), (0, Some("Try Retro")), "On chosen: A says what it does");
        assert_eq!(c.press(Button::East), Out::Done, "one press, and the card is gone");
        assert_eq!(c.take_switches().map(|s| s.font), Some(FontStyle::Retro), "A switched Style to Retro");

        let mut c = cards(new(), &["retro_look"]);
        assert_eq!(c.press(Button::South), Out::Done);
        assert!(c.take_switches().is_none(), "B changes nothing");

        // Retro on already: nothing to try, A changes nothing.
        let on = Switches { font: FontStyle::Retro, ..Switches::default() };
        let mut c = Cards::new(new(), vec![by_id("retro_look").unwrap()], on, Vec::new());
        assert_eq!((c.choice(), c.offer()), (0, None));
        c.press(Button::East);
        assert!(c.take_switches().is_none());

        // "Choose for yourself" shows what is set, as every card there.
        let c = cards(Mode::First, &["retro_look"]);
        assert_eq!((c.choice(), c.offer()), (1, None));
    }

    /// 0.8.0: whoever updates from 0.7.x gets ScreenScraper's card once (with what it sends) and Shelves by series; A turns
    /// the shown card on, B leaves both off; a new device asks on its own steps, so neither card comes twice.
    #[test]
    fn after_the_update_to_0_8_screenscraper_is_offered_once_and_stays_off_until_start() {
        let _shown = crate::screenscraper::shown_for_this_thread(true);
        let (ss, series) = (by_id("screenscraper").unwrap(), by_id("shelf_by_series").unwrap());
        for seen in [Some("0.7.2"), Some("0.7.0"), Some("0.6.1")] {
            assert_eq!(due(seen, "0.8.0"), vec![ss, series], "from {seen:?}");
        }
        assert!(due(Some("0.8.0"), "0.8.0").is_empty() && due(Some("0.8.0"), "0.8.1").is_empty(), "seen once, never again");
        // The first start notes its own version (`App::finish_setup`): nothing after it, and its "Choose for yourself" has
        // neither card (Box art and the look step ask).
        assert!(due(Some("0.8.0"), "0.8.0").is_empty());
        assert!(!choose_list().contains(&ss) && !choose_list().contains(&series));
        assert!(FIRST_START_ASKS.iter().all(|id| by_id(id).is_some()), "{FIRST_START_ASKS:?}");
        // A build without pocket-ui's developer id has no ScreenScraper: no card for it.
        {
            let _without = crate::screenscraper::shown_for_this_thread(false);
            assert_eq!(due(Some("0.7.2"), "0.8.0"), vec![series]);
        }

        // Off on a new device and after every profile.
        let start = Switches::default();
        assert!(!start.screenscraper && start.shelf_order == ShelfOrder::Console);
        for p in Profile::ALL {
            let mut s = start.clone();
            apply(p, &mut s);
            assert!(!s.screenscraper && s.shelf_order == ShelfOrder::Console, "{p:?} switches neither on");
        }

        let new = || Mode::New { version: "0.8.0".into() };
        // The card is the four kinds with a real example each (owner 27.11.2026): A switches the chosen kind and sends
        // nothing, START turns ScreenScraper on with the kinds ticked, B ("Not now") leaves it off.
        use crate::screenscraper::Show;
        let mut c = cards(new(), &["screenscraper", "shelf_by_series"]);
        assert!(c.picker());
        assert_eq!((c.choice(), c.picks(), c.picker_start()), (0, Show::default(), "Turn on"), "today's kinds ticked, the first row chosen");
        assert_eq!(c.press(Button::Down), Out::Stay);
        assert_eq!(c.press(Button::Down), Out::Stay);
        assert_eq!(c.press(Button::East), Out::Stay, "A switches Real box backs and stays on the card");
        assert!(c.picks().backs && c.take_switches().is_none(), "A takes nothing yet");
        assert_eq!(c.press(Button::Up), Out::Stay);
        assert_eq!(c.press(Button::East), Out::Stay, "Real labels off");
        assert_eq!(c.press(Button::Start), Out::Changed, "START turns it on and goes on to the next card");
        let s = c.take_switches().unwrap();
        assert!(s.screenscraper && s.shelf_order == ShelfOrder::Console, "START set ScreenScraper, nothing else");
        assert_eq!(s.screenscraper_show, Show { spines: true, labels: false, backs: true, manuals: true }, "the kinds ticked");
        assert!(!c.picker() && c.feature().map(|f| f.id) == Some("shelf_by_series"));
        assert_eq!(c.press(Button::South), Out::Done);
        assert!(c.take_switches().is_none(), "B leaves Order as it was");

        // Not now: off, nothing taken, put off, on to the next card.
        let mut c = cards(new(), &["screenscraper", "shelf_by_series"]);
        assert_eq!(c.press(Button::East), Out::Stay);
        assert_eq!(c.press(Button::South), Out::Stay);
        assert!(c.take_switches().is_none(), "B changes nothing");
        assert_eq!((c.at(), c.later.clone()), (1, vec!["screenscraper".to_string()]));
        let mut c = cards(new(), &["screenscraper"]);
        assert_eq!(c.press(Button::South), Out::Done, "the only card: Not now closes");
        assert!(c.take_switches().is_none());

        // Nothing ticked: nothing to show, so START leaves it off.
        let mut c = cards(new(), &["screenscraper"]);
        for _ in 0..4 {
            if c.picks().get(c.choice()) {
                c.press(Button::East);
            }
            c.press(Button::Down);
        }
        assert!(!c.picks().any() && c.picker_start() == "Done");
        assert_eq!(c.press(Button::Start), Out::Done);
        assert!(c.take_switches().is_none(), "none ticked: still off");

        // Left on the first card keeps the ticks.
        let mut c = cards(new(), &["screenscraper", "shelf_by_series"]);
        c.press(Button::East);
        assert_eq!(c.press(Button::Left), Out::Stay);
        assert!(!c.picks().spines, "the tick stays");

        // The first start's page (Your games › Real box pictures) is the same choice: START takes the kinds and On, B
        // nothing and puts nothing off; both end the page.
        let mut c = cards(Mode::Pictures, &["screenscraper"]);
        assert!(c.picker() && c.picks() == Show::default());
        assert_eq!(c.press(Button::South), Out::Done);
        assert!(c.take_switches().is_none() && c.later.is_empty(), "Not now: nothing taken, nothing put off");
        let mut c = cards(Mode::Pictures, &["screenscraper"]);
        assert_eq!(c.press(Button::Start), Out::Done);
        assert_eq!(c.take_switches().map(|s| (s.screenscraper, s.screenscraper_show)), Some((true, Show::default())));

        // Not in "Choose for yourself" (`FIRST_START_ASKS`); the Tour doesn't list it (`in_this_build`).
        assert!(!cards(Mode::First, &["screenscraper"]).picker());

        // Shelves by series on its own: it starts on Off, what is set, and A clicking through keeps
        // Home by console; Up to On and A turns it on.
        let mut c = cards(new(), &["shelf_by_series"]);
        assert_eq!((c.choice(), c.offer()), (1, None), "Off chosen, A says Done");
        assert_eq!(c.press(Button::East), Out::Done);
        assert!(c.take_switches().is_none_or(|s| s.shelf_order == ShelfOrder::Console), "A on the card as it opens changes nothing");
        let mut c = cards(new(), &["shelf_by_series"]);
        c.press(Button::Up);
        assert_eq!(c.press(Button::East), Out::Done);
        assert_eq!(c.take_switches().map(|s| (s.shelf_order, s.screenscraper)), Some((ShelfOrder::Series, false)));

        // The card says what it sends.
        let note = note(&FEATURES[ss]).unwrap();
        for word in ["checksum", "size", "file name", "while it is on", "guest"] {
            assert!(note.contains(word), "{note}");
        }
        assert!(NOTES.iter().all(|(id, _)| by_id(id).is_some()), "every note belongs to a card");
    }

    /// The Real box pictures card's examples are in the app (the card comes before anything may be fetched): one real
    /// picture per kind, whole, small enough to keep the program small.
    #[test]
    fn every_kind_on_the_real_box_pictures_card_has_its_real_example_in_the_app() {
        assert_eq!(SAMPLES.len(), crate::screenscraper::PICTURE_NAMES.len());
        for (i, bytes) in SAMPLES.iter().enumerate() {
            let img = sample(i).unwrap_or_else(|| panic!("example {i} decodes"));
            assert!(img.w >= 60 && img.h >= 300 && img.w.max(img.h) <= 540, "example {i}: {} x {}", img.w, img.h);
            assert!(bytes.len() < 80_000, "example {i}: {} bytes", bytes.len());
            // A real picture, not one flat colour.
            let distinct: std::collections::HashSet<u32> = img.px.iter().step_by(7).copied().collect();
            assert!(distinct.len() > 500, "example {i}: {} colours", distinct.len());
        }
    }

    #[test]
    fn the_rule_of_due_on_made_up_versions() {
        // `due` reads FEATURES; the rule itself, on versions: newer than seen, not newer than current.
        let pick = |since: &str, seen: &str, current: &str| newer(since, seen) && !newer(since, current);
        assert!(pick("0.3.0", "0.2.0", "0.3.0"));
        assert!(!pick("0.3.0", "0.3.0", "0.4.0"), "seen already");
        assert!(!pick("0.4.0", "0.2.0", "0.3.0"), "not in this version yet");
        assert!(pick("0.2.1", "0.2.0", "0.10.0"));
    }

    fn cards(mode: Mode, ids: &[&str]) -> Cards {
        let list = ids.iter().map(|id| by_id(id).unwrap()).collect();
        Cards::new(mode, list, Switches::default(), Vec::new())
    }

    /// On every card of every kind (first start, Tour, new in this version), A pressed through
    /// the cards as they open never changes a switch, whatever is set.
    #[test]
    fn clicking_through_every_card_with_a_changes_nothing() {
        let all: Vec<usize> = (0..FEATURES.len()).filter(|&i| FEATURES[i].todo.is_none() && FEATURES[i].switch.is_some()).collect();
        let modes = [Mode::First, Mode::Tour, Mode::New { version: "9.9.9".into() }];
        let defaults = Switches::default();
        let flipped = {
            let mut s = Switches::default();
            for &i in &all {
                let w = FEATURES[i].switch.unwrap();
                (w.set)(&mut s, !(w.get)(&defaults));
            }
            s
        };
        for mode in modes {
            for start in [&defaults, &flipped] {
                for &i in &all {
                    let list = if mode == Mode::Tour { vec![BASICS.len() + i] } else { vec![i] };
                    let mut c = Cards::new(mode.clone(), list, start.clone(), Vec::new());
                    if c.picker() {
                        continue; // Its A only ticks a kind; nothing is taken before START (its own tests).
                    }
                    c.press(Button::East);
                    let id = FEATURES[i].id;
                    assert!(c.take_switches().is_none(), "{mode:?}, {id}: A on the card as it opens changed a switch");
                }
            }
        }
    }

    #[test]
    fn a_card_starts_on_what_is_set_and_a_changes_only_what_differs() {
        let mut c = cards(Mode::First, &["pixel_path", "play_history", "search"]);
        assert_eq!(c.choice(), 1, "Pixel Path is off: Off is selected");
        assert_eq!(c.press(Button::East), Out::Stay, "Off again changes nothing");
        assert!(c.take_switches().is_none());
        assert_eq!(c.choice(), 0, "Play history is on");
        c.press(Button::Down);
        assert_eq!(c.press(Button::East), Out::Changed);
        let s = c.take_switches().unwrap();
        assert!(!s.curator.history && !s.curator.pixel_path);
        assert!(c.take_switches().is_none(), "once");
        // A card without a switch: Up/Down do nothing, A ends the last card.
        assert_eq!(c.feature().unwrap().id, "search");
        c.press(Button::Down);
        assert_eq!(c.choice(), 0);
        assert_eq!(c.press(Button::East), Out::Done);
    }

    /// A card that opened on a change the SD card then refused stands on what is set again, whatever it asks: a switch, several
    /// values, the kinds of Real box pictures, the Tour's last card.
    #[test]
    fn a_card_opened_on_a_refused_change_stands_on_what_is_set_again() {
        use crate::update_tour::{names, set_value};
        let new = || Mode::New { version: "9.9.9".into() };
        let last = *tour_list().last().expect("the reading choice");
        let mut kinds: Vec<(Mode, usize, usize)> = vec![(Mode::Tour, last, last - BASICS.len())];
        for (i, _) in FEATURES.iter().enumerate().filter(|(_, f)| f.switch.is_some() || f.values.is_some()) {
            kinds.extend([(Mode::First, i, i), (new(), i, i)]);
        }
        for (mode, card, i) in kinds {
            let f = &FEATURES[i];
            let set_to = |v: usize| {
                let mut s = Switches::default();
                set_value(f, &mut s, v);
                s
            };
            let open = |s: &Switches| Cards::new(mode.clone(), vec![card], s.clone(), Vec::new());
            let mut moved = false;
            for (is, refused) in (0..names(f).len()).flat_map(|a| (0..names(f).len()).map(move |b| (a, b))) {
                let (is, refused) = (set_to(is), set_to(refused));
                let mut c = open(&refused);
                moved |= c.choice() != open(&is).choice();
                c.correct(|s| *s = is.clone());
                assert_eq!((c.choice(), &c.switches), (open(&is).choice(), &is), "{mode:?}, {}", f.id);
                if !c.picker() {
                    c.press(Button::East);
                    assert!(c.take_switches().is_none(), "{mode:?}, {}: A alone changed a switch", f.id);
                }
            }
            assert!(moved || open(&set_to(0)).picker(), "{mode:?}, {}: every value opens on the same row", f.id);
        }
        // The Real box pictures: the kinds ticked are the ones set.
        for mode in [new(), Mode::Pictures] {
            let is = Switches::default();
            let mut refused = is.clone();
            refused.screenscraper_show.flip(0);
            let mut c = Cards::new(mode, vec![by_id("screenscraper").unwrap()], refused, Vec::new());
            assert!(c.picker() && c.picks() != is.screenscraper_show);
            c.correct(|s| *s = is.clone());
            assert_eq!(c.picks(), is.screenscraper_show);
        }
    }

    #[test]
    fn a_card_of_several_values_starts_on_the_one_set_and_takes_only_a_choice() {
        // The text_size entry is not wired yet (`todo`), so only this test opens its card: a setting of several values.
        let i = FEATURES.iter().position(|f| f.id == "text_size").expect("the entry");
        let f = &FEATURES[i];
        let v = f.values.expect("several values");
        assert!(f.switch.is_none(), "values or a switch, never both");
        for set in [TextSize::Normal, TextSize::Large] {
            let switches = Switches { text_size: set, ..Switches::default() };
            let mut c = Cards::new(Mode::New { version: "0.9.0".into() }, vec![i], switches.clone(), Vec::new());
            assert_eq!(c.rows(), vec!["Normal", "Large", "Later"]);
            assert_eq!(c.choice(), (v.get)(&switches), "the card opens on what is set");
            // A straight through changes nothing.
            assert_eq!(c.press(Button::East), Out::Done);
            assert!(c.take_switches().is_none(), "{set:?}: A alone changed something");
        }
        // Down to Large and A: Large is taken, once.
        let mut c = Cards::new(Mode::New { version: "0.9.0".into() }, vec![i], Switches::default(), Vec::new());
        c.press(Button::Down);
        assert_eq!(c.press(Button::East), Out::Done);
        assert_eq!(c.take_switches().map(|s| s.text_size), Some(TextSize::Large));
        // Later (the last row) puts it off and changes nothing; Up from the first row wraps to it.
        let mut c = Cards::new(Mode::New { version: "0.9.0".into() }, vec![i], Switches::default(), Vec::new());
        c.press(Button::Up);
        assert_eq!(c.choice(), 2);
        c.press(Button::East);
        assert!(c.take_switches().is_none());
        assert_eq!(c.later, vec!["text_size".to_string()]);
    }

    #[test]
    fn later_is_remembered_until_the_card_is_decided() {
        let mut switches = Switches::default();
        switches.curator.echoes = true;
        let list = ["echoes", "lens"].iter().map(|id| by_id(id).unwrap()).collect();
        let mut c = Cards::new(Mode::First, list, switches, Vec::new());
        c.press(Button::Down);
        c.press(Button::Down);
        assert_eq!(c.choice(), LATER);
        assert_eq!(c.press(Button::East), Out::Stay);
        assert_eq!(c.later, ["echoes"]);
        assert!(c.take_switches().is_none(), "Later changes no switch");
        c.press(Button::L1);
        assert_eq!(c.feature().unwrap().id, "echoes");
        c.press(Button::Down);
        c.press(Button::East);
        assert!(c.later.is_empty(), "decided now");
        assert!(!c.take_switches().unwrap().curator.echoes);
    }

    #[test]
    fn b_and_start_per_mode() {
        let mut first = cards(Mode::First, &["lens", "echoes"]);
        assert_eq!(first.press(Button::South), Out::Back, "first card: back to the profiles");
        first.press(Button::R1);
        assert_eq!(first.press(Button::South), Out::Stay);
        assert_eq!(first.at(), 0);
        assert_eq!(first.press(Button::Start), Out::Done, "START skips the rest");
        let mut tour = Cards::new(Mode::Tour, tour_list(), Switches::default(), Vec::new());
        tour.press(Button::R1);
        assert_eq!(tour.press(Button::South), Out::Done);
        let mut new = cards(Mode::New { version: "0.3.0".into() }, &["lens"]);
        assert_eq!(new.press(Button::South), Out::Done, "B puts them away");
        // Left/Right and L1/R1 stop at the ends.
        let mut c = cards(Mode::New { version: "0.3.0".into() }, &["lens", "echoes"]);
        c.press(Button::Left);
        assert_eq!(c.at(), 0);
        c.press(Button::Right);
        c.press(Button::Right);
        assert_eq!(c.at(), 1);
    }

    #[test]
    fn choose_yourself_is_the_switch_cards_and_the_tour_has_the_reading_choice() {
        assert!(choose_list().iter().all(|i| FEATURES[*i].switch.is_some()));
        assert_eq!(tour_list().len(), BASICS.len() + 1);
        assert_eq!(TOUR_TITLE, format!("The basics in {} cards", tour_list().len()));
        let mut ids: Vec<&str> = BASICS.iter().map(|b| b.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), BASICS.len(), "ids are unique");
        for b in BASICS {
            assert!(!b.title.is_empty() && b.text.ends_with('.') && !b.place.is_empty(), "{}", b.id);
            assert!(b.guide.contains(".md#"), "{}: a page and an anchor", b.id);
        }
    }

    #[test]
    fn the_six_basics_lead_to_a_reading_choice_that_applies_both_settings() {
        let mut text = Text::new();
        let (w, h) = SCREEN;
        let mut px = vec![0u32; (w * h) as usize];
        let mut c = Cards::new(Mode::Tour, tour_list(), Switches::default(), Vec::new());
        for _ in 0..BASICS.len() - 1 {
            let hits = c.paint(&mut Canvas::new(&mut px, w, h), &mut text);
            assert!(hits.choices.is_empty() && hits.buttons.iter().any(|(_, b)| *b == Button::East));
            c.press(Button::Down);
            assert_eq!(c.choice(), 0, "Up/Down do nothing here");
            assert_eq!(c.press(Button::East), Out::Stay);
        }
        assert_eq!(c.basic().unwrap().id, "settings");
        assert_eq!(c.press(Button::East), Out::Stay);
        assert!(c.take_switches().is_none());
        assert_eq!(c.feature().unwrap().id, "easy_to_read");
        let hits = c.paint(&mut Canvas::new(&mut px, w, h), &mut text);
        assert_eq!(hits.choices.len(), 3, "the reading card can be switched from Tour");
        c.press(Button::Up); // Off is selected initially; Up chooses On.
        assert_eq!(c.press(Button::East), Out::Done);
        let enabled = c.take_switches().unwrap();
        assert_eq!((enabled.text_size, enabled.motion), (TextSize::Large, Motion::Reduced));
        assert_eq!(enabled.curator, Switches::default().curator);
        let mut again = Cards::new(Mode::Tour, tour_list(), enabled, Vec::new());
        again.show(again.len() - 1);
        again.press(Button::Down); // On -> Off.
        again.press(Button::East);
        let disabled = again.take_switches().unwrap();
        assert_eq!((disabled.text_size, disabled.motion), (TextSize::Normal, Motion::Full));
    }

    #[test]
    fn half_averages_each_two_by_two_block() {
        let px = [0xff0000, 0x000000, 0x0000ff, 0xffffff, 0x00ff00, 0x00ff00, 0x101010, 0x303030];
        let img = half(&px, 4, 2);
        assert_eq!((img.w, img.h), (2, 1));
        assert_eq!(img.px, vec![0x3f7f00, 0x4f4f8f]);
    }

    #[test]
    fn every_preview_paints_something_in_both_appearances_quickly() {
        let mut text = Text::new();
        for (_, f) in available() {
            for light in [false, true] {
                let t0 = crate::testutil::clock::CpuInstant::now();
                let img = render_preview(f, &mut text, light);
                let took = t0.elapsed();
                assert_eq!((img.w as i32, img.h as i32), PREVIEW);
                let page = if light { LIGHT.void } else { DARK.void };
                let other = img.px.iter().filter(|p| **p != page).count();
                assert!(
                    other > img.px.len() / 50,
                    "{} ({}): the preview is not empty",
                    f.id,
                    if light { "light" } else { "dark" }
                );
                // Generous for a debug build; the release numbers are in docs/DEVELOPING.md.
                assert!(took.as_millis() < 2000, "{}: {took:?}", f.id);
            }
        }
    }

    #[test]
    fn the_card_page_and_the_profiles_paint_with_their_hints() {
        let mut text = Text::new();
        let (w, h) = SCREEN;
        let mut px = vec![0u32; (w * h) as usize];
        let mut c = cards(Mode::First, &["frames", "tools"]);
        let hits = c.paint(&mut Canvas::new(&mut px, w, h), &mut text);
        assert_eq!(hits.choices.len(), 3, "On, Off, Later");
        assert!(hits.buttons.iter().any(|(_, b)| *b == Button::Start));
        c.press(Button::R1);
        let hits = c.paint(&mut Canvas::new(&mut px, w, h), &mut text);
        assert!(hits.choices.is_empty(), "nothing to switch");
        let hits = paint_profiles(&mut Canvas::new(&mut px, w, h), &mut text, 1, &Profile::offered(), false, &[]);
        assert_eq!((hits.choices.len(), hits.sel), (5, 1));
    }

    #[test]
    fn profiles_page_renders_distinct_shelf_and_easy_previews_at_1024x768() {
        let mut text = Text::new();
        let profiles = Profile::offered();
        let cabinet_col = 0xff22_8844;
        let shelf_col = 0xff33_66aa;
        let easy_col = 0xffcc_5522;
        let split_col = 0xff88_44aa;
        // Previews are supplied in `Theme::ALL` order: Cabinet, Shelf, Easy, Split.
        let previews = vec![
            Image { w: 64, h: 48, px: vec![cabinet_col; 64 * 48] },
            Image { w: 64, h: 48, px: vec![shelf_col; 64 * 48] },
            Image { w: 64, h: 48, px: vec![easy_col; 64 * 48] },
            Image { w: 64, h: 48, px: vec![split_col; 64 * 48] },
        ];
        // On TrimUI Brick (1024x768) and Smart Pro (1280x720), both default (Cabinet) and Easy previews render inside the frame.
        for (w, h, pw, first) in [(1024i32, 768i32, 256i32, 162i32), (1280, 720, PROFILE_PREVIEW_W, 150)] {
            let ph = pw * h / w;
            let (px_x, px_y) = (w - MARGIN - pw - 8, first + 8);
            let sample_idx = ((px_y + ph / 2) * w + (px_x + pw / 2)) as usize;

            let mut buf_default = vec![0u32; (w * h) as usize];
            let hits_default = paint_profiles(&mut Canvas::new(&mut buf_default, w as u32, h as u32), &mut text, 0, &profiles, false, &previews);
            let mut buf_easy = vec![0u32; (w * h) as usize];
            let hits_easy = paint_profiles(&mut Canvas::new(&mut buf_easy, w as u32, h as u32), &mut text, 1, &profiles, false, &previews);

            assert_eq!(buf_default[sample_idx], cabinet_col, "{w}x{h}: default profile preview must paint Cabinet (Theme::ALL[0])");
            assert_eq!(buf_easy[sample_idx], easy_col, "{w}x{h}: Easy preview must paint Easy (Theme::ALL[2])");
            assert!(
                hits_default.choices[0].0.x + hits_default.choices[0].0.w <= px_x - 8,
                "{w}x{h}: rows must stay clear of the preview frame"
            );
            assert_eq!(hits_default.choices[0].0.w, hits_easy.choices[0].0.w);
        }

        // Compact panels (raw 640x480 and 640x480's 1280x960 scaled canvas) keep full-width rows so descriptions never clip.
        for (sw, sh) in [(640i32, 480i32), (1280, 960)] {
            let mut small = vec![0u32; (sw * sh) as usize];
            let hits = paint_profiles(&mut Canvas::new(&mut small, sw as u32, sh as u32), &mut text, 0, &profiles, false, &previews);
            assert_eq!(hits.choices[0].0.w, sw - 2 * MARGIN, "{sw}x{sh} canvas keeps full-width rows");
        }
    }

    #[test]
    fn every_minor_or_major_release_has_update_tour_entries() {
        // Guards Cargo.toml's current version automatically whenever it is bumped to a minor/major X.Y.0 release.
        check_release_has_tour(env!("CARGO_PKG_VERSION")).expect("current package version must satisfy release tour guard");
        // All shipped/planned minor releases from 0.9.0 onwards have entries on Linux and Android.
        for v in ["0.9.0", "0.10.0", "0.11.0", "0.12.0", "1.0.0", "1.1.0-beta.1", "1.1.0"] {
            check_release_has_tour(v).unwrap_or_else(|e| panic!("{e}"));
        }
        // Patch releases are optional and never fail the minor/major guard.
        check_release_has_tour("0.9.1").unwrap();
        // A future minor/major release without FEATURES entries must fail the guard.
        assert!(
            check_release_has_tour("99.0.0").is_err(),
            "release guard must reject a minor/major version with zero FEATURES entries"
        );
    }

    #[test]
    fn the_0_12_update_is_platform_filtered_across_all_handhelds() {
        let due_for = |seen: &str, current: &str, android: bool, android_second: bool, lower_play: bool, two_screens_linux: bool, has_bt: bool| -> Vec<&'static str> {
            let seen = release_base(seen);
            let current = release_base(current);
            if !newer(current, seen) {
                return Vec::new();
            }
            available_in(true, false, android)
                .filter(|(_, f)| {
                    newer(f.since, seen)
                        && !newer(f.since, current)
                        && in_this_build_for(f, android, android_second, lower_play, two_screens_linux, has_bt, false)
                })
                .map(|(_, f)| f.id)
                .collect()
        };

        for prev in ["0.11.0", "0.11.1", "0.11.2"] {
            for target in ["0.12.0", "0.12.0-rc.1", "0.12.0-android.1"] {
                let linux = due_for(prev, target, false, false, false, false, true);
                assert_eq!(
                    linux,
                    vec![
                        "headphone_pause",
                        "spin_the_box_012",
                        "game_details_pages_012",
                        "pick_several_012",
                        "bluetooth",
                        "card_import",
                        "night_volume_012",
                    ],
                    "{prev} -> {target} Linux single-screen"
                );
                for forbidden in ["while_playing", "lower_box_and_keys_012", "web_android_012", "android_media_012"] {
                    assert!(!linux.contains(&forbidden), "{forbidden} leaked onto single-screen Linux");
                }

                let linux_no_bt = due_for(prev, target, false, false, false, false, false);
                assert!(!linux_no_bt.contains(&"bluetooth"), "Bluetooth card must stay hidden without a radio");
                assert!(linux_no_bt.contains(&"card_import") && linux_no_bt.contains(&"headphone_pause"));

                let linux_dual = due_for(prev, target, false, false, false, true, true);
                assert!(linux_dual.contains(&"lower_box_and_keys_012"));
                assert!(!linux_dual.contains(&"while_playing"));
                assert!(!linux_dual.contains(&"web_android_012"));

                let android_single = due_for(prev, target, true, false, false, false, false);
                assert_eq!(
                    android_single,
                    vec![
                        "headphone_pause",
                        "web_android_012",
                        "android_media_012",
                        "spin_the_box_012",
                        "game_details_pages_012",
                        "pick_several_012",
                        "night_volume_012",
                    ],
                    "{prev} -> {target} Android single-screen"
                );
                for forbidden in ["while_playing", "lower_box_and_keys_012", "bluetooth", "card_import"] {
                    assert!(!android_single.contains(&forbidden), "{forbidden} leaked onto single-screen Android");
                }

                let android_dual = due_for(prev, target, true, true, true, false, false);
                assert_eq!(
                    android_dual,
                    vec![
                        "while_playing",
                        "headphone_pause",
                        "lower_box_and_keys_012",
                        "web_android_012",
                        "android_media_012",
                        "spin_the_box_012",
                        "game_details_pages_012",
                        "pick_several_012",
                        "night_volume_012",
                    ],
                    "{prev} -> {target} Android dual-screen"
                );
                assert!(!android_dual.contains(&"bluetooth") && !android_dual.contains(&"card_import"));
            }
        }

        // Already on 0.12.0 or an 0.12.0 RC/Android build: never repeats the 0.12.0 tour.
        for seen in ["0.12.0", "0.12.0-rc.1", "0.12.0-android.1"] {
            assert!(due_all(Some(seen), "0.12.0").is_empty(), "seen {seen} should not re-trigger 0.12.0");
            assert!(due_all(Some(seen), "0.12.0-android.2").is_empty(), "seen {seen} should not re-trigger 0.12.0-android.2");
        }

        // Every 0.12.0 entry follows registry hygiene and has translations across all shipped languages.
        for f in FEATURES.iter().filter(|f| f.since == "0.12.0") {
            assert_eq!((f.simple, f.enthusiast), (Pick::Keep, Pick::Keep), "{}: profiles must keep 0.12 choices", f.id);
            assert!(f.switch.is_none(), "{}: 0.12 choices use Values or info-only", f.id);
            assert!(f.line.len() <= 120, "{}: line too long ({})", f.id, f.line.len());
            for text in [f.title, f.plain, f.line, f.place] {
                assert!(!text.contains('—') && !text.contains('–'), "{}: dash in {text:?}", f.id);
            }
            for lang in crate::i18n::Lang::ALL.into_iter().filter(|l| *l != crate::i18n::Lang::En) {
                let tr_line = crate::i18n::tr_in(lang, f.line);
                assert_ne!(tr_line, f.line, "{} missing {lang:?} translation for line", f.id);
            }
        }
    }

    /// 1.0's news per platform: the two choices first, then at most six lines, the last one the platform's own.
    #[test]
    fn the_1_0_update_is_platform_filtered_across_all_handhelds() {
        let due_for = |seen: &str, android: bool, trimui_leds: bool| -> Vec<&'static str> {
            available_in(true, false, android)
                .filter(|(_, f)| newer(f.since, seen) && !newer(f.since, "1.0.0") && in_this_build_for(f, android, false, false, false, true, trimui_leds))
                .map(|(_, f)| f.id)
                .collect()
        };
        let all = ["look_100", "pocket_tv_100", "box_backs_100", "cabinet_art_100", "custom_themes_100", "mystery_box_100", "pixel_looks_100"];
        // Linux (ROCKNIX, pocket-ui OS, dArkOS, the Smart Pro without lights of ours), TrimUI with lights, Android.
        for (platform, android, leds, own) in [("Linux", false, false, "migrate_100"), ("TrimUI lights", false, true, "ambient_leds_100"), ("Android", true, false, "dock_mode_100")] {
            let mut want: Vec<&str> = all.to_vec();
            want.push(own);
            let got: Vec<&str> = due_for("0.12.1", android, leds).into_iter().filter(|id| id.ends_with("_100")).collect();
            // (a build without the GPU picture path has no Pixel Transparency row, a brick build no TV dock mode)
            want.retain(|id| available_in(true, false, android).any(|(_, f)| f.id == *id));
            assert_eq!(got, want, "{platform}");
            let lines = got.iter().filter(|id| !matches!(**id, "look_100" | "pocket_tv_100")).count();
            assert!((4..=crate::update_tour::MAX_ALSO).contains(&lines), "{platform}: {lines} lines");
            for other in ["migrate_100", "ambient_leds_100", "dock_mode_100"].into_iter().filter(|o| *o != own) {
                assert!(!got.contains(&other), "{platform} shows {other}");
            }
        }
        #[cfg(not(feature = "brick"))]
        assert_eq!(due_for("0.12.1", true, false).len(), 8, "Android has all six lines, the arcade machine too");

        for f in FEATURES.iter().filter(|f| f.since == "1.0.0") {
            assert_eq!((f.simple, f.enthusiast), (Pick::Keep, Pick::Keep), "{}: a profile must not choose it", f.id);
            assert!(f.switch.is_none(), "{}: a choice of 1.0 has values, the rest are lines", f.id);
            assert!(f.line.len() <= 120, "{}: line too long ({})", f.id, f.line.len());
            for text in [f.title, f.plain, f.line, f.place] {
                assert!(!text.contains('\u{2014}') && !text.contains('\u{2013}'), "{}: dash in {text:?}", f.id);
            }
            for lang in crate::i18n::Lang::ALL.into_iter().filter(|l| *l != crate::i18n::Lang::En) {
                assert_ne!(crate::i18n::tr_in(lang, f.line), f.line, "{} has no {lang:?} line", f.id);
            }
        }
    }

    /// A card whose id is not its Settings row's key goes with that row.
    #[test]
    fn a_1_0_card_is_hidden_where_its_settings_row_is() {
        for (id, key) in [("pixel_looks_100", "frames"), ("custom_themes_100", "web"), ("migrate_100", "migrate"), ("dock_mode_100", "dock_mode")] {
            assert_eq!(row_key(id), key);
            for android in [false, true] {
                let there = available_in(true, false, android).any(|(_, f)| f.id == id);
                assert_eq!(there, !crate::device::hides_in(key, true, false, android), "{id}, android {android}");
            }
        }
    }

    /// A tester's beta or release candidate shows the 1.0 tour once: the release after it does not repeat it.
    #[test]
    fn the_1_0_tour_shows_once_from_the_first_beta_on() {
        assert!(!due_all(Some("0.12.1"), "1.0.0-beta.1").is_empty(), "the beta shows it");
        assert!(!due_all(Some("0.12.1"), "1.0.0").is_empty(), "the release shows it to everyone else");
        for seen in ["1.0.0-beta.1", "1.0.0-rc.2", "1.0.0-android.1", "1.0.0"] {
            for now in ["1.0.0-beta.2", "1.0.0", "1.0.0-android.2"] {
                assert!(due_all(Some(seen), now).is_empty(), "{seen} -> {now} shows it again");
            }
        }
    }

    /// 1.1 by platform: the news in the order of its cards, in every language; whoever had a beta hears only what came
    /// after it.
    #[test]
    fn the_1_1_news_by_platform_and_by_the_version_seen() {
        let news = |seen: &str, android: bool| -> Vec<&'static str> {
            let due: Vec<usize> = available_in(true, false, android)
                .filter(|(_, f)| is_news(f.since, seen, "1.1.0") && in_this_build_for(f, android, false, false, false, false, false))
                .map(|(i, _)| i)
                .collect();
            crate::update_tour::pages(&due)
                .into_iter()
                .map(|p| match p {
                    crate::update_tour::Page::Card(i) => FEATURES[i].id,
                    p => panic!("1.1 has cards only: {p:?}"),
                })
                .collect()
        };
        // (which cards a screen or a system lacks is the App's to say: `App::tour_offers`)
        assert_eq!(news("1.0.2", false), ["night_express_110", "pocket_media_110", "lens_110", "box_art_110", "restart_110", "fast_forward_110"]);
        assert_eq!(news("1.0.2-android.3", true), ["night_express_110", "pocket_media_110", "lens_110", "box_art_110", "saturn_cheats_110", "restart_110"]);
        for android in [false, true] {
            assert_eq!(news("1.1.0-beta.2", android), ["night_express_110"]);
            let after_beta_1 = news("1.1.0-beta.1", android);
            assert!(after_beta_1.contains(&"restart_110") && !after_beta_1.contains(&"lens_110"), "{after_beta_1:?}");
            for seen in ["1.1.0-beta.3", "1.1.0", "1.1.0-android.1"] {
                assert!(news(seen, android).is_empty(), "{seen}");
            }
        }
        for f in FEATURES.iter().filter(|f| f.since.starts_with("1.1.0")) {
            assert_eq!((f.simple, f.enthusiast), (Pick::Keep, Pick::Keep), "{}: a profile must not choose it", f.id);
            assert!(f.switch.is_none() && f.values.is_none(), "{}: nothing to switch", f.id);
            assert!(f.line.len() <= 120, "{}: line too long ({})", f.id, f.line.len());
            assert!(crate::update_tour::CARDS.contains(&f.id), "{}: a card", f.id);
            for lang in crate::i18n::Lang::ALL {
                for text in [f.title, f.line, f.place] {
                    let shown = crate::i18n::tr_in(lang, text);
                    assert!(!shown.contains(['\u{2014}', '\u{2013}']), "{}: dash in {shown:?}", f.id);
                    // A product's name stays English.
                    let name = text == "Night Express" || text == "Pocket Media";
                    assert!(lang == crate::i18n::Lang::En || name || shown != text, "{} has no {lang:?} line for {text:?}", f.id);
                }
            }
        }
    }

    /// The lines that send players to RomM or the Web companion stay away where those pages are missing.
    #[test]
    fn a_1_1_card_is_hidden_without_the_pages_it_names() {
        let hidden = |id, missing: &str| card_hidden(id, |key| key == missing);
        assert!(hidden("romm_110", "romm") && hidden("romm_110", "web") && hidden("lens_110", "web"));
        assert!(!hidden("lens_110", "romm") && !hidden("box_backs_110", "web") && !hidden("box_art_110", "web"));
    }
}
