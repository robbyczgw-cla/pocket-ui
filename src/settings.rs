//! `<data>/settings.json`: what Settings and the first-start setup leave behind (theme, update channel,
//! store catalog, and whether the setup has been done). Lives in the library so the load and save can
//! be tested; `main.rs` only uses it.

use std::path::Path;

use crate::fsutil;

/// A field that falls back to its default when its value doesn't fit (a theme this version doesn't know,
/// a number where a string should be), instead of failing the whole file and losing the other settings.
pub(crate) fn lenient<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    let v = <serde_json::Value as serde::Deserialize>::deserialize(d)?;
    Ok(serde_json::from_value(v).unwrap_or_default())
}

pub use crate::look_settings::{Appearance, Motion, ShelfOrder, Theme};

/// Settings > Look > Game start animation: Cozy plays the game's launch animation so that it reads (about a second, the
/// pocket-core game's window waits for it) and slows the other transitions a little; Quick is the timings as designed,
/// straight into the game. Unset follows the look (`Animations::default_for`).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Animations {
    Cozy,
    Quick,
}

impl Animations {
    pub const ALL: [Animations; 2] = [Animations::Cozy, Animations::Quick];

    pub fn name(self) -> &'static str {
        match self {
            Animations::Cozy => "Cozy",
            Animations::Quick => "Quick",
        }
    }

    /// One plain line about the choice, after the row in the look step.
    pub fn blurb(self) -> &'static str {
        match self {
            Animations::Cozy => "Cozy: watch each game slide into the console.",
            Animations::Quick => "Quick: straight into the game.",
        }
    }

    /// Until the player chooses: Cozy for the looks with cases to watch (Shelf, Cabinet, Big), else Quick.
    pub fn default_for(theme: Theme) -> Animations {
        match theme {
            Theme::Shelf | Theme::Cabinet | Theme::Big => Animations::Cozy,
            _ => Animations::Quick,
        }
    }

    /// The other choice (L1 on the look step).
    pub fn next(self) -> Animations {
        match self {
            Animations::Cozy => Animations::Quick,
            Animations::Quick => Animations::Cozy,
        }
    }
}

pub use crate::text_size::TextSize;


/// Settings → Screen frames: where a game's screen frame is Auto when neither its console nor the game has a frame
/// of its own (Options → Picture → Screen frame). `options::GameSettings` reads it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize, serde::Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Frames {
    /// The start setting (a clean picture out of the box): no console starts with a frame.
    #[default]
    Off,
    /// Auto on the handhelds (`options::HANDHELDS`), None on the home consoles.
    Handhelds,
    /// Auto on every console: the home consoles get the monitor surround (`bezel::style_for`).
    Every,
}

impl Frames {
    pub const ALL: [Frames; 3] = [Frames::Off, Frames::Handhelds, Frames::Every];

    /// The value on the Settings row.
    pub fn label(self) -> &'static str {
        match self {
            Frames::Off => "Off",
            Frames::Handhelds => "Handhelds",
            Frames::Every => "Every console",
        }
    }

    /// The next value on the Settings row (A, Right): Off → Handhelds → Every console → Off.
    pub fn toggled(self) -> Frames {
        match self {
            Frames::Off => Frames::Handhelds,
            Frames::Handhelds => Frames::Every,
            Frames::Every => Frames::Off,
        }
    }

    /// The previous choice: Left on the row goes back what Right (and A) went on (0.5.1: both went on).
    pub fn back(self) -> Frames {
        match self {
            Frames::Off => Frames::Every,
            Frames::Handhelds => Frames::Off,
            Frames::Every => Frames::Handhelds,
        }
    }
}

/// Pocket Media's part of settings.json.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MediaSettings {
    /// It is installed (Linux) or switched on (Android). Only shows the tile: what plays is checked when it opens.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub on: bool,
    /// The folder to use where a card has two spellings of it side by side.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub videos: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub music: Option<String>,
    /// What played when the lid closed or the device went to sleep goes on by itself after it. Off: it stays paused.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub resume_after_sleep: bool,
}

impl MediaSettings {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn folder(&self, kind: crate::pocket_media::identity::Kind) -> Option<&str> {
        match kind {
            crate::pocket_media::identity::Kind::Video => self.videos.as_deref(),
            crate::pocket_media::identity::Kind::Music => self.music.as_deref(),
        }
    }

    pub fn choose(&mut self, kind: crate::pocket_media::identity::Kind, name: String) {
        match kind {
            crate::pocket_media::identity::Kind::Video => self.videos = Some(name),
            crate::pocket_media::identity::Kind::Music => self.music = Some(name),
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize, Default, Debug, PartialEq)]
pub struct Settings {
    #[serde(default, deserialize_with = "lenient")]
    pub theme: Theme,
    /// Settings › Look › Layout › Order (`series_shelf`): by console when unset, and only By series is written.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "is_by_console")]
    pub shelf_order: ShelfOrder,
    /// First-start setup has been completed or skipped.
    #[serde(default, deserialize_with = "lenient")]
    pub onboarded: bool,
    /// Missing on existing installations and once the tips have ended.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    pub first_game_tip: Option<crate::shelf::FirstGameTip>,
    /// Update channel (update.json); the built-in one when unset.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    pub update_url: Option<String>,
    /// Settings › System › Updates › Update channel: Stable when unset (and not written then); Beta also checks signed preview builds.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "crate::update_channel::UpdateChannel::is_stable")]
    pub update_channel: crate::update_channel::UpdateChannel,
    /// Store catalog (catalog.json, `file://` works too); the built-in one when unset.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    pub store_url: Option<String>,
    /// Settings > Games > Systems on the shelf: system ids left off the shelf (all shown when empty).
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "Vec::is_empty")]
    pub hidden_systems: Vec<String>,
    /// Settings > Games > Systems on the shelf: "PC streaming" (Moonlight) on Home. Off until ticked, because
    /// ROCKNIX installs Moonlight on every device and most players have no PC to stream from.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "std::ops::Not::not")]
    pub streaming_on_home: bool,
    /// Settings > Games > Systems on the shelf: starred games sit first on each console's shelf before the A to Z list.
    /// Off unless switched on; only On is written.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "std::ops::Not::not")]
    pub favourites_first: bool,
    /// Settings > Look > Appearance; dark when unset, so a settings.json from before it keeps the old look.
    #[serde(default, deserialize_with = "lenient")]
    pub appearance: Appearance,
    /// Settings > On start: Home, or the game played last (`on_start`); Home when unset.
    #[serde(default, deserialize_with = "lenient")]
    pub on_start: crate::on_start::OnStart,
    /// Settings > Continue where I quit, kept as its opposite so that unset (a new device, a settings.json from before
    /// it) is On: Quit keeps the moment to resume from. Off: Quit writes the in-game saves but no new resume point,
    /// where the emulator can leave it out (`quit::offers_quit_without_saving`; not RetroArch).
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "std::ops::Not::not")]
    pub forget_where_quit: bool,
    /// Settings > Playing > Remind me where I was ("Where was I?", `where_was_i`): a moment continued after more than
    /// two weeks shows when it was played last and the game's note. Off unless switched on (0.5: it was On); only On is
    /// written, so a new device and every settings.json from before are Off. The old `no_where_was_i` is ignored.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "std::ops::Not::not")]
    pub where_was_i: bool,
    /// Settings > Playing > Zoom in the pause menu: the Zoom row sits in the pause menu's main page. Off unless switched on
    /// (Big text shows it too, `features::reading_on`); Zoom is always in Options.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "std::ops::Not::not")]
    pub zoom_in_pause: bool,
    /// Settings > Look > Lived-in shelf (`lived_in`): on the Shelf look some cases of a system's row lean, a few lie on a
    /// small stack, the spaces differ a little (`crate::lived_in`). Off unless switched on; only On is written.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "std::ops::Not::not")]
    pub lived_in: bool,
    /// Settings > Look > Seasons (`seasons`): decorations for the time of year on the Shelf and the Cabinet
    /// (`crate::seasons`): Off, Lights only or On. Off unless chosen (an unknown value is Off); only a choice is written.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "crate::seasons::Mode::is_off")]
    pub seasons: crate::seasons::Mode,
    /// Settings > Playing > Console boot screen (`boot_screen`): a fresh start of a Game Boy, Game Boy Advance, PlayStation or disc console's
    /// game runs through the console's own boot screen when the player's BIOS file is there. Off unless switched on; only On is written.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "std::ops::Not::not")]
    pub boot_screen: bool,
    /// Settings > System > Cartridge mode (`cartridge`): a games card with exactly one game starts it at power on, and
    /// quitting it powers off. Off unless switched on; only On is written.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "std::ops::Not::not")]
    pub cartridge: bool,
    /// Settings > Screen & sound > Photos of big moments (`album`): a photo of the game's picture when its save shows a big step.
    /// Off unless switched on (19.11.); only On is written.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "std::ops::Not::not")]
    pub moment_photos: bool,
    /// Settings > Screen & sound > Photos of big moments > Also in play (`album_eject`): the flash and the photo over the running game.
    /// Off unless switched on (the photo slides into the case on the way back instead); only On is written.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "std::ops::Not::not")]
    pub moment_in_play: bool,
    /// Settings > Screen & sound > Lower screen (a handheld with two, `second_screen`), kept as its opposite so that unset is
    /// Game info: the lower screen shows the selected game. Off: dark outside DS games.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "std::ops::Not::not")]
    pub second_screen_off: bool,
    /// The same row on Android for an external display (a TV or Retroid's add-on, `second_display`): Off unless switched
    /// on, so a handheld docked to a TV keeps the shelf where it is. Only On is written.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "std::ops::Not::not")]
    pub second_screen_external: bool,
    /// Settings > Screen & sound > Lower screen: show the selected game's RetroAchievements panel on the lower screen
    /// (falling back to the 3D console desk when a game has no achievements). False/unset keeps the 3D console desk.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "std::ops::Not::not")]
    pub second_screen_achievements: bool,
    /// Settings > Screen & sound > Lower screen: Game box, the selected game's box turned by a finger (`box_spin`). Only
    /// On is written; unset keeps the console desk.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "std::ops::Not::not")]
    pub second_screen_box: bool,
    /// Settings > Screen & sound > While playing (`lower_deck::LowerPlayMode`, Android with a built-in lower panel and
    /// Lower screen on): what that panel shows while a one-screen game runs. Off (black) unless chosen; only Console desk
    /// ("desk") and Manual & notes ("manual") are written, so older settings.json files read the same.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "crate::lower_deck::LowerPlayMode::is_off")]
    pub lower_play: crate::lower_deck::LowerPlayMode,
    /// Settings > Screen & sound > Mono audio (`audio::set_mono`): mix left and right channels into one mono signal in
    /// pocket-core and the app's own sounds. Off unless switched on; only On is written.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "std::ops::Not::not")]
    pub mono_audio: bool,
    /// Settings > Games > RomM > Sync Continue states (`romm_states`), kept as its opposite so that unset (a new device, a
    /// settings.json from before it) is On: the Continue of a RomM game goes to RomM and comes back with its in-game save.
    /// Off: Continue states stay on this Pocket, in-game saves still sync. Only Off is written.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "std::ops::Not::not")]
    pub romm_states_off: bool,
    /// Settings > Screen & sound > Clock (`status_corner::ClockFormat`): the corner's time on 24 hours ("13:28") or 12 ("1:28 PM").
    /// 24 hours when unset or wrong; only "12h" is written. Linux only: Android follows its own system setting.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "crate::status_corner::ClockFormat::is_24")]
    pub clock: crate::status_corner::ClockFormat,
    /// Settings > Screen & sound > Headphone pause (`audio::set_headphone_pause`): stored as its opposite so unset is
    /// On (pause and mute right away when headphones disconnect); only Off is written.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "std::ops::Not::not")]
    pub headphone_pause_off: bool,
    /// Read, never written: Easy began as a switch of this name. `load` turns it into the look.
    #[serde(default, deserialize_with = "lenient", skip_serializing)]
    pub big_shelf: bool,
    /// Settings > Controls > Buttons > Button layout: which face button confirms in pocket-ui's menus (`button_layout`); Nintendo
    /// (A on the right) except Odin 2 Mini/Portal (Xbox) when unset. An explicit saved choice wins.
    #[serde(default, deserialize_with = "lenient")]
    pub button_layout: crate::button_layout::ButtonLayout,
    /// Settings > Controls → Buttons → Button symbols: how the hints draw A, B, X and Y (`button_prompts`);
    /// the device's (Xbox-style on Retroid and AYN, plain letters on Anbernic) when unset. A saved choice wins.
    #[serde(default, deserialize_with = "lenient")]
    pub prompts: crate::button_prompts::PromptStyle,
    /// Settings > Controls → Buttons → Game buttons (Android): where a handheld's own pad has its A in games
    /// (`pad::android::GameButtons`); Auto (the pad's identity) when unset.
    #[serde(default, deserialize_with = "lenient")]
    pub game_buttons: crate::pad::android::GameButtons,
    /// Settings > Look → Theme (`palette::Colours`, shared across Barlow and Retro); Cocoa when unset.
    #[serde(default, deserialize_with = "lenient")]
    pub colours: crate::palette::Colours,
    /// Settings > Look → Theme: slug of an active custom theme from `<data>/themes/` (`custom_theme`);
    /// unset when using a built-in `Colours` set (older versions ignore this field and use `colours`).
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    pub custom_theme: Option<String>,
    /// Settings > Look → Style: Barlow or Retro (`font_style`, `retro`); Barlow when unset, wrong
    /// or from before it.
    #[serde(default, deserialize_with = "lenient")]
    pub font: crate::font_style::FontStyle,
    /// Read, never written: legacy separate Retro theme key, migrated into `colours` on load when `font` is Retro.
    #[serde(default, deserialize_with = "lenient", skip_serializing)]
    pub retro_colours: Option<crate::palette::Colours>,
    /// The Retro style's letters (`font_style::RetroLetters`), the Style row's "Retro" or "Retro Pixelify"; Departure Mono
    /// when unset, also for whoever had Retro on before the choice (0.3.2).
    #[serde(default, deserialize_with = "lenient")]
    pub retro_letters: crate::font_style::RetroLetters,
    /// Settings → Look → Cozy extras → GBA console. Only the hardware picture changes.
    #[serde(default, deserialize_with = "lenient")]
    pub gba_model: crate::system_art::GbaModel,
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "crate::room_props::Pet::is_cat")]
    pub companion: crate::room_props::Pet,
    /// Settings → Look → Cozy extras → Played games on TV (`look_settings::TvPlayed`): saved spot by default; only Playing is written.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "crate::look_settings::TvPlayed::is_saved")]
    pub tv_played: crate::look_settings::TvPlayed,
    /// The console page's colour per console (Left/Right there): picture id → colour id, e.g. `gba` → `pink`. A console not
    /// in the list, or a colour this version does not know, stays as it was first made.
    #[serde(default, deserialize_with = "lenient")]
    pub console_colours: std::collections::BTreeMap<String, String>,
    /// Settings → Look → Cozy extras: the name of a console sold under regional names, pair → name id (`region_pairs`),
    /// e.g. `megadrive` → `genesis`. A pair not in the list has the name of the device's language and time zone.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub console_names: std::collections::BTreeMap<String, String>,
    /// Settings > Look > Motion; Full when unset.
    #[serde(default, deserialize_with = "lenient")]
    pub motion: Motion,
    /// Settings > Screen frames; Off when unset (the start setting since 2026-10-23, also for a settings.json from before it).
    #[serde(default, deserialize_with = "lenient")]
    pub frames: Frames,
    /// The version of pocket-ui whose "New in this version" cards were shown (or that ran the first start); unset on
    /// a device set up before the cards existed, which counts as `features::BASELINE` (`features::due`).
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    pub seen_version: Option<String>,
    /// Feature cards put off with "Later" (`features::Feature::id`); Settings → Tour counts them.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "Vec::is_empty")]
    pub tour_later: Vec<String>,
    /// Settings → Language (`crate::i18n`); unset until chosen, which follows the system's language
    /// (`Lang::system_default`).
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    pub language: Option<crate::i18n::Lang>,
    /// Settings > Games > Box art & downloads > Game pictures: "Box art only" instead of "Box art and screenshots". Kept as the
    /// opposite so that unset (a new device, a settings.json from before it) shows the screenshots and title
    /// screens too, as the same background download that fetches the box art brings them.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "std::ops::Not::not")]
    pub box_art_only: bool,
    /// Settings > Games > Box art & downloads > Pictures: "Off", nothing is downloaded by itself (`Art::Off`, which also means box
    /// art only). Written only with `box_art_only`, so a settings.json from before it downloads as it always did.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "std::ops::Not::not")]
    pub art_off: bool,
    /// Settings > Games > Box art & downloads > ScreenScraper: real spines, box backs and labels from ScreenScraper.fr
    /// after the box art (`screenscraper`, docs/SCREENSCRAPER.md). Off when unset (and not written then).
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "std::ops::Not::not")]
    pub screenscraper: bool,
    /// Settings > Games > Box art & downloads > ScreenScraper > Real manuals: Off hides the Details row "Manual" and
    /// fetches none (`app_manual`). On when unset (and not written then).
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "std::ops::Not::not")]
    pub screenscraper_no_manuals: bool,
    /// The three rows under ScreenScraper (`screenscraper::Show`, `Settings::screenscraper_show`): Real spines and Real
    /// labels On, Real box backs Off when unset, so `false` is the usual for all three (and nothing is written then).
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "std::ops::Not::not")]
    pub screenscraper_no_spines: bool,
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "std::ops::Not::not")]
    pub screenscraper_no_labels: bool,
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "std::ops::Not::not")]
    pub screenscraper_backs: bool,
    /// Settings → Look → Text size; Normal when unset (and not written then), on every handheld since its type is the
    /// Brick's millimetres everywhere (`type_scale::density_for`). A saved "medium" (removed 05.12.2026) reads as Large.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "is_normal")]
    pub text_size: TextSize,
    /// Settings → Playing → Over the game: what pocket-core draws over every game that has no choice of its own in
    /// Options (`over_game`). Off when unset (and not written then).
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "is_off")]
    pub over_game: crate::over_game::Level,
    /// Settings → Look → Game start animation, once chosen; unset follows the look (`Animations::default_for`).
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    pub animations: Option<Animations>,
    /// The "Launch animation" switch of 0.1.2 and the first 0.1.3 builds, kept as its opposite; no longer written. Read
    /// once: a player who had turned it off gets Quick (`Settings::animations_or_default`).
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "std::ops::Not::not")]
    pub no_launch_animation: bool,
    /// Easy showed its one line about an open case ("Open means your moment is waiting"): once ever, never again.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "std::ops::Not::not")]
    pub open_case_told: bool,
    /// "Your year on pocket-ui" said once that the year's cards are ready (a toast on Home, `app_year`): the year it said
    /// so for, so it never comes twice in one window.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "is_zero_i32")]
    pub year_told: i32,
    /// The cozy extras (Settings → Look → Cozy extras and their rows elsewhere): the switches changed from their start (`cozy_extras`); left out while none
    /// is, and each at its start when unset, so a settings.json from before them keeps every extra as it was.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "crate::cozy_extras::Extras::is_default")]
    pub extras: crate::cozy_extras::Extras,
    /// Settings › Screen & sound › TV dock mode (`dock_mode::DockConfig`): non-destructive TV profile overlay.
    /// Left out while at defaults so older settings.json files stay byte-compatible.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "crate::dock_mode::DockConfig::is_default")]
    pub dock: crate::dock_mode::DockConfig,
    /// Pocket Media (`pocket_media`): whether it is there, and which of two folders the player chose. All that Home needs to
    /// know of it; left out of settings.json until something is set.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "MediaSettings::is_default")]
    pub pocket_media: MediaSettings,
    /// Pocket TV screensaver (`pocket_tv`): Off by default and omitted from settings.json until changed.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "crate::pocket_tv::PocketTvConfig::is_default")]
    pub pocket_tv: crate::pocket_tv::PocketTvConfig,
    /// Never written: the file said one of the looks that went with 0.4 (Minimal, Cards), which `Theme` reads as
    /// Split. pocket-ui says so once at the start and saves, so the file says "split" from then on (`retired_look`).
    #[serde(skip)]
    pub retired_look: bool,
    /// Never written: neither the file nor its backup could be read, so every setting is back at its
    /// start value. pocket-ui says so once at the start (`DAMAGED_NOTE`) instead of looking as if nothing happened.
    #[serde(skip)]
    pub damaged: bool,
}

/// The looks 0.4 took out, by their settings.json names. A file that still says one is read as Split (the serde
/// aliases on `Theme::Split`): like them a look without cases to watch, so the animations stay quick
/// (`Animations::default_for`), where the lenient read alone would have fallen back to the Shelf and its Cozy launch.
pub const RETIRED_LOOKS: [&str; 2] = ["minimal", "cards"];

/// The one line said at the first start after a retired look became Split.
pub const DAMAGED_NOTE: &str = "Couldn't read your settings file, so pocket-ui loaded defaults. Your games and saves are untouched.";
pub const RETIRED_LOOK_NOTE: &str = "Minimal and Cards were retired, so your shelf switched to Split. Change it in Settings › Look › Layout.";

/// Whether the settings file (or its backup, which `load` falls back to) still names a retired look.
fn retired_look(path: &Path) -> bool {
    #[derive(serde::Deserialize)]
    struct Only {
        theme: Option<serde_json::Value>,
    }
    let says = |p: &Path| {
        std::fs::read(p).ok().and_then(|b| serde_json::from_slice::<Only>(&b).ok()).map(|o| o.theme.as_ref().and_then(|t| t.as_str()).is_some_and(|t| RETIRED_LOOKS.contains(&t)))
    };
    says(path).or_else(|| says(&fsutil::backup_path(path))).unwrap_or(false)
}

fn is_off(l: &crate::over_game::Level) -> bool {
    *l == crate::over_game::Level::Off
}

fn is_by_console(o: &ShelfOrder) -> bool {
    *o == ShelfOrder::Console
}

impl Settings {
    /// Which of ScreenScraper's pictures are shown (the rows under ScreenScraper).
    pub fn screenscraper_show(&self) -> crate::screenscraper::Show {
        crate::screenscraper::Show { spines: !self.screenscraper_no_spines, labels: !self.screenscraper_no_labels, backs: self.screenscraper_backs, manuals: !self.screenscraper_no_manuals }
    }
}

/// The device's own size is not written (`TextSize::default`), so a settings.json carries only a choice: on the RG
/// Rotate, whose own size is Large, a chosen Normal is written and stays Normal after a restart.
fn is_normal(t: &TextSize) -> bool {
    *t == TextSize::default()
}

pub const FILE: &str = "settings.json";

impl Settings {
    /// The player's choice: Quick for one who had turned the launch animation off in an earlier build.
    pub fn animations_chosen(&self) -> Option<Animations> {
        self.animations.or(self.no_launch_animation.then_some(Animations::Quick))
    }

    /// The animations in use: the choice, else the look's own (`Animations::default_for`).
    pub fn animations_or_default(&self) -> Animations {
        self.animations_chosen().unwrap_or_else(|| Animations::default_for(self.theme))
    }

    /// The saved settings. A file that is there but unreadable (0 bytes, cut off) is replaced by its last good
    /// copy (`settings.json.bak`); with none, the setup is still counted as done, because the file is only
    /// ever written after it ran. Either way it's said on stderr. Something else with the name (`fsutil::never_saved`) is no such
    /// file: the first start didn't get to its end, and asks again.
    ///
    /// When the card gives no answer about the file, what is loaded is only to show: from then on [`save`](Self::save)
    /// writes nothing in this folder until pocket-ui starts again, whoever reads the settings meanwhile. The app saves all
    /// its settings at once, so one switch would replace every other choice with a start value. A first start that a folder
    /// of that name stopped is not held: it can end as soon as the folder is gone.
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join(FILE);
        let first_start_open = fsutil::never_saved(&path);
        let kept = fsutil::read_kept(&path);
        let missing = kept == fsutil::Kept::Missing;
        let saved = match kept {
            fsutil::Kept::Good(s) | fsutil::Kept::Restored(s) => Some(s),
            fsutil::Kept::Missing | fsutil::Kept::Damaged => None,
            fsutil::Kept::Unclear(shown) => {
                // The welcome had saved a choice, and something that is no file took the name before the first start ended: the
                // card did answer, and the copy is all there is. While it is in the way each save is refused anyway.
                let welcome_open = std::fs::metadata(&path).is_ok_and(|m| !m.is_file()) && shown.as_ref().is_some_and(|s: &Settings| !s.onboarded);
                if !first_start_open && !welcome_open {
                    hold_saves(data_dir);
                }
                shown
            }
        };
        saved.map(|mut s: Settings| {
            if std::mem::take(&mut s.big_shelf) {
                s.theme = Theme::Big;
            } else {
                s.retired_look = s.theme == Theme::Split && retired_look(&path);
            }
            if let Some(legacy) = s.retro_colours.take() {
                s.colours = crate::palette::Colours::resolve_saved(s.font, Some(s.colours), Some(legacy));
            }
            s
        }).unwrap_or_else(|| {
            let mut s = Settings::default();
            if first_start_open {
                eprintln!("settings: {} is no file, and none was saved before; the first start isn't done", path.display());
            } else if !missing {
                eprintln!(
                    "settings: {} can't be used and has no backup; starting from the defaults, without the first-start setup",
                    path.display()
                );
                s.onboarded = true;
                s.damaged = true;
            }
            s
        })
    }

    /// Strictly loads `settings.json` directly without ever falling back to `settings.json.bak` or
    /// default values. Returns `Ok(None)` when `settings.json` does not exist on disk, `Ok(Some(_))`
    /// when it was read and parsed cleanly, and `Err(_)` on any I/O or JSON error.
    pub fn load_strict(data_dir: &Path) -> Result<Option<Self>, String> {
        let path = data_dir.join(FILE);
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("Could not read {FILE}: {e}")),
        };
        let val: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|e| format!("Could not parse {FILE}: {e}"))?;
        if !val.is_object() {
            return Err(format!("{FILE} must be a JSON object"));
        }
        let mut s: Settings =
            serde_json::from_slice(&bytes).map_err(|e| format!("Could not parse {FILE}: {e}"))?;
        if std::mem::take(&mut s.big_shelf) {
            s.theme = Theme::Big;
        } else {
            s.retired_look = s.theme == Theme::Split
                && val
                    .get("theme")
                    .and_then(|t| t.as_str())
                    .is_some_and(|t| RETIRED_LOOKS.contains(&t));
        }
        if let Some(legacy) = s.retro_colours.take() {
            s.colours = crate::palette::Colours::resolve_saved(s.font, Some(s.colours), Some(legacy));
        }
        Ok(Some(s))
    }

    /// Whether they are on the card now. Never after a start that couldn't read them ([`load`](Self::load)): the player hears
    /// of it as of any refused save. A damaged file is kept beside the new one first; while the card gives no answer about what is
    /// there, nothing is written over it.
    pub fn save(&self, data_dir: &Path) -> bool {
        let path = data_dir.join(FILE);
        if saves_held(data_dir) {
            fsutil::refuse_unread(&path);
            return false;
        }
        match fsutil::read_kept::<Settings>(&path) {
            fsutil::Kept::Good(_) | fsutil::Kept::Missing => {}
            fsutil::Kept::Restored(_) | fsutil::Kept::Damaged => {
                if fsutil::keep_damaged::<Settings>(&path).is_err() {
                    return false;
                }
            }
            fsutil::Kept::Unclear(_) => {
                fsutil::refuse_unread(&path);
                return false;
            }
        }
        self.replace(data_dir)
    }

    /// [`save`](Self::save) over whatever is there, for a reset the player asked for (`backup::reset`): its backup and the
    /// bytes it holds are the way back. The hold on the other saves stays, the app still has the settings it couldn't read.
    pub(crate) fn replace(&self, data_dir: &Path) -> bool {
        match fsutil::write_json(&data_dir.join(FILE), self) {
            Ok(()) => true,
            Err(e) => {
                eprintln!("settings: can't save {FILE}: {e}");
                false
            }
        }
    }
}

/// The data folders whose settings.json the card gave no answer about when it was loaded in this run.
static HELD: std::sync::Mutex<Vec<std::path::PathBuf>> = std::sync::Mutex::new(Vec::new());

fn hold_saves(data_dir: &Path) {
    let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    if !held.iter().any(|d| d == data_dir) {
        eprintln!("settings: {} can't be read now; nothing is saved over it until the next start", data_dir.join(FILE).display());
        held.push(data_dir.to_path_buf());
    }
}

fn saves_held(data_dir: &Path) -> bool {
    HELD.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|d| d == data_dir)
}

/// Tests: what a new start of pocket-ui forgets.
#[cfg(test)]
pub(crate) fn next_start(data_dir: &Path) {
    HELD.lock().unwrap_or_else(|e| e.into_inner()).retain(|d| d != data_dir);
}

/// Settings → Screen frames as saved, for the Options of a game (`options::GameSettings::load`, in pocket-ui and in
/// pocket-core). Only the one field is read; a missing or damaged file is the start setting.
pub fn frames(data_dir: &Path) -> Frames {
    #[derive(serde::Deserialize, Default)]
    struct Only {
        #[serde(default, deserialize_with = "lenient")]
        frames: Frames,
    }
    std::fs::read(data_dir.join(FILE)).ok().and_then(|b| serde_json::from_slice::<Only>(&b).ok()).unwrap_or_default().frames
}

/// Settings → Games → RomM → Sync Continue states as saved, for the Continue sync on its worker (`romm_states`): only the
/// one field is read. A missing or damaged file is On, as a new device is (its last good copy first, as `load` does).
pub fn romm_states(data_dir: &Path) -> bool {
    #[derive(serde::Deserialize, Default)]
    struct Only {
        #[serde(default, deserialize_with = "lenient")]
        romm_states_off: bool,
    }
    !fsutil::read_json_or_backup::<Only>(&data_dir.join(FILE)).unwrap_or_default().romm_states_off
}

/// Settings → Playing → Over the game as saved, for the Options of a game (`options::GameSettings::load`, in pocket-ui
/// and in pocket-core). Only the one field is read; a missing or damaged file is Off.
pub fn over_game(data_dir: &Path) -> crate::over_game::Level {
    #[derive(serde::Deserialize, Default)]
    struct Only {
        #[serde(default, deserialize_with = "lenient")]
        over_game: crate::over_game::Level,
    }
    std::fs::read(data_dir.join(FILE)).ok().and_then(|b| serde_json::from_slice::<Only>(&b).ok()).unwrap_or_default().over_game
}

/// Settings > Games > Box art & downloads > Pictures: what pocket-ui fetches from the libretro thumbnail collection by itself.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Art {
    /// Box art only.
    BoxArt,
    /// Box art, screenshots and title screens: the start setting.
    #[default]
    Pictures,
    /// Nothing by itself. The Cover art row still looks up box art when asked.
    Off,
}

impl Art {
    /// In the order of the row's choices.
    pub const ALL: [Art; 3] = [Art::BoxArt, Art::Pictures, Art::Off];

    pub fn label(self) -> &'static str {
        match self {
            Art::BoxArt => "Box art",
            Art::Pictures => "Box art and screenshots",
            Art::Off => "Off",
        }
    }

    /// From the two saved flags (`Off` wins over `box_art_only`).
    pub fn from_flags(box_art_only: bool, off: bool) -> Art {
        if off {
            Art::Off
        } else if box_art_only {
            Art::BoxArt
        } else {
            Art::Pictures
        }
    }

    /// (`box_art_only`, `art_off`) as saved.
    pub fn flags(self) -> (bool, bool) {
        (self != Art::Pictures, self == Art::Off)
    }

    /// The next choice in `ALL`, wrapping.
    pub fn next(self) -> Art {
        Art::ALL[(Art::ALL.iter().position(|a| *a == self).unwrap_or(0) + 1) % Art::ALL.len()]
    }

    /// The previous choice in `ALL`, wrapping.
    pub fn prev(self) -> Art {
        Art::ALL[(Art::ALL.iter().position(|a| *a == self).unwrap_or(0) + Art::ALL.len() - 1) % Art::ALL.len()]
    }
}

/// Whether the screenshots and title screens beside the box art are on (Settings → Games → Box art & downloads → Game pictures), as
/// saved; on when unset. For the web companion, which reads only this field.
pub fn game_pictures(data_dir: &Path) -> bool {
    #[derive(serde::Deserialize, Default)]
    struct Only {
        #[serde(default, deserialize_with = "lenient")]
        box_art_only: bool,
    }
    !std::fs::read(data_dir.join(FILE)).ok().and_then(|b| serde_json::from_slice::<Only>(&b).ok()).unwrap_or_default().box_art_only
}

/// Settings → Look → Text size as saved, Normal (`TextSize::default`, every handheld) when unset or unreadable; for safe
/// mode, which reads only the fields it needs.
pub fn text_size(data_dir: &Path) -> TextSize {
    #[derive(serde::Deserialize, Default)]
    struct Only {
        #[serde(default, deserialize_with = "lenient")]
        text_size: TextSize,
    }
    std::fs::read(data_dir.join(FILE)).ok().and_then(|b| serde_json::from_slice::<Only>(&b).ok()).unwrap_or_default().text_size
}

/// Settings → Language as saved, or the system's when none was chosen; for pocket-core and safe mode, which read only
/// this field.
pub fn language(data_dir: &Path) -> crate::i18n::Lang {
    #[derive(serde::Deserialize, Default)]
    struct Only {
        #[serde(default, deserialize_with = "lenient")]
        language: Option<crate::i18n::Lang>,
    }
    std::fs::read(data_dir.join(FILE))
        .ok()
        .and_then(|b| serde_json::from_slice::<Only>(&b).ok())
        .unwrap_or_default()
        .language
        .unwrap_or_else(crate::i18n::Lang::system_default)
}

/// Settings → Screen & sound → Mono audio alone (pocket-core and Android's player read it on start and reload):
/// Off when the file or the field is missing or unreadable.
pub fn mono_audio(data_dir: &Path) -> bool {
    #[derive(serde::Deserialize, Default)]
    struct Only {
        #[serde(default, deserialize_with = "lenient")]
        mono_audio: bool,
    }
    std::fs::read(data_dir.join(FILE)).ok().and_then(|b| serde_json::from_slice::<Only>(&b).ok()).unwrap_or_default().mono_audio
}

/// Settings → Screen & sound → Clock alone (pocket-core reads it on start for the time in its pause menu's pill): 24 hours when
/// the file or the field is missing or unreadable.
pub fn clock_format(data_dir: &Path) -> crate::status_corner::ClockFormat {
    #[derive(serde::Deserialize, Default)]
    struct Only {
        #[serde(default, deserialize_with = "lenient")]
        clock: crate::status_corner::ClockFormat,
    }
    std::fs::read(data_dir.join(FILE)).ok().and_then(|b| serde_json::from_slice::<Only>(&b).ok()).unwrap_or_default().clock
}

/// Settings → Screen & sound → Headphone pause alone (pocket-core and Android's player read it on start and reload):
/// On when the file or the field is missing or unreadable.
pub fn headphone_pause(data_dir: &Path) -> bool {
    #[derive(serde::Deserialize, Default)]
    struct Only {
        #[serde(default, deserialize_with = "lenient")]
        headphone_pause_off: bool,
    }
    !std::fs::read(data_dir.join(FILE)).ok().and_then(|b| serde_json::from_slice::<Only>(&b).ok()).unwrap_or_default().headphone_pause_off
}

/// Settings → Playing → Console boot screen alone (pocket-core reads it once at a game's start, `boot_screen`): Off when the
/// file or the field is missing or unreadable.
pub fn boot_screen(data_dir: &Path) -> bool {
    #[derive(serde::Deserialize, Default)]
    struct Only {
        #[serde(default, deserialize_with = "lenient")]
        boot_screen: bool,
    }
    std::fs::read(data_dir.join(FILE)).ok().and_then(|b| serde_json::from_slice::<Only>(&b).ok()).unwrap_or_default().boot_screen
}

/// Settings → System → Cartridge mode alone: the start reads it before the settings, to know whether its game list must
/// come from the folders rather than the cache (`cartridge`). Off when the file or the field is missing or unreadable.
pub fn cartridge(data_dir: &Path) -> bool {
    #[derive(serde::Deserialize, Default)]
    struct Only {
        #[serde(default, deserialize_with = "lenient")]
        cartridge: bool,
    }
    // The backup too, as `Settings::load` reads it: the cache decision and the app agree.
    fsutil::read_json_or_backup::<Only>(&data_dir.join(FILE)).unwrap_or_default().cartridge
}

/// Launch-time settings read in a single `settings.json` pass by `pocket-core` (language, look style, boot screen,
/// mono audio, clock format, headphone pause), replacing six separate disk reads and JSON parses at game start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchConfig {
    pub language: crate::i18n::Lang,
    pub font: crate::font_style::FontStyle,
    pub colours: crate::palette::Colours,
    pub retro_letters: crate::font_style::RetroLetters,
    pub boot_screen: bool,
    pub mono_audio: bool,
    pub clock_format: crate::status_corner::ClockFormat,
    pub headphone_pause: bool,
}

impl LaunchConfig {
    /// Parses `settings.json` bytes once, with lenient per-field defaults matching the individual accessors.
    pub fn from_bytes(bytes: &[u8]) -> Self {
        #[derive(serde::Deserialize, Default)]
        struct Raw {
            #[serde(default, deserialize_with = "lenient")]
            language: Option<crate::i18n::Lang>,
            #[serde(default, deserialize_with = "lenient")]
            font: crate::font_style::FontStyle,
            #[serde(default, deserialize_with = "lenient")]
            colours: Option<crate::palette::Colours>,
            #[serde(default, deserialize_with = "lenient")]
            retro_colours: Option<crate::palette::Colours>,
            #[serde(default, deserialize_with = "lenient")]
            retro_letters: crate::font_style::RetroLetters,
            #[serde(default, deserialize_with = "lenient")]
            boot_screen: bool,
            #[serde(default, deserialize_with = "lenient")]
            mono_audio: bool,
            #[serde(default, deserialize_with = "lenient")]
            clock: crate::status_corner::ClockFormat,
            #[serde(default, deserialize_with = "lenient")]
            headphone_pause_off: bool,
        }
        let raw = serde_json::from_slice::<Raw>(bytes).unwrap_or_default();
        let colours = crate::palette::Colours::resolve_saved(raw.font, raw.colours, raw.retro_colours);
        Self {
            language: raw.language.unwrap_or_else(crate::i18n::Lang::system_default),
            font: raw.font,
            colours,
            retro_letters: raw.retro_letters,
            boot_screen: raw.boot_screen,
            mono_audio: raw.mono_audio,
            clock_format: raw.clock,
            headphone_pause: !raw.headphone_pause_off,
        }
    }

    /// Loads `settings.json` once from `data_dir`. Missing or unreadable files fall back to defaults.
    pub fn load(data_dir: &Path) -> Self {
        Self::load_with(data_dir, |p| std::fs::read(p))
    }

    fn load_with(data_dir: &Path, read: impl FnOnce(&Path) -> std::io::Result<Vec<u8>>) -> Self {
        match read(&data_dir.join(FILE)) {
            Ok(bytes) => Self::from_bytes(&bytes),
            Err(_) => Self::from_bytes(b"{}"),
        }
    }
}

/// Settings → Look → Style, active theme and Retro letters alone (pocket-core's overlays paint with them, `retro`):
/// read once at a game's start; Barlow, Cocoa and Departure Mono when the file or a field is missing.
pub fn style(data_dir: &Path) -> (crate::font_style::FontStyle, crate::palette::Colours, crate::font_style::RetroLetters) {
    let c = LaunchConfig::load(data_dir);
    (c.font, c.colours, c.retro_letters)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    fn dir(name: &str) -> crate::testutil::TestDir {
        TestDir::new(&format!("settings-{name}"))
    }

    fn chosen() -> Settings {
        Settings {
            theme: Theme::Cabinet,
            shelf_order: ShelfOrder::Series,
            onboarded: true,
            first_game_tip: Some(crate::shelf::FirstGameTip::Status),
            update_url: Some("https://example.test/update.json".into()),
            update_channel: crate::update_channel::UpdateChannel::Beta,
            store_url: Some("file:///store/catalog.json".into()),
            hidden_systems: vec!["ports".into(), "pico-8".into()],
            streaming_on_home: true,
            favourites_first: true,
            appearance: Appearance::Light,
            on_start: crate::on_start::OnStart::Continue,
            forget_where_quit: true,
            where_was_i: true,
            zoom_in_pause: true,
            lived_in: true,
            boot_screen: true,
            cartridge: true,
            moment_photos: true,
            moment_in_play: true,
            second_screen_off: true,
            second_screen_external: true,
            second_screen_achievements: true,
            second_screen_box: true,
            lower_play: crate::lower_deck::LowerPlayMode::ManualNotes,
            mono_audio: true,
            romm_states_off: true,
            clock: crate::status_corner::ClockFormat::H12,
            headphone_pause_off: true,
            big_shelf: false,
            button_layout: crate::button_layout::ButtonLayout::Xbox,
            prompts: crate::button_prompts::PromptStyle::PlayStation,
            colours: crate::palette::Colours::GreyBrick,
            custom_theme: None,
            font: crate::font_style::FontStyle::Barlow,
            retro_colours: None,
            retro_letters: crate::font_style::RetroLetters::Pixelify,
            gba_model: crate::system_art::GbaModel::Sp,
            companion: crate::room_props::Pet::Maltese,
            tv_played: crate::look_settings::TvPlayed::Playing,
            console_colours: [("gba".to_string(), "pink".to_string())].into(),
            console_names: [("megadrive".to_string(), "genesis".to_string())].into(),
            motion: Motion::Reduced,
            frames: Frames::Every,
            seen_version: Some("0.2.0".into()),
            tour_later: vec!["pixel_path".into()],
            language: Some(crate::i18n::Lang::De),
            box_art_only: true,
            art_off: false,
            screenscraper: true,
            screenscraper_no_manuals: true,
            screenscraper_no_spines: false,
            screenscraper_no_labels: true,
            screenscraper_backs: true,
            text_size: TextSize::Large,
            over_game: crate::over_game::Level::Sensors,
            animations: Some(Animations::Quick),
            no_launch_animation: false,
            open_case_told: true,
            year_told: 2026,
            extras: crate::cozy_extras::Extras { cabinet_tv: false, ..Default::default() },
            dock: crate::dock_mode::DockConfig::default(),
            pocket_media: MediaSettings { on: true, videos: Some("videos".into()), music: None, resume_after_sleep: true },
            pocket_tv: crate::pocket_tv::PocketTvConfig {
                mode: crate::pocket_tv::Mode::Always,
                delay_secs: 300,
                pool: crate::pocket_tv::Pool::Unplayed,
                interval_secs: 30,
                battery_cap_mins: 15,
                live_demos: false,
            },
            game_buttons: crate::pad::android::GameButtons::Nintendo,
            seasons: crate::seasons::Mode::On,
            retired_look: false,
            damaged: false,
        }
    }

    #[test]
    fn retired_optional_settings_keep_the_shelf_and_save_choices() {
        let d = dir("retired-settings");
        std::fs::write(d.join(FILE), r#"{"onboarded":true,"second_screen_off":false,"forget_where_quit":true,"extras":{"idle_slideshow":true,"pause_memory_card":true,"case_stickers":false}}"#).unwrap();
        let loaded = Settings::load(&d);
        assert!(loaded.onboarded && loaded.forget_where_quit);
        assert!(!loaded.extras.case_stickers);
        loaded.save(&d);
        let json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(d.join(FILE)).unwrap()).unwrap();
        assert!(json.get("second_screen_off").is_none());
        assert!(json["extras"].get("idle_slideshow").is_none());
        assert!(json["extras"].get("pause_memory_card").is_none());
        assert!(Settings::load(&d).forget_where_quit);
    }

    #[test]
    fn rounded_migrates_to_barlow_and_keeps_the_players_choices() {
        let d = dir("rounded-migration");
        std::fs::write(d.join(FILE), r#"{"font":"rounded","onboarded":true,"text_size":"large"}"#).unwrap();
        let loaded = Settings::load(&d);
        assert_eq!(loaded.font, crate::font_style::FontStyle::Barlow);
        assert!(loaded.onboarded);
        assert_eq!(loaded.text_size, TextSize::Large);
        assert_eq!(style(&d).0, crate::font_style::FontStyle::Barlow);
        loaded.save(&d);
        let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(d.join(FILE)).unwrap()).unwrap();
        assert_eq!(saved["font"], "barlow");
        assert_eq!(Settings::load(&d).font, crate::font_style::FontStyle::Barlow);
    }

    #[test]
    fn the_button_symbols_are_kept_and_the_devices_when_unset_or_wrong() {
        use crate::button_prompts::PromptStyle;
        let d = dir("prompts");
        let device = crate::device::current().prompt_style();
        std::fs::write(d.join(FILE), br#"{"theme": "cabinet"}"#).unwrap();
        assert_eq!(Settings::load(&d).prompts, device, "a settings.json from before them");
        std::fs::write(d.join(FILE), br#"{"theme": "cabinet", "prompts": "sega"}"#).unwrap();
        let s = Settings::load(&d);
        assert_eq!((s.prompts, s.theme), (device, Theme::Cabinet), "a wrong value costs nothing else");
        chosen().save(&d);
        assert_eq!(Settings::load(&d).prompts, PromptStyle::PlayStation);
        assert!(std::fs::read_to_string(d.join(FILE)).unwrap().contains(r#""prompts": "playstation""#));
    }

    /// Settings → Games → RomM → Sync Continue states: On for a new device and every settings.json from before it, Off kept
    /// through a save and a load, and the Continue sync's own read (`romm_states`, on its worker) says the same.
    #[test]
    fn sync_continue_states_is_on_unless_switched_off_and_survives_a_save() {
        let d = dir("romm-states");
        assert!(romm_states(&d), "no settings.json: On");
        std::fs::write(d.join(FILE), br#"{"theme": "cabinet", "onboarded": true}"#).unwrap();
        assert!(!Settings::load(&d).romm_states_off);
        assert!(romm_states(&d), "a settings.json from before the switch: On");
        std::fs::write(d.join(FILE), br#"{"onboarded": true, "romm_states_off": "yes"}"#).unwrap();
        assert!(romm_states(&d) && Settings::load(&d).onboarded, "a wrong value is On and costs nothing else");
        chosen().save(&d);
        assert!(Settings::load(&d).romm_states_off);
        assert!(!romm_states(&d), "Off after a save and a load");
        assert!(std::fs::read_to_string(d.join(FILE)).unwrap().contains(r#""romm_states_off": true"#));
        Settings { romm_states_off: false, ..chosen() }.save(&d);
        assert!(romm_states(&d), "On again");
        assert!(!std::fs::read_to_string(d.join(FILE)).unwrap().contains("romm_states_off"), "only Off is written");
    }

    #[test]
    fn the_colours_are_kept_and_cocoa_when_unset_or_wrong() {
        use crate::palette::Colours;
        let d = dir("colours");
        std::fs::write(d.join(FILE), br#"{"theme": "cabinet"}"#).unwrap();
        assert_eq!(Settings::load(&d).colours, Colours::Cocoa, "a settings.json from before them");
        std::fs::write(d.join(FILE), br#"{"theme": "cabinet", "colours": "purple"}"#).unwrap();
        let s = Settings::load(&d);
        assert_eq!((s.colours, s.theme), (Colours::Cocoa, Theme::Cabinet), "a wrong value costs nothing else");
        chosen().save(&d);
        assert_eq!(Settings::load(&d).colours, Colours::GreyBrick);
        let written = std::fs::read_to_string(d.join(FILE)).unwrap();
        assert!(written.contains(r#""colours": "grey-brick""#));
        assert!(!written.contains("retro_colours"), "legacy retro_colours is no longer written");
    }

    #[test]
    fn legacy_settings_colours_and_retro_colours_migrate_cleanly() {
        use crate::font_style::{FontStyle, RetroLetters};
        use crate::palette::Colours;
        let d = dir("colours-migration");

        // Legacy Barlow default ("warm") maps to Cocoa without breaking anything else.
        std::fs::write(d.join(FILE), br#"{"font": "barlow", "colours": "warm", "retro_colours": "pea", "theme": "cabinet"}"#).unwrap();
        let s = Settings::load(&d);
        assert_eq!((s.font, s.colours, s.theme), (FontStyle::Barlow, Colours::Cocoa, Theme::Cabinet));
        assert_eq!(style(&d), (FontStyle::Barlow, Colours::Cocoa, RetroLetters::Departure));

        // Legacy Barlow with a chosen colour theme keeps that theme even if an old retro_colours key sits beside it.
        std::fs::write(d.join(FILE), br#"{"font": "barlow", "colours": "indigo-cube", "retro_colours": "cocoa"}"#).unwrap();
        let s = Settings::load(&d);
        assert_eq!((s.font, s.colours), (FontStyle::Barlow, Colours::IndigoCube));
        assert_eq!(style(&d), (FontStyle::Barlow, Colours::IndigoCube, RetroLetters::Departure));

        // Legacy Retro with "colours": "warm" and "retro_colours": "pea" preserves Pea on upgrade.
        std::fs::write(d.join(FILE), br#"{"font": "retro", "colours": "warm", "retro_colours": "pea"}"#).unwrap();
        let s = Settings::load(&d);
        assert_eq!((s.font, s.colours), (FontStyle::Retro, Colours::Pea));
        assert_eq!(style(&d), (FontStyle::Retro, Colours::Pea, RetroLetters::Departure));

        // Legacy Retro with "colours": "indigo-cube" and "retro_colours": "cocoa" preserves what Retro showed (Cocoa).
        std::fs::write(d.join(FILE), br#"{"font": "retro", "colours": "indigo-cube", "retro_colours": "cocoa"}"#).unwrap();
        let s = Settings::load(&d);
        assert_eq!((s.font, s.colours), (FontStyle::Retro, Colours::Cocoa));

        // Saving writes the unified "colours" key only; reloading in Retro reads "colours" directly.
        Settings { font: FontStyle::Retro, colours: Colours::IndigoCube, ..chosen() }.save(&d);
        let written = std::fs::read_to_string(d.join(FILE)).unwrap();
        assert!(written.contains(r#""colours": "indigo-cube""#), "{written}");
        assert!(!written.contains("retro_colours"), "{written}");
        let reloaded = Settings::load(&d);
        assert_eq!((reloaded.font, reloaded.colours), (FontStyle::Retro, Colours::IndigoCube));
        assert_eq!(style(&d), (FontStyle::Retro, Colours::IndigoCube, RetroLetters::Pixelify));

        // Corrupt legacy retro_colours falls back to valid colours rather than losing the player's theme.
        std::fs::write(d.join(FILE), br#"{"font": "retro", "colours": "firefly", "retro_colours": "bogus"}"#).unwrap();
        let s = Settings::load(&d);
        assert_eq!((s.font, s.colours), (FontStyle::Retro, Colours::Firefly));
        assert_eq!(style(&d), (FontStyle::Retro, Colours::Firefly, RetroLetters::Departure));
    }

    #[test]
    fn cozy_extras_are_all_on_until_switched_off_and_a_switch_survives_a_restart() {
        let d = dir("extras");
        std::fs::write(d.join(FILE), br#"{"theme": "cabinet", "onboarded": true}"#).unwrap();
        assert!(Settings::load(&d).extras.is_default(), "a settings.json from before them");
        chosen().save(&d);
        let back = Settings::load(&d);
        assert!(!back.extras.cabinet_tv && back.extras.case_sounds, "{:?}", back.extras);
        assert!(std::fs::read_to_string(d.join(FILE)).unwrap().contains(r#""cabinet_tv": false"#));
        // A wrong "extras" costs nothing else and leaves them on.
        std::fs::write(d.join(FILE), br#"{"theme": "cabinet", "onboarded": true, "extras": 5}"#).unwrap();
        let s = Settings::load(&d);
        assert!(s.extras.is_default() && s.theme == Theme::Cabinet);
        // All on is not written at all.
        Settings { extras: Default::default(), ..chosen() }.save(&d);
        assert!(!std::fs::read_to_string(d.join(FILE)).unwrap().contains("extras"));
    }

    #[test]
    fn a_gba_from_before_the_model_choice_stays_classic_and_the_sp_choice_survives_restart() {
        use crate::system_art::GbaModel;
        let d = crate::testutil::TestDir::new("gba-model");
        std::fs::write(d.join(FILE), r#"{"onboarded":true}"#).unwrap();
        let mut s = Settings::load(&d);
        assert_eq!(s.gba_model, GbaModel::Advance);
        s.gba_model = GbaModel::Sp;
        s.save(&d);
        assert_eq!(Settings::load(&d).gba_model, GbaModel::Sp);
        // A malformed/future preference must not discard the rest of the player's settings.
        std::fs::write(d.join(FILE), r#"{"gba_model":"future","onboarded":true}"#).unwrap();
        let s = Settings::load(&d);
        assert_eq!(s.gba_model, GbaModel::Advance);
        assert!(s.onboarded);
    }

    #[test]
    fn companion_defaults_to_cat_and_round_trips_every_pet() {
        use crate::room_props::Pet;
        let d = crate::testutil::TestDir::new("companion");
        for json in [r#"{"onboarded":true}"#, r#"{"onboarded":true,"companion":"future"}"#] {
            std::fs::write(d.join(FILE), json).unwrap();
            let saved = Settings::load(&d);
            assert!(saved.onboarded);
            assert_eq!(saved.companion, Pet::Cat);
        }
        let mut settings = Settings::load(&d);
        for (pet, key) in [(Pet::JackRussell, Some("jack_russell")), (Pet::Maltese, Some("maltese")), (Pet::Off, Some("off")), (Pet::Cat, None)] {
            settings.companion = pet;
            settings.save(&d);
            let json: serde_json::Value = serde_json::from_slice(&std::fs::read(d.join(FILE)).unwrap()).unwrap();
            assert_eq!(json.get("companion"), key.map(serde_json::Value::from).as_ref());
            assert_eq!(Settings::load(&d).companion, pet);
        }
    }

    #[test]
    fn tv_played_defaults_to_saved_and_round_trips_playing() {
        use crate::look_settings::TvPlayed;
        let d = crate::testutil::TestDir::new("tv-played");
        std::fs::write(d.join(FILE), r#"{"onboarded":true}"#).unwrap();
        let mut s = Settings::load(&d);
        assert_eq!(s.tv_played, TvPlayed::Saved);
        // Default Saved is omitted from settings.json.
        s.save(&d);
        assert!(!std::fs::read_to_string(d.join(FILE)).unwrap().contains("tv_played"));
        // Playing persists across restarts.
        s.tv_played = TvPlayed::Playing;
        s.save(&d);
        assert!(std::fs::read_to_string(d.join(FILE)).unwrap().contains(r#""tv_played": "playing""#));
        assert_eq!(Settings::load(&d).tv_played, TvPlayed::Playing);
        // Unknown value falls back to Saved without losing other settings.
        std::fs::write(d.join(FILE), r#"{"tv_played":"future","onboarded":true}"#).unwrap();
        let s = Settings::load(&d);
        assert_eq!(s.tv_played, TvPlayed::Saved);
        assert!(s.onboarded);
    }

    #[test]
    fn the_console_colours_are_none_until_chosen_survive_a_restart_and_a_wrong_value_costs_only_them() {
        let d = dir("console-colours");
        std::fs::write(d.join(FILE), r#"{"onboarded":true}"#).unwrap();
        assert!(Settings::load(&d).console_colours.is_empty(), "a settings.json from before the colours");
        Settings { console_colours: [("gbc".to_string(), "dandelion".to_string())].into(), ..chosen() }.save(&d);
        assert_eq!(Settings::load(&d).console_colours, [("gbc".to_string(), "dandelion".to_string())].into());
        // A value of another shape loses the colours, not the rest of the player's settings.
        std::fs::write(d.join(FILE), r#"{"console_colours":["pink"],"onboarded":true}"#).unwrap();
        let s = Settings::load(&d);
        assert!(s.console_colours.is_empty() && s.onboarded);
    }

    #[test]
    fn the_text_size_is_normal_until_chosen_survives_a_restart_and_falls_back_when_unknown() {
        let d = dir("text-size");
        assert_eq!(Settings::load(&d).text_size, TextSize::default(), "a new device: its own size");
        std::fs::write(d.join(FILE), br#"{"theme": "split", "onboarded": true}"#).unwrap();
        assert_eq!(Settings::load(&d).text_size, TextSize::default(), "a settings.json from before it");
        // Both sizes survive a restart; Normal, every device's own, is left out of the file.
        for (size, name) in [(TextSize::Large, "large"), (TextSize::Normal, "normal")] {
            Settings { text_size: size, ..chosen() }.save(&d);
            assert_eq!(Settings::load(&d).text_size, size);
            let written = std::fs::read_to_string(d.join(FILE)).unwrap();
            if size == TextSize::default() {
                assert!(!written.contains("text_size"), "the device's own size is not written");
            } else {
                assert!(written.contains(&format!(r#""text_size": "{name}""#)), "{name} is a choice: written");
            }
        }
        assert_eq!(TextSize::default(), TextSize::Normal, "the unset size is Normal on every handheld");
        // The step between (until 05.12.2026) reads as Large and is written so from then on.
        std::fs::write(d.join(FILE), br#"{"theme": "split", "text_size": "medium"}"#).unwrap();
        assert_eq!(Settings::load(&d).text_size, TextSize::Large, "a saved medium is Large");
        std::fs::write(d.join(FILE), br#"{"theme": "cabinet", "text_size": "huge"}"#).unwrap();
        let s = Settings::load(&d);
        assert_eq!((s.text_size, s.theme), (TextSize::default(), Theme::Cabinet), "a size this version doesn't know is dropped, not the file");
        assert_eq!(TextSize::ALL.map(|t| t.next()), [TextSize::Large, TextSize::Normal]);
        assert_eq!(TextSize::ALL.map(|t| t.previous()), [TextSize::Large, TextSize::Normal]);
        assert_eq!(text_size(&d), TextSize::default(), "safe mode's read: the unknown value is the device's own size");
        std::fs::write(d.join(FILE), br#"{"text_size": "large", "theme": 7}"#).unwrap();
        assert_eq!(text_size(&d), TextSize::Large, "the one field, whatever else is wrong");
        std::fs::write(d.join(FILE), "{damaged").unwrap();
        assert_eq!(text_size(&d), TextSize::default());
    }

    #[test]
    fn animations_follow_the_look_until_chosen_and_the_choice_is_kept() {
        let d = dir("animations");
        for (theme, cozy) in [(Theme::Shelf, true), (Theme::Cabinet, true), (Theme::Split, false), (Theme::Big, true)] {
            let want = if cozy { Animations::Cozy } else { Animations::Quick };
            assert_eq!(Animations::default_for(theme), want, "{theme:?}");
            assert_eq!(Settings { theme, animations: None, ..chosen() }.animations_or_default(), want, "{theme:?}: unset follows the look");
        }
        // Once chosen the look no longer matters, and it survives a restart.
        Settings { theme: Theme::Shelf, animations: Some(Animations::Quick), ..chosen() }.save(&d);
        let s = Settings::load(&d);
        assert_eq!((s.animations_or_default(), s.animations), (Animations::Quick, Some(Animations::Quick)));
        assert!(std::fs::read_to_string(d.join(FILE)).unwrap().contains(r#""animations": "quick""#));
        Settings { theme: Theme::Split, animations: Some(Animations::Cozy), ..chosen() }.save(&d);
        assert_eq!(Settings::load(&d).animations_or_default(), Animations::Cozy);
        // Unset is not written; a value this version doesn't know is dropped, not the file.
        Settings { animations: None, ..chosen() }.save(&d);
        assert!(!std::fs::read_to_string(d.join(FILE)).unwrap().contains("animations"));
        std::fs::write(d.join(FILE), br#"{"theme": "shelf", "animations": "slow"}"#).unwrap();
        assert_eq!(Settings::load(&d).animations_or_default(), Animations::Cozy, "unknown: the look's own");
        // The 0.1.2 switch turned off counts as a choice for Quick.
        std::fs::write(d.join(FILE), br#"{"theme": "shelf", "no_launch_animation": true}"#).unwrap();
        assert_eq!(Settings::load(&d).animations_chosen(), Some(Animations::Quick));
        assert_eq!(Animations::Cozy.next(), Animations::Quick);
        assert_eq!(Animations::Quick.next(), Animations::Cozy);
    }

    #[test]
    fn the_button_layout_is_kept_and_nintendo_when_unset_or_wrong() {
        use crate::button_layout::ButtonLayout;
        let d = dir("button-layout");
        std::fs::write(d.join(FILE), br#"{"theme": "split", "onboarded": true}"#).unwrap();
        assert_eq!(Settings::load(&d).button_layout, ButtonLayout::Nintendo, "a settings.json from before it: as printed");
        assert_eq!(Settings::load(&d.join("nothing")).button_layout, ButtonLayout::Nintendo, "a new device");
        for wrong in [r#""playstation""#, "7", "null", r#"{"a": 1}"#, r#""XBOX""#] {
            std::fs::write(d.join(FILE), format!(r#"{{"theme": "cabinet", "button_layout": {wrong}}}"#)).unwrap();
            let s = Settings::load(&d);
            assert_eq!((s.button_layout, s.theme), (ButtonLayout::Nintendo, Theme::Cabinet), "{wrong}: the rest is kept");
        }
        std::fs::write(d.join(FILE), "{broken").unwrap();
        assert_eq!(Settings::load(&d).button_layout, ButtonLayout::Nintendo, "a damaged file");
        Settings { button_layout: ButtonLayout::Xbox, ..chosen() }.save(&d);
        assert_eq!(Settings::load(&d).button_layout, ButtonLayout::Xbox);
        std::fs::write(d.join(FILE), br#"{"button_layout": "xbox"}"#).unwrap();
        assert_eq!(Settings::load(&d).button_layout, ButtonLayout::Xbox);
    }

    #[test]
    fn the_font_is_kept_and_barlow_when_unset_or_wrong() {
        use crate::font_style::FontStyle;
        let d = dir("font-style");
        std::fs::write(d.join(FILE), br#"{"theme": "split", "onboarded": true}"#).unwrap();
        assert_eq!(Settings::load(&d).font, FontStyle::Barlow, "a settings.json from before it");
        assert_eq!(Settings::load(&d.join("nothing")).font, FontStyle::Barlow, "a new device");
        for wrong in ["\"comic\"", "7", "null", "{\"a\": 1}", "\"PIXEL\"", "\"\""] {
            std::fs::write(d.join(FILE), format!(r#"{{"theme": "cabinet", "font": {wrong}}}"#)).unwrap();
            let s = Settings::load(&d);
            assert_eq!((s.font, s.theme), (FontStyle::Barlow, Theme::Cabinet), "{wrong}: the rest is kept");
        }
        std::fs::write(d.join(FILE), "{broken").unwrap();
        assert_eq!(Settings::load(&d).font, FontStyle::Barlow, "a damaged file");
        for style in FontStyle::ALL {
            Settings { font: style, ..chosen() }.save(&d);
            assert_eq!(Settings::load(&d).font, style);
        }
        // Pixel went with 0.4: its letters were type on the Barlow page, so Barlow, not Retro (whose colours and frames
        // are a whole other look); the rest of the file is kept.
        std::fs::write(d.join(FILE), br#"{"font": "pixel", "theme": "cabinet", "appearance": "light"}"#).unwrap();
        let s = Settings::load(&d);
        assert_eq!((s.font, s.theme, s.appearance), (FontStyle::Barlow, Theme::Cabinet, Appearance::Light));
        s.save(&d);
        assert!(std::fs::read_to_string(d.join(FILE)).unwrap().contains(r#""font": "barlow""#), "written as Barlow");
    }

    /// Retro's letters (0.3.2): a player who had Retro on before the choice gets Departure Mono, Pixelify is kept once
    /// chosen, a wrong value is Departure Mono and costs nothing else; pocket-core reads the same (`style`).
    #[test]
    fn retro_letters_are_departure_mono_until_pixelify_is_chosen_and_kept() {
        use crate::font_style::{FontStyle, RetroLetters};
        let d = dir("retro-letters");
        std::fs::write(d.join(FILE), br#"{"font": "retro", "retro_colours": "pea", "onboarded": true}"#).unwrap();
        let s = Settings::load(&d);
        assert_eq!((s.font, s.retro_letters), (FontStyle::Retro, RetroLetters::Departure), "Retro from 0.3.1: Departure Mono");
        assert_eq!(style(&d), (FontStyle::Retro, crate::retro::Colours::Pea, RetroLetters::Departure));
        assert_eq!(style(&d.join("nothing")).2, RetroLetters::Departure, "a new device");
        Settings { font: FontStyle::Retro, retro_letters: RetroLetters::Pixelify, ..chosen() }.save(&d);
        assert_eq!(Settings::load(&d).retro_letters, RetroLetters::Pixelify);
        assert_eq!(style(&d).2, RetroLetters::Pixelify, "pocket-core's overlays in Pixelify too");
        std::fs::write(d.join(FILE), br#"{"font": "retro", "retro_letters": "comic", "theme": "split"}"#).unwrap();
        let s = Settings::load(&d);
        assert_eq!((s.retro_letters, s.font, s.theme), (RetroLetters::Departure, FontStyle::Retro, Theme::Split), "a wrong value: the rest is kept");
    }

    #[test]
    fn the_language_is_kept_and_unset_until_chosen() {
        let d = dir("language");
        std::fs::write(d.join(FILE), br#"{"theme": "split", "onboarded": true}"#).unwrap();
        assert_eq!(Settings::load(&d).language, None, "a settings.json from before it: the system's language");
        std::fs::write(d.join(FILE), br#"{"language": "de"}"#).unwrap();
        assert_eq!(Settings::load(&d).language, Some(crate::i18n::Lang::De));
        assert_eq!(language(&d), crate::i18n::Lang::De);
        std::fs::write(d.join(FILE), br#"{"language": "klingon", "theme": "split"}"#).unwrap();
        let s = Settings::load(&d);
        assert_eq!((s.language, s.theme), (None, Theme::Split), "a language this version doesn't know is dropped, not the file");
    }

    #[test]
    fn frames_seen_version_and_put_off_cards_survive_a_restart_and_default_quietly() {
        let d = dir("tour");
        let s = Settings::load(&d);
        assert_eq!((s.frames, s.seen_version.as_deref(), s.tour_later.len()), (Frames::Off, None, 0), "a new device: no frames");
        assert_eq!(frames(&d), Frames::Off, "no file: the start setting");
        // A settings.json from before them: nothing changes, nothing is shown as new.
        std::fs::write(d.join(FILE), br#"{"theme": "split", "onboarded": true}"#).unwrap();
        let s = Settings::load(&d);
        assert_eq!((s.frames, s.seen_version, s.theme), (Frames::Off, None, Theme::Split));
        chosen().save(&d);
        let s = Settings::load(&d);
        assert_eq!((s.frames, s.seen_version.as_deref(), s.tour_later.clone()), (Frames::Every, Some("0.2.0"), vec!["pixel_path".to_string()]));
        assert_eq!(frames(&d), Frames::Every);
        std::fs::write(d.join(FILE), br#"{"onboarded": true, "frames": "sometimes", "tour_later": 3}"#).unwrap();
        let s = Settings::load(&d);
        assert_eq!((s.frames, s.tour_later.len(), s.onboarded), (Frames::Off, 0, true), "unknown values fall back");
        assert_eq!(frames(&d), Frames::Off);
        std::fs::write(d.join(FILE), br#"{"onboarded": true, "frames": "handhelds"}"#).unwrap();
        assert_eq!(frames(&d), Frames::Handhelds, "a saved choice stays");
        assert_eq!((Frames::Off.toggled(), Frames::Handhelds.toggled(), Frames::Every.toggled()), (Frames::Handhelds, Frames::Every, Frames::Off));
        for f in [Frames::Off, Frames::Handhelds, Frames::Every] {
            assert_eq!(f.toggled().back(), f, "Left takes Right back");
        }
        assert_eq!(Frames::ALL.map(Frames::label), ["Off", "Handhelds", "Every console"]);
    }

    #[test]
    fn over_the_game_is_off_until_chosen_survives_a_restart_and_falls_back_when_unknown() {
        use crate::over_game::Level;
        let d = dir("over-game");
        assert_eq!((Settings::load(&d).over_game, over_game(&d)), (Level::Off, Level::Off), "a new device");
        std::fs::write(d.join(FILE), br#"{"theme": "split", "onboarded": true}"#).unwrap();
        assert_eq!(over_game(&d), Level::Off, "a settings.json from before it");
        for l in Level::ALL {
            Settings { over_game: l, ..chosen() }.save(&d);
            assert_eq!((Settings::load(&d).over_game, over_game(&d)), (l, l));
        }
        assert!(std::fs::read_to_string(d.join(FILE)).unwrap().contains(r#""over_game": "pixel""#));
        Settings { over_game: Level::Off, ..chosen() }.save(&d);
        assert!(!std::fs::read_to_string(d.join(FILE)).unwrap().contains("over_game"), "the default is not written");
        std::fs::write(d.join(FILE), br#"{"theme": "cabinet", "over_game": "everything"}"#).unwrap();
        assert_eq!((Settings::load(&d).theme, over_game(&d)), (Theme::Cabinet, Level::Off), "an unknown level is dropped, not the file");
    }

    #[test]
    fn game_pictures_are_on_until_box_art_only_is_chosen_and_survive_a_restart() {
        let d = dir("pictures");
        assert!(!Settings::load(&d).box_art_only, "a new device: with screenshots");
        assert!(game_pictures(&d));
        std::fs::write(d.join(FILE), br#"{"theme": "cabinet", "onboarded": true}"#).unwrap();
        assert!(!Settings::load(&d).box_art_only, "a settings.json from before it");
        Settings { box_art_only: true, ..chosen() }.save(&d);
        assert!(Settings::load(&d).box_art_only);
        assert!(!game_pictures(&d));
        Settings { box_art_only: false, ..chosen() }.save(&d);
        assert!(game_pictures(&d));
        assert!(!std::fs::read_to_string(d.join(FILE)).unwrap().contains("box_art_only"), "the default is not written");
        std::fs::write(d.join(FILE), br#"{"onboarded": true, "box_art_only": "yes please"}"#).unwrap();
        assert!(game_pictures(&d), "a value this version doesn't know is dropped, not the file");
    }

    #[test]
    fn the_pictures_choice_is_the_two_flags_and_off_is_only_written_when_chosen() {
        for a in Art::ALL {
            let (only, off) = a.flags();
            assert_eq!(Art::from_flags(only, off), a, "{a:?} reads back");
            assert_ne!(a.next(), a);
            assert_eq!(a.next().prev(), a);
        }
        assert_eq!(Art::from_flags(false, true), Art::Off, "Off wins over a hand-edited file");
        assert_eq!(Art::default(), Art::Pictures, "the start setting: box art and screenshots");
        // Off is box art only that also downloads nothing, so the web companion and the shelf agree.
        assert_eq!(Art::Off.flags(), (true, true));
        let d = dir("art-off");
        assert!(!Settings::load(&d).art_off, "a new device downloads");
        std::fs::write(d.join(FILE), br#"{"theme": "cabinet", "onboarded": true, "box_art_only": true}"#).unwrap();
        assert!(!Settings::load(&d).art_off, "box art only from before Off existed still downloads the box art");
        Settings { box_art_only: true, art_off: true, ..chosen() }.save(&d);
        assert!(Settings::load(&d).art_off);
        assert!(!game_pictures(&d));
        Settings { box_art_only: true, art_off: false, ..chosen() }.save(&d);
        assert!(!std::fs::read_to_string(d.join(FILE)).unwrap().contains("art_off"), "the default is not written");
        std::fs::write(d.join(FILE), br#"{"onboarded": true, "art_off": "maybe"}"#).unwrap();
        assert!(!Settings::load(&d).art_off, "a value this version doesn't know is dropped, not the file");
    }

    #[test]
    fn motion_is_full_until_chosen_survives_a_restart_and_falls_back_when_unknown() {
        let d = dir("motion");
        assert_eq!(Settings::load(&d).motion, Motion::Full, "a new device: full");
        for m in Motion::ALL {
            Settings { motion: m, ..chosen() }.save(&d);
            assert_eq!(Settings::load(&d).motion, m);
        }
        std::fs::write(d.join(FILE), br#"{"theme": "cabinet", "onboarded": true, "motion": "wobbly"}"#).unwrap();
        let s = Settings::load(&d);
        assert_eq!((s.motion, s.theme), (Motion::Full, Theme::Cabinet));
        assert_eq!(Motion::Full.next(), Motion::Reduced);
        assert_eq!(Motion::Reduced.next(), Motion::Off);
        assert_eq!(Motion::Off.next(), Motion::Full);
    }

    #[test]
    fn pc_streaming_is_off_home_until_ticked_and_stays_ticked() {
        let d = dir("streaming");
        assert!(!Settings::load(&d).streaming_on_home, "off on a new device");
        // A settings.json from before the tick existed: still off, although Moonlight is installed.
        std::fs::write(d.join(FILE), br#"{"theme": "split", "onboarded": true}"#).unwrap();
        assert!(!Settings::load(&d).streaming_on_home);
        chosen().save(&d);
        assert!(Settings::load(&d).streaming_on_home);
    }

    #[test]
    fn every_system_is_on_the_shelf_by_default() {
        let d = dir("hidden-default");
        assert!(Settings::load(&d).hidden_systems.is_empty());
        // A settings.json from before the switch existed.
        std::fs::write(d.join(FILE), br#"{"theme": "split", "onboarded": true}"#).unwrap();
        let s = Settings::load(&d);
        assert!(s.hidden_systems.is_empty());
        assert_eq!(s.theme, Theme::Split);
    }

    #[test]
    fn hidden_systems_survive_a_restart_and_a_damaged_file() {
        let d = dir("hidden-saved");
        chosen().save(&d);
        assert_eq!(Settings::load(&d).hidden_systems, vec!["ports".to_string(), "pico-8".to_string()]);
        assert!(crate::fsutil::backup_path(&d.join(FILE)).exists(), "written through fsutil, with a backup");
        // Cut off by a power loss: the backup written with it has the same list.
        let whole = std::fs::read(d.join(FILE)).unwrap();
        std::fs::write(d.join(FILE), &whole[..whole.len() - 8]).unwrap();
        assert_eq!(Settings::load(&d).hidden_systems, vec!["ports".to_string(), "pico-8".to_string()]);
    }

    #[test]
    fn a_hidden_list_of_the_wrong_shape_does_not_drop_the_rest() {
        let d = dir("hidden-wrong");
        std::fs::write(d.join(FILE), br#"{"theme": "cabinet", "onboarded": true, "hidden_systems": "ports"}"#).unwrap();
        let s = Settings::load(&d);
        assert!(s.hidden_systems.is_empty());
        assert_eq!(s.theme, Theme::Cabinet);
    }

    #[test]
    fn appearance_is_dark_until_chosen_and_survives_a_restart() {
        let d = dir("appearance");
        assert_eq!(Settings::load(&d).appearance, Appearance::Dark, "a new device: dark");
        // A settings.json from before the choice existed: dark, so nothing changes for anyone.
        std::fs::write(d.join(FILE), br#"{"theme": "split", "onboarded": true}"#).unwrap();
        let s = Settings::load(&d);
        assert_eq!((s.appearance, s.theme), (Appearance::Dark, Theme::Split));
        for a in [Appearance::Light, Appearance::Auto, Appearance::Dark] {
            Settings { appearance: a, ..chosen() }.save(&d);
            assert_eq!(Settings::load(&d).appearance, a);
        }
        assert!(crate::fsutil::backup_path(&d.join(FILE)).exists(), "written through fsutil, with a backup");
        let text = std::fs::read_to_string(d.join(FILE)).unwrap();
        Settings { appearance: Appearance::Auto, ..chosen() }.save(&d);
        let auto = std::fs::read_to_string(d.join(FILE)).unwrap();
        assert!(auto.contains(r#""appearance": "auto""#) || auto.contains(r#""appearance":"auto""#), "{auto}");
        assert!(!text.is_empty());
    }

    #[test]
    fn an_unknown_appearance_falls_back_to_dark_and_keeps_the_rest() {
        let d = dir("appearance-unknown");
        std::fs::write(d.join(FILE), br#"{"theme": "cabinet", "onboarded": true, "appearance": "sepia"}"#).unwrap();
        let s = Settings::load(&d);
        assert_eq!((s.appearance, s.theme, s.onboarded), (Appearance::Dark, Theme::Cabinet, true));
        std::fs::write(d.join(FILE), br#"{"theme": "cabinet", "onboarded": true, "appearance": 1}"#).unwrap();
        assert_eq!(Settings::load(&d).appearance, Appearance::Dark);
    }

    #[test]
    fn a_saved_big_shelf_switch_becomes_the_big_look_and_goes_with_the_next_save() {
        let d = tempfile::tempdir().unwrap();
        let d = d.path();
        std::fs::write(d.join(FILE), br#"{"theme": "cabinet", "onboarded": true, "big_shelf": true}"#).unwrap();
        let s = Settings::load(d);
        assert_eq!((s.theme, s.big_shelf), (Theme::Big, false));
        s.save(d);
        let written = std::fs::read_to_string(d.join(FILE)).unwrap();
        assert!(!written.contains("big_shelf") && written.contains(r#""theme": "big""#), "{written}");
        assert_eq!(Settings::load(d).theme, Theme::Big);
        std::fs::write(d.join(FILE), br#"{"theme": "cabinet", "onboarded": true, "big_shelf": false}"#).unwrap();
        assert_eq!(Settings::load(d).theme, Theme::Cabinet, "switched off: the look it was");
    }

    #[test]
    fn on_start_is_home_until_chosen_and_survives_a_restart() {
        use crate::on_start::OnStart;
        let d = dir("on-start");
        assert_eq!(Settings::load(&d).on_start, OnStart::Home, "a new device: Home");
        // A settings.json from before the choice existed, and one with a value this version doesn't know.
        std::fs::write(d.join(FILE), br#"{"theme": "split", "onboarded": true}"#).unwrap();
        assert_eq!(Settings::load(&d).on_start, OnStart::Home);
        std::fs::write(d.join(FILE), br#"{"theme": "split", "onboarded": true, "on_start": "menu"}"#).unwrap();
        let s = Settings::load(&d);
        assert_eq!((s.on_start, s.theme), (OnStart::Home, Theme::Split));
        Settings { on_start: OnStart::Continue, ..chosen() }.save(&d);
        assert_eq!(Settings::load(&d).on_start, OnStart::Continue);
    }

    #[test]
    fn remember_where_i_quit_is_on_until_switched_off_and_survives_a_restart() {
        let d = dir("remember-quit");
        assert!(!Settings::load(&d).forget_where_quit, "a new device: On");
        // A settings.json from before the switch, and one with a value this version doesn't read.
        std::fs::write(d.join(FILE), br#"{"theme": "split", "onboarded": true}"#).unwrap();
        assert!(!Settings::load(&d).forget_where_quit);
        std::fs::write(d.join(FILE), br#"{"theme": "split", "onboarded": true, "forget_where_quit": "yes"}"#).unwrap();
        assert!(!Settings::load(&d).forget_where_quit);
        Settings { forget_where_quit: true, ..chosen() }.save(&d);
        assert!(Settings::load(&d).forget_where_quit);
        Settings { forget_where_quit: false, ..chosen() }.save(&d);
        assert!(!std::fs::read_to_string(d.join(FILE)).unwrap().contains("forget_where_quit"), "On is not written");
    }

    /// Remind me where I was is Off by default since 0.5 (it was On): a new device, a settings.json from before, and
    /// one that only holds the old `no_where_was_i` are all Off; only an On choice is written and kept.
    #[test]
    fn remind_me_where_i_was_is_off_until_switched_on_and_survives_a_restart() {
        let d = dir("remind-where");
        assert!(!Settings::load(&d).where_was_i, "a new device: Off");
        std::fs::write(d.join(FILE), br#"{"theme": "split", "onboarded": true}"#).unwrap();
        assert!(!Settings::load(&d).where_was_i, "a settings.json from before 0.5 (it never wrote On): Off");
        std::fs::write(d.join(FILE), br#"{"theme": "split", "onboarded": true, "no_where_was_i": true}"#).unwrap();
        assert!(!Settings::load(&d).where_was_i, "an old explicit Off stays Off");
        std::fs::write(d.join(FILE), br#"{"theme": "split", "onboarded": true, "where_was_i": "yes"}"#).unwrap();
        assert!(!Settings::load(&d).where_was_i, "a value this version doesn't read");
        Settings { where_was_i: true, ..chosen() }.save(&d);
        assert!(Settings::load(&d).where_was_i, "On is written and kept");
        Settings { where_was_i: false, ..chosen() }.save(&d);
        assert!(!std::fs::read_to_string(d.join(FILE)).unwrap().contains("where_was_i"), "Off is not written");
    }

    #[test]
    fn photos_of_big_moments_are_off_until_switched_on_and_the_players_read_it_alone() {
        let d = dir("moment-photos");
        assert!(!Settings::load(&d).moment_photos && !crate::album::on(&d), "a new device: Off");
        Settings { moment_photos: true, ..chosen() }.save(&d);
        assert!(Settings::load(&d).moment_photos && crate::album::on(&d), "switched on: On, read alone too");
        Settings { moment_photos: false, ..chosen() }.save(&d);
        assert!(!crate::album::on(&d), "Off again");
        std::fs::write(d.join(FILE), b"{ not json").unwrap();
        assert!(!crate::album::on(&d), "an unreadable file: Off");
    }

    #[test]
    fn cartridge_mode_is_off_until_switched_on_and_the_start_reads_it_alone() {
        let d = crate::testutil::TestDir::new("settings-cartridge");
        assert!(!Settings::load(&d).cartridge && !cartridge(&d), "a new device: Off");
        Settings { cartridge: true, ..chosen() }.save(&d);
        assert!(Settings::load(&d).cartridge && cartridge(&d), "On is written and kept");
        Settings { cartridge: false, ..chosen() }.save(&d);
        assert!(!std::fs::read_to_string(d.join(FILE)).unwrap().contains("cartridge"), "Off is not written");
        assert!(!cartridge(&d));
        // A damaged settings.json is read from its backup by the app; the start's cache decision too.
        Settings { cartridge: true, ..chosen() }.save(&d);
        std::fs::copy(d.join(FILE), fsutil::backup_path(&d.join(FILE))).unwrap();
        std::fs::write(d.join(FILE), b"{ cut off").unwrap();
        assert!(Settings::load(&d).cartridge, "the app recovers On from the backup");
        assert!(cartridge(&d), "the start reads the same");
    }

    #[test]
    fn console_boot_screen_is_off_until_switched_on_and_pocket_core_reads_it_alone() {
        let d = dir("boot-screen");
        assert!(!Settings::load(&d).boot_screen && !boot_screen(&d), "a new device: Off");
        std::fs::write(d.join(FILE), br#"{"theme": "split", "onboarded": true, "boot_screen": "yes"}"#).unwrap();
        assert!(!Settings::load(&d).boot_screen && !boot_screen(&d), "a value this version doesn't read");
        Settings { boot_screen: true, ..chosen() }.save(&d);
        assert!(Settings::load(&d).boot_screen && boot_screen(&d), "On is written and kept; pocket-core sees it");
        Settings { boot_screen: false, ..chosen() }.save(&d);
        assert!(!std::fs::read_to_string(d.join(FILE)).unwrap().contains("boot_screen"), "Off is not written");
        assert!(!boot_screen(&d));
    }

    #[test]
    fn the_clock_is_24_hours_until_switched_and_pocket_core_reads_it_alone() {
        use crate::status_corner::ClockFormat;
        let d = dir("clock-format");
        assert_eq!((Settings::load(&d).clock, clock_format(&d)), (ClockFormat::H24, ClockFormat::H24), "a new device: 24 hours");
        std::fs::write(d.join(FILE), br#"{"theme": "split", "onboarded": true, "clock": "13h"}"#).unwrap();
        let s = Settings::load(&d);
        assert_eq!((s.clock, clock_format(&d), s.onboarded), (ClockFormat::H24, ClockFormat::H24, true), "a wrong value costs only the clock");
        Settings { clock: ClockFormat::H12, ..chosen() }.save(&d);
        assert!(std::fs::read_to_string(d.join(FILE)).unwrap().contains(r#""clock": "12h""#));
        assert_eq!((Settings::load(&d).clock, clock_format(&d)), (ClockFormat::H12, ClockFormat::H12), "12 hours is written and kept");
        Settings { clock: ClockFormat::H24, ..chosen() }.save(&d);
        assert!(!std::fs::read_to_string(d.join(FILE)).unwrap().contains(r#""clock""#), "24 hours is not written");
        assert_eq!(clock_format(&d), ClockFormat::H24);
    }

    #[test]
    fn mono_audio_is_off_until_switched_on_and_pocket_core_reads_it_alone() {
        let d = dir("mono-audio");
        assert!(!Settings::load(&d).mono_audio && !mono_audio(&d), "a new device: Off");
        std::fs::write(d.join(FILE), br#"{"theme": "split", "onboarded": true, "mono_audio": "yes"}"#).unwrap();
        assert!(!Settings::load(&d).mono_audio && !mono_audio(&d), "invalid value falls back to Off");
        Settings { mono_audio: true, ..chosen() }.save(&d);
        assert!(Settings::load(&d).mono_audio && mono_audio(&d), "On is written and kept");
        Settings { mono_audio: false, ..chosen() }.save(&d);
        assert!(!std::fs::read_to_string(d.join(FILE)).unwrap().contains("mono_audio"), "Off is not written");
        assert!(!mono_audio(&d));
    }

    #[test]
    fn headphone_pause_defaults_on_and_pocket_core_reads_it_alone() {
        let d = dir("headphone-pause");
        assert!(!Settings::load(&d).headphone_pause_off && headphone_pause(&d), "a new device: On by default");
        std::fs::write(d.join(FILE), br#"{"theme": "split", "onboarded": true, "headphone_pause_off": "no"}"#).unwrap();
        assert!(!Settings::load(&d).headphone_pause_off && headphone_pause(&d), "invalid value falls back to On");
        Settings { headphone_pause_off: true, ..chosen() }.save(&d);
        assert!(Settings::load(&d).headphone_pause_off && !headphone_pause(&d), "Off is written and kept");
        Settings { headphone_pause_off: false, ..chosen() }.save(&d);
        assert!(!std::fs::read_to_string(d.join(FILE)).unwrap().contains("headphone_pause_off"), "On is not written");
        assert!(headphone_pause(&d));
    }

    /// Settings > Screen & sound > Lower screen (two screens): Game info unless switched off; only Off is written.
    #[test]
    fn lower_screen_shows_game_info_until_switched_off() {
        let d = dir("second-screen");
        Settings { second_screen_off: false, ..chosen() }.save(&d);
        assert!(!Settings::load(&d).second_screen_off, "unset: Game info");
        assert!(!std::fs::read_to_string(d.join(FILE)).unwrap().contains("second_screen_off"), "Game info is not written");
        Settings { second_screen_off: true, ..chosen() }.save(&d);
        assert!(Settings::load(&d).second_screen_off);
        // Android's external display (a TV, Retroid's add-on): off unless switched on, only On is written.
        Settings { second_screen_external: false, ..chosen() }.save(&d);
        assert!(!Settings::load(&d).second_screen_external, "unset: off");
        assert!(!std::fs::read_to_string(d.join(FILE)).unwrap().contains("second_screen_external"), "off is not written");
        Settings { second_screen_external: true, ..chosen() }.save(&d);
        assert!(Settings::load(&d).second_screen_external);
        // Optional Lower screen Achievements mode: unset/false defaults to Console desk (Game info) and is omitted.
        Settings { second_screen_achievements: false, ..chosen() }.save(&d);
        assert!(!Settings::load(&d).second_screen_achievements);
        assert!(!std::fs::read_to_string(d.join(FILE)).unwrap().contains("second_screen_achievements"));
        Settings { second_screen_achievements: true, ..chosen() }.save(&d);
        assert!(Settings::load(&d).second_screen_achievements);
        // Game box: unset/false keeps the console desk and is omitted; On reads back.
        Settings { second_screen_box: false, ..chosen() }.save(&d);
        assert!(!Settings::load(&d).second_screen_box);
        assert!(!std::fs::read_to_string(d.join(FILE)).unwrap().contains("second_screen_box"));
        Settings { second_screen_box: true, ..chosen() }.save(&d);
        assert!(Settings::load(&d).second_screen_box);
    }

    /// Settings > Screen & sound > While playing: Off unless chosen and Off never written (settings.json from before reads
    /// as before); Console desk and Manual & notes are kept by name; a value this version doesn't know reads as Off.
    #[test]
    fn while_playing_is_off_until_chosen_and_only_the_others_are_written() {
        use crate::lower_deck::LowerPlayMode;
        let d = dir("lower-play");
        assert_eq!(Settings::load(&d).lower_play, LowerPlayMode::Off, "a new device: Off");
        Settings { lower_play: LowerPlayMode::Off, ..chosen() }.save(&d);
        assert!(!std::fs::read_to_string(d.join(FILE)).unwrap().contains("lower_play"), "Off is not written");
        assert_eq!(Settings::load(&d).lower_play, LowerPlayMode::Off);
        for (mode, name) in [(LowerPlayMode::ConsoleDesk, "\"desk\""), (LowerPlayMode::ManualNotes, "\"manual\"")] {
            Settings { lower_play: mode, ..chosen() }.save(&d);
            let text = std::fs::read_to_string(d.join(FILE)).unwrap();
            assert!(text.contains("\"lower_play\"") && text.contains(name), "{mode:?} kept as {name}: {text}");
            assert_eq!(Settings::load(&d).lower_play, mode);
        }
        std::fs::write(d.join(FILE), br#"{"theme": "split", "onboarded": true, "lower_play": "hologram"}"#).unwrap();
        assert_eq!(Settings::load(&d).lower_play, LowerPlayMode::Off, "a value this version doesn't read");
        std::fs::write(d.join(FILE), br#"{"theme": "split", "onboarded": true, "second_screen_off": true}"#).unwrap();
        assert_eq!(Settings::load(&d).lower_play, LowerPlayMode::Off, "a settings.json from before");
    }

    #[test]
    fn zoom_in_the_pause_menu_is_off_until_switched_on() {
        let d = dir("zoom-in-pause");
        assert!(!Settings::load(&d).zoom_in_pause, "a new device: Off");
        std::fs::write(d.join(FILE), br#"{"theme": "split", "onboarded": true, "zoom_in_pause": "yes"}"#).unwrap();
        assert!(!Settings::load(&d).zoom_in_pause, "a value this version doesn't read");
        Settings { zoom_in_pause: true, ..chosen() }.save(&d);
        assert!(Settings::load(&d).zoom_in_pause);
        Settings { zoom_in_pause: false, ..chosen() }.save(&d);
        assert!(!std::fs::read_to_string(d.join(FILE)).unwrap().contains("zoom_in_pause"), "Off is not written");
    }

    /// Look > Lived-in shelf (0.5.2): Off on a new device and in every settings.json from before; only On is written.
    #[test]
    fn the_lived_in_shelf_is_off_until_switched_on() {
        let d = dir("lived-in");
        assert!(!Settings::load(&d).lived_in, "a new device: Off");
        std::fs::write(d.join(FILE), br#"{"theme": "shelf", "onboarded": true, "lived_in": "yes"}"#).unwrap();
        assert!(!Settings::load(&d).lived_in, "a value this version doesn't read");
        Settings { lived_in: true, ..chosen() }.save(&d);
        assert!(Settings::load(&d).lived_in);
        Settings { lived_in: false, ..chosen() }.save(&d);
        assert!(!std::fs::read_to_string(d.join(FILE)).unwrap().contains("lived_in"), "Off is not written");
    }

    #[test]
    fn favourites_first_is_off_until_switched_on() {
        let d = dir("favourites-first");
        assert!(!Settings::load(&d).favourites_first, "a new device: Off");
        std::fs::write(d.join(FILE), br#"{"theme": "shelf", "onboarded": true, "favourites_first": "yes"}"#).unwrap();
        assert!(!Settings::load(&d).favourites_first, "invalid value falls back to Off");
        Settings { favourites_first: true, ..chosen() }.save(&d);
        assert!(Settings::load(&d).favourites_first);
        Settings { favourites_first: false, ..chosen() }.save(&d);
        assert!(!std::fs::read_to_string(d.join(FILE)).unwrap().contains("favourites_first"), "Off is not written");
    }

    /// Look > Seasons (0.9): Off on a new device, in every settings.json from before and for a value this version
    /// doesn't read; a choice is written, Off is not.
    #[test]
    fn seasons_are_off_until_chosen() {
        use crate::seasons::Mode;
        let d = dir("seasons");
        assert_eq!(Settings::load(&d).seasons, Mode::Off, "a new device: Off");
        std::fs::write(d.join(FILE), br#"{"theme": "cabinet", "onboarded": true, "seasons": "snow"}"#).unwrap();
        assert_eq!(Settings::load(&d).seasons, Mode::Off, "a value this version doesn't read");
        for m in [Mode::Lights, Mode::On] {
            Settings { seasons: m, ..chosen() }.save(&d);
            assert_eq!(Settings::load(&d).seasons, m);
        }
        Settings { seasons: Mode::Off, ..chosen() }.save(&d);
        assert!(!std::fs::read_to_string(d.join(FILE)).unwrap().contains("seasons"), "Off is not written");
    }

    #[test]
    fn appearance_choices_in_order() {
        assert_eq!(Appearance::ALL, [Appearance::Dark, Appearance::Light, Appearance::Auto]);
        assert_eq!(Appearance::ALL.map(Appearance::name), ["Dark", "Light", "Automatic"]);
    }

    #[test]
    fn a_fresh_install_starts_the_setup() {
        let d = dir("fresh");
        let s = Settings::load(&d);
        assert!(!s.onboarded, "no file: first start");
        assert_eq!(s, Settings::default());
    }

    #[test]
    fn save_and_load_round_trip() {
        let d = dir("roundtrip");
        chosen().save(&d);
        assert_eq!(Settings::load(&d), chosen());
    }

    #[test]
    fn an_empty_settings_file_does_not_bring_the_setup_back() {
        let d = dir("empty");
        chosen().save(&d);
        std::fs::write(d.join(FILE), b"").unwrap();
        assert_eq!(Settings::load(&d), chosen(), "0 bytes: the last good copy is used");
    }

    #[test]
    fn a_truncated_settings_file_keeps_theme_and_update_url() {
        let d = dir("truncated");
        chosen().save(&d);
        let whole = std::fs::read(d.join(FILE)).unwrap();
        std::fs::write(d.join(FILE), &whole[..whole.len() / 2]).unwrap();
        assert_eq!(Settings::load(&d), chosen());
    }

    #[test]
    fn a_damaged_file_without_a_backup_still_counts_as_set_up() {
        let d = dir("nobackup");
        std::fs::write(d.join(FILE), b"{\"theme\": \"ca").unwrap();
        let s = Settings::load(&d);
        assert!(s.onboarded, "a settings file only exists once the setup ran");
        assert!(s.damaged, "and the start says that the settings were lost, not nothing");
    }

    /// A folder with the settings file's name kept the first start from saving: the next start asks again. With a copy beside
    /// it, good or not, pocket-ui had saved settings before: a Pocket in use.
    #[test]
    fn a_folder_in_the_settings_files_place_is_an_unfinished_first_start_unless_a_copy_was_saved() {
        let d = dir("folder");
        std::fs::create_dir(d.join(FILE)).unwrap();
        std::fs::write(d.join(FILE).join("note"), "mine").unwrap();
        let mut first = Settings { onboarded: true, ..Settings::default() };
        assert!(!first.save(&d), "the first start can't end");
        let s = Settings::load(&d);
        assert!(!s.onboarded && !s.damaged, "nothing was ever saved, so nothing was lost");
        let copy = d.join(format!("{FILE}.bak"));
        std::fs::write(&copy, "{").unwrap();
        let s = Settings::load(&d);
        assert!(s.onboarded && s.damaged, "a damaged copy: settings were there");
        first.theme = Theme::Split;
        std::fs::write(&copy, serde_json::to_vec(&first).unwrap()).unwrap();
        assert_eq!(Settings::load(&d), first, "a good copy is used");
    }

    #[test]
    fn a_missing_or_restored_settings_file_is_no_damage() {
        let d = dir("not-damaged");
        assert!(!Settings::load(&d).damaged, "first start: no file, nothing lost");
        chosen().save(&d);
        chosen().save(&d); // the second save leaves the first as the backup
        let whole = std::fs::read(d.join(FILE)).unwrap();
        std::fs::write(d.join(FILE), &whole[..whole.len() / 2]).unwrap();
        assert!(!Settings::load(&d).damaged, "the last good copy came back: nothing to say");
    }

    #[test]
    fn an_unknown_theme_name_does_not_drop_the_other_settings() {
        let d = dir("unknown-theme");
        std::fs::write(
            d.join(FILE),
            br#"{"theme": "neon", "onboarded": true, "update_url": "https://example.test/u.json"}"#,
        )
        .unwrap();
        let s = Settings::load(&d);
        assert!(s.onboarded);
        assert_eq!(s.update_url.as_deref(), Some("https://example.test/u.json"));
        assert_eq!(s.theme, Theme::Cabinet);
    }

    #[test]
    fn cabinet_is_the_default_and_first_of_four_looks_while_saved_themes_are_kept() {
        assert_eq!(Theme::default(), Theme::Cabinet);
        assert_eq!(Settings::default().theme, Theme::Cabinet);
        assert_eq!(Animations::default_for(Theme::Cabinet), Animations::Cozy);
        assert_eq!(Theme::ALL, [Theme::Cabinet, Theme::Shelf, Theme::Big, Theme::Split]);
        assert_eq!(Theme::PHONE, Theme::ALL);
        assert_eq!(Theme::Cabinet.name(), "Cabinet");
        assert!(!Theme::Cabinet.blurb().is_empty());

        // A missing settings.json starts on Cabinet with Cozy launch animations.
        let fresh = dir("cabinet-fresh");
        let loaded_fresh = Settings::load(&fresh);
        assert_eq!(loaded_fresh.theme, Theme::Cabinet);
        assert_eq!(loaded_fresh.animations_or_default(), Animations::Cozy);

        // Existing settings.json files with an explicit theme keep their saved look unchanged.
        for (raw, want) in [("shelf", Theme::Shelf), ("split", Theme::Split), ("big", Theme::Big), ("cabinet", Theme::Cabinet)] {
            let d = dir(&format!("keep-theme-{raw}"));
            std::fs::write(d.join(FILE), format!(r#"{{"theme": "{raw}", "onboarded": true}}"#)).unwrap();
            let s = Settings::load(&d);
            assert_eq!(s.theme, want, "saved theme {raw} must stay {want:?}");
            assert!(s.onboarded);
        }

        let d = dir("cabinet");
        let chosen = Settings { theme: Theme::Cabinet, onboarded: true, ..Default::default() };
        chosen.save(&d);
        let saved = std::fs::read_to_string(d.join(FILE)).unwrap();
        assert!(saved.contains(r#""cabinet""#), "{saved}");
        assert_eq!(Settings::load(&d).theme, Theme::Cabinet);
    }

    /// 0.4 took out Minimal and Cards. Whoever had one gets Split, the look left like them, with its quick animations
    /// and one line saying so; never the Shelf with its slow launch that the lenient read would give (the opposite of
    /// what they had chosen, without a word). The next save writes "split", so the line comes once.
    #[test]
    fn a_retired_look_becomes_split_with_quick_animations_and_is_said_once() {
        for old in RETIRED_LOOKS {
            let d = dir(&format!("retired-{old}"));
            std::fs::write(d.join(FILE), format!(r#"{{"theme": "{old}", "onboarded": true, "appearance": "light"}}"#)).unwrap();
            let s = Settings::load(&d);
            assert_eq!(s.theme, Theme::Split, "{old}");
            assert_eq!(s.animations_or_default(), Animations::Quick, "{old}: the launch stays as quick as it was");
            assert!(s.retired_look, "{old}: said at the start");
            assert_eq!((s.appearance, s.onboarded), (Appearance::Light, true), "{old}: the rest is kept");
            s.save(&d);
            let written = std::fs::read_to_string(d.join(FILE)).unwrap();
            assert!(written.contains(r#""theme": "split""#) && !written.contains("retired"), "{written}");
            assert!(!Settings::load(&d).retired_look, "{old}: once");
        }
        // A look of today is not news, and neither is Split itself.
        for (now, theme) in [("split", Theme::Split), ("shelf", Theme::Shelf), ("cabinet", Theme::Cabinet)] {
            let d = dir(&format!("kept-{now}"));
            std::fs::write(d.join(FILE), format!(r#"{{"theme": "{now}"}}"#)).unwrap();
            let s = Settings::load(&d);
            assert_eq!((s.theme, s.retired_look), (theme, false), "{now}");
        }
    }

    #[test]
    fn update_channel_defaults_to_stable_omits_default_and_round_trips_beta() {
        use crate::update_channel::UpdateChannel;
        let d = dir("update-channel");
        // Missing field in an older settings.json reads as Stable.
        std::fs::write(d.join(FILE), r#"{"onboarded":true}"#).unwrap();
        let mut s = Settings::load(&d);
        assert_eq!(s.update_channel, UpdateChannel::Stable);
        // Default Stable is omitted when saving.
        s.save(&d);
        assert!(!std::fs::read_to_string(d.join(FILE)).unwrap().contains("update_channel"));
        // Beta persists across restarts.
        s.update_channel = UpdateChannel::Beta;
        s.save(&d);
        assert!(std::fs::read_to_string(d.join(FILE)).unwrap().contains(r#""update_channel": "beta""#));
        assert_eq!(Settings::load(&d).update_channel, UpdateChannel::Beta);
        // Unknown or invalid value falls back to Stable without losing other settings.
        std::fs::write(d.join(FILE), r#"{"update_channel":"nightly","onboarded":true}"#).unwrap();
        let s = Settings::load(&d);
        assert_eq!(s.update_channel, UpdateChannel::Stable);
        assert!(s.onboarded);
    }

    #[test]
    fn launch_config_reads_settings_once_and_matches_all_individual_accessors() {
        let d = dir("launch-config-single-parse");
        std::fs::write(
            d.join(FILE),
            r#"{
                "language": "de",
                "font": "retro",
                "retro_colours": "cocoa",
                "retro_letters": "pixelify",
                "boot_screen": true,
                "mono_audio": true,
                "clock": "12h",
                "headphone_pause_off": true
            }"#,
        )
        .unwrap();
        let reads = std::cell::Cell::new(0usize);
        let cfg = LaunchConfig::load_with(&d, |p| {
            reads.set(reads.get() + 1);
            std::fs::read(p)
        });
        assert_eq!(reads.get(), 1, "LaunchConfig must read settings.json exactly once");
        assert_eq!(cfg.language, language(&d));
        assert_eq!((cfg.font, cfg.colours, cfg.retro_letters), style(&d));
        assert_eq!(cfg.boot_screen, boot_screen(&d));
        assert_eq!(cfg.mono_audio, mono_audio(&d));
        assert_eq!(cfg.clock_format, clock_format(&d));
        assert_eq!(cfg.headphone_pause, headphone_pause(&d));
        assert!(cfg.boot_screen && cfg.mono_audio && !cfg.headphone_pause);

        // Partially corrupt field falls back leniently without dropping neighbouring fields.
        let bad = LaunchConfig::from_bytes(br#"{"language":"fr","clock":999,"mono_audio":true}"#);
        assert_eq!(bad.language, crate::i18n::Lang::Fr);
        assert_eq!(bad.clock_format, crate::status_corner::ClockFormat::default());
        assert!(bad.mono_audio);
        assert!(bad.headphone_pause);
    }

    #[test]
    fn pocket_tv_settings_roundtrip_and_backward_compatibility() {
        use crate::pocket_tv::{Mode, PocketTvConfig, Pool};

        let d = dir("pocket-tv-settings");
        // Older settings.json without `pocket_tv`: loads with default (Off) and writes zero diff for it.
        std::fs::write(d.join(FILE), r#"{"onboarded":true}"#).unwrap();
        let s = Settings::load(&d);
        assert_eq!(s.pocket_tv, PocketTvConfig::default());
        s.save(&d);
        let raw = std::fs::read_to_string(d.join(FILE)).unwrap();
        assert!(!raw.contains("pocket_tv"), "default PocketTvConfig must be omitted for backward compatibility: {raw}");

        // Custom Pocket TV config persists and round-trips cleanly.
        let mut s = Settings::load(&d);
        s.pocket_tv = PocketTvConfig {
            mode: Mode::Always,
            delay_secs: 300,
            pool: Pool::Unplayed,
            interval_secs: 20,
            battery_cap_mins: 10,
            live_demos: false,
        };
        s.save(&d);
        let loaded = Settings::load(&d);
        assert_eq!(loaded.pocket_tv, s.pocket_tv);

        // Corrupt pocket_tv value falls back to default without breaking neighbouring settings.
        std::fs::write(d.join(FILE), r#"{"onboarded":true,"pocket_tv":"broken"}"#).unwrap();
        let recovered = Settings::load(&d);
        assert!(recovered.onboarded);
        assert_eq!(recovered.pocket_tv, PocketTvConfig::default());
    }

    #[test]
    fn load_strict_refuses_silent_backup_or_default_fallback_on_corrupt_settings() {
        let d = dir("load-strict");
        // Missing file -> Ok(None)
        assert_eq!(Settings::load_strict(&d).unwrap(), None);

        // Valid settings.json -> Ok(Some(_))
        let mut s = Settings::default();
        s.mono_audio = true;
        s.save(&d);
        let loaded = Settings::load_strict(&d).unwrap().expect("valid settings loaded");
        assert!(loaded.mono_audio);

        // Corrupt settings.json WITH a valid settings.json.bak right beside it:
        // `Settings::load` falls back to `.bak`, whereas `load_strict` MUST return Err.
        assert!(fsutil::backup_path(&d.join(FILE)).is_file());
        std::fs::write(d.join(FILE), b"{truncated").unwrap();
        assert!(
            Settings::load_strict(&d).is_err(),
            "load_strict must report Err instead of silently falling back to settings.json.bak"
        );

        // Non-object JSON (`[]`) must also return Err.
        std::fs::write(d.join(FILE), b"[]").unwrap();
        assert!(Settings::load_strict(&d).is_err());

        // Empty 0-byte file with no backup must return Err instead of silently falling back to defaults.
        let _ = std::fs::remove_file(fsutil::backup_path(&d.join(FILE)));
        std::fs::write(d.join(FILE), b"").unwrap();
        assert!(Settings::load_strict(&d).is_err());
    }

    /// Own settings of an earlier run: a hidden system, a folder for films and a picture option.
    fn own() -> Settings {
        Settings {
            onboarded: true,
            hidden_systems: vec!["ports".into()],
            pocket_media: MediaSettings { on: true, videos: Some("Videos".into()), music: None, resume_after_sleep: true },
            box_art_only: true,
            ..Settings::default()
        }
    }

    /// The app builds its settings anew for every save, from what it holds. After a start that couldn't read them that is
    /// mostly start values: no save goes through until the next start, not even once another reader got them, and the player
    /// hears of it. Then everything is there, and saves work again.
    #[test]
    fn a_frame_switched_after_an_unread_start_costs_no_other_setting() {
        use crate::fsutil::{no_answer, take_write_trouble};
        type Fault = fn(&[std::path::PathBuf]) -> no_answer::Fault;
        let (reads, looks): (Fault, Fault) = (no_answer::reads, no_answer::reads_and_looks);
        for (case, fault, both) in [("unread", reads, true), ("not found out", looks, true), ("only the copy readable", reads, false)] {
            let d = dir("unread");
            assert!(own().save(&d));
            let files = [d.join(FILE), d.join(format!("{FILE}.bak"))];
            let was = files.each_ref().map(|f| std::fs::read(f).unwrap());
            let started = {
                let _fault = fault(if both { &files } else { &files[..1] });
                Settings::load(&d)
            };
            assert!(started.onboarded, "{case}: not a new Pocket");
            assert_eq!(started.damaged, both, "{case}: said when nothing could be shown");
            // Another reader gets them now (the start of a game, the web companion).
            assert_eq!(Settings::load(&d).hidden_systems, ["ports"], "{case}");
            let switched = Settings { frames: Frames::Every, damaged: false, retired_look: false, ..started };
            assert!(!switched.save(&d), "{case}");
            assert_eq!(files.each_ref().map(|f| std::fs::read(f).unwrap()), was, "{case}: both as they were");
            assert_eq!(take_write_trouble(&d), Some(crate::save_trouble::Trouble::Unwritable), "{case}: told");
            assert!(switched.save(&d.join("another")), "{case}: only this folder waits");
            next_start(&d);
            let again = Settings::load(&d);
            assert_eq!(again, own(), "{case}: everything is there after a restart");
            assert!(Settings { frames: Frames::Every, ..again }.save(&d), "{case}");
            assert_eq!(Settings::load(&d), Settings { frames: Frames::Every, ..own() }, "{case}");
        }
    }

    /// A folder took the file's name after the welcome had saved a choice, and pocket-ui was started again: nothing is saved
    /// while it is there, and the first start ends once it is gone. The settings of a Pocket in use wait for the next start,
    /// and so does a first start whose file is there and can't be read.
    #[test]
    fn a_first_start_stopped_by_a_folder_ends_once_the_folder_is_gone() {
        use crate::fsutil::no_answer;
        for onboarded in [false, true] {
            let d = dir("stopped");
            let (file, copy) = (d.join(FILE), d.join(format!("{FILE}.bak")));
            let saved = Settings { onboarded, ..own() };
            std::fs::write(&copy, serde_json::to_vec(&saved).unwrap()).unwrap();
            std::fs::create_dir(&file).unwrap();
            std::fs::write(file.join("note"), "mine").unwrap();
            let was = std::fs::read(&copy).unwrap();
            let started = Settings::load(&d);
            assert_eq!(started, saved);
            let done = Settings { onboarded: true, frames: Frames::Every, ..started };
            assert!(!done.save(&d), "in use: {onboarded}: the folder is in the way");
            assert_eq!(std::fs::read_to_string(file.join("note")).unwrap(), "mine");
            assert_eq!(std::fs::read(&copy).unwrap(), was, "in use: {onboarded}");
            std::fs::remove_dir_all(&file).unwrap();
            assert_eq!(done.save(&d), !onboarded, "in use: {onboarded}");
            if onboarded {
                assert!(!file.exists() && std::fs::read(&copy).unwrap() == was, "held until the next start");
            } else {
                assert_eq!(Settings::load(&d), done, "with what the welcome had saved");
            }
        }
        let d = dir("stopped-unread");
        let welcome = Settings { onboarded: false, ..own() };
        assert!(welcome.save(&d));
        {
            let _fault = no_answer::reads(&[d.join(FILE)]);
            assert_eq!(Settings::load(&d), welcome);
        }
        assert!(!welcome.save(&d), "a file is there, and it may say more than its copy");
    }

    /// Cut off: the next save goes on from the good copy, or from the start values when there is none, and keeps what was
    /// damaged beside it.
    #[test]
    fn a_damaged_settings_file_is_kept_when_the_next_choice_is_saved() {
        for good_copy in [true, false] {
            let d = dir("cut");
            assert!(own().save(&d));
            std::fs::write(d.join(FILE), "{\"hidden").unwrap();
            if !good_copy {
                std::fs::remove_file(d.join(format!("{FILE}.bak"))).unwrap();
            }
            let started = Settings::load(&d);
            assert!(Settings { frames: Frames::Every, damaged: false, ..started }.save(&d));
            let now = Settings::load(&d);
            assert_eq!((now.frames, now.hidden_systems.len()), (Frames::Every, usize::from(good_copy)), "good copy: {good_copy}");
            assert_eq!(std::fs::read_to_string(d.join(format!("{FILE}.damaged"))).unwrap(), "{\"hidden");
        }
    }

    /// Damaged at the start, and no answer from the card when the next choice is saved: it can't be kept beside the new one
    /// then, so neither copy is written over. Once the card answers the choice is saved and the damaged file is kept.
    #[test]
    fn a_damaged_file_that_cannot_be_read_again_is_not_written_over() {
        use crate::fsutil::{no_answer, take_write_trouble};
        for good_copy in [true, false] {
            for looks in [false, true] {
                let what = format!("good copy: {good_copy}, not found out: {looks}");
                let d = dir("damaged-unread");
                assert!(own().save(&d));
                let files = [d.join(FILE), d.join(format!("{FILE}.bak"))];
                std::fs::write(&files[0], "{\"hidden").unwrap();
                if !good_copy {
                    std::fs::write(&files[1], "{\"box").unwrap();
                }
                let was = files.each_ref().map(|f| std::fs::read(f).unwrap());
                let started = Settings::load(&d);
                let next = Settings { frames: Frames::Every, damaged: false, ..started };
                {
                    let _fault = if looks { no_answer::reads_and_looks(&files[..1]) } else { no_answer::reads(&files[..1]) };
                    assert!(!next.save(&d), "{what}");
                }
                assert_eq!(files.each_ref().map(|f| std::fs::read(f).unwrap()), was, "{what}: both as they were");
                assert!(take_write_trouble(&d).is_some(), "{what}: told");
                assert!(next.save(&d), "{what}");
                assert_eq!(std::fs::read_to_string(d.join(format!("{FILE}.damaged"))).unwrap(), "{\"hidden", "{what}");
            }
        }
    }
}

fn is_zero_i32(v: &i32) -> bool {
    *v == 0
}
