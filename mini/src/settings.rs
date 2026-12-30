//! The mini's Settings (START on Home): the language, the letters and colours, the sounds, sealed new games, Shelf
//! space and box art. Kept in `<data>/settings.json`; Shelf space in pocket-ui's own `shelf_space.json`
//! (`pocket_ui::shelf_space`), the same file and meaning as on the big shelf.

use std::path::{Path, PathBuf};

use pocket_ui::i18n::Lang;
use pocket_ui::palette::Palette;
pub use pocket_ui::status_corner::ClockFormat;

/// `"clock"` as written, or 24 hours for anything else (a wrong value costs only the clock, as on the big pocket-ui).
fn lenient_clock<'de, D: serde::Deserializer<'de>>(d: D) -> Result<ClockFormat, D::Error> {
    let v = <serde_json::Value as serde::Deserialize>::deserialize(d)?;
    Ok(serde_json::from_value(v).unwrap_or_default())
}

/// The time at the top of the screen in `format`: "14:55" or "2:55 PM" (noon "12:00 PM", midnight "12:05 AM"), the
/// same words as pocket-ui's corner (`status_corner::format_clock_as`). `POCKET_MINI_CLOCK` ("14:55") pins the hour and
/// minute for snapshots and the bench; it is written in `format` too.
pub fn clock_text(format: ClockFormat) -> String {
    let (hour, minute) = match std::env::var("POCKET_MINI_CLOCK") {
        Ok(pinned) => match pinned.split_once(':').and_then(|(h, m)| Some((h.trim().parse::<u32>().ok()?, m.trim().parse::<u32>().ok()?))) {
            Some(hm) => hm,
            None => return pinned,
        },
        Err(_) => {
            let m = pocket_ui::room_light::minute_now() as u32;
            (m / 60 % 24, m % 60)
        }
    };
    clock_words(format, hour, minute)
}

/// `hour`:`minute` in `format` (pocket-ui's `status_corner::format_clock_as` without its "clock never set" check: the
/// mini shows Allium's clock as it is).
pub fn clock_words(format: ClockFormat, hour: u32, minute: u32) -> String {
    let (hour, minute) = (hour % 24, minute % 60);
    match format {
        ClockFormat::H24 => format!("{hour:02}:{minute:02}"),
        ClockFormat::H12 => {
            let shown = if hour % 12 == 0 { 12 } else { hour % 12 };
            format!("{shown}:{minute:02} {}", if hour < 12 { "AM" } else { "PM" })
        }
    }
}

/// The letters: Retro (Departure Mono, pocket-ui's pixel face) or Barlow.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Style {
    #[default]
    Retro,
    Barlow,
}

impl Style {
    pub fn name(self) -> &'static str {
        match self {
            Style::Retro => "Retro",
            Style::Barlow => "Barlow",
        }
    }

    pub fn next(self) -> Style {
        match self {
            Style::Retro => Style::Barlow,
            Style::Barlow => Style::Retro,
        }
    }
}

/// Settings › Text size: Normal as designed, Large for the pages' own text (titles, facts, rows); the clock and the
/// button bar keep theirs. In Retro, Large is one pixel of Departure Mono more (sharp only on whole pixels).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TextSize {
    #[default]
    Normal,
    Large,
}

impl TextSize {
    pub fn name(self) -> &'static str {
        match self {
            TextSize::Normal => "Normal",
            TextSize::Large => "Large",
        }
    }

    pub fn next(self) -> TextSize {
        match self {
            TextSize::Normal => TextSize::Large,
            TextSize::Large => TextSize::Normal,
        }
    }
}

/// The colours: the Retro look's Cocoa (pocket-ui's default), Olive, Famicom, Light, the soft Rose, Berry, Lagoon and
/// Honey, or Firefly. Each has an Allium theme in the same colours (`theme`), which Allium's menus take while the home
/// screen is pocket-ui mini.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub enum Colours {
    #[default]
    Cocoa,
    Olive,
    Famicom,
    Light,
    /// Dusty pink and cream (pocket-ui's Rose).
    Rose,
    /// Deep berry red (pocket-ui's Berry).
    Berry,
    /// Sea turquoise (pocket-ui's Lagoon).
    Lagoon,
    /// Golden honey (pocket-ui's Honey).
    Honey,
    Firefly,
}

/// A name the file has that is no longer offered (the old "Dark") is Cocoa; the rest of the file stays as it is.
impl<'de> serde::Deserialize<'de> for Colours {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let name = String::deserialize(d)?;
        Ok(Colours::ALL.into_iter().find(|c| c.name() == name).unwrap_or_default())
    }
}

impl Colours {
    pub const ALL: [Colours; 9] = [
        Colours::Cocoa,
        Colours::Olive,
        Colours::Famicom,
        Colours::Light,
        Colours::Rose,
        Colours::Berry,
        Colours::Lagoon,
        Colours::Honey,
        Colours::Firefly,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Colours::Cocoa => "Cocoa",
            Colours::Olive => "Olive",
            Colours::Famicom => "Famicom",
            Colours::Light => "Light",
            Colours::Rose => "Rose",
            Colours::Berry => "Berry",
            Colours::Lagoon => "Lagoon",
            Colours::Honey => "Honey",
            Colours::Firefly => "Firefly",
        }
    }

    pub fn palette(self) -> Palette {
        match self {
            Colours::Cocoa => COCOA,
            Colours::Olive => OLIVE,
            Colours::Famicom => FAMICOM,
            Colours::Light => LIGHT,
            Colours::Rose => ROSE,
            Colours::Berry => BERRY,
            Colours::Lagoon => LAGOON,
            Colours::Honey => HONEY,
            Colours::Firefly => FIREFLY,
        }
    }

    pub fn step(self, dir: i32) -> Colours {
        let at = Self::ALL.iter().position(|c| *c == self).unwrap_or(0) as i32;
        Self::ALL[(at + dir).rem_euclid(Self::ALL.len() as i32) as usize]
    }
}

/// Cocoa: pocket-ui's Retro Cocoa (dark) with its warmer finish: a deeper chocolate page, warmer windows and labels, a
/// golden key chip and a brighter tangerine selection, so the second text colour on a selected row reads clearly.
pub const COCOA: Palette = Palette {
    void: 0x1d1412,
    spine: 0x31221b,
    label: 0xf5dfb9,
    dust: 0xc9aa89,
    label_dust: 0x402619,
    pill: 0x30221c,
    chip: 0xf2ce9c,
    select: 0xfa994e,
    ..pocket_ui::retro::COCOA.dark
};

/// Firefly: a lake at dusk. A deep violet page, a dark spruce window for the hints, lamplight gold for the key chips and
/// the selection, cream letters and a mint second colour; the shelf's wall shows the evening (`parity::firefly_wall`).
pub const FIREFLY: Palette = Palette {
    void: 0x19152e,
    spine: 0x312741,
    label: 0xffc365,
    ink: 0x291832,
    chalk: 0xffefd0,
    dust: 0xb9e8d8,
    keycap: 0x334557,
    alert: 0xff8979,
    on_alert: 0x291832,
    label_dust: 0x583139,
    off: 0x66556e,
    text: 0xfff6df,
    soft: 0xffefd0,
    quiet: 0xdec5d8,
    pill: 0x16363e,
    chip: 0xffce79,
    band: 0x67334c,
    select: 0xffc365,
    amber: 0xffaa78,
    star: 0xffdf77,
    split_bg: 0x221b36,
    split_dim: 0xead6e8,
    on_wash: 0xfff9e9,
    t: 0,
};

/// Olive: calm olive and khaki greens on a dark olive page, cream letters, a bright olive selection.
pub const OLIVE: Palette = Palette {
    void: 0x1a1d10,
    spine: 0x2a2f19,
    label: 0xeee8c8,
    ink: 0x1a1d10,
    chalk: 0xeee8cc,
    dust: 0xb8b68c,
    keycap: 0x3a4022,
    alert: 0xf07a55,
    on_alert: 0x1a1d10,
    label_dust: 0x3f4426,
    off: 0x666a44,
    text: 0xf8f4dc,
    soft: 0xe4dfbf,
    quiet: 0xc6c39c,
    pill: 0x2a2f19,
    chip: 0xd6d3a4,
    band: 0x55603a,
    select: 0xb9c65a,
    amber: 0xe6be5c,
    star: 0xffd35a,
    split_bg: 0x22261a,
    split_dim: 0xc9c7a0,
    on_wash: 0xffffff,
    t: 0,
};

/// Famicom: the console's deep red as a maroon page, its off-white letters, gold for the selection and the accents.
pub const FAMICOM: Palette = Palette {
    void: 0x2a0b0f,
    spine: 0x3d1218,
    label: 0xf5ecd4,
    ink: 0x2a0b0f,
    chalk: 0xf6ecd6,
    dust: 0xd9bd8c,
    keycap: 0x52191f,
    alert: 0xff8a5c,
    on_alert: 0x2a0b0f,
    label_dust: 0x5a2027,
    off: 0x7d4a4c,
    text: 0xfff7e6,
    soft: 0xf0e2c4,
    quiet: 0xdcc6a2,
    pill: 0x3d1218,
    chip: 0xeedcb0,
    band: 0x6e2028,
    select: 0xe0b040,
    amber: 0xf2c55a,
    star: 0xffd34d,
    split_bg: 0x320f13,
    split_dim: 0xd8c0a0,
    on_wash: 0xffffff,
    t: 0,
};

/// Light: pocket-ui's warm paper (`palette::LIGHT`) with a caramel selection and taupe key chips, both clear on the
/// page with dark letters on them (the mini writes `ink` on its chips, where the big shelf writes `pill`). The windows
/// are a shade lighter and the chips a shade deeper, so a selected row in a window stands out at 3:1 as on the page.
pub const LIGHT: Palette = Palette { ink: 0x0c0b09, label_dust: 0x14120f, chip: 0x917a5c, pill: 0xe8e3d9, select: 0xc0703a, amber: 0x7a4c08, ..pocket_ui::palette::LIGHT };

/// The four soft colours of pocket-ui 0.11.1 (`palette::ROSE`, `BERRY`, `LAGOON`, `HONEY`, their dark page), each with
/// Retro's selection bar in the theme's own hue (`retro::ROSE` and on: a light bar with dark letters), which the mini
/// paints in Retro and Barlow alike. One hue carried through the spines, the selection, the key chips and the accents.
pub const ROSE: Palette = Palette {
    void: 0x1e1317,
    spine: 0x33212a,
    label: 0xf7e3ea,
    ink: 0x2a1219,
    chalk: 0xf1dfe5,
    dust: 0xc29fab,
    keycap: 0x47303b,
    alert: 0xf0786a,
    on_alert: pocket_ui::palette::INK,
    label_dust: 0x4c2836,
    off: 0x5e4551,
    text: 0xffffff,
    soft: 0xedd8df,
    quiet: 0xcbabb6,
    pill: 0x2c1c23,
    chip: 0xeeaacb,
    band: 0x95467a,
    select: 0xe88aab,
    amber: 0xf4a6c8,
    star: 0xffc9d8,
    split_bg: 0x24171c,
    split_dim: 0xcfb2bc,
    on_wash: 0xffffff,
    t: 0,
};

pub const BERRY: Palette = Palette {
    void: 0x1d0e11,
    spine: 0x33191e,
    label: 0xf6e3e2,
    ink: 0x241010,
    chalk: 0xefdcdc,
    dust: 0xc09699,
    keycap: 0x4a242a,
    alert: 0xffa06a,
    on_alert: pocket_ui::palette::INK,
    label_dust: 0x46201d,
    off: 0x5c3a3f,
    text: 0xffffff,
    soft: 0xebd5d6,
    quiet: 0xcaa4a7,
    pill: 0x2b1418,
    chip: 0xee8c80,
    band: 0x962424,
    select: 0xec7f72,
    amber: 0xf58a78,
    star: 0xffc46b,
    split_bg: 0x231114,
    split_dim: 0xcbabae,
    on_wash: 0xffffff,
    t: 0,
};

pub const LAGOON: Palette = Palette {
    void: 0x0a1918,
    spine: 0x16302d,
    label: 0xdff5ef,
    ink: 0x0c1a18,
    chalk: 0xd9ece8,
    dust: 0x8fb3ab,
    keycap: 0x1f423d,
    alert: 0xf0786a,
    on_alert: pocket_ui::palette::INK,
    label_dust: 0x183d36,
    off: 0x3e5a55,
    text: 0xffffff,
    soft: 0xd2e6e1,
    quiet: 0xa6c4bd,
    pill: 0x12282a,
    chip: 0x5fd3bd,
    band: 0x17706a,
    select: 0x55cdb8,
    amber: 0x5fe0c8,
    star: 0xa8f0e0,
    split_bg: 0x0d1f1e,
    split_dim: 0xa9c6bf,
    on_wash: 0xffffff,
    t: 0,
};

pub const HONEY: Palette = Palette {
    void: 0x1c160b,
    spine: 0x302719,
    label: 0xf6ead0,
    ink: 0x221a0c,
    chalk: 0xf0e6cf,
    dust: 0xbfae8a,
    keycap: 0x463a20,
    alert: 0xf0786a,
    on_alert: pocket_ui::palette::INK,
    label_dust: 0x463612,
    off: 0x5e5038,
    text: 0xffffff,
    soft: 0xece0c6,
    quiet: 0xcab896,
    pill: 0x2a2215,
    chip: 0xe8c060,
    band: 0x86661a,
    select: 0xe8b84a,
    amber: 0xf2c14e,
    star: 0xffd86b,
    split_bg: 0x221b10,
    split_dim: 0xcdbd9c,
    on_wash: 0xffffff,
    t: 0,
};

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Settings {
    /// None: Allium's language.
    pub lang: Option<Lang>,
    pub style: Style,
    pub text_size: TextSize,
    pub colours: Colours,
    pub sounds: bool,
    pub sealed: bool,
    /// Box art for games without any, fetched while Wi-Fi is on (`boxart`).
    pub box_art: bool,
    /// Settings > pocket-ui covers only: the card's `Imgs/` pictures are passed over, only covers pocket-ui saved show
    /// (`library::ImgIndex::cover_path_with`). Off by default: `Imgs/` comes first.
    #[serde(default)]
    pub ignore_imgs: bool,
    /// Real spines (and covers the libretro collection lacks) from ScreenScraper while Wi-Fi is on (`scraper`).
    pub screenscraper: bool,
    /// Allium's stars were taken over once (the first start); after that our own Favourites are the list.
    pub took_allium_stars: bool,
    /// Battery saves kept in step with the player's RomM server (`romm`), when one is set up.
    pub romm_saves: bool,
    /// The brightness chosen here (1 to 10) and alliumd's own saved value when it was chosen (`system::after_power_on`).
    pub light: Option<(u8, Option<u32>)>,
    /// Lived-in shelf: subtle deterministic case leans, uneven gaps and depth (`pocket_ui::lived_in`), off by default.
    pub lived_in: bool,
    /// GBA hardware model (`false`: Game Boy Advance, `true`: Game Boy Advance SP clamshell).
    pub gba_sp: bool,
    /// Chosen shell colours per console (`"gba" -> "milky"|"pink"`, `"gbc" -> "dandelion"`).
    pub console_colours: std::collections::BTreeMap<String, String>,
    /// Games play in pocket-ui mini's own player (`core`) where the system plays them in RetroArch; off: the system's
    /// own launcher (RetroArch with its menu, OnionOS's GameSwitcher) as before. On for a new install; a settings file
    /// from before it existed keeps the system's launcher (`load`), and a chosen Off always stays Off.
    pub builtin_player: bool,
    /// Chosen regional console names & looks (`"snes" -> "snes"|"snes-us"|"sfc"`, `"megadrive" -> "genesis"`, ...).
    pub console_names: std::collections::BTreeMap<String, String>,
    /// Just Play picks by pure chance instead of Playing now, new favourites, open games, completed ones last.
    pub just_play_chance: bool,
    /// The pet asleep on Home's shelf (`companion`): the cat unless chosen otherwise, as on the big pocket-ui.
    pub companion: crate::companion::Pet,
    /// Settings > Look & sound > Clock: the time at the top on 24 hours ("14:55") or 12 ("2:55 PM"), as pocket-ui's
    /// `status_corner::ClockFormat` writes it ("24h", "12h"). A value the mini does not know is 24 hours, never a file read
    /// as empty.
    #[serde(deserialize_with = "lenient_clock")]
    pub clock: ClockFormat,
    /// The short first-start guide (`ui::Screen::Setup`) was finished or skipped. A settings file from before the guide
    /// existed counts as done (`load`): a player who already set the shelf up never sees it unasked.
    pub setup_done: bool,
    #[serde(skip)]
    file: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            lang: None,
            style: Style::Retro,
            text_size: TextSize::Normal,
            colours: Colours::Cocoa,
            sounds: true,
            sealed: true,
            box_art: true,
            ignore_imgs: false,
            screenscraper: true,
            took_allium_stars: false,
            romm_saves: true,
            light: None,
            lived_in: false,
            gba_sp: false,
            builtin_player: true,
            console_colours: std::collections::BTreeMap::new(),
            console_names: std::collections::BTreeMap::new(),
            just_play_chance: false,
            companion: crate::companion::Pet::Cat,
            clock: ClockFormat::H24,
            setup_done: false,
            file: None,
        }
    }
}

/// The rows of Settings, across its four categories.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    TextSize,
    Language,
    Letters,
    Colours,
    /// Organic lived-in shelf layout (leaning spines, breathing gaps, subtle depth).
    LivedIn,
    /// The pet asleep on Home's shelf (`companion`): Off, Cat, Jack Russell, Maltese.
    Companion,
    /// How the time at the top reads: 24 or 12 hours (`ClockFormat`, pocket-ui's Screen & sound > Clock).
    ClockFormat,
    /// The screen's light, as Allium sets it (`bright`): 1 to 10, at once.
    Brightness,
    Sounds,
    Sealed,
    ShelfSpace,
    /// How Just Play picks: knowing the collection (Smart) or by pure chance.
    JustPlayPicks,
    /// Console hardware models, shell colours and regional names/looks (`parity`).
    ConsoleLooks,
    /// The built-in player (`core`): Off (the system's launcher) or On (beta).
    BuiltinPlayer,
    /// Default picture fit for the built-in player (`player.json`).
    PlayerPicture,
    /// Default visual look for the built-in player (`player.json`).
    PlayerLook,
    /// Micro-Rewind (MENU + L2) for the built-in player (`player.json`).
    PlayerRewind,
    /// Automatic resume on game open/exit for the built-in player (`player.json`).
    PlayerAutoResume,
    /// Wi-Fi scanner and manager (`wifi_ui`).
    Wifi,
    /// Pocket Sync with another pocket-ui handheld (`pocket_sync_ui`): pairing, a recent game's save on demand.
    PocketSync,
    /// Allium SSH service (`wifi.json` `"ssh"` + `ssh-on.sh`/`ssh-off.sh`).
    Ssh,
    /// Allium Web file browser (`wifi.json` `"web_file_browser"` + `dufs-on.sh`/`dufs-off.sh`).
    WebFileBrowser,
    /// Allium FTP service (`wifi.json` `"ftp"` + `ftp-on.sh`/`ftp-off.sh`).
    Ftp,
    BoxArt,
    /// pocket-ui's covers instead of the card's `Imgs/` pictures (`Settings::ignore_imgs`); works without Wi-Fi too.
    OwnBoxArt,
    /// ScreenScraper's spines and covers: switched on and off, the account it asks as.
    ScreenScraper,
    /// RomM: its page (the save sync, the server's games not on the card).
    Romm,
    Updates,
    /// What comes at power on and after a game: Allium's list or pocket-ui mini (`home`).
    Home,
    /// Live SD storage, battery, Wi-Fi IP/SSID, version, OS and log path info page.
    SystemInfo,
    /// Allium's own list (or OnionOS's menu): the way there that does not depend on MENU.
    Allium,
    /// The clock set over Wi-Fi at each start, as Allium's NTP switch does it (`clock`).
    Clock,
    /// Allium's sleep timer (`power`): off or after a few minutes without a button.
    Sleep,
    /// The version, the card's free space and the memory in use.
    About,
    /// The battery's charge (Device page only): read-only, "Not readable" when the handheld does not say.
    Battery,
}

/// The top-level Settings categories shown on the Settings hub page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Look,
    Games,
    Connections,
    System,
    /// The Device page (MENU on Home, then Device): battery, storage, Wi-Fi, light, clock, sleep and updates in one
    /// place, only what this handheld and its system support (`device_rows`). Not a Settings hub entry.
    Device,
}

impl Category {
    pub fn name(self) -> &'static str {
        match self {
            Category::Look => "Look & sound",
            Category::Games => "Games & player",
            Category::Connections => "Connections",
            Category::System => "System & updates",
            Category::Device => "Device",
        }
    }

    pub fn about(self, has: Has) -> &'static str {
        match self {
            Category::Look => "Colours, fonts, text size, brightness, sounds",
            Category::Games => "Built-in player, looks, box art, RomM",
            Category::Connections if has.onion => "Wi-Fi networks",
            Category::Connections => "Wi-Fi, SSH, file transfer, clock",
            Category::System => "Sleep, startup, updates, storage",
            Category::Device => "Battery, storage, Wi-Fi, light, clock and updates",
        }
    }
}

/// Legacy alias kept aligned with the four Settings categories.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Look,
    Games,
    Connections,
    System,
}

impl Section {
    pub fn name(self) -> &'static str {
        match self {
            Section::Look => "Look & sound",
            Section::Games => "Games & player",
            Section::Connections => "Connections",
            Section::System => "System & updates",
        }
    }
}

/// What this handheld and this build have, for the categories and rows Settings shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Has {
    /// A Wi-Fi chip (not the Mini v4).
    pub wifi: bool,
    /// pocket-ui's ScreenScraper id is in the build (`scraper::available`).
    pub screenscraper: bool,
    /// Allium's launcher is on the card (the startup screen can be switched).
    pub home: bool,
    /// The card runs OnionOS (`os`): Allium's own switches (services, clock, sleep) are not there.
    pub onion: bool,
    /// Allium's `state/wifi.json` is present on an Allium card (SSH, Web file browser, FTP toggles).
    pub allium_services: bool,
    /// A host launcher menu (Allium's list or OnionOS's menu) can be handed back to (`App::allium_list`).
    pub host_menu: bool,
    /// The screen's light can be set here (`system::duty_file`).
    pub light: bool,
}

/// Categories shown on the Settings hub page: `Connections` is omitted on devices without a Wi-Fi chip (Mini v4).
pub fn categories(has: Has) -> Vec<Category> {
    let mut v = vec![Category::Look, Category::Games];
    if has.wifi {
        v.push(Category::Connections);
    }
    v.push(Category::System);
    v
}

/// The Device page's rows on this handheld: only what it and its system really support. The battery and the card's
/// storage always (they say "Not readable" when unknown, never an empty gap); Wi-Fi only with a chip; the light only
/// where it can be set; the sleep timer only on Allium (OnionOS keeps its own); the clock's format and updates always.
pub fn device_rows(has: Has) -> Vec<Row> {
    let mut v = vec![Row::Battery, Row::SystemInfo];
    if has.wifi {
        v.push(Row::Wifi);
    }
    if has.light {
        v.push(Row::Brightness);
    }
    v.push(Row::ClockFormat);
    if !has.onion {
        v.push(Row::Sleep);
    }
    v.push(Row::Updates);
    v
}

/// Rows inside a single Settings category on this handheld.
pub fn category_rows(cat: Category, has: Has) -> Vec<Row> {
    match cat {
        Category::Device => device_rows(has),
        Category::Look => vec![
            Row::Colours,
            Row::Letters,
            Row::TextSize,
            Row::LivedIn,
            Row::Companion,
            Row::ClockFormat,
            Row::Brightness,
            Row::Sounds,
            Row::Language,
        ],
        Category::Games => {
            let mut v = vec![
                Row::BuiltinPlayer,
                Row::PlayerPicture,
                Row::PlayerLook,
                Row::PlayerRewind,
                Row::PlayerAutoResume,
                Row::ConsoleLooks,
                Row::Sealed,
                Row::JustPlayPicks,
            ];
            if cfg!(feature = "shelf-space") {
                v.push(Row::ShelfSpace);
            }
            if has.wifi {
                v.push(Row::BoxArt);
            }
            v.push(Row::OwnBoxArt);
            if has.wifi {
                if has.screenscraper {
                    v.push(Row::ScreenScraper);
                }
                v.push(Row::Romm);
            }
            v
        }
        Category::Connections => {
            if !has.wifi {
                return Vec::new();
            }
            let mut v = vec![Row::Wifi, Row::PocketSync];
            if !has.onion && has.allium_services {
                v.push(Row::Ssh);
                v.push(Row::WebFileBrowser);
                v.push(Row::Ftp);
            }
            if !has.onion {
                v.push(Row::Clock);
            }
            v
        }
        Category::System => {
            let mut v = Vec::new();
            if !has.onion {
                v.push(Row::Sleep);
            }
            if has.home {
                v.push(Row::Home);
            }
            v.push(Row::Updates);
            v.push(Row::SystemInfo);
            if has.host_menu {
                v.push(Row::Allium);
            }
            v.push(Row::About);
            v
        }
    }
}

/// Every Settings row on this handheld across all visible categories, in category order.
pub fn rows(has: Has) -> Vec<Row> {
    categories(has).into_iter().flat_map(|c| category_rows(c, has)).collect()
}

impl Row {
    /// The top-level category this row belongs to.
    pub fn category(self) -> Category {
        match self {
            Row::Colours
            | Row::Letters
            | Row::TextSize
            | Row::LivedIn
            | Row::Companion
            | Row::ClockFormat
            | Row::Brightness
            | Row::Sounds
            | Row::Language => Category::Look,
            Row::BuiltinPlayer
            | Row::PlayerPicture
            | Row::PlayerLook
            | Row::PlayerRewind
            | Row::PlayerAutoResume
            | Row::ConsoleLooks
            | Row::Sealed
            | Row::JustPlayPicks
            | Row::ShelfSpace
            | Row::BoxArt
            | Row::OwnBoxArt
            | Row::ScreenScraper
            | Row::Romm => Category::Games,
            Row::Wifi | Row::PocketSync | Row::Ssh | Row::WebFileBrowser | Row::Ftp | Row::Clock => Category::Connections,
            Row::Sleep | Row::Home | Row::Updates | Row::SystemInfo | Row::Allium | Row::About => Category::System,
            Row::Battery => Category::Device,
        }
    }

    /// The section this row stands under.
    pub fn section(self) -> Section {
        match self.category() {
            Category::Look => Section::Look,
            Category::Games => Section::Games,
            Category::Connections => Section::Connections,
            Category::System | Category::Device => Section::System,
        }
    }

    /// True when Left and Right walk this row through three values or more (a slider, a list of choices): a held
    /// Left or Right repeats there. Every other row (a switch, a two-way choice, a page or an action) takes one step
    /// per press, never flickers while held (`ui::App::held_acts`).
    pub fn walks(self) -> bool {
        matches!(
            self,
            Row::Brightness | Row::Language | Row::Colours | Row::Companion | Row::Sleep | Row::ShelfSpace | Row::PlayerPicture | Row::PlayerLook
        )
    }

    /// True when pressing A on this row opens a subpage, action or external menu rather than cycling a value in place.
    pub fn opens_page(self) -> bool {
        matches!(self, Row::ConsoleLooks | Row::Romm | Row::Wifi | Row::Updates | Row::PocketSync | Row::SystemInfo | Row::Allium)
    }

    /// The row's name; `wifi`: the handheld has Wi-Fi.
    pub fn name(self, _wifi: bool) -> &'static str {
        match self {
            Row::TextSize => "Text size",
            Row::Brightness => "Brightness",
            Row::Clock | Row::ClockFormat => "Clock",
            Row::Sleep => "Sleep after",
            Row::About => "About pocket-ui mini",
            Row::Language => "Language",
            Row::Letters => "Letters",
            Row::Colours => "Colours",
            Row::LivedIn => "Lived-in shelf",
            Row::Companion => "Companion",
            Row::Sounds => "Sounds",
            Row::Sealed => "Sealed new games",
            Row::JustPlayPicks => "Just Play picks",
            Row::ShelfSpace => "Shelf space",
            Row::ConsoleLooks => "Console looks",
            Row::BuiltinPlayer => "Built-in player",
            Row::PlayerPicture => "Default picture",
            Row::PlayerLook => "Default look",
            Row::PlayerRewind => "Micro-Rewind",
            Row::PlayerAutoResume => "Auto-resume",
            Row::Wifi => "Wi-Fi",
            Row::PocketSync => "Pocket Sync",
            Row::Ssh => "SSH",
            Row::WebFileBrowser => "Web file browser",
            Row::Ftp => "FTP",
            Row::BoxArt => "Box art",
            Row::OwnBoxArt => "pocket-ui covers only",
            Row::ScreenScraper => "ScreenScraper",
            Row::Romm => "RomM",
            Row::Updates => "Updates",
            Row::Home => "Start at power on",
            Row::SystemInfo => "System & storage",
            Row::Allium => "Allium menu",
            Row::Battery => "Battery",
        }
    }

    /// The line under the row's name: what it does.
    pub fn about(self, _wifi: bool) -> &'static str {
        match self {
            Row::TextSize => "Larger letters on every page",
            Row::Brightness | Row::Clock | Row::Sleep | Row::About => "",
            Row::Language => "",
            Row::Letters => "Retro pixel letters or Barlow",
            Row::Colours => "",
            Row::LivedIn => "Cases lean a little, with uneven spaces",
            Row::Companion => "Naps on the shelf where there is room",
            Row::ClockFormat => "",
            Row::Sounds => "Soft sounds for the cases and the menus",
            Row::Sealed => "In its film until its first start",
            Row::JustPlayPicks => "Playing now and favourites first, or pure chance",
            Row::ShelfSpace => "Recent games on the shelf, the rest in the crate",
            Row::ConsoleLooks => "Hardware colours, models and regional names",
            Row::BuiltinPlayer => "Best for Game Boy, NES, SNES, Mega Drive",
            Row::PlayerPicture => "Aspect, integer or full screen",
            Row::PlayerLook => "Pixel Transparency is for GB, GBC and GBA",
            Row::PlayerRewind => "Hold MENU + L2 to rewind",
            Row::PlayerAutoResume => "Pick up where you left off",
            Row::Wifi => "Scan, connect and manage Wi-Fi networks",
            Row::PocketSync => "Saves in step with your other pocket-ui handheld",
            Row::Ssh => "Remote shell access over Wi-Fi",
            Row::WebFileBrowser => "Browse and copy card files from a web browser",
            Row::Ftp => "Transfer games and saves over FTP",
            Row::BoxArt => "",
            Row::OwnBoxArt => "Ignore Imgs/ and use pocket-ui covers",
            Row::ScreenScraper => "",
            Row::Romm => "",
            Row::Updates => "",
            Row::Home => "",
            Row::SystemInfo => "Card space, battery, Wi-Fi IP, version and log path",
            Row::Allium => "Allium's own list and settings",
            Row::Battery => "",
        }
    }
}

impl Settings {
    pub fn load(data_dir: &Path) -> Settings {
        let file = data_dir.join("settings.json");
        let bytes = std::fs::read(&file).ok();
        let mut s: Settings = bytes.as_deref().and_then(|b| serde_json::from_slice(b).ok()).unwrap_or_default();
        let old = bytes.as_deref().and_then(|b| serde_json::from_slice::<serde_json::Value>(b).ok());
        // A file written before the first-start guide existed: this player set the shelf up long ago.
        if old.as_ref().is_some_and(|v| v.get("setup_done").is_none()) {
            s.setup_done = true;
        }
        // A file written before the built-in player existed: games keep going the way this player knows.
        if old.as_ref().is_some_and(|v| v.get("builtin_player").is_none()) {
            s.builtin_player = false;
        }
        s.console_colours = crate::parity::valid_console_colours(&s.console_colours);
        s.file = Some(file);
        s
    }

    pub fn save(&self) {
        if let Some(f) = &self.file {
            let _ = pocket_ui::fsutil::write_atomic(f, serde_json::to_string_pretty(self).unwrap_or_default().as_bytes());
        }
    }
}

/// Settings › Sleep after: Off (0) or minutes without a button, as Allium's own timer counts them.
pub const SLEEP_CHOICES: [i32; 5] = [0, 2, 5, 10, 30];

/// The next sleep choice from `now` (a value Allium set that is not a choice goes to the next one up or down).
pub fn next_sleep(now: i32, dir: i32) -> i32 {
    if dir > 0 {
        SLEEP_CHOICES.iter().copied().find(|c| *c > now).unwrap_or(SLEEP_CHOICES[0])
    } else {
        SLEEP_CHOICES.iter().rev().copied().find(|c| *c < now).unwrap_or(SLEEP_CHOICES[SLEEP_CHOICES.len() - 1])
    }
}

/// The next Shelf space choice: Off, 10, 20, 50, round (`dir` +1 or -1).
pub fn next_limit(now: Option<u32>, dir: i32) -> Option<u32> {
    let choices: Vec<Option<u32>> = std::iter::once(None).chain(crate::space::CHOICES.iter().map(|n| Some(*n))).collect();
    let at = choices.iter().position(|c| *c == now).unwrap_or(0) as i32;
    choices[(at + dir).rem_euclid(choices.len() as i32) as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_come_back_as_they_were_left_and_start_with_everything_on() {
        let d = std::env::temp_dir().join(format!("mini-settings-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let mut s = Settings::load(&d);
        assert!(s.sounds && s.sealed && s.box_art && s.lang.is_none());
        assert_eq!((s.style, s.colours), (Style::Retro, Colours::Cocoa));
        s.sounds = false;
        s.lang = Some(Lang::De);
        s.style = Style::Barlow;
        s.colours = Colours::Light;
        s.save();
        let back = Settings::load(&d);
        assert!(!back.sounds);
        assert_eq!(back.lang, Some(Lang::De));
        assert_eq!((back.style, back.colours), (Style::Barlow, Colours::Light));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn an_older_settings_file_keeps_its_choices_and_gets_the_new_ones_at_their_defaults() {
        let d = std::env::temp_dir().join(format!("mini-settings-old-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("settings.json"), r#"{"lang":null,"sounds":false,"sealed":true,"took_allium_stars":true}"#).unwrap();
        let s = Settings::load(&d);
        assert!(!s.sounds && s.took_allium_stars && s.box_art);
        assert_eq!(s.colours, Colours::Cocoa);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// pocket-ui covers only: off on a new card and for a settings file from before it existed (`Imgs/` stays first), kept once
    /// chosen, and offered without a Wi-Fi chip too: covers copied onto the card need no network.
    #[test]
    fn own_box_art_is_off_until_chosen_and_there_without_wi_fi() {
        let d = std::env::temp_dir().join(format!("mini-settings-own-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        assert!(!Settings::load(&d).ignore_imgs, "a new card");
        std::fs::write(d.join("settings.json"), r#"{"lang":"de","sounds":false,"box_art":false,"screenscraper":true}"#).unwrap();
        let mut s = Settings::load(&d);
        assert_eq!((s.ignore_imgs, s.lang, s.sounds, s.box_art), (false, Some(Lang::De), false, false), "an older file keeps its choices");
        s.ignore_imgs = true;
        s.save();
        assert!(Settings::load(&d).ignore_imgs);
        for wifi in [false, true] {
            for screenscraper in [false, true] {
                let rows = category_rows(Category::Games, Has { wifi, screenscraper, ..Has::default() });
                assert_eq!(rows.iter().filter(|r| **r == Row::OwnBoxArt).count(), 1, "Wi-Fi {wifi}");
            }
        }
        assert!(!Row::OwnBoxArt.walks(), "a switch: one step per press");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_new_install_plays_in_the_built_in_player_and_a_chosen_off_or_an_older_file_stays_off() {
        let d = std::env::temp_dir().join(format!("mini-settings-player-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        assert!(Settings::default().builtin_player);
        assert!(Settings::load(&d).builtin_player, "no settings file yet: a new install");
        let mut s = Settings::load(&d);
        s.builtin_player = false;
        s.save();
        assert!(!Settings::load(&d).builtin_player, "Off chosen in Settings stays Off");
        std::fs::write(d.join("settings.json"), r#"{"sounds":true,"builtin_player":false,"setup_done":true}"#).unwrap();
        assert!(!Settings::load(&d).builtin_player, "an explicit false is kept");
        std::fs::write(d.join("settings.json"), r#"{"sounds":true,"builtin_player":true}"#).unwrap();
        assert!(Settings::load(&d).builtin_player);
        std::fs::write(d.join("settings.json"), r#"{"sounds":true,"setup_done":true}"#).unwrap();
        assert!(!Settings::load(&d).builtin_player, "a file from before the player keeps the system's launcher");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn without_wi_fi_there_is_no_box_art_row_and_allium_s_row_says_no_wi_fi() {
        assert!(rows(Has { wifi: true, ..Has::default() }).contains(&Row::BoxArt));
        assert!(!rows(Has::default()).contains(&Row::BoxArt));
        assert!(!Row::Allium.name(false).contains("Wi-Fi"));
        assert!(rows(Has::default()).contains(&Row::Updates), "an update file on the card works without Wi-Fi");
        // ScreenScraper: only with Wi-Fi and the id in the build; the home screen only with Allium on the card.
        assert!(rows(Has { wifi: true, screenscraper: true, ..Has::default() }).contains(&Row::ScreenScraper));
        assert!(!rows(Has { wifi: false, screenscraper: true, ..Has::default() }).contains(&Row::ScreenScraper), "Mini v4: zero network");
        assert!(!rows(Has { wifi: true, screenscraper: false, ..Has::default() }).contains(&Row::ScreenScraper));
        assert!(rows(Has { home: true, ..Has::default() }).contains(&Row::Home));
        assert!(!rows(Has::default()).contains(&Row::Home));
        // Wi-Fi's switch and RomM: only on a handheld with Wi-Fi (the Mini v4 has neither row).
        assert!(rows(Has { host_menu: true, ..Has::default() }).contains(&Row::Allium));
        assert!(!rows(Has::default()).contains(&Row::Allium), "missing host menu row is hidden");
        assert!(rows(Has { wifi: true, ..Has::default() }).contains(&Row::Wifi));
        assert!(rows(Has { wifi: true, ..Has::default() }).contains(&Row::Romm));
        assert!(!rows(Has::default()).contains(&Row::Wifi));
        assert!(!rows(Has::default()).contains(&Row::Romm));
    }

    /// Settings > Look & sound > Clock: 24 hours on a new card and for a value the mini does not know (the rest of the
    /// file kept), 12 hours written as pocket-ui writes it ("12h") and read back.
    #[test]
    fn the_clock_is_24_hours_until_switched_and_a_wrong_value_costs_only_the_clock() {
        let d = std::env::temp_dir().join(format!("mini-settings-clock-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(Settings::load(&d).clock, ClockFormat::H24, "a new card: 24 hours");
        std::fs::write(d.join("settings.json"), r#"{"lang":"de","sounds":false,"colours":"Honey","clock":"13h"}"#).unwrap();
        let s = Settings::load(&d);
        assert_eq!((s.clock, s.lang, s.sounds, s.colours), (ClockFormat::H24, Some(Lang::De), false, Colours::Honey));
        let mut s = s;
        s.clock = ClockFormat::H12;
        s.save();
        assert!(std::fs::read_to_string(d.join("settings.json")).unwrap().contains(r#""clock": "12h""#));
        assert_eq!(Settings::load(&d).clock, ClockFormat::H12);
        for (h, m, twelve, full) in [(0, 5, "12:05 AM", "00:05"), (9, 7, "9:07 AM", "09:07"), (12, 0, "12:00 PM", "12:00"), (13, 28, "1:28 PM", "13:28"), (23, 59, "11:59 PM", "23:59")] {
            assert_eq!(clock_words(ClockFormat::H12, h, m), twelve);
            assert_eq!(clock_words(ClockFormat::H24, h, m), full);
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn colours_go_round() {
        assert_eq!(Colours::Cocoa.step(1), Colours::Olive);
        assert_eq!(Colours::Olive.step(1), Colours::Famicom);
        assert_eq!(Colours::Famicom.step(1), Colours::Light);
        assert_eq!(Colours::Light.step(1), Colours::Rose);
        assert_eq!(Colours::Rose.step(1), Colours::Berry);
        assert_eq!(Colours::Berry.step(1), Colours::Lagoon);
        assert_eq!(Colours::Lagoon.step(1), Colours::Honey);
        assert_eq!(Colours::Honey.step(1), Colours::Firefly);
        assert_eq!(Colours::Cocoa.step(-1), Colours::Firefly);
        assert_eq!(Colours::Firefly.step(1), Colours::Cocoa);
        for c in Colours::ALL {
            assert_eq!(serde_json::from_str::<Colours>(&serde_json::to_string(&c).unwrap()).unwrap(), c);
        }
    }

    /// The colours "Dark" (offered before Olive and Famicom) come back as Cocoa, every other choice as it was; a name
    /// the mini does not know is Cocoa too, never a file read as empty.
    #[test]
    fn a_settings_file_with_the_old_dark_colours_keeps_everything_else_and_lands_on_cocoa() {
        let d = std::env::temp_dir().join(format!("mini-settings-dark-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let mut s = Settings::load(&d);
        (s.lang, s.style, s.colours) = (Some(Lang::De), Style::Barlow, Colours::Olive);
        (s.sounds, s.sealed, s.box_art, s.screenscraper, s.took_allium_stars, s.romm_saves) = (false, false, false, false, true, false);
        s.save();
        let saved = std::fs::read_to_string(d.join("settings.json")).unwrap();
        assert!(saved.contains(r#""colours": "Olive""#), "{saved}");
        for old in ["Dark", "Midnight"] {
            std::fs::write(d.join("settings.json"), saved.replace(r#""colours": "Olive""#, &format!(r#""colours": "{old}""#))).unwrap();
            let s = Settings::load(&d);
            assert_eq!(s.colours, Colours::Cocoa, "{old}");
            assert_eq!((s.lang, s.style), (Some(Lang::De), Style::Barlow), "{old}");
            assert!(!s.sounds && !s.sealed && !s.box_art && !s.screenscraper && s.took_allium_stars && !s.romm_saves, "{old}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Every pair of colours the mini writes in, WCAG AA (4.5:1) in all five colours: the page's and the windows'
    /// letters (`text`, `chalk`, `dust`, `quiet`, `soft`, `amber` on `void` and `pill`), and the dark letters on a
    /// selected row, a key chip, the label and the selection (`ink`, and `label_dust` under a selected row). The
    /// selection and the key chips stand out from the page at 3:1 (WCAG's non-text contrast). `off` is left out:
    /// rows that can't be used, which WCAG exempts. Allium's themes use the same colours (`theme`).
    #[test]
    fn every_colours_choice_is_readable_wcag_aa() {
        use pocket_ui::palette::contrast;
        let mut low = Vec::new();
        for c in Colours::ALL {
            let p = c.palette();
            let mut pairs = Vec::new();
            for (what, fg) in [("text", p.text), ("chalk", p.chalk), ("dust", p.dust), ("quiet", p.quiet), ("soft", p.soft), ("amber", p.amber)] {
                pairs.push((what, "the page", fg, p.void));
                pairs.push((what, "a window", fg, p.pill));
            }
            for (on, bg) in [("a key chip", p.chip), ("the label", p.label), ("the selection", p.select)] {
                pairs.push(("ink", on, p.ink, bg));
            }
            pairs.push(("label dust", "a key chip", p.label_dust, p.chip));
            pairs.push(("label dust", "the label", p.label_dust, p.label));
            for (what, on, fg, bg) in pairs {
                let r = contrast(fg, bg);
                if r < 4.5 {
                    low.push(format!("{}: {what} on {on}: {fg:06x} on {bg:06x} is {r:.2}:1", c.name()));
                }
            }
            for (what, fg) in [("the selection", p.select), ("a key chip", p.chip)] {
                let r = contrast(fg, p.void);
                if r < 3.0 {
                    low.push(format!("{}: {what} on the page: {fg:06x} on {:06x} is {r:.2}:1 (3:1 needed)", c.name(), p.void));
                }
            }
        }
        assert!(low.is_empty(), "too low:\n{}", low.join("\n"));
        // Nine looks of their own: a page colour each, Light the only light one.
        let pages: std::collections::HashSet<u32> = Colours::ALL.iter().map(|c| c.palette().void).collect();
        assert_eq!(pages.len(), Colours::ALL.len());
        for c in Colours::ALL {
            assert_eq!(pocket_ui::palette::luminance(c.palette().void) > 0.5, c == Colours::Light, "{}", c.name());
        }
    }

    /// Firefly never looks like another choice side by side: of the four surfaces a player sees most (the page, a
    /// window, the selected row's chip, the shelf's selection), at least three differ clearly from every other choice's
    /// (one channel 24 or more apart, or 15 ΔE), and it is the only violet page (blue its strongest channel; Lagoon's
    /// sea page leans green), so it never reads as a darker Cocoa. Every other pair still differs on one surface at
    /// least, and the four soft colours (Rose, Berry, Lagoon, Honey) on two: the selection and the key chips carry
    /// their hue.
    #[test]
    fn every_colours_choice_looks_different_from_every_other() {
        // Clearly apart: one channel 24 or more, or 15 CIELAB ΔE (CIE76, as pocket-ui's own theme test measures), which
        // also sees a change of hue on a dark page (Honey's brown and Famicom's maroon, Lagoon's sea and Firefly's dusk).
        let lab = |c: u32| -> [f64; 3] {
            let lin = |s: u32| {
                let v = ((c >> s) & 0xff) as f64 / 255.0;
                if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            let (r, g, b) = (lin(16), lin(8), lin(0));
            let f = |t: f64| if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 };
            let (fx, fy, fz) = (f((r * 0.4124 + g * 0.3576 + b * 0.1805) / 0.95047), f(r * 0.2126 + g * 0.7152 + b * 0.0722), f((r * 0.0193 + g * 0.1192 + b * 0.9505) / 1.08883));
            [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
        };
        let delta_e = |a: u32, b: u32| {
            let (x, y) = (lab(a), lab(b));
            ((x[0] - y[0]).powi(2) + (x[1] - y[1]).powi(2) + (x[2] - y[2]).powi(2)).sqrt()
        };
        let apart = |a: u32, b: u32| (0..3).any(|i| ((a >> (8 * i)) & 0xff).abs_diff((b >> (8 * i)) & 0xff) >= 24) || delta_e(a, b) >= 15.0;
        let mut alike = Vec::new();
        for (i, a) in Colours::ALL.iter().enumerate() {
            for b in &Colours::ALL[i + 1..] {
                let (p, q) = (a.palette(), b.palette());
                let differ = [(p.void, q.void), (p.pill, q.pill), (p.chip, q.chip), (p.select, q.select)].iter().filter(|(x, y)| apart(*x, *y)).count();
                let soft = |c: &Colours| matches!(c, Colours::Rose | Colours::Berry | Colours::Lagoon | Colours::Honey);
                let need = if *a == Colours::Firefly || *b == Colours::Firefly {
                    3
                } else if soft(a) || soft(b) {
                    2
                } else {
                    1
                };
                if differ < need {
                    alike.push(format!("{} and {}: only {differ} of 4 surfaces differ", a.name(), b.name()));
                }
            }
        }
        assert!(alike.is_empty(), "{}", alike.join("\n"));
        for c in Colours::ALL {
            let v = c.palette().void;
            let (r, g, b) = (v >> 16, (v >> 8) & 0xff, v & 0xff);
            assert_eq!(b > r && b > g, c == Colours::Firefly, "{}: page {v:06x}", c.name());
        }
    }

    #[cfg(feature = "shelf-space")]
    #[test]
    fn shelf_space_goes_round_off_10_20_50() {
        assert_eq!(next_limit(None, 1), Some(10));
        assert_eq!(next_limit(Some(50), 1), None);
        assert_eq!(next_limit(None, -1), Some(50));
        assert_eq!(next_limit(Some(20), -1), Some(10));
    }
}
