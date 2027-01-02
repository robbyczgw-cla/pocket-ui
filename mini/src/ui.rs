//! What pocket-ui mini shows, on one 750 x 560 canvas: Home (Continue, Recent, Favourites, the crate and the systems as
//! books on a shelf), a system's shelf (its games' cases as spines, the chosen one standing out with its front above),
//! the game card (the case large, its facts beside it, what the case knows of the save, Allium's picture of the last
//! saved state), the case turned (a two-frame flip to its back), the insert scene (what is inside the case going into the
//! console, a sealed case's film torn off first), Settings and the Stickers sheet. Painted only when something changed;
//! nothing moves while nothing is pressed.
//!
//! The room: the shelf's board, and with Shelf space on the crate's boxes on the floor (`pocket_ui::crate_scene`,
//! `pocket_ui::shelf_space`). Nothing floats: cases stand on the board or on a box's floor (`tests::nothing_floats…`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use pocket_ui::cabinet_art::{self as art_fx, Pic};
use pocket_ui::case_stickers::{CaseStickers, Kind as StickerKind};
use pocket_ui::favorites::Favorites;
use pocket_ui::gfx::{mix, Canvas};
use pocket_ui::library::System;
use pocket_ui::palette::Palette;
use pocket_ui::recents::Recents;
use crate::space::{self as shelf_space, ShelfSpace};
use pocket_ui::text::{Face, Text};

use crate::art::{Art, Item};
use crate::input::{Key, Press};
use crate::settings::{Row, Settings};
use crate::sound::{Sound, Sounds};
use crate::words::{self, t};

/// The screen the layout is drawn for (the Mini Flip's and the Mini v4's panel). Every length below is in these
/// pixels; another screen (the Mini Plus's 640 x 480) gets them scaled (`App::s`), the text at its own size.
pub const W: u32 = 750;
pub const H: u32 = 560;

/// The picture for a framebuffer of `fw` x `fh`: the layout's own 750 x 560 where it fits (a 752-wide mode leaves two
/// columns black), 640 x 480 on the Mini Plus and the first Mini, else the screen itself.
pub fn picture_for(fw: u32, fh: u32) -> (u32, u32) {
    if fw >= W && fh >= H {
        (W, H)
    } else if fw >= 640 && fh >= 480 {
        (640, 480)
    } else {
        (fw.max(320), fh.max(240))
    }
}

/// The Completed stamp's red (on every palette: it is ink on the case, not the page's).
const STAMP: u32 = 0xd94a3a;
/// The shelf board's top edge: the spines stand on it.
pub const BOARD_Y: i32 = 448;
/// The floor the crate's boxes stand on (the crate's page has no board).
#[cfg_attr(not(feature = "shelf-space"), allow(dead_code))]
pub const FLOOR_Y: i32 = 474;
const SPINE_GAP: i32 = 4;
const LEFT: i32 = 28;
/// How tall the cases stand on the shelf (the reference case: the GBA box's spine).
const SPINE_H: f32 = 182.0;
/// No spine stands taller (the header's front ends above it).
const SPINE_MAX: f32 = 196.0;
/// How far the chosen case is lifted off the board.
const LIFT: i32 = 14;
/// Home's books: how tall they stand and how far the chosen one is lifted.
const BOOK_H: i32 = 182;
const BOOK_LIFT: i32 = 12;
/// The clear gap between the header's last line of text and the top of the tallest case that can stand under it.
const CLEAR: i32 = 8;
/// How tall the chosen case's front is in the header, and on the game card.
const HEADER_FRONT_H: f32 = 176.0;
const CARD_FRONT_H: f32 = 330.0;
const CARD_FRONT_Y: i32 = 70;
const CARD_FRONT_W: f32 = 380.0;
/// The crate's boxes lower than the big shelf's (its wall about a quarter of a case, not half): on 560 lines the
/// spines' titles stay readable over the box.
#[cfg(feature = "shelf-space")]
fn box_k(k: f32) -> f32 {
    k * 0.55
}
/// Allium's picture of the last saved state on the card: its box.
const SHOT_BOX: (i32, i32) = (232, 150);
/// One Settings row with the line under it (the rows scroll: as many as fit are shown).
const SETTINGS_PITCH: i32 = 62;

/// The faces for Settings › Letters: Retro with only the faces it draws, or Barlow.
fn text_for(style: crate::settings::Style) -> Text {
    match style {
        crate::settings::Style::Retro => Text::retro_only(),
        crate::settings::Style::Barlow => Text::builtin(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shelf {
    /// The game played last, ready to go on: A starts it at once.
    Continue,
    /// Just Play: a game picked for you (`justplay`), shown on its card; A plays it, Right picks another.
    JustPlay,
    Recent,
    Favourites,
    /// The games not on the shelf (Shelf space on).
    Crate,
    /// What Search found (`search`), its chosen game played or opened from there.
    Found,
    System(usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Screen {
    Home,
    Shelf(Shelf),
    Card(Shelf),
    /// The card with the case turned: 0 turning from the front to the back, 1 turning back to the front (both over
    /// [`TURN`], on the clock like the insert scene), 2 its back.
    Back(Shelf, u8),
    /// The insert scene (`insert::Insert`), then the game starts.
    Insert(Shelf),
    /// Back from a game: its case comes up out of the dark and goes back to its place on the shelf (`EJECT`), then
    /// the shelf with that game chosen. Any button ends it at once.
    Eject(Shelf),
    /// Settings hub: the four categories (Look & sound, Games & player, Connections, System & updates).
    SettingsHub(usize),
    /// One Settings category page, with the selected row inside that category.
    Settings(crate::settings::Category, usize),
    /// Explicit confirmation dialog before downloading and installing an available update (`0`: Install now, `1`: Cancel).
    UpdateConfirm(usize),
    /// System & storage info page (Settings > System & updates > System & storage): allocated on open, dropped on leave.
    SystemInfo,
    /// The Stickers sheet over a game's card, the sticker chosen.
    Stickers(Shelf, usize),
    /// RomM (Settings > RomM): the save sync's switch and the server's games not on the card, the row chosen.
    Romm(usize),
    /// A game's guides and the player's notes (L on its card), over the card's shelf (`reader`).
    Read(Shelf),
    /// Search (Y on Home): the letters, what they found.
    Search,
    /// Console look & details page (X on a system book on Home, or Settings > Games > Console looks): hardware
    /// preview loaded on demand and dropped on exit (0 bytes persistent RAM on the shelf).
    Console(usize),
    /// Wi-Fi scanner and manager (Settings > System > Wi-Fi): allocated on open, dropped on leave (0 idle RAM).
    Wifi,
    /// Pocket Sync (Settings > Connections > Pocket Sync): pairing and a recent game's save on demand; the page is made
    /// on open and dropped on leave (nothing of it on the shelf).
    PocketSync,
    /// Compact Home quick-settings overlay (R on Home): Brightness, Wi-Fi, Sounds, Built-in player, Default look.
    QuickSettings(usize),
    /// A game's saves and check (DOWN on its card, `savecare`, `gamecheck`): the save, its copies, the action chosen.
    Care(Shelf, usize),
    /// The game's exported copies (`savecare::list`), the one chosen; A twice restores a checked one.
    Restore(Shelf, usize),
    /// The Game check's report for the game (`gamecheck`).
    Check(Shelf),
    /// The game's "Where was I?" line on the keyboard (Up on its card, `whereami`), over the card's shelf.
    Note(Shelf),
    /// pocket-ui mini's own menu (MENU on Home, `MenuItem`): Continue, back to the shelf, Settings, Device, the setup
    /// guide and, only when chosen, the way out to the system's own menu. The row chosen.
    SystemMenu(usize),
    /// The short first-start guide (`SETUP_PAGES`): its page (0 to 2) and the row chosen on it.
    Setup(u8, usize),
}

/// The rows of pocket-ui mini's own menu (MENU on Home), in their order; only those that apply are shown
/// (`App::system_menu_items`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuItem {
    /// Straight back into the game played last (as A on Continue).
    Continue,
    /// Close the menu: the shelf as it was.
    Shelf,
    Settings,
    /// The Device page (`settings::device_rows`).
    Device,
    /// The first-start guide again.
    Setup,
    /// Leave to Allium's list or OnionOS's menu: the app ends (only when a host menu is there).
    Leave,
}

/// The first-start guide's pages: the Settings rows each one sets, and the guide's own words under them.
pub const SETUP_PAGES: [&[Row]; 3] = [&[Row::Language, Row::Colours, Row::Letters, Row::TextSize], &[Row::Companion], &[Row::BuiltinPlayer]];

/// Why a game did not start, for the page shown at once (`App::start_failed`, `App::recover`): the game, the reason, what
/// the Game check (`gamecheck`) found missing, and which way can still play it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StartHelp {
    pub title: String,
    pub reason: String,
    /// The check's problems and notes, worst first (at most `START_HELP_LINES`), each with its file when there is one.
    pub lines: Vec<(crate::gamecheck::Level, String)>,
    /// Which player can still start it, in words ("The system's own launcher can start it: A").
    pub way: Option<String>,
    /// `way` names A (the system's own launcher): it is shown only while A still starts the game.
    pub way_on_a: bool,
}

/// The game a start failed for, exactly as it was asked for: its file, its system and its title. The failure page's
/// diagnosis and its A (the system's own launcher) belong to this game alone, never to whatever is first on Continue.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FailedGame {
    pub rom: PathBuf,
    pub system: String,
    pub title: String,
    /// The system's own launcher was tried after the player and did not start it either: A offers nothing more.
    pub system_tried: bool,
}

impl FailedGame {
    pub fn of(it: &Item) -> Self {
        FailedGame { rom: it.path.clone(), system: it.system.clone(), title: it.title.clone(), system_tried: false }
    }

    /// The variables the player leaves for the shelf it starts again (`core::play::back_failed`): the game's file,
    /// system and title, and whether the system's launcher was tried too.
    pub const ENV: [&'static str; 4] = ["POCKET_MINI_FAILURE_ROM", "POCKET_MINI_FAILURE_SYSTEM", "POCKET_MINI_FAILURE_TITLE", "POCKET_MINI_FAILURE_TRIED"];

    pub fn env_pairs(&self) -> Vec<(&'static str, std::ffi::OsString)> {
        let mut v = vec![(Self::ENV[0], self.rom.clone().into_os_string()), (Self::ENV[1], self.system.clone().into()), (Self::ENV[2], self.title.clone().into())];
        if self.system_tried {
            v.push((Self::ENV[3], "1".into()));
        }
        v
    }

    /// The game read back from those variables (`get`: the environment's); None without a game file.
    pub fn from_lookup(get: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<Self> {
        let rom = PathBuf::from(get(Self::ENV[0]).filter(|r| !r.is_empty())?);
        let text = |k: &str| get(k).map(|v| v.to_string_lossy().into_owned()).unwrap_or_default();
        let mut g = Self::by_file(&rom);
        g.system = text(Self::ENV[1]);
        if let Some(title) = get(Self::ENV[2]).filter(|t| !t.is_empty()) {
            g.title = title.to_string_lossy().into_owned();
        }
        g.system_tried = get(Self::ENV[3]).is_some();
        Some(g)
    }

    /// The game from this process's environment, the variables then removed (each failure is told once).
    pub fn take_env() -> Option<Self> {
        let g = Self::from_lookup(|k| std::env::var_os(k));
        for k in Self::ENV {
            std::env::remove_var(k);
        }
        g
    }

    /// A game known only by its file (a scene card whose game is no longer on the shelves).
    pub fn by_file(rom: &Path) -> Self {
        let title = pocket_ui::disc_serial::shelf_name(rom.file_stem().and_then(|s| s.to_str()).unwrap_or("?"));
        FailedGame { rom: rom.to_path_buf(), system: String::new(), title, system_tried: false }
    }
}

/// The most findings the start help shows (the Game check on the card's Saves & check page has all).
pub const START_HELP_LINES: usize = 3;

/// The actions of the Saves & check page, in its order.
const CARE_ACTIONS: [&str; 3] = ["Export a copy", "Restore a copy", "Game check"];

/// What the Saves & check pages show for one game: read when the page opens, dropped when the card is left.
struct CareView {
    rom: PathBuf,
    overview: Result<crate::savecare::Overview, String>,
    exports: Vec<crate::savecare::Generation>,
    /// The last action's outcome (amber), or None.
    msg: Option<String>,
    /// The copy waiting for its second A on the copies page.
    confirm: Option<usize>,
    check: Option<crate::gamecheck::Report>,
}

/// The five instant switches shown in Home's compact Quick settings overlay (`Wi-Fi` omitted on Mini v4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickRow {
    Brightness,
    Wifi,
    Sounds,
    BuiltinPlayer,
    DefaultLook,
}

/// The way back from a game: the case rises from the screen's lower edge to the middle over the dark page (`EJECT_OUT`),
/// then the shelf comes up from black and the case glides into its place in the shelf's header.
pub const EJECT: std::time::Duration = std::time::Duration::from_millis(720);
pub const EJECT_OUT: std::time::Duration = std::time::Duration::from_millis(260);
/// How often Home looks for the logos while they are read.
const LOGO_LOOK: std::time::Duration = std::time::Duration::from_millis(30);
/// The case's turn on the card (X), either way: eased in and out, the case narrowing to its edge and the other side
/// widening, a frame on every blank.
pub const TURN: std::time::Duration = std::time::Duration::from_millis(220);

/// The case turn's page without the case, around where the case stands (`region`, `x, y, w, h`), painted once per
/// half of the turn: every frame of that half is this put back, then the case drawn at its width (only `region` goes
/// to the screen). `key`: the screen, the half and the clock it was painted for.
struct TurnCache {
    key: (Shelf, u8, bool, String),
    region: (i32, i32, i32, i32),
    backdrop: Vec<u32>,
    face: Rc<Pic>,
    at: (i32, i32),
    /// The front: the Completed stamp goes on it.
    front: bool,
}

pub struct App {
    pub systems: std::sync::Arc<Vec<System>>,
    pub favourites: Favorites,
    /// The wear each played cardboard box reached (`patina`).
    patina: crate::patina::Kept,
    pub recents: Recents,
    pub data_dir: PathBuf,
    /// The card (Allium's pictures of saved states are named with its paths); None in tests.
    pub sd: Option<PathBuf>,
    pub art: Art,
    pub text: Text,
    pub screen: Screen,
    pub settings: Settings,
    pub space: ShelfSpace,
    /// "The case knows": the save reader's thread (None in tests without a card).
    pub knows: Option<crate::knows::Knows>,
    /// Settle delay before shelf/home navigation triggers a background `case_knows` save read (0 in snapshots/tests).
    pub knows_delay: std::time::Duration,
    /// Earliest instant at which the currently selected shelf/home game may dispatch a background `case_knows` read.
    knows_due: Option<std::time::Instant>,
    /// Allium's index once read (plays, stars, the last state's picture).
    pub index: Option<crate::launch::Index>,
    pub sounds: Sounds,
    /// pocket-ui mini's own updates (None in tests without a card).
    pub updates: Option<crate::updui::Updates>,
    /// Box art for games without any, while Wi-Fi is up.
    pub boxart: crate::boxart::BoxArt,
    /// RAM-bounded background neighbor cover and spine preloader for shelf browsing.
    pub preload: crate::preload::Preloader,
    /// The consoles' logos on Home's books.
    pub logos: crate::art::Logos,
    /// What the logos were last asked for: Home's choice, the books on the screen, the picture's size and the revision
    /// (`schedule_logos`).
    logos_for: Option<(usize, usize, usize, i32, i32, u64)>,
    /// ScreenScraper's spines and covers, while Wi-Fi is up and after the box art run.
    pub scraper: crate::scraper::Scraper,
    /// pocket-ui's ScreenScraper id is in this build (`scraper::available`): its row is shown.
    pub screenscraper_built: bool,
    /// Allium's base folder when the home screen can be switched (Allium's launcher on the card); None in tests and
    /// off a card.
    pub home: Option<PathBuf>,
    /// The home screen's last switch went wrong: why (shown under its row until the next switch).
    pub home_error: Option<String>,
    /// The handheld has Wi-Fi (`net::has_chip`; not the Mini v4): the online rows are shown.
    pub wifi: bool,
    /// How Settings > Wi-Fi runs Allium's scripts (`net::Shell` on the handheld; the tests record them).
    pub wifi_runner: Box<dyn crate::net::Runner>,
    /// Wi-Fi as just switched here (Allium's scripts take seconds; the row says so meanwhile), and why it could not be.
    wifi_switched: Option<bool>,
    wifi_error: Option<String>,
    wifi_query: Option<std::sync::mpsc::Receiver<crate::wifi_ui::WifiStatus>>,
    /// Active Wi-Fi scanner/manager page state (Some only while `Screen::Wifi` is open; None everywhere else).
    pub wifi_page: Option<crate::wifi_ui::WifiPage>,
    /// Optional Wi-Fi backend override (tests and visual proofs; None uses `LinuxWifi` on the device).
    pub wifi_backend: Option<std::sync::Arc<dyn crate::wifi_ui::WifiBackend>>,
    /// The Pocket Sync page (Some only while `Screen::PocketSync` is open).
    pub pocket_sync_page: Option<crate::pocket_sync_ui::Page>,
    /// The battery's charge beside the clock (`battery`); none known: only the clock.
    pub battery: crate::battery::Battery,
    /// RomM: the save sync and single games from the player's server (`romm`).
    pub romm: crate::romm::Romm,
    /// The first RomM row shown (the rows scroll).
    romm_top: usize,
    /// The RomM page's games (`romm_games`).
    romm_rows: Option<Rc<Vec<crate::romm::Remote>>>,
    /// Whether Wi-Fi is up now (`net::up` on the handheld; the tests say).
    pub net_up: fn() -> bool,
    /// Just Play's pick, the games it showed since it was asked from Home, and its seed.
    just_play: Option<(String, String, PathBuf)>,
    jp_shown: Vec<PathBuf>,
    pub jp_seed: u64,
    /// Why Just Play picked the game on its card (`justplay::Group::reason`), None when there is nothing sure to say.
    jp_reason: Option<&'static str>,
    /// The picture of where the Continue game was left (`shots`), made for Home's header (one at a time).
    continue_shot: Option<(PathBuf, Option<Rc<Pic>>)>,
    /// How far the Settings page is scrolled, in pixels (its rows and headings scroll as one list).
    pub settings_scroll: i32,
    /// Completed stamps (R on a game's card).
    pub completed: crate::marks::Completed,
    /// The open guide or notes (`Screen::Read`): dropped when the page closes.
    reader: Option<Reader>,
    /// The game's "Where was I?" line being typed (`Screen::Note`): dropped when the page closes.
    note_kb: Option<pocket_ui::keyboard::Keyboard>,
    /// The chosen card's "Where was I?" line (`whereami`), read once per game: its path and the line.
    where_line: Option<(PathBuf, Option<String>)>,
    /// Search's letters, where its picker and list stand, its system (None: all).
    pub search: SearchState,
    /// The backlight's duty cycle file (`system::duty_file`; None: no brightness to set, as in the tests).
    pub pwm: Option<PathBuf>,
    /// The card runs OnionOS (`os`): Allium's own switches are not shown.
    pub onion: bool,
    /// Why the last brightness, clock or sleep change did not happen (shown under its row until the next change).
    system_error: Option<(Row, String)>,
    /// Allium's language (Settings → Language → Automatic).
    pub auto_lang: pocket_ui::i18n::Lang,
    stickers: HashMap<PathBuf, CaseStickers>,
    /// Selected spine on Home, the first visible Home book, and per shelf (Continue, Recent, Favourites, Crate, then the systems).
    pub home_sel: usize,
    pub home_scroll: usize,
    /// One past the last book of Home on the screen, as last laid out.
    home_end: usize,
    sel: Vec<usize>,
    /// The first spine shown on the current shelf.
    scroll: Vec<usize>,
    /// A game chosen to start (the shell launches it after the insert scene).
    pub start: Option<Item>,
    cards: Option<crate::cards::Cards>,
    failure: Option<String>,
    /// Why a game may not start now (`block`), shown until A or B.
    blocked: Option<String>,
    /// Why the last start failed and what is missing (`start_failed`, `recover`): shown at once, until A or B.
    pub start_help: Option<StartHelp>,
    /// The game the failure page is about (`recover`): its A starts this game and no other.
    pub failed: Option<FailedGame>,
    /// Which of Continue's games (up to three, the one played last first) Home shows: Up and Down on Continue.
    pub continue_at: usize,
    /// The page open from the Device page (Wi-Fi, System & storage, an update): B goes back there.
    from_device: bool,
    /// Continue's pictures made (one held at a time, `continue_pic`): the tests' count.
    #[cfg(test)]
    pub continue_loads: u32,
    /// The most Continue pictures held at once while one is read (the tests' check that it stays one).
    #[cfg(test)]
    pub continue_peak: u32,
    /// The last window `paint_panel` or `paint_start_help` laid out: its top, its bottom and where its words end (the
    /// tests' guard that nothing runs out of it or into the button bar).
    #[cfg(test)]
    pub panel_laid: Option<(i32, i32, i32)>,
    /// The Saves & check pages' view of the game (`CareView`), None elsewhere.
    care: Option<CareView>,
    pub system_once: bool,
    pub transfer: Option<String>,
    /// Allium's own launcher is kept beside us (MENU on Home goes there); set by the shell.
    pub allium_list: bool,
    /// MENU on Home was pressed: the shell starts Allium's own launcher.
    pub to_allium: bool,
    /// A move paints at once: a front not made yet is stood in for (`Art::stand_in_titled`) and `pending` set; the
    /// background preloader decodes covers/spines off the main thread and triggers a fast non-blocking arrival paint.
    pub defer: bool,
    pub pending: bool,
    /// Set when `drain_preload` delivers background-decoded covers or spines while `pending` is true, so incremental
    /// dirty painting updates arrived artwork without disabling `defer`.
    preload_arrived: bool,
    /// The running insert scene, made on its first frame; its time: `clock` when set (snapshots, the bench), else since
    /// that frame.
    insert: Option<crate::insert::Insert>,
    /// The game the insert scene starts, by its file, taken when the scene begins: a shelf that changes order under
    /// the scene (a RomM download) never makes it start another game; a game gone by the end starts nothing.
    insert_rom: Option<PathBuf>,
    insert_t0: Option<std::time::Instant>,
    pub insert_frames: u32,
    /// The canvas still holds the frame painted before (`paint_dirty`'s `prev_valid`), for the insert's settled frames.
    canvas_kept: bool,
    /// What the insert frame just painted changed (`Insert::paint_frame`); `None`: the whole screen.
    insert_dirty: Option<Vec<(i32, i32, i32, i32)>>,
    /// The case turn's start (its first frame; `clock` when set), its half's backdrop and what its frame changed.
    turn_t0: Option<std::time::Instant>,
    turn: Option<TurnCache>,
    turn_dirty: Option<Vec<(i32, i32, i32, i32)>>,
    /// The way back's start (its first frame) and its frames, for the log.
    eject_t0: Option<std::time::Instant>,
    pub eject_frames: u32,
    /// The shelf's header leaves its case out: the way back draws it on its way (`paint_eject`).
    fly_front: bool,
    pub clock: Option<std::time::Duration>,
    /// Freeze the header for frame comparisons without changing another test's clock.
    #[cfg(test)]
    header_time: Option<&'static str>,
    /// The last button pressed and the kind of page it was pressed on: its repeats while held act only there
    /// (`press_batch`).
    held: Option<(Key, std::mem::Discriminant<Screen>)>,
    /// The header's amber line is Continue's "Where was I?" reminder: where only one line fits under the title it takes
    /// the place of the line about the game (`header_lines`, read once).
    knows_first: bool,
    k_shelf: f32,
    spine_ws: HashMap<pocket_ui::media::Medium, (f32, i32)>,
    spine_hs: HashMap<pocket_ui::media::Medium, i32>,
    /// Each shelf's games, made when it is first shown (again when a star, a sticker or the shelf's games change).
    shelves: HashMap<usize, Rc<Vec<Item>>>,
    /// The tallest spine height on each cached shelf (`paint_shelf`), avoiding a per-frame scan over every item.
    shelf_tallest: HashMap<usize, i32>,
    /// Cached rotated title layers for Home's plain books, keyed by `(name, w, h, px, colour)`.
    home_books: HashMap<(String, i32, i32, u32, u32), Rc<Pic>>,
    /// Cached case back picture (reused across flip frames 1 -> 2 and redraws).
    back_cache: Option<(BackKey, Rc<Pic>)>,
    /// On-demand console hardware preview for `Screen::Console`, dropped immediately when leaving the page.
    console_preview: Option<(String, String, Option<Rc<Pic>>)>,
    /// The companion's picture at its scale (`companion`), made when Home first paints it.
    companion_pic: Option<(crate::companion::Pet, i32, Rc<Pic>)>,
    /// Single-slot cached console hardware preview for Home's header (replaced on system switch, dropped off Home).
    home_console_art: Option<(String, String, i32, i32, Option<Rc<Pic>>)>,
    /// Snapshot of the connected Wi-Fi SSID taken once when opening Quick settings (dropped on close: 0 idle RAM).
    quick_ssid: Option<String>,
    /// Whether `Screen::Console` was opened from Settings > Console looks (so B returns there instead of Home).
    console_from_settings: bool,
    /// Active shelf filter on `Screen::Shelf(Shelf::System(_))`, reset to `All` when returning to Home.
    pub shelf_filter: crate::parity::ShelfFilter,
    /// Cached docs list for the currently shown Card (cleared when leaving the card or on remake).
    docs_cache: Option<(PathBuf, Vec<PathBuf>)>,
    /// Cached shelf backdrop for `EJECT_OUT..EJECT` so the eject fade never repaints the shelf per frame.
    eject_backdrop: Option<crate::insert::Backdrop>,
    /// Visit-scoped I/O cache for Settings so scrolling through rows does not re-read sysfs/JSON/statvfs per frame.
    settings_snap: Option<SettingsSnap>,
    /// On-demand snapshot for `Screen::SystemInfo`, dropped immediately when leaving the page (0 idle RAM).
    system_info_snap: Option<SystemInfoSnap>,
    /// Scroll offset in pixels for `Screen::SystemInfo` when Large text exceeds the viewport height.
    pub system_info_scroll: i32,
    /// Monotonic revision bumped whenever non-cursor state changes (used by `paint_dirty`).
    rev: u64,
    /// Snapshot of what the canvas currently holds, for incremental `paint_dirty` updates.
    last_snap: Option<FrameSnap>,
    imgs: crate::library::ImgIndex,
    /// Allium's picture of the last saved state, made small for the card (one at a time).
    shot: Option<(PathBuf, Option<Rc<Pic>>)>,
    /// Games whose film came off in this run (before Recent or the save says so).
    unsealed: std::collections::HashSet<PathBuf>,
    /// The crate's box picture made at a width and scale.
    #[cfg_attr(not(feature = "shelf-space"), allow(dead_code))]
    crate_pics: Vec<((i32, u32), Rc<Pic>)>,
    /// The picture's size in screen pixels and the layout's scale to it (1 on 750 x 560).
    pub w: i32,
    pub h: i32,
    k: f32,
    /// The lowest ink of the header painted last, where its text starts and its title's lines (the tests' guard
    /// against cases standing in it).
    pub header_bottom: i32,
    pub header_x: i32,
    pub header_title_lines: usize,
    /// Where the spines were painted last: x, top, width, height (the tests' guard).
    pub laid_spines: Vec<(i32, i32, i32, i32)>,
    /// How far letters reach above and under their baseline, per face (Title or not) and size (`ink_extent`).
    ink_cache: Vec<((bool, u32), (i32, i32))>,
    /// The tests paint a shelf without its spines (what the header alone paints).
    #[cfg(test)]
    pub hide_spines: bool,
}

fn slot(s: Shelf) -> usize {
    match s {
        Shelf::Continue => 0,
        Shelf::Recent => 1,
        Shelf::Favourites => 2,
        Shelf::Crate => 3,
        Shelf::JustPlay => 4,
        Shelf::Found => 5,
        Shelf::System(i) => 6 + i,
    }
}

/// A guide or the player's notes open on the reading page: the files the game has, which one is open, its lines as
/// wrapped for the page (made again for another size), the first one shown.
struct Reader {
    rom: PathBuf,
    positions: Vec<(u32, u32)>,
    note: Option<&'static str>,
    docs: Vec<PathBuf>,
    at: usize,
    lines: Vec<String>,
    cut: bool,
    made_for: (u32, i32),
    top: usize,
}

/// Search's state: the letters typed, the picker's key, the list's chosen game, which of the two has the buttons, the
/// system it looks in (an index of `systems`; None: every one).
#[derive(Default, Clone, Debug, PartialEq)]
pub struct SearchState {
    pub query: String,
    pub key: usize,
    pub in_list: bool,
    pub system: Option<usize>,
}

/// Search's picker: the letters and figures, then a space and the key that takes the last one back.
const PICKER: [&str; 38] = [
    "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S", "T", "U", "V", "W", "X", "Y", "Z", "0", "1", "2", "3", "4", "5", "6",
    "7", "8", "9", "SPACE", "DEL",
];
const PICKER_COLS: usize = 7;

/// The games whose name has `query` (case and accents as typed aside): names starting with it first, then those with
/// a word starting with it, then the rest; by name within each.
pub fn search_rank(name: &str, query: &str) -> Option<u8> {
    let (n, q) = (name.to_lowercase(), query.trim().to_lowercase());
    if q.is_empty() {
        return None;
    }
    if n.starts_with(&q) {
        Some(0)
    } else if n.match_indices(&q).any(|(i, _)| !n[..i].ends_with(|c: char| c.is_alphanumeric())) {
        Some(1)
    } else if n.contains(&q) {
        Some(2)
    } else {
        None
    }
}

/// Cache key for a case's back picture (`App::back_of` / `App::real_back_of`).
#[derive(Clone, PartialEq, Eq)]
struct BackKey {
    path: PathBuf,
    back_art: Option<PathBuf>,
    w: i32,
    h: i32,
    void: u32,
    style: crate::settings::Style,
    text_size: crate::settings::TextSize,
    lang: pocket_ui::i18n::Lang,
    sealed: bool,
    knows: Option<String>,
    /// The small progress icons under the line (`knows::marks`).
    marks: Vec<crate::knows::Mark>,
    played: String,
}

/// Visit-scoped Settings I/O cache: populated while painting Settings and cleared on exit or on any setting change.
struct SettingsSnap {
    brightness: Option<u8>,
    ntp: Option<bool>,
    ssh: Option<bool>,
    web_file_browser: Option<bool>,
    ftp: Option<bool>,
    sleep: i32,
    home_on: bool,
    wifi_on: bool,
    wifi_up: bool,
    free: Option<u64>,
    mem: Option<u64>,
    player: crate::core::Prefs,
}

/// On-demand snapshot for `Screen::SystemInfo` (allocated when opened, dropped on leave: 0 idle RAM).
struct SystemInfoSnap {
    storage: Option<(u64, u64)>,
    wifi_status: Option<crate::wifi_ui::WifiStatus>,
    os_label: String,
    version: String,
    mem: Option<u64>,
    log_path: String,
}

/// What the canvas currently displays, so `App::paint_dirty` can repaint only changed regions with exact pixel identity.
#[derive(Clone, PartialEq)]
struct FrameSnap {
    w: i32,
    h: i32,
    rev: u64,
    screen: Screen,
    colours: crate::settings::Colours,
    style: crate::settings::Style,
    text_size: crate::settings::TextSize,
    lang: Option<pocket_ui::i18n::Lang>,
    sealed: bool,
    lived_in: bool,
    shelf_filter: crate::parity::ShelfFilter,
    allium_list: bool,
    wifi: bool,
    onion: bool,
    space_limit: Option<u32>,
    space_free: u32,
    clock_text: String,
    battery: Option<crate::battery::Charge>,
    pending: bool,
    home_sel: usize,
    home_scroll: usize,
    home_len: usize,
    home_open_kind: u8,
    home_update: Option<String>,
    home_front_w: i32,
    home_front_h: i32,
    shelf_sel: usize,
    shelf_scroll: usize,
    shelf_len: usize,
    shelf_starred: bool,
    shelf_completed: bool,
    shelf_front_w: i32,
    shelf_front_h: i32,
    search_key: usize,
    search_in_list: bool,
    search_query: String,
    search_system: Option<usize>,
    search_sel: usize,
    search_first: usize,
    settings_row: usize,
    settings_scroll: i32,
    settings_rows_len: usize,
}

/// The header's colours by role (the palette is the page's).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ink {
    Quiet,
    Text,
    Dust,
    Amber,
}

/// The header's lines as laid out (`App::header_lines`): face, size, baseline, colour, text; and the lowest ink.
struct Laid {
    lines: Vec<(Face, u32, i32, Ink, String)>,
    bottom: i32,
}

/// Left-side artwork painted in the page header: a game case front, a framed console hardware preview, or nothing.
enum HeaderArt {
    None,
    Front(Rc<Pic>),
    Console { sys_id: String, pic: Rc<Pic>, box_w: i32, box_h: i32 },
}

/// Computed Home shelf row shared by full and incremental paints.
struct HomeRow {
    first: usize,
    visible: Vec<(usize, Shelf, i32, i32, i32)>,
    books_end: i32,
    has_left: bool,
    has_right: bool,
}

/// Home's header picture of where the Continue game was left: its box (a 4:3 screen as tall as the header's case).
const CONTINUE_SHOT_BOX: (i32, i32) = (236, 176);
/// How many of the games played last Continue offers on Home (Up and Down), the one played last first. Only the chosen
/// one's picture is made and held (`continue_pic`, one at a time).
pub const CONTINUE_SCENES: usize = 3;

/// The same number for a game every time (where its stickers lean, where its film's glare sits): FNV-1a of its path,
/// as the big shelf's `app_case_stickers::seed`.
pub fn seed(rom: &Path) -> u64 {
    rom.as_os_str().as_encoded_bytes().iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3))
}

impl App {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn new(systems: Vec<System>, data_dir: &Path) -> Self {
        Self::on_card(systems, data_dir, None)
    }

    /// The shelf for a card at `sd` (its saves read by `knows`), its own files in `data_dir`.
    pub fn on_card(systems: Vec<System>, data_dir: &Path, sd: Option<&Path>) -> Self {
        let _ = std::fs::create_dir_all(data_dir);
        pocket_ui::media::set_shelf_scale(H as i32);
        pocket_ui::shrink_wrap::set_film_budget(512 << 10);
        let settings = Settings::load(data_dir);
        crate::parity::apply_console_looks(&settings);
        let auto_lang = sd.map_or(pocket_ui::i18n::Lang::En, |sd| crate::words::allium_lang(&allium_base(sd)));
        words::set(settings.lang.unwrap_or(auto_lang));
        let mut systems = systems;
        for s in &mut systems {
            s.fullname = crate::parity::system_full_name(&s.name);
        }
        let text = text_for(settings.style);
        crate::insert::enable();
        let n = systems.len() + 6;
        let stickers = std::fs::read(data_dir.join("stickers.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let mut app = App {
            favourites: Favorites::load(data_dir),
            patina: crate::patina::Kept::load(data_dir),
            recents: Recents::load(data_dir),
            space: ShelfSpace::load(data_dir),
            knows: sd.map(|sd| crate::knows::Knows::start(sd, data_dir)),
            knows_delay: std::time::Duration::ZERO,
            knows_due: None,
            index: None,
            sounds: Sounds::none(),
            updates: None,
            boxart: Default::default(),
            preload: crate::preload::Preloader::new(),
            logos: crate::art::Logos::new(data_dir),
            logos_for: None,
            scraper: Default::default(),
            screenscraper_built: crate::scraper::available(),
            home: None,
            home_error: None,
            wifi: false,
            wifi_runner: Box::new(crate::net::Shell),
            wifi_switched: None,
            wifi_error: None,
            wifi_query: None,
            wifi_page: None,
            wifi_backend: None,
            pocket_sync_page: None,
            battery: Default::default(),
            romm: Default::default(),
            romm_top: 0,
            romm_rows: None,
            net_up: crate::net::up,
            just_play: None,
            jp_shown: Vec::new(),
            jp_seed: crate::justplay::clock_seed(),
            jp_reason: None,
            continue_shot: None,
            settings_scroll: 0,
            completed: crate::marks::Completed::load(data_dir),
            reader: None,
            note_kb: None,
            where_line: None,
            search: SearchState::default(),
            pwm: None,
            onion: false,
            system_error: None,
            auto_lang,
            stickers,
            settings,
            systems: std::sync::Arc::new(systems),
            data_dir: data_dir.to_path_buf(),
            sd: sd.map(Path::to_path_buf),
            art: Art::new(Some(data_dir)),
            text,
            screen: Screen::Home,
            home_sel: 0,
            home_scroll: 0,
            home_end: 0,
            sel: vec![0; n],
            scroll: vec![0; n],
            start: None,
            cards: None,
            failure: None,
            blocked: None,
            start_help: None,
            failed: None,
            continue_at: 0,
            from_device: false,
            #[cfg(test)]
            continue_loads: 0,
            #[cfg(test)]
            continue_peak: 0,
            #[cfg(test)]
            panel_laid: None,
            care: None,
            system_once: false,
            transfer: None,
            allium_list: false,
            to_allium: false,
            defer: false,
            pending: false,
            preload_arrived: false,
            insert: None,
            insert_rom: None,
            insert_t0: None,
            insert_frames: 0,
            canvas_kept: false,
            insert_dirty: None,
            turn_t0: None,
            turn: None,
            turn_dirty: None,
            eject_t0: None,
            eject_frames: 0,
            fly_front: false,
            clock: None,
            #[cfg(test)]
            header_time: None,
            held: None,
            knows_first: false,
            k_shelf: 1.0,
            spine_ws: Default::default(),
            spine_hs: Default::default(),
            shelves: Default::default(),
            shelf_tallest: Default::default(),
            home_books: Default::default(),
            back_cache: None,
            console_preview: None,
            companion_pic: None,
            home_console_art: None,
            quick_ssid: None,
            console_from_settings: false,
            shelf_filter: crate::parity::ShelfFilter::All,
            docs_cache: None,
            eject_backdrop: None,
            settings_snap: None,
            system_info_snap: None,
            system_info_scroll: 0,
            rev: 0,
            last_snap: None,
            imgs: Default::default(),
            shot: None,
            unsealed: Default::default(),
            crate_pics: Vec::new(),
            w: W as i32,
            h: H as i32,
            k: 1.0,
            header_bottom: 0,
            header_x: 0,
            header_title_lines: 0,
            laid_spines: Vec::new(),
            ink_cache: Vec::new(),
            #[cfg(test)]
            hide_spines: false,
        };
        // A game gone from the card leaves Shelf space's list.
        if app.space.forget_missing(|p| p.exists()) {
            app.space.save(data_dir);
        }
        app.measure_shelf();
        app
    }

    /// The picture is `w` x `h` (the framebuffer's, `picture_for`): the layout scaled to it, everything made at the
    /// old size dropped.
    pub fn set_screen(&mut self, w: u32, h: u32) {
        let k = (w as f32 / W as f32).min(h as f32 / H as f32);
        if (w as i32, h as i32, k) == (self.w, self.h, self.k) {
            return;
        }
        (self.w, self.h, self.k) = (w as i32, h as i32, k);
        self.forget_logos();
        pocket_ui::media::set_shelf_scale(h as i32);
        self.measure_shelf();
    }

    /// One k for every case on the shelf, so a SNES box stands taller than a Game Boy's as on the big shelf; the caches
    /// of what was made with the old one (or the old letters) emptied.
    fn measure_shelf(&mut self) {
        let (_, gba_h) = pocket_ui::media::spine_pic_size(pocket_ui::media::Medium::Gba, 1.0);
        self.k_shelf = self.sf(SPINE_H) / gba_h.max(1) as f32;
        self.spine_ws.clear();
        self.spine_hs.clear();
        self.ink_cache.clear();
        self.crate_pics.clear();
        self.home_books.clear();
        self.home_console_art = None;
        self.back_cache = None;
        self.eject_backdrop = None;
        self.preload.clear();
        self.art.forget_made();
        self.insert = None;
        self.remake();
    }

    fn downloads(&self, faces: usize) -> crate::downloads::Batches {
        let shelf = match self.screen {
            Screen::Card(s) | Screen::Shelf(s) | Screen::Back(s, _) | Screen::Read(s) | Screen::Note(s) => Some(s),
            Screen::Home => self.home_entries().get(self.home_sel).copied(),
            _ => None,
        };
        let path = shelf.and_then(|s| {
            let at = self.sel[slot(s)];
            self.shelves
                .get(&slot(s))
                .and_then(|v| v.get(at))
                .map(|it| it.path.clone())
                .or_else(|| match s {
                    Shelf::Continue | Shelf::Recent => self.recents.list.get(at).map(|g| g.path.clone()),
                    Shelf::System(i) => self.systems.get(i)?.games.get(at).map(|g| g.path.clone()),
                    _ => None,
                })
        });
        crate::downloads::Batches::new(self.systems.clone(), path, faces)
    }

    /// Box art (`boxart`): a run started when it is time and Wi-Fi is up, for the games without a picture.
    pub fn tick_boxart(&mut self, wifi_up: &dyn Fn() -> bool, remote: impl FnOnce() -> Box<dyn crate::boxart::Remote>) {
        let on = self.wifi && self.settings.box_art && !self.romm.busy() && !self.scraper.busy();
        if !on || !self.boxart.admitted() {
            return;
        }
        let batches = self.downloads(1);
        self.boxart.tick(on, !self.settings.ignore_imgs, &self.data_dir, wifi_up, batches, remote);
    }

    /// What this handheld and build have, for Settings' categories and rows.
    pub fn has(&self) -> crate::settings::Has {
        let allium_services = !self.onion && self.allium_dir().is_some_and(|b| crate::net::has_allium_wifi_json(&b));
        crate::settings::Has {
            wifi: self.wifi,
            screenscraper: self.screenscraper_built,
            home: self.home.is_some(),
            onion: self.onion,
            allium_services,
            host_menu: self.allium_list,
            light: self.pwm.is_some(),
        }
    }

    /// The host menu named in Settings and opened by the exit row.
    fn list_name(&self) -> String {
        if self.onion { t("OnionOS's menu") } else { t("Allium's list") }
    }

    /// pocket-ui mini is the home screen (Settings → Home screen).
    pub fn home_is_on(&self) -> bool {
        self.home.as_deref().is_some_and(crate::home::is_on)
    }

    fn home_about(&self) -> String {
        if let Some(e) = &self.home_error {
            return format!("{}: {e}", t("Not switched"));
        }
        if self.home_is_on() { t("At power on and after every game. MENU, then Exit to Allium") } else { t("Allium's list at power on. pocket-ui mini is in Apps") }
    }

    /// ScreenScraper (`scraper`): a run when it is time, Wi-Fi is up and the libretro run is over, for the games
    /// without a spine photo or a cover.
    pub fn tick_scraper(&mut self, wifi_up: &dyn Fn() -> bool, net: impl FnOnce() -> Box<dyn pocket_ui::romm_net::Net>) {
        let on = self.wifi && self.screenscraper_built && self.settings.screenscraper && !self.boxart.busy() && !self.romm.busy();
        if !on || !self.scraper.admitted() {
            return;
        }
        let batches = self.downloads(4);
        self.scraper.tick(on, !self.settings.ignore_imgs, &self.data_dir, wifi_up, batches, net);
    }

    /// Pictures ScreenScraper saved since the last look: shelf spines/covers rebuild their cases; box backs and
    /// back-of-box screenshots only invalidate `back_cache` so browsing never stalls. True when the visible screen changed.
    /// A console's logo touches no game's case or colours: it is read again at once, and `drain_preload` says when Home
    /// has it to show.
    pub fn take_scraper(&mut self) -> bool {
        for name in self.scraper.take_logos() {
            self.logos.forget(&name);
            self.logos_for = None;
        }
        let got = self.scraper.take_got();
        let mut shelf_art = false;
        for (face, system, rom) in &got {
            if matches!(
                face,
                pocket_ui::screenscraper::Face::BoxBack
                    | pocket_ui::screenscraper::Face::Snap
                    | pocket_ui::screenscraper::Face::Title
            ) {
                self.back_cache = None;
                continue;
            }
            shelf_art = true;
            if let Some(dir) = pocket_ui::screenscraper::path(&self.data_dir, *face, system, rom).parent() {
                self.imgs.forget(dir);
            }
            self.art.forget_colours(rom);
        }
        if shelf_art {
            self.remake();
        } else {
            self.settings_snap = None;
            self.rev = self.rev.wrapping_add(1);
        }
        self.schedule_logos();
        shelf_art || (!got.is_empty() && matches!(self.screen, Screen::Back(..)))
    }

    /// Covers the box art run saved since the last look: their cases are made again with them. True when there were.
    pub fn take_boxart(&mut self) -> bool {
        let got = self.boxart.take_got();
        for (system, rom) in &got {
            if let Some(dir) = pocket_ui::covers::cover_path(&self.data_dir, system, rom).parent() {
                self.imgs.forget(dir);
            }
            self.art.forget_colours(rom);
        }
        if !got.is_empty() {
            self.remake();
        } else {
            self.settings_snap = None;
            self.rev = self.rev.wrapping_add(1);
        }
        !got.is_empty()
    }

    /// A length of the 750 x 560 layout on this screen.
    pub fn s(&self, v: i32) -> i32 {
        if self.k == 1.0 { v } else { (v as f32 * self.k).round() as i32 }
    }

    /// A text size of the 750 x 560 layout on this screen.
    pub fn px(&self, v: u32) -> u32 {
        self.s(v as i32).max(8) as u32
    }

    fn sf(&self, v: f32) -> f32 {
        v * self.k
    }

    /// The colours: Settings › Colours.
    pub fn pal(&self) -> Palette {
        self.settings.colours.palette()
    }

    /// Settings › Letters changed: the new faces, and every case made again with them.
    fn restyle(&mut self) {
        self.text = text_for(self.settings.style);
        self.measure_shelf();
    }

    /// Allium's index has been read: its stars come along once (the first start, when we have none of our own), and
    /// a game Allium's own list started later than we did becomes the one to Continue. Returns true when favourites or
    /// recents changed.
    pub fn index_read(&mut self, index: crate::launch::Index, sessions: &HashMap<Vec<u8>, i64>) -> bool {
        let mut visible_change = false;
        if let Some(Ok(rows)) = &*index.borrow() {
            let by_path: HashMap<&[u8], (&str, &str)> = self
                .systems
                .iter()
                .flat_map(|s| s.games.iter().map(move |g| (g.path.as_os_str().as_encoded_bytes(), (s.name.as_str(), g.name.as_str()))))
                .collect();
            if !self.settings.took_allium_stars {
                self.settings.took_allium_stars = true;
                if self.favourites.list.is_empty() {
                    for (path, _) in rows.iter().filter(|(_, r)| r.favorite) {
                        if let Some((system, name)) = by_path.get(path.as_slice()) {
                            let p = PathBuf::from(String::from_utf8_lossy(path).into_owned());
                            self.favourites.set(system, name, &p, true);
                            visible_change = true;
                        }
                    }
                }
                self.settings.save();
            }
            let mut changed = false;
            // Games Allium's own list started: their sessions as alliumd recorded them (end time, Unix seconds).
            for (path, end) in sessions.iter().filter(|(p, _)| rows.contains_key(p.as_slice())) {
                let Some((system, name)) = by_path.get(path.as_slice()) else { continue };
                let p = PathBuf::from(String::from_utf8_lossy(path).into_owned());
                let ours = self.recents.list.iter().find(|r| r.path == p).map_or(0, |r| r.last_played);
                // A session that ended after our own note of the game (ours is written at its start): its time; no play
                // time is added (alliumd's own count is Allium's).
                if *end as u64 > ours {
                    self.recents.take_over(system, name, &p, *end as u64, 0);
                    changed = true;
                }
            }
            if changed {
                self.recents.save();
                visible_change = true;
            }
            // Play counts / play times / screenshots in the index can also affect visible labels or Continue art.
            if !rows.is_empty() && (!self.recents.list.is_empty() || !matches!(self.screen, Screen::Home)) {
                visible_change = true;
            }
        }
        self.index = Some(index);
        self.remake();
        visible_change
    }

    fn row(&self, rom: &Path) -> Option<crate::alliumdb::Row> {
        let index = self.index.as_ref()?.borrow();
        let Some(Ok(rows)) = &*index else { return None };
        rows.get(rom.as_os_str().as_encoded_bytes()).cloned()
    }

    /// The entries of Home: Continue (when something was played), the shelves that have games, the crate (Shelf space
    /// on), the systems.
    pub fn home_entries(&self) -> Vec<Shelf> {
        let mut v = Vec::new();
        if !self.recents.list.is_empty() {
            v.push(Shelf::Continue);
            v.push(Shelf::Recent);
        }
        if self.systems.iter().any(|s| !s.games.is_empty()) {
            v.push(Shelf::JustPlay);
            // Search: a book with a magnifier beside Just Play (Y on Home opens it too).
            v.push(Shelf::Found);
        }
        if !self.favourites.list.is_empty() {
            v.push(Shelf::Favourites);
        }
        if self.space.on() {
            v.push(Shelf::Crate);
        }
        v.extend((0..self.systems.len()).map(Shelf::System));
        v
    }

    /// The size of a case of `m` on the shelf: the shelf's one scale, smaller for a case that would stand taller than
    /// `SPINE_MAX` (the SNES box), so no spine reaches into the header. (k, spine width), worked out once per kind
    /// without decoding the case PNGs.
    fn spine_k(&mut self, m: pocket_ui::media::Medium) -> (f32, i32) {
        if let Some(v) = self.spine_ws.get(&m) {
            return *v;
        }
        let (pw, ph) = pocket_ui::media::spine_pic_size(m, self.k_shelf);
        let max = self.sf(SPINE_MAX);
        let k = if ph as f32 > max { self.k_shelf * max / ph as f32 } else { self.k_shelf };
        let (w, h) = if k == self.k_shelf { (pw, ph) } else { pocket_ui::media::spine_pic_size(m, k) };
        self.spine_ws.insert(m, (k, w));
        self.spine_hs.insert(m, h);
        (k, w)
    }

    /// How tall a case of `m` stands on the shelf (worked out once per kind, as its width).
    fn spine_h(&mut self, m: pocket_ui::media::Medium) -> i32 {
        if let Some(h) = self.spine_hs.get(&m) {
            return *h;
        }
        let _ = self.spine_k(m);
        *self.spine_hs.get(&m).unwrap()
    }

    /// The header's floor over a row of spines `tallest` high, the chosen one lifted by `lift`.
    fn floor_over(&self, tallest: i32, lift: i32) -> i32 {
        self.board_y() - tallest - lift - self.s(CLEAR)
    }

    /// A game never started: Settings → Sealed new games on, not in Recent, no save or state in Allium's folders (or
    /// beside it), never played in Allium's own list, and its film not torn off in this run.
    pub fn sealed(&self, rom: &Path) -> bool {
        self.settings.sealed
            && !self.unsealed.contains(rom)
            && !self.recents.list.iter().any(|r| r.path == rom)
            && !self.knows.as_ref().is_some_and(|k| k.played(rom))
            && !self.row(rom).is_some_and(|r| r.play_count > 0 || r.last_played > 0)
    }

    /// The wear a game's cardboard box earned: the larger of the mini's and Allium's own play time (never added up, a
    /// game counts in both), and never less than the tier it reached before (`patina::Kept`).
    fn patina_of(&mut self, system: &str, rom: &Path, sealed: bool) -> crate::patina::PatinaTier {
        let m = pocket_ui::media::Medium::of(system);
        if sealed || !crate::patina::is_cardboard(m) {
            return crate::patina::PatinaTier::None;
        }
        let recent = self.recents.list.iter().find(|r| r.path == rom).map_or(0, |r| r.play_secs);
        let allium = self.row(rom).map_or(0, |r| r.play_time.max(0) as u64);
        let now = crate::patina::PatinaTier::of(m, recent.max(allium), false);
        self.patina.tier(rom, now)
    }

    fn make_item(&mut self, system: String, title: String, path: PathBuf) -> Item {
        let cover = self.imgs.cover_path_with(&system, &path, &self.data_dir, !self.settings.ignore_imgs);
        let spine = self.imgs.spine_path(&system, &path, &self.data_dir);
        let sealed = self.sealed(&path);
        let stickers = self.stickers.get(&path).copied().unwrap_or_default();
        let patina = self.patina_of(&system, &path, sealed);
        Item { system, title, path, cover, spine, sealed, stickers, patina }
    }

    /// The games on a shelf.
    pub fn items(&mut self, s: Shelf) -> Rc<Vec<Item>> {
        if let Some(v) = self.shelves.get(&slot(s)) {
            return v.clone();
        }
        let list: Vec<(String, String, PathBuf)> = match s {
            Shelf::Continue => self.recents.list.iter().take(CONTINUE_SCENES).map(|r| (r.system.clone(), r.name.clone(), r.path.clone())).collect(),
            Shelf::JustPlay => self.just_play.iter().cloned().collect(),
            Shelf::Found => {
                let q = self.search.query.clone();
                let only = self.search.system;
                let mut v: Vec<(u8, String, String, PathBuf)> = self
                    .systems
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| only.is_none_or(|o| o == *i))
                    .flat_map(|(_, sys)| sys.games.iter().filter_map(|g| search_rank(&g.name, &q).map(|r| (r, sys.name.clone(), g.name.clone(), g.path.clone()))))
                    .collect();
                v.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.2.to_lowercase().cmp(&b.2.to_lowercase())));
                v.truncate(200);
                v.into_iter().map(|(_, s, n, p)| (s, n, p)).collect()
            }
            Shelf::Recent => self.recents.list.iter().map(|r| (r.system.clone(), r.name.clone(), r.path.clone())).collect(),
            Shelf::Favourites => self.favourites.list.iter().map(|f| (f.system.clone(), f.name.clone(), f.path.clone())).collect(),
            Shelf::Crate => {
                let space = &self.space;
                self.systems.iter().flat_map(|sys| sys.games.iter().filter(|g| !space.on_shelf(&g.path)).map(move |g| (sys.name.clone(), g.name.clone(), g.path.clone()))).collect()
            }
            Shelf::System(i) => {
                let space = &self.space;
                let filter = self.shelf_filter;
                self.systems[i]
                    .games
                    .iter()
                    .filter(|g| space.on_shelf(&g.path))
                    .filter(|g| match filter {
                        crate::parity::ShelfFilter::All => true,
                        crate::parity::ShelfFilter::Favourites => self.favourites.contains(&g.path),
                        crate::parity::ShelfFilter::Completed => self.completed.has(&g.path),
                        crate::parity::ShelfFilter::Unplayed => !self.recents.list.iter().any(|r| r.path == g.path)
                            && !self.row(&g.path).is_some_and(|r| r.play_count > 0 || r.last_played > 0)
                            && !self.knows.as_ref().is_some_and(|k| k.played(&g.path)),
                    })
                    .map(|g| (self.systems[i].name.clone(), g.name.clone(), g.path.clone()))
                    .collect()
            }
        };
        let v: Vec<Item> = list.into_iter().map(|(system, title, path)| self.make_item(system, title, path)).collect();
        let v = Rc::new(v);
        self.shelves.insert(slot(s), v.clone());
        v
    }

    /// Every shelf made again (a star, a sticker, a film, the shelf's games or the language changed).
    fn remake(&mut self) {
        self.continue_shot = None;
        self.shelves.clear();
        self.shelf_tallest.clear();
        self.back_cache = None;
        self.console_preview = None;
        self.home_console_art = None;
        self.docs_cache = None;
        self.eject_backdrop = None;
        self.settings_snap = None;
        self.rev = self.rev.wrapping_add(1);
    }

    /// Tallest spine height on shelf `s`, cached per shelf build.
    fn shelf_tallest_h(&mut self, s: Shelf, items: &[Item]) -> i32 {
        let at = slot(s);
        if let Some(&h) = self.shelf_tallest.get(&at) {
            return h;
        }
        let tallest = if matches!(s, Shelf::System(_)) {
            items.first().map(|it| self.spine_h(pocket_ui::media::Medium::of(&it.system))).unwrap_or(0)
        } else {
            let mut seen = 0u32;
            let mut max_h = 0;
            for it in items {
                let m = pocket_ui::media::Medium::of(&it.system);
                let bit = 1u32 << (m as u32);
                if seen & bit == 0 {
                    seen |= bit;
                    max_h = max_h.max(self.spine_h(m));
                }
            }
            max_h
        };
        self.shelf_tallest.insert(at, tallest);
        tallest
    }

    fn shelf_name(&self, s: Shelf) -> String {
        match s {
            Shelf::Found => t("Search"),
            Shelf::Continue => t("Continue"),
            Shelf::JustPlay => t("Just Play"),
            Shelf::Recent => t("Recent"),
            Shelf::Favourites => t("Favourites"),
            Shelf::Crate => t("Crate"),
            Shelf::System(i) => self.systems[i].fullname.clone(),
        }
    }

    fn spine_name(&self, s: Shelf) -> String {
        match s {
            Shelf::System(i) => crate::parity::system_spine_name(&self.systems[i].name, &self.systems[i].fullname),
            other => self.shelf_name(other),
        }
    }

    pub fn selected(&mut self, s: Shelf) -> Option<Item> {
        let items = self.items(s);
        items.get(self.sel[slot(s)].min(items.len().saturating_sub(1))).cloned()
    }

    /// The game the running insert scene is for: the one taken by its file when it began (`insert_rom`), found by
    /// that file now (None: it is gone); a scene begun without one takes the selection.
    fn inserting(&mut self, s: Shelf) -> Option<Item> {
        match self.insert_rom.clone() {
            Some(rom) => self.items(s).iter().find(|it| it.path == rom).cloned(),
            None => self.selected(s),
        }
    }

    /// What the case knows of a game's save, asked for the first time now (painted when the answer comes).
    fn knows_line(&mut self, it: &Item) -> Option<String> {
        self.knows.as_mut()?.line(&it.system, &it.path)
    }

    /// Shelf/Home `case_knows` lookup: never dispatches during Eject or Insert, and when `knows_delay > 0` only reads
    /// the in-memory cache during painting while arming `knows_due` so rapid scrolling never queues SD reads.
    fn shelf_knows_line(&mut self, it: &Item) -> Option<String> {
        if self.fly_front || matches!(self.screen, Screen::Eject(_) | Screen::Insert(_)) {
            return None;
        }
        if !self.knows_delay.is_zero() {
            if let Some(k) = &self.knows {
                if !k.is_known(&it.path) && self.knows_due.is_none() {
                    self.knows_due = Some(std::time::Instant::now() + self.knows_delay);
                }
                return k.cached(&it.path);
            }
            return None;
        }
        if self.defer && self.pending {
            None
        } else {
            self.knows_line(it)
        }
    }

    /// Resets the `case_knows` settle deadline after shelf/home cursor movement or eject completion.
    fn arm_knows(&mut self) {
        if self.knows_delay.is_zero() || self.knows.is_none() {
            self.knows_due = None;
            return;
        }
        if matches!(self.screen, Screen::Shelf(s) if s != Shelf::Crate) || matches!(self.screen, Screen::Home) {
            self.knows_due = Some(std::time::Instant::now() + self.knows_delay);
        } else {
            self.knows_due = None;
        }
    }

    /// Next instant at which a debounced shelf/home `case_knows` lookup should fire (for `poll()` timeout), or at which
    /// Home looks for the logos being read.
    pub fn knows_due(&self) -> Option<std::time::Instant> {
        if self.animating() {
            return None;
        }
        let logos = (self.screen == Screen::Home && self.logos.busy()).then(|| std::time::Instant::now() + LOGO_LOOK);
        [self.knows_due, logos].into_iter().flatten().min()
    }

    /// Fires the debounced `case_knows` lookup once the shelf/home cursor has rested for `knows_delay`.
    pub fn tick_knows(&mut self, now: std::time::Instant) {
        if self.animating() || !self.knows_due.is_some_and(|due| now >= due) {
            return;
        }
        self.knows_due = None;
        let target = match self.screen {
            Screen::Shelf(s) if s != Shelf::Crate => self.selected(s),
            Screen::Home => {
                let entries = self.home_entries();
                let chosen = entries.get(self.home_sel.min(entries.len().saturating_sub(1))).copied();
                if chosen == Some(Shelf::Continue) { self.selected(Shelf::Continue) } else { None }
            }
            _ => None,
        };
        if let (Some(k), Some(it)) = (self.knows.as_mut(), target) {
            k.ask(&it.system, &it.path);
        }
    }

    /// Handles a key; true when the screen changed.
    pub fn key(&mut self, key: Key) -> bool {
        let before = self.screen;
        let changed = self.key_inner(key);
        if changed {
            if self.screen != before {
                // The scene's game by its file, taken now (`choose_game` names its own); off the scene, none.
                match self.screen {
                    Screen::Insert(s) if self.insert_rom.is_none() => self.insert_rom = self.selected(s).map(|it| it.path),
                    Screen::Insert(_) => {}
                    _ => self.insert_rom = None,
                }
                if matches!(before, Screen::Shelf(_)) && !matches!(self.screen, Screen::Shelf(_)) {
                    self.text.forget_narrow();
                }
                if !matches!(self.screen, Screen::SettingsHub(_) | Screen::Settings(..) | Screen::UpdateConfirm(_)) {
                    self.settings_snap = None;
                }
                if !matches!(self.screen, Screen::SystemInfo) {
                    self.system_info_snap = None;
                }
                if !matches!(self.screen, Screen::Back(..)) {
                    self.back_cache = None;
                }
                if !matches!(self.screen, Screen::Console(_)) {
                    self.console_preview = None;
                }
                if !matches!(self.screen, Screen::Home | Screen::QuickSettings(_)) {
                    self.home_console_art = None;
                }
                if !matches!(self.screen, Screen::QuickSettings(_)) {
                    self.quick_ssid = None;
                }
                if !matches!(self.screen, Screen::Card(_) | Screen::Back(..) | Screen::Stickers(..)) {
                    self.docs_cache = None;
                    if !matches!(self.screen, Screen::Insert(_)) {
                        self.shot = None;
                    }
                }
            }
            self.arm_knows();
            self.sound_for(key, before);
        }
        changed
    }

    /// Whether a held button's repeat of `key` acts on the page as it is now: the arrows move through lists, shelves,
    /// keyboards and sliders, and L and R page through a shelf or a text. Left and Right never repeat a switch, a two-way
    /// choice or a step that writes a setting each time (a Settings row that does not walk three values or more,
    /// Quick settings' Wi-Fi, Sounds and player switches, RomM's save sync, a console's look), and A, B, X, Y, START,
    /// SELECT and MENU never repeat at all: held, they act once.
    pub fn held_acts(&self, key: Key) -> bool {
        match key {
            Key::Up | Key::Down => true,
            Key::Left | Key::Right => match self.screen {
                Screen::Settings(cat, r) => crate::settings::category_rows(cat, self.has()).get(r).is_some_and(|row| row.walks()),
                Screen::QuickSettings(r) => self.quick_rows().get(r).is_some_and(|q| matches!(q, QuickRow::Brightness | QuickRow::DefaultLook)),
                Screen::Setup(page, r) => SETUP_PAGES.get(page as usize).and_then(|rows| rows.get(r)).is_some_and(|row| row.walks()),
                Screen::SystemMenu(_) => false,
                Screen::Romm(_) | Screen::Console(_) | Screen::SettingsHub(_) | Screen::UpdateConfirm(_) => false,
                _ => true,
            },
            Key::L | Key::R => matches!(self.screen, Screen::Shelf(_) | Screen::Read(_)),
            _ => false,
        }
    }

    /// Handles a coalesced batch of keys, playing at most one navigation tick per batch while still firing every
    /// confirm/back/open/insert cue cleanly.
    pub fn key_batch(&mut self, keys: &[Key]) -> bool {
        let presses: Vec<Press> = keys.iter().map(|&key| Press { key, held: false }).collect();
        self.press_batch(&presses)
    }

    /// `key_batch` for the buttons as they come (`input::Buttons::wait_presses`): a held button's repeat acts only on
    /// the kind of page its press was made on (a held Up that opened the note's keyboard does not move on in it) and
    /// only where `held_acts` says so.
    pub fn press_batch(&mut self, presses: &[Press]) -> bool {
        let mut any = false;
        let mut nav_played = false;
        for &Press { key, held } in presses {
            if held {
                let same_page = self.held.is_some_and(|(k, page)| k == key && page == std::mem::discriminant(&self.screen));
                if !same_page || !self.held_acts(key) {
                    continue;
                }
            } else {
                self.held = Some((key, std::mem::discriminant(&self.screen)));
            }
            let before = self.screen;
            let changed = self.key_inner(key);
            if changed {
                any = true;
                if self.screen != before {
                    if matches!(before, Screen::Shelf(_)) && !matches!(self.screen, Screen::Shelf(_)) {
                        self.text.forget_narrow();
                    }
                    if !matches!(self.screen, Screen::SettingsHub(_) | Screen::Settings(..) | Screen::UpdateConfirm(_)) {
                        self.settings_snap = None;
                    }
                    if !matches!(self.screen, Screen::SystemInfo) {
                        self.system_info_snap = None;
                    }
                    if !matches!(self.screen, Screen::Back(..)) {
                        self.back_cache = None;
                    }
                    if !matches!(self.screen, Screen::Console(_)) {
                        self.console_preview = None;
                    }
                    if !matches!(self.screen, Screen::Home | Screen::QuickSettings(_)) {
                        self.home_console_art = None;
                    }
                    if !matches!(self.screen, Screen::QuickSettings(_)) {
                        self.quick_ssid = None;
                    }
                    if !matches!(self.screen, Screen::Card(_) | Screen::Back(..) | Screen::Stickers(..)) {
                        self.docs_cache = None;
                        if !matches!(self.screen, Screen::Insert(_)) {
                            self.shot = None;
                        }
                    }
                }
                let is_nav = !matches!(before, Screen::Eject(_))
                    && !matches!(self.screen, Screen::Insert(_))
                    && !matches!((before, self.screen), (Screen::Shelf(_), Screen::Card(_)))
                    && matches!(key, Key::Left | Key::Right | Key::Up | Key::Down | Key::L | Key::R | Key::L2 | Key::R2);
                if is_nav {
                    if !nav_played {
                        self.sounds.play(Sound::Nav);
                        nav_played = true;
                    }
                } else {
                    self.sound_for(key, before);
                }
            }
        }
        if any {
            self.arm_knows();
        }
        any
    }

    /// The UI's sound for a key that changed the screen from `before`: a tick for a move, the case opening onto its card,
    /// a click forward and back.
    fn sound_for(&mut self, key: Key, before: Screen) {
        let s = match (before, self.screen, key) {
            // A button that ends the way back is only that.
            (Screen::Eject(_), _, _) => return,
            (_, Screen::Insert(_), _) => return self.insert_sounds(),
            (Screen::Shelf(s), Screen::Card(_), _) => pocket_ui::ui_sound::opening(pocket_ui::media::Medium::of(&self.selected(s).map(|i| i.system).unwrap_or_default())),
            (_, Screen::QuickSettings(_), Key::R) => Sound::Menu,
            (Screen::Home, Screen::SystemMenu(_), Key::Menu) => Sound::Menu,
            (_, _, Key::Left | Key::Right | Key::Up | Key::Down | Key::L | Key::R) => Sound::Nav,
            (_, _, Key::B) => Sound::Back,
            (_, Screen::SettingsHub(_) | Screen::Settings(..), Key::Start) => Sound::Menu,
            _ => Sound::Confirm,
        };
        self.sounds.play(s);
    }

    /// The start's sounds, all queued at A with their waits (`insert_scene::cues`): the case opens, the game goes in;
    /// a sealed game's film rips first and the rest waits for it.
    fn insert_sounds(&mut self) {
        let Screen::Insert(s) = self.screen else { return };
        let Some(it) = self.inserting(s) else { return };
        let medium = pocket_ui::media::Medium::of(&it.system);
        let rom = it.path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let kind = pocket_ui::media::Game::of(&it.system, rom);
        let mechanism = pocket_ui::insert_rig::moving_kind(&it.system, kind);
        let lead = if it.sealed {
            self.sounds.play(Sound::WrapTear);
            pocket_ui::shrink_wrap::LEAD
        } else {
            std::time::Duration::ZERO
        };
        let speed = crate::insert::speed_for(&it.system, kind);
        for cue in pocket_ui::insert_scene::cues(true, medium, kind, pocket_ui::cabinet::FormFactor::of(&it.system), mechanism, true) {
            self.sounds.play_after(cue.sound, cue.after.div_f32(speed) + lead);
        }
    }

    /// A start that must not happen (an unfinished restore, `savecare`): the message, B back to Home.
    pub fn block(&mut self, reason: String) {
        self.screen = Screen::Home;
        self.blocked = Some(reason);
        self.system_once = false;
        self.invalidate_canvas();
    }

    /// A start that failed (`game`: exactly the game that was asked for; None: not known). The page says why and what
    /// the Game check finds missing for that game; A offers the system's own launcher only for that game, only while
    /// its file is on the card and on a shelf, and only when the system's launcher was not tried already.
    pub fn recover(&mut self, reason: String, game: Option<FailedGame>) {
        self.screen = Screen::Home;
        self.insert_rom = None;
        self.home_sel = 0;
        self.home_scroll = 0;
        self.continue_at = 0;
        self.sel[slot(Shelf::Continue)] = 0;
        self.failed = game;
        let offer = self.failed_start_at().is_some();
        self.start_help = self.failed.clone().map(|g| {
            let mut help = self.diagnose(&g.system, &g.title, &g.rom, &reason);
            if offer {
                help.way = Some(t("The system's own launcher can try it: A"));
                help.way_on_a = true;
            }
            help
        });
        self.failure = Some(reason);
        self.transfer = None;
        self.system_once = false;
        self.invalidate_canvas();
    }

    /// The start help as painted now: the words that name A go when A no longer starts the game (its file gone
    /// since the page opened), as A's hint does.
    pub fn shown_start_help(&mut self) -> Option<StartHelp> {
        let mut help = self.start_help.clone()?;
        if help.way_on_a && self.failed_start_at().is_none() {
            help.way = None;
            help.way_on_a = false;
        }
        Some(help)
    }

    /// Where the failed game is on the shelves, for A to start it the system's way: its own system's shelf, else
    /// Recent, else Continue; found by its file, never by a place in a list. None: nothing to offer (no game known, its
    /// file gone, on no shelf, or the system's launcher already failed it).
    fn failed_start_at(&mut self) -> Option<(Shelf, usize)> {
        let g = self.failed.clone().filter(|g| !g.system_tried && g.rom.is_file())?;
        let systems: Vec<Shelf> = (0..self.systems.len()).filter(|&i| self.systems[i].name == g.system).map(Shelf::System).collect();
        systems.into_iter().chain([Shelf::Recent, Shelf::Continue]).find_map(|s| self.items(s).iter().position(|it| it.path == g.rom).map(|i| (s, i)))
    }

    /// A game the system's own launcher could not start (no emulator set up for it, the launcher refused): the page that
    /// says why at once, instead of a quiet return to the shelf. A or B closes it.
    pub fn start_failed(&mut self, it: &Item, reason: &str) {
        let mut help = self.diagnose(&it.system, &it.title, &it.path, reason);
        if help.way.is_none() && !self.settings.builtin_player {
            if let Some(sd) = self.sd.clone() {
                let os = if self.onion { crate::os::Os::Onion } else { crate::os::detect(&sd) };
                if crate::core::core_for_system(os, &sd, &it.system, &it.path, None).is_ok_and(|c| c.is_file()) {
                    help.way = Some(t("The built-in player has a core for it: Settings, Games & player"));
                }
            }
        }
        self.start_help = Some(help);
        self.screen = Screen::Home;
        self.system_once = false;
        self.transfer = None;
        self.invalidate_canvas();
    }

    /// The Game check of `rom` made short for the start help: its problems first, then its notes (never what is fine).
    fn diagnose(&self, system: &str, title: &str, rom: &Path, reason: &str) -> StartHelp {
        let report = match &self.sd {
            Some(sd) => {
                let os = if self.onion { crate::os::Os::Onion } else { crate::os::detect(sd) };
                crate::gamecheck::check(sd, &self.data_dir, os, system, rom)
            }
            None => crate::gamecheck::Report { last_start: crate::gamecheck::last_problem(&self.data_dir, rom), findings: Vec::new() },
        };
        let mut lines: Vec<(crate::gamecheck::Level, String)> = Vec::new();
        if let Some(why) = report.last_start.as_deref().filter(|w| !w.eq_ignore_ascii_case(reason)) {
            lines.push((crate::gamecheck::Level::Problem, t(why)));
        }
        // What is missing or wrong; the note that the system starts it its own way says nothing after it did not.
        for f in report.findings.iter().filter(|f| f.level != crate::gamecheck::Level::Fine && !f.text.starts_with("No RetroArch core for it here")) {
            let text = match &f.detail {
                Some(d) => format!("{}: {d}", t(&f.text)),
                None => t(&f.text),
            };
            lines.push((f.level, text));
        }
        lines.truncate(START_HELP_LINES);
        StartHelp { title: title.to_string(), reason: t(reason), lines, way: None, way_on_a: false }
    }

    fn open_cards(&mut self) {
        // Continue's picture goes before the cards read theirs: one picture in memory, never two.
        self.continue_shot = None;
        if let Some(sd) = &self.sd {
            self.cards = Some(crate::cards::Cards::read(&self.data_dir, sd, self.settings.builtin_player, None));
        }
    }

    pub fn choose_game(&mut self, path: &Path, core: String) {
        self.cards = None;
        self.screen = Screen::Home;
        if let Some(system) = self.systems.iter().find(|s| s.games.iter().any(|g| g.path == path)).map(|s| s.name.clone()) {
            if let Some(shelf) = self.eject_to(&system, path) {
                self.transfer = Some(core);
                self.screen = Screen::Insert(shelf);
                self.insert_rom = Some(path.to_path_buf());
                return;
            }
        }
        // The scene's game is on no shelf (removed, renamed): the page is about that file, and A starts nothing else.
        self.recover("Game not found".into(), Some(FailedGame::by_file(path)));
    }

    fn key_inner(&mut self, key: Key) -> bool {
        if self.blocked.is_some() {
            if matches!(key, Key::A | Key::B | Key::Menu) {
                self.blocked = None;
                self.invalidate_canvas();
                return true;
            }
            return false;
        }
        if self.failure.is_some() {
            match key {
                Key::B | Key::Menu => self.failure = None,
                // The failed game itself, the system's way: found by its file now, not by where it stood before.
                Key::A => {
                    let Some((s, i)) = self.failed_start_at() else { return false };
                    self.failure = None;
                    self.system_once = true;
                    self.sel[slot(s)] = i;
                    if s == Shelf::Continue {
                        self.continue_at = i;
                    }
                    self.screen = Screen::Insert(s);
                }
                Key::X => {
                    self.failure = None;
                    self.open_cards();
                }
                _ => return false,
            }
            self.failed = None;
            self.start_help = None;
            self.invalidate_canvas();
            return true;
        }
        if self.start_help.is_some() {
            if matches!(key, Key::A | Key::B | Key::Menu) {
                self.start_help = None;
                // The page under it is painted whole again: nothing of the help stays while Home takes buttons.
                self.invalidate_canvas();
                return true;
            }
            return false;
        }
        if let Some(cards) = &mut self.cards {
            match key {
                Key::B | Key::Menu => self.cards = None,
                Key::A => {
                    if let Some(id) = cards.selected().map(|card| card.id.clone()) {
                        self.choose_game(&id.rom_path, id.core_name);
                    }
                }
                _ => cards.navigate(key),
            }
            return true;
        }
        match self.screen {
            Screen::Home => {
                // MENU: pocket-ui mini's own menu. Leaving to the system's menu is a row there, chosen on purpose (the
                // MENU held while the app starts, `main`, still goes straight to Allium's list).
                if key == Key::Menu {
                    self.screen = Screen::SystemMenu(0);
                    self.rev = self.rev.wrapping_add(1);
                    return true;
                }
                if key == Key::Start {
                    self.settings_scroll = 0;
                    self.screen = Screen::SettingsHub(0);
                    return true;
                }
                if key == Key::R {
                    self.open_quick_settings();
                    return true;
                }
                let entries = self.home_entries();
                if entries.is_empty() {
                    return false;
                }
                let at = self.home_sel.min(entries.len() - 1);
                match key {
                    Key::Left if at > 0 => self.home_sel = at - 1,
                    Key::Right if at + 1 < entries.len() => self.home_sel = at + 1,
                    // Continue's other games (up to three): Up and Down, only the chosen one's picture made.
                    Key::Up | Key::Down if entries[at] == Shelf::Continue => {
                        let n = self.recents.list.len().min(CONTINUE_SCENES);
                        if n < 2 {
                            return false;
                        }
                        let now = self.continue_at.min(n - 1);
                        self.continue_at = if key == Key::Down { (now + 1) % n } else { (now + n - 1) % n };
                        self.sel[slot(Shelf::Continue)] = self.continue_at;
                        self.rev = self.rev.wrapping_add(1);
                    }
                    Key::X if entries[at] == Shelf::Continue => self.open_cards(),
                    // Continue: the chosen game starts at once, from where it was left.
                    Key::A if entries[at] == Shelf::Continue => {
                        self.continue_at = self.continue_at.min(self.recents.list.len().min(CONTINUE_SCENES).saturating_sub(1));
                        self.sel[slot(Shelf::Continue)] = self.continue_at;
                        self.screen = Screen::Insert(Shelf::Continue);
                    }
                    // Just Play: a game picked for you, on its card (A there plays it, Right picks another).
                    Key::A if entries[at] == Shelf::JustPlay => return self.just_play_now(true),
                    Key::Select => return self.just_play_now(true),
                    Key::A | Key::Y if key == Key::Y || entries[at] == Shelf::Found => {
                        self.search = SearchState::default();
                        self.shelves.remove(&slot(Shelf::Found));
                        self.screen = Screen::Search;
                    }
                    Key::X => {
                        if let Shelf::System(sys_idx) = entries[at] {
                            self.console_from_settings = false;
                            self.console_preview = None;
                            self.screen = Screen::Console(sys_idx);
                        } else {
                            return false;
                        }
                    }
                    Key::A => {
                        self.shelf_filter = crate::parity::ShelfFilter::All;
                        self.screen = Screen::Shelf(entries[at]);
                    }
                    _ => return false,
                }
                true
            }
            Screen::Shelf(s) => {
                // Quick system switching (L2/R2) on a system shelf.
                if matches!(key, Key::L2 | Key::R2) {
                    if let Shelf::System(sys_idx) = s {
                        if self.systems.len() > 1 {
                            let next = if key == Key::R2 { (sys_idx + 1) % self.systems.len() } else { (sys_idx + self.systems.len() - 1) % self.systems.len() };
                            self.shelf_filter = crate::parity::ShelfFilter::All;
                            self.shelves.remove(&slot(Shelf::System(sys_idx)));
                            self.shelves.remove(&slot(Shelf::System(next)));
                            self.shelf_tallest.remove(&slot(Shelf::System(next)));
                            if let Some(h) = self.home_entries().iter().position(|e| *e == Shelf::System(next)) {
                                self.home_sel = h;
                            }
                            self.screen = Screen::Shelf(Shelf::System(next));
                            self.rev = self.rev.wrapping_add(1);
                            return true;
                        }
                    }
                    return false;
                }
                // Up/Down cycles quick shelf filters (All / Favourites / Completed / Unplayed) on system shelves.
                if matches!(key, Key::Up | Key::Down) && matches!(s, Shelf::System(_)) {
                    let dir = if key == Key::Down { 1 } else { -1 };
                    self.shelf_filter = self.shelf_filter.step(dir);
                    self.sel[slot(s)] = 0;
                    self.scroll[slot(s)] = 0;
                    self.shelves.remove(&slot(s));
                    self.shelf_tallest.remove(&slot(s));
                    self.rev = self.rev.wrapping_add(1);
                    return true;
                }
                // A system's shelf goes by its games' first letters (A to Z); the others by eight.
                if matches!(key, Key::L | Key::R) && matches!(s, Shelf::System(_)) {
                    let items = self.items(s);
                    let was = self.sel[slot(s)].min(items.len().saturating_sub(1));
                    let to = letter_jump(&items, was, key == Key::R);
                    self.sel[slot(s)] = to;
                    return to != was;
                }
                let n = self.items(s).len();
                let i = &mut self.sel[slot(s)];
                let was = *i;
                match key {
                    Key::Left => *i = i.saturating_sub(1),
                    Key::Right => *i = (*i + 1).min(n.saturating_sub(1)),
                    Key::L => *i = i.saturating_sub(8),
                    Key::R => *i = (*i + 8).min(n.saturating_sub(1)),
                    // As on the big shelf: A plays at once, X opens the game's card (its back, stickers, star).
                    Key::A if n > 0 => self.screen = Screen::Insert(s),
                    Key::X if n > 0 => self.screen = Screen::Card(s),
                    Key::Y if n > 0 => self.star(s),
                    Key::Select if n > 0 && self.space.on() => return self.crate_move(s),
                    Key::B | Key::Menu => {
                        if self.shelf_filter != crate::parity::ShelfFilter::All {
                            self.shelf_filter = crate::parity::ShelfFilter::All;
                            self.shelves.remove(&slot(s));
                            self.shelf_tallest.remove(&slot(s));
                            self.rev = self.rev.wrapping_add(1);
                        }
                        self.screen = Screen::Home;
                    }
                    _ => return false,
                }
                matches!(key, Key::A | Key::X | Key::Y | Key::B | Key::Menu) || self.sel[slot(s)] != was
            }
            Screen::Card(s) | Screen::Back(s, 2) => match key {
                Key::A => {
                    self.screen = Screen::Insert(s);
                    true
                }
                Key::X => {
                    // The turn either way: to the back from the card, to the front from the back.
                    self.screen = if matches!(self.screen, Screen::Card(_)) { Screen::Back(s, 0) } else { Screen::Back(s, 1) };
                    self.turn_t0 = None;
                    self.turn = None;
                    true
                }
                Key::Y => {
                    self.star(s);
                    true
                }
                Key::Start => {
                    self.screen = Screen::Stickers(s, 0);
                    true
                }
                Key::R => {
                    let Some(it) = self.selected(s) else { return false };
                    self.completed.toggle(&it.path);
                    if self.shelf_filter == crate::parity::ShelfFilter::Completed {
                        self.shelves.remove(&slot(s));
                        self.shelf_tallest.remove(&slot(s));
                    }
                    self.rev = self.rev.wrapping_add(1);
                    true
                }
                Key::L => self.open_reader(s),
                Key::Down => self.open_care(s),
                Key::Up if matches!(self.screen, Screen::Card(_)) => self.open_note(s),
                Key::Right if s == Shelf::JustPlay => self.just_play_now(false),
                Key::Select if self.space.on() && !matches!(s, Shelf::Continue | Shelf::JustPlay | Shelf::Recent | Shelf::Favourites | Shelf::Found) => {
                    let moved = self.crate_move(s);
                    if moved {
                        self.screen = Screen::Shelf(s);
                    }
                    moved
                }
                Key::B | Key::Menu => {
                    self.screen = match s {
                        Shelf::Continue | Shelf::JustPlay => Screen::Home,
                        Shelf::Found => Screen::Search,
                        _ => Screen::Shelf(s),
                    };
                    true
                }
                _ => false,
            },
            Screen::Read(s) => self.read_key(s, key),
            Screen::Note(s) => self.note_key(s, key),
            Screen::Care(s, r) => self.care_key(s, r, key),
            Screen::Restore(s, r) => self.restore_key(s, r, key),
            Screen::Check(s) => match key {
                Key::A => {
                    self.run_check(s);
                    true
                }
                Key::B | Key::Menu => {
                    self.screen = Screen::Care(s, 2);
                    true
                }
                _ => false,
            },
            Screen::Search => self.search_key(key),
            Screen::Console(idx) => self.console_key(idx, key),
            Screen::Wifi => self.wifi_key(key),
            Screen::PocketSync => self.pocket_sync_key(key),
            Screen::SettingsHub(c) => self.settings_hub_key(c, key),
            Screen::Settings(cat, r) => self.settings_key(cat, r, key),
            Screen::UpdateConfirm(sel) => self.update_confirm_key(sel, key),
            Screen::QuickSettings(r) => self.quick_settings_key(r, key),
            Screen::SystemMenu(r) => self.system_menu_key(r, key),
            Screen::Setup(page, r) => self.setup_key(page, r, key),
            Screen::SystemInfo => self.system_info_key(key),
            Screen::Romm(r) => self.romm_key(r, key),
            Screen::Stickers(s, r) => {
                let n = StickerKind::ALL.len();
                match key {
                    Key::Up => self.screen = Screen::Stickers(s, (r + n - 1) % n),
                    Key::Down => self.screen = Screen::Stickers(s, (r + 1) % n),
                    Key::A => self.toggle_sticker(s, StickerKind::ALL[r]),
                    Key::B | Key::Start | Key::Menu => self.screen = Screen::Card(s),
                    _ => return false,
                }
                true
            }
            // The way back ends at once: the shelf, its game chosen (the button does nothing more).
            Screen::Eject(s) => {
                self.end_eject(s);
                true
            }
            Screen::Back(..) | Screen::Insert(..) => false,
        }
    }

    /// Back from the game at `path` (system `system`): the way back to it, on its system's shelf (Recent when the
    /// shelf does not have it, Shelf space's crate), the game chosen and Home's choice on that shelf. None: the game
    /// is not on the card any more (Home as always).
    pub fn eject_to(&mut self, system: &str, path: &Path) -> Option<Shelf> {
        let shelves: Vec<Shelf> = (0..self.systems.len()).filter(|&i| self.systems[i].name == system).map(Shelf::System).chain([Shelf::Recent]).collect();
        for s in shelves {
            if let Some(i) = self.items(s).iter().position(|it| it.path == path) {
                self.sel[slot(s)] = i;
                if let Some(h) = self.home_entries().iter().position(|e| *e == s) {
                    self.home_sel = h;
                }
                self.screen = Screen::Eject(s);
                self.back_cache = None;
                self.eject_t0 = None;
                self.eject_backdrop = None;
                self.eject_frames = 0;
                self.knows_due = None;
                return Some(s);
            }
        }
        None
    }

    fn end_eject(&mut self, s: Shelf) {
        self.screen = Screen::Shelf(s);
        self.eject_t0 = None;
        self.eject_backdrop = None;
        self.preload.clear_queue();
        self.arm_knows();
    }

    pub fn eject_elapsed(&self) -> std::time::Duration {
        self.clock.unwrap_or_else(|| self.eject_t0.map_or(std::time::Duration::ZERO, |t| t.elapsed()))
    }

    /// Starts the eject clock from the exact moment Frame 1 has been presented to `/dev/fb0`, so startup and cover
    /// decode latency never eat the eject animation.
    pub fn mark_eject_presented(&mut self) {
        if matches!(self.screen, Screen::Eject(_)) && self.eject_frames == 1 {
            self.eject_t0 = Some(std::time::Instant::now());
        }
    }

    /// Starts the insert clock from the moment Frame 1 has been presented to `/dev/fb0`.
    pub fn mark_insert_presented(&mut self) {
        if matches!(self.screen, Screen::Insert(_)) && self.insert_frames == 1 {
            self.insert_t0 = Some(std::time::Instant::now());
        }
    }

    fn settings_hub_key(&mut self, c: usize, key: Key) -> bool {
        let cats = crate::settings::categories(self.has());
        let n = cats.len();
        if n == 0 {
            self.screen = Screen::Home;
            return true;
        }
        let c = c.min(n - 1);
        match key {
            Key::Up => {
                self.screen = Screen::SettingsHub((c + n - 1) % n);
                true
            }
            Key::Down => {
                self.screen = Screen::SettingsHub((c + 1) % n);
                true
            }
            Key::A | Key::Right => {
                self.settings_scroll = 0;
                self.screen = Screen::Settings(cats[c], 0);
                true
            }
            Key::B | Key::Start | Key::Menu => {
                self.screen = Screen::Home;
                self.settings_snap = None;
                self.settings_scroll = 0;
                true
            }
            _ => false,
        }
    }

    fn settings_key(&mut self, cat: crate::settings::Category, r: usize, key: Key) -> bool {
        let has = self.has();
        let rows = crate::settings::category_rows(cat, has);
        let n = rows.len();
        if n == 0 {
            self.settings_scroll = 0;
            self.screen = Screen::SettingsHub(0);
            return true;
        }
        let r = r.min(n - 1);
        let dir = match key {
            Key::Up => {
                self.screen = Screen::Settings(cat, (r + n - 1) % n);
                return true;
            }
            Key::Down => {
                self.screen = Screen::Settings(cat, (r + 1) % n);
                return true;
            }
            // The Device page came from the menu (MENU on Home): B goes back there.
            Key::B if cat == crate::settings::Category::Device => {
                self.from_device = false;
                self.settings_scroll = 0;
                let at = self.system_menu_items().iter().position(|i| *i == MenuItem::Device).unwrap_or(0);
                self.screen = Screen::SystemMenu(at);
                return true;
            }
            Key::B => {
                let cats = crate::settings::categories(has);
                let idx = cats.iter().position(|c| *c == cat).unwrap_or(0);
                self.settings_scroll = 0;
                self.screen = Screen::SettingsHub(idx);
                return true;
            }
            Key::Start | Key::Menu => {
                self.from_device = false;
                self.screen = Screen::Home;
                self.settings_snap = None;
                self.settings_scroll = 0;
                return true;
            }
            Key::Left => -1,
            Key::Right | Key::A => 1,
            _ => return false,
        };
        // A page opened from the Device page comes back to it (`back_to_settings`).
        self.from_device = cat == crate::settings::Category::Device;
        self.change_row(rows[r], key, dir)
    }

    /// Left, Right or A on a Settings row (`dir`: -1 or 1): the row's value changed and kept, or its page opened. The
    /// Settings pages, the Device page and the first-start guide all change a row here, the same way.
    fn change_row(&mut self, row: Row, key: Key, dir: i32) -> bool {
        self.settings_snap = None;
        self.rev = self.rev.wrapping_add(1);
        match row {
            Row::Battery => return false,
            Row::TextSize => {
                self.settings.text_size = self.settings.text_size.next();
                self.settings_scroll = 0;
            }
            Row::Brightness => {
                let Some(f) = self.pwm.clone() else { return false };
                let now = crate::system::level(&f).unwrap_or(5);
                let to = (i32::from(now) + dir).clamp(1, 10) as u8;
                if to == now {
                    return false;
                }
                match crate::system::set_level(&f, to) {
                    Ok(()) => {
                        let seen = self.allium_dir().and_then(|b| crate::system::allium_brightness(&b));
                        self.settings.light = Some((to, seen));
                        self.system_error = None;
                    }
                    Err(e) => {
                        crate::log(&format!("brightness not set: {e}"));
                        self.system_error = Some((Row::Brightness, e));
                    }
                }
            }
            Row::Clock => {
                let Some(base) = self.allium_dir() else { return false };
                let want = !crate::system::ntp(&base).unwrap_or(false);
                let r = crate::system::set_ntp(&base, want, self.wifi_runner.as_ref());
                if let Err(e) = &r {
                    crate::log(&format!("clock not switched: {e}"));
                }
                self.system_error = r.err().map(|e| (Row::Clock, e));
                return true;
            }
            Row::Ssh => {
                return self.toggle_allium_service(Row::Ssh, crate::net::AlliumService::Ssh);
            }
            Row::WebFileBrowser => {
                return self.toggle_allium_service(Row::WebFileBrowser, crate::net::AlliumService::WebFileBrowser);
            }
            Row::Ftp => {
                return self.toggle_allium_service(Row::Ftp, crate::net::AlliumService::Ftp);
            }
            Row::Sleep => {
                let Some(base) = self.allium_dir() else { return false };
                let to = crate::settings::next_sleep(crate::system::sleep_minutes(&base), dir);
                let r = crate::system::set_sleep(&base, to);
                if let Err(e) = &r {
                    crate::log(&format!("sleep timer not set: {e}"));
                }
                self.system_error = r.err().map(|e| (Row::Sleep, e));
                return true;
            }
            Row::SystemInfo => {
                if key == Key::Left {
                    return false;
                }
                self.open_system_info();
                return true;
            }
            Row::About => return false,
            Row::Language => {
                let at = words::CHOICES.iter().position(|c| *c == self.settings.lang).unwrap_or(0) as i32;
                self.settings.lang = words::CHOICES[(at + dir).rem_euclid(words::CHOICES.len() as i32) as usize];
                words::set(self.settings.lang.unwrap_or(self.auto_lang));
                for s in std::sync::Arc::make_mut(&mut self.systems) {
                    s.fullname = crate::parity::system_full_name(&s.name);
                }
            }
            Row::LivedIn => {
                self.settings.lived_in = !self.settings.lived_in;
                self.art.forget_made();
            }
            Row::Companion => {
                self.settings.companion = self.settings.companion.step(dir);
                self.companion_pic = None;
            }
            Row::ClockFormat => self.settings.clock = self.settings.clock.other(),
            Row::ConsoleLooks => {
                if key == Key::Left || self.systems.is_empty() {
                    return false;
                }
                let first = self.systems.iter().position(|s| crate::parity::has_console_variants(&s.name)).unwrap_or(0);
                self.console_from_settings = true;
                self.console_preview = None;
                self.screen = Screen::Console(first);
                return true;
            }
            Row::Sounds => {
                self.settings.sounds = !self.settings.sounds;
                self.sounds.on = self.settings.sounds;
            }
            Row::Sealed => self.settings.sealed = !self.settings.sealed,
            Row::JustPlayPicks => self.settings.just_play_chance = !self.settings.just_play_chance,
            Row::BuiltinPlayer => {
                self.settings.builtin_player = !self.settings.builtin_player;
                self.continue_shot = None;
            }
            Row::PlayerPicture => {
                let mut prefs = crate::core::Prefs::load(&self.data_dir);
                prefs.fit = prefs.fit.step(dir);
                prefs.save(&self.data_dir);
                return true;
            }
            Row::PlayerLook => {
                let mut prefs = crate::core::Prefs::load(&self.data_dir);
                prefs.look = prefs.look.step_for(dir, crate::core::video::LookScope::Gba);
                prefs.save(&self.data_dir);
                return true;
            }
            Row::PlayerRewind => {
                let mut prefs = crate::core::Prefs::load(&self.data_dir);
                prefs.rewind = !prefs.rewind;
                prefs.save(&self.data_dir);
                return true;
            }
            Row::PlayerAutoResume => {
                let mut prefs = crate::core::Prefs::load(&self.data_dir);
                prefs.auto_resume = !prefs.auto_resume;
                prefs.save(&self.data_dir);
                return true;
            }
            Row::Letters => {
                self.settings.style = self.settings.style.next();
                self.restyle();
            }
            Row::Colours => {
                self.settings.colours = self.settings.colours.step(dir);
                // With the home screen on, Allium's menus follow in the matching pocket-ui theme (theme.rs).
                if let Some(base) = self.home.clone() {
                    let sd = self.sd.clone().unwrap_or_else(|| base.parent().map(Path::to_path_buf).unwrap_or_default());
                    let t = crate::theme::follow(&sd, &base, &crate::theme::pak_of(&sd), &self.data_dir, self.settings.colours.name());
                    crate::log(&t.unwrap_or_else(|e| format!("Allium's theme not switched: {e}")));
                }
            }
            Row::ScreenScraper => {
                self.settings.screenscraper = !self.settings.screenscraper;
                if self.settings.screenscraper {
                    crate::scraper::clear_misses(&self.data_dir);
                    self.scraper.wake();
                } else {
                    self.scraper.stop();
                }
            }
            Row::Home => {
                let Some(base) = self.home.clone() else { return false };
                let on = !crate::home::is_on(&base);
                let r = if on { crate::home::switch_on(&base) } else { crate::home::switch_off(&base) };
                if let Err(e) = &r {
                    crate::log(&format!("home screen: {e}"));
                }
                // Allium's menus follow: the colours' pocket-ui theme with the home screen, the theme Allium had back without it
                // (theme.rs). A theme that could not be switched leaves the home screen as switched (the log says why).
                if r.is_ok() {
                    let sd = self.sd.clone().unwrap_or_else(|| base.parent().map(Path::to_path_buf).unwrap_or_default());
                    let t = if on { crate::theme::switch_on(&sd, &base, &crate::theme::pak_of(&sd), &self.data_dir, self.settings.colours.name()) } else { crate::theme::switch_off(&base, &self.data_dir) };
                    crate::log(&t.unwrap_or_else(|e| format!("Allium's theme not switched: {e}")));
                }
                self.home_error = r.err();
                return true;
            }
            Row::Wifi => {
                if key == Key::Left {
                    return false;
                }
                self.open_wifi();
                return true;
            }
            Row::PocketSync => {
                if key == Key::Left {
                    return false;
                }
                self.open_pocket_sync();
                return true;
            }
            Row::Romm => {
                if key == Key::Left {
                    return false;
                }
                if self.romm.config.is_some() && !matches!(self.romm.status(), crate::romm::Status::Ready { .. }) {
                    self.romm.again();
                }
                self.romm_top = 0;
                self.screen = Screen::Romm(0);
                return true;
            }
            Row::BoxArt => {
                self.settings.box_art = !self.settings.box_art;
                if self.settings.box_art {
                    self.boxart.wake();
                } else {
                    self.boxart.stop();
                }
            }
            Row::OwnBoxArt => {
                self.settings.ignore_imgs = !self.settings.ignore_imgs;
                // A run on its way looks for covers by the old choice: it ends, and the next one looks at every game again.
                self.boxart.stop();
                if self.settings.box_art {
                    self.boxart.wake();
                }
                self.scraper.stop();
                if self.settings.screenscraper {
                    self.scraper.wake();
                }
                // The caches know a game by its file, not by which cover it shows: everything made or read from the
                // other covers goes.
                self.preload.clear();
                self.art.forget_made();
                self.art.clear_colours();
            }
            Row::Allium => {
                // As MENU on Home: Allium's list takes over (main), we come back when it ends or starts a game.
                if (key == Key::A || key == Key::Right) && self.allium_list {
                    self.to_allium = true;
                }
                return false;
            }
            Row::Updates => {
                if key != Key::A {
                    return false;
                }
                let Some(u) = &self.updates else { return false };
                if u.busy() || matches!(u.get(), crate::updui::State::Restarting(_)) {
                    return false;
                }
                if u.offer().is_some() {
                    self.screen = Screen::UpdateConfirm(1);
                } else {
                    u.check(false);
                }
                return true;
            }
            Row::ShelfSpace => {
                match crate::settings::next_limit(self.space.limit, dir) {
                    None => self.space.switch_off(),
                    Some(l) => {
                        let recent: Vec<PathBuf> = self.recents.list.iter().map(|r| r.path.clone()).collect();
                        let favs: Vec<PathBuf> = self.favourites.list.iter().map(|f| f.path.clone()).collect();
                        let all: Vec<PathBuf> = self.systems.iter().flat_map(|s| s.games.iter().map(|g| g.path.clone())).collect();
                        self.space.switch_on(l, shelf_space::order(shelf_space::Fill::Recent, &recent, &favs, &all));
                    }
                }
                self.space.save(&self.data_dir);
                self.home_sel = 0;
                self.home_scroll = 0;
            }
        }
        self.settings.save();
        self.remake();
        true
    }

    fn updates_settings_screen(&self) -> Screen {
        self.back_to_settings(Row::Updates)
    }

    /// The Settings page `row` was opened from, its row chosen: the Device page when it was opened there.
    fn back_to_settings(&self, row: Row) -> Screen {
        let has = self.has();
        if self.from_device {
            if let Some(at) = crate::settings::device_rows(has).iter().position(|w| *w == row) {
                return Screen::Settings(crate::settings::Category::Device, at);
            }
        }
        let cat = row.category();
        let at = crate::settings::category_rows(cat, has).iter().position(|w| *w == row).unwrap_or(0);
        Screen::Settings(cat, at)
    }

    /// Confirmation modal for an offered update: Up/Down chooses between Install now (0) and Cancel (1);
    /// Left/Right do nothing; B/Menu/Start or A on Cancel close without downloading; only A on Install now downloads.
    fn update_confirm_key(&mut self, sel: usize, key: Key) -> bool {
        let has_offer = self.updates.as_ref().and_then(|u| u.offer()).is_some();
        if !has_offer {
            self.screen = self.updates_settings_screen();
            return true;
        }
        let sel = sel.min(1);
        match key {
            Key::Up | Key::Down => {
                self.screen = Screen::UpdateConfirm(1 - sel);
                true
            }
            Key::B | Key::Menu | Key::Start => {
                self.screen = self.updates_settings_screen();
                true
            }
            Key::A => {
                if sel == 0 {
                    if let Some(u) = &self.updates {
                        u.install();
                    }
                    self.settings_snap = None;
                    self.rev = self.rev.wrapping_add(1);
                }
                self.screen = self.updates_settings_screen();
                true
            }
            _ => false,
        }
    }

    fn toggle_allium_service(&mut self, row: Row, service: crate::net::AlliumService) -> bool {
        let Some(base) = self.allium_dir() else { return false };
        let want = !crate::net::allium_service(&base, service).unwrap_or(false);
        let res = crate::net::set_allium_service(&base, service, want, self.wifi_runner.as_ref());
        if let Err(e) = &res {
            crate::log(&format!("{} not switched: {e}", service.json_key()));
        }
        self.system_error = res.err().map(|e| (row, e));
        true
    }

    /// Opens the System & storage info page (snapshots live SD/Wi-Fi/OS/memory once; dropped on close).
    pub fn open_system_info(&mut self) {
        let storage = self.sd.as_deref().or(Some(self.data_dir.as_path())).and_then(crate::system::storage_bytes);
        let wifi_status = self.request_wifi_status();
        let os_label = match self.sd.as_deref() {
            Some(sd) => crate::os::label(sd),
            None if self.onion => "OnionOS".into(),
            None => "Allium".into(),
        };
        let version = format!("{} ({})", env!("CARGO_PKG_VERSION"), option_env!("POCKET_MINI_COMMIT").unwrap_or("dev"));
        let mem = crate::system::memory_now();
        self.system_info_snap = Some(SystemInfoSnap {
            storage,
            wifi_status,
            os_label,
            version,
            mem,
            log_path: ".pocket-mini/log".into(),
        });
        self.system_info_scroll = 0;
        self.screen = Screen::SystemInfo;
        self.settings_snap = None;
        self.rev = self.rev.wrapping_add(1);
    }

    fn system_info_key(&mut self, key: Key) -> bool {
        match key {
            Key::Up => {
                let prev = self.system_info_scroll;
                self.system_info_scroll = (self.system_info_scroll - self.s(48)).max(0);
                if self.system_info_scroll != prev {
                    self.rev = self.rev.wrapping_add(1);
                    true
                } else {
                    false
                }
            }
            Key::Down => {
                self.system_info_scroll += self.s(48);
                self.rev = self.rev.wrapping_add(1);
                true
            }
            Key::B => {
                self.system_info_snap = None;
                self.system_info_scroll = 0;
                self.screen = self.back_to_settings(Row::SystemInfo);
                self.rev = self.rev.wrapping_add(1);
                true
            }
            Key::Start | Key::Menu => {
                self.system_info_snap = None;
                self.system_info_scroll = 0;
                self.settings_snap = None;
                self.screen = Screen::Home;
                self.rev = self.rev.wrapping_add(1);
                true
            }
            _ => false,
        }
    }

    fn wifi_source(&self) -> std::sync::Arc<dyn crate::wifi_ui::WifiBackend> {
        self.wifi_backend.clone().unwrap_or_else(|| {
            std::sync::Arc::new(crate::wifi_ui::LinuxWifi::new(self.sd.clone(), self.onion))
        })
    }

    fn request_wifi_status(&mut self) -> Option<crate::wifi_ui::WifiStatus> {
        self.wifi_query = None;
        if !self.wifi { return None; }
        let backend = self.wifi_source();
        if let Some(status) = backend.cached_status() { return Some(status); }
        let (tx, rx) = std::sync::mpsc::channel();
        if std::thread::Builder::new().name("wifi-status".into()).stack_size(64 * 1024).spawn(move || {
            let _ = tx.send(backend.status());
        }).is_ok() {
            self.wifi_query = Some(rx);
        }
        None
    }

    /// Opens the Wi-Fi scanner and manager page (allocated on demand, dropped on close).
    pub fn open_wifi(&mut self) {
        self.wifi_query = None;
        self.wifi_page = Some(crate::wifi_ui::WifiPage::open(self.wifi_source()));
        self.screen = Screen::Wifi;
        self.settings_snap = None;
        self.rev = self.rev.wrapping_add(1);
    }

    /// True while the Wi-Fi page's background worker is scanning, toggling, connecting or forgetting.
    pub fn wifi_busy(&self) -> bool {
        self.wifi_query.is_some() || self.wifi_page.as_ref().is_some_and(|p| p.mgr.needs_poll())
    }

    /// True when the Wi-Fi background worker posted a new status or scan result to paint.
    pub fn wifi_fresh(&mut self) -> bool {
        let mut fresh = self.wifi_page.as_ref().is_some_and(|p| p.mgr.take_fresh());
        if let Some(rx) = &self.wifi_query {
            if !matches!(self.screen, Screen::QuickSettings(_) | Screen::SystemInfo) {
                self.wifi_query = None;
            } else {
                match rx.try_recv() {
                    Ok(st) => {
                        self.wifi_query = None;
                        if matches!(self.screen, Screen::QuickSettings(_)) {
                            self.wifi_switched = Some(st.is_on());
                            self.quick_ssid = st.connected_ssid().map(str::to_owned);
                        } else if let Some(snap) = &mut self.system_info_snap {
                            snap.wifi_status = Some(st);
                        }
                        fresh = true;
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => self.wifi_query = None,
                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                }
            }
        }
        if fresh {
            if let Some(p) = &self.wifi_page {
                self.wifi_switched = Some(p.is_on_view());
            }
            self.settings_snap = None;
            self.rev = self.rev.wrapping_add(1);
        }
        fresh
    }

    fn wifi_key(&mut self, key: Key) -> bool {
        let Some(page) = self.wifi_page.as_mut() else {
            self.screen = Screen::SettingsHub(0);
            return true;
        };
        let action = page.on_key(key);
        let on_now = page.is_on_view();
        match action {
            crate::wifi_ui::WifiAction::None => false,
            crate::wifi_ui::WifiAction::Changed => {
                self.wifi_switched = Some(on_now);
                self.rev = self.rev.wrapping_add(1);
                true
            }
            crate::wifi_ui::WifiAction::TurnedOff => {
                self.wifi_switched = Some(false);
                self.romm.stop_download();
                self.boxart.stop();
                self.scraper.stop();
                self.rev = self.rev.wrapping_add(1);
                true
            }
            crate::wifi_ui::WifiAction::Close => {
                self.wifi_switched = Some(on_now);
                self.wifi_page = None;
                self.settings_snap = None;
                self.screen = self.back_to_settings(Row::Wifi);
                self.rev = self.rev.wrapping_add(1);
                true
            }
        }
    }

    /// Allium's folder on this card (None in the tests without a card).
    fn allium_dir(&self) -> Option<PathBuf> {
        self.sd.as_deref().map(allium_base)
    }

    /// Wi-Fi as Allium's switch has it (what was just switched here first; without Allium's file: whether it is up).
    fn wifi_on_now(&self) -> bool {
        self.wifi_switched
            .or_else(|| self.allium_dir().and_then(|b| crate::net::allium_switch(&b)))
            .unwrap_or_else(|| (self.net_up)())
    }

    /// Just Play (A on its row of Home, SELECT on Home; Right on its card): a game picked for you, on its card.
    /// `fresh`: asked from Home (the games it showed before may come again).
    fn just_play_now(&mut self, fresh: bool) -> bool {
        if fresh {
            self.jp_shown.clear();
        }
        let recent: Vec<PathBuf> = self.recents.list.iter().map(|r| r.path.clone()).collect();
        let chance = self.settings.just_play_chance;
        let filter = self.shelf_filter;
        // One pass over the borrowed library: (system, game) as the index, never a copy of the card's games.
        let mut seed = self.jp_seed;
        let picked = {
            let me = &*self;
            let games = me.systems.iter().enumerate().flat_map(|(si, sys)| sys.games.iter().enumerate().map(move |(gi, g)| (si, gi, g)));
            let visible = games.filter(|(_, _, g)| me.shelf_filter_keeps(filter, &g.path));
            let ranked = visible.map(|(si, gi, g)| (((si as u64) << 32) | gi as u64, g.path.as_path(), if chance { crate::justplay::Group::Chance } else { me.just_play_group(&g.path) }));
            crate::justplay::pick(ranked, &recent, &me.jp_shown, &mut seed)
        };
        self.jp_seed = seed;
        let Some(pick) = picked else { return false };
        let (si, gi) = ((pick.index >> 32) as usize, (pick.index & 0xffff_ffff) as usize);
        let (sys, game) = (&self.systems[si], &self.systems[si].games[gi]);
        let chosen = (sys.name.clone(), game.name.clone(), game.path.clone());
        self.jp_shown.push(chosen.2.clone());
        self.jp_reason = pick.group.reason();
        self.just_play = Some(chosen);
        self.shelves.remove(&slot(Shelf::JustPlay));
        self.shelf_tallest.remove(&slot(Shelf::JustPlay));
        self.sel[slot(Shelf::JustPlay)] = 0;
        self.screen = Screen::Card(Shelf::JustPlay);
        self.rev = self.rev.wrapping_add(1);
        true
    }

    /// Whether the shelf's filter (Favourites, Completed, Unplayed) shows a game: Just Play never leaves it.
    fn shelf_filter_keeps(&self, filter: crate::parity::ShelfFilter, rom: &Path) -> bool {
        match filter {
            crate::parity::ShelfFilter::All => true,
            crate::parity::ShelfFilter::Favourites => self.favourites.contains(rom),
            crate::parity::ShelfFilter::Completed => self.completed.has(rom),
            crate::parity::ShelfFilter::Unplayed => !self.started(rom),
        }
    }

    /// A start the card remembers: in Recent, Allium's count, a save or state in its folders.
    fn started(&self, rom: &Path) -> bool {
        self.recents.list.iter().any(|r| r.path == rom) || self.row(rom).is_some_and(|r| r.play_count > 0 || r.last_played > 0) || self.knows.as_ref().is_some_and(|k| k.played(rom))
    }

    /// Just Play's group for a game, from what the shelf already holds (no file is read).
    fn just_play_group(&self, rom: &Path) -> crate::justplay::Group {
        use crate::justplay::Group;
        let stickers = self.stickers.get(rom).copied().unwrap_or_default();
        if self.completed.has(rom) || stickers.completed {
            return Group::Completed;
        }
        if stickers.playing {
            return Group::PlayingNow;
        }
        let started = self.started(rom);
        if !started && (self.favourites.contains(rom) || stickers.favourite) {
            return Group::NewFavourite;
        }
        Group::Open { started }
    }

    /// The Pocket Sync page: the paired handheld read from the card, the recently played games.
    pub fn open_pocket_sync(&mut self) {
        let mut recent: Vec<&pocket_ui::recents::Recent> = self.recents.list.iter().collect();
        recent.sort_by_key(|r| std::cmp::Reverse(r.last_played));
        // RomM's save sync on: its games stay RomM's; with its list not read yet, every game (never two syncs on a save).
        let romm_on = self.romm.config.is_some() && self.settings.romm_saves;
        let romms: Option<std::collections::HashSet<PathBuf>> = romm_on
            .then(|| self.romm.list.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|l| crate::romm::matched(l, &self.systems).into_iter().map(|(_, p)| p).collect()))
            .flatten();
        let rows = recent
            .into_iter()
            .filter(|r| r.path.exists())
            .map(|r| crate::pocket_sync_ui::GameRow {
                title: r.name.clone(),
                system: r.system.clone(),
                path: r.path.clone(),
                state: None,
                romm: romm_on && romms.as_ref().is_none_or(|set| set.contains(&r.path)),
            })
            .collect();
        let env = self.pocket_sync_env();
        self.pocket_sync_page = Some(crate::pocket_sync_ui::Page::open(&env, rows));
        self.screen = Screen::PocketSync;
        self.rev = self.rev.wrapping_add(1);
    }

    fn pocket_sync_env(&self) -> crate::pocket_sync_ui::Env {
        crate::pocket_sync_ui::Env {
            data: self.data_dir.clone(),
            sd: self.sd.clone().unwrap_or_default(),
            builtin: self.settings.builtin_player,
            gate: self.romm.pocket_gate.clone(),
            wifi: self.wifi && (self.net_up)(),
        }
    }

    /// An action of the Pocket Sync page runs (the loop looks again soon).
    pub fn pocket_sync_busy(&self) -> bool {
        self.pocket_sync_page.as_ref().is_some_and(|p| p.busy())
    }

    /// The Pocket Sync page's action answered: something new to paint.
    pub fn pocket_sync_fresh(&mut self) -> bool {
        let fresh = self.pocket_sync_page.as_mut().is_some_and(|p| p.poll());
        if fresh {
            self.rev = self.rev.wrapping_add(1);
        }
        fresh
    }

    fn pocket_sync_key(&mut self, key: Key) -> bool {
        let env = self.pocket_sync_env();
        let Some(page) = self.pocket_sync_page.as_mut() else {
            self.screen = Screen::SettingsHub(0);
            return true;
        };
        match page.key(key, &env) {
            crate::pocket_sync_ui::Key2::Nothing => false,
            crate::pocket_sync_ui::Key2::Changed => {
                self.rev = self.rev.wrapping_add(1);
                true
            }
            crate::pocket_sync_ui::Key2::Close => {
                self.pocket_sync_page = None;
                self.settings_snap = None;
                let cat = Row::PocketSync.category();
                let at = crate::settings::category_rows(cat, self.has()).iter().position(|w| *w == Row::PocketSync).unwrap_or(0);
                self.screen = Screen::Settings(cat, at);
                self.rev = self.rev.wrapping_add(1);
                true
            }
        }
    }

    /// The RomM page's games: the server's games not on the card (made again when the list or the card changed).
    pub fn romm_games(&mut self) -> Rc<Vec<crate::romm::Remote>> {
        if let Some(v) = &self.romm_rows {
            return v.clone();
        }
        let v = Rc::new(self.romm.missing(&self.systems));
        self.romm_rows = Some(v.clone());
        v
    }

    /// RomM's thread said something: the page's rows are made again, and a game that came down goes on its shelf.
    /// True when there is something to paint.
    pub fn romm_fresh(&mut self) -> bool {
        if !self.romm.take_fresh() {
            return false;
        }
        self.romm_rows = None;
        if let Some((g, path)) = self.romm.take_downloaded() {
            // RomM's file, noted as such: its save syncs without its MD5 being read again.
            let files = [pocket_ui::romm_saves::GameFile { path: path.clone(), size: Some(g.size), md5: g.md5.clone() }];
            pocket_ui::romm_saves::note_romms_file(&self.data_dir, g.id, &files);
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or(&g.file).to_string();
            let game = pocket_ui::library::Game {
                name: pocket_ui::disc_serial::shelf_name(&stem),
                path,
            };
            let systems = std::sync::Arc::make_mut(&mut self.systems);
            match systems.iter_mut().find(|s| s.name == g.system) {
                Some(s) => {
                    s.games.push(game);
                    s.games.sort_by_cached_key(|g| g.name.to_lowercase());
                }
                None => {
                    let fullname = crate::library::full_name(&g.system);
                    systems.push(System {
                        name: g.system.clone(),
                        fullname,
                        emulator: None,
                        core: None,
                        emulators: Vec::new(),
                        parts: Vec::new(),
                        games: vec![game],
                    });
                    systems.sort_by_cached_key(|s| s.fullname.to_lowercase());
                    let k = systems.iter().position(|s| s.name == g.system).unwrap_or(systems.len() - 1);
                    self.system_added_at(k);
                }
            }
            self.remake();
        } else {
            self.settings_snap = None;
            self.rev = self.rev.wrapping_add(1);
        }
        true
    }

    /// A system went in at index `k` of `systems`: every held system index at or after it moves up one, so the open
    /// shelf, card or insert scene, Search's system, Home's choice and each shelf's place stay on the same system.
    fn system_added_at(&mut self, k: usize) {
        let home_at = self.home_entries().iter().position(|e| *e == Shelf::System(k));
        let shift = |s: Shelf| match s {
            Shelf::System(i) if i >= k => Shelf::System(i + 1),
            other => other,
        };
        self.screen = match self.screen {
            Screen::Shelf(s) => Screen::Shelf(shift(s)),
            Screen::Card(s) => Screen::Card(shift(s)),
            Screen::Back(s, f) => Screen::Back(shift(s), f),
            Screen::Insert(s) => Screen::Insert(shift(s)),
            Screen::Eject(s) => Screen::Eject(shift(s)),
            other => other,
        };
        if let Some(i) = self.search.system.as_mut() {
            if *i >= k {
                *i += 1;
            }
        }
        if let Some(h) = home_at {
            if self.home_sel >= h {
                self.home_sel += 1;
            }
            if self.home_scroll >= h {
                self.home_scroll += 1;
            }
        }
        let at = slot(Shelf::System(k)).min(self.sel.len());
        self.sel.insert(at, 0);
        let at = slot(Shelf::System(k)).min(self.scroll.len());
        self.scroll.insert(at, 0);
    }

    /// The RomM page's buttons: up and down, A on the first row switches the save sync, A on a game downloads it (A
    /// again stops it), B back to Settings. Without `romm.json`, shows the setup guide and B returns to Settings.
    fn romm_key(&mut self, r: usize, key: Key) -> bool {
        if self.romm.config.is_none() {
            return match key {
                Key::B | Key::Start | Key::Menu => {
                    let cat = Row::Romm.category();
                    let at = crate::settings::category_rows(cat, self.has()).iter().position(|w| *w == Row::Romm).unwrap_or(0);
                    self.screen = Screen::Settings(cat, at);
                    true
                }
                _ => false,
            };
        }
        let games = self.romm_games();
        let n = games.len() + 1;
        let r = r.min(n - 1);
        match key {
            Key::Up => self.screen = Screen::Romm((r + n - 1) % n),
            Key::Down => self.screen = Screen::Romm((r + 1) % n),
            Key::B | Key::Start | Key::Menu => {
                let cat = Row::Romm.category();
                let at = crate::settings::category_rows(cat, self.has()).iter().position(|w| *w == Row::Romm).unwrap_or(0);
                self.screen = Screen::Settings(cat, at);
            }
            Key::A | Key::Left | Key::Right if r == 0 => {
                self.settings.romm_saves = !self.settings.romm_saves;
                self.romm.set_saves(self.settings.romm_saves);
                self.settings.save();
            }
            Key::A => {
                let g = games[r - 1].clone();
                let running = self.romm.download.as_ref().filter(|d| d.result.lock().unwrap().is_none()).map(|d| d.game.id);
                if running == Some(g.id) {
                    self.romm.stop_download();
                } else if running.is_none() && (self.net_up)() {
                    let Some(cfg) = self.romm.config.clone() else { return false };
                    let sd = self.sd.clone().unwrap_or_default();
                    let systems = self.systems.clone();
                    if !self.romm.start_download(g, &sd, &systems, Box::new(crate::romm::Https::new(&cfg))) {
                        return false;
                    }
                } else {
                    return false;
                }
            }
            _ => return false,
        }
        true
    }

    /// SELECT with Shelf space on: a shelf's game into the crate; a crate's game onto the shelf, onto a free place or
    /// in the place of the shelf's game played longest ago.
    fn crate_move(&mut self, s: Shelf) -> bool {
        let Some(it) = self.selected(s) else { return false };
        let moved = if s == Shelf::Crate {
            if self.space.free() > 0 {
                self.space.put(&it.path)
            } else {
                let last = |p: &Path| self.recents.list.iter().find(|r| r.path == p).map_or(0, |r| r.last_played);
                let stalest = self.space.shelf.iter().min_by_key(|p| last(p)).cloned();
                stalest.is_some_and(|out| self.space.swap(&out, &it.path))
            }
        } else {
            self.space.put_away(&it.path)
        };
        if moved {
            self.space.save(&self.data_dir);
            self.remake();
        }
        moved
    }

    fn toggle_sticker(&mut self, s: Shelf, k: StickerKind) {
        let Some(it) = self.selected(s) else { return };
        let mut case = self.stickers.get(&it.path).copied().unwrap_or_default();
        let year = pocket_ui::case_stickers::default_year(None, this_year());
        case.set(k, !case.has(k), year);
        if case.is_empty() {
            self.stickers.remove(&it.path);
        } else {
            self.stickers.insert(it.path.clone(), case);
        }
        let _ = pocket_ui::fsutil::write_atomic(&self.data_dir.join("stickers.json"), serde_json::to_string(&self.stickers).unwrap_or_default().as_bytes());
        self.remake();
    }

    /// How long the insert scene has been running.
    pub fn insert_elapsed(&self) -> std::time::Duration {
        self.clock.unwrap_or_else(|| self.insert_t0.map_or(std::time::Duration::ZERO, |t| t.elapsed()))
    }

    /// The next frame of a flip or the insert scene; false when nothing more moves. At the insert scene's end the game
    /// is chosen (`start`) and its pictures are dropped.
    pub fn step(&mut self) -> bool {
        match self.screen {
            Screen::Back(s, f) if f < 2 => {
                if self.clock.is_none() && self.turn_t0.is_none() {
                    self.turn_t0 = Some(std::time::Instant::now());
                }
                let done = match self.clock {
                    Some(t) => t >= TURN,
                    None => self.turn_t0.is_some_and(|t| t.elapsed() >= TURN),
                };
                if done {
                    self.turn_t0 = None;
                    self.turn = None;
                    self.turn_dirty = None;
                    if f == 0 {
                        self.screen = Screen::Back(s, 2);
                    } else {
                        // Back on the front: the back's picture is given back at once.
                        self.screen = Screen::Card(s);
                        self.back_cache = None;
                    }
                }
                !done
            }
            Screen::Eject(s) => {
                let done = self.eject_t0.is_some() && self.eject_elapsed() >= EJECT;
                if done {
                    self.end_eject(s);
                }
                !done
            }
            Screen::Insert(s) => {
                if self.insert.is_none() && self.inserting(s).is_none() {
                    // The game left the shelf before the scene's first frame: no scene to wait for, its page instead.
                    let pinned = self.insert_rom.take();
                    self.insert_t0 = None;
                    self.insert_frames = 0;
                    self.start = None;
                    match pinned {
                        Some(rom) => self.recover("Game not found".into(), Some(FailedGame::by_file(&rom))),
                        None => self.screen = Screen::Shelf(s),
                    }
                    self.invalidate_canvas();
                    return false;
                }
                let done = self.insert.as_ref().is_some_and(|i| i.done(self.insert_elapsed()));
                if done {
                    self.insert = None;
                    self.insert_t0 = None;
                    self.insert_frames = 0;
                    let pinned = self.insert_rom.take();
                    self.start = match &pinned {
                        Some(rom) => self.items(s).iter().position(|it| it.path == *rom).map(|i| {
                            // The card shown after it is the game that starts, wherever the shelf put it meanwhile.
                            self.sel[slot(s)] = i;
                            self.items(s)[i].clone()
                        }),
                        None => self.selected(s),
                    };
                    if let Some(it) = &self.start {
                        self.unsealed.insert(it.path.clone());
                    }
                    self.screen = Screen::Card(s);
                    if self.start.is_none() {
                        if let Some(rom) = pinned {
                            // The game went off the shelf during the scene: that file's page, nothing else starts.
                            self.recover("Game not found".into(), Some(FailedGame::by_file(&rom)));
                            return false;
                        }
                    }
                }
                !done
            }
            _ => false,
        }
    }

    pub fn animating(&self) -> bool {
        matches!(self.screen, Screen::Back(_, 0 | 1) | Screen::Insert(..) | Screen::Eject(..))
    }

    fn star(&mut self, s: Shelf) {
        if let Some(it) = self.selected(s) {
            self.favourites.toggle(&it.system, &it.title, &it.path);
            self.shelves.remove(&slot(Shelf::Favourites));
            self.shelf_tallest.remove(&slot(Shelf::Favourites));
            if self.shelf_filter == crate::parity::ShelfFilter::Favourites {
                self.shelves.remove(&slot(s));
                self.shelf_tallest.remove(&slot(s));
            }
            self.rev = self.rev.wrapping_add(1);
        }
    }

    /// The files a game has to read: the player's notes first, then its guides (`guides`).
    fn docs_of(&self, it: &Item) -> Vec<PathBuf> {
        let folder = it.path.parent().and_then(|p| p.file_name()).map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        let mut v: Vec<PathBuf> = crate::guides::notes(&self.data_dir, &folder, &it.path).into_iter().collect();
        v.extend(crate::guides::for_game(&it.path, &self.games_dir(&it.path)));
        v
    }

    /// The card's `Roms/` (Allium's games folder), where the way up to a game's guides ends.
    fn games_dir(&self, rom: &Path) -> PathBuf {
        match &self.sd {
            Some(sd) => std::env::var_os("ALLIUM_GAMES_DIR").map(PathBuf::from).unwrap_or_else(|| sd.join("Roms")),
            None => rom.ancestors().find(|a| a.file_name().is_some_and(|n| n == "Roms")).map(Path::to_path_buf).unwrap_or_else(|| rom.parent().map(Path::to_path_buf).unwrap_or_default()),
        }
    }

    /// L on a card: its notes and guides, the first one open (nothing to read: nothing happens).
    /// The card's save path resolver for the card at `sd` (the same answer the player and RomM use).
    fn care_resolver(&self) -> Result<crate::core::resolver::Resolver, String> {
        let sd = self.sd.as_deref().ok_or("No card")?;
        crate::core::resolver::Resolver::focused(sd, &self.data_dir, self.settings.builtin_player, &[]).map_err(|e| format!("The card's games could not be read: {e}"))
    }

    /// Reads what the Saves & check page shows for the game on `s`'s card (once per visit; again after an action).
    fn read_care(&mut self, s: Shelf) {
        let Some(it) = self.selected(s) else { return };
        let overview = self.care_resolver().and_then(|r| crate::savecare::overview(&r, &it.system, &it.path));
        let exports = self.sd.as_deref().map(|sd| crate::savecare::list(sd, &it.system, &it.path)).unwrap_or_default();
        let (msg, check) = match self.care.take() {
            Some(v) if v.rom == it.path => (v.msg, v.check),
            _ => (None, None),
        };
        self.care = Some(CareView { rom: it.path.clone(), overview, exports, msg, confirm: None, check });
    }

    /// DOWN on a game's card: its saves and the Game check.
    fn open_care(&mut self, s: Shelf) -> bool {
        if self.selected(s).is_none() {
            return false;
        }
        self.care = None;
        self.read_care(s);
        self.screen = Screen::Care(s, 0);
        true
    }

    fn care_say(&mut self, msg: String) {
        if let Some(v) = &mut self.care {
            v.msg = Some(msg);
        }
    }

    fn care_key(&mut self, s: Shelf, r: usize, key: Key) -> bool {
        let n = CARE_ACTIONS.len();
        match key {
            Key::Up => self.screen = Screen::Care(s, (r + n - 1) % n),
            Key::Down => self.screen = Screen::Care(s, (r + 1) % n),
            Key::B | Key::Menu => {
                self.care = None;
                self.screen = Screen::Card(s);
            }
            Key::A => match r {
                0 => {
                    let Some(it) = self.selected(s) else { return false };
                    let done = self.care_resolver().and_then(|res| crate::savecare::export(self.sd.as_deref().unwrap_or(Path::new("/")), &res, &it.system, &it.path, "export"));
                    let msg = match done {
                        Ok(g) => format!("{} {}", t("Copy saved:"), g.dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
                        Err(e) => t(&e),
                    };
                    self.read_care(s);
                    self.care_say(msg);
                }
                1 => {
                    if self.care.as_ref().is_some_and(|v| v.exports.is_empty()) {
                        self.care_say(t("No copies yet. Export one first"));
                    } else {
                        if let Some(v) = &mut self.care {
                            v.confirm = None;
                            v.msg = None;
                        }
                        self.screen = Screen::Restore(s, 0);
                    }
                }
                _ => self.run_check(s),
            },
            _ => return false,
        }
        true
    }

    /// The Game check for the game on `s`'s card, shown on its page.
    fn run_check(&mut self, s: Shelf) {
        let Some(it) = self.selected(s) else { return };
        let Some(sd) = self.sd.clone() else { return };
        let report = crate::gamecheck::check(&sd, &self.data_dir, crate::os::detect(&sd), &it.system, &it.path);
        if self.care.as_ref().is_none_or(|v| v.rom != it.path) {
            self.read_care(s);
        }
        if let Some(v) = &mut self.care {
            v.check = Some(report);
        }
        self.screen = Screen::Check(s);
    }

    fn restore_key(&mut self, s: Shelf, r: usize, key: Key) -> bool {
        let n = self.care.as_ref().map_or(0, |v| v.exports.len()).max(1);
        let confirm = self.care.as_ref().and_then(|v| v.confirm);
        match key {
            Key::Up | Key::Down => {
                let to = if key == Key::Up { (r + n - 1) % n } else { (r + 1) % n };
                if let Some(v) = &mut self.care {
                    v.confirm = None;
                }
                self.screen = Screen::Restore(s, to);
            }
            Key::B | Key::Menu if confirm.is_some() => {
                if let Some(v) = &mut self.care {
                    v.confirm = None;
                }
            }
            Key::B | Key::Menu => self.screen = Screen::Care(s, 1),
            Key::A => {
                let Some(g) = self.care.as_ref().and_then(|v| v.exports.get(r)) else { return false };
                if let Err(e) = &g.verified {
                    let e = format!("{} {}", t("This copy cannot be restored:"), t(e));
                    self.care_say(e);
                    return true;
                }
                if confirm != Some(r) {
                    if let Some(v) = &mut self.care {
                        v.confirm = Some(r);
                        v.msg = None;
                    }
                    return true;
                }
                let dir = g.dir.clone();
                let Some(it) = self.selected(s) else { return false };
                let busy = crate::savecare::Busy { romm: self.romm.busy() || self.romm.download.as_ref().is_some_and(|d| d.result.lock().unwrap().is_none()) };
                let sd = self.sd.clone().unwrap_or_default();
                let done = self.care_resolver().and_then(|res| crate::savecare::restore(&sd, &self.data_dir, &res, &it.system, &it.path, &dir, busy));
                let msg = match done {
                    Ok(_) => {
                        // What was read from the old save is not true any more: the case's line, its pictures, Continue.
                        if let Some(k) = &mut self.knows {
                            k.forget(&it.path);
                        }
                        self.back_cache = None;
                        self.continue_shot = None;
                        self.shot = None;
                        self.rev = self.rev.wrapping_add(1);
                        t("Restored. The copy before it is in Save Exports")
                    }
                    Err(e) => t(&e),
                };
                self.read_care(s);
                self.care_say(msg);
                self.screen = Screen::Care(s, 1);
            }
            _ => return false,
        }
        true
    }

    /// A size for the page: bytes below a kilobyte, else kilobytes.
    fn care_size(n: u64) -> String {
        if n < 1024 { format!("{n} B") } else { format!("{} KB", n.div_ceil(1024)) }
    }

    /// The page frame the three Saves & check pages share: the game above, the page's name, then `y` where its lines
    /// start (and the left edge and width of the lines).
    fn care_head(&mut self, c: &mut Canvas, s: Shelf, head: &str) -> (i32, i32, i32) {
        let p = self.pal();
        let l = self.s(LEFT);
        let (body, title) = (self.px(21), self.px(37));
        let max = self.w - 2 * l;
        if let Some(it) = self.selected(s) {
            self.crumb(c, &it.title);
        }
        let head = self.text.fit(Face::Title, title, head, max);
        self.text.draw(c, Face::Title, title, l + self.s(4), self.s(80), p.text, &head);
        (self.s(118), l + self.s(4), max - self.s(8))
    }

    /// Lines of `(text, colour)` from `y` while they stay above `floor`, each wrapped to at most `wrap` lines of `w`
    /// (the last one shortened); an entry that does not fit whole is left out with the rest. The y after the last.
    #[allow(clippy::too_many_arguments)]
    fn care_lines(&mut self, c: &mut Canvas, lines: &[(String, u32)], x: i32, mut y: i32, w: i32, floor: i32, wrap: usize) -> i32 {
        let px = self.tpx(Face::Body, 19);
        let step = self.tline(Face::Body, 19, self.s(26));
        let up = self.ink_up(Face::Body, px);
        for (text, col) in lines {
            let parts = self.text.wrap_at_most(Face::Body, px, text, w, wrap.max(1));
            if y + step * parts.len() as i32 > floor {
                break;
            }
            for part in parts {
                let fitted = self.text.fit(Face::Body, px, &part, w);
                self.text.draw(c, Face::Body, px, x, y + up, *col, &fitted);
                y += step;
            }
        }
        y
    }

    fn paint_care(&mut self, c: &mut Canvas, s: Shelf, r: usize) {
        let p = self.pal();
        let (y0, x, w) = self.care_head(c, s, &t("Saves & check"));
        let mut lines: Vec<(String, u32)> = Vec::new();
        let (exports, msg, overview) = match &self.care {
            Some(v) => (v.exports.len(), v.msg.clone(), v.overview.as_ref().map(|o| o.clone()).map_err(|e| e.clone())),
            None => (0, None, Err("No card".to_string())),
        };
        match &overview {
            Err(e) => lines.push((format!("{} {}", t("Save path unclear:"), t(e)), p.amber)),
            Ok(o) => {
                let when = |t: u64| crate::core::saves::when_text(std::time::UNIX_EPOCH + std::time::Duration::from_secs(t));
                lines.push(match o.srm.there {
                    Some((n, at)) => (format!("{} {} · {}", t("Battery save:"), Self::care_size(n), when(at)), p.text),
                    None if o.shared => (t("Shared save found"), p.amber),
                    None => (t("No battery save yet"), p.text),
                });
                lines.push(match o.rtc.there {
                    Some((n, _)) => (format!("{} {}", t("Clock file (RTC):"), Self::care_size(n)), p.text),
                    None => (t("No clock file (RTC)"), p.dust),
                });
                lines.push((format!("{} {exports}", t("Copies in Save Exports:")), p.quiet));
                for cp in o.copies.iter().take(4) {
                    let size = cp.file.there.map_or(String::new(), |(n, _)| Self::care_size(n));
                    let which = if cp.clock { ".rtc" } else { ".srm" };
                    lines.push((format!("{} ({which}) · {size}", t(cp.origin.label())), p.chalk));
                }
                if o.copies.len() > 4 {
                    lines.push((format!("+{} {}", o.copies.len() - 4, t("more copies")), p.dust));
                }
                if o.retroarch_resume {
                    lines.push((t("RetroArch keeps its own resume point for this game"), p.dust));
                }
            }
        }
        if overview.is_err() {
            lines.push((format!("{} {exports}", t("Copies in Save Exports:")), p.quiet));
        }
        let px = self.tpx(Face::Body, 21);
        let (up, down) = (self.ink_up(Face::Body, px), self.ink_down(Face::Body, px));
        let pitch = self.tline(Face::Body, 21, self.s(46));
        let rh = (pitch - self.s(6)).max(up + down + self.s(12));
        let rows_top = self.s(482) - pitch * CARE_ACTIONS.len() as i32 - self.s(8);
        let msg_floor = if msg.is_some() { rows_top - self.s(30) } else { rows_top - self.s(4) };
        self.care_lines(c, &lines, x, y0, w, msg_floor, 1);
        if let Some(m) = msg {
            let px = self.tpx(Face::Body, 19);
            let fitted = self.text.fit(Face::Body, px, &m, w);
            self.text.draw(c, Face::Body, px, x, rows_top - self.s(10), p.amber, &fitted);
        }
        for (i, a) in CARE_ACTIONS.iter().enumerate() {
            let ry = rows_top + i as i32 * pitch;
            if i == r {
                crate::parity::chrome_select(c, x - self.s(8), ry, w + self.s(16), rh, self.s(6), self.retro_u(), p.chip, p.ink, self.is_retro(), false);
            }
            let fitted = self.text.fit(Face::Body, px, &t(a), w - self.s(8));
            self.text.draw(c, Face::Body, px, x + self.s(6), ry + (rh + up - down) / 2, if i == r { p.ink } else { p.text }, &fitted);
        }
        self.hints(c, &[("A", t("Choose")), ("B", t("Back"))]);
    }

    fn paint_restore(&mut self, c: &mut Canvas, s: Shelf, r: usize) {
        let p = self.pal();
        let (y0, x, w) = self.care_head(c, s, &t("Restore a copy"));
        let (rows, confirm, msg, resume): (Vec<(String, String, bool)>, Option<usize>, Option<String>, bool) = match &self.care {
            Some(v) => (
                v.exports
                    .iter()
                    .map(|g| {
                        let name = g.dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        let what = match (&g.verified, &g.manifest) {
                            (Ok(()), Some(m)) => {
                                let size: u64 = m.files.iter().map(|f| f.size).sum();
                                let mut d = format!("{} · {}", Self::care_size(size), if m.rtc_missing { t("no clock file") } else { t("with clock file") });
                                if m.reason == "before restore" {
                                    d = format!("{d} · {}", t("Before restore"));
                                }
                                d
                            }
                            (Err(e), _) => t(e),
                            (Ok(()), None) => String::new(),
                        };
                        (name, what, g.verified.is_ok())
                    })
                    .collect(),
                v.confirm,
                v.msg.clone(),
                v.overview.as_ref().is_ok_and(|o| o.retroarch_resume),
            ),
            None => (Vec::new(), None, None, false),
        };
        let px = self.tpx(Face::Body, 21);
        let small = self.tpx(Face::Body, 17);
        let (up, down) = (self.ink_up(Face::Body, px), self.ink_down(Face::Body, px));
        let (up2, down2) = (self.ink_up(Face::Body, small), self.ink_down(Face::Body, small));
        let pad = self.s(7);
        let rh = pad + up + down + self.s(5) + up2 + down2 + pad;
        let pitch = rh + self.s(6);
        let note_px = self.tpx(Face::Body, 19);
        let note_step = self.tline(Face::Body, 19, self.s(26));
        let note_up = self.ink_up(Face::Body, note_px);
        let notes = if confirm == Some(r) { 1 + i32::from(resume) } else { i32::from(msg.is_some()) };
        let floor = self.s(478) - notes * note_step - if notes > 0 { self.s(8) } else { 0 };
        let fit = ((floor - y0) / pitch).max(1) as usize;
        let first = r.saturating_sub(fit - 1);
        for (i, (name, what, ok)) in rows.iter().enumerate().skip(first).take(fit) {
            let ry = y0 + (i - first) as i32 * pitch;
            if i == r {
                crate::parity::chrome_select(c, x - self.s(8), ry, w + self.s(16), rh, self.s(6), self.retro_u(), p.chip, p.ink, self.is_retro(), false);
            }
            let ink = if i == r { p.ink } else if *ok { p.text } else { p.dust };
            let x6 = x + self.s(6);
            let n = self.text.fit(Face::Body, px, name, w - self.s(12));
            let b1 = ry + pad + up;
            self.text.draw(c, Face::Body, px, x6, b1, ink, &n);
            let d = self.text.fit(Face::Body, small, what, w - self.s(12));
            let b2 = b1 + down + self.s(5) + up2;
            self.text.draw(c, Face::Body, small, x6, b2, if i == r { p.ink } else { p.quiet }, &d);
        }
        let mut ny = floor + self.s(8) + note_up;
        if confirm == Some(r) {
            let line = t("A again replaces the save. The current one is kept as a copy first");
            let fitted = self.text.fit(Face::Body, note_px, &line, w);
            self.text.draw(c, Face::Body, note_px, x, ny, p.amber, &fitted);
            ny += note_step;
            if resume {
                let fitted = self.text.fit(Face::Body, note_px, &t("RetroArch's own resume point may load over it in RetroArch"), w);
                self.text.draw(c, Face::Body, note_px, x, ny, p.dust, &fitted);
            }
        } else if let Some(m) = msg {
            let fitted = self.text.fit(Face::Body, note_px, &m, w);
            self.text.draw(c, Face::Body, note_px, x, ny, p.amber, &fitted);
        }
        let a = if confirm == Some(r) { t("Restore now") } else { t("Restore") };
        self.hints(c, &[("A", a), ("B", if confirm.is_some() { t("Cancel") } else { t("Back") })]);
    }

    fn paint_check(&mut self, c: &mut Canvas, s: Shelf) {
        let p = self.pal();
        let (y0, x, w) = self.care_head(c, s, &t("Game check"));
        let report = self.care.as_ref().and_then(|v| v.check.clone()).unwrap_or_default();
        let mut lines: Vec<(String, u32)> = Vec::new();
        if let Some(why) = &report.last_start {
            lines.push((format!("{} {}", t("Last start:"), t(why)), p.amber));
        }
        for f in &report.findings {
            let mark = match f.level {
                crate::gamecheck::Level::Problem => "!",
                crate::gamecheck::Level::Note => "i",
                crate::gamecheck::Level::Fine => "+",
            };
            let col = match f.level {
                crate::gamecheck::Level::Problem => p.amber,
                crate::gamecheck::Level::Note => p.text,
                crate::gamecheck::Level::Fine => p.quiet,
            };
            let text = match &f.detail {
                Some(d) => format!("{mark} {}: {d}", t(&f.text)),
                None => format!("{mark} {}", t(&f.text)),
            };
            lines.push((text, col));
        }
        if lines.is_empty() {
            lines.push((t("Nothing to check"), p.quiet));
        }
        self.care_lines(c, &lines, x, y0, w, self.s(478), 2);
        self.hints(c, &[("A", t("Check again")), ("B", t("Back"))]);
    }

    /// The chosen card's "Where was I?" line, read from the card once per game (`where_line`).
    fn where_line_of(&mut self, rom: &Path) -> Option<String> {
        if self.where_line.as_ref().is_none_or(|(p, _)| p != rom) {
            self.where_line = Some((rom.to_path_buf(), crate::whereami::read(&self.data_dir, rom)));
        }
        self.where_line.as_ref().and_then(|(_, l)| l.clone())
    }

    /// Home's Continue after a break: the game's "Where was I?" line ("Next: Water Temple") when it was last played 14
    /// days ago or longer (`whereami::remind`), in the place of what the case knows. Read from the card once per game
    /// (`where_line_of`); while the insert or the eject runs, or a case flies, only what was read already.
    fn continue_reminder(&mut self, it: &Item) -> Option<String> {
        // Continue's older games (Up and Down on Home) always show their line: picking one up again is what it is for.
        let at = self.recents.list.iter().position(|r| r.path == it.path)?;
        let last = self.recents.list[at].last_played;
        if at == 0 && !crate::whereami::remind(last, pocket_ui::play_time::now_secs()) {
            return None;
        }
        let line = if self.fly_front || matches!(self.screen, Screen::Eject(_) | Screen::Insert(_)) {
            self.where_line.as_ref().filter(|(p, _)| *p == it.path).and_then(|(_, l)| l.clone())
        } else {
            self.where_line_of(&it.path)
        };
        line.map(|l| crate::whereami::shown(&l))
    }

    /// Up on a game's card: its "Where was I?" line on the keyboard, the line it has typed in.
    fn open_note(&mut self, s: Shelf) -> bool {
        let Some(it) = self.selected(s) else { return false };
        let now = self.where_line_of(&it.path);
        self.note_kb = Some(crate::whereami::keyboard(now.as_deref()));
        self.screen = Screen::Note(s);
        true
    }

    /// A button on the line's keyboard: START keeps the line (whole, `whereami::write`) and goes back to the card; B on
    /// an empty line or MENU go back without keeping it. Every other button stays on the page.
    fn note_key(&mut self, s: Shelf, key: Key) -> bool {
        use pocket_ui::keyboard::Outcome;
        let Some(kb) = self.note_kb.as_mut() else {
            self.screen = Screen::Card(s);
            return true;
        };
        match crate::whereami::press(kb, key) {
            None => false,
            Some(Outcome::Editing) => true,
            Some(Outcome::Cancelled) => {
                self.note_kb = None;
                self.screen = Screen::Card(s);
                true
            }
            Some(Outcome::Done(text)) => {
                if let Some(it) = self.selected(s) {
                    match crate::whereami::write(&self.data_dir, &it.path, &text) {
                        Ok(()) => self.where_line = Some((it.path.clone(), Some(crate::whereami::clean(&text)).filter(|l| !l.is_empty()))),
                        Err(e) => crate::log(&format!("where was I not kept: {e}")),
                    }
                }
                self.note_kb = None;
                self.screen = Screen::Card(s);
                true
            }
        }
    }

    fn open_reader(&mut self, s: Shelf) -> bool {
        let Some(it) = self.selected(s) else { return false };
        let docs = self.docs_of(&it);
        if docs.is_empty() {
            return false;
        }
        self.reader = Some(Reader {
            rom: it.path,
            positions: Vec::new(),
            note: None,
            docs,
            at: 0,
            lines: Vec::new(),
            cut: false,
            made_for: (0, 0),
            top: 0,
        });
        self.screen = Screen::Read(s);
        true
    }

    /// The reading page's lines and how many fit: the open file read and wrapped once for the page's letters.
    fn reader_lines(&mut self) -> (usize, usize) {
        let (px, step) = (self.tpx(Face::Body, 21), self.tline(Face::Body, 21, self.s(28)));
        let max = self.w - 2 * self.s(LEFT) - self.s(8);
        let fit = ((self.s(476) - self.s(132)) / step).max(1) as usize;
        let Some(r) = self.reader.as_mut() else { return (0, fit) };
        if r.made_for != (px, max) {
            let read = crate::guides::read(&r.docs[r.at]);
            let readable = read.is_ok();
            let (raw, cut) = read.unwrap_or_else(|e| (vec![format!("{}: {e}", t("Not readable"))], false));
            let mut lines = Vec::new();
            r.positions.clear();
            r.note = None;
            for (row, l) in raw.into_iter().enumerate() {
                let mut offset = 0;
                let wrapped = if l.trim().is_empty() {
                    vec![String::new()]
                } else {
                    self.text.wrap(Face::Body, px, &l, max)
                };
                for part in wrapped {
                    if readable {
                        offset += l[offset..].find(&part).unwrap_or(0);
                        r.positions.push((row as u32, offset as u32));
                        offset = (offset + part.len()).min(l.len());
                        while !l.is_char_boundary(offset) {
                            offset -= 1;
                        }
                    }
                    lines.push(part);
                }
            }
            let r = self.reader.as_mut().unwrap();
            (r.lines, r.cut, r.made_for) = (lines, cut, (px, max));
        }
        (self.reader.as_ref().map_or(0, |r| r.lines.len()), fit)
    }

    fn read_key(&mut self, s: Shelf, key: Key) -> bool {
        let (n, fit) = self.reader_lines();
        let Some(r) = self.reader.as_mut() else {
            self.screen = Screen::Card(s);
            return true;
        };
        let last = n.saturating_sub(fit);
        let was = (r.at, r.top);
        r.note = None;
        if key == Key::Y {
            let top = r.top.min(last);
            let ok = r
                .positions
                .get(top)
                .is_some_and(|&pos| crate::guides::pin(&self.data_dir, &r.rom, &r.docs[r.at], pos, &r.lines[top..(top + fit).min(n)]).is_ok());
            r.note = Some(if ok { "Pinned" } else { "Not pinned" });
            return true;
        }
        match key {
            Key::Up => r.top = r.top.saturating_sub(1),
            Key::Down => r.top = (r.top + 1).min(last),
            Key::Left | Key::L => r.top = r.top.saturating_sub(fit.saturating_sub(1).max(1)),
            Key::Right | Key::R => r.top = (r.top + fit.saturating_sub(1).max(1)).min(last),
            Key::X if r.docs.len() > 1 => {
                r.at = (r.at + 1) % r.docs.len();
                (r.top, r.made_for) = (0, (0, 0));
            }
            Key::B | Key::Menu | Key::A => {
                self.reader = None;
                self.screen = Screen::Card(s);
                return true;
            }
            _ => return false,
        }
        (r.at, r.top) != was
    }

    /// Search's buttons: on the picker the arrows move, A types, B takes the last letter back (or goes Home), X goes
    /// to the list, L and R pick the system; on the list up and down, A plays, X opens the card, B back to the picker.
    fn search_key(&mut self, key: Key) -> bool {
        let n = self.items(Shelf::Found).len();
        let at = slot(Shelf::Found);
        if self.search.in_list {
            let i = self.sel[at];
            match key {
                Key::Up => self.sel[at] = i.saturating_sub(1),
                Key::Down => self.sel[at] = (i + 1).min(n.saturating_sub(1)),
                Key::A if n > 0 => self.screen = Screen::Insert(Shelf::Found),
                Key::X if n > 0 => self.screen = Screen::Card(Shelf::Found),
                Key::B | Key::Left => self.search.in_list = false,
                Key::Menu => self.screen = Screen::Home,
                _ => return false,
            }
            return true;
        }
        let (k, cols, all) = (self.search.key, PICKER_COLS, PICKER.len());
        let changed_query = match key {
            Key::Left => {
                self.search.key = if k % cols == 0 { (k + cols - 1).min(all - 1) } else { k - 1 };
                false
            }
            Key::Right => {
                self.search.key = if k % cols == cols - 1 || k + 1 == all { k - k % cols } else { k + 1 };
                false
            }
            Key::Up => {
                self.search.key = if k >= cols { k - cols } else { (k + all.div_ceil(cols) * cols - cols).min(all - 1) };
                false
            }
            Key::Down => {
                self.search.key = if k + cols < all { k + cols } else { k % cols };
                false
            }
            Key::A => {
                match PICKER[k] {
                    "DEL" => {
                        self.search.query.pop();
                    }
                    "SPACE" if !self.search.query.is_empty() && !self.search.query.ends_with(' ') => self.search.query.push(' '),
                    "SPACE" => return false,
                    c if self.search.query.chars().count() < 24 => self.search.query.push_str(&c.to_lowercase()),
                    _ => return false,
                }
                true
            }
            Key::B if self.search.query.is_empty() => {
                self.screen = Screen::Home;
                return true;
            }
            Key::B => {
                self.search.query.pop();
                true
            }
            Key::X | Key::Start if n > 0 => {
                self.search.in_list = true;
                false
            }
            Key::L | Key::R => {
                let m = self.systems.len();
                let now = self.search.system.map_or(0, |i| i + 1) as i32;
                let to = (now + if key == Key::R { 1 } else { -1 }).rem_euclid(m as i32 + 1);
                self.search.system = if to == 0 { None } else { Some(to as usize - 1) };
                true
            }
            Key::Menu => {
                self.screen = Screen::Home;
                return true;
            }
            _ => return false,
        };
        if changed_query {
            self.shelves.remove(&slot(Shelf::Found));
            self.shelf_tallest.remove(&slot(Shelf::Found));
            self.sel[at] = 0;
            self.rev = self.rev.wrapping_add(1);
        }
        true
    }

    /// Takes over what the background threads read, without disk I/O: covers and spines (`drain_cases`), and on Home the
    /// logos once all of them are there, so that its books change once. True when the screen has something new to show.
    pub fn drain_preload(&mut self) -> bool {
        let cases = self.drain_cases();
        let logos = self.screen == Screen::Home && !self.logos.reading() && self.logos.take();
        if logos {
            // Every book again: any of them may have got its logo.
            self.pending = true;
            self.rev = self.rev.wrapping_add(1);
        }
        cases || logos
    }

    /// Drains any background-preloaded neighbor covers and spines into `Art`'s bounded LRU caches without disk I/O.
    fn drain_cases(&mut self) -> bool {
        let ready = self.preload.drain();
        if ready.is_empty() {
            return false;
        }
        for r in ready {
            if r.has_front {
                let _ = self.art.put_preloaded_front(&mut self.text, &r.item, r.front_k, r.fitted, r.colours);
            }
            if r.has_spine {
                self.art.put_preloaded_spine(&mut self.text, &r.item, r.spine_k, r.spine_photo, r.colours, r.colours_checked);
            }
        }
        if self.pending {
            self.preload_arrived = true;
        }
        true
    }

    /// Schedules the selected item, visible spines, and `±3` neighbor covers/spines for non-blocking background
    /// decoding on the worker thread so interactive scrolling never decodes PNGs on the main thread.
    pub fn schedule_preload(&mut self) {
        self.schedule_logos();
        if self.animating() {
            self.preload.clear_queue();
            return;
        }
        if matches!(self.screen, Screen::Home) {
            let entries = self.home_entries();
            if entries.is_empty() {
                self.preload.clear_queue();
                return;
            }
            let mut jobs = Vec::with_capacity(2);
            let mut queued_paths: Vec<PathBuf> = Vec::with_capacity(2);
            let sel = self.home_sel.min(entries.len() - 1);
            let chosen = entries[sel];
            let want_front = match chosen {
                Shelf::JustPlay | Shelf::Found => None,
                Shelf::System(i) => {
                    let sys_id = self.systems[i].name.clone();
                    if self.home_console_pic(&sys_id).is_some() { None } else { self.selected(chosen) }
                }
                Shelf::Continue => self.selected(chosen).filter(|it| self.continue_pic(&it.path.clone()).is_none()),
                _ => self.selected(chosen),
            };
            if let Some(it) = want_front {
                let m = pocket_ui::media::Medium::of(&it.system);
                let fk = self.k_front(&it, self.sf(HEADER_FRONT_H));
                let sk = self.spine_k(m).0;
                let need_front = !self.art.has_front(&it, fk) && !self.preload.has_ready_front(&it.path, fk);
                let need_colours = it.cover.is_some() && !self.art.has_colours(&it.path);
                let need_spine = chosen == Shelf::Continue && !self.art.has_spine(&it, sk) && (it.spine.is_some() || need_colours) && !self.preload.has_ready_spine(&it.path, sk);
                if need_front || need_spine {
                    let (_, _, lw, lh) = pocket_ui::media::label_rect(m, fk);
                    queued_paths.push(it.path.clone());
                    jobs.push(crate::preload::Job {
                        item: it,
                        front_k: fk,
                        spine_k: sk,
                        label_w: lw,
                        label_h: lh,
                        need_front,
                        need_spine,
                        need_colours,
                    });
                }
            }
            if entries.contains(&Shelf::Continue) {
                if let Some(it) = self.selected(Shelf::Continue) {
                    if !queued_paths.contains(&it.path) {
                        let m = pocket_ui::media::Medium::of(&it.system);
                        let fk = self.k_front(&it, self.sf(HEADER_FRONT_H));
                        let sk = self.spine_k(m).0;
                        let need_colours = it.cover.is_some() && !self.art.has_colours(&it.path) && it.spine.is_none();
                        let need_spine = !self.art.has_spine(&it, sk) && (it.spine.is_some() || need_colours) && !self.preload.has_ready_spine(&it.path, sk);
                        if need_spine {
                            let (_, _, lw, lh) = pocket_ui::media::label_rect(m, fk);
                            jobs.push(crate::preload::Job {
                                item: it,
                                front_k: fk,
                                spine_k: sk,
                                label_w: lw,
                                label_h: lh,
                                need_front: false,
                                need_spine: true,
                                need_colours,
                            });
                        }
                    }
                }
            }
            self.preload.set_targets(jobs);
            return;
        }
        let Screen::Shelf(s) = self.screen else {
            self.preload.clear_queue();
            return;
        };
        if matches!(s, Shelf::Crate) {
            self.preload.clear_queue();
            return;
        }
        let items = self.items(s);
        if items.is_empty() {
            self.preload.clear_queue();
            return;
        }
        let sel = self.sel[slot(s)].min(items.len() - 1);
        let mut jobs = Vec::with_capacity(20);
        let mut seen = Vec::with_capacity(20);
        let mut push_idx = |app: &mut Self, idx: usize, want_front: bool| {
            if seen.contains(&idx) {
                return;
            }
            seen.push(idx);
            let it = &items[idx];
            let m = pocket_ui::media::Medium::of(&it.system);
            let fk = app.k_front(it, app.sf(HEADER_FRONT_H));
            let sk = app.spine_k(m).0;
            let need_front = want_front && !app.art.has_front(it, fk) && !app.preload.has_ready_front(&it.path, fk);
            let need_colours = it.cover.is_some() && !app.art.has_colours(&it.path) && (need_front || it.spine.is_none());
            let need_spine = !app.art.has_spine(it, sk) && (it.spine.is_some() || need_colours) && !app.preload.has_ready_spine(&it.path, sk);
            if need_front || need_spine {
                let (_, _, lw, lh) = pocket_ui::media::label_rect(m, fk);
                jobs.push(crate::preload::Job {
                    item: it.clone(),
                    front_k: fk,
                    spine_k: sk,
                    label_w: lw,
                    label_h: lh,
                    need_front,
                    need_spine,
                    need_colours,
                });
            }
        };
        // 1. Selected game's front & spine first so the active cover arrives immediately.
        push_idx(self, sel, true);
        // 2. Nearest neighbors (±1..±3) fronts & spines for instant zero-decode stepping.
        for off in [1isize, -1, 2, -2, 3, -3] {
            let idx = sel as isize + off;
            if idx >= 0 && idx < items.len() as isize {
                push_idx(self, idx as usize, true);
            }
        }
        // 3. Remaining visible spines on the current shelf so every on-screen spine finishes off the main thread.
        let l = self.s(LEFT);
        let right = self.w - l;
        let gap = self.s(SPINE_GAP);
        let first = self.shelf_first(s, &items, sel, l, right, gap);
        let mut x = l;
        for (idx, it) in items.iter().enumerate().skip(first) {
            let (_, sw) = self.spine_k(pocket_ui::media::Medium::of(&it.system));
            if x + sw > right {
                break;
            }
            push_idx(self, idx, false);
            x += sw + gap;
        }
        self.preload.set_targets(jobs);
    }

    /// The header's front: made now, drained from the neighbor preloader if already decoded, or a sharp colour/typo
    /// stand-in while `defer` (never decoding PNGs synchronously on the main thread).
    fn header_front(&mut self, it: &Item, k: f32) -> Rc<Pic> {
        if self.defer {
            if let Some(p) = self.art.front_if_made(it, k) {
                return p;
            }
            if self.drain_cases() {
                if let Some(p) = self.art.front_if_made(it, k) {
                    return p;
                }
            }
            self.pending = true;
            return Rc::new(self.art.stand_in_titled(&mut self.text, it, k));
        }
        self.drain_cases();
        self.art.front(&mut self.text, it, k)
    }

    /// The logos of Home's books read on their thread, those nearest to the chosen book first and no more than are
    /// held: of the books on the screen, then of those nearest to its edges, so that a step brings one new logo at most.
    /// Off Home too, so that they are there on the way back; looked through again only when something changed.
    fn schedule_logos(&mut self) {
        if self.animating() {
            self.logos.rest();
            self.logos_for = None;
            return;
        }
        let now = (self.home_sel, self.home_scroll, self.home_end, self.w, self.h, self.rev);
        if self.logos_for.replace(now) == Some(now) {
            return;
        }
        let entries = self.home_entries();
        let off = |at: usize| self.home_scroll.saturating_sub(at) + (at + 1).saturating_sub(self.home_end);
        let mut books: Vec<(usize, usize, usize)> = entries
            .iter()
            .enumerate()
            .filter_map(|(at, e)| if let Shelf::System(i) = e { Some((off(at), at.abs_diff(self.home_sel), *i)) } else { None })
            .collect();
        books.sort_unstable();
        let (w, h) = self.book_room();
        let wanted = books.iter().filter_map(|(_, _, i)| self.logo_of(*i)).take(crate::art::Logos::room_for(w, h)).collect();
        self.logos.ask(wanted);
    }

    /// Every logo dropped (another size, or a scene needs the memory); read again after the next paint.
    fn forget_logos(&mut self) {
        self.logos.clear();
        self.logos_for = None;
    }

    /// Room for the words or the logo on a book of Home.
    fn book_room(&self) -> (i32, i32) {
        (self.s(40) - 2 * self.s(3), self.s(BOOK_H) - self.s(40))
    }

    /// The colour of system `i`'s book.
    fn book_paper(&self, i: usize) -> u32 {
        mix(pocket_ui::bezel::system_colour(&self.systems[i].name), 0x101010, 150)
    }

    /// The logo system `i`'s book shows, if there is one.
    fn logo_of(&self, i: usize) -> Option<crate::art::LogoKey> {
        let (w, h) = self.book_room();
        Some(crate::art::LogoKey { name: crate::library::logo_key(&self.systems[i].name)?, w, h, paper: self.book_paper(i) })
    }

    /// Clears cached canvas state (after SIGCONT, OSD overlay, or asynchronous worker update).
    pub fn invalidate_canvas(&mut self) {
        self.last_snap = None;
        self.settings_snap = None;
        self.rev = self.rev.wrapping_add(1);
    }

    /// A page over everything (the scene cards, a failed start, a blocked start, the start help): painted whole, never
    /// kept as a snapshot for the incremental paint, so closing it paints the page under it whole again.
    fn modal(&self) -> bool {
        self.cards.is_some() || self.failure.is_some() || self.blocked.is_some() || self.start_help.is_some()
    }

    /// After a frame of this screen the canvas holds what was painted, for the next frame to build on
    /// (`paint_dirty`'s `prev_valid`). The insert scene's settled frames build on it; the way back repaints whole.
    pub fn keeps_canvas(&self) -> bool {
        !matches!(self.screen, Screen::Eject(_))
    }

    pub fn paint(&mut self, c: &mut Canvas) {
        self.last_snap = None;
        self.canvas_kept = false;
        self.paint_full(c);
    }

    /// Repaints only what changed since the previous frame when `prev_valid` is true and the transition has a fast
    /// incremental path; otherwise paints the whole canvas. Returns the dirty rectangles `(x, y, w, h)` in canvas
    /// pixels (`None` means the whole canvas was painted).
    pub fn paint_dirty(&mut self, c: &mut Canvas, prev_valid: bool) -> Option<Vec<(i32, i32, i32, i32)>> {
        if !prev_valid || self.modal() {
            self.last_snap = None;
        }
        if let Some(prev) = self.last_snap.clone() {
            if let Some(rects) = self.try_paint_incremental(c, &prev) {
                if pocket_ui::tape_label::is_loaded() {
                    pocket_ui::tape_label::forget_cache();
                }
                return Some(rects);
            }
        }
        self.canvas_kept = prev_valid;
        self.paint_full(c);
        self.canvas_kept = false;
        if !matches!(self.screen, Screen::Insert(_)) && pocket_ui::tape_label::is_loaded() {
            pocket_ui::tape_label::forget_cache();
        }
        self.last_snap = if self.modal() { None } else { self.capture_snap() };
        if matches!(self.screen, Screen::Insert(_)) {
            return self.insert_dirty.take();
        }
        if matches!(self.screen, Screen::Back(_, 0 | 1)) {
            return self.turn_dirty.take();
        }
        None
    }

    fn paint_full(&mut self, c: &mut Canvas) {
        self.pending = false;
        self.preload_arrived = false;
        self.insert_dirty = None;
        let p = self.pal();
        if self.modal() {
            c.clear(p.void);
            let mut look = crate::core::menu::Look::new(self.w as u32, self.h as u32, self.settings.clone());
            if let Some(reason) = &self.blocked {
                look.message(c, &t(reason), &[("B", t("Back"))]);
            } else if let Some(reason) = self.failure.clone() {
                // The failed start's page: why, what the Game check found missing, and the other way to play it.
                let help = self.shown_start_help().unwrap_or_else(|| StartHelp { reason: t(&reason), ..StartHelp::default() });
                let mut keys = vec![("X", t("Scenes")), ("B", t("Back"))];
                if self.failed_start_at().is_some() {
                    keys.insert(0, ("A", t("Launch with system")));
                }
                self.paint_start_help(c, &help, &keys);
            } else if let Some(cards) = &self.cards {
                look.cards(c, cards);
            } else if let Some(help) = self.start_help.clone() {
                self.paint_start_help(c, &help, &[("B", t("Back"))]);
            }
            return;
        }
        // The scene's frames set every pixel themselves (the kept card, or black): no clearing pass before them.
        let covers_all = match self.screen {
            Screen::Insert(_) => self.insert.is_some(),
            Screen::Eject(_) => true,
            // The turn's frames clear the page themselves when they paint it whole (`paint_turn`).
            Screen::Back(_, 0 | 1) => true,
            _ => false,
        };
        if !covers_all {
            c.clear(p.void);
            if self.firefly_wall() {
                crate::parity::firefly_wall(c, (0, 0, self.w, self.h), &self.wall_at(), p.void);
            }
        }
        match self.screen {
            Screen::Home => self.paint_home(c),
            #[cfg(feature = "shelf-space")]
            Screen::Shelf(Shelf::Crate) => self.paint_crate(c),
            Screen::Shelf(s) => self.paint_shelf(c, s),
            Screen::Card(s) => self.paint_card(c, s, None),
            // The turn draws the clock under the case itself (its backdrop holds it).
            Screen::Back(s, f @ (0 | 1)) => return self.paint_turn(c, s, f),
            Screen::Back(s, f) => self.paint_card(c, s, Some(f)),
            Screen::SettingsHub(c_idx) => self.paint_settings_hub(c, c_idx),
            Screen::Settings(cat, r) => self.paint_settings(c, cat, r),
            Screen::UpdateConfirm(sel) => {
                if let Screen::Settings(cat, at) = self.updates_settings_screen() {
                    self.paint_settings(c, cat, at);
                }
                self.paint_update_confirm(c, sel);
            }
            Screen::SystemInfo => self.paint_system_info(c),
            Screen::Romm(r) => self.paint_romm(c, r),
            Screen::Read(s) => self.paint_read(c, s),
            Screen::Note(s) => self.paint_note(c, s),
            Screen::Care(s, r) => self.paint_care(c, s, r),
            Screen::Restore(s, r) => self.paint_restore(c, s, r),
            Screen::Check(s) => self.paint_check(c, s),
            Screen::Search => self.paint_search(c),
            Screen::Console(idx) => self.paint_console(c, idx),
            Screen::Wifi => self.paint_wifi(c),
            Screen::PocketSync => self.paint_pocket_sync(c),
            Screen::Stickers(s, r) => {
                self.paint_card(c, s, None);
                self.paint_stickers(c, s, r);
            }
            Screen::QuickSettings(r) => {
                self.paint_home(c);
                self.paint_quick_settings(c, r);
            }
            Screen::SystemMenu(r) => {
                self.paint_home(c);
                self.paint_system_menu(c, r);
            }
            Screen::Setup(page, r) => {
                self.paint_home(c);
                self.paint_setup(c, page, r);
            }
            // The scene dims the page and ends in black: no clock over it.
            Screen::Insert(s) => return self.paint_insert(c, s),
            Screen::Eject(s) => return self.paint_eject(c, s),
        }
        self.clock(c);
    }

    fn capture_snap(&mut self) -> Option<FrameSnap> {
        if matches!(self.screen, Screen::Insert(_) | Screen::Eject(_)) {
            return None;
        }
        let clock_text = self.clock_text();
        let battery = self.battery.now();
        let mut snap = FrameSnap {
            w: self.w,
            h: self.h,
            rev: self.rev,
            screen: self.screen,
            colours: self.settings.colours,
            style: self.settings.style,
            text_size: self.settings.text_size,
            lang: self.settings.lang,
            sealed: self.settings.sealed,
            lived_in: self.settings.lived_in,
            shelf_filter: self.shelf_filter,
            allium_list: self.allium_list,
            wifi: self.wifi,
            onion: self.onion,
            space_limit: self.space.limit,
            space_free: self.space.free(),
            clock_text,
            battery,
            pending: self.pending,
            home_sel: 0,
            home_scroll: 0,
            home_len: 0,
            home_open_kind: 0,
            home_update: None,
            home_front_w: 0,
            home_front_h: 0,
            shelf_sel: 0,
            shelf_scroll: 0,
            shelf_len: 0,
            shelf_starred: false,
            shelf_completed: false,
            shelf_front_w: 0,
            shelf_front_h: 0,
            search_key: self.search.key,
            search_in_list: self.search.in_list,
            search_query: self.search.query.clone(),
            search_system: self.search.system,
            search_sel: 0,
            search_first: 0,
            settings_row: 0,
            settings_scroll: self.settings_scroll,
            settings_rows_len: 0,
        };
        match self.screen {
            Screen::Home => {
                let entries = self.home_entries();
                snap.home_len = entries.len();
                snap.home_update = self.updates.as_ref().and_then(|u| u.home_line());
                if !entries.is_empty() {
                    let sel = self.home_sel.min(entries.len() - 1);
                    let chosen = entries[sel];
                    snap.home_sel = sel;
                    snap.home_scroll = self.home_scroll;
                    snap.home_open_kind = home_open_kind(chosen);
                    let first = if matches!(chosen, Shelf::JustPlay | Shelf::Found) { None } else { self.selected(chosen) };
                    let (fw, fh) = self.home_front_dims(chosen, first.as_ref());
                    snap.home_front_w = fw;
                    snap.home_front_h = fh;
                }
            }
            Screen::Shelf(s) if s != Shelf::Crate => {
                let items = self.items(s);
                snap.shelf_len = items.len();
                if !items.is_empty() {
                    let at = slot(s);
                    let sel = self.sel[at].min(items.len() - 1);
                    let it = &items[sel];
                    let k = self.k_front(it, self.sf(HEADER_FRONT_H));
                    let (fw, fh) = pocket_ui::media::front_size(pocket_ui::media::Medium::of(&it.system), k);
                    snap.shelf_sel = sel;
                    snap.shelf_scroll = self.scroll[at];
                    snap.shelf_starred = self.favourites.contains(&it.path);
                    snap.shelf_completed = self.completed.has(&it.path);
                    snap.shelf_front_w = fw;
                    snap.shelf_front_h = fh;
                }
            }
            Screen::Search => {
                let found = self.items(Shelf::Found);
                let at = slot(Shelf::Found);
                let sel = self.sel[at].min(found.len().saturating_sub(1));
                let pitch = self.tline(Face::Title, 25, self.s(46));
                let fit = ((self.s(476) - self.s(118)) / pitch).max(1) as usize;
                let first = sel.saturating_sub(fit - 1).min(found.len().saturating_sub(fit));
                snap.search_sel = sel;
                snap.search_first = first;
            }
            Screen::SettingsHub(c_idx) => {
                let cats = crate::settings::categories(self.has());
                snap.settings_rows_len = cats.len();
                snap.settings_row = c_idx.min(cats.len().saturating_sub(1));
                snap.settings_scroll = self.settings_scroll;
            }
            Screen::Settings(cat, r) => {
                let rows = crate::settings::category_rows(cat, self.has());
                snap.settings_rows_len = rows.len();
                snap.settings_row = r.min(rows.len().saturating_sub(1));
                snap.settings_scroll = self.settings_scroll;
            }
            _ => {}
        }
        Some(snap)
    }

    fn base_matches(&self, prev: &FrameSnap) -> bool {
        prev.w == self.w
            && prev.h == self.h
            && prev.rev == self.rev
            && prev.colours == self.settings.colours
            && prev.style == self.settings.style
            && prev.text_size == self.settings.text_size
            && prev.lang == self.settings.lang
            && prev.sealed == self.settings.sealed
            && prev.lived_in == self.settings.lived_in
            && prev.shelf_filter == self.shelf_filter
            && prev.allium_list == self.allium_list
            && prev.wifi == self.wifi
            && prev.onion == self.onion
            && prev.space_limit == self.space.limit
            && prev.space_free == self.space.free()
    }

    fn try_paint_incremental(&mut self, c: &mut Canvas, prev: &FrameSnap) -> Option<Vec<(i32, i32, i32, i32)>> {
        if !self.base_matches(prev) {
            return None;
        }
        let clock_now = self.clock_text();
        let bat_now = self.battery.now();
        let clock_changed = clock_now != prev.clock_text || bat_now != prev.battery;

        // Clock / battery-only tick on screens whose top-right corner is free of other content.
        if clock_changed && prev.screen == self.screen && !matches!(self.screen, Screen::Search | Screen::Read(_) | Screen::Insert(_) | Screen::Eject(_)) {
            let same_body = match self.screen {
                Screen::Home => {
                    let entries = self.home_entries();
                    entries.len() == prev.home_len
                        && !entries.is_empty()
                        && self.home_sel.min(entries.len() - 1) == prev.home_sel
                        && self.home_scroll == prev.home_scroll
                        && self.updates.as_ref().and_then(|u| u.home_line()) == prev.home_update
                        && (!prev.pending || (self.defer && !self.preload_arrived))
                }
                Screen::Shelf(s) if s != Shelf::Crate => {
                    let items = self.items(s);
                    let at = slot(s);
                    !items.is_empty()
                        && items.len() == prev.shelf_len
                        && self.sel[at].min(items.len() - 1) == prev.shelf_sel
                        && self.scroll[at] == prev.shelf_scroll
                        && (!prev.pending || (self.defer && !self.preload_arrived))
                }
                Screen::SettingsHub(c_idx) => {
                    let cats = crate::settings::categories(self.has());
                    clock_now == prev.clock_text && cats.len() == prev.settings_rows_len && c_idx.min(cats.len() - 1) == prev.settings_row && self.settings_scroll == prev.settings_scroll
                }
                // A page with the battery's own row (Device) is painted whole when the charge changed: the row says it too.
                Screen::Settings(cat, r) => {
                    let rows = crate::settings::category_rows(cat, self.has());
                    clock_now == prev.clock_text
                        && (bat_now == prev.battery || !rows.contains(&Row::Battery))
                        && rows.len() == prev.settings_rows_len
                        && r.min(rows.len() - 1) == prev.settings_row
                        && self.settings_scroll == prev.settings_scroll
                }
                Screen::Card(_) | Screen::Back(_, 2) | Screen::Stickers(_, _) | Screen::QuickSettings(_) | Screen::Romm(_) => true,
                _ => false,
            };
            if same_body && self.knows.as_ref().is_none_or(|k| !k.busy() && !k.has_fresh()) {
                let r_old = self.clock_bounds(&prev.clock_text, prev.battery);
                let r_new = self.clock_bounds(&clock_now, bat_now);
                let x0 = r_old.0.min(r_new.0);
                let y0 = r_old.1.min(r_new.1);
                let x1 = (r_old.0 + r_old.2).max(r_new.0 + r_new.2);
                let y1 = (r_old.1 + r_old.3).max(r_new.1 + r_new.3);
                let rect = (x0, y0, x1 - x0, y1 - y0);
                self.wall(c, rect.0, rect.1, rect.2, rect.3);
                self.clock_with(c, &clock_now);
                let mut next = prev.clone();
                next.clock_text = clock_now;
                next.battery = bat_now;
                self.last_snap = Some(next);
                return Some(vec![rect]);
            }
            return None;
        }
        if clock_changed {
            return None;
        }

        match (prev.screen, self.screen) {
            (Screen::Shelf(s0), Screen::Shelf(s1)) if s0 == s1 && s0 != Shelf::Crate => self.paint_shelf_dirty(c, s0, prev),
            (Screen::Home, Screen::Home) => self.paint_home_dirty(c, prev),
            (Screen::Search, Screen::Search) => self.paint_search_dirty(c, prev),
            (Screen::SettingsHub(c0), Screen::SettingsHub(c1)) => self.paint_settings_hub_dirty(c, c0, c1, prev),
            (Screen::Settings(cat0, r0), Screen::Settings(cat1, r1)) if cat0 == cat1 => self.paint_settings_dirty(c, cat1, r0, r1, prev),
            _ => None,
        }
    }

    fn clock_text(&self) -> String {
        #[cfg(test)]
        if let Some(time) = self.header_time {
            return time.to_owned();
        }
        crate::settings::clock_text(self.settings.clock)
    }

    fn clock_bounds(&mut self, t: &str, bat: Option<crate::battery::Charge>) -> (i32, i32, i32, i32) {
        let (px, x, y) = (self.px(21), self.w - self.s(28), self.s(34));
        let tw_clock = self.text.width(Face::Body, px, t);
        let mut left = x - tw_clock - 4;
        if let Some(b) = bat {
            let pct = format!("{}%", b.percent);
            let right = x - tw_clock - self.s(16);
            let tw = self.text.width(Face::Body, px, &pct);
            let (bw, nub) = (self.s(26), self.s(3).max(2));
            let bx = right - tw - self.s(8) - bw - nub;
            left = left.min(bx - 4);
        }
        let y0 = (y - self.ink_up(Face::Body, px) - 2).min(y - self.s(15) - 2).max(0);
        let y1 = (y + self.ink_down(Face::Body, px) + 2).min(self.s(46));
        let x0 = left.max(0);
        let x1 = (x + 4).min(self.w);
        (x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
    }

    fn clock(&mut self, c: &mut Canvas) {
        let t = self.clock_text();
        self.clock_with(c, &t);
    }

    /// How wide a line at the top left (a page's crumb, a game's name, Home's update line) may be: it ends a little
    /// before the time and the battery at the top right, whatever Settings > Look & sound > Clock writes ("2:55 PM" is
    /// wider than "14:55") and whichever letters and size.
    fn top_left_room(&mut self) -> i32 {
        // Against the wider of the time now and a two-digit hour, so a crumb laid out at 9:59 still clears 10:00.
        let (now, wide) = (self.clock_text(), crate::settings::clock_words(self.settings.clock, 22, 58));
        let bat = self.battery.now();
        let (x0, ..) = self.clock_bounds(&now, bat);
        let (x1, ..) = self.clock_bounds(&wide, bat);
        let x0 = x0.min(x1);
        (x0 - (self.s(LEFT) + self.s(4)) - self.s(12)).max(self.s(60))
    }

    /// A page's crumb at the top left, cut with "…" where it would reach the clock (`top_left_room`).
    fn crumb(&mut self, c: &mut Canvas, line: &str) {
        let (p, body, room) = (self.pal(), self.px(21), self.top_left_room());
        let fitted = self.text.fit(Face::Body, body, line, room);
        self.text.draw(c, Face::Body, body, self.s(LEFT) + self.s(4), self.s(34), p.quiet, &fitted);
    }

    fn clock_with(&mut self, c: &mut Canvas, t: &str) {
        let p = self.pal();
        let (px, x, y) = (self.px(21), self.w - self.s(28), self.s(34));
        self.text.draw_right(c, Face::Body, px, x, y, p.quiet, t);
        // The battery left of the time: its charge in a small battery and in figures (nothing when none is known).
        if let Some(b) = self.battery.now() {
            let pct = format!("{}%", b.percent);
            let right = x - self.text.width(Face::Body, px, t) - self.s(16);
            let tw = self.text.width(Face::Body, px, &pct);
            let low = b.percent <= 15 && !b.charging;
            self.text.draw_right(c, Face::Body, px, right, y, if low { p.amber } else { p.quiet }, &pct);
            let (bw, bh, nub) = (self.s(26), self.s(13), self.s(3).max(2));
            let (bx, by, line) = (right - tw - self.s(8) - bw - nub, y - self.s(15), self.s(2).max(1));
            c.frame(bx, by, bw, bh, line, p.quiet);
            c.rect(bx + bw, by + bh / 4, nub, bh - 2 * (bh / 4), p.quiet);
            let inner = bw - 4 * line;
            let fill = (inner * i32::from(b.percent) / 100).max(if b.percent > 0 { line } else { 0 });
            c.rect(bx + 2 * line, by + 2 * line, fill, bh - 4 * line, if b.charging { p.select } else if low { p.amber } else { p.quiet });
        }
    }

    /// The shelf board's top edge: the spines stand on it.
    fn board_y(&self) -> i32 {
        self.s(BOARD_Y)
    }

    /// Firefly's evening shows on the wall behind Home and the shelves (Quick settings opens over Home).
    fn firefly_wall(&self) -> bool {
        self.settings.colours == crate::settings::Colours::Firefly
            && match self.screen {
                Screen::Home | Screen::QuickSettings(_) => true,
                Screen::Shelf(s) => s != Shelf::Crate,
                _ => false,
            }
    }

    fn wall_at(&self) -> crate::parity::Wall {
        crate::parity::Wall { w: self.w, h: self.h, board: self.board_y(), k: self.k, u: self.retro_u() }
    }

    /// The wall in the part (x, y, w, h) of the screen, as the first paint left it: the page's colour, or Firefly's
    /// evening (`firefly_wall`).
    fn wall(&self, c: &mut Canvas, x: i32, y: i32, w: i32, h: i32) {
        if self.firefly_wall() {
            crate::parity::firefly_wall(c, (x, y, w, h), &self.wall_at(), self.pal().void);
        } else {
            c.rect(x, y, w, h, self.pal().void);
        }
    }

    fn is_retro(&self) -> bool {
        self.settings.style == crate::settings::Style::Retro
    }

    fn retro_u(&self) -> i32 {
        self.s(2).max(2)
    }

    fn board(&self, c: &mut Canvas) {
        let (l, y, w, h) = (self.s(LEFT), self.board_y(), self.w - 2 * self.s(LEFT) + self.s(24), self.s(12).max(8));
        crate::parity::paint_wood_board(c, l - self.s(12), y, w, h, self.settings.colours);
        art_fx::soft_shadow(c, l - self.s(12), y + h, w, self.s(6), self.s(6), 0.5, (0, self.h));
    }

    /// Computes which bottom-bar hints fit cleanly inside the bar, tightening spacing before dropping lower-priority
    /// entries. Preserves the last entry only when it is `B` (Back/Cancel/Done); otherwise drops from the end so
    /// primary entries (like `Y Search`, `X Scenes`, `START Settings`) never disappear before secondary host exits.
    fn fit_hints(&mut self, keys: &[(&str, String)]) -> (Vec<(String, String)>, i32, i32, i32) {
        let (l, px) = (self.s(LEFT), self.px(21));
        let room = self.w - 2 * l - self.s(8);
        let mut keys: Vec<(String, String)> = keys.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect();
        let presets = [
            (self.s(18), self.s(10), self.s(26)),
            (self.s(14), self.s(8), self.s(18)),
            (self.s(10), self.s(6), self.s(12)),
            (self.s(8), self.s(5), self.s(9)),
        ];
        let total_w = |app: &mut Self, keys: &[(String, String)], pad: i32, gap: i32, after: i32| -> i32 {
            let sum: i32 = keys.iter().map(|(k, w)| app.key_width(px, k) + pad + gap + app.text.width(Face::Body, px, w) + after).sum();
            sum - if keys.is_empty() { 0 } else { after }
        };
        for (pad, gap, after) in presets {
            if total_w(self, &keys, pad, gap, after) <= room {
                return (keys, pad, gap, after);
            }
        }
        let (pad, gap, after) = presets[presets.len() - 1];
        let keep_last = keys.last().is_some_and(|(k, _)| k == "B");
        while keys.len() > 1 && total_w(self, &keys, pad, gap, after) > room {
            // MENU already names its action. On a crowded Home bar keep its keycap
            // and the other shortcuts before dropping any of them.
            if let Some(at) = keys.iter().position(|(key, _)| key == "MENU") {
                let label = std::mem::take(&mut keys[at].1);
                let compact = (self.s(6), self.s(4), self.s(7));
                if total_w(self, &keys, compact.0, compact.1, compact.2) <= room {
                    return (keys, compact.0, compact.1, compact.2);
                }
                keys[at].1 = label;
            }
            if keep_last {
                keys.remove(keys.len() - 2);
            } else {
                keys.pop();
            }
        }
        (keys, pad, gap, after)
    }

    /// The bar of buttons at the bottom.
    fn hints(&mut self, c: &mut Canvas, keys: &[(&str, String)]) {
        let p = self.pal();
        let retro = self.is_retro();
        let u = self.retro_u();
        let (l, y, h, px) = (self.s(LEFT), self.s(488), self.s(46), self.px(21));
        let (keys, pad, gap, after) = self.fit_hints(keys);
        crate::parity::chrome_panel(c, l - self.s(12), y, self.w - 2 * l + self.s(24), h, self.s(6), u, &p, retro);
        let mut x = l + self.s(4);
        let (chip_y, chip_h, base) = (y + self.s(9), self.s(28), y + self.s(30));
        for (k, what) in &keys {
            let kw = self.key_width(px, k) + pad;
            crate::parity::chrome_keycap(c, x, chip_y, kw, chip_h, self.s(3), u, p.chip, retro);
            self.draw_key(c, px, x + pad / 2, base, p.ink, k);
            x += kw + gap;
            x += self.text.draw(c, Face::Body, px, x, base, p.soft, what) + after;
        }
    }

    /// An arrow of a key's name the body face has no picture for (Barlow has none of them): its direction.
    fn missing_arrow(&self, ch: char) -> Option<(i32, i32)> {
        let dir = match ch {
            '←' => (-1, 0),
            '→' => (1, 0),
            '↑' => (0, -1),
            '↓' => (0, 1),
            _ => return None,
        };
        (!self.text.has_glyph(Face::Body, ch)).then_some(dir)
    }

    /// The side of a drawn arrow at `px`: as tall as the face's capitals.
    fn arrow_size(&mut self, px: u32) -> i32 {
        self.text.ink_top(Face::Body, px, "B").max(5)
    }

    /// The room a drawn arrow takes along the line, its gap after included: a left or right arrow is half as deep as it
    /// is tall, an up or down arrow as wide as it is tall.
    fn arrow_room(&mut self, px: u32, (dx, _): (i32, i32)) -> i32 {
        let h = self.arrow_size(px);
        (if dx != 0 { (h + 1) / 2 + 1 } else { h }) + self.s(2)
    }

    /// How wide a key's name is drawn (`draw_key`).
    fn key_width(&mut self, px: u32, k: &str) -> i32 {
        let mut w = 0;
        let mut run = String::new();
        for ch in k.chars() {
            if let Some(dir) = self.missing_arrow(ch) {
                w += self.text.width(Face::Body, px, &run) + self.arrow_room(px, dir);
                run.clear();
            } else {
                run.push(ch);
            }
        }
        w + self.text.width(Face::Body, px, &run)
    }

    /// A key's name in its chip: letters in the body face; an arrow the face lacks as a filled triangle as tall as its
    /// capitals, so "←/→" never shows as a bare "/" in Barlow. Returns the width drawn.
    fn draw_key(&mut self, c: &mut Canvas, px: u32, x: i32, base: i32, colour: u32, k: &str) -> i32 {
        let x0 = x;
        let mut x = x;
        let mut run = String::new();
        for ch in k.chars() {
            let Some((dx, dy)) = self.missing_arrow(ch) else {
                run.push(ch);
                continue;
            };
            x += self.text.draw(c, Face::Body, px, x, base, colour, &run);
            run.clear();
            let h = self.arrow_size(px);
            let top = base - h;
            // Row (or column) i of the triangle: its length falls from the middle to the ends; the tip points (dx, dy).
            let depth = (h + 1) / 2 + 1;
            for i in 0..h {
                let off = (2 * i - (h - 1)).abs();
                let len = ((h - off) * depth / h).max(1);
                if dx != 0 {
                    let rx = if dx > 0 { x } else { x + depth - len };
                    c.rect(rx, top + i, len, 1, colour);
                } else {
                    let ry = if dy > 0 { top + (h - depth) / 2 } else { top + (h - depth) / 2 + depth - len };
                    c.rect(x + i, ry, 1, len, colour);
                }
            }
            x += self.arrow_room(px, (dx, dy));
        }
        x += self.text.draw(c, Face::Body, px, x, base, colour, &run);
        x - x0
    }

    /// The header: a case's front (or nothing) on the left, the title and up to two lines about it; text ends at `right`
    /// and above `floor` (`header_lines`).
    #[allow(clippy::too_many_arguments)]
    fn header(&mut self, c: &mut Canvas, front: Option<&Pic>, kicker: &str, title: &str, meta: &str, knows: Option<&str>, right: i32, floor: i32) {
        let p = self.pal();
        let l = self.s(LEFT);
        let x_text = match front {
            Some(f) => {
                if !self.fly_front {
                    let top = self.s(56);
                    art_fx::soft_shadow(c, l + self.s(6), top + self.s(6), f.w, f.h, self.s(10), 0.55, (0, self.h));
                    art_fx::blit(c, f, l, top, 256, (0, self.h));
                }
                self.game_text_x(f.w)
            }
            None => l + self.s(4),
        };
        let laid = self.header_lines(kicker, title, meta, knows, right - x_text, floor);
        for (face, px, y, colour, line) in &laid.lines {
            let ink = match colour {
                Ink::Quiet => p.quiet,
                Ink::Text => p.text,
                Ink::Dust => p.dust,
                Ink::Amber => p.amber,
            };
            if *colour == Ink::Quiet && line.contains('↑') {
                self.draw_key(c, *px, x_text, *y, ink, line);
            } else {
                self.text.draw(c, *face, *px, x_text, *y, ink, line);
            }
        }
        self.header_bottom = laid.bottom;
        self.header_x = x_text;
        self.header_title_lines = laid.lines.iter().filter(|l| l.3 == Ink::Text).count();
    }

    /// Header variant that supports either a game case front, a framed console hardware card, or no artwork.
    #[allow(clippy::too_many_arguments)]
    fn header_with_art(&mut self, c: &mut Canvas, art: &HeaderArt, kicker: &str, title: &str, meta: &str, knows: Option<&str>, right: i32, floor: i32) {
        match art {
            HeaderArt::None => self.header(c, None, kicker, title, meta, knows, right, floor),
            HeaderArt::Front(f) => self.header(c, Some(f), kicker, title, meta, knows, right, floor),
            HeaderArt::Console { sys_id, pic, box_w, box_h } => {
                let p = self.pal();
                let l = self.s(LEFT);
                let top = self.s(56);
                let (bw, bh) = (*box_w, *box_h);
                let retro = self.is_retro();
                let u = self.retro_u();
                crate::parity::chrome_panel(c, l, top, bw, bh, self.s(8), u, &p, retro);
                let accent = pocket_ui::bezel::system_colour(sys_id);
                let pad_x = self.s(10);
                let pad_top = self.s(10);
                let bar_h = self.s(4).max(2);
                c.rect(l + pad_x, top + pad_top, (bw - 2 * pad_x).max(4), bar_h, accent);
                let inner_top = top + pad_top + bar_h + self.s(6);
                let inner_h = (top + bh - self.s(10) - inner_top).max(1);
                let px = l + (bw - pic.w) / 2;
                let py = inner_top + (inner_h - pic.h) / 2;
                art_fx::blit(c, pic, px, py, 256, (0, self.h));
                let x_text = l + bw + self.s(30);
                let laid = self.header_lines(kicker, title, meta, knows, right - x_text, floor);
                for (face, fpx, y, colour, line) in &laid.lines {
                    let ink = match colour {
                        Ink::Quiet => p.quiet,
                        Ink::Text => p.text,
                        Ink::Dust => p.dust,
                        Ink::Amber => p.amber,
                    };
                    self.text.draw(c, *face, *fpx, x_text, *y, ink, line);
                }
                self.header_bottom = laid.bottom;
                self.header_x = x_text;
                self.header_title_lines = laid.lines.iter().filter(|l| l.3 == Ink::Text).count();
            }
        }
    }

    /// The header's lines laid out: the kicker, the title in up to two lines, the line about the game, what the case
    /// knows. Every line's lowest ink stays above `floor` (the top of the tallest case the page can lift under it, less
    /// `CLEAR`): when the lines as designed reach past it, the line about the game moves up under the title, and what
    /// still does not fit goes, last first (the knows line, the second line about the game, then the title's second
    /// line, so the line about the game is always there). Sizes and steps follow Settings › Text size.
    fn header_lines(&mut self, kicker: &str, title: &str, meta: &str, knows: Option<&str>, max: i32, floor: i32) -> Laid {
        let (body, line) = (self.tpx(Face::Body, 21), self.tline(Face::Body, 21, self.s(28)));
        let (b_up, b_down) = (self.ink_up(Face::Body, body), self.ink_down(Face::Body, body));
        let kicker_y = self.s(92);
        let kicker_px = if kicker.contains('↑') && self.key_width(body, kicker) > max { self.px(21) } else { body };
        let fitted = self.text.fit(Face::Body, kicker_px, kicker, max);
        // The title as large as the text size asks, in up to two lines; when that leaves no room for the line about the
        // game, at the design's size in two lines (Large), then in one line, cut.
        let mut tries = vec![(self.tpx(Face::Title, 37), self.tline(Face::Title, 37, self.s(42)), 2)];
        if tries[0].0 != self.px(37) {
            tries.push((self.px(37), self.s(42), 2));
        }
        tries.push((tries[0].0, tries[0].1, 1));
        let mut chosen = None;
        for (i, &(big, big_line, most)) in tries.iter().enumerate() {
            let (t_up, t_down) = (self.ink_up(Face::Title, big), self.ink_down(Face::Title, big));
            // The title under the kicker, as designed when that leaves room (always at Normal).
            let title_y = self.s(140).max(kicker_y + b_down + self.s(6) + t_up);
            let all = self.text.wrap_at_most(Face::Title, big, title, max, 2);
            let titles = if all.len() <= most { all } else { vec![self.text.fit(Face::Title, big, title, max)] };
            let last = title_y + (titles.len() as i32 - 1) * big_line;
            let designed = title_y + titles.len() as i32 * big_line + self.s(26);
            let least = last + t_down + self.s(6) + b_up;
            let y = designed.min(floor - b_down).max(least);
            if y + b_down <= floor || i + 1 == tries.len() {
                chosen = Some((big, big_line, title_y, titles, y, least));
                break;
            }
        }
        let (big, big_line, title_y, titles, mut meta_y, least) = chosen.expect("a last try");
        let mut lines = vec![(Face::Body, kicker_px, kicker_y, Ink::Quiet, fitted)];
        for (i, t) in titles.iter().enumerate() {
            lines.push((Face::Title, big, title_y + i as i32 * big_line, Ink::Text, t.clone()));
        }
        // Under a one-line title the line about the game may take two lines (split between its parts, never cut).
        let room = if titles.len() < 2 && knows.is_none() { 2 } else { 1 };
        // A knows line (or Continue's "Where was I?" reminder) that would not fit under the line about the game: that
        // line first moves up under the title, as far as the title's ink allows, so both stay (Large letters).
        if knows.is_some() {
            let metas = self.text.wrap_at_most(Face::Body, body, meta, max, room).len().max(1) as i32;
            let fits_at = floor - b_down - metas * line;
            if meta_y > fits_at {
                meta_y = fits_at.max(least).min(meta_y);
            }
        }
        let mut y = meta_y;
        for (i, m) in self.text.wrap_at_most(Face::Body, body, meta, max, room).into_iter().enumerate() {
            if i > 0 && y + b_down > floor {
                break;
            }
            lines.push((Face::Body, body, y, Ink::Dust, m));
            y += line;
        }
        let reminder_first = std::mem::take(&mut self.knows_first);
        if let Some(k) = knows {
            if y + b_down <= floor {
                let k = pocket_ui::case_knows_read::fit(&mut self.text, Face::Body, body, k, max);
                lines.push((Face::Body, body, y, Ink::Amber, k));
            } else if reminder_first {
                // Continue's "Where was I?" reminder after a break, where only one line fits under the title (Retro
                // Large): the reminder in the place of the line about the game.
                lines.retain(|l| l.3 != Ink::Dust);
                let k = pocket_ui::case_knows_read::fit(&mut self.text, Face::Body, body, k, max);
                lines.push((Face::Body, body, meta_y, Ink::Amber, k));
            }
        }
        let bottom = lines.iter().map(|(f, px, y, _, _)| y + self.ink_down(*f, *px)).max().unwrap_or(0);
        Laid { lines, bottom }
    }

    /// How far a face's letters reach above their baseline at `px` (its tallest capitals and accents).
    fn ink_up(&mut self, face: Face, px: u32) -> i32 {
        self.ink_extent(face, px).0
    }

    /// How far a face's letters reach under their baseline at `px` (g, j, p, q, y and the comma).
    fn ink_down(&mut self, face: Face, px: u32) -> i32 {
        self.ink_extent(face, px).1
    }

    /// Both, painted once per face and size on a small page and measured there.
    fn ink_extent(&mut self, face: Face, px: u32) -> (i32, i32) {
        let key = (face == Face::Title, px);
        if let Some(v) = self.ink_cache.iter().find(|(k, _)| *k == key) {
            return v.1;
        }
        let (w, h) = (px as i32 * 12, px as i32 * 4);
        let mut buf = vec![0u32; (w * h) as usize];
        let base = px as i32 * 2;
        let mut c = Canvas::new(&mut buf, w as u32, h as u32);
        self.text.draw(&mut c, face, px, 0, base, 0xffffff, "ÁÉÖgjpqy,;|");
        let rows: Vec<i32> = (0..h).filter(|y| buf[(y * w) as usize..((y + 1) * w) as usize].iter().any(|p| *p != 0)).collect();
        let v = match (rows.first(), rows.last()) {
            (Some(top), Some(low)) => (base - top, low + 1 - base),
            _ => (px as i32, px as i32 / 4),
        };
        self.ink_cache.push((key, v));
        v
    }

    /// A text size of the layout at Settings › Text size: Normal as designed (`px`); Large in Retro one pixel of
    /// Departure Mono more (it is sharp only on whole screen pixels per font pixel, so a multiple of 14: 28 → 42,
    /// 42 → 56), in Barlow a third more.
    pub fn tpx(&mut self, face: Face, v: u32) -> u32 {
        let n = self.px(v);
        if self.settings.text_size != crate::settings::TextSize::Large {
            return n;
        }
        match self.settings.style {
            crate::settings::Style::Retro => {
                // Departure Mono's M is six of its pixels wide.
                let unit = (self.text.width(face, n, "M") / 6).max(1) as u32;
                (unit + 1) * 14
            }
            crate::settings::Style::Barlow => (n * 4 + 1) / 3,
        }
    }

    /// The step from one line of text of `v` to the next at Settings › Text size: the design's `pitch`, grown as much
    /// as the letters grow.
    fn tline(&mut self, face: Face, v: u32, pitch: i32) -> i32 {
        let (n, l) = (self.px(v), self.tpx(face, v));
        if n == l {
            return pitch;
        }
        let (wn, wl) = (self.text.width(face, n, "MMMM").max(1), self.text.width(face, l, "MMMM"));
        (pitch * wl + wn / 2) / wn
    }

    /// When it was played and how long; a game played before the mini (a save or state in Allium's folders, or
    /// Allium's own count) says so instead of "Not played yet".
    /// The time in all is Allium's own count (`allium.db`: every game it ran, ours too) when it is the larger.
    fn played(&self, rom: &Path) -> String {
        self.played_info(rom).0
    }

    fn played_info(&self, rom: &Path) -> (String, Option<u64>, u64) {
        let recent = self.recents.list.iter().find(|r| r.path == rom);
        let row = self.row(rom);
        let secs = row.as_ref().map_or(0, |r| r.play_time.max(0) as u64).max(recent.map_or(0, |r| r.play_secs));
        let full = match recent {
            Some(r) => {
                let r = pocket_ui::recents::Recent { play_secs: secs, ..r.clone() };
                t(&pocket_ui::recents::played_line(Some(&r)))
            }
            None if secs >= 60 => words::played_in_all(&pocket_ui::recents::duration(secs)),
            None if self.knows.as_ref().is_some_and(|k| k.played(rom)) || row.is_some_and(|r| r.play_count > 0) => t("Has a saved game"),
            None => t("Not played yet"),
        };
        (full, recent.map(|r| r.last_played), secs)
    }

    fn game_text_x(&self, front_w: i32) -> i32 {
        self.s(LEFT) + front_w + self.s(34)
    }

    /// The tallest spine can leave only one line. Fit whole phrases before wrapping, keeping the position and marks
    /// when they fit beside the play time.
    fn game_meta(&mut self, rom: &Path, front_w: i32, right: i32, extra: &str) -> String {
        let max = right - self.game_text_x(front_w);
        let px = self.tpx(Face::Body, 21);
        let (full, last, secs) = self.played_info(rom);
        let mut fits = |line: &str| self.text.width(Face::Body, px, line) <= max;
        let with_extra = format!("{full}{extra}");
        if fits(&with_extra) {
            return with_extra;
        }
        if last.is_none() && secs < 60 {
            return full;
        }
        let duration = t(&pocket_ui::recents::duration(secs));
        let short = if secs < 60 { "<1 min".into() } else { t(&pocket_ui::recents::duration_short(secs)) };
        if let Some(last) = last {
            let when = t(&pocket_ui::recents::ago(last));
            let compact = format!("{when} · {duration}");
            let with_extra = format!("{compact}{extra}");
            if fits(&with_extra) {
                return with_extra;
            }
            let brief = format!("{when} · {short}");
            if fits(&compact) {
                return compact;
            }
            if fits(&brief) {
                return brief;
            }
        }
        [full, duration, short].into_iter().find(|s| fits(s)).unwrap_or_default()
    }

    fn shelf_meta(&mut self, shelf: Shelf, it: &Item, front_w: i32, right: i32, sel: usize, count: usize) -> String {
        let star = if self.favourites.contains(&it.path) { " *" } else { "" };
        let done = if self.completed.has(&it.path) { format!(" · {}", t("Completed")) } else { String::new() };
        let mut extra = format!("{star}{done} {}/{count}", sel + 1);
        if self.space.on() && matches!(shelf, Shelf::System(_)) {
            extra = format!("{extra} · {}", words::free_places(self.space.free()));
        }
        self.game_meta(&it.path, front_w, right, &extra)
    }

    /// Cached rotated book title layer for Home's plain books.
    fn home_book_title(&mut self, name: &str, bw: i32, bh: i32, px: u32, ink: u32) -> Rc<Pic> {
        let key = (name.to_string(), bw, bh, px, ink);
        if let Some(p) = self.home_books.get(&key) {
            return p.clone();
        }
        let mut spine = Pic::new(bw, bh, 0);
        art_fx::spine_title(&mut self.text, &mut spine, Face::Title, name, px, 0, bw, 0, bh, ink);
        let pic = Rc::new(spine);
        self.home_books.insert(key, pic.clone());
        pic
    }

    /// Box dimensions for Home's console showcase card on the left of the header.
    fn home_console_box(&self) -> (i32, i32) {
        (self.s(224), self.s(HEADER_FRONT_H as i32))
    }

    /// Returns the 1-slot cached hardware sprite for `sys_id` fitted inside Home's console card (~0.12 MiB).
    fn home_console_pic(&mut self, sys_id: &str) -> Option<Rc<Pic>> {
        let look = crate::parity::console_look_label(&self.settings, sys_id);
        let (bw, bh) = self.home_console_box();
        let max_w = (bw - self.s(24)).max(32);
        let max_h = (bh - self.s(32)).max(32);
        let hit = self
            .home_console_art
            .as_ref()
            .is_some_and(|(s, l, w, h, _)| s == sys_id && l == &look && *w == max_w && *h == max_h);
        if !hit {
            let pic = crate::parity::console_preview(sys_id, max_w, max_h).map(Rc::new);
            self.home_console_art = Some((sys_id.to_string(), look, max_w, max_h, pic));
        }
        self.home_console_art.as_ref().and_then(|(_, _, _, _, p)| p.clone())
    }

    /// Builds Home's header artwork and text consistently for both full and incremental dirty paints.
    fn home_header_parts(&mut self, chosen: Shelf, count: usize, right: i32) -> (HeaderArt, (i32, i32), String, String, String, Option<String>) {
        self.knows_first = false;
        if let Shelf::System(i) = chosen {
            let sys_id = self.systems[i].name.clone();
            let fullname = self.shelf_name(chosen);
            let meta = self.home_meta(chosen, count);
            // X Details already sits as a real key in the footer; the header carries no loose key text.
            let hint = None;
            if let Some(pic) = self.home_console_pic(&sys_id) {
                let (bw, bh) = self.home_console_box();
                let kicker = crate::parity::console_facts(&sys_id)
                    .map(|(maker, year, _)| format!("{maker} · {year}"))
                    .unwrap_or_else(|| t("Console"));
                return (HeaderArt::Console { sys_id, pic, box_w: bw, box_h: bh }, (bw, bh), kicker, fullname, meta, hint);
            }
            let first = self.selected(chosen);
            let front = first.as_ref().map(|it| {
                let k = self.k_front(it, self.sf(HEADER_FRONT_H));
                self.header_front(it, k)
            });
            let (art, dims) = match front {
                Some(f) => {
                    let d = (f.w, f.h);
                    (HeaderArt::Front(f), d)
                }
                None => (HeaderArt::None, (0, 0)),
            };
            let kicker = crate::parity::console_facts(&sys_id)
                .map(|(maker, year, _)| format!("{maker} · {year}"))
                .unwrap_or_else(|| t("Console"));
            return (art, dims, kicker, fullname, meta, hint);
        }
        let first = if matches!(chosen, Shelf::JustPlay | Shelf::Found) { None } else { self.selected(chosen) };
        let shot = match (chosen, first.as_ref()) {
            (Shelf::Continue, Some(it)) => self.continue_pic(&it.path.clone()),
            _ => None,
        };
        let front = shot.or_else(|| {
            first.as_ref().map(|it| {
                let k = self.k_front(it, self.sf(HEADER_FRONT_H));
                self.header_front(it, k)
            })
        });
        let (art, dims) = match front {
            Some(f) => {
                let d = (f.w, f.h);
                (HeaderArt::Front(f), d)
            }
            None => (HeaderArt::None, (0, 0)),
        };
        let mut name = self.shelf_name(chosen);
        let (title, meta, knows) = match (chosen, first.as_ref()) {
            (Shelf::Continue, Some(it)) => {
                let knows = match self.continue_reminder(it) {
                    Some(line) => {
                        self.knows_first = true;
                        Some(line)
                    }
                    None => self.shelf_knows_line(it),
                };
                let n = self.recents.list.len().min(CONTINUE_SCENES);
                // Keep the controls with the position, even when a reminder replaces the play time.
                if n > 1 {
                    name = format!("{name} ↑/↓ {}/{n}", self.continue_at.min(n - 1) + 1);
                }
                (it.title.clone(), self.game_meta(&it.path, dims.0, right, ""), knows)
            }
            (Shelf::JustPlay, _) => (t("A game picked for you"), t("Press A to pick a game"), None),
            (Shelf::Found, _) => {
                let all: usize = self.systems.iter().map(|s| s.games.len()).sum();
                (t("Find a game"), format!("{} · {}", t("A few letters, then A to play"), words::games(all)), None)
            }
            (Shelf::Crate, None) => (t("The crate is empty"), t("Every game stands on the shelf"), None),
            (_, it) => (it.map_or(String::new(), |i| i.title.clone()), self.home_meta(chosen, count), None),
        };
        (art, dims, name, title, meta, knows)
    }

    fn home_front_dims(&mut self, chosen: Shelf, first: Option<&Item>) -> (i32, i32) {
        if let Shelf::System(i) = chosen {
            let sys_id = self.systems[i].name.clone();
            if self.home_console_pic(&sys_id).is_some() {
                return self.home_console_box();
            }
        }
        if let (Shelf::Continue, Some(it)) = (chosen, first) {
            if let Some(shot) = self.continue_pic(&it.path.clone()) {
                return (shot.w, shot.h);
            }
        }
        match first {
            Some(it) => {
                let k = self.k_front(it, self.sf(HEADER_FRONT_H));
                pocket_ui::media::front_size(pocket_ui::media::Medium::of(&it.system), k)
            }
            None => (0, 0),
        }
    }

    fn paint_home_book(&mut self, c: &mut Canvas, e: Shelf, x: i32, board: i32, lift: i32, sw: i32, sh: i32, edge: i32, cap: i32, title_top: i32) {
        let p = self.pal();
        let colour = match e {
            Shelf::JustPlay => 0x6f9a52,
            Shelf::Found => 0x4f7fa8,
            Shelf::Recent => p.select,
            Shelf::Favourites => p.amber,
            Shelf::Crate => 0x9a7040,
            Shelf::System(j) => pocket_ui::bezel::system_colour(&self.systems[j].name),
            Shelf::Continue => p.select,
        };
        let y = board - sh - lift;
        c.rect(x, y, sw, sh, 0x0d0a08);
        c.rect(x + edge, y + edge, sw - 2 * edge, sh - 2 * edge, mix(colour, 0x101010, 150));
        c.rect(x + edge, y + edge, sw - 2 * edge, cap, mix(colour, 0xffffff, 190));
        if let Shelf::System(j) = e {
            // The console's logo in place of its name, once it is read.
            if let Some(logo) = self.logo_of(j).and_then(|key| self.logos.get(&key)) {
                art_fx::blit(c, &logo, x + edge, y + title_top, 256, (0, self.h));
                return;
            }
        }
        let spine_h = sh - self.s(40);
        let name = self.spine_name(e);
        let px = self.px(21);
        let book_ink = if self.settings.colours == crate::settings::Colours::Light { 0xf6ecd6 } else { p.text };
        let spine = self.home_book_title(&name, sw - 2 * edge, spine_h, px, book_ink);
        art_fx::blit(c, &spine, x + edge, y + title_top, 256, (0, self.h));
        if e == Shelf::JustPlay {
            self.die(c, x + sw / 2, y + edge + cap / 2);
        }
        if e == Shelf::Found {
            self.magnifier(c, x + sw / 2, y + edge + cap / 2);
        }
    }

    /// Metadata line for Home's selected book: adds completed count for system shelves when non-zero.
    fn home_meta(&self, chosen: Shelf, count: usize) -> String {
        if let Shelf::System(i) = chosen {
            let done = self.systems[i].games.iter().filter(|g| self.completed.has(&g.path)).count();
            if done > 0 {
                return format!("{} · {} {}", words::games(count), done, t("Completed"));
            }
        }
        words::games(count)
    }

    fn home_hints(&self, chosen: Shelf) -> Vec<(&'static str, String)> {
        let open = match chosen {
            Shelf::Continue => t("Play"),
            Shelf::JustPlay => t("Pick a game"),
            Shelf::Found => t("Search"),
            _ => t("Open"),
        };
        // The narrow bar drops hints from the end. Keep the menu ahead of Quick settings.
        let mut keys = vec![("A", open)];
        if chosen == Shelf::Continue {
            keys.push(("X", t("Scenes")));
        }
        if chosen != Shelf::Found {
            keys.push(("Y", t("Search")));
        }
        keys.push(("START", t("Settings")));
        keys.push(("MENU", t("Menu")));
        keys.push(("R", t("Quick")));
        if matches!(chosen, Shelf::System(_)) {
            keys.push(("X", t("Details")));
        }
        keys
    }

    /// Width, height, and trailing gap of one Home shelf entry (`None` only if `Continue` has no active item).
    fn home_entry_dim(&mut self, e: Shelf, continue_it: Option<&Item>) -> Option<(i32, i32, i32)> {
        if e == Shelf::Continue {
            let it = continue_it?;
            let m = pocket_ui::media::Medium::of(&it.system);
            return Some((self.spine_k(m).1, self.spine_h(m), self.s(14)));
        }
        Some((self.s(40), self.s(BOOK_H), self.s(8)))
    }

    /// Whether Home entries `start..=end` fit inside `l..=right` without overflowing the shelf edges.
    fn home_range_fits(&mut self, entries: &[Shelf], continue_it: Option<&Item>, start: usize, end: usize, l: i32, right: i32) -> bool {
        let mut x = l;
        for &e in &entries[start..=end] {
            let Some((w, _, gap)) = self.home_entry_dim(e, continue_it) else { continue };
            if x + w > right {
                return false;
            }
            x += w + gap;
        }
        true
    }

    /// Computes the first visible Home book index, keeping up to two neighbours in view on each side and guaranteeing
    /// that `sel` stays strictly inside `l..=right` with no awkward half-empty tail at the right end.
    fn home_first(&mut self, entries: &[Shelf], continue_it: Option<&Item>, sel: usize, l: i32, right: i32) -> usize {
        let mut first = self.home_scroll.min(sel);
        let end = (sel + 2).min(entries.len() - 1);
        while first < sel && !self.home_range_fits(entries, continue_it, first, end, l, right) {
            first += 1;
        }
        while first > 0 && sel < first + 2 {
            first -= 1;
        }
        while first > 0 && self.home_range_fits(entries, continue_it, first - 1, entries.len() - 1, l, right) {
            first -= 1;
        }
        while first < sel && !self.home_range_fits(entries, continue_it, first, sel, l, right) {
            first += 1;
        }
        self.home_scroll = first;
        first
    }

    /// Shared Home shelf row layout for both full and incremental dirty paints: updates `self.home_scroll` and returns
    /// every visible book `(entry_idx, shelf, x, w, h)` strictly inside `LEFT .. w - LEFT`.
    fn layout_home_row(&mut self, entries: &[Shelf], continue_it: Option<&Item>, sel: usize) -> HomeRow {
        let l = self.s(LEFT);
        let right = self.w - l;
        let first = self.home_first(entries, continue_it, sel, l, right);
        let mut visible = Vec::with_capacity(entries.len().saturating_sub(first).min(24));
        let mut x = l;
        let mut has_right = false;
        for (i, &e) in entries.iter().enumerate().skip(first) {
            let Some((w, h, gap)) = self.home_entry_dim(e, continue_it) else { continue };
            if x + w > right {
                has_right = true;
                break;
            }
            visible.push((i, e, x, w, h));
            x += w + gap;
        }
        let has_left = entries[..first].iter().any(|&e| self.home_entry_dim(e, continue_it).is_some());
        self.home_end = visible.last().map_or(first, |(i, ..)| i + 1);
        HomeRow { first, visible, books_end: x, has_left, has_right }
    }

    /// Quiet right-aligned position counter (`15/22`) on the Home header kicker row when the shelf scrolls across more
    /// books than fit on one screen, skipped automatically if the kicker text needs the room.
    fn paint_home_pos(&mut self, c: &mut Canvas, kicker: &str, sel: usize, total: usize, right: i32) {
        let pos = format!("{}/{}", sel + 1, total);
        let pos_px = self.px(19);
        let pos_w = self.text.width(Face::Body, pos_px, &pos);
        let max = right - self.header_x;
        let body = self.tpx(Face::Body, 21);
        let kicker_px = if kicker.contains('↑') && self.key_width(body, kicker) > max { self.px(21) } else { body };
        let kicker_w = if kicker.contains('↑') { self.key_width(kicker_px, kicker) } else { self.text.width(Face::Body, kicker_px, kicker) };
        if self.header_x + kicker_w + self.s(14) + pos_w <= right {
            self.text.draw_right(c, Face::Body, pos_px, right, self.s(92), self.pal().quiet, &pos);
        }
    }

    /// Left/right margin scroll arrows for a Home shelf that overflows the viewport (`has_left` / `has_right`).
    fn paint_home_scroll_arrows(&self, c: &mut Canvas, board: i32, has_left: bool, has_right: bool) {
        if !has_left && !has_right {
            return;
        }
        let p = self.pal();
        let retro = self.is_retro();
        let u = self.retro_u();
        let aw = 4 * u.max(2);
        let l = self.s(LEFT);
        let mid = board - self.s(BOOK_H) / 2;
        if has_left {
            let x0 = ((l - aw) / 2).max(2);
            crate::parity::shelf_scroll_arrow(c, x0, mid, u, -1, p.select, retro);
        }
        if has_right {
            let x0 = (self.w - l + (l - aw) / 2).min(self.w - aw - 2);
            crate::parity::shelf_scroll_arrow(c, x0, mid, u, 1, p.select, retro);
        }
    }

    fn paint_home_dirty(&mut self, c: &mut Canvas, prev: &FrameSnap) -> Option<Vec<(i32, i32, i32, i32)>> {
        #[cfg(test)]
        if self.hide_spines {
            return None;
        }
        let entries = self.home_entries();
        if entries.is_empty() || entries.len() != prev.home_len {
            return None;
        }
        let home_update = self.updates.as_ref().and_then(|u| u.home_line());
        if home_update != prev.home_update {
            return None;
        }
        let sel = self.home_sel.min(entries.len() - 1);
        let continue_it = self.selected(Shelf::Continue);
        if self.logos.take() {
            return None;
        }
        let row = self.layout_home_row(&entries, continue_it.as_ref(), sel);
        let drained = self.drain_cases();
        let arrived = std::mem::take(&mut self.preload_arrived) || drained;
        let arrival = prev.pending && (!self.defer || arrived);
        if sel == prev.home_sel && row.first == prev.home_scroll && !arrival {
            return if self.knows.as_ref().is_none_or(|k| !k.has_fresh()) { Some(Vec::new()) } else { None };
        }
        let header_y0 = self.s(46);
        let body_px = self.tpx(Face::Body, 21);
        if self.s(92) - self.ink_up(Face::Body, body_px) < header_y0 {
            return None;
        }
        self.pending = false;
        let p = self.pal();
        let (l, right, board) = (self.s(LEFT), self.w - self.s(28), self.board_y());
        let chosen = entries[sel];
        let count = self.items(chosen).len();
        let (header_art, (fw, fh), name, title, meta, knows) = self.home_header_parts(chosen, count, right);
        let continue_h = match &continue_it {
            Some(it) if entries.contains(&Shelf::Continue) => self.spine_h(pocket_ui::media::Medium::of(&it.system)),
            _ => 0,
        };
        let (sw, sh) = (self.s(40), self.s(BOOK_H));
        let (lift_by, mark_y, mark_h) = (self.s(BOOK_LIFT), board + self.s(16), self.s(4));
        let (edge, cap, title_top) = (self.s(3), self.s(26), self.s(34));
        let floor = self.floor_over(continue_h.max(sh), lift_by);
        let book_top_min = board - continue_h.max(sh) - lift_by;
        let max_fw = fw.max(prev.home_front_w);
        let max_fh = fh.max(prev.home_front_h);
        let shadow_bottom = if max_fh > 0 { (self.s(56) + self.s(6) + max_fh + self.s(10)).min(board) } else { book_top_min };
        let shadow_right = if max_fw > 0 { (l + self.s(6) + max_fw + self.s(10)).min(self.w) } else { 0 };
        let shadow_overlaps = shadow_bottom > book_top_min;
        let full_books = row.first != prev.home_scroll;
        let scrolls = row.has_left || row.has_right;

        let mut dirty = Vec::with_capacity(6);
        self.laid_spines.clear();
        let mut mark_x = None;
        if full_books {
            let band = (0, header_y0, self.w, board + self.s(26) - header_y0);
            self.wall(c, band.0, band.1, band.2, band.3);
            self.header_with_art(c, &header_art, &name, &title, &meta, knows.as_deref(), right, floor);
            if scrolls {
                self.paint_home_pos(c, &name, sel, entries.len(), right);
            }
            for &(i, e, bx, bw, bh) in &row.visible {
                let lift = if i == sel { lift_by } else { 0 };
                self.laid_spines.push((bx, board - bh - lift, bw, bh));
                if i == sel {
                    mark_x = Some((bx, bw));
                }
                if e == Shelf::Continue {
                    if let Some(it) = &continue_it {
                        let (k, _) = self.spine_k(pocket_ui::media::Medium::of(&it.system));
                        let (sp, pnd) = self.art.spine_deferred(&mut self.text, it, k, self.defer);
                        if pnd {
                            self.pending = true;
                        }
                        art_fx::blit(c, &sp, bx, board - sp.h - lift, 256, (0, self.h));
                    }
                } else {
                    self.paint_home_book(c, e, bx, board, lift, sw, sh, edge, cap, title_top);
                }
            }
            self.paint_home_scroll_arrows(c, board, row.has_left, row.has_right);
            if let Some((mx, mw)) = mark_x {
                crate::parity::shelf_marker(c, mx, mark_y, mw, mark_h, p.select, self.is_retro());
            }
            self.board(c);
            if !row.has_right {
                self.paint_companion(c, row.books_end, board);
            }
            dirty.push(band);
        } else {
            let header_rect = (0, header_y0, self.w, (book_top_min - header_y0).max(0));
            self.wall(c, header_rect.0, header_rect.1, header_rect.2, header_rect.3);
            dirty.push(header_rect);
            if shadow_overlaps {
                let ov = (0, book_top_min, shadow_right, shadow_bottom - book_top_min);
                self.wall(c, ov.0, ov.1, ov.2, ov.3);
                dirty.push(ov);
            }
            // Clear only changed book columns (and any book overlapped by the front shadow, or Continue on arrival).
            for &(i, e, bx, bw, _) in &row.visible {
                let touched = i == prev.home_sel || i == sel || (shadow_overlaps && bx < shadow_right) || (arrival && e == Shelf::Continue);
                if touched {
                    let br = (bx, book_top_min, bw, board - book_top_min);
                    self.wall(c, br.0, br.1, br.2, br.3);
                    dirty.push(br);
                }
            }
            self.header_with_art(c, &header_art, &name, &title, &meta, knows.as_deref(), right, floor);
            if scrolls {
                self.paint_home_pos(c, &name, sel, entries.len(), right);
            }
            for &(i, e, bx, bw, bh) in &row.visible {
                let lift = if i == sel { lift_by } else { 0 };
                self.laid_spines.push((bx, board - bh - lift, bw, bh));
                if i == sel {
                    mark_x = Some((bx, bw));
                }
                let touched = i == prev.home_sel || i == sel || (shadow_overlaps && bx < shadow_right) || (arrival && e == Shelf::Continue);
                if !touched {
                    continue;
                }
                if e == Shelf::Continue {
                    if let Some(it) = &continue_it {
                        let (k, _) = self.spine_k(pocket_ui::media::Medium::of(&it.system));
                        let (sp, pnd) = self.art.spine_deferred(&mut self.text, it, k, self.defer);
                        if pnd {
                            self.pending = true;
                        }
                        art_fx::blit(c, &sp, bx, board - sp.h - lift, 256, (0, self.h));
                    }
                } else {
                    self.paint_home_book(c, e, bx, board, lift, sw, sh, edge, cap, title_top);
                }
            }
            if shadow_overlaps && row.has_left {
                self.paint_home_scroll_arrows(c, board, true, false);
            }
            let board_rect = (0, board, self.w, self.s(26));
            self.wall(c, board_rect.0, board_rect.1, board_rect.2, board_rect.3);
            if let Some((mx, mw)) = mark_x {
                crate::parity::shelf_marker(c, mx, mark_y, mw, mark_h, p.select, self.is_retro());
            }
            self.board(c);
            dirty.push(board_rect);
        }

        let open_kind = home_open_kind(chosen);
        if open_kind != prev.home_open_kind {
            let hints_rect = (0, self.s(486), self.w, self.h - self.s(486));
            self.wall(c, hints_rect.0, hints_rect.1, hints_rect.2, hints_rect.3);
            let keys = self.home_hints(chosen);
            self.hints(c, &keys);
            dirty.push(hints_rect);
        }

        let mut next = prev.clone();
        next.pending = self.pending;
        next.home_sel = sel;
        next.home_scroll = row.first;
        next.home_open_kind = open_kind;
        next.home_front_w = fw;
        next.home_front_h = fh;
        self.last_snap = Some(next);
        Some(dirty)
    }

    fn paint_home(&mut self, c: &mut Canvas) {
        let p = self.pal();
        self.logos.take();
        let entries = self.home_entries();
        let (l, right, board) = (self.s(LEFT), self.w - self.s(28), self.board_y());
        // The quiet line about an update, at the top left (the clock is at the right).
        if let Some(line) = self.updates.as_ref().and_then(|u| u.home_line()) {
            let px = self.px(19);
            let room = (self.w / 2 + self.s(60)).min(self.top_left_room());
            let line = self.text.fit(Face::Body, px, &line, room);
            self.text.draw(c, Face::Body, px, l + self.s(4), self.s(34), p.amber, &line);
        }
        if entries.is_empty() {
            let floor = self.floor_over(0, 0);
            self.header(c, None, "pocket-ui mini", &t("No games found yet"), &t("Put games in Roms/<SYSTEM>/ on the card, e.g. Roms/GBA/"), None, right, floor);
            self.board(c);
            self.hints(c, &[("START", t("Settings")), ("MENU", t("Menu")), ("R", t("Quick"))]);
            return;
        }
        let sel = self.home_sel.min(entries.len() - 1);
        let chosen = entries[sel];
        let count = self.items(chosen).len();
        let (header_art, _, name, title, meta, knows) = self.home_header_parts(chosen, count, right);
        // The header ends above the tallest that stands under it: the books, or the Continue game's case.
        let continue_it = self.selected(Shelf::Continue);
        let continue_h = match &continue_it {
            Some(it) if entries.contains(&Shelf::Continue) => self.spine_h(pocket_ui::media::Medium::of(&it.system)),
            _ => 0,
        };
        let row = self.layout_home_row(&entries, continue_it.as_ref(), sel);
        let floor = self.floor_over(continue_h.max(self.s(BOOK_H)), self.s(BOOK_LIFT));
        self.header_with_art(c, &header_art, &name, &title, &meta, knows.as_deref(), right, floor);
        if row.has_left || row.has_right {
            self.paint_home_pos(c, &name, sel, entries.len(), right);
        }
        // Continue: the game's own case first; then the shelves as plain books in their colour with their short name,
        // as on pocket-ui's Home.
        let (sw, sh) = (self.s(40), self.s(BOOK_H));
        let (lift_by, mark_y, mark_h) = (self.s(BOOK_LIFT), board + self.s(16), self.s(4));
        self.laid_spines.clear();
        let (edge, cap, title_top) = (self.s(3), self.s(26), self.s(34));
        let mut mark_x = None;
        for &(i, e, bx, bw, bh) in &row.visible {
            let lift = if i == sel { lift_by } else { 0 };
            self.laid_spines.push((bx, board - bh - lift, bw, bh));
            if i == sel {
                mark_x = Some((bx, bw));
            }
            if e == Shelf::Continue {
                if let Some(it) = &continue_it {
                    let (k, _) = self.spine_k(pocket_ui::media::Medium::of(&it.system));
                    let (sp, pnd) = self.art.spine_deferred(&mut self.text, it, k, self.defer);
                    if pnd {
                        self.pending = true;
                    }
                    art_fx::blit(c, &sp, bx, board - sp.h - lift, 256, (0, self.h));
                }
            } else {
                self.paint_home_book(c, e, bx, board, lift, sw, sh, edge, cap, title_top);
            }
        }
        self.paint_home_scroll_arrows(c, board, row.has_left, row.has_right);
        if let Some((mx, mw)) = mark_x {
            crate::parity::shelf_marker(c, mx, mark_y, mw, mark_h, p.select, self.is_retro());
        }
        self.board(c);
        if !row.has_right {
            self.paint_companion(c, row.books_end, board);
        }
        let keys = self.home_hints(chosen);
        self.hints(c, &keys);
    }

    /// The companion asleep on Home's board after the books (`companion`), at the board's right end; nothing where a
    /// book stands there or with Off chosen. Where it lies (x, y, w, h), for the tests.
    fn paint_companion(&mut self, c: &mut Canvas, books_end: i32, board: i32) -> Option<(i32, i32, i32, i32)> {
        let pet = self.settings.companion;
        let k = crate::companion::scale_for(self.h);
        if !self.companion_pic.as_ref().is_some_and(|(p, pk, _)| *p == pet && *pk == k) {
            self.companion_pic = crate::companion::picture(pet, k).map(|pic| (pet, k, Rc::new(pic)));
        }
        let pic = self.companion_pic.as_ref()?.2.clone();
        let (x, y) = crate::companion::spot(pic.w, pic.h, books_end, self.w - self.s(LEFT), board, self.s(8))?;
        art_fx::blit(c, &pic, x, y, 256, (0, self.h));
        Some((x, y, pic.w, pic.h))
    }

    /// The scale that makes a front `h` high; on the card at most `CARD_FRONT_W` wide (a wide SNES box leaves the
    /// facts beside it their room).
    fn k_front(&self, it: &Item, h: f32) -> f32 {
        let m = pocket_ui::media::Medium::of(&it.system);
        let (fw, fh) = pocket_ui::media::front_size(m, 1.0);
        let k = h / fh as f32;
        if h >= self.sf(CARD_FRONT_H) { k.min(self.sf(CARD_FRONT_W) / fw as f32) } else { k }
    }

    /// Computes the first visible spine index on shelf `s` without allocating a vector over every game.
    fn shelf_first(&mut self, s: Shelf, items: &[Item], sel: usize, l: i32, right: i32, gap: i32) -> usize {
        let at = slot(s);
        let mut first = self.scroll[at].min(sel);
        let end = (sel + 2).min(items.len() - 1);
        if matches!(s, Shelf::System(_)) {
            let (_, w_sys) = self.spine_k(pocket_ui::media::Medium::of(&items[0].system));
            let step = w_sys + gap;
            while first <= end && l + ((end + 1 - first) as i32) * step - gap > right {
                first += 1;
            }
        } else {
            let mut span = l;
            let mut min_first = end + 1;
            for j in (first..=end).rev() {
                let w = self.spine_k(pocket_ui::media::Medium::of(&items[j].system)).1;
                if span + w > right {
                    break;
                }
                span += w + gap;
                min_first = j;
            }
            first = first.max(min_first);
        }
        while first > 0 && sel < first + 2 {
            first -= 1;
        }
        self.scroll[at] = first;
        first
    }

    /// Draws a small gold star pip on a starred spine (placed cleanly below the Completed seal when both are present).
    fn star_pip(&self, c: &mut Canvas, cx: i32, cy: i32, max_w: i32) {
        let r = self.s(6).max(4).min((max_w / 2 - 2).max(4));
        crate::parity::draw_star(c, cx, cy, r + 1, 0x0d0a08);
        crate::parity::draw_star(c, cx, cy, r, self.pal().star);
    }

    /// Where the active shelf filter's pill stands and how its label sits: `(x, y, w, h)`, the letters' size and
    /// baseline. The pill grows with its letters so the label never touches its edges (the capitals centred, the parts
    /// under the baseline with a margin too), and it ends above the header's case; where the letters are too tall for
    /// that room (Departure Mono's coarse steps on 640 x 480), the label takes the next smaller size.
    fn filter_pill(&mut self, label: &str) -> ((i32, i32, i32, i32), u32, i32) {
        let (x, y) = (self.s(LEFT), self.s(16));
        let room = self.s(56) - self.s(4) - y;
        let want = self.px(19);
        let mut pick = None;
        for px in (want.saturating_sub(want / 2).max(8)..=want).rev() {
            let (up, down) = (self.ink_up(Face::Body, px), self.ink_down(Face::Body, px));
            let ph = self.s(26).max(up + 2 * down + 2 * self.s(4));
            if ph <= room {
                pick = Some((px, up, ph));
                break;
            }
        }
        let (px, up, ph) = pick.unwrap_or_else(|| (want, self.ink_up(Face::Body, want), room));
        let pad = self.s(10);
        let tw = self.text.width(Face::Body, px, label);
        let pw = (tw + 2 * pad).min(self.w / 2 + self.s(40));
        ((x, y, pw, ph), px, y + ph / 2 + up / 2)
    }

    /// Draws the active shelf filter pill at the top-left when a quick filter (`Favourites`, `Completed`, `Unplayed`)
    /// is active on a system shelf.
    fn draw_filter_pill(&mut self, c: &mut Canvas, count: usize) {
        if self.shelf_filter == crate::parity::ShelfFilter::All {
            return;
        }
        let p = self.pal();
        let label = format!("{}: {} ({count})", t("Filter"), t(self.shelf_filter.label()));
        let ((x, y, pw, ph), px, base) = self.filter_pill(&label);
        let pad = self.s(10);
        crate::parity::chrome_keycap(c, x, y, pw, ph, self.s(4), self.retro_u(), p.select, self.is_retro());
        let fitted = self.text.fit(Face::Body, px, &label, pw - 2 * pad);
        self.text.draw(c, Face::Body, px, x + pad, base, p.ink, &fitted);
    }

    fn paint_shelf_dirty(&mut self, c: &mut Canvas, s: Shelf, prev: &FrameSnap) -> Option<Vec<(i32, i32, i32, i32)>> {
        #[cfg(test)]
        if self.hide_spines {
            return None;
        }
        if self.settings.lived_in || self.shelf_filter != crate::parity::ShelfFilter::All {
            return None;
        }
        let items = self.items(s);
        if items.is_empty() || items.len() != prev.shelf_len {
            return None;
        }
        let at = slot(s);
        let sel = self.sel[at].min(items.len() - 1);
        let (l, board) = (self.s(LEFT), self.board_y());
        let spine_right = self.w - l;
        let gap = self.s(SPINE_GAP);
        let first = self.shelf_first(s, &items, sel, l, spine_right, gap);
        let it = &items[sel];
        let starred = self.favourites.contains(&it.path);
        let completed = self.completed.has(&it.path);
        let drained = self.drain_cases();
        let arrived = std::mem::take(&mut self.preload_arrived) || drained;
        let arrival = prev.pending && (!self.defer || arrived);
        if sel == prev.shelf_sel && first == prev.shelf_scroll && !arrival && starred == prev.shelf_starred && completed == prev.shelf_completed {
            return if self.knows.as_ref().is_none_or(|k| !k.has_fresh()) { Some(Vec::new()) } else { None };
        }
        let header_y0 = self.s(46);
        let body_px = self.tpx(Face::Body, 21);
        if self.s(92) - self.ink_up(Face::Body, body_px) < header_y0 {
            return None;
        }
        self.pending = false;
        let p = self.pal();
        let name = self.shelf_name(s);
        let right = self.w - self.s(28);
        let k = self.k_front(it, self.sf(HEADER_FRONT_H));
        let front = self.header_front(it, k);
        let (fw, fh) = (front.w, front.h);
        let meta = self.shelf_meta(s, it, front.w, right, sel, items.len());
        let knows = self.shelf_knows_line(it);
        let tallest = self.shelf_tallest_h(s, &items);
        let lift_by = self.s(LIFT);
        let floor = self.floor_over(tallest, lift_by);
        let spine_top_min = board - tallest - lift_by;
        let max_fw = fw.max(prev.shelf_front_w);
        let max_fh = fh.max(prev.shelf_front_h);
        let shadow_bottom = (self.s(56) + self.s(6) + max_fh + self.s(10)).min(board);
        let shadow_right = (l + self.s(6) + max_fw + self.s(10)).min(self.w);
        let shadow_overlaps = shadow_bottom > spine_top_min;
        let (mark_y, mark_h) = (board + self.s(16), self.s(4));

        // Compute visible spine geometry without decoding any art.
        let mut visible: Vec<(usize, f32, i32, i32, i32)> = Vec::with_capacity(24);
        let mut x = l;
        let stamp_min_w = 2 * (self.s(7).max(4) + 1);
        let mut thin_completed = false;
        if matches!(s, Shelf::System(_)) {
            let m = pocket_ui::media::Medium::of(&items[0].system);
            let (sk, sw) = self.spine_k(m);
            let sh = self.spine_h(m);
            for (i, item) in items.iter().enumerate().skip(first) {
                if x + sw > spine_right {
                    break;
                }
                if sw < stamp_min_w && self.completed.has(&item.path) {
                    thin_completed = true;
                }
                visible.push((i, sk, x, sw, sh));
                x += sw + gap;
            }
        } else {
            for (i, item) in items.iter().enumerate().skip(first) {
                let m = pocket_ui::media::Medium::of(&item.system);
                let (sk, sw) = self.spine_k(m);
                if x + sw > spine_right {
                    break;
                }
                let sh = self.spine_h(m);
                if sw < stamp_min_w && self.completed.has(&item.path) {
                    thin_completed = true;
                }
                visible.push((i, sk, x, sw, sh));
                x += sw + gap;
            }
        }

        let full_spines = first != prev.shelf_scroll || arrival || thin_completed;
        let mut dirty = Vec::with_capacity(6);
        let mut mark_x = None;
        self.laid_spines.clear();
        if full_spines {
            let band = (0, header_y0, self.w, board + self.s(26) - header_y0);
            self.wall(c, 0, header_y0, self.w, board + self.s(26) - header_y0);
            self.header(c, Some(&front), &name, &it.title, &meta, knows.as_deref(), right, floor);
            for &(i, sk, sx, _sw, _sh) in &visible {
                let item = &items[i];
                let (sp, pnd) = self.art.spine_deferred(&mut self.text, item, sk, self.defer);
                if pnd {
                    self.pending = true;
                }
                let lift = if i == sel { lift_by } else { 0 };
                self.laid_spines.push((sx, board - sp.h - lift, sp.w, sp.h));
                art_fx::blit(c, &sp, sx, board - sp.h - lift, if i == sel { 256 } else { 220 }, (0, self.h));
                let has_done = self.completed.has(&item.path);
                if has_done {
                    self.stamp_dot(c, sx + sp.w / 2, board - sp.h - lift + self.s(14));
                }
                if self.favourites.contains(&item.path) {
                    let sy = board - sp.h - lift + if has_done { self.s(30) } else { self.s(14) };
                    self.star_pip(c, sx + sp.w / 2, sy, sp.w);
                }
                if i == sel {
                    mark_x = Some((sx, sp.w));
                }
            }
            if let Some((mx, mw)) = mark_x {
                crate::parity::shelf_marker(c, mx, mark_y, mw, mark_h, p.select, self.is_retro());
            }
            self.board(c);
            dirty.push(band);
        } else {
            let header_rect = (0, header_y0, self.w, (spine_top_min - header_y0).max(0));
            self.wall(c, header_rect.0, header_rect.1, header_rect.2, header_rect.3);
            dirty.push(header_rect);
            if shadow_overlaps {
                let ov = (0, spine_top_min, shadow_right, shadow_bottom - spine_top_min);
                self.wall(c, ov.0, ov.1, ov.2, ov.3);
                dirty.push(ov);
            }
            for &(i, _, sx, sw, _) in &visible {
                let touched = i == prev.shelf_sel || i == sel || (shadow_overlaps && sx < shadow_right);
                if touched {
                    let sr = (sx, spine_top_min, sw, board - spine_top_min);
                    self.wall(c, sr.0, sr.1, sr.2, sr.3);
                    dirty.push(sr);
                }
            }
            self.header(c, Some(&front), &name, &it.title, &meta, knows.as_deref(), right, floor);
            for &(i, sk, sx, sw, sh) in &visible {
                let lift = if i == sel { lift_by } else { 0 };
                self.laid_spines.push((sx, board - sh - lift, sw, sh));
                if i == sel {
                    mark_x = Some((sx, sw));
                }
                let touched = i == prev.shelf_sel || i == sel || (shadow_overlaps && sx < shadow_right);
                if !touched {
                    continue;
                }
                let item = &items[i];
                let (sp, pnd) = self.art.spine_deferred(&mut self.text, item, sk, self.defer);
                if pnd {
                    self.pending = true;
                }
                art_fx::blit(c, &sp, sx, board - sp.h - lift, if i == sel { 256 } else { 220 }, (0, self.h));
                let has_done = self.completed.has(&item.path);
                if has_done {
                    self.stamp_dot(c, sx + sp.w / 2, board - sp.h - lift + self.s(14));
                }
                if self.favourites.contains(&item.path) {
                    let sy = board - sp.h - lift + if has_done { self.s(30) } else { self.s(14) };
                    self.star_pip(c, sx + sp.w / 2, sy, sp.w);
                }
            }
            let board_rect = (0, board, self.w, self.s(26));
            self.wall(c, board_rect.0, board_rect.1, board_rect.2, board_rect.3);
            if let Some((mx, mw)) = mark_x {
                crate::parity::shelf_marker(c, mx, mark_y, mw, mark_h, p.select, self.is_retro());
            }
            self.board(c);
            dirty.push(board_rect);
        }

        if starred != prev.shelf_starred {
            let hints_rect = (0, self.s(486), self.w, self.h - self.s(486));
            self.wall(c, hints_rect.0, hints_rect.1, hints_rect.2, hints_rect.3);
            let keys = self.shelf_hint_list(s, starred);
            self.hints(c, &keys);
            dirty.push(hints_rect);
        }

        let mut next = prev.clone();
        next.pending = self.pending;
        next.shelf_sel = sel;
        next.shelf_scroll = first;
        next.shelf_starred = starred;
        next.shelf_completed = completed;
        next.shelf_front_w = fw;
        next.shelf_front_h = fh;
        self.last_snap = Some(next);
        Some(dirty)
    }

    fn paint_shelf(&mut self, c: &mut Canvas, s: Shelf) {
        self.drain_preload();
        let p = self.pal();
        let items = self.items(s);
        let name = self.shelf_name(s);
        let (l, board) = (self.s(LEFT), self.board_y());
        let right = self.w - self.s(28);
        if items.is_empty() {
            if self.shelf_filter != crate::parity::ShelfFilter::All {
                self.draw_filter_pill(c, 0);
                let floor = self.floor_over(0, 0);
                self.header(c, None, &name, &t(self.shelf_filter.label()), &t(self.shelf_filter.empty_hint()), None, right, floor);
                self.board(c);
                self.hints(c, &[("↑/↓", t("Filter")), ("B", t("Back"))]);
                return;
            }
            let how = match s {
                Shelf::Favourites => t("Star a game with Y to put it on Favourites"),
                Shelf::Recent | Shelf::Continue => t("Play a game and it waits here for you"),
                _ if self.space.on() => t("Every game stands on the shelf"),
                _ => String::new(),
            };
            let floor = self.floor_over(0, 0);
            self.header(c, None, &name, &t("Nothing here yet"), &how, None, right, floor);
            self.board(c);
            self.hints(c, &[("B", t("Back"))]);
            return;
        }
        self.draw_filter_pill(c, items.len());
        let at = slot(s);
        let sel = self.sel[at].min(items.len() - 1);
        let it = &items[sel];
        let k = self.k_front(it, self.sf(HEADER_FRONT_H));
        let front = self.header_front(it, k);
        let starred = self.favourites.contains(&it.path);
        let meta = self.shelf_meta(s, it, front.w, right, sel, items.len());
        let knows = self.shelf_knows_line(it);
        // The header ends above the tallest case of the shelf, lifted as the chosen one is: the same lines for every
        // game of the shelf, and none of them under a case.
        let tallest = self.shelf_tallest_h(s, &items);
        let floor = self.floor_over(tallest, self.s(LIFT));
        self.header(c, Some(&front), &name, &it.title, &meta, knows.as_deref(), right, floor);

        // The spines, from the first shown; the row scrolls so the chosen one keeps two neighbours in view.
        let right = self.w - l;
        let gap = self.s(SPINE_GAP);
        let first = self.shelf_first(s, &items, sel, l, right, gap);
        let (lift_by, mark_y, mark_h) = (self.s(LIFT), board + self.s(16), self.s(4));
        let mut x = l;
        self.laid_spines.clear();
        let sys_k = matches!(s, Shelf::System(_)).then(|| self.spine_k(pocket_ui::media::Medium::of(&items[0].system)).0);
        let poses = if self.settings.lived_in {
            let paths: Vec<&Path> = items.iter().map(|it| it.path.as_path()).collect();
            Some(crate::parity::lived_plan(&paths))
        } else {
            None
        };
        for (i, item) in items.iter().enumerate().skip(first) {
            let pose = poses.as_ref().map(|v| v[i]).unwrap_or_default();
            if i > first && pose.extra_gap > 0 {
                x += self.s(pose.extra_gap);
            }
            let sk = sys_k.unwrap_or_else(|| self.spine_k(pocket_ui::media::Medium::of(&item.system)).0);
            let lean = if i == sel { 0 } else { pose.lean_deg };
            let (sp, pnd) = self.art.spine_posed(&mut self.text, item, sk, lean, self.defer);
            if pnd {
                self.pending = true;
            }
            if x + sp.w > right {
                break;
            }
            let lift = if i == sel { lift_by } else { 0 };
            let depth_y = if i == sel || lean != 0 {
                0
            } else if pose.back {
                -self.s(2)
            } else if pose.forward {
                self.s(2)
            } else {
                0
            };
            let top_y = board - sp.h - lift + depth_y;
            self.laid_spines.push((x, top_y, sp.w, sp.h));
            #[cfg(test)]
            if self.hide_spines {
                x += sp.w + gap;
                continue;
            }
            let alpha = if i == sel { 256 } else if pose.back { 190 } else { 220 };
            art_fx::blit(c, &sp, x, top_y, alpha, (0, self.h));
            let has_done = self.completed.has(&item.path);
            if has_done {
                self.stamp_dot(c, x + sp.w / 2, top_y + self.s(14));
            }
            if self.favourites.contains(&item.path) {
                let sy = top_y + if has_done { self.s(30) } else { self.s(14) };
                self.star_pip(c, x + sp.w / 2, sy, sp.w);
            }
            if i == sel {
                crate::parity::shelf_marker(c, x, mark_y, sp.w, mark_h, p.select, self.is_retro());
            }
            x += sp.w + gap;
        }
        self.board(c);
        let keys = self.shelf_hint_list(s, starred);
        self.hints(c, &keys);
    }

    fn shelf_hint_list(&self, s: Shelf, starred: bool) -> Vec<(&'static str, String)> {
        let mut keys = vec![("A", t("Play")), ("X", t("Card")), ("Y", if starred { t("Unstar") } else { t("Star") })];
        if self.space.on() && matches!(s, Shelf::System(_)) {
            keys.push(("SELECT", t("Into the crate")));
        }
        keys.push(("L/R", t("Jump")));
        keys.push(("B", t("Back")));
        keys
    }

    /// The crate's box `w` wide at scale `k`: its picture's sides (flaps, corners) as they are, the middle stretched.
    #[cfg(feature = "shelf-space")]
    fn crate_pic(&mut self, w: i32, k: f32) -> Rc<Pic> {
        let key = (w, k.to_bits());
        if let Some((_, p)) = self.crate_pics.iter().find(|(kk, _)| *kk == key) {
            return p.clone();
        }
        use pocket_ui::crate_scene::{ART_SIDE, ART_TAPE};
        let art = crate_art();
        let src = pocket_ui::media::rescaled(&art, k);
        let r = |v: i32| (v as f32 * k).round() as i32;
        let side = r(ART_SIDE).min(w / 2);
        let (t0, t1) = (r(ART_TAPE.0), r(ART_TAPE.1));
        // The flaps and corners as they are, the packing tape as wide as it is, in the middle; the plain cardboard
        // between them stretched (it is one colour with a little grain).
        let tl = (w - (t1 - t0)) / 2;
        let span = |x: i32, from: i32, to: i32, a: i32, b: i32| a + ((x - from) * (b - a).max(1) / (to - from).max(1)).min((b - a - 1).max(0));
        let mut out = Pic::new(w, src.h, 0);
        for y in 0..src.h {
            for x in 0..w {
                let sx = if x < side {
                    x
                } else if x >= w - side {
                    src.w - (w - x)
                } else if x >= tl && x < tl + (t1 - t0) {
                    t0 + (x - tl)
                } else if x < tl {
                    span(x, side, tl, side, t0)
                } else {
                    span(x, tl + (t1 - t0), w - side, t1, src.w - side)
                };
                out.px[(y * w + x) as usize] = src.px[(y * src.w + sx.clamp(0, src.w - 1)) as usize];
            }
        }
        let p = Rc::new(out);
        self.crate_pics.truncate(7);
        self.crate_pics.insert(0, (key, p.clone()));
        p
    }

    /// The crate (Shelf space on): the games not on the shelf in cardboard boxes on the floor, one or more per system,
    /// their spines standing on the box's floor and up out of it, the box's front over their feet.
    #[cfg(feature = "shelf-space")]
    fn paint_crate(&mut self, c: &mut Canvas) {
        let p = self.pal();
        let items = self.items(Shelf::Crate);
        let name = t("Crate");
        let (l, floor_y) = (self.s(LEFT), self.s(FLOOR_Y));
        let right = self.w - self.s(28);
        if items.is_empty() {
            let floor = self.s(FLOOR_Y) - self.s(CLEAR);
            self.header(c, None, &name, &t("The crate is empty"), &t("Every game stands on the shelf"), None, right, floor);
            self.hints(c, &[("B", t("Back"))]);
            return;
        }
        let at = slot(Shelf::Crate);
        let sel = self.sel[at].min(items.len() - 1);
        let it = items[sel].clone();
        let k = self.k_front(&it, self.sf(HEADER_FRONT_H));
        let front = self.header_front(&it, k);
        let extra = format!(" {}/{} · {}", sel + 1, items.len(), words::free_places(self.space.free()));
        let meta = self.game_meta(&it.path, front.w, right, &extra);
        let laid = self.crate_layout(&items);
        // The header ends above the tallest case held up out of the highest box floor.
        let tallest = self.shelf_tallest_h(Shelf::Crate, &items);
        let box_floor = laid.crates.iter().map(|cr| floor_y - pocket_ui::crate_scene::inner_floor(box_k(cr.k))).min().unwrap_or(floor_y);
        let floor = box_floor - tallest - 2 * self.s(LIFT) - self.s(CLEAR);
        self.header(c, Some(&front), &name, &it.title, &meta, None, right, floor);
        // Scrolled so the chosen case has room beside it.
        let view = self.w - 2 * l;
        let x_sel = laid.x[sel];
        let off = (x_sel - view / 2).clamp(0, (laid.len - view).max(0));
        for cr in &laid.crates {
            let (bx, bw) = (l + cr.x - off, cr.w);
            if bx > self.w || bx + bw < 0 {
                continue;
            }
            let bk = box_k(cr.k);
            let pic = self.crate_pic(bw, bk);
            let top = floor_y - pic.h;
            let rim = top + (pocket_ui::crate_scene::ART_RIM as f32 * bk).round() as i32;
            art_fx::soft_shadow(c, bx + self.s(6), floor_y - self.s(10), bw - self.s(12), self.s(10), self.s(8), 0.5, (0, self.h));
            // Its back and inside, then the cases on its floor, then its front over their feet.
            art_fx::blit(c, &pic, bx, top, 230, (top, rim));
            let floor = floor_y - pocket_ui::crate_scene::inner_floor(bk);
            for i in cr.cases.clone() {
                let k = self.spine_k(pocket_ui::media::Medium::of(&items[i].system)).0;
                let (sp, pnd) = self.art.spine_deferred(&mut self.text, &items[i], k, self.defer);
                if pnd {
                    self.pending = true;
                }
                // The chosen one is lifted a little in its box, as on the shelf (held, not standing).
                let lift = if i == sel { 2 * self.s(LIFT) } else { 0 };
                let x = l + laid.x[i] - off;
                art_fx::blit(c, &sp, x, floor - sp.h - lift, if i == sel { 256 } else { 210 }, (0, self.h));
            }
            art_fx::blit(c, &pic, bx, top, 256, (rim, self.h));
        }
        // The chosen case is held up out of its box: its mark under the boxes.
        let x = l + x_sel - off;
        let w = self.spine_k(pocket_ui::media::Medium::of(&it.system)).1;
        c.rect(x, floor_y + self.s(6), w, self.s(4), p.select);
        self.hints(c, &[("A", t("Play")), ("X", t("Card")), ("SELECT", t("Onto the shelf")), ("B", t("Back"))]);
    }

    /// Where the crate's boxes and cases are along its row (`crate_scene::lay`): one group per system, in order.
    #[cfg(feature = "shelf-space")]
    pub fn crate_layout(&mut self, items: &[Item]) -> pocket_ui::crate_scene::Laid {
        let mut groups: Vec<usize> = Vec::new();
        let mut last: Option<&str> = None;
        for it in items {
            if last == Some(it.system.as_str()) {
                *groups.last_mut().unwrap() += 1;
            } else {
                groups.push(1);
                last = Some(it.system.as_str());
            }
        }
        // Every case of a kind has the same spine: its size worked out once per kind, never by painting each game's.
        let cases: Vec<pocket_ui::crate_scene::Case> = items
            .iter()
            .map(|it| {
                let m = pocket_ui::media::Medium::of(&it.system);
                let w = self.spine_k(m).1;
                let h = self.spine_h(m);
                pocket_ui::crate_scene::Case { w: w + 2, h }
            })
            .collect();
        pocket_ui::crate_scene::lay(&groups, &cases, self.k, self.s(10))
    }

    /// Real scanned retail box back (`box-2D-back`): loaded on-demand, fitted aspect-preserving into the full
    /// screen above the hint bar inside a crisp case frame (outer outline, case-coloured rim, subtle seam), cached
    /// only in `back_cache` while `Screen::Back` is open and dropped immediately on exit (0 bytes permanent RAM).
    fn real_back_of(&mut self, it: &Item, back_art: &Path) -> Option<Rc<Pic>> {
        let p = self.pal();
        let top = self.s(44);
        let bottom = self.s(472);
        let max_w = (self.w - 2 * self.s(LEFT)).max(64);
        let max_h = (bottom - top).max(64);
        let lang = self.settings.lang.unwrap_or(self.auto_lang);
        let key = BackKey {
            path: it.path.clone(),
            back_art: Some(back_art.to_path_buf()),
            w: max_w,
            h: max_h,
            void: p.void,
            style: self.settings.style,
            text_size: self.settings.text_size,
            lang,
            sealed: it.sealed,
            knows: None,
            marks: Vec::new(),
            played: String::new(),
        };
        if let Some((k, pic)) = &self.back_cache {
            if *k == key {
                return Some(pic.clone());
            }
        }
        let img = crate::coverload::load_with_max(back_art, 780)?;
        if img.w == 0 || img.h == 0 {
            return None;
        }
        let outline = self.s(3).max(2);
        let rim = self.s(5).max(3);
        let pad = outline + rim;
        let inner_max_w = (max_w - 2 * pad).max(16);
        let inner_max_h = (max_h - 2 * pad).max(16);
        let (iw, ih) = img.fit(inner_max_w, inner_max_h);
        let (iw, ih) = (iw.max(1), ih.max(1));
        let (bw, bh) = (iw + 2 * pad, ih + 2 * pad);

        let m = pocket_ui::media::Medium::of(&it.system);
        let look = self.art.look(it, m);
        let rim_col = if m.is_cardboard() { mix(look.color, 0x0d0a08, 105) } else { mix(look.color, 0x0d0a08, 150) };
        let hi_col = mix(rim_col, 0xffffff, 38);
        let seam_col = 0x16110e;

        let mut buf = vec![rim_col; (bw * bh) as usize];
        {
            let mut c = Canvas::new(&mut buf, bw as u32, bh as u32);
            // Subtle case bevel highlight along top and left inside the outer outline.
            c.rect(outline, outline, bw - 2 * outline, 1, hi_col);
            c.rect(outline, outline, 1, bh - 2 * outline, hi_col);
            // Dark inner seam framing the printed sleeve/box art.
            c.frame(pad - 1, pad - 1, iw + 2, ih + 2, 1, seam_col);
            // Outer dark outline matching the case front.
            c.frame(0, 0, bw, bh, outline, 0x0d0a08);
        }

        // Scale cleanly: 1:1 when exact, box-averaged when downscaling, NEON bilinear when upscaling.
        if img.w as i32 == iw && img.h as i32 == ih {
            for y in 0..ih {
                let src = &img.px[(y * iw) as usize..((y + 1) * iw) as usize];
                let dst = &mut buf[((pad + y) * bw + pad) as usize..][..iw as usize];
                dst.copy_from_slice(src);
            }
        } else if img.w as i32 >= iw && img.h as i32 >= ih {
            let scaled = img.resized(iw, ih);
            drop(img);
            for y in 0..ih {
                let src = &scaled.px[(y * iw) as usize..((y + 1) * iw) as usize];
                let dst = &mut buf[((pad + y) * bw + pad) as usize..][..iw as usize];
                dst.copy_from_slice(src);
            }
        } else {
            let src_pic = Pic::of(img.w as i32, img.h as i32, img.px.into_iter().map(|px| px | 0xff00_0000).collect());
            let scaled = src_pic.scaled_smooth(iw, ih);
            drop(src_pic);
            for y in 0..ih {
                let src = &scaled.px[(y * iw) as usize..((y + 1) * iw) as usize];
                let dst = &mut buf[((pad + y) * bw + pad) as usize..][..iw as usize];
                for (d, &s) in dst.iter_mut().zip(src) {
                    *d = s & 0x00ff_ffff;
                }
            }
        }

        let mut pic = Pic::of(bw, bh, buf.into_iter().map(|px| px | 0xff00_0000).collect());
        if !m.is_cardboard() {
            art_fx::sheen(&mut pic, 12);
        }
        if it.sealed {
            let unit = pocket_ui::media::shelf_scale() * self.k_front(it, self.sf(CARD_FRONT_H));
            pocket_ui::shrink_wrap::wrap(&mut pic, unit, seed(&it.path), pocket_ui::shrink_wrap::Glare::Back);
        }
        let pic = Rc::new(pic);
        self.back_cache = Some((key, pic.clone()));
        Some(pic)
    }

    /// The retail back of a case: its colour, coloured top cap, and a warm cream paper label with title, compact
    /// facts (`1995 · RPG · Square`), framed in-game screenshot, wrapped synopsis, and play/save footer. All metadata
    /// and screenshots are read on-demand only here and dropped immediately when leaving `Screen::Back` (0 bytes RAM
    /// during shelf scrolling).
    fn back_of(&mut self, it: &Item, w: i32, h: i32) -> Rc<Pic> {
        let p = self.pal();
        let knows = self.knows_line(it);
        let marks = if knows.is_some() { self.knows.as_ref().map(|k| k.marks(&it.path)).unwrap_or_default() } else { Vec::new() };
        let played = self.played(&it.path);
        let lang = self.settings.lang.unwrap_or(self.auto_lang);
        let key = BackKey {
            path: it.path.clone(),
            back_art: None,
            w,
            h,
            void: p.void,
            style: self.settings.style,
            text_size: self.settings.text_size,
            lang,
            sealed: it.sealed,
            knows: knows.clone(),
            marks: marks.clone(),
            played: played.clone(),
        };
        if let Some((k, pic)) = &self.back_cache {
            if *k == key {
                return pic.clone();
            }
        }
        let m = pocket_ui::media::Medium::of(&it.system);
        let look = self.art.look(it, m);
        let meta = crate::meta::load(&self.data_dir, &it.system, &it.path, lang.code());
        let state_shot = self.where_left(&it.path);
        let shot_path = crate::meta::shot_for(
            &self.data_dir,
            &it.system,
            &it.path,
            it.cover.as_deref(),
            meta.shot.as_deref(),
            state_shot.as_deref(),
        );
        let has_rich = !meta.is_empty() || shot_path.is_some();

        let (edge, cap) = (self.s(3), self.s(26));
        let (lx, ly) = (self.s(14), self.s(38));
        let (lw, lh) = (w - 2 * lx, h - self.s(52));
        let pad = self.s(10);
        let inner_x = lx + pad;
        let inner_w = (lw - 2 * pad).max(16);
        let bottom = ly + lh - self.s(7);
        let rule_col = mix(p.label_dust, p.label, 180);
        let knows_col = mix(p.amber, 0x0d0a08, 125);
        let mut buf = vec![mix(look.color, 0x000000, 200); (w * h) as usize];
        {
            let mut c = Canvas::new(&mut buf, w as u32, h as u32);
            c.frame(0, 0, w, h, edge, 0x0d0a08);
            c.rect(edge, edge, w - 2 * edge, cap, look.band);
            c.rect(lx, ly, lw, lh, p.label);
            c.frame(lx, ly, lw, lh, 1, rule_col);

            if !has_rich {
                // Honest fallback when no metadata or screenshot is cached yet.
                let (title, title_line, body, line) = (self.px(26), self.s(30), self.px(19), self.s(25));
                let mut y = ly + self.s(30);
                for l in self.text.wrap_at_most(Face::Title, title, &it.title, inner_w, 2) {
                    self.text.draw(&mut c, Face::Title, title, inner_x, y, p.ink, &l);
                    y += title_line;
                }
                y += self.s(6);
                let size = std::fs::metadata(&it.path).map(|m| m.len()).unwrap_or(0);
                let mut lines = vec![crate::library::full_name(&it.system), played];
                let knows_at = lines.len();
                lines.extend(knows);
                lines.push(it.path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string());
                lines.push(format!("{} KB", size.div_ceil(1024)));
                for (i, l) in lines.iter().enumerate().filter(|(_, l)| !l.is_empty()) {
                    // The progress icons stand on a row of their own right above the save's line.
                    if i == knows_at && !marks.is_empty() && y + line <= bottom {
                        self.paint_marks(&mut c, &marks, inner_x, y, body, inner_w, p.ink);
                        y += line;
                    }
                    for l in pocket_ui::case_knows_read::lines(&mut self.text, Face::Body, body, l, inner_w).into_iter().take(2) {
                        if y > bottom {
                            break;
                        }
                        self.text.draw(&mut c, Face::Body, body, inner_x, y, p.label_dust, &l);
                        y += line;
                    }
                    if y > bottom {
                        break;
                    }
                }
            } else {
                // Rich retail back: Title + compact facts line, framed screenshot, wrapped synopsis, play/save footer.
                let wide_box = lw * 10 >= lh * 13;
                let title_px = self.px(21);
                let title_up = self.ink_up(Face::Title, title_px);
                let title_down = self.ink_down(Face::Title, title_px);
                let title_line = (title_up + title_down + self.s(4)).max(self.s(23));
                let small_px = if self.settings.style == crate::settings::Style::Retro { self.px(14) } else { self.px(16) };
                let small_up = self.ink_up(Face::Body, small_px);
                let small_down = self.ink_down(Face::Body, small_px);
                let small_line = (small_up + small_down + self.s(2)).clamp(self.s(18), self.s(21));

                let mut y = ly + self.s(6) + title_up;
                let title_max = if wide_box { 1 } else { 2 };
                let title_lines = self.text.wrap_at_most(Face::Title, title_px, &it.title, inner_w, title_max);
                for l in &title_lines {
                    self.text.draw(&mut c, Face::Title, title_px, inner_x, y, p.ink, l);
                    y += title_line;
                }
                // Build compact facts line by dropping trailing fields cleanly before falling back to ellipsis.
                let mut fact_parts = meta.fact_parts();
                let facts_fit = if fact_parts.is_empty() {
                    self.text.fit(Face::Body, small_px, &crate::library::full_name(&it.system), inner_w)
                } else {
                    while fact_parts.len() > 1 && self.text.width(Face::Body, small_px, &fact_parts.join(" · ")) > inner_w {
                        fact_parts.pop();
                    }
                    self.text.fit(Face::Body, small_px, &fact_parts.join(" · "), inner_w)
                };
                let facts_y = y - title_line + title_down + self.s(4) + small_up;
                self.text.draw(&mut c, Face::Body, small_px, inner_x, facts_y, p.label_dust, &facts_fit);
                let rule_y = facts_y + small_down + self.s(5);
                c.rect(inner_x, rule_y, inner_w, 1, rule_col);
                y = rule_y + self.s(7);

                // Reserve crisp bottom footer for save progress (`case_knows`) and/or play time.
                let footer_knows = knows.as_deref().map(|k| pocket_ui::case_knows_read::fit(&mut self.text, Face::Body, small_px, k, inner_w));
                let footer_played = (!played.is_empty()).then(|| self.text.fit(Face::Body, small_px, &played, inner_w));
                let show_both = footer_knows.is_some() && footer_played.is_some() && lh >= self.s(250);
                let show_marks = footer_knows.is_some() && !marks.is_empty();
                let footer_lines = if show_both { 2 } else if footer_knows.is_some() || footer_played.is_some() { 1 } else { 0 } + i32::from(show_marks);
                let footer_h = if footer_lines > 0 { footer_lines * small_line + self.s(9) } else { 0 };
                let body_bottom = (bottom - footer_h).max(y);
                let avail_h = (body_bottom - y).max(0);
                let frame = self.s(3).max(2);
                let shadow_col = mix(p.label, 0x0d0a08, 45);

                if wide_box && shot_path.is_some() && !meta.synopsis.is_empty() && avail_h >= self.s(56) {
                    // Wide retail box (SNES/N64): framed screenshot on the left, wrapped synopsis cleanly beside it.
                    let shot_w = (inner_w * 46 / 100).max(self.s(96));
                    let shot_h = avail_h.min(self.s(110));
                    let shot = shot_path.as_deref().and_then(|sp| load_shot(sp, shot_w, shot_h, frame, 0x0d0a08));
                    let (tx, tw) = if let Some(pic) = shot {
                        let sy = y + ((avail_h - pic.h).max(0) / 3);
                        c.rect(inner_x + 2, sy + 2, pic.w, pic.h, shadow_col);
                        art_fx::blit(&mut c, &pic, inner_x, sy, 256, (0, h));
                        let gap = self.s(9);
                        (inner_x + pic.w + gap, (inner_w - pic.w - gap).max(40))
                    } else {
                        (inner_x, inner_w)
                    };
                    let max_lines = ((avail_h + self.s(2)) / small_line).max(1) as usize;
                    let mut ty = y + small_up + self.s(1);
                    for l in self.text.wrap_at_most(Face::Body, small_px, &meta.synopsis, tw, max_lines) {
                        if ty + small_down > body_bottom {
                            break;
                        }
                        self.text.draw(&mut c, Face::Body, small_px, tx, ty, p.ink, &l);
                        ty += small_line;
                    }
                } else {
                    // Square or tall retail box (GBA/GB/GBC/PSX/NES/MD): stacked screenshot + wrapped synopsis.
                    if let Some(sp) = shot_path.as_deref() {
                        let shot_max_h = if meta.synopsis.is_empty() {
                            (avail_h * 68 / 100).clamp(self.s(56), self.s(132))
                        } else {
                            (avail_h * 48 / 100).clamp(self.s(52), self.s(106))
                        };
                        if shot_max_h >= self.s(44) {
                            if let Some(pic) = load_shot(sp, inner_w, shot_max_h, frame, 0x0d0a08) {
                                let sx = inner_x + (inner_w - pic.w) / 2;
                                c.rect(sx + 2, y + 2, pic.w, pic.h, shadow_col);
                                art_fx::blit(&mut c, &pic, sx, y, 256, (0, h));
                                y += pic.h + self.s(8);
                            }
                        }
                    }
                    let rem_h = (body_bottom - y).max(0);
                    if !meta.synopsis.is_empty() && rem_h >= small_up + small_down {
                        let max_lines = ((rem_h + self.s(2)) / small_line).max(1) as usize;
                        let mut ty = y + small_up + self.s(1);
                        for l in self.text.wrap_at_most(Face::Body, small_px, &meta.synopsis, inner_w, max_lines) {
                            if ty + small_down > body_bottom {
                                break;
                            }
                            self.text.draw(&mut c, Face::Body, small_px, inner_x, ty, p.ink, &l);
                            ty += small_line;
                        }
                    } else if meta.synopsis.is_empty() && rem_h >= small_up + small_down {
                        let size = std::fs::metadata(&it.path).map(|m| m.len()).unwrap_or(0);
                        let info = format!("{} · {} KB", it.path.file_name().and_then(|n| n.to_str()).unwrap_or(""), size.div_ceil(1024));
                        let fitted = self.text.fit(Face::Body, small_px, &info, inner_w);
                        self.text.draw(&mut c, Face::Body, small_px, inner_x, y + small_up + self.s(2), p.label_dust, &fitted);
                    }
                }

                if footer_lines > 0 {
                    c.rect(inner_x, body_bottom + self.s(2), inner_w, 1, rule_col);
                    let mut fy = body_bottom + self.s(6) + small_up;
                    if show_marks {
                        self.paint_marks(&mut c, &marks, inner_x, fy, small_px, inner_w, p.ink);
                        fy += small_line;
                    }
                    if let Some(k) = &footer_knows {
                        self.text.draw(&mut c, Face::Body, small_px, inner_x, fy, knows_col, k);
                        if show_both {
                            fy += small_line;
                            if let Some(pl) = &footer_played {
                                self.text.draw(&mut c, Face::Body, small_px, inner_x, fy, p.label_dust, pl);
                            }
                        }
                    } else if let Some(pl) = &footer_played {
                        self.text.draw(&mut c, Face::Body, small_px, inner_x, fy, p.label_dust, pl);
                    }
                }
            }
        }
        let mut pic = Pic::of(w, h, buf.into_iter().map(|px| px | 0xff00_0000).collect());
        if it.sealed {
            let unit = pocket_ui::media::shelf_scale() * self.k_front(it, self.sf(CARD_FRONT_H));
            pocket_ui::shrink_wrap::wrap(&mut pic, unit, seed(&it.path), pocket_ui::shrink_wrap::Glare::Back);
        }
        let pic = Rc::new(pic);
        self.back_cache = Some((key, pic.clone()));
        pic
    }

    /// The small progress icons in a row (`knows::marks`): each a crisp pixel picture at a whole multiple of its 8 x 8
    /// grid, its bottom on the text's baseline `base`, then its number in the body face at `px`. Marks that would pass
    /// `max_w` are left out whole. Returns the width used.
    fn paint_marks(&mut self, c: &mut Canvas, marks: &[crate::knows::Mark], x: i32, base: i32, px: u32, max_w: i32, ink: u32) -> i32 {
        let up = self.ink_up(Face::Body, px).max(6);
        let u = ((up as f32 / 7.0).round() as i32).max(1);
        let (icon, gap, after) = (8 * u, (u * 2).max(self.s(3)), self.s(12));
        let mut cx = x;
        for m in marks {
            let tw = self.text.width_plain(Face::Body, px, &m.text);
            if cx + icon + gap + tw - x > max_w {
                break;
            }
            paint_icon(c, m.icon, cx, base - 7 * u, u, ink);
            self.text.draw(c, Face::Body, px, cx + icon + gap, base, ink, &m.text);
            cx += icon + gap + tw + after;
        }
        (cx - after - x).max(0)
    }

    /// Allium's picture of the screen at the game's last saved state (its in-game menu takes one with every save), made
    /// small for the card; None when there is none.
    fn state_shot(&mut self, rom: &Path) -> Option<Rc<Pic>> {
        let shot = self.where_left(rom)?;
        if let Some((p, pic)) = &self.shot {
            if *p == shot {
                return pic.clone();
            }
        }
        let pic = load_shot(&shot, self.s(SHOT_BOX.0), self.s(SHOT_BOX.1), 0, 0).map(Rc::new);
        self.shot = Some((shot, pic.clone()));
        pic
    }

    /// A system screenshot must be associated with the game, never another
    /// core's newest numbered slot.
    fn where_left(&self, rom: &Path) -> Option<PathBuf> {
        let shot = self.row(rom)?.screenshot?;
        Some(match (&self.sd, shot.strip_prefix("/mnt/SDCARD")) {
            (Some(sd), Ok(rest)) => sd.join(rest),
            _ => shot,
        })
    }

    /// Home's Continue picture: the screen where the game was left, as tall as the header's case, in a dark frame
    /// (a small screen); None: no state picture (the case then).
    fn continue_pic(&mut self, rom: &Path) -> Option<Rc<Pic>> {
        if let Some((p, pic)) = &self.continue_shot {
            if p == rom {
                return pic.clone();
            }
        }
        // The picture held for the game chosen before goes first: one picture in memory, never two while the next is read.
        self.continue_shot = None;
        #[cfg(test)]
        {
            self.continue_loads += 1;
            let held = self.continue_shot.as_ref().is_some_and(|(_, p)| p.is_some()) as u32;
            self.continue_peak = self.continue_peak.max(held + 1);
        }
        let Some(sd) = self.sd.clone() else {
            self.continue_shot = Some((rom.to_owned(), None));
            return None;
        };
        let frame = self.s(5).max(3);
        let (w, h) = (self.s(CONTINUE_SHOT_BOX.0), self.s(CONTINUE_SHOT_BOX.1));
        let pic = if self.settings.builtin_player {
            // Only this game's scene, only its picture (`Cards::scene_picture`): no other card's, no game file read whole.
            crate::cards::Cards::scene_picture(&self.data_dir, &sd, rom).map(|raw| {
                let mut pic = Pic::new(w, h, 0xff0d0a08);
                for y in frame..h - frame {
                    for x in frame..w - frame {
                        pic.px[(y * w + x) as usize] = crate::cards::pixel(
                            &raw,
                            ((x - frame) * 128 / (w - 2 * frame)) as usize,
                            ((y - frame) * 96 / (h - 2 * frame)) as usize,
                        );
                    }
                }
                Rc::new(pic)
            })
        } else {
            self.where_left(rom)
                .or_else(|| crate::shots::system_shot(&sd, &self.data_dir, rom))
                .and_then(|p| load_shot(&p, w, h, frame, 0x0d0a08))
                .map(Rc::new)
        };
        self.continue_shot = Some((rom.to_owned(), pic.clone()));
        pic
    }

    /// A die (Just Play's mark) centred at (`cx`, `cy`): five pips on a dark face.
    fn die(&self, c: &mut Canvas, cx: i32, cy: i32) {
        let d = self.s(20);
        let (x, y) = (cx - d / 2, cy - d / 2);
        c.round_rect(x, y, d, d, self.s(4).max(2), 0x2a1d16);
        let pip = self.s(4).max(2);
        let q = d / 4;
        for (px, py) in [(q, q), (3 * q, q), (2 * q, 2 * q), (q, 3 * q), (3 * q, 3 * q)] {
            c.rect(x + px - pip / 2, y + py - pip / 2, pip, pip, 0xf3e6cf);
        }
    }

    /// Search's book: a magnifier on its cap, centred at `(cx, cy)`.
    fn magnifier(&self, c: &mut Canvas, cx: i32, cy: i32) {
        let (d, ring) = (self.s(14), self.s(3).max(2));
        let (x, y) = (cx - d / 2 - self.s(2), cy - d / 2 - self.s(2));
        c.round_rect(x, y, d, d, d / 2, 0x2a1d16);
        c.round_rect(x + ring, y + ring, d - 2 * ring, d - 2 * ring, (d - 2 * ring) / 2, 0xf3e6cf);
        for i in 0..self.s(6).max(3) {
            c.rect(x + d - ring + i, y + d - ring + i, ring, ring, 0x2a1d16);
        }
    }

    /// Where the card's front stands.
    fn card_front_at(&self) -> (i32, i32) {
        (self.s(LEFT) + self.s(12), self.s(CARD_FRONT_Y))
    }

    fn card_docs_len(&mut self, it: &Item, in_insert: bool) -> usize {
        match &self.docs_cache {
            Some((p, v)) if *p == it.path => v.len(),
            _ if in_insert => 0,
            _ => {
                let v = self.docs_of(it);
                let n = v.len();
                self.docs_cache = Some((it.path.clone(), v));
                n
            }
        }
    }

    fn card_hint_list(&self, s: Shelf, it: &Item, turned: bool, docs_len: usize) -> Vec<(&'static str, String)> {
        let starred = self.favourites.contains(&it.path);
        let done = self.completed.has(&it.path);
        let mut keys = vec![
            ("A", t("Play")),
            ("X", if turned { t("Front") } else { t("Turn") }),
            ("Y", if starred { t("Unstar") } else { t("Star") }),
            ("R", if done { t("Not completed") } else { t("Completed") }),
            ("START", t("Stickers")),
        ];
        if docs_len > 0 {
            keys.insert(3, ("L", t("Read")));
        }
        // Saves & check: first on the back, where the save is told; on the front after the others (the bar drops the
        // keys before B first when it is too narrow).
        if turned {
            keys.insert(2, ("↓", t("Saves")));
        } else {
            // Where was I: the line for next time, right after the star (the bar keeps it on the narrow screen).
            keys.insert(3, ("↑", t("Note")));
            keys.push(("↓", t("Saves")));
        }
        if s == Shelf::JustPlay {
            keys.insert(1, ("→", t("Another")));
        }
        if self.space.on() && !matches!(s, Shelf::Continue | Shelf::JustPlay | Shelf::Recent | Shelf::Favourites | Shelf::Found) {
            keys.push(("SELECT", if s == Shelf::Crate { t("Onto the shelf") } else { t("Into the crate") }));
        }
        keys.push(("B", t("Back")));
        keys
    }

    fn card_hints(&mut self, c: &mut Canvas, s: Shelf, it: &Item, turned: bool, docs_len: usize) {
        let keys = self.card_hint_list(s, it, turned, docs_len);
        self.hints(c, &keys);
    }

    /// The game card; `turn`: `None` the case's front, `Some(_)` its back (the turn's frames are `paint_turn`'s).
    fn paint_card(&mut self, c: &mut Canvas, s: Shelf, turn: Option<u8>) {
        self.paint_card_as(c, s, turn.is_some(), true, turn.is_some());
    }

    /// The card with the case's back (`back`) or front; `face`: the case drawn (false: the page without it, the
    /// turn's backdrop); `hints_back`: the button hints of the back.
    fn paint_card_as(&mut self, c: &mut Canvas, s: Shelf, back: bool, face: bool, hints_back: bool) {
        let p = self.pal();
        let Some(it) = self.selected(s) else {
            self.screen = Screen::Shelf(s);
            self.back_cache = None;
            return self.paint_shelf(c, s);
        };
        let in_insert = matches!(self.screen, Screen::Insert(_));
        let docs_len = self.card_docs_len(&it, in_insert);
        // When a real scanned `box-2D-back` exists, show it full-screen in its case frame with clean hint bar below
        // and no text overlaid on top; if missing or unreadable, fall through to the generated retail back layout.
        if back {
            if let Some((pic, bx, by, true)) = self.card_face(s, true) {
                if face {
                    art_fx::soft_shadow(c, bx + self.s(8), by + self.s(8), pic.w, pic.h, self.s(14), 0.6, (0, self.h));
                    art_fx::blit(c, &pic, bx, by, 256, (0, self.h));
                }
                self.card_hints(c, s, &it, hints_back, docs_len);
                return;
            }
        }
        let k = self.k_front(&it, self.sf(CARD_FRONT_H));
        let front = self.art.front(&mut self.text, &it, k);
        let (fx, fy) = self.card_front_at();
        if face {
            art_fx::soft_shadow(c, fx + self.s(8), fy + self.s(8), front.w, front.h, self.s(14), 0.6, (0, self.h));
            if back {
                let back = self.back_of(&it, front.w, front.h);
                art_fx::blit(c, &back, fx, fy, 256, (0, self.h));
            } else {
                art_fx::blit(c, &front, fx, fy, 256, (0, self.h));
                if !in_insert && crate::guides::pin_path(&self.data_dir, &it.path).is_file() {
                    let side = self.s(32);
                    for i in 0..side {
                        c.rect(fx + front.w - side + i, fy + i, side - i, 1, p.amber);
                        c.rect(fx + front.w - side + i, fy + i, 2, 2, p.ink);
                    }
                }
                // Completed: a stamp over the case's lower corner (the front only, not its back).
                if self.completed.has(&it.path) {
                    self.stamp(c, fx + front.w, fy + front.h);
                }
            }
        }
        let x = fx + front.w + self.s(36);
        let max = self.w - x - self.s(28);
        let (body, big) = (self.tpx(Face::Body, 21), self.tpx(Face::Title, 37));
        let (line, big_line, nudge) = (self.tline(Face::Body, 21, self.s(28)), self.tline(Face::Title, 37, self.s(42)), self.s(10));
        let system = crate::parity::system_full_name(&it.system);
        let system_px = self.value_px(&system, body, max);
        let fitted = self.text.fit(Face::Body, system_px, &system, max);
        self.text.draw(c, Face::Body, system_px, x, self.s(96), p.quiet, &fitted);
        let mut y = self.s(96) + self.ink_down(Face::Body, body) + self.s(14) + self.ink_up(Face::Title, big);
        y = y.max(self.s(144));
        for l in self.text.wrap_at_most(Face::Title, big, &it.title, max, 3) {
            self.text.draw(c, Face::Title, big, x, y, p.text, &l);
            y += big_line;
        }
        let played = if it.sealed { format!("{} · {}", t("New"), t("Not played yet")) } else { self.played(&it.path) };
        for l in self.text.wrap_at_most(Face::Body, body, &played, max, 2) {
            self.text.draw(c, Face::Body, body, x, y + nudge, p.dust, &l);
            y += line;
        }
        // Just Play: why this game, when there is something sure to say.
        if s == Shelf::JustPlay {
            if let Some(why) = self.jp_reason {
                for l in self.text.wrap_at_most(Face::Body, body, &t(why), max, 2) {
                    self.text.draw(c, Face::Body, body, x, y + nudge, p.quiet, &l);
                    y += line;
                }
            }
        }
        let card_knows = if in_insert {
            self.knows.as_ref().and_then(|k| k.cached(&it.path))
        } else {
            self.knows_line(&it)
        };
        if let Some(k) = card_knows {
            for l in pocket_ui::case_knows_read::lines(&mut self.text, Face::Body, body, &k, max).into_iter().take(2) {
                self.text.draw(c, Face::Body, body, x, y + nudge, p.amber, &l);
                y += line;
            }
        }
        // Compact horizontal badge row (Region / Favourite / Completed) matching pocket-ui's card hierarchy.
        y = self.paint_card_badges(c, &it, x, y + nudge + self.s(8), max);
        // Where was I: the player's line for next time (never read from the card while A starts the game).
        let next = if in_insert { self.where_line.as_ref().filter(|(p, _)| *p == it.path).and_then(|(_, l)| l.clone()) } else { self.where_line_of(&it.path) };
        if let Some(next) = next {
            for l in self.text.wrap_at_most(Face::Body, body, &crate::whereami::shown(&next), max, 2) {
                self.text.draw(c, Face::Body, body, x, y + nudge, p.amber, &l);
                y += line;
            }
        }
        // Something to read: the notes and guides L opens (cached while staying on the same card; skipped on Insert if
        // not already cached so pressing A never stalls on SD directory scans).
        if docs_len > 0 {
            let what = words::to_read(docs_len);
            let fitted = self.text.fit(Face::Body, body, &what, max);
            self.text.draw(c, Face::Body, body, x, y + nudge, p.quiet, &fitted);
            y += line;
        }
        // Allium's picture of the last saved state, in a frame, when there is room under the facts. On Insert from the
        // shelf, reuse any already-loaded card shot without scanning `states/*` or decoding a state PNG on A press.
        let shot = if in_insert {
            self.shot.as_ref().and_then(|(_, pic)| pic.clone())
        } else {
            self.state_shot(&it.path)
        };
        if let Some(shot) = shot {
            let (bx, by) = (x, (y + self.s(30)).max(self.s(300)));
            if by + shot.h + self.s(30) <= self.s(482) && shot.w <= max {
                let fitted = self.text.fit(Face::Body, body, &t("Where you left off"), max);
                self.text.draw(c, Face::Body, body, bx, by - self.s(6), p.quiet, &fitted);
                let f = self.s(4);
                c.rect(bx - f, by + f, shot.w + 2 * f, shot.h + 2 * f, 0x0d0a08);
                art_fx::blit(c, &shot, bx, by + 2 * f, 256, (0, self.h));
            }
        }
        self.card_hints(c, s, &it, hints_back, docs_len);
    }

    /// The side of the case the card shows (`back` or the front): its picture and where it stands at full width, and
    /// whether it is a real scanned back (shown alone, centred, with only the hints).
    fn card_face(&mut self, s: Shelf, back: bool) -> Option<(Rc<Pic>, i32, i32, bool)> {
        let it = self.selected(s)?;
        if back {
            if let Some(back_art) = crate::meta::back_art_for(&self.data_dir, &it.system, &it.path) {
                if let Some(pic) = self.real_back_of(&it, &back_art) {
                    let (top, bottom) = (self.s(44), self.s(472));
                    let by = top + ((bottom - top) - pic.h) / 2;
                    let bx = (self.w - pic.w) / 2;
                    return Some((pic, bx, by, true));
                }
            }
        }
        let k = self.k_front(&it, self.sf(CARD_FRONT_H));
        let front = self.art.front(&mut self.text, &it, k);
        let (fx, fy) = self.card_front_at();
        if back {
            let pic = self.back_of(&it, front.w, front.h);
            return Some((pic, fx, fy, false));
        }
        Some((front, fx, fy, false))
    }

    /// How long the case turn has been running (`clock` when set).
    fn turn_elapsed(&self) -> std::time::Duration {
        self.clock.unwrap_or_else(|| self.turn_t0.map_or(std::time::Duration::ZERO, |t| t.elapsed()))
    }

    /// A frame of the case turn (`f` 0: front to back, 1: back to front). The case narrows to its edge around its
    /// middle, darkening a little as it goes, and the other side widens back out (eased in and out over [`TURN`]).
    /// The first frame of each half paints the whole page of that side without the case (and the clock) and keeps
    /// what lies around the case; every other frame puts that back and draws the case at its width: only that
    /// rectangle changes (`turn_dirty`), a few milliseconds on the Mini.
    fn paint_turn(&mut self, c: &mut Canvas, s: Shelf, f: u8) {
        if self.selected(s).is_none() {
            self.turn = None;
            c.clear(self.pal().void);
            self.paint_card(c, s, None);
            return self.clock(c);
        }
        if self.turn_t0.is_none() && self.clock.is_none() {
            self.turn_t0 = Some(std::time::Instant::now());
        }
        let t = (self.turn_elapsed().as_secs_f32() / TURN.as_secs_f32()).clamp(0.0, 1.0);
        let e = t * t * (3.0 - 2.0 * t);
        let second = e >= 0.5;
        let to_back = f == 0;
        let side_back = to_back == second;
        let frac = (std::f32::consts::PI * e).cos().abs();
        let key = (s, f, second, self.clock_text());
        let kept = self.canvas_kept && self.turn.as_ref().is_some_and(|t| t.key == key) && c.w == self.w && c.h == self.h;
        if kept {
            let t = self.turn.as_ref().unwrap();
            let (rx, ry, rw, _) = t.region;
            let (cw, w) = (c.w as usize, rw as usize);
            let px = c.pixels_mut();
            for (i, row) in t.backdrop.chunks_exact(w).enumerate() {
                let off = (ry as usize + i) * cw + rx as usize;
                px[off..off + w].copy_from_slice(row);
            }
            self.turn_dirty = Some(vec![t.region]);
        } else {
            c.clear(self.pal().void);
            self.paint_card_as(c, s, side_back, false, to_back);
            self.clock(c);
            let Some((face, x, y, _real)) = self.card_face(s, side_back) else { return };
            let front = !side_back;
            let pad = self.s(14) + 2;
            let mut x0 = x - pad;
            if front && self.completed_selected(s) {
                // The stamp sits at the case's lower right corner, which comes to the middle as the case narrows.
                x0 = x0.min(x + face.w / 2 - self.stamp_w() - self.s(6) - 2);
            }
            let (x1, y1) = (x + face.w + self.s(8) + pad, y + face.h + self.s(8) + pad);
            let (rx, ry) = (x0.max(0), (y - pad).max(0));
            let (rx1, ry1) = (x1.min(self.w), y1.min(self.h));
            let region = (rx, ry, (rx1 - rx).max(0), (ry1 - ry).max(0));
            let (cw, w) = (c.w as usize, region.2 as usize);
            let px = c.pixels_mut();
            let mut backdrop = Vec::with_capacity(w * region.3 as usize);
            for row in 0..region.3 as usize {
                let off = (ry as usize + row) * cw + rx as usize;
                backdrop.extend_from_slice(&px[off..off + w]);
            }
            self.turn = Some(TurnCache { key, region, backdrop, face, at: (x, y), front });
            self.turn_dirty = None;
        }
        let Some(t) = self.turn.as_ref() else { return };
        let (face, (x, y), front) = (t.face.clone(), t.at, t.front);
        let ww = ((face.w as f32 * frac).round() as i32).clamp(1, face.w);
        let sx = x + (face.w - ww) / 2;
        let shade = 190 + (66.0 * frac).round() as u32;
        art_fx::soft_shadow(c, sx + self.s(8), y + self.s(8), ww, face.h, self.s(14), 0.6, (0, self.h));
        art_fx::blit_scaled(c, &face, sx, y, ww, face.h, shade.min(256), (0, self.h));
        if front && self.completed_selected(s) {
            self.stamp(c, sx + ww, y + face.h);
        }
    }

    fn completed_selected(&mut self, s: Shelf) -> bool {
        self.selected(s).is_some_and(|it| self.completed.has(&it.path))
    }

    /// Compact horizontal badge strip on the game card (Region pill, gold-star Favourite pill, stamp-red Completed
    /// pill), wrapping cleanly to a second line when narrow or in Large text. Returns the next baseline `y`.
    fn paint_card_badges(&mut self, c: &mut Canvas, it: &Item, x: i32, y_base: i32, max: i32) -> i32 {
        enum Badge {
            Region(&'static str),
            Favourite,
            Completed,
        }
        let mut badges = Vec::with_capacity(3);
        if let Some(reg) = crate::parity::rom_region(&it.path) {
            badges.push(Badge::Region(reg));
        }
        if self.favourites.contains(&it.path) {
            badges.push(Badge::Favourite);
        }
        if self.completed.has(&it.path) {
            badges.push(Badge::Completed);
        }
        if badges.is_empty() {
            return y_base - self.s(10);
        }
        let p = self.pal();
        let retro = self.is_retro();
        let u = self.retro_u();
        let px = self.px(19);
        let up = self.ink_up(Face::Body, px);
        let down = self.ink_down(Face::Body, px);
        let bh = (up + down + self.s(10)).max(self.s(26));
        let pad = self.s(8);
        let gap = self.s(8);
        let mut cx = x;
        let mut cy = y_base - up - self.s(4);
        let mut rows = 1i32;
        for b in badges {
            let (label, fill, border, fg, star, dot) = match b {
                Badge::Region(r) => (r.to_string(), p.pill, p.band, p.quiet, false, false),
                Badge::Favourite => (t("Favourite"), mix(p.void, p.star, 38), p.star, p.star, true, false),
                Badge::Completed => (t("Completed"), mix(p.void, STAMP, 42), STAMP, STAMP, false, true),
            };
            let icon_w = if star || dot { self.s(15) } else { 0 };
            let tw = self.text.width(Face::Body, px, &label);
            let bw = (tw + icon_w + 2 * pad).min(max);
            if cx > x && cx + bw > x + max {
                cx = x;
                cy += bh + self.s(6);
                rows += 1;
            }
            if retro {
                crate::parity::notched(c, cx, cy, bw, bh, u.min(2), border);
                if bw > 4 && bh > 4 {
                    c.rect(cx + 2, cy + 2, bw - 4, bh - 4, fill);
                }
            } else {
                c.round_rect(cx, cy, bw, bh, self.s(4), fill);
                c.frame(cx, cy, bw, bh, self.s(1).max(1), border);
            }
            let mid_y = cy + bh / 2;
            let mut tx = cx + pad;
            if star {
                crate::parity::draw_star(c, tx + self.s(5), mid_y, self.s(5).max(4), p.star);
                tx += icon_w;
            } else if dot {
                let r = self.s(4).max(3);
                c.round_rect(tx + self.s(1), mid_y - r, 2 * r, 2 * r, r, STAMP);
                tx += icon_w;
            }
            let fitted = self.text.fit(Face::Body, px, &label, (bw - icon_w - 2 * pad).max(8));
            self.text.draw(c, Face::Body, px, tx, cy + (bh + up - down) / 2, fg, &fitted);
            cx += bw + gap;
        }
        cy + bh + self.s(14) + (rows - 1) * self.s(2)
    }

    /// The Completed stamp, its lower right corner at `(r, b)`: the word in the stamp's red in a double frame.
    /// The Completed stamp's width (`stamp`).
    fn stamp_w(&mut self) -> i32 {
        let px = self.px(21);
        let word = t("Completed").to_uppercase();
        self.text.width(Face::Title, px, &word) + 2 * self.s(10) + 2 * self.s(3).max(2)
    }

    fn stamp(&mut self, c: &mut Canvas, r: i32, b: i32) {
        let px = self.px(21);
        let word = t("Completed").to_uppercase();
        let (tw, up, down) = (self.text.width(Face::Title, px, &word), self.ink_up(Face::Title, px), self.ink_down(Face::Title, px));
        let (pad, line) = (self.s(10), self.s(3).max(2));
        let (w, h) = (tw + 2 * pad + 2 * line, up + down + 2 * pad);
        let (x, y) = (r - w - self.s(6), b - h - self.s(10));
        c.rect(x, y, w, h, mix(self.pal().void, STAMP, 40));
        c.frame(x, y, w, h, line, STAMP);
        c.frame(x + 2 * line, y + 2 * line, w - 4 * line, h - 4 * line, (line / 2).max(1), STAMP);
        self.text.draw(c, Face::Title, px, x + pad + line, y + pad + up, STAMP, &word);
    }

    /// The stamp's small seal on a case's spine, centred at `(cx, cy)`.
    fn stamp_dot(&self, c: &mut Canvas, cx: i32, cy: i32) {
        let r = self.s(7).max(4);
        c.round_rect(cx - r - 1, cy - r - 1, 2 * r + 2, 2 * r + 2, r + 1, 0xfff4e0);
        c.round_rect(cx - r, cy - r, 2 * r, 2 * r, r, STAMP);
    }

    /// The reading page (L on a card): the notes or guide, a page of its lines; up and down a line, left and right a
    /// page, X the next file.
    fn paint_read(&mut self, c: &mut Canvas, s: Shelf) {
        let p = self.pal();
        let l = self.s(LEFT);
        let Some(it) = self.selected(s) else { return };
        let (n, fit) = self.reader_lines();
        let Some(r) = self.reader.as_ref() else { return };
        let (docs, at, top, cut) = (r.docs.len(), r.at, r.top.min(n.saturating_sub(fit)), r.cut);
        let name = r.docs[at].file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let pin_note = r.note;
        let notes = r.docs[at].starts_with(self.data_dir.join("notes"));
        let lines: Vec<String> = r.lines.iter().skip(top).take(fit).cloned().collect();
        let (body, title) = (self.px(21), self.px(37));
        let room = (self.w / 2).min(self.top_left_room());
        let kicker = self.text.fit(Face::Body, body, &it.title, room);
        self.text.draw(c, Face::Body, body, l + self.s(4), self.s(34), p.quiet, &kicker);
        let head = if notes { t("Your notes") } else { name };
        let head = self.text.fit(Face::Title, title, &head, self.w - 2 * l);
        self.text.draw(c, Face::Title, title, l + self.s(4), self.s(80), p.text, &head);
        let (px, step) = (self.tpx(Face::Body, 21), self.tline(Face::Body, 21, self.s(28)));
        let mut y = self.s(132) + self.ink_up(Face::Body, px);
        for line in &lines {
            self.text.draw(c, Face::Body, px, l + self.s(4), y, p.chalk, line);
            y += step;
        }
        // Where in the file: lines shown of all, and that a long guide was read only so far.
        let mut place = format!("{}-{} / {}", (top + 1).min(n), (top + fit).min(n), n);
        if docs > 1 {
            place = format!("{place}  ·  {} {}/{docs}", t("File"), at + 1);
        }
        if cut && top + fit >= n {
            place = format!("{place}  ·  {}", t("The rest is too long to show here"));
        }
        let small = self.px(19);
        let place = self.text.fit(Face::Body, small, &place, self.w - 2 * l);
        self.text.draw(c, Face::Body, small, l + self.s(4), self.s(112), p.dust, &place);
        let mut keys = vec![("Y", pin_note.unwrap_or("Pin").into()), ("↑/↓", t("Scroll")), ("←/→", t("Page"))];
        if docs > 1 {
            keys.push(("X", t("Next file")));
        }
        keys.push(("B", t("Back")));
        self.hints(c, &keys);
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_search_key_cell(&mut self, c: &mut Canvas, i: usize, gx: i32, gy: i32, cell: i32, kpx: u32, k_up: i32, space_glyph: &str) -> (i32, i32, i32, i32) {
        let p = self.pal();
        let (col, row) = ((i % PICKER_COLS) as i32, (i / PICKER_COLS) as i32);
        let (x, y) = (gx + col * cell, gy + row * cell);
        let cw = cell - self.s(4);
        let label = match PICKER[i] {
            "SPACE" => space_glyph,
            "DEL" => "<",
            k => k,
        };
        let chosen = !self.search.in_list && i == self.search.key;
        crate::parity::chrome_keycap(c, x, y, cw, cw, self.s(4), self.retro_u(), if chosen { p.select } else { p.pill }, self.is_retro());
        let w = self.text.width(Face::Body, kpx, label);
        let base = y + cw / 2 + k_up / 2;
        self.text.draw(c, Face::Body, kpx, x + (cw - w) / 2, base, if chosen { p.ink } else { p.text }, label);
        (x, y, cw, cw)
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_search_list_row(&mut self, c: &mut Canvas, row: usize, it: &Item, first: usize, gy: i32, lx: i32, lw: i32, pitch: i32, npx: u32, spx: u32, list_up: i32, sel: usize) {
        let p = self.pal();
        let y = gy + (row - first) as i32 * pitch;
        let chosen = self.search.in_list && row == sel;
        if chosen {
            crate::parity::chrome_select(c, lx - self.s(8), y, lw + self.s(16), pitch - self.s(4), self.s(6), self.retro_u(), p.chip, p.ink, self.is_retro(), false);
        }
        let short = crate::parity::system_spine_name(&it.system, &crate::parity::system_full_name(&it.system));
        let sw = self.text.width(Face::Body, spx, &short);
        let base = y + (pitch - self.s(4)) / 2 + list_up / 2;
        let name = self.text.fit(Face::Title, npx, &it.title, lw - sw - self.s(16));
        self.text.draw(c, Face::Title, npx, lx, base, if chosen { p.ink } else { p.text }, &name);
        self.text.draw_right(c, Face::Body, spx, lx + lw, base, if chosen { p.ink } else { p.amber }, &short);
        if self.completed.has(&it.path) {
            self.stamp_dot(c, lx - self.s(14), y + (pitch - self.s(4)) / 2);
        }
    }

    fn paint_search_dirty(&mut self, c: &mut Canvas, prev: &FrameSnap) -> Option<Vec<(i32, i32, i32, i32)>> {
        if self.search.query != prev.search_query || self.search.system != prev.search_system || self.search.in_list != prev.search_in_list {
            return None;
        }
        let p = self.pal();
        let l = self.s(LEFT);
        let kpx = self.tpx(Face::Body, 21);
        let cell = (self.text.width(Face::Body, kpx, "M") * 2 + self.s(14)).max(self.s(42));
        let (gx, gy) = (l, self.s(118));
        if !self.search.in_list {
            if self.search.key == prev.search_key {
                return Some(Vec::new());
            }
            let k_up = self.ink_up(Face::Body, kpx);
            let space_glyph = if self.text.has_glyph(Face::Body, '␣') { "␣" } else { "_" };
            for idx in [prev.search_key, self.search.key] {
                let (col, row) = ((idx % PICKER_COLS) as i32, (idx / PICKER_COLS) as i32);
                let cw = cell - self.s(4);
                c.rect(gx + col * cell, gy + row * cell, cw, cw, p.void);
            }
            let r_old = self.paint_search_key_cell(c, prev.search_key, gx, gy, cell, kpx, k_up, space_glyph);
            let r_new = self.paint_search_key_cell(c, self.search.key, gx, gy, cell, kpx, k_up, space_glyph);
            let mut next = prev.clone();
            next.search_key = self.search.key;
            self.last_snap = Some(next);
            return Some(vec![r_old, r_new]);
        }
        let found = self.items(Shelf::Found);
        if found.is_empty() {
            return None;
        }
        let lx = gx + PICKER_COLS as i32 * cell + self.s(16);
        let lw = self.w - lx - l;
        let (npx, spx) = (self.tpx(Face::Title, 25), self.tpx(Face::Body, 19));
        let pitch = self.tline(Face::Title, 25, self.s(46));
        let fit = ((self.s(476) - gy) / pitch).max(1) as usize;
        let at = slot(Shelf::Found);
        let sel = self.sel[at].min(found.len().saturating_sub(1));
        let first = sel.saturating_sub(fit - 1).min(found.len().saturating_sub(fit));
        if first != prev.search_first {
            return None;
        }
        if sel == prev.search_sel {
            return Some(Vec::new());
        }
        if prev.search_sel >= found.len() || self.completed.has(&found[prev.search_sel].path) || self.completed.has(&found[sel].path) {
            return None;
        }
        let list_up = self.ink_up(Face::Title, npx);
        let mut dirty = Vec::with_capacity(2);
        for row in [prev.search_sel, sel] {
            if row >= first && row < first + fit {
                let y = gy + (row - first) as i32 * pitch;
                let rect = (lx - self.s(8), y, lw + self.s(16), pitch);
                c.rect(rect.0, rect.1, rect.2, rect.3, p.void);
                self.paint_search_list_row(c, row, &found[row], first, gy, lx, lw, pitch, npx, spx, list_up, sel);
                dirty.push(rect);
            }
        }
        let mut next = prev.clone();
        next.search_sel = sel;
        next.search_first = first;
        self.last_snap = Some(next);
        Some(dirty)
    }

    /// Search (Y on Home): the letters typed, the picker at the left, what they found at the right (each game with its
    /// system), the system it looks in.
    fn paint_search(&mut self, c: &mut Canvas) {
        let p = self.pal();
        let l = self.s(LEFT);
        let body = self.px(21);
        let only = self.search.system.map_or_else(|| t("All systems"), |i| self.systems.get(i).map(|s| s.fullname.clone()).unwrap_or_default());
        self.crumb(c, &format!("{}  ·  L/R {only}", t("Search")));
        // The letters typed, with the place of the next one.
        let typed = format!("{}_", self.search.query);
        let tpx = self.tpx(Face::Title, 37);
        let typed = self.text.fit(Face::Title, tpx, &typed, self.w - 2 * l - self.s(140));
        let typed_y = self.s(86).max(self.s(44) + self.ink_up(Face::Title, tpx));
        self.text.draw(c, Face::Title, tpx, l + self.s(4), typed_y, p.text, &typed);
        let found = self.items(Shelf::Found);
        // The picker: 7 keys a row.
        let kpx = self.tpx(Face::Body, 21);
        let cell = (self.text.width(Face::Body, kpx, "M") * 2 + self.s(14)).max(self.s(42));
        let (gx, gy) = (l, self.s(118));
        let k_up = self.ink_up(Face::Body, kpx);
        let space_glyph = if self.text.has_glyph(Face::Body, '␣') { "␣" } else { "_" };
        for i in 0..PICKER.len() {
            self.paint_search_key_cell(c, i, gx, gy, cell, kpx, k_up, space_glyph);
        }
        // What was found: one line each, the chosen one marked when the list has the buttons.
        let lx = gx + PICKER_COLS as i32 * cell + self.s(16);
        let lw = self.w - lx - l;
        let (npx, spx) = (self.tpx(Face::Title, 25), self.tpx(Face::Body, 19));
        let pitch = self.tline(Face::Title, 25, self.s(46));
        let fit = ((self.s(476) - gy) / pitch).max(1) as usize;
        let at = slot(Shelf::Found);
        let sel = self.sel[at].min(found.len().saturating_sub(1));
        let first = sel.saturating_sub(fit - 1).min(found.len().saturating_sub(fit));
        if found.is_empty() {
            let why = if self.search.query.trim().is_empty() { t("Type a few letters of a game's name") } else { format!("{} \"{}\"", t("No game has"), self.search.query.trim()) };
            let step = self.tline(Face::Body, 19, self.s(26));
            for (i, line) in self.text.wrap_at_most(Face::Body, spx, &why, lw, 3).iter().enumerate() {
                self.text.draw(c, Face::Body, spx, lx, gy + self.s(30) + i as i32 * step, p.dust, line);
            }
        }
        let list_up = self.ink_up(Face::Title, npx);
        for (row, it) in found.iter().enumerate().skip(first).take(fit) {
            self.paint_search_list_row(c, row, it, first, gy, lx, lw, pitch, npx, spx, list_up, sel);
        }
        if !found.is_empty() {
            let n = words::games(found.len());
            self.text.draw_right(c, Face::Body, self.px(19), self.w - l, typed_y, p.dust, &n);
        }
        let keys = if self.search.in_list {
            vec![("A", t("Play")), ("X", t("Card")), ("B", t("Letters"))]
        } else {
            let mut k = vec![("A", t("Type")), ("B", if self.search.query.is_empty() { t("Back") } else { t("Delete") })];
            if !found.is_empty() {
                k.insert(1, ("X", t("To the games")));
            }
            k
        };
        self.hints(c, &keys);
    }

    /// Rows shown in Home's Quick settings overlay (`Wi-Fi` omitted on handhelds without Wi-Fi, e.g. Mini v4).
    pub fn quick_rows(&self) -> Vec<QuickRow> {
        let mut v = Vec::with_capacity(5);
        v.push(QuickRow::Brightness);
        if self.wifi {
            v.push(QuickRow::Wifi);
        }
        v.push(QuickRow::Sounds);
        v.push(QuickRow::BuiltinPlayer);
        v.push(QuickRow::DefaultLook);
        v
    }

    /// Opens Home's compact Quick settings overlay, snapshotting connected Wi-Fi SSID once if Wi-Fi is up.
    pub fn open_quick_settings(&mut self) {
        let status = self.request_wifi_status();
        if let Some(st) = &status { self.wifi_switched = Some(st.is_on()); }
        self.quick_ssid = status.as_ref().and_then(|st| st.connected_ssid()).map(str::to_owned);
        self.screen = Screen::QuickSettings(0);
        self.rev = self.rev.wrapping_add(1);
    }

    fn quick_settings_key(&mut self, r: usize, key: Key) -> bool {
        let rows = self.quick_rows();
        let n = rows.len();
        if n == 0 {
            self.quick_ssid = None;
            self.screen = Screen::Home;
            return true;
        }
        let r = r.min(n - 1);
        let dir = match key {
            Key::Up => {
                self.screen = Screen::QuickSettings((r + n - 1) % n);
                return true;
            }
            Key::Down => {
                self.screen = Screen::QuickSettings((r + 1) % n);
                return true;
            }
            Key::B | Key::R | Key::Menu => {
                self.quick_ssid = None;
                self.screen = Screen::Home;
                self.rev = self.rev.wrapping_add(1);
                return true;
            }
            Key::Start => {
                self.quick_ssid = None;
                self.settings_scroll = 0;
                self.screen = Screen::SettingsHub(0);
                self.rev = self.rev.wrapping_add(1);
                return true;
            }
            Key::Left => -1,
            Key::Right | Key::A => 1,
            _ => return false,
        };
        self.settings_snap = None;
        self.rev = self.rev.wrapping_add(1);
        match rows[r] {
            QuickRow::Brightness => {
                let Some(f) = self.pwm.clone() else { return false };
                let now = crate::system::level(&f).unwrap_or(5);
                let to = (i32::from(now) + dir).clamp(1, 10) as u8;
                if to == now {
                    return false;
                }
                if let Ok(()) = crate::system::set_level(&f, to) {
                    let seen = self.allium_dir().and_then(|b| crate::system::allium_brightness(&b));
                    self.settings.light = Some((to, seen));
                    self.settings.save();
                    return true;
                }
                false
            }
            QuickRow::Wifi => {
                self.wifi_query = None;
                let want = !self.wifi_on_now();
                if let Some(b) = self.wifi_backend.clone() {
                    let _ = b.set_enabled(want);
                    self.quick_ssid = if want { b.status().connected_ssid().map(str::to_string) } else { None };
                } else if !self.onion && self.allium_dir().as_deref().is_some_and(crate::net::has_allium_wifi_json) {
                    if let Some(base) = self.allium_dir() {
                        if let Err(e) = crate::net::switch(&base, want, self.wifi_runner.as_ref()) {
                            crate::log(&format!("quick wi-fi not switched: {e}"));
                        }
                    }
                } else {
                    let sd = self.sd.clone();
                    let onion = self.onion;
                    let _ = std::thread::Builder::new().name("quick-wifi".into()).stack_size(64 * 1024).spawn(move || {
                        use crate::wifi_ui::WifiBackend;
                        let _ = crate::wifi_ui::LinuxWifi::new(sd, onion).set_enabled(want);
                    });
                }
                self.wifi_switched = Some(want);
                if !want {
                    self.quick_ssid = None;
                    self.romm.stop_download();
                    self.boxart.stop();
                    self.scraper.stop();
                }
                true
            }
            QuickRow::Sounds => {
                self.settings.sounds = !self.settings.sounds;
                self.sounds.on = self.settings.sounds;
                self.settings.save();
                true
            }
            QuickRow::BuiltinPlayer => {
                self.settings.builtin_player = !self.settings.builtin_player;
                self.continue_shot = None;
                self.settings.save();
                true
            }
            QuickRow::DefaultLook => {
                let mut prefs = crate::core::Prefs::load(&self.data_dir);
                prefs.look = prefs.look.step_for(dir, crate::core::video::LookScope::Gba);
                prefs.save(&self.data_dir);
                true
            }
        }
    }

    fn quick_row_label(row: QuickRow) -> &'static str {
        match row {
            QuickRow::Brightness => "Brightness",
            QuickRow::Wifi => "Wi-Fi",
            QuickRow::Sounds => "Sounds",
            QuickRow::BuiltinPlayer => "Built-in player",
            QuickRow::DefaultLook => "Default look",
        }
    }

    fn quick_row_value(&self, row: QuickRow) -> (String, bool) {
        match row {
            QuickRow::Brightness => match self.pwm.as_deref().and_then(crate::system::level) {
                Some(l) => (format!("< {l} / 10 >"), true),
                None => (t("Not here"), false),
            },
            QuickRow::Wifi if self.wifi_query.is_some() && self.wifi_switched.is_none() => ("…".into(), true),
            QuickRow::Wifi => {
                let on = self.wifi_on_now();
                let v = if on {
                    match self.quick_ssid.as_deref().filter(|s| !s.is_empty()) {
                        Some(ssid) => format!("< {} · {} >", t("On"), ssid),
                        None => format!("< {} >", t("On")),
                    }
                } else {
                    format!("< {} >", t("Off"))
                };
                (v, true)
            }
            QuickRow::Sounds => (format!("< {} >", if self.settings.sounds { t("On") } else { t("Off") }), true),
            QuickRow::BuiltinPlayer => (format!("< {} >", if self.settings.builtin_player { t("On (beta)") } else { t("Off") }), true),
            QuickRow::DefaultLook => (format!("< {} >", t(crate::core::Prefs::load(&self.data_dir).look.name())), true),
        }
    }

    /// The rows of pocket-ui mini's own menu (MENU on Home) on this card: Continue only with a game played, the way out
    /// only with a host menu to go to (Allium's list or OnionOS's menu).
    pub fn system_menu_items(&self) -> Vec<MenuItem> {
        let mut v = Vec::with_capacity(6);
        if !self.recents.list.is_empty() {
            v.push(MenuItem::Continue);
        }
        v.extend([MenuItem::Shelf, MenuItem::Settings, MenuItem::Device, MenuItem::Setup]);
        if self.allium_list {
            v.push(MenuItem::Leave);
        }
        v
    }

    fn system_menu_label(&self, item: MenuItem) -> String {
        match item {
            MenuItem::Continue => t("Continue"),
            MenuItem::Shelf => t("Back to the shelf"),
            MenuItem::Settings => t("Settings"),
            MenuItem::Device => t("Device"),
            MenuItem::Setup => t("Setup guide"),
            MenuItem::Leave if self.onion => t("Exit to OnionOS"),
            MenuItem::Leave => t("Exit to Allium"),
        }
    }

    fn system_menu_value(&self, item: MenuItem) -> String {
        match item {
            MenuItem::Continue => self.recents.list.first().map(|r| r.name.clone()).unwrap_or_default(),
            MenuItem::Device => self.battery.now().map(|b| format!("{} %", b.percent)).unwrap_or_default(),
            _ => String::new(),
        }
    }

    fn system_menu_key(&mut self, r: usize, key: Key) -> bool {
        let items = self.system_menu_items();
        let n = items.len();
        let r = r.min(n - 1);
        match key {
            Key::Up => self.screen = Screen::SystemMenu((r + n - 1) % n),
            Key::Down => self.screen = Screen::SystemMenu((r + 1) % n),
            Key::B | Key::Menu => self.screen = Screen::Home,
            Key::A => match items[r] {
                MenuItem::Continue => {
                    let at = self.home_entries().iter().position(|e| *e == Shelf::Continue).unwrap_or(0);
                    self.home_sel = at;
                    self.continue_at = 0;
                    self.sel[slot(Shelf::Continue)] = 0;
                    self.screen = Screen::Insert(Shelf::Continue);
                }
                MenuItem::Shelf => self.screen = Screen::Home,
                MenuItem::Settings => {
                    self.settings_scroll = 0;
                    self.screen = Screen::SettingsHub(0);
                }
                MenuItem::Device => {
                    self.settings_scroll = 0;
                    self.settings_snap = None;
                    self.screen = Screen::Settings(crate::settings::Category::Device, 0);
                }
                MenuItem::Setup => self.screen = Screen::Setup(0, 0),
                // Chosen on purpose: the app ends and the system's own menu takes over (main).
                MenuItem::Leave => {
                    self.screen = Screen::Home;
                    self.to_allium = true;
                    return false;
                }
            },
            _ => return false,
        }
        self.rev = self.rev.wrapping_add(1);
        true
    }

    /// The first-start guide, once, on a card whose settings were never set up (`Settings::setup_done`); never over a
    /// failed start's page or a game on its way. True when it opened.
    pub fn offer_setup(&mut self) -> bool {
        if self.settings.setup_done || self.failure.is_some() || self.start_help.is_some() || self.screen != Screen::Home {
            return false;
        }
        self.screen = Screen::Setup(0, 0);
        self.rev = self.rev.wrapping_add(1);
        true
    }

    /// The guide is done (its last page) or skipped (START): it does not come again unasked.
    fn finish_setup(&mut self) {
        self.settings.setup_done = true;
        self.settings.save();
        self.screen = Screen::Home;
        self.rev = self.rev.wrapping_add(1);
    }

    fn setup_key(&mut self, page: u8, r: usize, key: Key) -> bool {
        let page = page.min(SETUP_PAGES.len() as u8 - 1);
        let rows = SETUP_PAGES[page as usize];
        let n = rows.len();
        let r = r.min(n - 1);
        let last = page as usize + 1 == SETUP_PAGES.len();
        match key {
            Key::Up => self.screen = Screen::Setup(page, (r + n - 1) % n),
            Key::Down => self.screen = Screen::Setup(page, (r + 1) % n),
            Key::Left | Key::Right => {
                let dir = if key == Key::Left { -1 } else { 1 };
                return self.change_row(rows[r], key, dir);
            }
            Key::A if last => self.finish_setup(),
            Key::A => self.screen = Screen::Setup(page + 1, 0),
            Key::B if page > 0 => self.screen = Screen::Setup(page - 1, 0),
            Key::Start | Key::Menu => self.finish_setup(),
            _ => return false,
        }
        self.rev = self.rev.wrapping_add(1);
        true
    }

    /// The last page explains pausing, separate saves and optional startup on Allium.
    pub fn setup_notes(&self, page: u8) -> Vec<(String, bool)> {
        match page {
            0 => vec![(t("Pick a language and a look. You can change it all later in Settings."), false)],
            1 => vec![(t("A small companion naps on Home's shelf where there is room. Pick one, or Off."), false)],
            _ => {
                let mut v = vec![
                    (t("Try GB, GBC, GBA, NES, SNES or Mega Drive."), true),
                    (t("MENU pauses the built-in player. Mini keeps separate saves. Choose the system launcher to keep using your original save."), false),
                ];
                if self.home.is_some() && !self.onion {
                    v.push((t("Allium can start mini at power on. This stays off until you enable it in System & updates."), false));
                }
                v
            }
        }
    }

    fn setup_title(page: u8) -> &'static str {
        match page {
            0 => "Welcome to pocket-ui mini",
            1 => "A friend on the shelf",
            _ => "How games play",
        }
    }

    fn paint_setup(&mut self, c: &mut Canvas, page: u8, r: usize) {
        let page = page.min(SETUP_PAGES.len() as u8 - 1);
        let rows: Vec<(String, String)> = SETUP_PAGES[page as usize].iter().map(|&row| (self.row_label(row), format!("< {} >", self.setting_value(row)))).collect();
        let notes = self.setup_notes(page);
        let step = format!("{} / {}", page + 1, SETUP_PAGES.len());
        let mut keys: Vec<(&str, String)> = vec![("←/→", t("Change"))];
        if page as usize + 1 == SETUP_PAGES.len() {
            keys.push(("A", t("Done")));
        } else {
            keys.push(("A", t("Next")));
        }
        if page > 0 {
            keys.push(("B", t("Back")));
        }
        keys.push(("START", t("Skip")));
        self.paint_panel(c, &t(Self::setup_title(page)), &step, &rows, r, &notes, &keys);
    }

    fn paint_system_menu(&mut self, c: &mut Canvas, r: usize) {
        let rows: Vec<(String, String)> = self.system_menu_items().into_iter().map(|i| (self.system_menu_label(i), self.system_menu_value(i))).collect();
        self.paint_panel(c, &t("Menu"), "pocket-ui mini", &rows, r, &[], &[("A", t("Open")), ("B", t("Back"))]);
    }

    /// A window over the dimmed Home (the menu, the first-start guide): its title and a small line at its right, rows of
    /// a name and a value with the chosen one marked, then lines of words under them, wrapped (the amber ones first in
    /// importance; what does not fit at this size is left out whole, never cut through a word).
    #[allow(clippy::too_many_arguments)]
    fn paint_panel(&mut self, c: &mut Canvas, title: &str, sub: &str, rows: &[(String, String)], r: usize, notes: &[(String, bool)], keys: &[(&str, String)]) {
        let p = self.pal();
        let dim_to = if pocket_ui::palette::luminance(p.void) > 0.5 { mix(p.void, 0x000000, 140) } else { p.void };
        pocket_ui::gfx::mix_run(c.pixels_mut(), dim_to, 225);
        if rows.is_empty() {
            return;
        }
        let r = r.min(rows.len() - 1);
        let (retro, u) = (self.is_retro(), self.retro_u());
        let (title_px, name_px, value_px, small) = (self.tpx(Face::Title, 28), self.tpx(Face::Body, 23), self.tpx(Face::Body, 21), self.px(19));
        let pad = self.s(18);
        let (top, bottom) = (self.s(50), self.s(480));
        let cw = self.w - 2 * self.s(26);
        let cx = (self.w - cw) / 2;
        let inner = cw - 2 * pad - self.s(12);
        let title_cap = self.ink_up(Face::Title, title_px);
        let head = pad + title_cap + self.s(20);
        let name_cap = self.ink_up(Face::Body, name_px);
        let room = bottom - top - head - pad;
        let min_pitch = name_cap + self.s(18);
        let max_pitch = self.s(52).max(name_cap * 2 + self.s(16));
        // The words at the page's size; where they do not fit with the rows (Retro Large on 640 x 480), at the Normal
        // size; only then, the last ones left out whole.
        let mut laid: Option<(u32, i32, Vec<(Vec<String>, bool)>)> = None;
        // Roomy lines first, then tighter ones, then the Normal size: the rows give up their height before that.
        let sizes = [
            (self.tpx(Face::Body, 19), self.tline(Face::Body, 19, self.s(29))),
            (self.tpx(Face::Body, 19), self.tline(Face::Body, 19, self.s(25))),
            (self.px(19), self.s(27)),
            (self.px(19), self.s(24)),
        ];
        for (note_px, step) in sizes {
            let wrapped: Vec<(Vec<String>, bool)> = notes.iter().map(|(n, amber)| (self.text.wrap_prose_at_most(Face::Body, note_px, n, inner, 6), *amber)).collect();
            let fits = !laid_too_tall(&wrapped, step, self.s(6), self.s(12), min_pitch, rows.len(), room);
            laid = Some((note_px, step, wrapped));
            if fits {
                break;
            }
        }
        let (note_px, note_step, mut wrapped) = laid.unwrap_or((self.px(19), self.s(25), Vec::new()));
        while laid_too_tall(&wrapped, note_step, self.s(6), self.s(12), min_pitch, rows.len(), room) && wrapped.pop().is_some() {}
        let pitch = ((room - notes_height(&wrapped, note_step, self.s(6), self.s(12))) / rows.len() as i32).clamp(min_pitch, max_pitch);
        let note_up = self.ink_up(Face::Body, note_px);
        let nh = notes_height(&wrapped, note_step, self.s(6), self.s(12));
        let ch = head + pitch * rows.len() as i32 + nh + pad;
        let cy = top + ((bottom - top - ch) / 2).max(0);
        art_fx::soft_shadow(c, cx + self.s(6), cy + self.s(8), cw, ch, self.s(12), 0.6, (0, self.h));
        crate::parity::chrome_panel(c, cx, cy, cw, ch, self.s(8), u, &p, retro);
        let lx = cx + pad + self.s(6);
        let base = cy + pad + title_cap;
        let sw = self.text.width(Face::Body, small, sub).min(inner / 3);
        let sub = self.text.fit(Face::Body, small, sub, sw);
        self.text.draw_right(c, Face::Body, small, cx + cw - pad - self.s(6), base, p.quiet, &sub);
        let heading = self.text.fit(Face::Title, title_px, title, (inner - sw - self.s(14)).max(40));
        self.text.draw(c, Face::Title, title_px, lx, base, p.text, &heading);
        let mut y = cy + head;
        for (i, (label, value)) in rows.iter().enumerate() {
            let chosen = i == r;
            let row_h = (pitch - self.s(6)).max(name_cap + self.s(8));
            if chosen {
                crate::parity::chrome_select(c, cx + pad, y, cw - 2 * pad, row_h, self.s(6), u, p.chip, p.ink, retro, true);
            }
            let rbase = y + (row_h + name_cap - self.ink_down(Face::Body, name_px)) / 2;
            // The value takes what the name leaves (a long language name beside a short row name); too long at this
            // size, try Normal before giving up its arrows or shortening it.
            let label_w = self.text.width(Face::Body, name_px, label);
            let max_val_w = (inner - label_w - self.s(36)).max(inner / 3).max(60);
            let bare = value.strip_prefix("< ").and_then(|v| v.strip_suffix(" >")).unwrap_or(value);
            let (vpx, val) = if self.text.width(Face::Body, value_px, value) <= max_val_w {
                (value_px, value.clone())
            } else if self.text.width(Face::Body, self.px(21), value) <= max_val_w {
                (self.px(21), value.clone())
            } else if self.text.width(Face::Body, value_px, bare) <= max_val_w {
                (value_px, bare.to_string())
            } else {
                let normal = self.px(21);
                (normal, self.text.fit(Face::Body, normal, bare, max_val_w))
            };
            let vw = if val.is_empty() { 0 } else { self.text.width(Face::Body, vpx, &val) + self.s(16) };
            let label = self.text.fit(Face::Body, name_px, label, (inner - vw - self.s(18)).max(40));
            let ink = if chosen { p.ink } else { p.text };
            self.text.draw(c, Face::Body, name_px, lx + self.s(18), rbase, ink, &label);
            if !val.is_empty() {
                self.text.draw_right(c, Face::Body, vpx, cx + cw - pad - self.s(10), rbase, if chosen { p.ink } else { p.amber }, &val);
            }
            y += pitch;
        }
        let mut end = y;
        y += self.s(12);
        for (lines, amber) in &wrapped {
            for line in lines {
                self.text.draw(c, Face::Body, note_px, lx + self.s(4), y + note_up, if *amber { p.amber } else { p.soft }, line);
                y += note_step;
                end = y;
            }
            y += self.s(6);
        }
        #[cfg(test)]
        {
            if matches!(self.screen, Screen::Setup(2, _)) {
                assert_eq!(wrapped.len(), notes.len(), "all player notes must be visible");
                for ((lines, _), (note, _)) in wrapped.iter().zip(notes) {
                    assert_eq!(&lines.join(" "), note, "the player note must be complete");
                }
            }
            self.panel_laid = Some((cy, cy + ch, end));
        }
        let _ = end;
        self.hints(c, keys);
    }

    /// The page of a failed start (`StartHelp`): the game, why it did not start, what the Game check found missing and
    /// the other way to play it, in a window under the page's buttons.
    fn paint_start_help(&mut self, c: &mut Canvas, help: &StartHelp, keys: &[(&str, String)]) {
        let p = self.pal();
        let (retro, u) = (self.is_retro(), self.retro_u());
        let l = self.s(LEFT);
        let (title_px, reason_px) = (self.tpx(Face::Title, 30), self.tpx(Face::Body, 23));
        let x = l + self.s(4);
        let w = self.w - 2 * l - self.s(8);
        let (top, bottom) = (self.s(48), self.s(478));
        crate::parity::chrome_panel(c, l - self.s(10), top, self.w - 2 * l + self.s(20), bottom - top, self.s(8), u, &p, retro);
        let kicker_px = self.px(19);
        let kb = top + self.s(24) + self.ink_up(Face::Body, kicker_px);
        let kicker = self.text.fit(Face::Body, kicker_px, &t("This game did not start"), w);
        self.text.draw(c, Face::Body, kicker_px, x, kb, p.quiet, &kicker);
        let title = self.text.fit(Face::Title, title_px, if help.title.is_empty() { "?" } else { &help.title }, w);
        let tb = kb + self.ink_down(Face::Body, kicker_px) + self.s(14) + self.ink_up(Face::Title, title_px);
        self.text.draw(c, Face::Title, title_px, x, tb, p.text, &title);
        let mut y = tb + self.ink_down(Face::Title, title_px) + self.s(16);
        let reason_step = self.tline(Face::Body, 23, self.s(30));
        for part in self.text.wrap_at_most(Face::Body, reason_px, &help.reason, w, 2) {
            y += reason_step;
            self.text.draw(c, Face::Body, reason_px, x, y, p.amber, &part);
        }
        y += self.s(18);
        let mut lines: Vec<(String, u32)> = help
            .lines
            .iter()
            .map(|(level, text)| {
                let (mark, col) = match level {
                    crate::gamecheck::Level::Problem => ("!", p.amber),
                    _ => ("i", p.text),
                };
                (format!("{mark} {text}"), col)
            })
            .collect();
        if lines.is_empty() {
            lines.push((t("The Game check found nothing missing on the card"), p.quiet));
        }
        if let Some(way) = &help.way {
            lines.push((way.clone(), p.soft));
        }
        let end = self.care_lines(c, &lines, x, y, w, bottom - self.s(10), 2);
        #[cfg(test)]
        {
            self.panel_laid = Some((top, bottom, end));
        }
        let _ = end;
        self.hints(c, keys);
    }

    fn quick_row_text(&mut self, row: QuickRow, raw_val: &str, inner: i32, name_px: u32, value_px: u32) -> (String, String, u32) {
        let raw_label = t(Self::quick_row_label(row));
        let max_val_w = (inner - self.text.width(Face::Body, name_px, &raw_label) - self.s(34)).max(60);
        let value_px = self.value_px(raw_val, value_px, max_val_w);
        let val = self.text.fit(Face::Body, value_px, raw_val, max_val_w);
        let vw = self.text.width(Face::Body, value_px, &val) + self.s(16);
        let label_max = (inner - vw - self.s(18)).max(40);
        let label = self.text.fit(Face::Body, name_px, &raw_label, label_max);
        (label, val, value_px)
    }

    /// Compact Quick settings overlay card over Home (Brightness, Wi-Fi + SSID, Sounds, Built-in player, Default look).
    fn paint_quick_settings(&mut self, c: &mut Canvas, r: usize) {
        let p = self.pal();
        let dim_to = if pocket_ui::palette::luminance(p.void) > 0.5 { mix(p.void, 0x000000, 140) } else { p.void };
        pocket_ui::gfx::mix_run(c.pixels_mut(), dim_to, 155);
        let rows = self.quick_rows();
        if rows.is_empty() {
            return;
        }
        let r = r.min(rows.len() - 1);
        let (retro, u) = (self.is_retro(), self.retro_u());
        let (title_px, name_px, value_px, small) = (self.tpx(Face::Title, 28), self.tpx(Face::Body, 23), self.tpx(Face::Body, 21), self.px(19));
        let pad = self.s(18);
        let top = self.s(54);
        let bottom = self.s(476);
        let values: Vec<(String, bool)> = rows.iter().map(|&row| self.quick_row_value(row)).collect();
        let longest_label = rows.iter().map(|&row| self.text.width(Face::Body, name_px, &t(Self::quick_row_label(row)))).max().unwrap_or(0);
        let longest_val = values.iter().map(|(v, _)| self.text.width(Face::Body, value_px, v)).max().unwrap_or(0);
        let need = longest_label + longest_val + 2 * pad + self.s(72);
        let cw = need.clamp(self.s(500), self.w - 2 * self.s(26));
        let cx = (self.w - cw) / 2;
        let title_cap = self.ink_up(Face::Title, title_px);
        let head = pad + title_cap + self.s(20);
        let name_cap = self.ink_up(Face::Body, name_px);
        let grown = self.s(54).max(name_cap * 2 + self.s(18));
        let room = bottom - top - head - pad;
        let pitch = grown.min(room / rows.len() as i32);
        let ch = head + pitch * rows.len() as i32 + pad;
        let cy = top + ((bottom - top - ch) / 2).max(0);

        art_fx::soft_shadow(c, cx + self.s(6), cy + self.s(8), cw, ch, self.s(12), 0.6, (0, self.h));
        crate::parity::chrome_panel(c, cx, cy, cw, ch, self.s(8), u, &p, retro);
        let lx = cx + pad + self.s(6);
        let inner = cw - 2 * pad - self.s(12);
        let base = cy + pad + title_cap;
        let sub = format!("START · {}", t("Settings"));
        let sw = self.text.width(Face::Body, small, &sub).min(inner / 2);
        let sub = self.text.fit(Face::Body, small, &sub, sw);
        self.text.draw_right(c, Face::Body, small, cx + cw - pad - self.s(6), base, p.quiet, &sub);
        let heading = self.text.fit(Face::Title, title_px, &t("Quick settings"), (inner - sw - self.s(14)).max(40));
        self.text.draw(c, Face::Title, title_px, lx, base, p.text, &heading);

        let mut y = cy + head;
        for (i, &row) in rows.iter().enumerate() {
            let chosen = i == r;
            let row_h = (pitch - self.s(6)).max(name_cap + self.s(8));
            if chosen {
                crate::parity::chrome_select(c, cx + pad, y, cw - 2 * pad, row_h, self.s(6), u, p.chip, p.ink, retro, true);
            }
            let rbase = y + (row_h + name_cap - self.ink_down(Face::Body, name_px)) / 2;
            let (raw_val, enabled) = &values[i];
            let (label, val, value_px) = self.quick_row_text(row, raw_val, inner, name_px, value_px);
            let ink = if chosen { p.ink } else if *enabled { p.text } else { p.quiet };
            self.text.draw(c, Face::Body, name_px, lx + self.s(18), rbase, ink, &label);
            let val_ink = if chosen { p.ink } else if *enabled { p.amber } else { p.quiet };
            self.text.draw_right(c, Face::Body, value_px, cx + cw - pad - self.s(10), rbase, val_ink, &val);
            y += pitch;
        }
        self.hints(c, &[("←/→", t("Change")), ("START", t("Settings")), ("B", t("Done"))]);
    }

    /// The Stickers sheet over the card's facts: each sticker with its picture and whether it is on the case.
    fn paint_stickers(&mut self, c: &mut Canvas, s: Shelf, r: usize) {
        let p = self.pal();
        let Some(it) = self.selected(s) else { return };
        let case = it.stickers;
        let (w, h) = (self.s(422), self.s(412));
        let (x, y) = (self.w - w - self.s(28), self.s(64));
        art_fx::soft_shadow(c, x + self.s(6), y + self.s(8), w, h, self.s(12), 0.6, (0, self.h));
        crate::parity::chrome_panel(c, x, y, w, h, self.s(8), self.retro_u(), &p, self.is_retro());
        let (head, px, row_h, pitch, icon) = (self.px(30), self.px(23), self.s(58), self.s(66), self.s(44));
        self.text.draw(c, Face::Title, head, x + self.s(20), y + self.s(44), p.text, &t("Stickers"));
        for (i, k) in StickerKind::ALL.iter().enumerate() {
            let ry = y + self.s(70) + i as i32 * pitch;
            if i == r {
                crate::parity::chrome_select(c, x + self.s(10), ry, w - self.s(20), row_h, self.s(6), self.retro_u(), p.chip, p.ink, self.is_retro(), false);
            }
            let sp = k.sprite();
            let f = (icon as f32 / sp.h.max(sp.w) as f32).min(2.0);
            let pic = pocket_ui::media::rescaled(&Pic::of(sp.w as i32, sp.h as i32, sp.px.clone()), f);
            art_fx::blit(c, &pic, x + self.s(22), ry + (row_h - pic.h) / 2, 256, (0, self.h));
            let mut label = t(k.label());
            if *k == StickerKind::Goty {
                label = format!("{label} {}", case.goty.unwrap_or_else(|| pocket_ui::case_stickers::default_year(None, this_year())));
            }
            let base = ry + self.s(37);
            let fitted = self.text.fit(Face::Body, px, &label, w - self.s(150));
            self.text.draw(c, Face::Body, px, x + self.s(82), base, if i == r { p.ink } else { p.text }, &fitted);
            let mark = if case.has(*k) { "[x]" } else { "[ ]" };
            self.text.draw_right(c, Face::Body, px, x + w - self.s(22), base, if case.has(*k) { p.amber } else { p.quiet }, mark);
        }
        let on = case.has(StickerKind::ALL[r]);
        self.hints(c, &[("A", if on { t("Take off") } else { t("Put on") }), ("B", t("Done"))]);
    }

    fn setting_value(&self, row: Row) -> String {
        let onoff = |b: bool| if b { t("On") } else { t("Off") };
        match row {
            Row::TextSize => t(self.settings.text_size.name()),
            Row::Brightness => self.pwm.as_deref().and_then(crate::system::level).map_or_else(|| t("Not here"), |l| format!("{l} / 10")),
            Row::Clock => self.allium_dir().and_then(|b| crate::system::ntp(&b)).map_or_else(|| t("Not set up"), onoff),
            Row::Ssh => self
                .allium_dir()
                .and_then(|b| crate::net::allium_service(&b, crate::net::AlliumService::Ssh))
                .map_or_else(|| t("Not set up"), onoff),
            Row::WebFileBrowser => self
                .allium_dir()
                .and_then(|b| crate::net::allium_service(&b, crate::net::AlliumService::WebFileBrowser))
                .map_or_else(|| t("Not set up"), onoff),
            Row::Ftp => self
                .allium_dir()
                .and_then(|b| crate::net::allium_service(&b, crate::net::AlliumService::Ftp))
                .map_or_else(|| t("Not set up"), onoff),
            Row::Sleep => match self.allium_dir().map_or(5, |b| crate::system::sleep_minutes(&b)) {
                0 => t("Off"),
                m => words::minutes(m),
            },
            Row::SystemInfo => self
                .sd
                .as_deref()
                .or(Some(self.data_dir.as_path()))
                .and_then(crate::system::free_bytes)
                .map_or_else(|| t("Open"), |b| format!("{} {}", pocket_ui::storage_space::size(b), t("free"))),
            Row::About => format!("{} {}", t("Version"), env!("CARGO_PKG_VERSION")),
            Row::Language => words::choice_name(self.settings.lang, self.auto_lang),
            Row::Letters => self.settings.style.name().to_string(),
            Row::Colours => t(self.settings.colours.name()),
            Row::LivedIn => onoff(self.settings.lived_in),
            Row::Companion => t(self.settings.companion.label()),
            Row::ClockFormat => t(self.settings.clock.label()),
            Row::Sounds => onoff(self.settings.sounds),
            Row::Sealed => onoff(self.settings.sealed),
            Row::JustPlayPicks => if self.settings.just_play_chance { t("Pure chance") } else { t("Smart") },
            Row::BuiltinPlayer => if self.settings.builtin_player { t("On (beta)") } else { t("Off") },
            Row::PlayerPicture => t(crate::core::Prefs::load(&self.data_dir).fit.name()),
            Row::PlayerLook => t(crate::core::Prefs::load(&self.data_dir).look.name()),
            Row::PlayerRewind => onoff(crate::core::Prefs::load(&self.data_dir).rewind),
            Row::PlayerAutoResume => onoff(crate::core::Prefs::load(&self.data_dir).auto_resume),
            Row::ShelfSpace => self.space.limit.map_or_else(|| t("Off"), words::room_for),
            Row::ConsoleLooks => {
                let n = crate::parity::customised_looks_count(&self.settings);
                if n == 0 { t("Default") } else { format!("{} ({n})", t("Custom")) }
            }
            Row::Wifi => onoff(self.wifi_on_now()),
            Row::PocketSync => t("Open"),
            Row::Romm => self.romm_value(),
            Row::BoxArt => self.boxart.value(self.settings.box_art),
            Row::OwnBoxArt => onoff(self.settings.ignore_imgs),
            Row::ScreenScraper => self.scraper.value(self.settings.screenscraper, &self.data_dir),
            Row::Home => if self.home_is_on() { "pocket-ui mini".to_string() } else { "Allium".to_string() },
            Row::Updates => self.updates.as_ref().map_or_else(|| format!("{} {}", t("Version"), env!("CARGO_PKG_VERSION")), |u| u.value()),
            Row::Allium => if self.allium_list { t("Open") } else { t("Not on the card") },
            Row::Battery => match self.battery.now() {
                Some(b) if b.charging => format!("{} % · {}", b.percent, t("Charging")),
                Some(b) => format!("{} %", b.percent),
                None => t("Not readable"),
            },
        }
    }

    fn wifi_about(&self) -> String {
        if let Some(e) = &self.wifi_error {
            return format!("{}: {}", t("Not switched"), t(e));
        }
        match (self.wifi_on_now(), (self.net_up)()) {
            (true, true) => format!("{} · {}", t("Connected"), t("Scan, connect and manage Wi-Fi networks")),
            (true, false) => t("Scan, connect and manage Wi-Fi networks"),
            (false, _) => format!("{} · {}", t("Off"), t("Scan, connect and manage Wi-Fi networks")),
        }
    }

    /// Wi-Fi scanner and manager page (`Screen::Wifi`): toggle row, status line, discovered & saved networks with
    /// signal bars and lock icons, Join hidden network, and on-screen keyboard for passwords and hidden SSIDs.
    fn paint_wifi(&mut self, c: &mut Canvas) {
        use crate::wifi_ui::{draw_lock_icon, draw_signal_bars, lock_icon_width, signal_bars_width, WifiMode, WifiOp, WifiStatus};

        // Snapshot page state first so we don't hold a borrow on `self.wifi_page` while calling `self.text` helpers.
        let Some(page) = self.wifi_page.as_mut() else { return };
        enum View {
            List {
                status: WifiStatus,
                op: WifiOp,
                error: Option<String>,
                on: bool,
                entries: Vec<crate::wifi_ui::NetworkEntry>,
                sel: usize,
                top: usize,
            },
            Keyboard {
                title: String,
                done_label: String,
                note: Option<String>,
                is_password: bool,
                show_password: bool,
                text: String,
                kb_row: usize,
                kb_col: usize,
                kb_shift: bool,
                kb_symbols: bool,
                rows: Vec<Vec<pocket_ui::keyboard::Key>>,
                kb_copy: pocket_ui::keyboard::Keyboard,
            },
        }

        let view = match &page.mode {
            WifiMode::List => View::List {
                status: page.mgr.status(),
                op: page.mgr.op(),
                error: page.mgr.error(),
                on: page.is_on_view(),
                entries: page.list_entries(),
                sel: page.sel,
                top: page.top,
            },
            WifiMode::Password { ssid, hidden, kb, show_password, note } => {
                let extra_note = note.clone().or_else(|| {
                    if *hidden {
                        Some(t("Leave empty for an open network"))
                    } else {
                        None
                    }
                });
                View::Keyboard {
                    title: format!("{} {ssid}", t("Password for")),
                    done_label: t("Connect"),
                    note: extra_note,
                    is_password: true,
                    show_password: *show_password,
                    text: kb.text.clone(),
                    kb_row: kb.row,
                    kb_col: kb.col,
                    kb_shift: kb.shift,
                    kb_symbols: kb.symbols,
                    rows: kb.rows(),
                    kb_copy: pocket_ui::keyboard::Keyboard {
                        text: String::new(),
                        row: kb.row,
                        col: kb.col,
                        shift: kb.shift,
                        symbols: kb.symbols,
                        search: kb.search,
                    },
                }
            }
            WifiMode::HiddenSsid { kb, note } => View::Keyboard {
                title: t("Hidden network"),
                done_label: t("Next"),
                note: note.clone(),
                is_password: false,
                show_password: true,
                text: kb.text.clone(),
                kb_row: kb.row,
                kb_col: kb.col,
                kb_shift: kb.shift,
                kb_symbols: kb.symbols,
                rows: kb.rows(),
                kb_copy: pocket_ui::keyboard::Keyboard {
                    text: String::new(),
                    row: kb.row,
                    col: kb.col,
                    shift: kb.shift,
                    symbols: kb.symbols,
                    search: kb.search,
                },
            },
        };

        match view {
            View::Keyboard {
                title,
                done_label,
                note,
                is_password,
                show_password,
                text: typed,
                kb_row,
                kb_col,
                kb_shift,
                kb_symbols,
                rows,
                kb_copy,
            } => {
                self.paint_wifi_keyboard(
                    c,
                    &t("Wi-Fi"),
                    &title,
                    &done_label,
                    note.as_deref(),
                    is_password,
                    show_password,
                    &typed,
                    kb_row,
                    kb_col,
                    kb_shift,
                    kb_symbols,
                    &rows,
                    &kb_copy,
                );
            }
            View::List { status, op, error, on, entries, sel, top } => {
                let p = self.pal();
                let l = self.s(LEFT);
                let (body, title_px, status_px) = (self.px(21), self.tpx(Face::Title, 37), self.tpx(Face::Body, 20));
                self.text.draw(c, Face::Body, body, l + self.s(4), self.s(34), p.quiet, "pocket-ui mini");
                let title_y = self.s(80).max(self.s(42) + self.ink_up(Face::Title, title_px));
                self.text.draw(c, Face::Title, title_px, l + self.s(4), title_y, p.text, &t("Wi-Fi"));

                let connected = |ssid: &str, ip: &Option<String>| {
                    let mut line = t("Connected");
                    if !ssid.is_empty() { line.push_str(&format!(" · {ssid}")); }
                    if let Some(ip) = ip { line.push_str(&format!(" · {ip}")); }
                    line
                };
                // Status line cleanly below title so long SSIDs + IPs never collide with title or clock.
                let (status_line, status_col) = match &op {
                    WifiOp::TurningOn => (t("Turning Wi-Fi on…"), p.amber),
                    WifiOp::TurningOff => (t("Turning Wi-Fi off…"), p.dust),
                    WifiOp::Reading => (t("Reading"), p.quiet),
                    WifiOp::Scanning => match &status {
                        WifiStatus::Connected { ssid, ip } => {
                            let base = connected(ssid, ip);
                            (format!("{base} · {}", t("Scanning…")), p.amber)
                        }
                        _ => (t("Scanning…"), p.amber),
                    },
                    WifiOp::Connecting(target) => (format!("{} {target}", t("Switching network…")), p.amber),
                    WifiOp::WaitingForIp(target) => (format!("{} {target}", t("Waiting for IP…")), p.amber),
                    WifiOp::Forgetting(target) => (format!("{} {target}", t("Forgetting…")), p.amber),
                    WifiOp::Idle => {
                        if let Some(err) = &error {
                            let col = if self.settings.colours == crate::settings::Colours::Light { p.amber } else { p.alert };
                            (err.clone(), col)
                        } else {
                            match &status {
                                WifiStatus::Off => (t("Off"), p.dust),
                                WifiStatus::Disconnected => (t("Not connected"), p.dust),
                                WifiStatus::Connected { ssid, ip } => (connected(ssid, ip), p.amber),
                            }
                        }
                    }
                };
                let status_y = title_y + self.ink_down(Face::Title, title_px) + self.s(8) + self.ink_up(Face::Body, status_px);
                let fitted_status = self.text.fit(Face::Body, status_px, &status_line, self.w - 2 * l - self.s(8));
                self.text.draw(c, Face::Body, status_px, l + self.s(4), status_y, status_col, &fitted_status);

                // Row list geometry.
                let top_y = status_y + self.ink_down(Face::Body, status_px) + self.s(14);
                let bottom_y = self.s(476);
                let (name_px, tag_px) = (self.tpx(Face::Title, 25), self.tpx(Face::Body, 19));
                let pitch = self
                    .tline(Face::Title, 25, self.s(50))
                    .max(self.ink_up(Face::Title, name_px) + self.ink_down(Face::Title, name_px) + self.s(18));
                let n = if on { 1 + entries.len() + 1 } else { 1 };
                let sel = sel.min(n.saturating_sub(1));
                let shown = ((bottom_y - top_y) / pitch).max(1) as usize;
                let shown = shown.min(n);
                let new_top = top.min(sel).max((sel + 1).saturating_sub(shown)).min(n - shown);
                if let Some(pg) = self.wifi_page.as_mut() {
                    pg.sel = sel;
                    pg.top = new_top;
                }

                let row_h = pitch - self.s(4);
                let text_x = l + self.s(10);
                let text_up = self.ink_up(Face::Title, name_px);
                let text_down = self.ink_down(Face::Title, name_px);
                let tag_up = self.ink_up(Face::Body, tag_px);
                let icon_u = self.s(2).max(2);
                let connecting_target = match &op {
                    WifiOp::Connecting(s) | WifiOp::WaitingForIp(s) => Some(s.as_str()),
                    _ => None,
                };

                for i in new_top..new_top + shown {
                    let y = top_y + (i - new_top) as i32 * pitch;
                    let chosen = i == sel;
                    if chosen {
                        crate::parity::chrome_select(
                            c,
                            l - self.s(8),
                            y,
                            self.w - 2 * l + self.s(16),
                            row_h,
                            self.s(6),
                            self.retro_u(),
                            p.chip,
                            p.ink,
                            self.is_retro(),
                            true,
                        );
                    }
                    let fg = if chosen { p.ink } else { p.text };
                    let base = y + row_h / 2 + (text_up - text_down) / 2;
                    let tag_base = y + row_h / 2 + tag_up / 2;
                    let mut rx = self.w - l - self.s(8);

                    if i == 0 {
                        let val = format!("< {} >", if on { t("On") } else { t("Off") });
                        let vw = self.text.width(Face::Body, tag_px, &val);
                        let label = self.text.fit(Face::Title, name_px, &t("Wi-Fi"), (rx - text_x - vw - self.s(16)).max(self.s(40)));
                        self.text.draw(c, Face::Title, name_px, text_x, base, fg, &label);
                        self.text.draw_right(c, Face::Body, tag_px, rx, tag_base, if chosen { p.ink } else { p.amber }, &val);
                    } else if i <= entries.len() {
                        let net = &entries[i - 1];
                        let icon_base = y + row_h / 2 + icon_u * 4;
                        if let Some(bars) = net.bars {
                            let bw = signal_bars_width(icon_u);
                            let active = if chosen {
                                p.ink
                            } else if net.connected {
                                p.amber
                            } else {
                                p.text
                            };
                            let dim = if chosen { pocket_ui::gfx::mix(p.chip, p.ink, 70) } else { p.band };
                            draw_signal_bars(c, rx - bw, icon_base, bars, active, dim, icon_u);
                            rx -= bw + self.s(12);
                        }
                        if net.secured {
                            let lw = lock_icon_width(icon_u);
                            let lock_fg = if chosen { p.ink } else { p.dust };
                            let lock_bg = if chosen { p.chip } else { p.void };
                            draw_lock_icon(c, rx - lw, icon_base, lock_fg, lock_bg, icon_u);
                            rx -= lw + self.s(12);
                        }
                        let is_conn_this = connecting_target.is_some_and(|s| s == net.ssid);
                        let tag = if is_conn_this {
                            t("Connecting…")
                        } else if net.connected {
                            t("Connected")
                        } else if net.saved && net.bars.is_none() && op == WifiOp::Idle && status == WifiStatus::Disconnected {
                            format!("{} · {}", t("Saved"), t("Out of range"))
                        } else if net.saved {
                            t("Saved")
                        } else if !net.secured {
                            t("No password")
                        } else {
                            String::new()
                        };
                        if !tag.is_empty() {
                            let tag_col = if chosen {
                                p.label_dust
                            } else if net.connected || is_conn_this {
                                p.amber
                            } else {
                                p.dust
                            };
                            let max_tag = ((rx - text_x) / 2).max(self.s(40));
                            let fitted_tag = self.text.fit(Face::Body, tag_px, &tag, max_tag);
                            let tw = self.text.width(Face::Body, tag_px, &fitted_tag);
                            self.text.draw_right(c, Face::Body, tag_px, rx, tag_base, tag_col, &fitted_tag);
                            rx -= tw + self.s(12);
                        }
                        let max_ssid = (rx - text_x).max(self.s(40));
                        let ssid_fit = self.text.fit(Face::Title, name_px, &net.ssid, max_ssid);
                        self.text.draw(c, Face::Title, name_px, text_x, base, fg, &ssid_fit);
                    } else {
                        let label = self.text.fit(Face::Title, name_px, &t("Join hidden network…"), (rx - text_x - self.s(24)).max(self.s(40)));
                        self.text.draw(c, Face::Title, name_px, text_x, base, if chosen { p.ink } else { p.soft }, &label);
                        self.text.draw_right(c, Face::Body, tag_px, rx, tag_base, if chosen { p.ink } else { p.dust }, ">");
                    }
                }

                // Helpful empty/off state note when nothing else fills the page.
                let note_y = top_y + shown as i32 * pitch + self.s(18);
                if note_y + self.s(24) <= bottom_y {
                    let msg = if !on {
                        Some(t("Wi-Fi is off. Press A to turn it on and scan for networks."))
                    } else if entries.is_empty() && op == WifiOp::Idle {
                        Some(t("No networks found. Try 2.4 GHz and WPA2."))
                    } else {
                        None
                    };
                    if let Some(msg) = msg {
                        let step = self.tline(Face::Body, 19, self.s(26));
                        for (idx, line) in self.text.wrap_at_most(Face::Body, tag_px, &msg, self.w - 2 * l - self.s(16), 2).iter().enumerate() {
                            self.text.draw(c, Face::Body, tag_px, text_x, note_y + idx as i32 * step, p.dust, line);
                        }
                    }
                }

                // Scrollbar when more rows exist than fit.
                if shown < n {
                    let (bx, by, bh) = (self.w - l + self.s(14), top_y, shown as i32 * pitch - self.s(4));
                    let (from, len) = (bh * new_top as i32 / n as i32, (bh * shown as i32 / n as i32).max(self.s(18)));
                    c.rect(bx, by, self.s(4).max(2), bh, p.chip);
                    c.rect(bx, by + from.min(bh - len), self.s(4).max(2), len, p.select);
                }

                // Context-sensitive hints bar.
                let mut keys: Vec<(&str, String)> = Vec::new();
                if sel == 0 {
                    keys.push(("A", if on { t("Turn off") } else { t("Turn on") }));
                } else if on && sel <= entries.len() {
                    keys.push(("A", t("Connect")));
                    if entries[sel - 1].saved {
                        keys.push(("X", t("Forget")));
                    }
                } else if on {
                    keys.push(("A", t("Open")));
                }
                if on {
                    keys.push(("Y", t("Scan")));
                }
                keys.push(("B", t("Back")));
                self.hints(c, &keys);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    /// The "Where was I?" keyboard (`Screen::Note`): the game's name over it, the line typed in the field, what the line
    /// is for under it, the Wi-Fi page's keys.
    fn paint_note(&mut self, c: &mut Canvas, s: Shelf) {
        let Some(kb) = self.note_kb.as_ref() else {
            self.screen = Screen::Card(s);
            return self.paint_card(c, s, None);
        };
        let (typed, row, col, shift, symbols, rows) = (kb.text.clone(), kb.row, kb.col, kb.shift, kb.symbols, kb.rows());
        let copy = pocket_ui::keyboard::Keyboard { text: String::new(), row, col, shift, symbols, search: false };
        let title = self.selected(s).map_or_else(|| t("Where was I?"), |it| it.title);
        let help = if typed.is_empty() { t("A short line for next time") } else { format!("{}/{}", typed.chars().count(), crate::whereami::MAX_CHARS) };
        self.paint_wifi_keyboard(c, &t("Where was I?"), &title, &t("Save"), Some(&help), false, true, &typed, row, col, shift, symbols, &rows, &copy);
    }

    fn paint_wifi_keyboard(
        &mut self,
        c: &mut Canvas,
        kicker: &str,
        title: &str,
        done_label: &str,
        note: Option<&str>,
        is_password: bool,
        show_password: bool,
        typed: &str,
        kb_row: usize,
        kb_col: usize,
        kb_shift: bool,
        kb_symbols: bool,
        rows: &[Vec<pocket_ui::keyboard::Key>],
        kb_copy: &pocket_ui::keyboard::Keyboard,
    ) {
        use pocket_ui::keyboard::{Key as KbKey, Special};
        let p = self.pal();
        let l = self.s(LEFT);
        let usable_w = self.w - 2 * l;

        // Compact header so the 5-row keyboard fits comfortably even on 640x480 Large.
        let body_px = self.px(20);
        self.text.draw(c, Face::Body, body_px, l + self.s(2), self.s(30), p.quiet, kicker);
        let title_px = self.tpx(Face::Title, 28);
        let title_y = self.s(64).max(self.s(38) + self.ink_up(Face::Title, title_px));
        let fitted_title = self.text.fit(Face::Title, title_px, title, usable_w - self.s(4));
        self.text.draw(c, Face::Title, title_px, l + self.s(2), title_y, p.text, &fitted_title);

        // Input box.
        let field_px = self.tpx(Face::Title, 26);
        let field_up = self.ink_up(Face::Title, field_px);
        let field_down = self.ink_down(Face::Title, field_px);
        let field_y = title_y + self.ink_down(Face::Title, title_px) + self.s(8);
        let field_h = (field_up + field_down + self.s(18)).max(self.s(46));
        crate::parity::chrome_window(c, l, field_y, usable_w, field_h, self.s(6), self.retro_u(), p.pill, p.select, p.void, self.is_retro());

        // Optional Show/Hide badge on the right side of the password box.
        let badge_px = self.px(18);
        let mut right_reserve = self.s(18);
        if is_password {
            let badge = format!("[SEL {}]", if show_password { t("Hide") } else { t("Show") });
            let bw = self.text.width(Face::Body, badge_px, &badge);
            let bx = l + usable_w - self.s(14);
            let b_base = field_y + field_h / 2 + self.ink_up(Face::Body, badge_px) / 2;
            self.text.draw_right(c, Face::Body, badge_px, bx, b_base, p.dust, &badge);
            right_reserve = bw + self.s(28);
        }

        // Displayed text (plain or masked) keeping the trailing end visible next to the caret.
        let shown_full: String = if is_password && !show_password {
            let mask_ch = if self.text.has_glyph(Face::Title, '•') { '•' } else { '*' };
            std::iter::repeat_n(mask_ch, typed.chars().count()).collect()
        } else {
            typed.to_string()
        };
        let max_text_w = (usable_w - self.s(28) - right_reserve).max(self.s(40));
        let shown = if self.text.width(Face::Title, field_px, &shown_full) <= max_text_w {
            shown_full
        } else {
            let chars: Vec<char> = shown_full.chars().collect();
            let mut keep = chars.len();
            while keep > 0 {
                let tail: String = chars[chars.len() - keep..].iter().collect();
                let candidate = format!("…{tail}");
                if self.text.width(Face::Title, field_px, &candidate) <= max_text_w {
                    break;
                }
                keep -= 1;
            }
            let tail: String = chars[chars.len() - keep..].iter().collect();
            format!("…{tail}")
        };
        let field_base = field_y + field_h / 2 + (field_up - field_down) / 2;
        let tx = l + self.s(14);
        let tw = self.text.draw(c, Face::Title, field_px, tx, field_base, p.text, &shown);
        // Caret right after last character.
        let caret_h = (field_up + field_down).max(self.s(20));
        let caret_y = field_y + (field_h - caret_h) / 2;
        c.rect(tx + tw + self.s(3), caret_y, self.s(3).max(2), caret_h, p.amber);

        // Optional helper/error note line directly below the field box.
        let note_px = self.px(18);
        let mut kb_top = field_y + field_h + self.s(10);
        if let Some(msg) = note {
            let note_y = kb_top + self.ink_up(Face::Body, note_px);
            let fitted = self.text.fit(Face::Body, note_px, msg, usable_w);
            self.text.draw(c, Face::Body, note_px, l + self.s(4), note_y, p.amber, &fitted);
            kb_top = note_y + self.ink_down(Face::Body, note_px) + self.s(8);
        }

        // 5-row on-screen keyboard grid cleanly above the hint bar (`self.s(488)`).
        let kb_bottom = self.s(476);
        let gap = self.s(6).max(4);
        let nrows = rows.len().max(1) as i32;
        let key_h = ((kb_bottom - kb_top - (nrows - 1) * gap) / nrows).clamp(self.s(34), self.s(62));
        let char_px = self.tpx(Face::Body, 22).min(((key_h as u32) * 56 / 100).max(14));
        let spec_px = self.tpx(Face::Body, 19).min(((key_h as u32) * 48 / 100).max(13));
        let char_up = self.ink_up(Face::Body, char_px);
        let spec_up = self.ink_up(Face::Body, spec_px);
        let unit_w = (usable_w - 9 * gap) / 10;

        for (r, row) in rows.iter().enumerate() {
            let y = kb_top + r as i32 * (key_h + gap);
            let widths: Vec<i32> = if r == 4 {
                let shares = [16, 16, 28, 16, 24];
                let avail = usable_w - gap * (row.len().saturating_sub(1) as i32);
                shares.iter().take(row.len()).map(|s| avail * s / 100).collect()
            } else {
                vec![unit_w; row.len()]
            };
            let total_w: i32 = widths.iter().sum::<i32>() + gap * (widths.len().saturating_sub(1) as i32);
            let mut x = l + (usable_w - total_w) / 2;

            for (col, key) in row.iter().enumerate() {
                let kw = widths[col];
                let selected = r == kb_row && col == kb_col;
                let active = (matches!(key, KbKey::Special(Special::Shift)) && kb_shift)
                    || (matches!(key, KbKey::Special(Special::Symbols)) && kb_symbols);
                let bg = if selected {
                    p.select
                } else if active {
                    p.band
                } else {
                    p.pill
                };
                crate::parity::chrome_keycap(c, x, y, kw, key_h, self.s(4), self.retro_u(), bg, self.is_retro());
                let raw_label = crate::wifi_ui::kb_key_label(*key, kb_copy, done_label);
                let (kpx, kup) = if matches!(key, KbKey::Char(_)) { (char_px, char_up) } else { (spec_px, spec_up) };
                let label = self.text.fit(Face::Body, kpx, &raw_label, (kw - self.s(6)).max(self.s(12)));
                let lw = self.text.width(Face::Body, kpx, &label);
                let fg = if selected {
                    p.ink
                } else if active {
                    p.amber
                } else {
                    p.text
                };
                self.text.draw(c, Face::Body, kpx, x + (kw - lw) / 2, y + key_h / 2 + kup / 2, fg, &label);
                x += kw + gap;
            }
        }

        let b_hint = if typed.is_empty() { t("Back") } else { t("Delete") };
        // START (done) right after A: a narrow bar drops Symbols and Shift first, never the way to finish.
        let hints = vec![
            ("A", t("Type")),
            ("START", done_label.to_string()),
            ("B", b_hint),
            ("X", t("Shift")),
            ("Y", t("Symbols")),
        ];
        self.hints(c, &hints);
    }

    fn romm_value(&self) -> String {
        use crate::romm::Status;
        match self.romm.status() {
            Status::NotSetUp => t("Not set up"),
            Status::NoWifi => t("Waits for Wi-Fi"),
            Status::Reading => t("Reading"),
            Status::Syncing { done, total } => format!("{done} / {total}"),
            Status::Ready { .. } => t("Open"),
            Status::Failed(_) => t("Not reached"),
        }
    }

    /// What is said of the save sync after a run. The switch as it is now comes first: a run may end after it was moved.
    fn synced_words(&self, synced: Option<crate::romm::Synced>) -> String {
        if !self.settings.romm_saves {
            return t("Save sync off");
        }
        synced.map_or_else(|| format!("{}: {}", t("Saves"), t("next time")), |s| saves_line(&s))
    }

    fn romm_about(&self) -> String {
        use crate::romm::Status;
        match self.romm.status() {
            Status::NotSetUp => t("Your server and token in .pocket-mini/romm.json"),
            Status::NoWifi => t("Saves and games from your RomM server, when Wi-Fi is on"),
            Status::Reading | Status::Syncing { .. } => t("Reading your RomM server"),
            Status::Ready { synced } => {
                let n = self.romm.list.lock().unwrap().as_ref().map_or(0, |l| crate::romm::missing(l, &self.systems).len());
                let saves = self.synced_words(synced);
                format!("{saves} · {} {n}", t("Not on the card:"))
            }
            Status::Failed(f) => romm_words(&f),
        }
    }

    /// Measures the unconfigured RomM setup card layout and steps body copy down if Large text would overflow vertically.
    fn romm_setup_plan(&mut self) -> (i32, u32, u32, u32, u32, i32, i32, i32, i32, i32, i32, i32, Vec<String>, Vec<String>, i32, i32) {
        let large = self.settings.text_size == crate::settings::TextSize::Large;
        let (top_limit, bottom_limit) = (self.s(104), self.s(478));
        let avail = bottom_limit - top_limit;
        let l = self.s(LEFT);
        let cw = self.w - 2 * l;
        let pad = if large { self.s(14) } else { self.s(18) };
        let inner = cw - 2 * pad;
        let (head_px, code_px, small_px) = (self.tpx(Face::Title, 25), self.px(19), self.px(19));
        let (head_up, head_dn) = (self.ink_up(Face::Title, head_px), self.ink_down(Face::Title, head_px));
        let (code_up, code_dn) = (self.ink_up(Face::Body, code_px), self.ink_down(Face::Body, code_px));
        let (small_up, small_dn) = (self.ink_up(Face::Body, small_px), self.ink_down(Face::Body, small_px));
        let code_step = (code_up + code_dn + self.s(5)).max(self.s(21));
        let small_step = (small_up + small_dn + self.s(5)).max(self.s(21));
        let code_pad = self.s(9);
        let code_h = 2 * code_pad + 3 * code_step;
        let gap_sm = if large { self.s(8) } else { self.s(12) };
        let step2 = self.text.wrap_at_most(Face::Body, small_px, &t("Or use user and password, then open RomM with Wi-Fi on."), inner, 2);

        let mut body_px = self.tpx(Face::Body, 20);
        let mut body_up = self.ink_up(Face::Body, body_px);
        let mut body_dn = self.ink_down(Face::Body, body_px);
        let mut body_step = (body_up + body_dn + self.s(5)).max(self.s(22));
        let mut step1 = self.text.wrap_at_most(Face::Body, body_px, &t("Create this file on your SD card:"), inner, 2);
        let gap_code = self.s(6);
        let step2_h = step2.len() as i32 * small_step;
        let calc = |s1_len: usize, b_step: i32| {
            2 * pad
                + head_up
                + head_dn
                + gap_sm
                + s1_len as i32 * b_step
                + gap_code
                + code_h
                + gap_sm
                + step2_h
        };
        let mut want_h = calc(step1.len(), body_step);
        if want_h > avail {
            body_px = self.px(19);
            body_up = self.ink_up(Face::Body, body_px);
            body_dn = self.ink_down(Face::Body, body_px);
            body_step = (body_up + body_dn + self.s(5)).max(self.s(21));
            step1 = self.text.wrap_at_most(Face::Body, body_px, &t("Create this file on your SD card:"), inner, 2);
            want_h = calc(step1.len(), body_step);
        }
        (pad, head_px, body_px, code_px, small_px, head_up, head_dn, body_up, body_step, code_step, small_step, code_h, step1, step2, want_h, avail)
    }

    /// Clear setup explanation shown when opening Settings > RomM without `.pocket-mini/romm.json`.
    fn paint_romm_setup(&mut self, c: &mut Canvas) {
        let p = self.pal();
        let l = self.s(LEFT);
        let (retro, u) = (self.is_retro(), self.retro_u());
        let (body, title) = (self.px(21), self.px(37));
        let crumb = format!("pocket-ui mini · {}", t("Games & player"));
        self.crumb(c, &crumb);
        self.text.draw(c, Face::Title, title, l + self.s(4), self.s(86), p.text, "RomM");

        let large = self.settings.text_size == crate::settings::TextSize::Large;
        let (top_limit, _) = (self.s(104), self.s(478));
        let (cx, cw) = (l, self.w - 2 * l);
        let (pad, head_px, body_px, code_px, small_px, head_up, head_dn, body_up, body_step, code_step, small_step, code_h, step1, step2, want_h, avail) =
            self.romm_setup_plan();
        let inner = cw - 2 * pad;
        let code_up = self.ink_up(Face::Body, code_px);
        let (small_up, small_dn) = (self.ink_up(Face::Body, small_px), self.ink_down(Face::Body, small_px));
        let code_pad = self.s(9);
        let gap_sm = if large { self.s(8) } else { self.s(12) };

        let ch = want_h.min(avail);
        let cy = top_limit + ((avail - ch) / 2).max(0);
        crate::parity::chrome_panel(c, cx, cy, cw, ch, self.s(8), u, &p, retro);

        let lx = cx + pad;
        let mut y = cy + pad + head_up;
        let heading = self.text.fit(Face::Title, head_px, &t("RomM is not set up yet"), inner);
        self.text.draw(c, Face::Title, head_px, lx, y, p.amber, &heading);
        y += head_dn + gap_sm + body_up;
        for line in &step1 {
            self.text.draw(c, Face::Body, body_px, lx, y, p.text, line);
            y += body_step;
        }
        let box_y = y - body_up + self.s(4);
        c.rect(lx, box_y, inner, code_h, p.void);
        c.frame(lx, box_y, inner, code_h, self.s(1).max(1), p.band);
        let code_lines = [
            (".pocket-mini/romm.json", p.amber),
            (r#"{"server": "http://192.168.1.20:8080","#, p.chalk),
            (r#" "token": "your-api-token"}"#, p.chalk),
        ];
        let mut cy_line = box_y + code_pad + code_up;
        for (line, colour) in code_lines {
            let fitted = self.text.fit(Face::Body, code_px, line, inner - 2 * code_pad);
            self.text.draw(c, Face::Body, code_px, lx + code_pad, cy_line, colour, &fitted);
            cy_line += code_step;
        }
        let mut fy = box_y + code_h + gap_sm + small_up;
        let card_floor = cy + ch - pad;
        for line in &step2 {
            if fy + small_dn <= card_floor {
                self.text.draw(c, Face::Body, small_px, lx, fy, p.dust, line);
            }
            fy += small_step;
        }
        self.hints(c, &[("B", t("Back"))]);
    }

    /// What the RomM page says while saves wait for a choice: the first game by name ("+1" for each further one; on a
    /// line of its own where it does not fit), then what that means, wrapped. True: a line that names what waits.
    /// Empty: nothing waits, or the save sync is off.
    fn two_saves_lines(&mut self) -> Vec<(String, bool)> {
        let waiting = self.romm.choose.lock().unwrap().clone();
        if waiting.is_empty() || !self.settings.romm_saves {
            return Vec::new();
        }
        let (px, width) = (self.tpx(Face::Body, 19), self.w - 2 * self.s(LEFT));
        let head = format!("{}:", t("Two different saves"));
        let mut lines = match waiting.iter().find(|n| !n.is_empty()) {
            Some(first) => {
                let more = if waiting.len() > 1 { format!(" +{}", waiting.len() - 1) } else { String::new() };
                let whole = format!("{head} {first}{more}");
                if self.text.width(Face::Body, px, &whole) <= width {
                    vec![(whole, true)]
                } else {
                    let room = width - self.text.width(Face::Body, px, &more);
                    vec![(head, true), (format!("{}{more}", self.text.fit(Face::Body, px, first, room)), true)]
                }
            }
            // Noted before names were kept, and no run since: how many.
            None => vec![(format!("{head} {}", waiting.len()), true)],
        };
        let meaning = self.text.wrap(Face::Body, px, &t("Not synced. This Pocket can't choose. Check the saves in RomM."), width);
        lines.extend(meaning.into_iter().map(|line| (line, false)));
        lines
    }

    /// The RomM page: the save sync's switch, then the server's games not on the card (A downloads one).
    fn paint_romm(&mut self, c: &mut Canvas, r: usize) {
        if self.romm.config.is_none() {
            return self.paint_romm_setup(c);
        }
        use crate::romm::Status;
        let p = self.pal();
        let l = self.s(LEFT);
        let (body, title, small) = (self.px(21), self.px(37), self.px(19));
        self.text.draw(c, Face::Body, body, l + self.s(4), self.s(34), p.quiet, "pocket-ui mini");
        self.text.draw(c, Face::Title, title, l + self.s(4), self.s(86), p.text, "RomM");
        if let Some(cfg) = &self.romm.config {
            let server = self.text.fit(Face::Body, small, pocket_ui::romm::shown_server(&cfg.server), self.w / 2 - self.s(40));
            let x = l + self.s(14) + self.text.width(Face::Title, title, "RomM");
            self.text.draw(c, Face::Body, small, x, self.s(86), p.dust, &server);
        }
        let games = self.romm_games();
        let n = games.len() + 1;
        let r = r.min(n - 1);
        let pitch = self.s(52);
        let top_y = self.s(110);
        // What the server said, or why there is nothing to show (never an empty page).
        let status = self.romm.status();
        let ready = matches!(status, Status::Ready { .. });
        let note = match status {
            Status::Ready { .. } if games.is_empty() => t("Every game of your server for this card is on it"),
            Status::Ready { synced } => self.synced_words(synced),
            Status::NoWifi => t("Turn on Wi-Fi to see your RomM games"),
            Status::Reading | Status::Syncing { .. } => t("Reading your RomM server"),
            Status::NotSetUp => t("Your server and token in .pocket-mini/romm.json"),
            Status::Failed(f) => romm_words(&f),
        };
        // Saves that wait for a choice take the sync summary's place; without a list the reason stays above them.
        let two = self.two_saves_lines();
        let line_px = if two.is_empty() { small } else { self.tpx(Face::Body, 19) };
        let line_h = self.ink_up(Face::Body, line_px) + self.ink_down(Face::Body, line_px) + self.s(4);
        // The first line's letters start below the last row, at Large too.
        let first = self.s(22).max(self.ink_up(Face::Body, line_px) + self.s(2));
        let under: Vec<(String, bool)> = if two.is_empty() {
            vec![(self.text.fit(Face::Body, line_px, &note, self.w - 2 * l), false)]
        } else if ready {
            two
        } else {
            let why = self.text.wrap(Face::Body, line_px, &note, self.w - 2 * l);
            // The reason goes above them where both end above the button hints; what waits comes first.
            let room = ((self.s(470) - top_y - pitch - first) / line_h + 1).max(0) as usize;
            let why = if why.len() + two.len() <= room { why } else { Vec::new() };
            why.into_iter().map(|line| (line, false)).chain(two).collect()
        };
        let below = (under.len() as i32 - 1) * line_h + first - self.s(22);
        let shown = (((self.s(488) - self.s(40)) - top_y - below) / pitch).max(1) as usize;
        let shown = shown.min(n);
        let top = self.romm_top.min(r).max((r + 1).saturating_sub(shown)).min(n - shown);
        self.romm_top = top;
        let running = self.romm.download.as_ref().map(|d| (d.game.id, d.progress.fraction(), d.result.lock().unwrap().clone()));
        let (name_px, value_px) = (self.px(25), self.px(21));
        for i in top..top + shown {
            let y = top_y + (i - top) as i32 * pitch;
            if i == r {
                crate::parity::chrome_select(c, l - self.s(8), y, self.w - 2 * l + self.s(16), pitch - self.s(4), self.s(6), self.retro_u(), p.chip, p.ink, self.is_retro(), false);
            }
            let ink = if i == r { p.ink } else { p.text };
            let base = y + pitch / 2 + self.s(6);
            if i == r {
                // Retro's pixel cursor beside the chosen row's name, as on every Settings page.
                self.row_cursor(c, l - self.s(8), base, name_px);
            }
            let (name, value) = if i == 0 {
                (t("Save sync"), format!("< {} >", if self.settings.romm_saves { t("On") } else { t("Off") }))
            } else {
                let g = &games[i - 1];
                let v = match &running {
                    Some((id, f, None)) if *id == g.id => format!("{} %", (f * 100.0) as u32),
                    Some((id, _, Some(Err(e)))) if *id == g.id => romm_words(e),
                    _ => format!("{} · {}", pocket_ui::system_names::spine_name(&g.system, &crate::library::full_name(&g.system)), pocket_ui::storage_space::size(g.size)),
                };
                (g.name.clone(), v)
            };
            let vw = self.text.width(Face::Body, value_px, &value);
            let name = self.text.fit(Face::Title, name_px, &name, self.w - 2 * l - vw - self.s(30));
            self.text.draw(c, Face::Title, name_px, l + self.s(6), base, ink, &name);
            self.text.draw_right(c, Face::Body, value_px, self.w - l - self.s(6), base, if i == r { p.ink } else { p.amber }, &value);
        }
        // Under the rows.
        let note_y = top_y + shown as i32 * pitch + first;
        for (i, (line, warn)) in under.iter().enumerate() {
            self.text.draw(c, Face::Body, line_px, l + self.s(6), note_y + i as i32 * line_h, if *warn { p.amber } else { p.dust }, line);
        }
        if shown < n {
            let (bx, by, bh) = (self.w - l + self.s(14), top_y, shown as i32 * pitch - self.s(4));
            let (from, len) = (bh * top as i32 / n as i32, bh * shown as i32 / n as i32);
            c.rect(bx, by, self.s(4).max(2), bh, p.chip);
            c.rect(bx, by + from, self.s(4).max(2), len, p.select);
        }
        let a = if r == 0 {
            t("Change")
        } else if running.as_ref().is_some_and(|(id, _, res)| res.is_none() && *id == games[r - 1].id) {
            t("Stop")
        } else {
            t("Download")
        };
        self.hints(c, &[("A", a), ("B", t("Back"))]);
    }

    /// The Pocket Sync page (`pocket_sync_ui`): the list (pairing row, recent games), looking for handhelds, the code, a
    /// running action, the choice when a game was played on both. Sizes follow the text size; long lines are fitted or
    /// wrapped to two lines; a page with nothing to list says what to do.
    fn paint_pocket_sync(&mut self, c: &mut Canvas) {
        let Some(mut page) = self.pocket_sync_page.take() else { return };
        self.paint_pocket_sync_page(c, &mut page);
        self.pocket_sync_page = Some(page);
    }

    fn paint_pocket_sync_page(&mut self, c: &mut Canvas, page: &mut crate::pocket_sync_ui::Page) {
        use crate::pocket_sync_ui::View;
        let p = self.pal();
        let l = self.s(LEFT);
        let (body, title) = (self.px(21), self.px(37));
        let crumb = format!("pocket-ui mini · {}", t("Settings"));
        self.crumb(c, &crumb);
        let peer = page.peer.as_ref().map(|p| p.name.clone());
        let heading = match &page.view {
            View::Code { found, .. } => format!("{} {}", t("Code from"), found.name),
            View::Ask { .. } => t("Played on both handhelds"),
            _ => t("Pocket Sync"),
        };
        let heading = self.text.fit(Face::Title, title, &heading, self.w - 2 * l);
        self.text.draw(c, Face::Title, title, l + self.s(4), self.s(86), p.text, &heading);
        let (name_px, value_px, small) = (self.tpx(Face::Title, 25), self.tpx(Face::Body, 21), self.tpx(Face::Body, 19));
        let pitch = (self.s(18) + self.ink_up(Face::Title, name_px) + self.ink_down(Face::Title, name_px)).max(self.s(52));
        let line_h = self.ink_up(Face::Body, small) + self.ink_down(Face::Body, small) + self.s(8);
        let top_y = self.s(110);
        let note_y = self.s(486) - 3 * line_h - self.s(8);
        // The rows of this view: (name, value).
        let rows: Vec<(String, String)> = match &page.view {
            View::List => {
                let mut v = vec![match &peer {
                    Some(n) => (t("Paired with"), n.clone()),
                    None => (t("Pair with a handheld"), t("Not paired")),
                }];
                if peer.is_some() {
                    v.extend(page.games.iter().map(|g| {
                        let sys = pocket_ui::system_names::spine_name(&g.system, &crate::library::full_name(&g.system));
                        (g.title.clone(), if g.romm { "RomM".to_string() } else { g.state.as_deref().map_or(sys, t) })
                    }));
                }
                v
            }
            View::Found(list) => list
                .iter()
                .map(|f| (f.name.clone(), if f.compatible() { f.addr.ip().to_string() } else { t("Update needed") }))
                .collect(),
            View::Ask { .. } => vec![
                (t("Keep this handheld's save"), String::new()),
                (format!("{} {}", t("Use the save from"), peer.clone().unwrap_or_default()), String::new()),
                (t("Keep both"), String::new()),
            ],
            _ => Vec::new(),
        };
        let n = rows.len();
        if n > 0 {
            let r = page.sel.min(n - 1);
            let shown = (((note_y - self.s(8)) - top_y) / pitch).max(1) as usize;
            let shown = shown.min(n);
            let top = page.top.min(r).max((r + 1).saturating_sub(shown)).min(n - shown);
            page.top = top;
            for (i, (name, value)) in rows.iter().enumerate().skip(top).take(shown) {
                let y = top_y + (i - top) as i32 * pitch;
                if i == r {
                    crate::parity::chrome_select(c, l - self.s(8), y, self.w - 2 * l + self.s(16), pitch - self.s(4), self.s(6), self.retro_u(), p.chip, p.ink, self.is_retro(), false);
                }
                let ink = if i == r { p.ink } else { p.text };
                let base = y + (pitch - self.s(4)) / 2 + (self.ink_up(Face::Title, name_px) - self.ink_down(Face::Title, name_px)) / 2;
                if i == r {
                    // Retro's pixel cursor beside the chosen row's name, as on every Settings page.
                    self.row_cursor(c, l - self.s(8), base, name_px);
                }
                let value = self.text.fit(Face::Body, value_px, value, (self.w - 2 * l) / 2);
                let vw = if value.is_empty() { 0 } else { self.text.width(Face::Body, value_px, &value) + self.s(16) };
                let name = self.text.fit(Face::Title, name_px, name, self.w - 2 * l - vw - self.s(12));
                self.text.draw(c, Face::Title, name_px, l + self.s(6), base, ink, &name);
                if !value.is_empty() {
                    self.text.draw_right(c, Face::Body, value_px, self.w - l - self.s(6), base, if i == r { p.ink } else { p.amber }, &value);
                }
            }
            if shown < n {
                let (bx, by, bh) = (self.w - l + self.s(14), top_y, shown as i32 * pitch - self.s(4));
                let (from, len) = (bh * top as i32 / n as i32, bh * shown as i32 / n as i32);
                c.rect(bx, by, self.s(4).max(2), bh, p.chip);
                c.rect(bx, by + from, self.s(4).max(2), len, p.select);
            }
        }
        if let View::Code { digits, at, .. } = &page.view {
            let dpx = self.tpx(Face::Title, 37);
            let up = self.ink_up(Face::Title, dpx);
            let bh = up + self.ink_down(Face::Title, dpx) + self.s(24);
            let bw = (self.text.width(Face::Title, dpx, "0") + self.s(24)).max(self.s(52));
            let gap = self.s(12);
            let x0 = (self.w - (6 * bw + 5 * gap)) / 2;
            let y = top_y + self.s(30);
            for (i, d) in digits.iter().enumerate() {
                let x = x0 + i as i32 * (bw + gap);
                if i == *at {
                    crate::parity::chrome_select(c, x, y, bw, bh, self.s(6), self.retro_u(), p.chip, p.ink, self.is_retro(), false);
                } else {
                    c.rect(x, y + bh - self.s(4), bw, self.s(4).max(2), p.chip);
                }
                let ds = d.to_string();
                let dw = self.text.width(Face::Title, dpx, &ds);
                self.text.draw(c, Face::Title, dpx, x + (bw - dw) / 2, y + self.s(12) + up, if i == *at { p.ink } else { p.text }, &ds);
            }
        }
        // Under the rows: what happened, or what to do (never an empty page).
        let note = match (&page.view, &page.line) {
            (View::Working(w), _) => format!("{} …", t(w)),
            (View::Finding, _) => t("Looking for handhelds that show a code"),
            (View::List | View::Code { .. } | View::Found(_), Some(line)) => t(line),
            (View::List, None) if peer.is_none() => t("On the other handheld: Pocket Sync, Pair a Pocket"),
            (View::List, None) if page.games.is_empty() => t("Play a Game Boy, GBA, NES or SNES game first. It shows up here"),
            (View::List, None) => t("A syncs the save of the chosen game. Replaced saves go to sync-backups"),
            (View::Found(list), None) if list.is_empty() => t("No handheld shows a code yet. Open Pair a Pocket there"),
            (View::Found(list), None) if list.get(page.sel).is_some_and(|f| !f.compatible()) => t("Update pocket-ui on both handhelds to sync."),
            (View::Found(_), None) => t("Choose the handheld that shows the code"),
            (View::Code { .. }, None) => t("Up and Down change a digit, A goes on"),
            (View::Ask { q, .. }, _) => {
                // When each was saved: the clock only for showing (the choice is the player's).
                let when = |s: u64| {
                    let full = crate::core::saves::when_text(std::time::UNIX_EPOCH + std::time::Duration::from_secs(s));
                    let today = crate::core::saves::when_text(std::time::SystemTime::now());
                    match (full.split_once(" · "), today.split_once(" · ")) {
                        (Some((d, h)), Some((td, _))) if d == td => h.to_string(),
                        _ => full,
                    }
                };
                format!("{} {} · {}: {}", t("Here:"), when(q.here.mtime), peer.clone().unwrap_or_default(), when(q.there.mtime))
            }
        };
        let at = if matches!(page.view, View::Working(_) | View::Finding) { top_y + self.s(20) } else { note_y };
        let lines = self.text.wrap_at_most(Face::Body, small, &note, self.w - 2 * l - self.s(12), 3);
        for (i, line) in lines.iter().enumerate() {
            let base = at + self.ink_up(Face::Body, small) + i as i32 * line_h;
            self.text.draw(c, Face::Body, small, l + self.s(6), base, p.dust, line);
        }
        let keys: Vec<(&str, String)> = match &page.view {
            View::List if page.sel == 0 && peer.is_some() => vec![("A", t("Pair again")), ("X", t("Forget")), ("B", t("Back"))],
            View::List if page.sel == 0 => vec![("A", t("Pair")), ("B", t("Back"))],
            View::List => vec![("A", t("Sync")), ("B", t("Back"))],
            View::Finding | View::Working(_) => vec![("B", t("Stop"))],
            View::Found(list) if list.is_empty() => vec![("A", t("Look again")), ("B", t("Back"))],
            View::Found(list) if list.get(page.sel).is_some_and(|f| !f.compatible()) => vec![("Y", t("Look again")), ("B", t("Back"))],
            View::Found(_) => vec![("A", t("Choose")), ("Y", t("Look again")), ("B", t("Back"))],
            View::Code { at, .. } => vec![("↑/↓", t("Digit")), ("A", if *at < 5 { t("Next") } else { t("Pair") }), ("B", t("Back"))],
            View::Ask { .. } => vec![("A", t("Choose")), ("B", t("Later"))],
        };
        self.hints(c, &keys);
    }

    /// The line under a row of Allium's own switches and About: what it does or why it could not.
    fn system_about(&self, row: Row) -> String {
        if let Some((r, e)) = &self.system_error {
            if *r == row {
                return format!("{}: {}", t("Not switched"), t(e));
            }
        }
        let now = self.clock_text();
        match row {
            Row::Brightness if self.pwm.is_none() => t("This handheld has no light to set here"),
            Row::Brightness => t("MENU with Up and Down sets it too, in every game"),
            Row::Clock => match self.allium_dir().and_then(|b| crate::system::ntp(&b)) {
                None => t("Set up Wi-Fi in Allium first"),
                Some(true) => format!("{} {now}", t("Set over Wi-Fi at every start. Now")),
                Some(false) => format!("{} {now}", t("Off: the clock keeps its own time. Now")),
            },
            Row::Ssh | Row::WebFileBrowser | Row::Ftp => t(row.about(self.wifi)),
            Row::Sleep => t("With no button pressed, from the next start"),
            Row::About => {
                let free = self.sd.as_deref().or(Some(self.data_dir.as_path())).and_then(crate::system::free_bytes);
                let mem = crate::system::memory_now();
                let part = |label: &str, v: Option<u64>| v.map(|b| format!("{} {}", t(label), pocket_ui::storage_space::size(b)));
                [part("Free on the card:", free), part("Memory in use:", mem)].into_iter().flatten().collect::<Vec<_>>().join(" · ")
            }
            _ => String::new(),
        }
    }

    /// Flat list layout inside one Settings category page: `(row_index, y_top, row_height)` and total height.
    fn settings_list(&mut self, rows: &[Row]) -> (Vec<(usize, i32, i32)>, i32) {
        let pitch = self.settings_pitch();
        let mut y = 0;
        let mut out = Vec::with_capacity(rows.len());
        for i in 0..rows.len() {
            out.push((i, y, pitch));
            y += pitch;
        }
        (out, y)
    }

    /// One Settings row: the design's at Normal, grown with the letters at Large.
    fn settings_pitch(&mut self) -> i32 {
        if self.settings.text_size == crate::settings::TextSize::Normal {
            return self.s(SETTINGS_PITCH);
        }
        let (name, about) = (self.tpx(Face::Title, 28), self.tpx(Face::Body, 19));
        self.s(8) + self.ink_up(Face::Title, name) + self.ink_down(Face::Title, name) + self.s(6) + self.ink_up(Face::Body, about) + self.ink_down(Face::Body, about) + self.s(12)
    }

    /// One category row on the 4-category Settings hub page.
    fn settings_hub_pitch(&mut self) -> i32 {
        if self.settings.text_size == crate::settings::TextSize::Normal {
            return self.s(82);
        }
        self.settings_pitch().max(self.s(82))
    }

    /// Where the Settings list starts and ends on the page.
    fn settings_view(&self) -> (i32, i32) {
        (self.s(100), self.s(482))
    }

    /// Populates (or reuses) the visit-scoped Settings I/O snapshot so cursor scrolling does not re-read sysfs/JSON.
    fn ensure_settings_snap(&mut self) {
        if self.settings_snap.is_some() {
            return;
        }
        let base = self.allium_dir();
        let brightness = self.pwm.as_deref().and_then(crate::system::level);
        let ntp = base.as_deref().and_then(crate::system::ntp);
        let ssh = base.as_deref().and_then(|b| crate::net::allium_service(b, crate::net::AlliumService::Ssh));
        let web_file_browser = base.as_deref().and_then(|b| crate::net::allium_service(b, crate::net::AlliumService::WebFileBrowser));
        let ftp = base.as_deref().and_then(|b| crate::net::allium_service(b, crate::net::AlliumService::Ftp));
        let sleep = base.as_deref().map_or(5, crate::system::sleep_minutes);
        let home_on = self.home_is_on();
        let wifi_on = self.wifi_on_now();
        let wifi_up = (self.net_up)();
        let free = self.sd.as_deref().or(Some(self.data_dir.as_path())).and_then(crate::system::free_bytes);
        let mem = crate::system::memory_now();
        let player = crate::core::Prefs::load(&self.data_dir);
        self.settings_snap = Some(SettingsSnap {
            brightness,
            ntp,
            ssh,
            web_file_browser,
            ftp,
            sleep,
            home_on,
            wifi_on,
            wifi_up,
            free,
            mem,
            player,
        });
    }

    fn setting_value_cached(&self, row: Row) -> String {
        let Some(snap) = &self.settings_snap else {
            return self.setting_value(row);
        };
        let onoff = |b: bool| if b { t("On") } else { t("Off") };
        match row {
            Row::Brightness => snap.brightness.map_or_else(|| t("Not here"), |l| format!("{l} / 10")),
            Row::Clock => snap.ntp.map_or_else(|| t("Not set up"), onoff),
            Row::Ssh => snap.ssh.map_or_else(|| t("Not set up"), onoff),
            Row::WebFileBrowser => snap.web_file_browser.map_or_else(|| t("Not set up"), onoff),
            Row::Ftp => snap.ftp.map_or_else(|| t("Not set up"), onoff),
            Row::Sleep => match snap.sleep {
                0 => t("Off"),
                m => words::minutes(m),
            },
            Row::SystemInfo => snap.free.map_or_else(|| t("Open"), |b| format!("{} {}", pocket_ui::storage_space::size(b), t("free"))),
            Row::PlayerPicture => t(snap.player.fit.name()),
            Row::PlayerLook => t(snap.player.look.name()),
            Row::PlayerRewind => onoff(snap.player.rewind),
            Row::PlayerAutoResume => onoff(snap.player.auto_resume),
            Row::Wifi => onoff(snap.wifi_on),
            Row::Home => if snap.home_on { "pocket-ui mini".to_string() } else { "Allium".to_string() },
            _ => self.setting_value(row),
        }
    }

    fn setting_about_cached(&self, row: Row) -> String {
        let Some(snap) = &self.settings_snap else {
            return match (row, &self.updates) {
                (Row::Updates, Some(u)) => u.about(self.wifi, self.onion),
                (Row::BoxArt, _) => self.boxart.about(self.settings.box_art, !self.settings.ignore_imgs),
                (Row::ScreenScraper, _) => self.scraper.about(self.settings.screenscraper),
                (Row::Home, _) => self.home_about(),
                (Row::Wifi, _) => self.wifi_about(),
                (Row::Romm, _) => self.romm_about(),
                (Row::Brightness | Row::Clock | Row::Ssh | Row::WebFileBrowser | Row::Ftp | Row::Sleep | Row::About, _) => self.system_about(row),
                (Row::Colours, _) => String::new(),
                (Row::Allium, _) if self.onion => t("OnionOS's own menu and settings"),
                _ => t(row.about(self.wifi)),
            };
        };
        match (row, &self.updates) {
            (Row::Updates, Some(u)) => u.about(self.wifi, self.onion),
            (Row::BoxArt, _) => self.boxart.about(self.settings.box_art, !self.settings.ignore_imgs),
            (Row::ScreenScraper, _) => self.scraper.about(self.settings.screenscraper),
            (Row::Home, _) => {
                if let Some(e) = &self.home_error {
                    format!("{}: {e}", t("Not switched"))
                } else if snap.home_on {
                    t("At power on and after every game. MENU, then Exit to Allium")
                } else {
                    t("Allium's list at power on. pocket-ui mini is in Apps")
                }
            }
            (Row::Wifi, _) => {
                if let Some(e) = &self.wifi_error {
                    format!("{}: {}", t("Not switched"), t(e))
                } else {
                    match (snap.wifi_on, snap.wifi_up) {
                        (true, true) => format!("{} · {}", t("Connected"), t("Scan, connect and manage Wi-Fi networks")),
                        (true, false) => t("Scan, connect and manage Wi-Fi networks"),
                        (false, _) => format!("{} · {}", t("Off"), t("Scan, connect and manage Wi-Fi networks")),
                    }
                }
            }
            (Row::Romm, _) => self.romm_about(),
            (Row::Clock, _) => {
                if let Some((r, e)) = &self.system_error {
                    if *r == row {
                        return format!("{}: {}", t("Not switched"), t(e));
                    }
                }
                let now = self.clock_text();
                match snap.ntp {
                    None => t("Set up Wi-Fi in Allium first"),
                    Some(true) => format!("{} {now}", t("Set over Wi-Fi at every start. Now")),
                    Some(false) => format!("{} {now}", t("Off: the clock keeps its own time. Now")),
                }
            }
            (Row::Ssh | Row::WebFileBrowser | Row::Ftp, _) => self.system_about(row),
            (Row::About, _) => {
                let part = |label: &str, v: Option<u64>| v.map(|b| format!("{} {}", t(label), pocket_ui::storage_space::size(b)));
                [part("Free on the card:", snap.free), part("Memory in use:", snap.mem)].into_iter().flatten().collect::<Vec<_>>().join(" · ")
            }
            (Row::Brightness | Row::Sleep, _) => self.system_about(row),
            (Row::Colours, _) => String::new(),
            (Row::Allium, _) if self.onion => t("OnionOS's own menu and settings"),
            _ => t(row.about(self.wifi)),
        }
    }

    /// A Settings row's name as painted: the row back to the system's own list says which system that is.
    fn row_label(&self, row: Row) -> String {
        if row == Row::Allium && self.onion { self.list_name() } else { t(row.name(self.wifi)) }
    }

    fn updates_busy(&self) -> bool {
        self.updates
            .as_ref()
            .is_some_and(|u| u.busy() || matches!(u.get(), crate::updui::State::Checking | crate::updui::State::Downloading(..) | crate::updui::State::Restarting(_)))
    }

    fn settings_row_display_value(&self, row: Row) -> String {
        let raw_val = self.setting_value_cached(row);
        if matches!(row, Row::About | Row::Battery) || (row == Row::Updates && self.updates_busy()) {
            raw_val
        } else if row.opens_page() {
            format!("{raw_val} >")
        } else {
            format!("< {raw_val} >")
        }
    }

    fn settings_row_hint_kind(&self, row: Row) -> u8 {
        if matches!(row, Row::About | Row::Battery) {
            2
        } else if row == Row::Updates {
            if self.updates_busy() {
                2
            } else if self.updates.as_ref().and_then(|u| u.offer()).is_some() {
                1
            } else {
                3
            }
        } else if row.opens_page() {
            1
        } else {
            0
        }
    }

    fn settings_row_hints(&self, row: Row) -> Vec<(&'static str, String)> {
        match self.settings_row_hint_kind(row) {
            2 => vec![("B", t("Back"))],
            1 => vec![("A", t("Open")), ("B", t("Back"))],
            3 => vec![("A", t("Check")), ("B", t("Back"))],
            _ => vec![("←/→", t("Change")), ("B", t("Back"))],
        }
    }

    fn paint_settings_hints(&mut self, c: &mut Canvas, row: Row) {
        let keys = self.settings_row_hints(row);
        self.hints(c, &keys);
    }

    fn paint_update_confirm(&mut self, c: &mut Canvas, sel: usize) {
        let p = self.pal();
        let dim_to = if pocket_ui::palette::luminance(p.void) > 0.5 { mix(p.void, 0x000000, 140) } else { p.void };
        pocket_ui::gfx::mix_run(c.pixels_mut(), dim_to, 165);
        let Some((current, rel)) = self.updates.as_ref().and_then(|u| u.offer().map(|r| (u.current.clone(), r))) else {
            self.hints(c, &[("B", t("Back"))]);
            return;
        };
        let sel = sel.min(1);
        let large = self.settings.text_size == crate::settings::TextSize::Large;
        let (retro, u) = (self.is_retro(), self.retro_u());
        let (title_px, body_px, small_px) = (self.tpx(Face::Title, 28), self.tpx(Face::Body, 22), self.px(19));
        let pad = if large { self.s(16) } else { self.s(20) };
        let cw = (self.w - 2 * self.s(26)).min(self.s(630));
        let cx = (self.w - cw) / 2;
        let inner = cw - 2 * pad;
        let title_up = self.ink_up(Face::Title, title_px);
        let title_dn = self.ink_down(Face::Title, title_px);
        let body_up = self.ink_up(Face::Body, body_px);
        let body_dn = self.ink_down(Face::Body, body_px);
        let small_up = self.ink_up(Face::Body, small_px);
        let small_dn = self.ink_down(Face::Body, small_px);

        let ver_line = format!("{} {current} · {} {}", t("Current:"), t("New:"), rel.version);
        let total: u64 = rel.files.iter().map(|f| f.size).sum();
        let detail_raw = if total > 0 {
            format!("{} {} · {}", t("Download:"), pocket_ui::storage_space::size(total), t("Games and settings stay safe"))
        } else {
            t("Games and settings stay safe")
        };
        let ver_lines = self.text.wrap_at_most(Face::Body, body_px, &ver_line, inner, 2);
        let detail_lines = self.text.wrap_at_most(Face::Body, small_px, &detail_raw, inner, 2);
        let body_step = (body_up + body_dn + self.s(6)).max(self.s(24));
        let small_step = (small_up + small_dn + self.s(5)).max(self.s(22));
        let row_h = (body_up + body_dn + self.s(16)).max(self.s(44));
        let row_gap = self.s(10);
        let gap_sm = if large { self.s(10) } else { self.s(14) };

        let text_h = title_up
            + title_dn
            + gap_sm
            + ver_lines.len() as i32 * body_step
            + self.s(6)
            + detail_lines.len() as i32 * small_step
            + self.s(14);
        let rows_h = 2 * row_h + row_gap;
        let top_limit = self.s(46);
        let bottom_limit = self.s(478);
        let ch = (2 * pad + text_h + rows_h).min(bottom_limit - top_limit);
        let cy = top_limit + ((bottom_limit - top_limit - ch) / 2).max(0);

        art_fx::soft_shadow(c, cx + self.s(6), cy + self.s(8), cw, ch, self.s(12), 0.6, (0, self.h));
        crate::parity::chrome_panel(c, cx, cy, cw, ch, self.s(8), u, &p, retro);

        let lx = cx + pad;
        let mut y = cy + pad + title_up;
        let heading = self.text.fit(Face::Title, title_px, &t("Update available"), inner);
        self.text.draw(c, Face::Title, title_px, lx, y, p.text, &heading);
        y += title_dn + gap_sm + body_up;
        for line in &ver_lines {
            self.text.draw(c, Face::Body, body_px, lx, y, p.amber, line);
            y += body_step;
        }
        y = y - body_up + self.s(4) + small_up;
        let rows_top = cy + ch - pad - rows_h;
        for line in &detail_lines {
            if y + small_dn <= rows_top - self.s(8) {
                self.text.draw(c, Face::Body, small_px, lx, y, p.dust, line);
            }
            y += small_step;
        }

        let choices = [t("Install now"), t("Cancel")];
        for (i, label) in choices.iter().enumerate() {
            let ry = rows_top + i as i32 * (row_h + row_gap);
            let chosen = i == sel;
            if chosen {
                crate::parity::chrome_select(c, lx, ry, inner, row_h, self.s(6), u, p.chip, p.ink, retro, true);
            } else {
                c.frame(lx, ry, inner, row_h, self.s(2).max(1), p.band);
            }
            let base = ry + (row_h + body_up - body_dn) / 2;
            let fitted = self.text.fit(Face::Body, body_px, label, inner - self.s(36));
            self.text.draw(c, Face::Body, body_px, lx + self.s(22), base, if chosen { p.ink } else { p.text }, &fitted);
        }

        self.hints(c, &[("A", t("Choose")), ("B", t("Cancel"))]);
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_settings_hub_row(&mut self, c: &mut Canvas, cat: crate::settings::Category, has: crate::settings::Has, chosen: bool, l: i32, y: i32, h: i32, large: bool, name_px: u32, value_px: u32, small: u32) {
        let p = self.pal();
        if chosen {
            crate::parity::chrome_select(c, l - self.s(8), y, self.w - 2 * l + self.s(16), h - self.s(6), self.s(6), self.retro_u(), p.chip, p.ink, self.is_retro(), false);
        }
        let ink = if chosen { p.ink } else { p.text };
        let (name_base, about_base) = if large {
            let nb = y + self.s(8) + self.ink_up(Face::Title, name_px);
            (nb, nb + self.ink_down(Face::Title, name_px) + self.s(6) + self.ink_up(Face::Body, small))
        } else {
            (y + self.s(34), y + self.s(60))
        };
        if chosen {
            self.row_cursor(c, l - self.s(8), name_base, name_px);
        }
        let chevron = ">";
        let cw = self.text.width(Face::Body, value_px, chevron);
        let title = self.text.fit(Face::Title, name_px, &t(cat.name()), self.w - 2 * l - cw - self.s(28));
        self.text.draw(c, Face::Title, name_px, l + self.s(8), name_base, ink, &title);
        self.text.draw_right(c, Face::Body, value_px, self.w - l - self.s(8), name_base, if chosen { p.ink } else { p.amber }, chevron);
        let about = self.text.fit(Face::Body, small, &t(cat.about(has)), self.w - 2 * l - cw - self.s(24));
        self.text.draw(c, Face::Body, small, l + self.s(8), about_base, if chosen { p.label_dust } else { p.dust }, &about);
        if !chosen {
            c.rect(l + self.s(4), y + h - self.s(3), self.w - 2 * l - self.s(8), self.s(1).max(1), p.band);
        }
    }

    fn paint_settings_hub_dirty(&mut self, c: &mut Canvas, _c0: usize, c1: usize, prev: &FrameSnap) -> Option<Vec<(i32, i32, i32, i32)>> {
        let has = self.has();
        let cats = crate::settings::categories(has);
        if cats.len() != prev.settings_rows_len || cats.is_empty() {
            return None;
        }
        let r = c1.min(cats.len() - 1);
        let pitch = self.settings_hub_pitch();
        let total = cats.len() as i32 * pitch;
        let (top, bottom) = self.settings_view();
        let view = bottom - top;
        let row_top = r as i32 * pitch;
        let mut scroll = self.settings_scroll.min(row_top).max(row_top + pitch - view);
        scroll = scroll.clamp(0, (total - view).max(0));
        self.settings_scroll = scroll;
        if scroll == prev.settings_scroll && r == prev.settings_row {
            return Some(Vec::new());
        }
        let p = self.pal();
        let l = self.s(LEFT);
        let large = self.settings.text_size == crate::settings::TextSize::Large;
        let (name_px, value_px, small) = (self.tpx(Face::Title, 28), self.tpx(Face::Body, 23), self.tpx(Face::Body, 19));
        let mut dirty = Vec::with_capacity(2);
        if scroll == prev.settings_scroll {
            for idx in [prev.settings_row, r] {
                let y = top + idx as i32 * pitch - scroll;
                if y < top || y + pitch > bottom {
                    continue;
                }
                let rect = (l - self.s(8), y, self.w - 2 * l + self.s(16), pitch);
                c.rect(rect.0, rect.1, rect.2, rect.3, p.void);
                self.paint_settings_hub_row(c, cats[idx], has, idx == r, l, y, pitch, large, name_px, value_px, small);
                dirty.push(rect);
            }
        } else {
            let area = (0, top, self.w, bottom - top);
            c.rect(area.0, area.1, area.2, area.3, p.void);
            for (i, &cat) in cats.iter().enumerate() {
                let y = top + i as i32 * pitch - scroll;
                if y < top || y + pitch > bottom {
                    continue;
                }
                self.paint_settings_hub_row(c, cat, has, i == r, l, y, pitch, large, name_px, value_px, small);
            }
            if total > view {
                let (bx, bh) = (self.w - l + self.s(14), view - self.s(4));
                let (from, len) = (bh * scroll / total, bh * view / total);
                c.rect(bx, top, self.s(4).max(2), bh, p.chip);
                c.rect(bx, top + from, self.s(4).max(2), len, p.select);
            }
            dirty.push(area);
        }
        let mut next = prev.clone();
        next.screen = Screen::SettingsHub(r);
        next.settings_row = r;
        next.settings_scroll = scroll;
        self.last_snap = Some(next);
        Some(dirty)
    }

    fn paint_settings_hub(&mut self, c: &mut Canvas, c_idx: usize) {
        let p = self.pal();
        let l = self.s(LEFT);
        let (body, title) = (self.px(21), self.px(37));
        self.text.draw(c, Face::Body, body, l + self.s(4), self.s(34), p.quiet, "pocket-ui mini");
        self.text.draw(c, Face::Title, title, l + self.s(4), self.s(86), p.text, &t("Settings"));
        let has = self.has();
        let cats = crate::settings::categories(has);
        if cats.is_empty() {
            self.hints(c, &[("B", t("Back"))]);
            return;
        }
        let r = c_idx.min(cats.len() - 1);
        let pitch = self.settings_hub_pitch();
        let total = cats.len() as i32 * pitch;
        let (top, bottom) = self.settings_view();
        let view = bottom - top;
        let row_top = r as i32 * pitch;
        let mut scroll = self.settings_scroll.min(row_top).max(row_top + pitch - view);
        scroll = scroll.clamp(0, (total - view).max(0));
        self.settings_scroll = scroll;
        let large = self.settings.text_size == crate::settings::TextSize::Large;
        let (name_px, value_px, small) = (self.tpx(Face::Title, 28), self.tpx(Face::Body, 23), self.tpx(Face::Body, 19));
        for (i, &cat) in cats.iter().enumerate() {
            let y = top + i as i32 * pitch - scroll;
            if y < top || y + pitch > bottom {
                continue;
            }
            self.paint_settings_hub_row(c, cat, has, i == r, l, y, pitch, large, name_px, value_px, small);
        }
        if total > view {
            let (bx, bh) = (self.w - l + self.s(14), view - self.s(4));
            let (from, len) = (bh * scroll / total, bh * view / total);
            c.rect(bx, top, self.s(4).max(2), bh, p.chip);
            c.rect(bx, top + from, self.s(4).max(2), len, p.select);
        }
        self.hints(c, &[("A", t("Open")), ("B", t("Back"))]);
    }

    #[allow(clippy::too_many_arguments)]
    /// Retro's pixel cursor in a selected Settings row whose bar starts at `bar_x`: beside the row's name, centred on its
    /// capitals (the bar's middle sits lower whenever the row has no second line, or in Large).
    fn row_cursor(&mut self, c: &mut Canvas, bar_x: i32, name_base: i32, name_px: u32) {
        if !self.is_retro() {
            return;
        }
        let u = self.retro_u();
        let mid = name_base - self.text.ink_top(Face::Title, name_px, "H") / 2;
        crate::parity::pixel_cursor(c, bar_x + 2 * u, mid, u, self.pal().ink);
    }

    fn paint_settings_row(&mut self, c: &mut Canvas, row: Row, chosen: bool, l: i32, y: i32, h: i32, large: bool, name_px: u32, value_px: u32, small: u32) {
        let p = self.pal();
        if chosen {
            crate::parity::chrome_select(c, l - self.s(8), y, self.w - 2 * l + self.s(16), h - self.s(4), self.s(6), self.retro_u(), p.chip, p.ink, self.is_retro(), false);
        }
        let ink = if chosen { p.ink } else { p.text };
        let value = self.settings_row_display_value(row);
        let max_vw = (self.w - 2 * l) * 52 / 100;
        let value_px = self.value_px(&value, value_px, max_vw);
        let value = self.text.fit(Face::Body, value_px, &value, max_vw);
        let vw = self.text.width(Face::Body, value_px, &value);
        // The name may be smaller than the value beside it; both stand on the line the text size sets.
        let (name, shown_px) = self.row_name(row, name_px, self.w - 2 * l - vw - self.s(26));
        let (name_base, about_base) = if large {
            let nb = y + self.s(8) + self.ink_up(Face::Title, name_px);
            (nb, nb + self.ink_down(Face::Title, name_px) + self.s(6) + self.ink_up(Face::Body, small))
        } else {
            (y + self.s(28), y + self.s(50))
        };
        if chosen {
            self.row_cursor(c, l - self.s(8), name_base, shown_px);
        }
        self.text.draw(c, Face::Title, shown_px, l + self.s(6), name_base, ink, &name);
        self.text.draw_right(c, Face::Body, value_px, self.w - l - self.s(6), name_base, if chosen { p.ink } else { p.amber }, &value);
        let about = self.setting_about_cached(row);
        if !about.is_empty() {
            let room = self.w - 2 * l - self.s(12);
            let px = self.about_px(&about, small, room);
            let about = self.text.fit(Face::Body, px, &about, room);
            self.text.draw(c, Face::Body, px, l + self.s(6), about_base, if chosen { p.label_dust } else { p.dust }, &about);
        }
    }

    /// A Settings row's name as it stands beside its value, `room` wide, and its size: `want` (the text size's), or the
    /// Normal size where the name is too long for that (Retro's Large letters are wide), so it shows whole where it can.
    fn row_name(&mut self, row: Row, want: u32, room: i32) -> (String, u32) {
        let (label, normal, room) = (self.row_label(row), self.px(28), room.max(self.s(80)));
        let px = if want > normal && self.text.width(Face::Title, want, &label) > room { normal } else { want };
        (self.text.fit(Face::Title, px, &label, room), px)
    }

    /// The size of a Settings row's line under its name: `small` (the text size's), or the Normal size when the line
    /// is too long for `room` at `small` (Retro's Large letters are wide), so the line shows whole rather than cut.
    fn about_px(&mut self, about: &str, small: u32, room: i32) -> u32 {
        let normal = self.px(19);
        if small > normal && self.text.width(Face::Body, small, about) > room { normal } else { small }
    }

    /// The size of the lines under the rows of a Settings page: the text size's, or the Normal size for the whole
    /// page when one of its lines would not fit whole (Retro's Large letters are wide), so the page keeps one size.
    fn settings_small(&mut self, rows: &[Row]) -> u32 {
        let (small, normal) = (self.tpx(Face::Body, 19), self.px(19));
        if small <= normal {
            return small;
        }
        let room = self.w - 2 * self.s(LEFT) - self.s(12);
        for &row in rows {
            let about = self.setting_about_cached(row);
            if self.text.width(Face::Body, small, &about) > room {
                return normal;
            }
        }
        small
    }

    /// `about_px` for a value line set at the body size (`px(21)` at Normal): Large's size where it fits whole.
    fn value_px(&mut self, s: &str, want: u32, room: i32) -> u32 {
        let normal = self.px(21);
        if want > normal && self.text.width(Face::Body, want, s) > room { normal } else { want }
    }

    fn paint_settings_dirty(&mut self, c: &mut Canvas, cat: crate::settings::Category, _r0: usize, r1: usize, prev: &FrameSnap) -> Option<Vec<(i32, i32, i32, i32)>> {
        let rows = crate::settings::category_rows(cat, self.has());
        if rows.len() != prev.settings_rows_len || rows.is_empty() {
            return None;
        }
        let r = r1.min(rows.len() - 1);
        let prev_r = prev.settings_row.min(rows.len() - 1);
        if self.settings_row_hint_kind(rows[prev_r]) != self.settings_row_hint_kind(rows[r]) {
            return None;
        }
        let (list, total) = self.settings_list(&rows);
        let (top, bottom) = self.settings_view();
        let view = bottom - top;
        let (_, row_top, row_h) = list[r];
        let mut scroll = self.settings_scroll.min(row_top).max(row_top + row_h - view);
        scroll = scroll.clamp(0, (total - view).max(0));
        self.settings_scroll = scroll;
        if scroll == prev.settings_scroll && r == prev.settings_row {
            return Some(Vec::new());
        }
        self.ensure_settings_snap();
        let p = self.pal();
        let l = self.s(LEFT);
        let large = self.settings.text_size == crate::settings::TextSize::Large;
        let (name_px, value_px) = (self.tpx(Face::Title, 28), self.tpx(Face::Body, 23));
        let small = self.settings_small(&rows);
        let mut dirty = Vec::with_capacity(2);
        if scroll == prev.settings_scroll {
            for idx in [prev_r, r] {
                let (_, y0, h) = list[idx];
                let y = top + y0 - scroll;
                if y < top || y + h > bottom {
                    continue;
                }
                let rect = (l - self.s(8), y, self.w - 2 * l + self.s(16), h);
                c.rect(rect.0, rect.1, rect.2, rect.3, p.void);
                self.paint_settings_row(c, rows[idx], idx == r, l, y, h, large, name_px, value_px, small);
                dirty.push(rect);
            }
        } else {
            let area = (0, top, self.w, bottom - top);
            c.rect(area.0, area.1, area.2, area.3, p.void);
            for (i, y0, h) in list {
                let y = top + y0 - scroll;
                if y < top || y + h > bottom {
                    continue;
                }
                self.paint_settings_row(c, rows[i], i == r, l, y, h, large, name_px, value_px, small);
            }
            if total > view {
                let (bx, bh) = (self.w - l + self.s(14), view - self.s(4));
                let (from, len) = (bh * scroll / total, bh * view / total);
                c.rect(bx, top, self.s(4).max(2), bh, p.chip);
                c.rect(bx, top + from, self.s(4).max(2), len, p.select);
            }
            dirty.push(area);
        }
        let mut next = prev.clone();
        next.screen = Screen::Settings(cat, r);
        next.settings_row = r;
        next.settings_scroll = scroll;
        self.last_snap = Some(next);
        Some(dirty)
    }

    fn paint_settings(&mut self, c: &mut Canvas, cat: crate::settings::Category, r: usize) {
        self.ensure_settings_snap();
        let p = self.pal();
        let l = self.s(LEFT);
        let (body, title) = (self.px(21), self.px(37));
        let crumb = format!("pocket-ui mini · {}", if cat == crate::settings::Category::Device { t("Menu") } else { t("Settings") });
        self.crumb(c, &crumb);
        self.text.draw(c, Face::Title, title, l + self.s(4), self.s(86), p.text, &t(cat.name()));
        let rows = crate::settings::category_rows(cat, self.has());
        if rows.is_empty() {
            self.hints(c, &[("B", t("Back"))]);
            return;
        }
        let r = r.min(rows.len() - 1);
        let (list, total) = self.settings_list(&rows);
        let (top, bottom) = self.settings_view();
        let view = bottom - top;
        let (_, row_top, row_h) = list[r];
        let mut scroll = self.settings_scroll.min(row_top).max(row_top + row_h - view);
        scroll = scroll.clamp(0, (total - view).max(0));
        self.settings_scroll = scroll;
        let large = self.settings.text_size == crate::settings::TextSize::Large;
        let (name_px, value_px) = (self.tpx(Face::Title, 28), self.tpx(Face::Body, 23));
        let small = self.settings_small(&rows);
        for (i, y0, h) in list {
            let y = top + y0 - scroll;
            if y < top || y + h > bottom {
                continue;
            }
            self.paint_settings_row(c, rows[i], i == r, l, y, h, large, name_px, value_px, small);
        }
        if total > view {
            let (bx, bh) = (self.w - l + self.s(14), view - self.s(4));
            let (from, len) = (bh * scroll / total, bh * view / total);
            c.rect(bx, top, self.s(4).max(2), bh, p.chip);
            c.rect(bx, top + from, self.s(4).max(2), len, p.select);
        }
        self.paint_settings_hints(c, rows[r]);
    }

    /// Formats the key-value lines shown on `Screen::SystemInfo` (`System & storage`).
    pub fn system_info_lines(&self) -> (Vec<(String, String)>, Option<(u64, u64)>) {
        let storage = self
            .system_info_snap
            .as_ref()
            .map(|s| s.storage)
            .unwrap_or_else(|| self.sd.as_deref().or(Some(self.data_dir.as_path())).and_then(crate::system::storage_bytes));
        let storage_val = match storage {
            Some((free, total)) if total > 0 => format!(
                "{} {} / {}",
                pocket_ui::storage_space::size(free),
                t("free"),
                pocket_ui::storage_space::size(total)
            ),
            Some((free, _)) => format!("{} {}", pocket_ui::storage_space::size(free), t("free")),
            None => t("Not readable"),
        };
        let battery_val = match self.battery.now() {
            Some(b) if b.charging => format!("{}% · {}", b.percent, t("Charging")),
            Some(b) => format!("{}%", b.percent),
            None => t("Not readable"),
        };
        let wifi_val = match self.system_info_snap.as_ref().and_then(|s| s.wifi_status.as_ref()) {
            None if !self.wifi => t("No Wi-Fi"),
            None if self.wifi_query.is_some() => "…".into(),
            None => if (self.net_up)() { t("Connected") } else { t("Off") },
            Some(crate::wifi_ui::WifiStatus::Off) => t("Off"),
            Some(crate::wifi_ui::WifiStatus::Disconnected) => t("Not connected"),
            Some(crate::wifi_ui::WifiStatus::Connected { ssid, ip }) => match (ssid.is_empty(), ip.as_deref()) {
                (false, Some(ip)) => format!("{ssid} · {ip}"),
                (false, None) => ssid.clone(),
                (true, Some(ip)) => ip.to_string(),
                (true, None) => t("Connected"),
            },
        };
        let os_val = self
            .system_info_snap
            .as_ref()
            .map(|s| {
                if s.os_label == "Unknown" { t("Unknown") } else { s.os_label.clone() }
            })
            .unwrap_or_else(|| if self.onion { "OnionOS".into() } else { "Allium".into() });
        let ver_val = self
            .system_info_snap
            .as_ref()
            .map(|s| s.version.clone())
            .unwrap_or_else(|| format!("{} ({})", env!("CARGO_PKG_VERSION"), option_env!("POCKET_MINI_COMMIT").unwrap_or("dev")));
        let mem_val = self
            .system_info_snap
            .as_ref()
            .and_then(|s| s.mem)
            .or_else(crate::system::memory_now)
            .map(pocket_ui::storage_space::size)
            .unwrap_or_else(|| t("Not readable"));
        let log_val = self
            .system_info_snap
            .as_ref()
            .map(|s| s.log_path.clone())
            .unwrap_or_else(|| ".pocket-mini/log".into());
        let rows = vec![
            (t("Storage"), storage_val),
            (t("Battery"), battery_val),
            (t("Wi-Fi"), wifi_val),
            (t("System"), os_val),
            (t("Version"), ver_val),
            (t("Memory"), mem_val),
            (t("Log"), log_val),
        ];
        (rows, storage)
    }

    /// System & storage info page (`Screen::SystemInfo`): SD free/total with bar, battery, Wi-Fi SSID & IP, OS,
    /// version + commit, memory in use, and log path. Zero overflow in Normal and Large across 750x560 and 640x480.
    fn paint_system_info(&mut self, c: &mut Canvas) {
        let p = self.pal();
        let l = self.s(LEFT);
        let (body, title) = (self.px(21), self.px(37));
        let crumb = format!("pocket-ui mini · {}", t("System & updates"));
        self.crumb(c, &crumb);
        self.text.draw(c, Face::Title, title, l + self.s(4), self.s(86), p.text, &t("System & storage"));
        let (rows, storage) = self.system_info_lines();
        let (label_px, val_px) = (self.tpx(Face::Title, 24), self.tpx(Face::Body, 22));
        let ink_h = (self.ink_up(Face::Title, label_px) + self.ink_down(Face::Title, label_px))
            .max(self.ink_up(Face::Body, val_px) + self.ink_down(Face::Body, val_px));
        let row_h = (ink_h + self.s(18)).max(self.s(48));
        let bar_extra = if storage.is_some_and(|(_, tot)| tot > 0) { self.s(16) } else { 0 };
        let (top, bottom) = (self.s(104), self.s(480));
        let view = bottom - top;
        let mut ys = Vec::with_capacity(rows.len());
        let mut total = 0;
        for i in 0..rows.len() {
            let h = if i == 0 { row_h + bar_extra } else { row_h };
            ys.push((total, h));
            total += h;
        }
        let max_scroll = (total - view).max(0);
        let scroll = self.system_info_scroll.clamp(0, max_scroll);
        self.system_info_scroll = scroll;
        let avail_w = self.w - 2 * l - self.s(12);
        let max_label_w = avail_w * 38 / 100;
        for (i, (label, value)) in rows.iter().enumerate() {
            let (y0, h) = ys[i];
            let y = top + y0 - scroll;
            if y < top || y + h > bottom {
                continue;
            }
            let base = y + self.s(8) + self.ink_up(Face::Title, label_px).max(self.ink_up(Face::Body, val_px));
            let fit_label = self.text.fit(Face::Title, label_px, label, max_label_w);
            let lw = self.text.width(Face::Title, label_px, &fit_label);
            let max_val_w = (avail_w - lw - self.s(16)).max(self.s(60));
            let fit_val = self.text.fit(Face::Body, val_px, value, max_val_w);
            self.text.draw(c, Face::Title, label_px, l + self.s(6), base, p.dust, &fit_label);
            self.text.draw_right(c, Face::Body, val_px, self.w - l - self.s(6), base, p.text, &fit_val);
            if i == 0 {
                if let Some((free, tot)) = storage {
                    if tot > 0 {
                        let used = tot.saturating_sub(free);
                        let bar_x = l + self.s(6);
                        let bar_w = avail_w;
                        let bar_h = self.s(6).max(4);
                        let bar_y = y + h - self.s(10) - bar_h;
                        c.rect(bar_x, bar_y, bar_w, bar_h, p.band);
                        let fill_w = ((bar_w as u128 * used as u128) / tot as u128) as i32;
                        let fill_w = fill_w.clamp(if used > 0 { self.s(4).max(2) } else { 0 }, bar_w);
                        let fill_col = if used.saturating_mul(100) >= tot.saturating_mul(85) { p.amber } else { p.select };
                        c.rect(bar_x, bar_y, fill_w, bar_h, fill_col);
                    }
                }
            }
            if i + 1 < rows.len() {
                c.rect(l + self.s(6), y + h - self.s(2), avail_w, self.s(1).max(1), p.band);
            }
        }
        if total > view {
            let (bx, bh) = (self.w - l + self.s(14), view - self.s(4));
            let (from, len) = (bh * scroll / total, bh * view / total);
            c.rect(bx, top, self.s(4).max(2), bh, p.chip);
            c.rect(bx, top + from, self.s(4).max(2), len, p.select);
            self.hints(c, &[("↑/↓", t("Scroll")), ("B", t("Back"))]);
        } else {
            self.hints(c, &[("B", t("Back"))]);
        }
    }

    /// The insert scene over the game card: the card is painted once as its backdrop on the first frame. A sealed
    /// game's film comes off first (`shrink_wrap`'s tear, its two halves flying off), and the scene waits for its rip.
    fn paint_insert(&mut self, c: &mut Canvas, s: Shelf) {
        if self.insert.is_none() {
            let Some(it) = self.inserting(s) else { return };
            // Release browsing caches first, before allocating the card-sized front, film halves, and backdrop.
            pocket_ui::media::forget_templates();
            pocket_ui::shrink_wrap::forget_films();
            pocket_ui::tape_label::forget_cache();
            self.text.forget_narrow();
            self.art.forget_made();
            self.preload.clear();
            self.forget_logos();
            self.home_books.clear();
            self.back_cache = None;
            self.console_preview = None;
            self.home_console_art = None;
            self.eject_backdrop = None;
            self.settings_snap = None;
            self.system_info_snap = None;
            self.crate_pics.clear();
            self.continue_shot = None;
            self.knows_due = None;
            crate::trim_heap();
            // The card as it is, the case bare (its film is what tears off). Decode the cover once and reuse it for
            // both the card front and the cartridge label so A press never decodes the same PNG twice.
            let bare = Item { sealed: false, ..it.clone() };
            let k = self.k_front(&it, self.sf(CARD_FRONT_H));
            let cover = self.art.cover_image(&bare);
            let front = self.art.front_with_cover(&mut self.text, &bare, k, cover.as_ref());
            self.paint_card_with(c, s, &bare);
            let (fx, fy) = self.card_front_at();
            let from = (fx, fy, front.w, front.h);
            let tear = it.sealed.then(|| {
                let unit = pocket_ui::media::shelf_scale() * k;
                let film = pocket_ui::shrink_wrap::layer(&front, unit, seed(&it.path), pocket_ui::shrink_wrap::Glare::Front);
                pocket_ui::shrink_wrap::halves(&film, seed(&it.path))
            });
            let backdrop = crate::insert::Backdrop::new(c.pixels(), self.w as usize);
            // Drop everything rebuilt for the card backdrop before decoding the console rig.
            pocket_ui::media::forget_templates();
            pocket_ui::shrink_wrap::forget_films();
            pocket_ui::tape_label::forget_cache();
            self.art.forget_made();
            self.shelves.clear();
            self.shelf_tallest.clear();
            self.docs_cache = None;
            self.shot = None;
            crate::trim_heap();
            let ins = crate::insert::Insert::new(&mut self.text, &mut self.art, &bare, front, cover, from, backdrop, (self.w, self.h), tear);
            if ins.has_crt_tail() {
                self.sounds.play_after(Sound::CrtOn, ins.fade_end());
            }
            self.insert = Some(ins);
            self.insert_t0 = Some(std::time::Instant::now());
            self.insert_frames = 0;
        }
        self.insert_frames += 1;
        let t = self.insert_elapsed();
        // Kept only when the canvas holds the scene's own frame before (not the card it was made from).
        let kept = self.canvas_kept && self.insert_frames > 1;
        if let Some(i) = self.insert.as_mut() {
            self.insert_dirty = i.paint_frame(c, t, kept);
        }
    }

    /// The visible spines on shelf `s` around the current selection, used to pre-decode spines during Eject Phase 1.
    fn visible_eject_spines(&mut self, s: Shelf) -> Vec<(Item, f32)> {
        let items = self.items(s);
        if items.is_empty() {
            return Vec::new();
        }
        let at = slot(s);
        let sel = self.sel[at].min(items.len() - 1);
        let l = self.s(LEFT);
        let right = self.w - l;
        let gap = self.s(SPINE_GAP);
        let first = self.shelf_first(s, &items, sel, l, right, gap);
        let mut x = l;
        let mut out = Vec::with_capacity(20);
        for item in items.iter().skip(first) {
            let (sk, sw) = self.spine_k(pocket_ui::media::Medium::of(&item.system));
            if x + sw > right {
                break;
            }
            out.push((item.clone(), sk));
            x += sw + gap;
        }
        out
    }

    /// Schedules all uncached visible spines of shelf `s` on the background preloader so Core 1 decodes them while the
    /// returning case rises over pure black (`0..EJECT_OUT`).
    fn schedule_eject_preload(&mut self, s: Shelf) {
        let visible = self.visible_eject_spines(s);
        let mut jobs = Vec::with_capacity(visible.len());
        for (it, sk) in visible {
            if self.art.has_spine(&it, sk) || self.preload.has_ready_spine(&it.path, sk) {
                continue;
            }
            let need_colours = it.cover.is_some() && it.spine.is_none() && !self.art.has_colours(&it.path);
            jobs.push(crate::preload::Job {
                item: it,
                front_k: 1.0,
                spine_k: sk,
                label_w: 0,
                label_h: 0,
                need_front: false,
                need_spine: true,
                need_colours,
            });
        }
        self.preload.set_targets(jobs);
    }

    /// The way back (`EJECT`): the shelf as it will be, without its header's case, dark at first and coming up after
    /// `EJECT_OUT`; the case from below the screen to the middle, then into its place. Frame 1 (`t < EJECT_OUT`) only
    /// decodes the rising header case and paints over pure black so the first frame lands immediately; visible shelf
    /// spines warm up across Core 1 and rising frames before `eject_backdrop` is assembled at `EJECT_OUT`.
    fn paint_eject(&mut self, c: &mut Canvas, s: Shelf) {
        let first_frame = self.eject_t0.is_none();
        self.eject_frames += 1;
        let t = self.eject_elapsed().min(EJECT).as_secs_f32();
        let Some(it) = self.selected(s) else {
            c.clear(self.pal().void);
            return self.end_eject(s);
        };
        let k = self.k_front(&it, self.sf(HEADER_FRONT_H));
        let front = self.art.front(&mut self.text, &it, k);
        let (out, all) = (EJECT_OUT.as_secs_f32(), EJECT.as_secs_f32());
        if first_frame && t < out {
            self.schedule_eject_preload(s);
        } else {
            self.drain_preload();
            if self.eject_backdrop.is_none() {
                if t < out {
                    // Cooperate with Core 1: decode at most one uncached spine from the far end per rising frame so
                    // every visible spine is cached before crossing EJECT_OUT without stalling Frame 1.
                    let visible = self.visible_eject_spines(s);
                    if let Some((item, sk)) = visible
                        .into_iter()
                        .rev()
                        .find(|(it, sk)| !self.art.has_spine(it, *sk) && !self.preload.has_ready_spine(&it.path, *sk))
                    {
                        let _ = self.art.spine_deferred(&mut self.text, &item, sk, false);
                    }
                } else {
                    let p = self.pal();
                    c.clear(p.void);
                    let was_defer = self.defer;
                    self.defer = false;
                    self.fly_front = true;
                    self.paint_shelf(c, s);
                    self.fly_front = false;
                    self.defer = was_defer;
                    self.clock(c);
                    self.eject_backdrop = Some(crate::insert::Backdrop::new(c.pixels(), self.w as usize));
                    self.preload.clear_queue();
                }
            }
        }
        let (w, h) = (self.w, self.h);
        let mid = ((w - front.w) / 2, (h - front.h) / 2);
        let home = (self.s(LEFT), self.s(56));
        let ((x, y), dark) = if t < out {
            // Out of the console under the screen: up from the lower edge, slowing at the middle.
            let e = 1.0 - (1.0 - t / out).powi(3);
            ((mid.0, h + ((mid.1 - h) as f32 * e) as i32), 255)
        } else {
            let p = ((t - out) / (all - out)).clamp(0.0, 1.0);
            let e = if p < 0.5 { 4.0 * p * p * p } else { 1.0 - (-2.0 * p + 2.0).powi(3) / 2.0 };
            let at = (mid.0 + ((home.0 - mid.0) as f32 * e).round() as i32, mid.1 + ((home.1 - mid.1) as f32 * e).round() as i32);
            (at, (255.0 * (1.0 - p)) as u32)
        };
        if dark == 255 {
            // Pure black behind the rising case: skip restoring the shelf underneath.
            c.clear(0);
        } else if let Some(bg) = &self.eject_backdrop {
            bg.restore_faded(c.pixels_mut(), dark);
        } else {
            c.clear(self.pal().void);
        }
        art_fx::soft_shadow(c, x + self.s(6), y + self.s(6), front.w, front.h, self.s(10), 0.55, (0, h));
        art_fx::blit(c, &front, x, y, 256, (0, h));
        if first_frame {
            self.eject_t0 = Some(std::time::Instant::now());
        }
    }

    /// The card painted for `it` as given (the insert's backdrop: the case without its film).
    fn paint_card_with(&mut self, c: &mut Canvas, s: Shelf, it: &Item) {
        let at = slot(s);
        let items = self.items(s);
        let mut v: Vec<Item> = (*items).clone();
        let i = self.sel[at].min(v.len().saturating_sub(1));
        if let Some(x) = v.get_mut(i) {
            *x = it.clone();
        }
        self.shelves.insert(at, Rc::new(v));
        self.paint_card(c, s, None);
        self.shelves.insert(at, items);
    }

    fn console_key(&mut self, idx: usize, key: Key) -> bool {
        if self.systems.is_empty() {
            self.console_preview = None;
            self.screen = Screen::Home;
            return true;
        }
        let idx = idx.min(self.systems.len() - 1);
        match key {
            Key::B | Key::Menu => {
                self.console_preview = None;
                crate::trim_heap();
                if self.console_from_settings {
                    let cat = Row::ConsoleLooks.category();
                    let at = crate::settings::category_rows(cat, self.has()).iter().position(|w| *w == Row::ConsoleLooks).unwrap_or(0);
                    self.screen = Screen::Settings(cat, at);
                } else {
                    self.screen = Screen::Home;
                }
                true
            }
            Key::L | Key::R if self.systems.len() > 1 => {
                let next = if key == Key::R { (idx + 1) % self.systems.len() } else { (idx + self.systems.len() - 1) % self.systems.len() };
                self.console_preview = None;
                self.screen = Screen::Console(next);
                true
            }
            Key::Left | Key::Right | Key::A => {
                let sys_id = self.systems[idx].name.clone();
                let dir = if key == Key::Left { -1 } else { 1 };
                let logo = crate::library::logo_key(&sys_id);
                if !crate::parity::step_console_look(&mut self.settings, &sys_id, dir) {
                    return false;
                }
                if self.settings.screenscraper && crate::library::logo_key(&sys_id) != logo {
                    // Another name, another logo: the run on its way, or already over, didn't look for it.
                    self.scraper.stop();
                    self.scraper.wake();
                }
                for s in std::sync::Arc::make_mut(&mut self.systems) {
                    s.fullname = crate::parity::system_full_name(&s.name);
                }
                self.settings.save();
                self.home_books.clear();
                self.console_preview = None;
                self.home_console_art = None;
                self.remake();
                true
            }
            _ => false,
        }
    }

    /// Console Details & Hardware Look page: decodes the console's hardware picture on demand (0 bytes persistent
    /// RAM on the shelf), shows verified hardware facts + collection progress, and cycles hardware colours / models /
    /// regional names with Left/Right.
    fn paint_console(&mut self, c: &mut Canvas, idx: usize) {
        if self.systems.is_empty() {
            self.screen = Screen::Home;
            return;
        }
        let idx = idx.min(self.systems.len() - 1);
        let sys_id = self.systems[idx].name.clone();
        let fullname = self.systems[idx].fullname.clone();
        let total = self.systems[idx].games.len();
        let favs = self.systems[idx].games.iter().filter(|g| self.favourites.contains(&g.path)).count();
        let done = self.systems[idx].games.iter().filter(|g| self.completed.has(&g.path)).count();
        let has_var = crate::parity::has_console_variants(&sys_id);
        let look = crate::parity::console_look_label(&self.settings, &sys_id);
        let p = self.pal();
        let retro = self.is_retro();
        let u = self.retro_u();
        let l = self.s(LEFT);

        // Left showcase box with on-demand hardware preview sprite.
        let (bx, by, bw, bh) = (l, self.s(64), self.s(280), self.s(360));
        crate::parity::chrome_panel(c, bx, by, bw, bh, self.s(8), u, &p, retro);
        let accent = pocket_ui::bezel::system_colour(&sys_id);
        c.rect(bx + self.s(12), by + self.s(12), bw - self.s(24), self.s(6).max(3), accent);

        let want_key = (sys_id.clone(), look.clone());
        let cached = self.console_preview.as_ref().is_some_and(|(s, l, _)| *s == want_key.0 && *l == want_key.1);
        if !cached {
            let pic = crate::parity::console_preview(&sys_id, bw - self.s(36), bh - self.s(64)).map(Rc::new);
            self.console_preview = Some((want_key.0, want_key.1, pic));
        }
        if let Some((_, _, Some(pic))) = &self.console_preview {
            let px = bx + (bw - pic.w) / 2;
            let py = by + self.s(24) + (bh - self.s(36) - pic.h) / 2;
            art_fx::blit(c, pic, px, py, 256, (0, self.h));
        }

        // Right column: title, hardware facts, collection stats, and live hardware look picker.
        let rx = bx + bw + self.s(30);
        let max = self.w - rx - l;
        let (body, big, small) = (self.tpx(Face::Body, 21), self.tpx(Face::Title, 35), self.px(19));
        let (line, big_line) = (self.tline(Face::Body, 21, self.s(28)), self.tline(Face::Title, 35, self.s(40)));
        let kicker = format!("{}  {}/{}", t("Console"), idx + 1, self.systems.len());
        self.text.draw(c, Face::Body, small, rx, self.s(88), p.quiet, &kicker);
        let mut y = self.s(88) + self.ink_down(Face::Body, small) + self.s(12) + self.ink_up(Face::Title, big);
        for tl in self.text.wrap_at_most(Face::Title, big, &fullname, max, 2) {
            self.text.draw(c, Face::Title, big, rx, y, p.text, &tl);
            y += big_line;
        }
        y += self.s(6);
        if let Some((maker, year, media)) = crate::parity::console_facts(&sys_id) {
            let fact = format!("{maker} · {year} · {media}");
            let px = self.value_px(&fact, body, max);
            let fact = self.text.fit(Face::Body, px, &fact, max);
            self.text.draw(c, Face::Body, px, rx, y, p.dust, &fact);
            y += line;
        }
        let mut stats = words::games(total);
        if favs > 0 {
            stats = format!("{stats} · {favs} {}", t("Favourites"));
        }
        if done > 0 {
            stats = format!("{stats} · {done} {}", t("Completed"));
        }
        for sl in self.text.wrap_at_most(Face::Body, body, &stats, max, 2) {
            self.text.draw(c, Face::Body, body, rx, y, p.soft, &sl);
            y += line;
        }
        if has_var {
            let box_y = (y + self.s(14)).min(self.s(376));
            let box_h = self.s(54);
            if box_y + box_h <= self.s(472) {
                crate::parity::chrome_select(c, rx, box_y, max, box_h, self.s(6), u, p.chip, p.ink, retro, false);
                let val = format!("< {look} >");
                let px = self.value_px(&val, body, max - self.s(20));
                let val = self.text.fit(Face::Body, px, &val, max - self.s(20));
                let vw = self.text.width(Face::Body, px, &val);
                let base = box_y + (box_h + self.ink_up(Face::Body, px) - self.ink_down(Face::Body, px)) / 2;
                self.text.draw(c, Face::Body, px, rx + (max - vw) / 2, base, p.ink, &val);
            }
        }
        let mut keys = Vec::new();
        if has_var {
            keys.push(("←/→", t("Change")));
        }
        if self.systems.len() > 1 {
            keys.push(("L/R", t("Next console")));
        }
        keys.push(("B", t("Back")));
        self.hints(c, &keys);
    }
}

/// The height of a window's words (`App::paint_panel`): their lines, a gap between two of them and one above them.
fn notes_height(wrapped: &[(Vec<String>, bool)], step: i32, gap: i32, above: i32) -> i32 {
    let lines: i32 = wrapped.iter().map(|(l, _)| l.len() as i32).sum();
    if lines == 0 { 0 } else { lines * step + (wrapped.len() as i32 - 1) * gap + above }
}

/// The window's rows and words are taller than its `room`.
fn laid_too_tall(wrapped: &[(Vec<String>, bool)], step: i32, gap: i32, above: i32, pitch: i32, rows: usize, room: i32) -> bool {
    notes_height(wrapped, step, gap, above) + pitch * rows as i32 > room
}

fn home_open_kind(chosen: Shelf) -> u8 {
    match chosen {
        Shelf::Continue => 0,
        Shelf::JustPlay => 1,
        Shelf::Found => 2,
        Shelf::System(_) => 4,
        _ => 3,
    }
}

/// The next game (`forward`) whose name starts with another letter than the one chosen at `i`, or back to the first
/// game of this letter (from there, of the letter before). A shelf in name order goes A, B, C...
fn letter_jump(items: &[Item], i: usize, forward: bool) -> usize {
    let first = |it: &Item| it.title.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_lowercase().collect::<String>()).unwrap_or_default();
    if items.is_empty() {
        return 0;
    }
    let here = first(&items[i]);
    if forward {
        return (i + 1..items.len()).find(|&j| first(&items[j]) != here).unwrap_or(items.len() - 1);
    }
    let start = (0..=i).rev().take_while(|&j| first(&items[j]) == here).last().unwrap_or(i);
    if start < i {
        return start;
    }
    if start == 0 {
        return 0;
    }
    let before = first(&items[start - 1]);
    (0..start).rev().take_while(|&j| first(&items[j]) == before).last().unwrap_or(start - 1)
}

/// A state's picture made to fit `bw` x `bh` (nearest pixel: it is a game's screen), in a frame of `frame` pixels of
/// `frame_colour` around it.
fn load_shot(path: &Path, bw: i32, bh: i32, frame: i32, frame_colour: u32) -> Option<Pic> {
    let img = crate::coverload::load_preview(path)?;
    if img.w == 0 || img.h == 0 {
        return None;
    }
    let (iw, ih) = (bw - 2 * frame, bh - 2 * frame);
    let k = (iw as f32 / img.w as f32).min(ih as f32 / img.h as f32);
    let (w, h) = (((img.w as f32 * k) as i32).max(1), ((img.h as f32 * k) as i32).max(1));
    let mut out = Pic::new(w + 2 * frame, h + 2 * frame, frame_colour | 0xff00_0000);
    for y in 0..h {
        for x in 0..w {
            let sx = ((x as f32 / k) as usize).min(img.w as usize - 1);
            let sy = ((y as f32 / k) as usize).min(img.h as usize - 1);
            out.px[((y + frame) * out.w + x + frame) as usize] = img.px[sy * img.w as usize + sx] | 0xff00_0000;
        }
    }
    Some(out)
}

/// What a save sync did, in a line: "Saves: 2 up, 1 down".
fn saves_line(s: &crate::romm::Synced) -> String {
    let mut parts = Vec::new();
    // First, so that a line cut short never loses it: these wait for the player, not for the next run.
    if !s.choose.is_empty() {
        parts.push(format!("{} {}", s.choose.len(), t("with two different saves")));
    }
    if s.sent > 0 {
        parts.push(format!("{} {}", s.sent, t("up")));
    }
    if s.fetched > 0 {
        parts.push(format!("{} {}", s.fetched, t("down")));
    }
    if s.kept > 0 {
        parts.push(format!("{} {}", s.kept, t("played apart, both kept")));
    }
    if s.waiting + s.failed > 0 {
        parts.push(format!("{} {}", s.waiting + s.failed, t("next time")));
    }
    // RomM has other saves of these games (another slot, another emulator): said, never passed off as in step.
    if s.elsewhere > 0 {
        parts.push(format!("{} {}", s.elsewhere, t("with other saves on RomM")));
    }
    if parts.is_empty() {
        return t("Saves in step with RomM");
    }
    format!("{}: {}", t("Saves"), parts.join(", "))
}

/// Why RomM did not work, in the mini's words.
fn romm_words(f: &pocket_ui::romm::Failure) -> String {
    use pocket_ui::romm::Failure as F;
    match f {
        F::Unreachable => t("Can't reach your RomM server"),
        F::UnknownName => t("Server not found. Try its IP address"),
        F::Untrusted => t("Untrusted certificate. Check the clock"),
        F::SignedOut | F::NoAccess => t("RomM did not take the sign-in in romm.json"),
        F::NotRomm => t("That address is not a RomM server"),
        F::NoRoom(_) => t("Not enough free space on the card"),
        F::Broke | F::Stopped => t("Stopped. A goes on from there"),
        F::WrongSize => t("It came out the wrong size. A tries again"),
        F::CantWrite => t("Can't write to the card"),
        F::Gone => t("RomM doesn't have it any more"),
        F::Server(code) => format!("{} ({code})", t("RomM answered with an error")),
        _ => t("Can't reach your RomM server"),
    }
}

/// Allium's folder on a card (`$ALLIUM_BASE_DIR`, else `.allium`).
pub fn allium_base(sd: &Path) -> PathBuf {
    std::env::var_os("ALLIUM_BASE_DIR").map(PathBuf::from).unwrap_or_else(|| sd.join(".allium"))
}

fn this_year() -> u16 {
    let days = pocket_ui::play_time::now_secs() / 86_400;
    (1970 + days * 400 / 146_097) as u16
}

/// The crate's box picture (`assets/media/props/crate.png`, the big shelf's), decoded when first needed.
#[cfg(feature = "shelf-space")]
fn crate_art() -> Pic {
    pocket_ui::system_art::decode(include_bytes!("../../assets/media/props/crate.png")).map_or_else(|| Pic::new(90, 60, 0xff8a6a40), |s| Pic::of(s.w as i32, s.h as i32, s.px))
}

/// The progress icons, 8 x 8 each: `#` the ink outline, `o` the icon's own colour, `w` a light highlight, `.` clear.
fn icon_rows(icon: crate::knows::Icon) -> ([&'static str; 8], u32) {
    use crate::knows::Icon;
    match icon {
        Icon::Heart => ([".##.##..", "#oo#oo#.", "#owooo#.", "#ooooo#.", ".#ooo#..", "..#o#...", "...#....", "........"], 0xd23c3c),
        Icon::Badge => (["..####..", ".#oooo#.", "#oowwoo#", "#owwwwo#", "#oowwoo#", ".#oooo#.", "..####..", "........"], 0xd9a520),
        Icon::Star => (["...#....", "..#o#...", "###o###.", "#ooooo#.", ".#ooo#..", "#oo#oo#.", "##...##.", "........"], 0xe8b830),
        Icon::Percent => (["##....#.", "##...#..", "....#...", "...#....", "..#.....", ".#...##.", "#....##.", "........"], 0x3c78c8),
        Icon::Team => (["..####..", ".#oooo#.", "#oooooo#", "###ww###", "#wwwwww#", ".#wwww#.", "..####..", "........"], 0xd23c3c),
        Icon::Flag => ([".#......", ".#ooo#..", ".#oooo#.", ".#ooo#..", ".#......", ".#......", ".#......", "###....."], 0x4c9a4c),
        Icon::Cup => (["########", "#oowooo#", ".#oooo#.", "..#oo#..", "...##...", "...##...", "..####..", "........"], 0xd9a520),
        Icon::Gem => (["..####..", ".#owwo#.", "#oooooo#", ".#oooo#.", "..#oo#..", "...##...", "........", "........"], 0x3cb4b4),
    }
}

/// One progress icon at `(x, y)`, each of its pixels a `u` x `u` square (whole multiples only: never blurred).
fn paint_icon(c: &mut Canvas, icon: crate::knows::Icon, x: i32, y: i32, u: i32, ink: u32) {
    let (rows, own) = icon_rows(icon);
    for (ry, row) in rows.iter().enumerate() {
        for (rx, ch) in row.bytes().enumerate() {
            let col = match ch {
                b'#' => ink,
                b'o' => own,
                b'w' => 0xf6f0e4,
                _ => continue,
            };
            c.rect(x + rx as i32 * u, y + ry as i32 * u, u, u, col);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The colours every test paints with (Settings › Colours at its default).
    fn pal() -> Palette {
        crate::settings::Colours::Cocoa.palette()
    }

    fn row_of(r: Row) -> usize {
        crate::settings::category_rows(r.category(), crate::settings::Has::default()).iter().position(|x| *x == r).unwrap()
    }

    fn cat_row(has: crate::settings::Has, r: Row) -> Screen {
        let cat = r.category();
        let idx = crate::settings::category_rows(cat, has).iter().position(|x| *x == r).unwrap();
        Screen::Settings(cat, idx)
    }

    #[test]
    fn the_lean_fonts_paint_what_the_full_set_paints_long_spine_titles_too() {
        // Text::retro_only leaves out the face Retro never draws; a long title still goes narrow (Barlow's title face).
        let mut full = Text::builtin().pinned_to(pocket_ui::font_style::FontStyle::Retro);
        let mut lean = Text::retro_only();
        for title in ["Castlevania Aria of Sorrow", "The Sun Is in Your Hand", "Advance Wars", "21:40 3/120"] {
            let mut a = Pic::new(40, 160, 0);
            let mut b = Pic::new(40, 160, 0);
            art_fx::spine_title(&mut full, &mut a, Face::Title, title, 21, 0, 40, 0, 160, 0xffffff);
            art_fx::spine_title(&mut lean, &mut b, Face::Title, title, 21, 0, 40, 0, 160, 0xffffff);
            assert!(a.px == b.px, "{title}");
            let (mut ca, mut cb) = (vec![0u32; 400 * 40], vec![0u32; 400 * 40]);
            full.draw(&mut Canvas::new(&mut ca, 400, 40), Face::Body, 21, 4, 30, 0xffffff, title);
            lean.draw(&mut Canvas::new(&mut cb, 400, 40), Face::Body, 21, 4, 30, 0xffffff, title);
            assert!(ca == cb, "{title} body");
        }
    }
    use pocket_ui::library::Game;

    /// Home's choice on the system shelf `i` (Just Play stands before the systems).
    fn to_system(app: &mut App, i: usize) {
        app.home_sel = app.home_entries().iter().position(|e| *e == Shelf::System(i)).unwrap();
    }

    fn painted(app: &mut App) -> Vec<u32> {
        let mut buf = vec![0u32; (W * H) as usize];
        app.paint(&mut Canvas::new(&mut buf, W, H));
        buf
    }

    /// Pixels in the header band (y 60..240) that are not the page: text or a case was drawn there.
    fn header_ink(buf: &[u32]) -> usize {
        buf[(60 * W) as usize..(240 * W) as usize].iter().filter(|&&p| p != pal().void).count()
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mini-ui-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn rc3_idle_poll_sleeps_when_downloads_lack_memory() {
        let d = temp("idle-retry");
        let mut app = App::new(Vec::new(), &d);
        app.wifi = true;
        app.settings.box_art = true;
        app.screenscraper_built = true;
        app.settings.screenscraper = true;
        crate::memory::SAMPLE.with(|s| s.set(Some((128 << 20, 10 << 20, 32 << 20))));
        app.tick_boxart(&|| panic!(), || panic!());
        app.tick_scraper(&|| panic!(), || panic!());
        crate::memory::SAMPLE.with(|s| s.set(None));
        let now = std::time::Instant::now();
        for due in [app.boxart.next_due(true), app.scraper.next_due(true)] {
            assert!(due.is_some_and(|t| t > now && t < now + std::time::Duration::from_secs(120)));
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn an_empty_card_says_where_the_games_go() {
        let d = temp("empty");
        let mut app = App::new(Vec::new(), &d);
        let buf = painted(&mut app);
        assert!(header_ink(&buf) > 2000, "the empty Home shows its message");
        // No key leads into an empty shelf.
        assert!(!app.key(Key::A));
        assert_eq!(app.screen, Screen::Home);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn games_without_box_art_get_a_home_made_case_and_their_name() {
        let d = temp("nocover");
        let rom = d.join("Roms/GBA/Some Homebrew.gba");
        std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
        std::fs::write(&rom, b"x").unwrap();
        let sys = System { name: "gba".into(), fullname: "Game Boy Advance".into(), emulator: None, core: None, emulators: Vec::new(), parts: Vec::new(), games: vec![Game { name: "Some Homebrew".into(), path: rom }] };
        let mut app = App::new(vec![sys], &d.join("data"));
        to_system(&mut app, 0);
        assert!(app.key(Key::A));
        assert_eq!(app.screen, Screen::Shelf(Shelf::System(0)));
        let buf = painted(&mut app);
        assert!(header_ink(&buf) > 2000);
        // The spine stands on the shelf: something other than the page just above the board.
        let row = ((BOARD_Y - 40) as u32 * W) as usize;
        assert!(buf[row..row + W as usize].iter().any(|&p| p != pal().void));
        // The card (X on the shelf) and the turn work without box art too.
        assert!(app.key(Key::X));
        let _ = painted(&mut app);
        assert!(app.key(Key::X));
        while app.step() {}
        assert_eq!(app.screen, Screen::Back(Shelf::System(0), 2));
        let _ = painted(&mut app);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The shelf works as the big pocket-ui's: A on a case starts the game at once (the insert scene, then the game),
    /// X opens its card; on the card X turns it, A plays, B goes back to the shelf. The same in the crate.
    #[test]
    fn a_on_the_shelf_plays_at_once_and_x_opens_the_card() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("shelf-keys");
        let mut app = App::new(gba_card(&d, &["Advance Wars", "Golden Sun"]), &d.join("data"));
        app.settings.sealed = false;
        to_system(&mut app, 0);
        app.key(Key::A);
        assert_eq!(app.screen, Screen::Shelf(Shelf::System(0)));
        app.key(Key::Right);
        let _ = painted(&mut app);
        assert!(app.key(Key::A));
        assert_eq!(app.screen, Screen::Insert(Shelf::System(0)), "A plays: no card first");
        let mut t = 0;
        while app.step() {
            t += 100;
            app.clock = Some(std::time::Duration::from_millis(t));
            let _ = painted(&mut app);
            assert!(t < 8000, "the scene ends");
        }
        assert_eq!(app.start.as_ref().map(|i| i.title.clone()), Some("Golden Sun".to_string()), "the chosen game starts");
        // X: the card, and from there as before.
        let mut app = App::new(gba_card(&d, &["Advance Wars"]), &d.join("data"));
        to_system(&mut app, 0);
        app.key(Key::A);
        assert!(app.key(Key::X));
        assert_eq!(app.screen, Screen::Card(Shelf::System(0)));
        assert!(app.key(Key::B));
        assert_eq!(app.screen, Screen::Shelf(Shelf::System(0)));
        // An empty shelf starts nothing.
        let mut empty = App::new(Vec::new(), &d.join("data-empty"));
        empty.screen = Screen::Shelf(Shelf::Favourites);
        assert!(!empty.key(Key::A) && !empty.key(Key::X));
        assert_eq!(empty.screen, Screen::Shelf(Shelf::Favourites));
        std::fs::remove_dir_all(&d).unwrap();
    }

    fn solid_png(path: &Path, w: u32, h: u32, rgb: [u8; 3]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let f = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
        let mut e = png::Encoder::new(f, w, h);
        e.set_color(png::ColorType::Rgb);
        e.set_depth(png::BitDepth::Eight);
        let px: Vec<u8> = (0..w * h).flat_map(|_| rgb).collect();
        e.write_header().unwrap().write_image_data(&px).unwrap();
    }

    /// Real spines: a photo in `Roms/<SYSTEM>/spines/` (the card's own) or where ScreenScraper puts it
    /// (`<data>/boxsides/<system>/`) stands on the shelf in place of the painted spine, its colour on the board; a game
    /// without one keeps the painted spine. Sealed games keep their film over the photo.
    #[test]
    fn real_spine_photos_stand_on_the_shelf() {
        let d = temp("spines");
        let systems = gba_card(&d, &["Advance Wars", "Golden Sun", "Metroid Fusion"]);
        // A magenta spine of the card's own, a cyan one from ScreenScraper; Metroid has none. A landscape photo is
        // stood up.
        solid_png(&d.join("Roms/GBA/spines/Advance Wars.png"), 40, 400, [250, 0, 250]);
        solid_png(&pocket_ui::screenscraper::path(&d.join("data"), pocket_ui::screenscraper::Face::BoxSide, "gba", &d.join("Roms/GBA/Golden Sun.gba")), 420, 36, [0, 240, 250]);
        let mut app = App::new(systems, &d.join("data"));
        app.settings.sealed = false;
        app.remake();
        let items = app.items(Shelf::System(0));
        let spine_of = |t: &str| items.iter().find(|i| i.title == t).unwrap().spine.clone();
        assert!(spine_of("Advance Wars").is_some_and(|p| p.ends_with("spines/Advance Wars.png")));
        assert!(spine_of("Golden Sun").is_some_and(|p| p.ends_with("boxsides/gba/Golden Sun.png")));
        assert_eq!(spine_of("Metroid Fusion"), None);
        to_system(&mut app, 0);
        app.key(Key::A);
        assert_eq!(app.screen, Screen::Shelf(Shelf::System(0)));
        let buf = painted(&mut app);
        let near = |p: u32, c: u32| (0..3).all(|i| ((p >> (i * 8)) & 0xff).abs_diff((c >> (i * 8)) & 0xff) < 40);
        let shelf = &buf[(200 * W) as usize..(BOARD_Y as u32 * W) as usize];
        let magenta = shelf.iter().filter(|&&p| near(p, 0xfa00fa)).count();
        let cyan = shelf.iter().filter(|&&p| near(p, 0x00f0fa)).count();
        assert!(magenta > 400, "the card's own spine photo is on the shelf ({magenta} px)");
        assert!(cyan > 400, "ScreenScraper's spine photo is on the shelf ({cyan} px)");
        assert_eq!(app.art.photos, 2, "two photos read, the third case painted");
        // Without the photos: the painted spines, none of those colours.
        let mut plain = App::new(gba_card(&d.join("plain"), &["Advance Wars", "Golden Sun", "Metroid Fusion"]), &d.join("plain/data"));
        plain.settings.sealed = false;
        plain.remake();
        plain.key(Key::A);
        let buf = painted(&mut plain);
        let shelf = &buf[(200 * W) as usize..(BOARD_Y as u32 * W) as usize];
        assert_eq!(shelf.iter().filter(|&&p| near(p, 0xfa00fa) || near(p, 0x00f0fa)).count(), 0);
        // Sealed: the film goes over the photo (the spine differs from the bare one).
        let mut sealed = App::new(gba_card(&d, &["Advance Wars", "Golden Sun", "Metroid Fusion"]), &d.join("data"));
        let it = sealed.items(Shelf::System(0)).iter().find(|i| i.title == "Advance Wars").unwrap().clone();
        assert!(it.sealed && it.spine.is_some());
        let k = sealed.spine_k(pocket_ui::media::Medium::of("gba")).0;
        let wrapped = sealed.art.spine(&mut sealed.text, &it, k);
        let bare = sealed.art.spine(&mut sealed.text, &Item { sealed: false, ..it.clone() }, k);
        assert!(wrapped.px != bare.px, "the film is over the photo");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Settings > pocket-ui covers only, switched while the shelf's pictures are made: the case front, the painted spine
    /// and the spine's colours are the other cover's at once, both ways, and still after the next start. The game has both an
    /// `Imgs/` picture and a saved cover, so nothing but the file behind the cover changes.
    #[test]
    fn own_box_art_changes_the_case_and_its_spine_at_once_and_for_the_next_start() {
        const IMGS: [u8; 3] = [210, 30, 40];
        const OWN: [u8; 3] = [30, 60, 210];
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("own-box-art");
        let data = d.join("data");
        let names = ["Advance Wars", "Golden Sun", "Metroid Fusion"];
        let systems = gba_card(&d, &names);
        for n in names {
            solid_png(&d.join(format!("Roms/GBA/Imgs/{n}.png")), 128, 128, IMGS);
            solid_png(&pocket_ui::covers::cover_path(&data, "gba", &d.join(format!("Roms/GBA/{n}.gba"))), 128, 128, OWN);
        }
        // Metroid has a real spine photo on the card: it stands there whatever cover shows.
        solid_png(&d.join("Roms/GBA/spines/Metroid Fusion.png"), 40, 400, [250, 0, 250]);
        // More red or more blue pixels, on the front, on the spine and over the whole shelf page.
        let tint = |px: &[u32]| {
            let far = |a: u32, b: u32| a > b + 60;
            let (r, b) = (|p: &u32| (p >> 16) & 0xff, |p: &u32| p & 0xff);
            (px.iter().filter(|p| far(r(p), b(p))).count(), px.iter().filter(|p| far(b(p), r(p))).count())
        };
        let shows = |app: &mut App, own: bool, when: &str| {
            app.screen = Screen::Shelf(Shelf::System(0));
            app.defer = false;
            app.drain_preload();
            let page = painted(app);
            app.schedule_preload();
            app.preload.settle(5000);
            app.drain_preload();
            let after = painted(app);
            let items = app.items(Shelf::System(0));
            let k = app.spine_k(pocket_ui::media::Medium::Gba).0;
            for it in items.iter() {
                assert_eq!(it.cover.as_ref().unwrap().starts_with(&data), own, "{when}: {}", it.title);
                let front = app.art.front(&mut app.text, it, 1.0);
                let (red, blue) = tint(&front.px);
                assert!(if own { blue > 4 * red } else { red > 4 * blue }, "{when}: {}'s front has {red} red and {blue} blue pixels", it.title);
                let spine = app.art.spine(&mut app.text, it, k);
                if it.spine.is_some() {
                    let magenta = spine.px.iter().filter(|p| (*p >> 16) & 0xff > 180 && (*p >> 8) & 0xff < 60 && *p & 0xff > 180).count();
                    assert!(magenta * 2 > spine.px.len(), "{when}: the card's own spine photo stays");
                    continue;
                }
                let (red, blue) = tint(&spine.px);
                assert!(if own { blue > 4 * red } else { red > 4 * blue }, "{when}: {}'s spine has {red} red and {blue} blue pixels", it.title);
            }
            (page, after)
        };
        // Switched with pictures of the shelf decoded ahead and not yet taken over: they are the old cover's.
        let flip = |app: &mut App| {
            app.art.forget_made();
            app.schedule_preload();
            app.preload.settle(5000);
            assert!(app.preload.busy(), "pictures wait to be taken over");
            app.screen = cat_row(app.has(), Row::OwnBoxArt);
            assert!(app.key(Key::A));
        };
        let mut app = App::new(systems.clone(), &data);
        app.settings.sealed = false;
        app.settings.save();
        app.remake();
        assert_eq!(app.setting_value(Row::OwnBoxArt), t("Off"));
        let before = shows(&mut app, false, "off");
        flip(&mut app);
        assert_eq!(app.setting_value(Row::OwnBoxArt), t("On"));
        let on = shows(&mut app, true, "on");
        assert!(before.0 != on.0 && before.1 != on.1, "the shelf page itself changes");
        flip(&mut app);
        assert!(shows(&mut app, false, "off again") == before, "the page as it was");
        // Switched on and closed before the shelf was seen again: the next start reads no old colours from the card.
        flip(&mut app);
        drop(app);
        let mut next = App::new(systems, &data);
        assert!(shows(&mut next, true, "the next start") == on, "the page as it was with the setting on");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The finished box art run looked at every game with the `Imgs/` pictures counted; switching to pocket-ui's own
    /// covers starts another at the next tick, and the cover it brings is on the case. With Box art off nothing starts.
    #[test]
    fn own_box_art_gets_the_missing_covers_at_the_next_tick() {
        struct Collection;
        impl crate::boxart::Remote for Collection {
            fn open(&self, url: &str) -> crate::boxart::Reply {
                let body = if url.ends_with("/Named_Boxarts/") {
                    br#"<a href="Advance%20Wars.png">x</a>"#.to_vec()
                } else if url.ends_with("/Advance%20Wars.png") {
                    let mut out = Vec::new();
                    let mut e = png::Encoder::new(&mut out, 64, 64);
                    e.set_color(png::ColorType::Rgb);
                    e.write_header().unwrap().write_image_data(&[90; 64 * 64 * 3]).unwrap();
                    out
                } else {
                    return crate::boxart::Reply::NotThere;
                };
                crate::boxart::Reply::Body(Box::new(std::io::Cursor::new(body)))
            }
        }
        let d = temp("own-fetch");
        let data = d.join("data");
        let mut app = App::new(gba_card(&d, &["Advance Wars"]), &data);
        solid_png(&d.join("Roms/GBA/Imgs/Advance Wars.png"), 64, 64, [210, 30, 40]);
        app.wifi = true;
        app.settings.screenscraper = false;
        let run = |app: &mut App| {
            crate::memory::SAMPLE.with(|s| s.set(Some((128 << 20, 100 << 20, 8 << 20))));
            app.tick_boxart(&|| true, || Box::new(Collection));
            crate::memory::SAMPLE.with(|s| s.set(None));
            let t0 = std::time::Instant::now();
            while app.boxart.busy() {
                assert!(t0.elapsed() < std::time::Duration::from_secs(10), "the run ends");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            app.take_boxart()
        };
        let cover = |app: &mut App| app.items(Shelf::System(0))[0].cover.clone();
        assert!(!run(&mut app), "the game has its Imgs/ picture");
        assert!(!run(&mut app));
        assert_eq!(app.boxart.runs, 1, "a finished run waits for the next start");
        app.screen = cat_row(app.has(), Row::OwnBoxArt);
        assert!(app.key(Key::A));
        assert_eq!(cover(&mut app), None, "no cover saved yet: the painted case");
        assert!(run(&mut app), "the cover came");
        assert_eq!(app.boxart.runs, 2);
        assert_eq!(cover(&mut app), Some(pocket_ui::covers::cover_path(&data, "gba", &d.join("Roms/GBA/Advance Wars.gba"))));
        app.settings.box_art = false;
        assert!(app.key(Key::A));
        assert!(!run(&mut app));
        assert_eq!(app.boxart.runs, 2, "Box art is off: nothing goes online");
        assert_eq!(cover(&mut app), Some(d.join("Roms/GBA/Imgs/Advance Wars.png")));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_deferred_move_decodes_nothing_and_the_cover_follows() {
        let d = temp("defer");
        let rom = d.join("Roms/GBA/A.gba");
        std::fs::create_dir_all(rom.parent().unwrap().join("Imgs")).unwrap();
        std::fs::write(&rom, b"x").unwrap();
        let rom2 = d.join("Roms/GBA/B.gba");
        std::fs::write(&rom2, b"x").unwrap();
        let sys = System { name: "gba".into(), fullname: "Game Boy Advance".into(), emulator: None, core: None, emulators: Vec::new(), parts: Vec::new(), games: vec![Game { name: "A".into(), path: rom }, Game { name: "B".into(), path: rom2 }] };
        let mut app = App::new(vec![sys], &d.join("data"));
        app.defer = true;
        to_system(&mut app, 0);
        app.key(Key::A);
        let _ = painted(&mut app);
        assert!(app.pending, "the first front is stood in for");
        app.defer = false;
        let _ = painted(&mut app);
        assert!(!app.pending);
        app.defer = true;
        let _ = painted(&mut app);
        assert!(!app.pending, "a made front is shown at once");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Back from a game: the way back starts dark with the case on its way, runs `EJECT` (650 to 800 ms), and ends on
    /// the game's own shelf with that game chosen, its last frame the shelf's own picture; Home's choice is that shelf.
    #[test]
    fn back_from_a_game_its_case_goes_home_to_the_shelf_on_that_game() {
        assert!((650..=800).contains(&EJECT.as_millis()) && EJECT_OUT < EJECT);
        let d = temp("eject");
        let mut app = App::new(gba_card(&d, &["A", "B", "C", "D"]), &d.join("data"));
        let c = d.join("Roms/GBA/C.gba");
        let s = app.eject_to("gba", &c).expect("C is on the GBA shelf");
        assert_eq!((s, app.screen), (Shelf::System(0), Screen::Eject(Shelf::System(0))));
        assert_eq!(app.selected(s).map(|i| i.path), Some(c.clone()));
        assert!(app.animating());
        let lit = |b: &[u32]| b.iter().filter(|&&p| p & 0xf0f0f0 != 0).count();
        app.clock = Some(std::time::Duration::ZERO);
        let first = painted(&mut app);
        app.clock = Some(EJECT_OUT);
        let middle = painted(&mut app);
        app.clock = Some(EJECT_OUT + (EJECT - EJECT_OUT) / 2);
        let half = painted(&mut app);
        app.clock = Some(EJECT);
        let last = painted(&mut app);
        assert!(lit(&first) * 20 < first.len(), "it starts dark, the case still below the screen ({} lit)", lit(&first));
        assert!(lit(&middle) > lit(&first) && lit(&middle) * 4 < middle.len(), "the case in the middle of the dark page");
        assert!(lit(&half) > lit(&middle), "the shelf comes up");
        assert!(!app.step(), "the way back is over at EJECT");
        assert_eq!(app.screen, Screen::Shelf(s));
        let shelf = painted(&mut app);
        assert!(last == shelf, "its last frame is the shelf's own picture");
        assert!(half != shelf && middle != shelf);
        assert_eq!(app.home_entries()[app.home_sel], s, "B goes Home onto that shelf");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Any button ends the way back at once, on the shelf (the button does nothing else); a game no longer on the card
    /// has no way back (Home as always).
    #[test]
    fn a_button_ends_the_way_back_and_a_missing_game_has_none() {
        let d = temp("eject-key");
        let mut app = App::new(gba_card(&d, &["A", "B"]), &d.join("data"));
        for key in [Key::B, Key::A, Key::Menu, Key::Right] {
            app.eject_to("gba", &d.join("Roms/GBA/B.gba")).unwrap();
            let _ = painted(&mut app);
            assert!(app.key(key));
            assert_eq!(app.screen, Screen::Shelf(Shelf::System(0)), "{key:?}");
            assert_eq!(app.sel[slot(Shelf::System(0))], 1, "{key:?}");
            assert!(app.start.is_none() && !app.to_allium && !app.animating());
        }
        app.screen = Screen::Home;
        assert_eq!(app.eject_to("gba", &d.join("Roms/GBA/Gone.gba")), None);
        assert_eq!(app.screen, Screen::Home);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_insert_scene_ends_with_the_game_chosen_and_its_pictures_gone() {
        let d = temp("insert");
        let rom = d.join("Roms/GBA/Advance Wars (USA).gba");
        std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
        std::fs::write(&rom, b"x").unwrap();
        let sys = System { name: "gba".into(), fullname: "Game Boy Advance".into(), emulator: None, core: None, emulators: Vec::new(), parts: Vec::new(), games: vec![Game { name: "Advance Wars".into(), path: rom.clone() }] };
        let mut app = App::new(vec![sys], &d.join("data"));
        for k in [Key::A, Key::A, Key::A] {
            app.key(k);
            let _ = painted(&mut app);
        }
        assert!(matches!(app.screen, Screen::Insert(_)));
        assert!(app.insert.as_ref().is_some_and(|i| i.has_rig()), "the GBA's real console");
        let mut t = 0;
        while app.step() {
            t += 100;
            app.clock = Some(std::time::Duration::from_millis(t));
            let _ = painted(&mut app);
            assert!(t < 5000, "the scene ends");
        }
        assert_eq!(app.start.as_ref().map(|i| i.path.clone()), Some(rom));
        assert!(app.insert.is_none(), "the console's pictures are dropped");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The insert scene keeps the card small (`insert::Backdrop`) and paints every frame exactly as with the whole
    /// card kept: for several systems, sealed and not, with a noisy cover (the hardest case front to keep), in
    /// every colours choice; every 30 ms of the scene until its end. Its medium, made before the console's pictures (so the
    /// two are never in memory at once), is the one made after them; the library keeps no rig after the scene and
    /// no case templates from browsing during it.
    #[test]
    fn the_insert_scene_over_its_small_card_paints_what_the_full_card_painted() {
        let d = temp("backdrop");
        let games = [("gba", "Golden Sun (USA).gba"), ("snes", "Chrono Trigger (USA).sfc"), ("nes", "Mega Man 2 (USA).nes"), ("psx", "Spyro (USA).chd"), ("megadrive", "Sonic (World).md"), ("gb", "Tetris (World).gb")];
        let mut seed = 0x9e37_79b9u32;
        for (n, (system, file)) in games.into_iter().enumerate() {
            let colours = crate::settings::Colours::ALL[n % crate::settings::Colours::ALL.len()];
            let rom = d.join("Roms").join(system).join(file);
            std::fs::create_dir_all(rom.parent().unwrap().join("Imgs")).unwrap();
            std::fs::write(&rom, b"x").unwrap();
            let stem = file.rsplit_once('.').unwrap().0;
            if n % 2 == 0 {
                let f = std::io::BufWriter::new(std::fs::File::create(rom.parent().unwrap().join(format!("Imgs/{stem}.png"))).unwrap());
                let mut e = png::Encoder::new(f, 160, 160);
                e.set_color(png::ColorType::Rgb);
                e.set_depth(png::BitDepth::Eight);
                let px: Vec<u8> = (0..160 * 160 * 3)
                    .map(|_| {
                        seed ^= seed << 13;
                        seed ^= seed >> 17;
                        seed ^= seed << 5;
                        seed as u8
                    })
                    .collect();
                e.write_header().unwrap().write_image_data(&px).unwrap();
            }
            let name = file.split(" (").next().unwrap().to_string();
            let sys = System { name: system.into(), fullname: system.into(), emulator: None, core: None, emulators: Vec::new(), parts: Vec::new(), games: vec![Game { name, path: rom }] };
            let mut app = App::new(vec![sys], &d.join(format!("data-{system}")));
            app.settings.colours = colours;
            app.settings.sealed = n % 3 == 0;
            app.remake();
            app.clock = Some(std::time::Duration::ZERO);
            app.screen = Screen::Card(Shelf::System(0));
            let _ = painted(&mut app);
            app.key(Key::A);
            let _ = painted(&mut app);
            let what = format!("{system} {colours:?} sealed {}", app.settings.sealed);
            assert!(matches!(app.screen, Screen::Insert(_)) && app.insert.is_some(), "{what}: the insert scene");
            // The card as the scene got it before: the page, then the card with the case bare.
            let bare = Item { sealed: false, ..app.selected(Shelf::System(0)).unwrap() };
            let mut card = vec![0u32; (W * H) as usize];
            let mut c = Canvas::new(&mut card, W, H);
            c.clear(app.pal().void);
            app.paint_card_with(&mut c, Shelf::System(0), &bare);
            // Of the case templates browsing left (the header's and the card's sizes here), none stays; at most the one
            // the scene's own first frame made.
            assert!(pocket_ui::media::templates_kept() <= 1, "{what}: {} case templates kept", pocket_ui::media::templates_kept());
            let ins = app.insert.as_mut().unwrap();
            // The medium, made before the console now, is the one made after it.
            assert!(ins.medium_as_after_the_console(&mut app.text, &mut app.art, &bare), "{what}: the medium");
            let kept = ins.backdrop_bytes();
            eprintln!("{what}: card kept in {kept} bytes ({:.1} %)", kept as f64 * 100.0 / (card.len() * 4) as f64);
            assert!(kept * 5 < card.len() * 4, "{what}: {kept} bytes kept of {}", card.len() * 4);
            let (mut small, mut full) = (vec![0u32; card.len()], vec![0u32; card.len()]);
            let mut ms = 0;
            while !ins.done(std::time::Duration::from_millis(ms)) {
                let t = std::time::Duration::from_millis(ms);
                ins.paint(&mut Canvas::new(&mut small, W, H), t);
                ins.paint_over_a_full_copy(&mut Canvas::new(&mut full, W, H), &card, t);
                let differ = small.iter().zip(&full).filter(|(a, b)| a != b).count();
                assert_eq!(differ, 0, "{what} at {ms} ms: {differ} pixels differ");
                ms += 30;
                assert!(ms < 8000, "{what}: the scene ends");
            }
            assert!(ms > 900, "{what}: a whole scene compared ({ms} ms)");
            let scale = ins.rig_scale();
            let loads = pocket_ui::insert_scene::rig_loads();
            app.insert = None;
            if let Some(blocks) = scale {
                assert!(pocket_ui::insert_scene::warm_rig_scaled(system, pocket_ui::media::Game::of(system, file), blocks));
                assert_eq!(pocket_ui::insert_scene::rig_loads(), loads + 1, "{what}: no rig kept after the scene");
                pocket_ui::insert_scene::forget_rigs();
            }
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// One pass of a test that paints two apps side by side and compares them, run again when the wall clock's minute
    /// turned during it: the header's clock then differs between the two for a reason no paint has (it shows the real
    /// time). Any other failure is the test's failure; at most three passes. The calling test holds `ENV_LOCK`: tests that
    /// pin the clock (`POCKET_MINI_CLOCK`) set it under that lock, so a pinned "14:30" never lands between two frames.
    fn same_minute<T>(what: &str, mut pass: impl FnMut(u32) -> Result<T, String>) -> T {
        for n in 0..3 {
            let m0 = pocket_ui::room_light::minute_now() as u32;
            match pass(n) {
                Ok(v) => return v,
                Err(e) if pocket_ui::room_light::minute_now() as u32 != m0 => eprintln!("{what}: the minute turned during the pass, once more ({e})"),
                Err(e) => panic!("{e}"),
            }
        }
        panic!("{what}: the minute turned in three passes in a row")
    }

    /// The canvas `buf` and the framebuffer's page on screen are both exactly `reference`.
    fn screen_is(buf: &[u32], fb: &crate::fb::Framebuffer, reference: &[u32], w: usize, what: &str) -> Result<(), String> {
        let differ = buf.iter().zip(reference).filter(|(a, b)| a != b).count();
        if differ > 0 {
            return Err(format!("{what}: {differ} pixels of the canvas differ from the frame painted whole"));
        }
        let shown = reference.iter().enumerate().filter(|&(i, &p)| fb.shown(i % w, i / w) != p & 0xff_ffff).count();
        if shown > 0 {
            return Err(format!("{what}: {shown} pixels on the screen differ"));
        }
        Ok(())
    }

    /// The case turn run to its end on the clock (as the device does over [`TURN`]).
    fn turn_done(app: &mut App) {
        let c = app.clock;
        app.clock = Some(TURN);
        while app.step() {}
        app.clock = c;
    }

    /// Shelf moves and the game card's turns as the device shows them (`paint_dirty`, then `crate::send`): on the
    /// screen every frame is exactly the frame painted from nothing, at 750x560 and 640x480 with two and three pages,
    /// also across the changes between shelf, card and Home. On the shelf what goes to the framebuffer is well under
    /// what the paint redrew (a held move to the shelf's end shifts every case, yet the empty wall, the board and most
    /// of the header stay as they were).
    #[test]
    fn shelf_moves_and_card_turns_on_the_screen_are_the_frames_painted_whole_sending_less() {
        let _env = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = temp("send-tiles");
        let dir = d.join("Roms/GBA");
        std::fs::create_dir_all(&dir).unwrap();
        let games: Vec<Game> = (0..40)
            .map(|i| {
                let path = dir.join(format!("Game {i:02} of the shelf.gba"));
                std::fs::write(&path, b"x").unwrap();
                Game { name: format!("{} Quest {i:02}", ["Fire", "Ocean", "Golden", "Star"][i % 4]), path }
            })
            .collect();
        let keys: Vec<Key> = std::iter::repeat_n(Key::Right, 30).chain([Key::Left, Key::Left, Key::Y, Key::X, Key::X, Key::X, Key::B, Key::Right, Key::B, Key::Right]).collect();
        for (n, (w, h)) in [(750u32, 560u32), (640, 480)].into_iter().enumerate() {
            let (painted, sent, turned) = same_minute(&format!("{w}x{h}"), |pass| {
                let make = |tag: &str| {
                    let sys = System { name: "gba".into(), fullname: "Game Boy Advance".into(), emulator: None, core: None, emulators: Vec::new(), parts: Vec::new(), games: games.clone() };
                    let mut app = App::new(vec![sys], &d.join(format!("data-{w}-{tag}-{pass}")));
                    app.header_time = Some("12:34");
                    app.set_screen(w, h);
                    app.clock = Some(std::time::Duration::ZERO);
                    app.screen = Screen::Shelf(Shelf::System(0));
                    app
                };
                let (mut dev, mut whole) = (make("dev"), make("whole"));
                let fb_path = d.join(format!("fb-{w}"));
                let mut fb = crate::fb::Framebuffer::file(&fb_path, w, h, 2 + n as u32, false).unwrap();
                let mut tiles = crate::tiles::Changed::default();
                let (mut buf, mut reference) = (vec![0u32; (w * h) as usize], vec![0u32; (w * h) as usize]);
                let (mut painted, mut sent) = (0i64, 0i64);
                let (mut kept, mut turned) = (false, false);
                let (mut turn_frames, mut turn_small) = (0, 0);
                for (i, key) in keys.iter().enumerate() {
                    let changed = dev.key(*key);
                    whole.key(*key);
                    let mut frames = 0;
                    // The turn's frames a blank apart on the clock (16 ms), each painted on the one before.
                    dev.clock = Some(std::time::Duration::ZERO);
                    whole.clock = dev.clock;
                    loop {
                        let rects = dev.paint_dirty(&mut Canvas::new(&mut buf, w, h), kept && changed);
                        let area = |r: &Option<Vec<(i32, i32, i32, i32)>>| r.as_ref().map_or((w * h) as i64, |v| v.iter().map(|x| (x.2 * x.3) as i64).sum());
                        let on_shelf = matches!(dev.screen, Screen::Shelf(_));
                        if on_shelf {
                            painted += area(&rects);
                        }
                        let out = crate::send(&mut fb, &mut tiles, &buf, &dev, rects, kept && changed);
                        if on_shelf {
                            sent += area(&out);
                        }
                        kept = dev.keeps_canvas();
                        whole.paint(&mut Canvas::new(&mut reference, w, h));
                        let what = format!("{w}x{h} key {i} {key:?} frame {frames} on {:?}", dev.screen);
                        screen_is(&buf, &fb, &reference, w as usize, &what)?;
                        turned |= matches!(dev.screen, Screen::Back(..));
                        if matches!(dev.screen, Screen::Back(_, 0 | 1)) {
                            turn_frames += 1;
                            // Only the case's surroundings go out (the first frame of each half is the whole page).
                            if area(&out) * 3 < (w * h) as i64 {
                                turn_small += 1;
                            }
                        }
                        if !dev.animating() {
                            break;
                        }
                        dev.clock = Some(std::time::Duration::from_millis(16 * (frames as u64 + 1)));
                        whole.clock = dev.clock;
                        assert_eq!(dev.step(), whole.step(), "{what}: both run alike");
                        frames += 1;
                        assert!(frames < 100, "{what}: the animation ends");
                    }
                }
                let _ = std::fs::remove_file(&fb_path);
                // Two turns (to the back, to the front) of TURN at a frame per 16 ms; all but each half's first frame small.
                assert!(turn_frames >= 2 * (TURN.as_millis() as i32 / 16), "{w}x{h}: {turn_frames} turn frames, a frame per blank");
                assert!(turn_small + 4 >= turn_frames, "{w}x{h}: {turn_small} of {turn_frames} turn frames sent only the case's rectangle");
                Ok((painted, sent, turned))
            });
            assert!(turned, "{w}x{h}: the game card was turned");
            assert!(sent * 10 < painted * 7, "{w}x{h}: on the shelf sent {sent} of {painted} painted pixels");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The shelf's looks and moves of 0.7.5 as the device shows them (`paint_dirty`, then `crate::send`): grained wood
    /// board, retro and Barlow chrome, star and completed pips, the lived-in shelf, the quick filters (Up/Down), the
    /// system jumps (L2/R2), Home and the console page. On the screen every frame is exactly the frame painted from
    /// nothing, in every colour set, Normal and Large, at 750x560 and 640x480; a filter or the lived-in shelf
    /// paints whole and so is sent whole, and the straight shelf's incremental moves still send only what changed.
    #[test]
    fn shelf_looks_filters_and_jumps_on_the_screen_are_the_frames_painted_whole() {
        let _lock = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::parity::apply_console_looks(&Settings::default());
        let d = temp("send-tiles-looks");
        let mut systems = Vec::new();
        let gba: Vec<String> = (0..18).map(|i| format!("{} Quest {i:02} ({})", ["Fire", "Ocean", "Golden", "Star"][i % 4], ["USA", "Europe", "Japan"][i % 3])).collect();
        systems.extend(card_of(&d, "gba", "GBA", "gba", &gba.iter().map(String::as_str).collect::<Vec<_>>()));
        let snes: Vec<String> = (0..10).map(|i| format!("Super Quest {i:02} (USA)")).collect();
        systems.extend(card_of(&d, "snes", "SFC", "sfc", &snes.iter().map(String::as_str).collect::<Vec<_>>()));
        use crate::settings::{Colours, Style, TextSize};
        let looks = [
            ((750u32, 560u32), Style::Retro, TextSize::Normal, Colours::Cocoa, false),
            ((750, 560), Style::Barlow, TextSize::Large, Colours::Light, true),
            ((640, 480), Style::Retro, TextSize::Large, Colours::Famicom, true),
            ((640, 480), Style::Barlow, TextSize::Normal, Colours::Olive, false),
        ];
        let mut keys: Vec<Key> = std::iter::repeat_n(Key::Right, 6).collect();
        keys.extend([Key::Y, Key::Right, Key::Right, Key::Down, Key::Right, Key::Down, Key::Down, Key::Right, Key::Right, Key::Up, Key::Up, Key::Up]);
        keys.extend(std::iter::repeat_n(Key::Right, 4));
        keys.extend([Key::R2, Key::Right, Key::Right, Key::Y, Key::Left, Key::L2, Key::Left, Key::Right, Key::B, Key::Right, Key::X, Key::R, Key::L, Key::B, Key::A, Key::Right, Key::Right]);
        for (n, ((w, h), style, size, colours, lived_in)) in looks.into_iter().enumerate() {
            let what0 = format!("{w}x{h} {style:?} {size:?} {colours:?} lived-in {lived_in}");
            let (painted, sent, straight_painted, straight_sent) = same_minute(&what0, |pass| {
                let make = |tag: &str| {
                    let mut app = App::new(systems.clone(), &d.join(format!("data-{n}-{tag}-{pass}")));
                    for (i, g) in app.systems[0].games.clone().iter().enumerate() {
                        if i % 3 == 1 {
                            app.favourites.toggle("gba", &g.name, &g.path);
                        }
                        if i % 4 == 2 {
                            app.completed.toggle(&g.path);
                        }
                    }
                    app.settings.style = style;
                    app.settings.text_size = size;
                    app.settings.colours = colours;
                    app.settings.lived_in = lived_in;
                    app.restyle();
                    app.remake();
                    app.set_screen(w, h);
                    app.clock = Some(std::time::Duration::ZERO);
                    app.screen = Screen::Shelf(Shelf::System(0));
                    app
                };
                let (mut dev, mut whole) = (make("dev"), make("whole"));
                let fb_path = d.join(format!("fb-looks-{n}"));
                let mut fb = crate::fb::Framebuffer::file(&fb_path, w, h, 2 + n as u32 % 2, false).unwrap();
                let mut tiles = crate::tiles::Changed::default();
                let (mut buf, mut reference) = (vec![0u32; (w * h) as usize], vec![0u32; (w * h) as usize]);
                let (mut painted, mut sent, mut straight_painted, mut straight_sent) = (0i64, 0i64, 0i64, 0i64);
                let mut kept = false;
                let mut seen = std::collections::BTreeSet::new();
                for (i, key) in keys.iter().enumerate() {
                    let changed = dev.key(*key);
                    assert_eq!(changed, whole.key(*key), "{what0} key {i} {key:?}: both take the key alike");
                    let mut frames = 0;
                    loop {
                        let rects = dev.paint_dirty(&mut Canvas::new(&mut buf, w, h), kept && changed);
                        let area = |r: &Option<Vec<(i32, i32, i32, i32)>>| r.as_ref().map_or((w * h) as i64, |v| v.iter().map(|x| (x.2 * x.3) as i64).sum());
                        let on_shelf = matches!(dev.screen, Screen::Shelf(_));
                        let straight = on_shelf && !lived_in && dev.shelf_filter == crate::parity::ShelfFilter::All;
                        let p = area(&rects);
                        let incremental = rects.is_some();
                        let out = crate::send(&mut fb, &mut tiles, &buf, &dev, rects, kept && changed);
                        if on_shelf {
                            painted += p;
                            sent += area(&out);
                        }
                        if straight && incremental {
                            straight_painted += p;
                            straight_sent += area(&out);
                        }
                        kept = dev.keeps_canvas();
                        whole.paint(&mut Canvas::new(&mut reference, w, h));
                        let what = format!("{what0} key {i} {key:?} frame {frames} on {:?} filter {:?}", dev.screen, dev.shelf_filter);
                        screen_is(&buf, &fb, &reference, w as usize, &what)?;
                        seen.insert(format!("{:?}", std::mem::discriminant(&dev.screen)));
                        if !dev.animating() {
                            break;
                        }
                        dev.clock = Some(std::time::Duration::from_millis(16 * (frames as u64 + 1)));
                        whole.clock = dev.clock;
                        assert_eq!(dev.step(), whole.step(), "{what}: both run alike");
                        frames += 1;
                        assert!(frames < 100, "{what}: the animation ends");
                    }
                }
                assert!(seen.len() >= 3, "{what0}: shelf, Home and the console page were shown ({seen:?})");
                let _ = std::fs::remove_file(&fb_path);
                Ok((painted, sent, straight_painted, straight_sent))
            });
            assert!(sent <= painted, "{what0}: never more sent than painted ({sent} of {painted})");
            if !lived_in {
                assert!(straight_painted > 0, "{what0}: the straight shelf moved incrementally");
                assert!(straight_sent * 10 < straight_painted * 7, "{what0}: the straight shelf sent {straight_sent} of {straight_painted} painted pixels");
            }
        }
        crate::parity::apply_console_looks(&Settings::default());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The insert scene as the device shows it: each frame painted with the canvas kept from the frame before and put
    /// on a framebuffer page as `run` does it (`crate::send`). On the screen every frame is exactly the
    /// frame painted from nothing, for consoles with their real mechanism and without, sealed and not, at 750x560 and
    /// 640x480, with two and three pages. Once the card is dimmed (before the fade) a frame sends only what changed:
    /// all those frames together less than a third of what whole screens would be.
    #[test]
    fn the_insert_scene_on_the_screen_is_every_frame_painted_whole_while_sending_only_what_changed() {
        let _env = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = temp("insert-tiles");
        let games = [("gba", "Golden Sun (USA).gba"), ("snes", "Chrono Trigger (USA).sfc"), ("psx", "Spyro (USA).chd"), ("gb", "Tetris (World).gb"), ("nes", "Mega Man 2 (USA).nes"), ("pce", "Bonk (USA).pce")];
        let mut settled_seen = 0;
        for (n, (system, file)) in games.into_iter().enumerate() {
            let rom = d.join("Roms").join(system).join(file);
            std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
            std::fs::write(&rom, b"x").unwrap();
            for (w, h) in [(750u32, 560u32), (640, 480)] {
                let pages = 2 + (n as u32 + w) % 2;
                let sealed = n % 3 == 0;
                let what = format!("{system} {w}x{h} sealed {sealed} {pages} pages");
                let (sent, could) = same_minute(&what, |pass| {
                    let make = |tag: &str| {
                        let name = file.split(" (").next().unwrap().to_string();
                        let sys = System { name: system.into(), fullname: system.into(), emulator: None, core: None, emulators: Vec::new(), parts: Vec::new(), games: vec![Game { name, path: rom.clone() }] };
                        let mut app = App::new(vec![sys], &d.join(format!("data-{system}-{w}-{tag}-{pass}")));
                        app.set_screen(w, h);
                        app.settings.sealed = sealed;
                        app.remake();
                        app.clock = Some(std::time::Duration::ZERO);
                        app.screen = Screen::Card(Shelf::System(0));
                        let _ = painted_at(&mut app);
                        app.key(Key::A);
                        app
                    };
                    let (mut dev, mut whole) = (make("dev"), make("whole"));
                    let fb_path = d.join(format!("fb-{system}-{w}"));
                    let mut fb = crate::fb::Framebuffer::file(&fb_path, w, h, pages, false).unwrap();
                    let mut tiles = crate::tiles::Changed::default();
                    let (mut buf, mut reference) = (vec![0u32; (w * h) as usize], vec![0u32; (w * h) as usize]);
                    let (mut sent, mut could) = (0i64, 0i64);
                    let mut kept = false;
                    let mut t = 0u64;
                    loop {
                        dev.clock = Some(std::time::Duration::from_millis(t));
                        whole.clock = Some(std::time::Duration::from_millis(t));
                        let rects = dev.paint_dirty(&mut Canvas::new(&mut buf, w, h), kept);
                        let rects = crate::send(&mut fb, &mut tiles, &buf, &dev, rects, kept);
                        kept = dev.keeps_canvas();
                        whole.paint(&mut Canvas::new(&mut reference, w, h));
                        screen_is(&buf, &fb, &reference, w as usize, &format!("{what} at {t} ms"))?;
                        if let Some(r) = &rects {
                            sent += r.iter().map(|&(_, _, rw, rh)| (rw * rh) as i64).sum::<i64>();
                            could += (w * h) as i64;
                        }
                        let (a, b) = (dev.step(), whole.step());
                        assert_eq!(a, b, "{what}: both scenes run alike");
                        if !a {
                            break;
                        }
                        t += 33;
                        assert!(t < 8000, "{what}: the scene ends");
                    }
                    assert!(dev.start.is_some(), "{what}: the game starts");
                    let _ = std::fs::remove_file(&fb_path);
                    Ok((sent, could))
                });
                if could > 0 {
                    settled_seen += 1;
                    assert!(sent * 3 < could, "{what}: the settled frames sent {sent} of {could} pixels");
                }
            }
        }
        assert!(settled_seen >= 8, "the scene settles for most consoles ({settled_seen} of 12)");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Nothing goes through anything (a SNES cartridge once went through the console on its way): on its way
    /// from the case to over its slot a medium is in front of the console, for every console the Mini has a rig for, at
    /// the Mini's own scale; and it goes behind the console only where the console does not cover it (no jump).
    #[test]
    fn a_game_on_its_way_to_the_console_never_goes_through_it() {
        let d = temp("through");
        let mut wrong = Vec::new();
        for (system, file) in [("snes", "Chrono Trigger (USA).sfc"), ("gba", "Golden Sun (USA).gba"), ("gb", "Tetris (World).gb"), ("gbc", "Wario Land 3 (World).gbc"), ("nes", "Mega Man 2 (USA).nes"), ("megadrive", "Sonic (World).md"), ("psx", "Spyro (USA).chd"), ("gamegear", "Shinobi (USA).gg"), ("mastersystem", "Alex Kidd (World).sms"), ("pcengine", "Bonk (USA).pce")] {
            let rom = d.join("Roms").join(system).join(file);
            std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
            std::fs::write(&rom, b"x").unwrap();
            let name = file.split(" (").next().unwrap().to_string();
            let sys = System { name: system.into(), fullname: system.into(), emulator: None, core: None, emulators: Vec::new(), parts: Vec::new(), games: vec![Game { name, path: rom }] };
            let mut app = App::new(vec![sys], &d.join(format!("data-{system}")));
            app.settings.sealed = false;
            app.clock = Some(std::time::Duration::ZERO);
            for k in [Key::A, Key::A, Key::A] {
                app.key(k);
                let _ = painted(&mut app);
            }
            assert!(matches!(app.screen, Screen::Insert(_)), "{system}: the insert scene");
            let Some(ins) = app.insert.as_mut().filter(|i| i.has_rig()) else { continue };
            let frames = ins.hidden_by_the_console((W as i32, H as i32));
            assert!(frames.iter().any(|f| f.1 < 1.0), "{system}: frames on its way");
            // On its way nothing of it is behind the console (before the fix: 8 000 to 22 000 px, it went through the
            // console); only a game for a slot at the back fades on the last stretch from in front of the console to behind
            // its top, where it is over its slot, and what is hidden then grows smoothly, frames 10 ms apart (before: ~2 000
            // px at once).
            let mut before = 0;
            for (ms, fly, hidden) in frames {
                if std::env::var_os("THROUGH_LOG").is_some() {
                    eprintln!("{system} {ms} fly {fly:.3} hidden {hidden}");
                }
                if fly < pocket_ui::insert_scene::REAR_SINK_FROM && hidden > 40 {
                    wrong.push(format!("{system} {ms} ms (fly {fly:.2}): {hidden} px of the game behind the console on its way"));
                }
                if hidden > before + 600 {
                    wrong.push(format!("{system} {ms} ms (fly {fly:.2}): {} px more of the game behind the console at once", hidden - before));
                }
                before = hidden;
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn an_empty_favourites_shelf_tells_how_to_fill_it() {
        let d = temp("favs");
        let mut app = App::new(Vec::new(), &d);
        app.screen = Screen::Shelf(Shelf::Favourites);
        let buf = painted(&mut app);
        assert!(header_ink(&buf) > 2000);
        std::fs::remove_dir_all(&d).unwrap();
    }

    fn gba_card(d: &Path, names: &[&str]) -> Vec<System> {
        let dir = d.join("Roms/GBA");
        std::fs::create_dir_all(&dir).unwrap();
        let games = names
            .iter()
            .map(|n| {
                let p = dir.join(format!("{n}.gba"));
                std::fs::write(&p, b"x").unwrap();
                Game { name: n.to_string(), path: p }
            })
            .collect();
        vec![System { name: "gba".into(), fullname: "Game Boy Advance".into(), emulator: None, core: None, emulators: Vec::new(), parts: Vec::new(), games }]
    }

    /// Where was I on the card: a game without a line shows nothing of it; Up opens the keyboard with the line typed in
    /// (something to read on it even when empty); START keeps the line and the card shows it, in amber beside the
    /// case; MENU leaves without keeping; the other game of the shelf keeps its own (none); the hint bar names Up.
    #[test]
    fn where_was_i_is_typed_on_the_card_kept_whole_and_shown_there() {
        let d = temp("where");
        let systems = gba_card(&d, &["Advance Wars", "Golden Sun"]);
        let data = d.join("data");
        let mut app = App::new(systems, &data);
        let s = Shelf::System(0);
        app.screen = Screen::Card(s);
        let it = app.selected(s).unwrap();
        let plain = painted(&mut app);
        assert!(app.card_hint_list(s, &it, false, 0).iter().any(|(k, w)| *k == "↑" && *w == t("Note")));
        assert!(app.key(Key::Up));
        assert_eq!(app.screen, Screen::Note(s));
        let empty = painted(&mut app);
        let amber = empty.iter().filter(|p| **p == pal().amber).count();
        assert!(amber > 400, "the empty keyboard says what the line is for ({amber} amber pixels)");
        // Typed: the cursor starts on q.
        assert!(app.key(Key::A));
        assert!(!app.key(Key::L), "L does nothing on the keyboard");
        assert!(app.key(Key::Start));
        assert_eq!(app.screen, Screen::Card(s));
        assert_eq!(crate::whereami::read(&data, &it.path).as_deref(), Some("q"));
        let shown = painted(&mut app);
        let fx = app.card_front_at().0;
        let changed: Vec<usize> = (0..shown.len()).filter(|&i| shown[i] != plain[i]).collect();
        assert!(changed.iter().filter(|&&i| shown[i] == pal().amber).count() > 30, "the line is seen on the card");
        assert!(changed.iter().all(|&i| (i % W as usize) as i32 > fx), "only the text column changed");
        // MENU leaves without keeping.
        assert!(app.key(Key::Up));
        assert!(app.key(Key::A));
        assert!(app.key(Key::Menu));
        assert_eq!(app.screen, Screen::Card(s));
        assert_eq!(crate::whereami::read(&data, &it.path).as_deref(), Some("q"));
        // The other game has none.
        app.screen = Screen::Shelf(s);
        app.key(Key::Right);
        app.screen = Screen::Card(s);
        let other = app.selected(s).unwrap();
        assert_ne!(other.path, it.path);
        assert_eq!(app.where_line_of(&other.path), None);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn continue_stands_first_on_home_and_a_starts_the_game_played_last_at_once() {
        let d = temp("continue");
        let systems = gba_card(&d, &["Advance Wars", "Golden Sun"]);
        let mut app = App::new(systems, &d.join("data"));
        assert_eq!(&app.home_entries()[..3], &[Shelf::JustPlay, Shelf::Found, Shelf::System(0)], "nothing played: no Continue, Just Play and Search first");
        let gs = d.join("Roms/GBA/Golden Sun.gba");
        app.recents.record("gba", "Golden Sun", &gs, 600);
        app.remake();
        assert_eq!(&app.home_entries()[..2], &[Shelf::Continue, Shelf::Recent]);
        let _ = painted(&mut app);
        assert!(app.key(Key::A));
        assert_eq!(app.screen, Screen::Insert(Shelf::Continue), "straight into the console, no card first");
        let mut t = 0;
        while app.step() {
            t += 100;
            app.clock = Some(std::time::Duration::from_millis(t));
            let _ = painted(&mut app);
            assert!(t < 5000);
        }
        assert_eq!(app.start.as_ref().map(|i| i.path.clone()), Some(gs));
        // B from Continue's card goes back to Home, not to a one-game shelf.
        app.screen = Screen::Card(Shelf::Continue);
        app.key(Key::B);
        assert_eq!(app.screen, Screen::Home);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_game_never_started_is_sealed_until_its_first_start_and_its_film_tears_off_then() {
        let d = temp("sealed");
        let systems = gba_card(&d, &["Advance Wars", "Golden Sun"]);
        let mut app = App::new(systems, &d.join("data"));
        let gs = d.join("Roms/GBA/Golden Sun.gba");
        app.recents.record("gba", "Golden Sun", &gs, 600);
        app.remake();
        let items = app.items(Shelf::System(0));
        assert!(items[0].sealed, "Advance Wars: never played");
        assert!(!items[1].sealed, "Golden Sun is in Recent");
        // Its spine differs from the bare one (the film's glare and seam).
        let k = app.spine_k(pocket_ui::media::Medium::Gba).0;
        let wrapped = app.art.spine(&mut app.text, &items[0], k);
        let bare = app.art.spine(&mut app.text, &Item { sealed: false, ..items[0].clone() }, k);
        assert!(wrapped.px != bare.px);
        // Its front too, on the shelf's header and on the card (the GBA's cardboard box, a cover or none).
        for h in [HEADER_FRONT_H, CARD_FRONT_H] {
            let kf = app.k_front(&items[0], h);
            let wrapped = app.art.front(&mut app.text, &items[0], kf);
            let bare = app.art.front(&mut app.text, &Item { sealed: false, ..items[0].clone() }, kf);
            let solid = bare.px.iter().filter(|p| *p >> 24 >= 128).count();
            let differ = wrapped.px.iter().zip(&bare.px).filter(|(a, b)| a != b).count();
            assert!(differ * 50 > solid, "front {h}: {differ} of {} pixels differ ({solid} solid)", bare.px.len());
        }
        // With box art (Imgs/<game>.png, as Allium keeps it): the cover under the film too.
        let img = d.join("Roms/GBA/Imgs/Advance Wars.png");
        std::fs::create_dir_all(img.parent().unwrap()).unwrap();
        {
            let f = std::io::BufWriter::new(std::fs::File::create(&img).unwrap());
            let mut e = png::Encoder::new(f, 64, 64);
            e.set_color(png::ColorType::Rgb);
            e.set_depth(png::BitDepth::Eight);
            let px: Vec<u8> = (0..64 * 64).flat_map(|i| [(i % 64 * 4) as u8, 40, 90]).collect();
            e.write_header().unwrap().write_image_data(&px).unwrap();
        }
        let mut app = App::new(gba_card(&d, &["Advance Wars", "Golden Sun"]), &d.join("data2"));
        let it = app.items(Shelf::System(0))[0].clone();
        assert!(it.cover.is_some() && it.sealed);
        for h in [HEADER_FRONT_H, CARD_FRONT_H] {
            let kf = app.k_front(&it, h);
            let wrapped = app.art.front(&mut app.text, &it, kf);
            let bare = app.art.front(&mut app.text, &Item { sealed: false, ..it.clone() }, kf);
            let solid = bare.px.iter().filter(|p| *p >> 24 >= 128).count();
            let differ = wrapped.px.iter().zip(&bare.px).filter(|(a, b)| a != b).count();
            assert!(differ * 50 > solid, "front with a cover {h}: {differ} of {} pixels differ ({solid} solid)", bare.px.len());
        }
        // Off in Settings: no film.
        app.settings.sealed = false;
        app.remake();
        assert!(!app.items(Shelf::System(0))[0].sealed);
        app.settings.sealed = true;
        app.remake();
        // The first start: the film tears (the scene waits for it), then it is off for good in this run.
        app.screen = Screen::Card(Shelf::System(0));
        let _ = painted(&mut app);
        app.key(Key::A);
        let _ = painted(&mut app);
        assert!(app.insert.as_ref().is_some_and(|i| i.tearing(std::time::Duration::from_millis(100))));
        let mut t = 0;
        while app.step() {
            t += 100;
            app.clock = Some(std::time::Duration::from_millis(t));
            let _ = painted(&mut app);
        }
        app.remake();
        assert!(!app.items(Shelf::System(0))[0].sealed);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[cfg(feature = "shelf-space")]
    #[test]
    fn shelf_space_puts_the_rest_in_the_crate_and_select_moves_a_game_both_ways() {
        let d = temp("crate");
        let names: Vec<String> = (0..14).map(|i| format!("Game {i:02}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let systems = gba_card(&d, &refs);
        let mut app = App::new(systems, &d.join("data"));
        let played = d.join("Roms/GBA/Game 07.gba");
        app.recents.record("gba", "Game 07", &played, 60);
        // Settings → Games & player → Shelf space → 10.
        app.key(Key::Start);
        assert_eq!(app.screen, Screen::SettingsHub(0));
        app.key(Key::Down); // Games & player
        app.key(Key::A);
        let row = row_of(Row::ShelfSpace);
        for _ in 0..row {
            app.key(Key::Down);
        }
        app.key(Key::Right);
        assert_eq!(app.space.limit, Some(10));
        assert!(app.space.on_shelf(&played), "the game played last goes on the shelf first");
        app.key(Key::B); // back to SettingsHub
        app.key(Key::B); // back to Home
        assert!(app.home_entries().contains(&Shelf::Crate));
        assert_eq!(app.items(Shelf::System(0)).len(), 10);
        assert_eq!(app.items(Shelf::Crate).len(), 4);
        // Crate → SELECT: onto the shelf, in the place of the one played longest ago (the shelf is full).
        app.screen = Screen::Shelf(Shelf::Crate);
        let _ = painted(&mut app);
        let first = app.selected(Shelf::Crate).unwrap().path;
        assert!(app.key(Key::Select));
        assert!(app.space.on_shelf(&first));
        assert!(app.space.on_shelf(&played), "the game played is never the one put away");
        assert_eq!(app.items(Shelf::System(0)).len(), 10);
        // A shelf's game → SELECT: into the crate.
        app.screen = Screen::Shelf(Shelf::System(0));
        let out = app.selected(Shelf::System(0)).unwrap().path;
        assert!(app.key(Key::Select));
        assert!(!app.space.on_shelf(&out));
        assert_eq!(app.space.free(), 1);
        // Back from the device's card, Shelf space is as it was left.
        let back = ShelfSpace::load(&d.join("data"));
        assert_eq!(back, app.space);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[cfg(feature = "shelf-space")]
    #[test]
    fn an_empty_crate_says_so() {
        let d = temp("crate-empty");
        let systems = gba_card(&d, &["A", "B"]);
        let mut app = App::new(systems, &d.join("data"));
        app.space.switch_on(10, vec![d.join("Roms/GBA/A.gba"), d.join("Roms/GBA/B.gba")]);
        app.remake();
        app.screen = Screen::Shelf(Shelf::Crate);
        let buf = painted(&mut app);
        assert!(header_ink(&buf) > 2000, "the empty crate shows its sentence");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The physics rule (nothing floats): the cases stand on the board, the chosen one lifted no higher than the header
    /// leaves room for; in the crate on their box's floor with the box on the floor.
    #[test]
    fn nothing_floats_cases_on_board_or_box_floor() {
        let tallest_top = BOARD_Y - SPINE_MAX as i32 - LIFT;
        assert!(56 + HEADER_FRONT_H as i32 <= tallest_top, "the header's front ends above the tallest lifted case");
        let d = temp("board");
        let mut app = App::new(gba_card(&d, &["A", "B", "C"]), &d.join("data"));
        app.screen = Screen::Shelf(Shelf::System(0));
        let buf = painted(&mut app);
        // Right above the board, under a spine that is not lifted: the spine itself, no gap of the page's colour.
        let y = (BOARD_Y - 1) as u32;
        assert!(buf[(y * W + (LEFT as u32 + 60)) as usize] != pal().void, "a case stands on the board");
        std::fs::remove_dir_all(&d).unwrap();
        #[cfg(feature = "shelf-space")]
        crate_rests();
    }

    /// The crate: each box on the floor, each case's foot on its box's floor.
    #[cfg(feature = "shelf-space")]
    fn crate_rests() {
        let d = temp("physics");
        let names: Vec<String> = (0..30).map(|i| format!("Game {i:02}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut app = App::new(gba_card(&d, &refs), &d.join("data"));
        app.space.switch_on(10, Vec::new());
        app.remake();
        let items = app.items(Shelf::Crate);
        let laid = app.crate_layout(&items);
        assert!(laid.crates.len() >= 2, "more than one box (14 a box)");
        for (i, x) in laid.x.iter().enumerate() {
            let cr = &laid.crates[laid.in_crate[i]];
            assert!(*x >= cr.x && *x < cr.x + cr.w, "case {i} inside its box");
            // The foot as painted: on the box's floor at the box's own (lower) scale.
            let pic = app.crate_pic(cr.w, box_k(cr.k));
            assert!(pocket_ui::crate_scene::inner_floor(box_k(cr.k)) > 0, "case {i} stands on the box's floor, not under it");
            let rim = (pocket_ui::crate_scene::ART_RIM as f32 * box_k(cr.k)).round() as i32;
            assert!(pic.h > rim, "the box has a front over the feet");
            assert!(FLOOR_Y - pic.h >= 240, "the box stands on the floor under the header");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_sticker_goes_on_the_case_and_comes_off_again() {
        let d = temp("stickers");
        let mut app = App::new(gba_card(&d, &["Advance Wars"]), &d.join("data"));
        app.settings.sealed = false;
        app.screen = Screen::Card(Shelf::System(0));
        let before = painted(&mut app);
        assert!(app.key(Key::Start));
        assert_eq!(app.screen, Screen::Stickers(Shelf::System(0), 0));
        let _ = painted(&mut app);
        app.key(Key::A);
        assert!(app.selected(Shelf::System(0)).unwrap().stickers.has(StickerKind::Completed));
        app.key(Key::B);
        let after = painted(&mut app);
        assert!(before != after, "the case's front shows the sticker");
        // It is kept on the card, and comes off with A again.
        let again = App::new(gba_card(&d, &["Advance Wars"]), &d.join("data"));
        assert!(again.stickers.values().any(|c| c.has(StickerKind::Completed)));
        app.key(Key::Start);
        app.key(Key::A);
        assert!(!app.selected(Shelf::System(0)).unwrap().stickers.has(StickerKind::Completed));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn settings_switch_the_language_the_sounds_and_the_film_and_keep_them() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("settings");
        let mut app = App::new(gba_card(&d, &["Advance Wars"]), &d.join("data"));
        app.key(Key::Start);
        assert_eq!(app.screen, Screen::SettingsHub(0));
        let en = painted(&mut app);
        let goto = |app: &mut App, row: Row| {
            let cat = row.category();
            app.screen = Screen::Settings(cat, 0);
            let target = cat_row(app.has(), row);
            while app.screen != target {
                app.key(Key::Down);
            }
        };
        // Language: Automatic → English → Deutsch.
        goto(&mut app, Row::Language);
        app.key(Key::Right);
        app.key(Key::Right);
        assert_eq!(app.settings.lang, Some(pocket_ui::i18n::Lang::De));
        assert_eq!(t("Settings"), "Einstellungen");
        app.screen = Screen::SettingsHub(0);
        let de = painted(&mut app);
        assert!(en != de);
        goto(&mut app, Row::Sounds);
        app.key(Key::A);
        assert!(!app.settings.sounds);
        goto(&mut app, Row::Sealed);
        app.key(Key::A);
        assert!(!app.settings.sealed);
        let kept = Settings::load(&d.join("data"));
        assert_eq!((kept.lang, kept.sounds, kept.sealed), (Some(pocket_ui::i18n::Lang::De), false, false));
        words::set(pocket_ui::i18n::Lang::En);
        std::fs::remove_dir_all(&d).unwrap();
    }

    // MENU on Home was the only way to Allium's list (Wi-Fi, SSH); when it did nothing on a Mini Flip the handheld could
    // not be reached. Settings has the same way now.
    #[test]
    fn settings_open_allium_s_list_without_menu() {
        let d = temp("allium-row");
        let mut app = App::new(gba_card(&d, &["A"]), &d.join("data"));
        app.allium_list = true;
        app.key(Key::Start);
        // On a device without Wi-Fi (Mini v4), System & updates is index 2 on the hub.
        app.key(Key::Down);
        app.key(Key::Down);
        app.key(Key::A);
        let row = crate::settings::category_rows(Row::Allium.category(), app.has()).iter().position(|r| *r == Row::Allium).unwrap();
        for _ in 0..row {
            app.key(Key::Down);
        }
        assert_eq!(app.setting_value(Row::Allium), t("Open"));
        let _ = painted(&mut app);
        assert!(!app.to_allium);
        app.key(Key::A);
        assert!(app.to_allium, "A on Allium menu hands over to Allium's list");
        // Without a host menu on the card, the row is hidden from Settings instead of a dead entry.
        let mut app = App::new(gba_card(&d, &["A"]), &d.join("data"));
        app.allium_list = false;
        assert!(!crate::settings::category_rows(Row::Allium.category(), app.has()).contains(&Row::Allium));
        assert!(!crate::settings::rows(app.has()).contains(&Row::Allium));
        app.key(Key::Menu);
        assert!(!app.to_allium);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Settings → Home screen switches Allium's launcher to the wrapper and back, byte for byte; the row says which
    /// one comes at power on, and is not there without Allium on the card.
    #[test]
    fn settings_switch_the_home_screen_and_back() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("home-row");
        let base = d.join(".allium");
        std::fs::create_dir_all(base.join("bin")).unwrap();
        std::fs::write(base.join("bin/allium-launcher"), b"#!/bin/sh\nexec true\n").unwrap();
        let mut app = App::new(gba_card(&d, &["A"]), &d.join("data"));
        assert!(!crate::settings::rows(app.has()).contains(&Row::Home), "no Allium: no row");
        app.home = Some(base.clone());
        app.sd = Some(d.clone());
        let pak = crate::theme::tests::pak_with_theme(&d);
        std::fs::create_dir_all(base.join("state")).unwrap();
        std::fs::write(crate::theme::state(&base), "Allium Dark").unwrap();
        app.screen = cat_row(app.has(), Row::Home);
        assert_eq!(app.setting_value(Row::Home), "Allium");
        let _ = painted(&mut app);
        assert!(app.key(Key::A));
        assert!(crate::home::is_on(&base));
        assert_eq!(app.setting_value(Row::Home), "pocket-ui mini");
        assert_eq!(app.home_about(), t("At power on and after every game. MENU, then Exit to Allium"));
        // Allium's menus in pocket-ui Cocoa, the theme in Themes/ as the app brings it.
        assert_eq!(std::fs::read_to_string(crate::theme::state(&base)).unwrap(), "pocket-ui Cocoa");
        let sheet = d.join("Themes/pocket-ui Cocoa/stylesheet.json");
        assert_eq!(std::fs::read(&sheet).unwrap(), std::fs::read(crate::theme::source(&pak, "pocket-ui Cocoa").join("stylesheet.json")).unwrap());
        // Settings > Look & sound > Colours: Allium's menus follow.
        app.screen = cat_row(app.has(), Row::Colours);
        assert!(app.key(Key::Right));
        assert_eq!(app.settings.colours, crate::settings::Colours::Olive);
        assert_eq!(std::fs::read_to_string(crate::theme::state(&base)).unwrap(), "pocket-ui Olive");
        app.screen = cat_row(app.has(), Row::Home);
        let _ = painted(&mut app);
        assert!(app.key(Key::A));
        assert!(!crate::home::is_on(&base));
        assert_eq!(std::fs::read(base.join("bin/allium-launcher")).unwrap(), b"#!/bin/sh\nexec true\n");
        assert!(!base.join("bin/allium-launcher.allium").exists());
        assert_eq!(std::fs::read_to_string(crate::theme::state(&base)).unwrap(), "Allium Dark", "Allium's theme back");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The pictures the Miyoo Mini family's framebuffers get: the Flip's and the Mini v4's 750 x 560 (also in a 752-wide
    /// mode), the Mini Plus's 640 x 480.
    #[test]
    fn each_miyoo_screen_gets_its_picture() {
        assert_eq!(picture_for(750, 560), (750, 560));
        assert_eq!(picture_for(752, 560), (750, 560));
        assert_eq!(picture_for(640, 480), (640, 480));
        assert_eq!(picture_for(720, 480), (640, 480));
    }

    fn painted_at(app: &mut App) -> Vec<u32> {
        let mut buf = vec![0u32; (app.w * app.h) as usize];
        app.paint(&mut Canvas::new(&mut buf, app.w as u32, app.h as u32));
        buf
    }

    /// What the picture shows where nothing is drawn: one colour (the page), or a picture of the bare wall
    /// (`wall_of`, Firefly's evening behind Home and the shelves).
    trait Ground {
        fn at(&self, i: usize) -> u32;
    }
    impl Ground for u32 {
        fn at(&self, _: usize) -> u32 {
            *self
        }
    }
    impl Ground for &[u32] {
        fn at(&self, i: usize) -> u32 {
            self[i]
        }
    }

    /// Nothing reaches the picture's edges: 4 pixels round it stay the page's colour (or the bare wall) on every screen.
    fn edges_clear(buf: &[u32], w: i32, h: i32, ground: impl Ground) -> Option<(i32, i32)> {
        let m = 4;
        (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).filter(|(x, y)| *x < m || *x >= w - m || *y >= h - m).find(|(x, y)| buf[(y * w + x) as usize] != ground.at((y * w + x) as usize))
    }

    /// The screen with nothing on the wall: what `App::wall` paints for the screen shown.
    fn wall_of(app: &App) -> Vec<u32> {
        let mut buf = vec![0u32; (app.w * app.h) as usize];
        app.wall(&mut Canvas::new(&mut buf, app.w as u32, app.h as u32), 0, 0, app.w, app.h);
        buf
    }

    /// The colour of the button bar's right edge as the bar itself paints it on this screen, colours and letters: a
    /// letter or key running over the edge changes it.
    fn bar_edge(app: &App) -> u32 {
        let p = app.pal();
        let (w, h) = (app.w, app.h);
        let mut buf = vec![p.void; (w * h) as usize];
        let (l, top, bh) = (app.s(LEFT), app.s(488), app.s(46));
        let mut c = Canvas::new(&mut buf, w as u32, h as u32);
        crate::parity::chrome_panel(&mut c, l - app.s(12), top, w - 2 * l + app.s(24), bh, app.s(6), app.retro_u(), &p, app.is_retro());
        buf[((top + bh / 2) * w + w - l + app.s(12) - 1) as usize]
    }

    /// Every screen at both sizes, in both letters and all colours: nothing runs off the picture, the button bar keeps
    /// its edge, the cases stand on the board. 750 x 560 is the layout itself (scale 1), 640 x 480 scaled.
    #[test]
    fn every_screen_fits_640x480_and_750x560() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::De);
        words::set(pocket_ui::i18n::Lang::De);
        let d = temp("sizes");
        let names = ["Advance Wars", "Castlevania - Aria of Sorrow", "Golden Sun - The Lost Age", "Mario & Luigi - Superstar Saga", "Metroid Fusion", "Pokemon - Emerald Version", "Zelda - The Minish Cap"];
        let mut app = App::new(gba_card(&d, &names), &d.join("data"));
        app.wifi = true;
        let played = d.join("Roms/GBA/Metroid Fusion.gba");
        app.recents.record("gba", "Metroid Fusion", &played, 600);
        app.favourites.set("gba", "Advance Wars", &d.join("Roms/GBA/Advance Wars.gba"), true);
        let all: Vec<PathBuf> = app.systems[0].games.iter().map(|g| g.path.clone()).collect();
        app.space.switch_on(4, all);
        app.remake();
        assert_eq!((app.items(Shelf::System(0)).len(), app.items(Shelf::Crate).len()), (4, 3));
        let n_games = crate::settings::category_rows(crate::settings::Category::Games, crate::settings::Has { wifi: true, ..Default::default() }).len();
        let screens = [
            Screen::Home,
            Screen::Shelf(Shelf::System(0)),
            Screen::Shelf(Shelf::Crate),
            Screen::Shelf(Shelf::Favourites),
            Screen::Card(Shelf::System(0)),
            Screen::Back(Shelf::System(0), 2),
            Screen::Stickers(Shelf::System(0), 3),
            Screen::SettingsHub(0),
            Screen::Settings(crate::settings::Category::Games, 0),
            Screen::Settings(crate::settings::Category::Games, n_games - 1),
            Screen::SystemInfo,
            Screen::Search,
            Screen::Read(Shelf::System(0)),
        ];
        // Something to read for every game, and something found.
        std::fs::create_dir_all(d.join("Roms/Guides/GBA")).unwrap();
        for n in names {
            std::fs::write(d.join(format!("Roms/Guides/GBA/{n}.txt")), "Chapter one: the long road through the forest, then the cave with the key.\n\nTwo\n".repeat(30)).unwrap();
        }
        app.search.query = "o".into();
        for (w, h) in [(750, 560), (640, 480)] {
            app.set_screen(w, h);
            for (style, size) in [crate::settings::Style::Retro, crate::settings::Style::Barlow].into_iter().flat_map(|s| [crate::settings::TextSize::Normal, crate::settings::TextSize::Large].map(|z| (s, z))) {
                app.settings.style = style;
                app.settings.text_size = size;
                app.restyle();
                for colours in crate::settings::Colours::ALL {
                    app.settings.colours = colours;
                    let p = app.pal();
                    for screen in screens {
                        app.sel[slot(Shelf::System(0))] = 2;
                        app.screen = screen;
                        if let Screen::Read(s) = screen {
                            assert!(app.open_reader(s), "the guide opens");
                        }
                        let buf = painted_at(&mut app);
                        let what = format!("{w}x{h} {style:?} {size:?} {colours:?} {screen:?}");
                        assert_eq!(edges_clear(&buf, w as i32, h as i32, &wall_of(&app)[..]), None, "{what}: something at the picture's edge");
                        // The bar's right border: its colour down its whole side.
                        let (l, top, bh) = (app.s(LEFT), app.s(488), app.s(46));
                        let x = app.w - l + app.s(12) - 1;
                        for y in top + bh / 4..top + bh * 3 / 4 {
                            assert_eq!(buf[(y * app.w + x) as usize], bar_edge(&app), "{what}: the bar's edge at y {y}");
                        }
                        if matches!(screen, Screen::Shelf(Shelf::System(_))) {
                            // Under the first spine (not the chosen one, which is lifted).
                            let y = app.board_y() - 1;
                            assert!(buf[(y * app.w + l + app.s(6)) as usize] != p.void, "{what}: a case stands on the board");
                        }
                    }
                }
            }
        }
        words::set(pocket_ui::i18n::Lang::En);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// At 750 x 560 the scaled layout is the layout itself: the picture the Flip showed before, pixel for pixel.
    #[test]
    fn the_flip_s_picture_is_the_layout_itself() {
        let d = temp("flip-same");
        let mut a = App::new(gba_card(&d, &["Advance Wars", "Golden Sun"]), &d.join("data"));
        let mut b = App::new(gba_card(&d, &["Advance Wars", "Golden Sun"]), &d.join("data"));
        b.set_screen(640, 480);
        b.set_screen(750, 560);
        for screen in [Screen::Home, Screen::Shelf(Shelf::System(0)), Screen::Card(Shelf::System(0))] {
            a.screen = screen;
            b.screen = screen;
            assert!(painted_at(&mut a) == painted_at(&mut b), "{screen:?}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The insert scene on the Mini Plus's screen: it runs to its end and starts the game, every frame inside.
    #[test]
    fn the_insert_scene_runs_on_640x480_too() {
        let d = temp("insert-640");
        let mut app = App::new(gba_card(&d, &["Advance Wars"]), &d.join("data"));
        app.set_screen(640, 480);
        app.screen = Screen::Card(Shelf::System(0));
        app.key(Key::A);
        let mut frames = 0;
        for ms in (0..8000u64).step_by(100) {
            app.clock = Some(std::time::Duration::from_millis(ms));
            let buf = painted_at(&mut app);
            assert_eq!(buf.len(), 640 * 480);
            frames += 1;
            if !app.step() {
                break;
            }
        }
        assert!(frames > 5 && app.start.is_some(), "the scene ran {frames} frames and chose the game");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Settings stands in four clear top-level categories (Look & sound, Games & player, Connections, System & updates),
    /// with every row grouped into its category and Connections hidden when there is no Wi-Fi chip.
    #[test]
    fn settings_stand_in_four_sections_under_their_headings() {
        use crate::settings::{Category, Section};
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("sections");
        let mut app = App::new(gba_card(&d, &["A"]), &d.join("data"));
        app.wifi = true;
        let cats = crate::settings::categories(app.has());
        assert_eq!(cats, [Category::Look, Category::Games, Category::Connections, Category::System]);
        let rows = crate::settings::rows(app.has());
        let mut order: Vec<Section> = rows.iter().map(|r| r.section()).collect();
        order.dedup();
        assert_eq!(order, [Section::Look, Section::Games, Section::Connections, Section::System], "each category's rows together");
        assert_eq!(rows.first(), Some(&Row::Colours));
        assert_eq!(rows.last(), Some(&Row::About));
        app.screen = Screen::SettingsHub(0);
        let buf = painted(&mut app);
        let p = app.pal();
        // Selected first category card is highlighted with the selection chip and ink.
        let chip_px = buf.iter().filter(|&&px| px == p.chip).count();
        assert!(chip_px > 5000, "hub paints selected category bar ({chip_px} px)");
        // Mini v4 (no Wi-Fi): 3 categories only, Connections hidden.
        app.wifi = false;
        assert_eq!(crate::settings::categories(app.has()), [Category::Look, Category::Games, Category::System]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Settings › Text size › Large: in Retro one pixel of Departure Mono more (28 to 42, 42 to 56: multiples of 14,
    /// sharp), in Barlow a third more; the header's title painted taller; Normal exactly as designed.
    #[test]
    fn large_text_is_a_whole_pixel_of_departure_mono_larger() {
        let d = temp("large");
        let mut app = App::new(gba_card(&d, &["Golden Sun"]), &d.join("data"));
        assert_eq!((app.tpx(Face::Body, 21), app.tpx(Face::Title, 37)), (21, 37), "Normal: the design's own sizes");
        app.screen = Screen::Shelf(Shelf::System(0));
        let ink_rows = |app: &mut App| {
            let p = app.pal();
            let buf = painted(app);
            (0..app.board_y()).filter(|y| (app.header_x..W as i32).any(|x| buf[(y * W as i32 + x) as usize] == p.text)).count()
        };
        let normal = ink_rows(&mut app);
        app.settings.text_size = crate::settings::TextSize::Large;
        assert_eq!((app.tpx(Face::Body, 21), app.tpx(Face::Title, 37)), (42, 56));
        let large = ink_rows(&mut app);
        assert!(large * 5 >= normal * 6, "the title stands taller: {normal} rows of ink, now {large}");
        // Every Large Retro size is on Departure Mono's grid: its M is whole font pixels wide.
        for v in [19, 21, 23, 25, 28, 37] {
            let px = app.tpx(Face::Body, v);
            assert_eq!(px % 14, 0, "{v} → {px}");
            assert_eq!(app.text.width(Face::Body, px, "M") % 6, 0);
        }
        app.settings.style = crate::settings::Style::Barlow;
        app.restyle();
        assert_eq!((app.tpx(Face::Body, 21), app.tpx(Face::Title, 37)), (28, 49));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Presses the picker's arrows until `ch` is chosen, then A.
    fn type_in(app: &mut App, text: &str) {
        for ch in text.chars() {
            let want = PICKER.iter().position(|k| k.eq_ignore_ascii_case(&ch.to_string()) || (ch == ' ' && *k == "SPACE")).unwrap();
            while app.search.key / PICKER_COLS != want / PICKER_COLS {
                app.key(Key::Down);
            }
            while app.search.key != want {
                app.key(Key::Right);
            }
            app.key(Key::A);
        }
    }

    /// Search (Y on Home): letters from the picker find games on every shelf, names starting with them first, then
    /// names with a word starting with them; L and R keep to one system; A on a game found plays it, X opens its card
    /// and B there comes back to Search. Nothing typed or nothing found: the page says so.
    #[test]
    fn search_finds_games_by_their_letters_and_plays_one() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("search");
        let mut systems = gba_card(&d, &["Golden Sun", "The Minish Cap", "Zelda - The Minish Cap"]);
        systems.extend(card_of(&d, "snes", "SFC", "sfc", &["The Legend of Zelda - A Link to the Past", "Super Metroid", "Ozelot Racing"]));
        let mut app = App::new(systems, &d.join("data"));
        // Search's book on Home (A), and Y from anywhere on Home.
        let at = app.home_entries().iter().position(|e| *e == Shelf::Found).unwrap();
        for _ in 0..at {
            app.key(Key::Right);
        }
        let _ = painted(&mut app);
        assert!(app.key(Key::A));
        assert_eq!(app.screen, Screen::Search);
        app.key(Key::B);
        app.home_sel = 0;
        app.key(Key::Y);
        assert_eq!(app.screen, Screen::Search);
        let p = app.pal();
        let empty = painted(&mut app);
        assert!(empty.iter().filter(|c| **c == p.dust).count() > 50, "nothing typed: the page says what to do");
        type_in(&mut app, "zel");
        assert_eq!(app.search.query, "zel");
        let found: Vec<String> = app.items(Shelf::Found).iter().map(|i| i.title.clone()).collect();
        assert_eq!(found, ["Zelda - The Minish Cap", "The Legend of Zelda - A Link to the Past", "Ozelot Racing"]);
        // L and R: one system, then all again.
        app.key(Key::R);
        assert_eq!(app.items(Shelf::Found).len(), 1, "GBA only");
        app.key(Key::R);
        assert_eq!(app.items(Shelf::Found).len(), 2, "SNES only");
        app.key(Key::R);
        assert_eq!(app.items(Shelf::Found).len(), 3, "all again");
        // To the list, the second game: its card, back to Search; then A plays it.
        app.key(Key::X);
        app.key(Key::Down);
        app.key(Key::X);
        assert_eq!(app.screen, Screen::Card(Shelf::Found));
        let _ = painted(&mut app);
        app.key(Key::B);
        assert_eq!(app.screen, Screen::Search);
        app.key(Key::A);
        assert_eq!(app.screen, Screen::Insert(Shelf::Found));
        let mut t = 0;
        while app.step() {
            t += 100;
            app.clock = Some(std::time::Duration::from_millis(t));
            let _ = painted(&mut app);
            assert!(t < 6000);
        }
        assert_eq!(app.start.as_ref().map(|i| i.title.as_str()), Some("The Legend of Zelda - A Link to the Past"));
        // Nothing found: said so, X stays on the letters; B takes letters back, then goes Home.
        app.screen = Screen::Search;
        app.search.in_list = false;
        type_in(&mut app, "q");
        assert!(app.items(Shelf::Found).is_empty());
        let none = painted(&mut app);
        assert!(none.iter().filter(|c| **c == p.dust).count() > 50, "nothing found: the page says so");
        app.key(Key::X);
        assert!(!app.search.in_list);
        assert_eq!(app.search.query, "zelq");
        for _ in 0..5 {
            app.key(Key::B);
        }
        assert_eq!(app.screen, Screen::Home);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// L and R on a system's shelf go by first letters: to the next letter's first game, back to this letter's first,
    /// then the letter before.
    #[test]
    fn l_and_r_jump_by_first_letters_on_a_system_shelf() {
        let d = temp("letters");
        let mut app = App::new(gba_card(&d, &["Advance Wars", "Astro Boy", "Boktai", "Castlevania", "Contra", "Crash"]), &d.join("data"));
        app.screen = Screen::Shelf(Shelf::System(0));
        let at = |app: &App| app.sel[slot(Shelf::System(0))];
        app.key(Key::R);
        assert_eq!(at(&app), 2, "B");
        app.key(Key::R);
        assert_eq!(at(&app), 3, "C");
        app.key(Key::Right);
        app.key(Key::Right);
        app.key(Key::L);
        assert_eq!(at(&app), 3, "back to C's first");
        app.key(Key::L);
        assert_eq!(at(&app), 2, "then B");
        app.key(Key::L);
        assert_eq!(at(&app), 0, "then A");
        assert!(!app.key(Key::L), "nothing before A");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// R on a card puts the Completed stamp on (and off): kept, painted on the card's case and as a seal on the
    /// shelf's spine, said in the shelf's line.
    #[test]
    fn the_completed_stamp_goes_on_from_the_card_and_shows_on_the_shelf() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("completed");
        let mut app = App::new(gba_card(&d, &["Advance Wars", "Golden Sun"]), &d.join("data"));
        app.screen = Screen::Card(Shelf::System(0));
        let stamp_px = |b: &[u32]| b.iter().filter(|c| **c == STAMP).count();
        let before = painted(&mut app);
        assert_eq!(stamp_px(&before), 0);
        assert!(app.key(Key::R));
        let rom = d.join("Roms/GBA/Advance Wars.gba");
        assert!(crate::marks::Completed::load(&d.join("data")).has(&rom), "kept");
        let card = painted(&mut app);
        assert!(stamp_px(&card) > 200, "the stamp on the card ({})", stamp_px(&card));
        app.key(Key::B);
        let shelf = painted(&mut app);
        assert!(stamp_px(&shelf) > 30, "the seal on the spine");
        assert!(app.played(&rom).len() > 3);
        // Off again.
        app.key(Key::X);
        app.key(Key::R);
        assert_eq!(stamp_px(&painted(&mut app)), 0);
        assert!(!crate::marks::Completed::load(&d.join("data")).has(&rom));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// L on a card reads the player's notes and the game's guides (Allium's Guides folder); X goes to the next file,
    /// the arrows scroll; a game without any has no L.
    #[test]
    fn the_card_reads_notes_and_guides() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("read");
        let mut app = App::new(gba_card(&d, &["Advance Wars", "Golden Sun"]), &d.join("data"));
        app.screen = Screen::Card(Shelf::System(0));
        assert!(!app.key(Key::L), "nothing to read");
        assert_eq!(app.screen, Screen::Card(Shelf::System(0)));
        std::fs::create_dir_all(d.join("Roms/Guides/GBA")).unwrap();
        std::fs::write(d.join("Roms/Guides/GBA/Advance Wars.md"), (1..=80).map(|i| format!("## Mission {i}\nBuild **tanks** first.\n")).collect::<String>()).unwrap();
        std::fs::create_dir_all(d.join("data/notes/GBA")).unwrap();
        std::fs::write(d.join("data/notes/GBA/Advance Wars.txt"), "Sami: the infantry hero").unwrap();
        assert!(app.key(Key::L));
        assert_eq!(app.screen, Screen::Read(Shelf::System(0)));
        let notes = painted(&mut app);
        assert_eq!(app.reader.as_ref().unwrap().lines, vec!["Sami: the infantry hero".to_string()], "the notes first");
        app.key(Key::X);
        let guide = painted(&mut app);
        assert!(notes != guide);
        assert_eq!(app.reader.as_ref().unwrap().lines[0], "Mission 1", "Markdown's marks off");
        assert!(app.key(Key::Down));
        assert!(app.key(Key::Right));
        assert!(app.reader.as_ref().unwrap().top > 2);
        let reader = app.reader.as_ref().unwrap();
        let top = reader.lines[reader.top].clone();
        let pos = reader.positions[reader.top];
        let rom = reader.rom.clone();
        assert!(app.key(Key::Y));
        let text = crate::guides::pinned(&app.data_dir, &rom).unwrap();
        assert!(text.starts_with(&top) && text.len() <= 512);
        let pin = std::fs::read(crate::guides::pin_path(&app.data_dir, &rom)).unwrap();
        assert_eq!(&pin[36..40], &pos.0.to_le_bytes());
        assert!(!crate::guides::pin_path(&app.data_dir, &d.join("Roms/GBA/Golden Sun.gba")).exists());
        app.key(Key::B);
        assert_eq!(app.screen, Screen::Card(Shelf::System(0)));
        assert!(app.reader.is_none(), "the text goes with the page");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The time in all is Allium's own count when it has the game (it counts the games its list started too).
    #[test]
    fn play_time_comes_from_allium_s_index() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("play-time");
        let mut app = App::new(gba_card(&d, &["Advance Wars", "Golden Sun"]), &d.join("data"));
        let (aw, gs) = (d.join("Roms/GBA/Advance Wars.gba"), d.join("Roms/GBA/Golden Sun.gba"));
        assert_eq!(app.played(&aw), "Not played yet");
        let rows: HashMap<Vec<u8>, crate::alliumdb::Row> = [
            (aw.as_os_str().as_encoded_bytes().to_vec(), crate::alliumdb::Row { play_count: 3, play_time: 7200, last_played: 3, favorite: false, screenshot: None }),
            (gs.as_os_str().as_encoded_bytes().to_vec(), crate::alliumdb::Row { play_count: 1, play_time: 5400, last_played: 4, favorite: false, screenshot: None }),
        ]
        .into_iter()
        .collect();
        app.index_read(Rc::new(std::cell::RefCell::new(Some(Ok(rows)))), &HashMap::new());
        assert_eq!(app.played(&aw), format!("Played {} in all", pocket_ui::recents::duration(7200)));
        // A session of ours too: the larger time in all.
        app.recents.record("gba", "Golden Sun", &gs, 600);
        assert!(app.played(&gs).contains(&pocket_ui::recents::duration(5400)), "{}", app.played(&gs));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Settings' own rows for Allium's switches: brightness at once on the backlight, the clock as Allium's NTP switch,
    /// sleep in Allium's power.json; About with the version. Without a backlight the row says so and changes nothing.
    #[test]
    fn settings_set_brightness_the_clock_and_sleep_as_allium_does() {
        let _env = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("allium-switches");
        std::fs::create_dir_all(d.join(".allium/state")).unwrap();
        let mut app = App::on_card(gba_card(&d, &["A"]), &d.join("data"), Some(&d));
        app.wifi = true;
        let ran = Ran(Default::default());
        app.wifi_runner = Box::new(Ran(ran.0.clone()));
        // Brightness: no backlight here.
        app.screen = cat_row(app.has(), Row::Brightness);
        assert!(!app.key(Key::Right));
        assert_eq!(app.setting_value(Row::Brightness), "Not here");
        let pwm = d.join("duty_cycle");
        std::fs::write(&pwm, "50").unwrap();
        app.pwm = Some(pwm.clone());
        assert!(app.key(Key::Right));
        assert_eq!(std::fs::read_to_string(&pwm).unwrap(), "60");
        assert_eq!(app.settings.light, Some((6, None)));
        assert_eq!(app.setting_value(Row::Brightness), "6 / 10");
        // Clock: Allium's Wi-Fi never set up: says so; then its NTP field and script.
        app.screen = cat_row(app.has(), Row::Clock);
        app.key(Key::A);
        assert!(app.system_about(Row::Clock).to_lowercase().contains("set up wi-fi in allium first"));
        std::fs::write(d.join(".allium/state/wifi.json"), r#"{"wifi":true,"ntp":false}"#).unwrap();
        app.screen = cat_row(app.has(), Row::Clock);
        app.key(Key::A);
        assert_eq!(crate::system::ntp(&d.join(".allium")), Some(true));
        assert_eq!(ran.0.borrow().last().unwrap(), &vec!["ntp-sync.sh".to_string()]);
        assert_eq!(app.setting_value(Row::Clock), "On");
        // Sleep: Allium's default 5, Right to 10.
        app.screen = cat_row(app.has(), Row::Sleep);
        assert_eq!(app.setting_value(Row::Sleep), "5 min");
        app.key(Key::Right);
        assert_eq!(crate::system::sleep_minutes(&d.join(".allium")), 10);
        assert_eq!(app.setting_value(Row::Sleep), "10 min");
        assert_eq!(app.setting_value(Row::About), format!("Version {}", env!("CARGO_PKG_VERSION")));
        assert!(app.system_about(Row::About).contains("Free on the card"));
        // OnionOS: Allium's own switches (Clock, Sleep) are hidden, while Wi-Fi works on both Allium and OnionOS.
        app.onion = true;
        let rows = crate::settings::rows(app.has());
        assert!(!rows.contains(&Row::Clock) && !rows.contains(&Row::Sleep));
        assert!(rows.contains(&Row::Wifi), "Wi-Fi page works on OnionOS too when the handheld has a chip");
        assert!(rows.contains(&Row::Brightness) && rows.contains(&Row::About));
        // Mini v4 (no Wi-Fi chip): Wi-Fi row stays completely hidden on both Allium and OnionOS.
        app.wifi = false;
        assert!(!crate::settings::rows(app.has()).contains(&Row::Wifi));
        app.onion = false;
        assert!(!crate::settings::rows(app.has()).contains(&Row::Wifi));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The arrows of the button bar ("←/→ Change", "↑/↓ Scroll", "→ Another") show in every letter style and size: in
    /// Barlow, which has no arrows, they are drawn as triangles, so a key never reads as a bare "/". Measured as ink in
    /// the key's chip: the arrow key's chip has ink on both sides of its slash, as much as the arrow itself takes.
    #[test]
    fn the_bar_s_arrow_keys_show_in_every_style() {
        let d = temp("arrows");
        let mut app = App::new(gba_card(&d, &["Advance Wars"]), &d.join("data"));
        for (w, h) in [(750, 560), (640, 480)] {
            app.set_screen(w, h);
            for (style, size) in [crate::settings::Style::Retro, crate::settings::Style::Barlow].into_iter().flat_map(|s| [crate::settings::TextSize::Normal, crate::settings::TextSize::Large].map(|z| (s, z))) {
                app.settings.style = style;
                app.settings.text_size = size;
                app.restyle();
                let p = app.pal();
                let what = format!("{w}x{h} {style:?} {size:?}");
                for k in ["←/→", "↑/↓", "→"] {
                    let px = app.px(21);
                    let kw = app.key_width(px, k);
                    let slash = if k.contains('/') { app.text.width(Face::Body, px, "/") } else { 0 };
                    assert!(kw > slash + app.s(8), "{what} {k:?}: {kw} px wide, the slash alone {slash}");
                    let (bw, bh) = (kw + 8, app.s(40));
                    let mut buf = vec![p.chip; (bw * bh) as usize];
                    let base = app.s(30);
                    let drawn = app.draw_key(&mut Canvas::new(&mut buf, bw as u32, bh as u32), px, 4, base, p.ink, k);
                    assert_eq!(drawn, kw, "{what} {k:?}: drawn as wide as measured");
                    let ink_cols: Vec<i32> = (0..bw).filter(|x| (0..bh).any(|y| buf[(y * bw + x) as usize] != p.chip)).collect();
                    let (first, last) = (ink_cols.first().copied().unwrap_or(0), ink_cols.last().copied().unwrap_or(0));
                    assert!(last - first >= kw * 3 / 4, "{what} {k:?}: ink from x {first} to {last} of {kw}: an arrow is missing");
                    if k == "→" {
                        assert!(ink_cols.len() as i32 >= app.s(6), "{what} {k:?}: the lone arrow has ink");
                    }
                }
            }
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Every Settings row's line under its name is shown whole, never cut with "…": on both screens, in Retro and
    /// Barlow, Normal and Large, in English and German, on Allium and on OnionOS. Lines that carry live numbers (About's
    /// free space and memory, the clock's time, the version) are left out: those are measured on the sheets.
    #[test]
    fn every_settings_line_under_a_row_is_shown_whole() {
        use crate::settings::{Style, TextSize};
        let _env = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = temp("settings-lines");
        let mut app = App::on_card(gba_card(&d, &["Advance Wars"]), &d.join("data"), Some(&d));
        app.wifi = true;
        let mut cut = Vec::new();
        for lang in [pocket_ui::i18n::Lang::En, pocket_ui::i18n::Lang::De] {
            let _lang = pocket_ui::i18n::for_this_thread(lang);
            words::set(lang);
            for (w, h) in [(W, H), (640, 480)] {
                app.set_screen(w, h);
                for style in [Style::Retro, Style::Barlow] {
                    for size in [TextSize::Normal, TextSize::Large] {
                        app.settings.style = style;
                        app.settings.text_size = size;
                        app.restyle();
                        for onion in [false, true] {
                            app.onion = onion;
                            app.settings_snap = None;
                            let small = app.tpx(Face::Body, 19);
                            let room = app.w - 2 * app.s(LEFT) - app.s(12);
                            for row in crate::settings::rows(app.has()) {
                                if matches!(row, Row::About | Row::Clock | Row::Updates | Row::SystemInfo | Row::Romm | Row::BoxArt | Row::ScreenScraper | Row::Wifi) {
                                    continue;
                                }
                                let about = app.setting_about_cached(row);
                                let px = app.about_px(&about, small, room);
                                if app.text.width(Face::Body, px, &about) > room {
                                    cut.push(format!("{lang:?} {w}x{h} {style:?} {size:?} onion {onion} {row:?}: {about:?}"));
                                }
                            }
                        }
                    }
                }
            }
        }
        words::set(pocket_ui::i18n::Lang::En);
        cut.dedup();
        assert!(cut.is_empty(), "{} lines cut:\n{}", cut.len(), cut.join("\n"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// "pocket-ui covers only" speaks every language of the mini, and its name, its value and its line are whole beside
    /// each other, On and Off, on both screens, in both letter styles and text sizes; so is Box art's line that names the
    /// covers' folder.
    #[test]
    fn the_covers_only_row_is_translated_and_whole_in_every_language() {
        use crate::settings::{Style, TextSize};
        let d = temp("covers-only-words");
        let mut app = App::new(gba_card(&d, &["Advance Wars"]), &d.join("data"));
        app.settings.box_art = false;
        let mut cut = Vec::new();
        for lang in words::CHOICES.into_iter().flatten() {
            let _lang = pocket_ui::i18n::for_this_thread(lang);
            words::set(lang);
            for s in [Row::OwnBoxArt.name(true), Row::OwnBoxArt.about(true), "Only covers in .pocket-mini/covers/ show"] {
                assert_eq!(t(s) == s, lang == pocket_ui::i18n::Lang::En, "{lang:?}: {s}");
            }
            for (w, h) in [(W, H), (640, 480)] {
                app.set_screen(w, h);
                for (style, size) in [Style::Retro, Style::Barlow].into_iter().flat_map(|s| [TextSize::Normal, TextSize::Large].map(|z| (s, z))) {
                    (app.settings.style, app.settings.text_size) = (style, size);
                    app.restyle();
                    let page = app.w - 2 * app.s(LEFT);
                    for on in [false, true] {
                        app.settings.ignore_imgs = on;
                        let what = format!("{lang:?} {w}x{h} {style:?} {size:?} on {on}");
                        let value = app.settings_row_display_value(Row::OwnBoxArt);
                        let want = app.tpx(Face::Body, 23);
                        let px = app.value_px(&value, want, page * 52 / 100);
                        let vw = app.text.width(Face::Body, px, &value);
                        if vw > page * 52 / 100 {
                            cut.push(format!("{what}: {value:?}"));
                        }
                        let want = app.tpx(Face::Title, 28);
                        let (name, _) = app.row_name(Row::OwnBoxArt, want, page - vw - app.s(26));
                        if name != app.row_label(Row::OwnBoxArt) {
                            cut.push(format!("{what}: {name:?}"));
                        }
                        for row in [Row::OwnBoxArt, Row::BoxArt] {
                            let about = app.setting_about_cached(row);
                            let small = app.tpx(Face::Body, 19);
                            let room = page - app.s(12);
                            let px = app.about_px(&about, small, room);
                            if app.text.width(Face::Body, px, &about) > room && !(row == Row::BoxArt && !on) {
                                cut.push(format!("{what}: {about:?}"));
                            }
                        }
                    }
                }
            }
        }
        words::set(pocket_ui::i18n::Lang::En);
        assert!(cut.is_empty(), "{} cut:\n{}", cut.len(), cut.join("\n"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Retro's pixel cursor stands beside the chosen row on the Settings pages and on the Pocket Sync page alike (the
    /// page had a bar without it); Barlow has none anywhere.
    #[test]
    fn retros_cursor_marks_the_chosen_row_on_settings_and_on_pocket_sync() {
        use crate::settings::{Category, Style};
        let _env = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        std::env::set_var("POCKET_MINI_CLOCK", "14:30");
        let d = temp("retro-cursor");
        let mut app = App::on_card(gba_card(&d, &["Golden Sun"]), &d.join("data"), Some(&d));
        app.wifi = true;
        for (w, h) in [(W, H), (640, 480)] {
            app.set_screen(w, h);
            for style in [Style::Retro, Style::Barlow] {
                app.settings.style = style;
                app.restyle();
                for page in ["settings", "pocket sync"] {
                    if page == "settings" {
                        app.pocket_sync_page = None;
                        app.screen = Screen::Settings(Category::Look, 0);
                    } else {
                        app.open_pocket_sync();
                    }
                    let buf = painted_at(&mut app);
                    let u = app.retro_u();
                    let x0 = app.s(LEFT) - app.s(8) + 2 * u;
                    let ink = app.pal().ink;
                    let marks = (app.s(100)..app.s(470)).flat_map(|y| (x0..x0 + 3 * u).map(move |x| (x, y))).filter(|&(x, y)| buf[(y * app.w + x) as usize] == ink).count();
                    if style == Style::Retro {
                        assert!(marks as i32 >= 5 * u * u, "{w}x{h} {page}: Retro's cursor beside the chosen row ({marks} pixels)");
                    } else {
                        assert_eq!(marks, 0, "{w}x{h} {page}: Barlow has no cursor");
                    }
                }
            }
        }
        std::env::remove_var("POCKET_MINI_CLOCK");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// OnionOS: no line of Settings speaks of Allium. Its own switches are hidden; the row back to the system's list
    /// and the updates' hint without Wi-Fi name OnionOS's menu. With and without Wi-Fi, before and after the page's
    /// snapshot of the system is read, in English and German.
    #[test]
    fn on_onion_no_settings_line_names_allium() {
        let d = temp("onion-words");
        let mut app = App::new(gba_card(&d, &["Advance Wars"]), &d.join("data"));
        app.onion = true;
        app.allium_list = true;
        let updates = crate::updui::Updates::new(&d, &d.join("data"));
        *updates.state.lock().unwrap() = crate::updui::State::NoWifi;
        app.updates = Some(updates);
        for lang in [pocket_ui::i18n::Lang::En, pocket_ui::i18n::Lang::De] {
            let _lang = pocket_ui::i18n::for_this_thread(lang);
            words::set(lang);
            for wifi in [true, false] {
                app.wifi = wifi;
                for snap in [false, true] {
                    app.settings_snap = None;
                    if snap {
                        app.ensure_settings_snap();
                    }
                    for row in crate::settings::rows(app.has()) {
                        let (label, about) = (app.row_label(row), app.setting_about_cached(row));
                        assert!(!label.contains("Allium") && !about.contains("Allium"), "{lang:?} wifi {wifi} snap {snap} {row:?}: {label:?} / {about:?}");
                    }
                }
            }
        }
        // The same rows on Allium do name it (the guard sees what it is meant to see).
        app.onion = false;
        app.settings_snap = None;
        words::set(pocket_ui::i18n::Lang::En);
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        assert!(app.row_label(Row::Allium).contains("Allium"));
        assert!(app.setting_about_cached(Row::Allium).contains("Allium"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    fn card_of(d: &Path, system: &str, folder: &str, ext: &str, names: &[&str]) -> Vec<System> {
        let dir = d.join("Roms").join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        let games = names
            .iter()
            .map(|n| {
                let p = dir.join(format!("{n}.{ext}"));
                std::fs::write(&p, b"x").unwrap();
                Game { name: n.to_string(), path: p }
            })
            .collect();
        vec![System { name: system.into(), fullname: crate::library::full_name(system), emulator: None, core: None, emulators: Vec::new(), parts: Vec::new(), games }]
    }

    /// The header painted alone and with the cases under it: nothing of the header is painted over (every pixel of its
    /// text is the same in both), each case has `CLEAR` rows of bare page over it under the header's text, the line
    /// about the game is there. `what`: for the message.
    fn header_stays_clear(app: &mut App, what: &str) -> (usize, i32) {
        let p = app.pal();
        app.hide_spines = true;
        let bare = painted_at(app);
        app.hide_spines = false;
        let full = painted_at(app);
        let (w, x_text, bottom) = (app.w, app.header_x, app.header_bottom);
        let band = app.s(CLEAR);
        // Header text only: right of the front, above the board.
        let text_px = |b: &[u32]| (0..app.board_y()).flat_map(|y| (x_text..w).map(move |x| (x, y))).filter(|(x, y)| b[(y * w + x) as usize] != p.void).collect::<Vec<_>>();
        for (x, y) in text_px(&bare) {
            assert_eq!(full[(y * w + x) as usize], bare[(y * w + x) as usize], "{what}: a case paints over the header at {x},{y}");
        }
        for &(sx, top, sw, _) in &app.laid_spines {
            for x in sx.max(x_text)..(sx + sw).min(w) {
                for y in (top - band).max(0)..top {
                    assert_eq!(bare[(y * w + x) as usize], p.void, "{what}: header ink at {x},{y}, within {band} rows over the case at {sx} (top {top})");
                }
            }
            if sx + sw > x_text {
                assert!(bottom + band <= top, "{what}: header bottom {bottom} + {band} over the case top {top}");
            }
        }
        let dust = bare.iter().filter(|c| **c == p.dust).count();
        assert!(dust > 20, "{what}: the line about the game is painted ({dust} pixels)");
        (app.header_title_lines, bottom)
    }

    /// Compare the whole subtitle band to independently drawn, complete phrases.
    /// A visible prefix, an ellipsis or ink outside the column must all fail.
    #[test]
    fn play_time_pixels_are_complete_on_home_and_shelf() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("played-fit");
        for (system, folder, ext, name) in [
            ("snes", "SFC", "sfc", "Chrono Trigger"),
            ("gbc", "GBC", "gbc", "The Legend of Zelda - Link's Awakening DX"),
        ] {
            let systems = card_of(&d, system, folder, ext, &[name]);
            let path = systems[0].games[0].path.clone();
            let mut app = App::new(systems, &d.join(system));
            app.recents.record(system, name, &path, 120);
            app.recents.list[0].last_played = pocket_ui::play_time::now_secs() - 15 * 3600;
            app.remake();
            for (w, h) in [(750, 560), (752, 560), (640, 480)] {
                for style in [crate::settings::Style::Retro, crate::settings::Style::Barlow] {
                    for size in [crate::settings::TextSize::Normal, crate::settings::TextSize::Large] {
                        app.settings.style = style;
                        app.settings.text_size = size;
                        app.restyle();
                        app.set_screen(w, h);
                        for screen in [Screen::Home, Screen::Shelf(Shelf::Recent)] {
                            app.screen = screen;
                            let actual = painted_at(&mut app);
                            let px = app.tpx(Face::Body, 21);
                            let x = app.header_x;
                            let end = app.w - app.s(28);
                            let (up, down) = app.ink_extent(Face::Body, px);
                            let y = app.header_bottom - down;
                            let p = app.pal();
                            let suffix = if screen == Screen::Home { "" } else { " 1/1" };
                            let mut reference = vec![p.void; actual.len()];
                            let whole = ["Last played 15 h ago, 2 min in total", "15 h ago · 2 min"].iter().any(|phrase| {
                                [suffix, ""].iter().any(|tail| {
                                    let line = format!("{phrase}{tail}");
                                    if app.text.width(Face::Body, px, &line) > end - x { return false; }
                                    reference.fill(p.void);
                                    app.text.draw(&mut Canvas::new(&mut reference, w, h), Face::Body, px, x, y, p.dust, &line);
                                    (y - up..y + down).all(|row| {
                                        let at = (row * app.w) as usize;
                                        actual[at + x as usize..at + w as usize] == reference[at + x as usize..at + w as usize]
                                            && reference[at + end as usize..at + w as usize].iter().all(|&v| v == p.void)
                                    })
                                })
                            });
                            assert!(whole, "{system} {screen:?} {w}x{h} {style:?} {size:?}");
                        }
                    }
                }
            }
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A 1080-line screen on another thread (a test beside this one) leaves the cases here at the size the header was
    /// laid out for: none of them reaches into the line about the game.
    #[test]
    fn a_large_screen_on_another_thread_leaves_the_cases_under_the_header() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("other-screen");
        // Six cases: the row has to reach under the header's text.
        let names = ["Kirby's Dream Land 2", "Metroid II", "Tetris DX", "The Legend of Zelda - Link's Awakening DX", "Wario Land 3", "Zelda Oracle of Ages"];
        let mut app = App::new(card_of(&d, "gba", "GBA", "gba", &names), &d.join("data"));
        app.settings.style = crate::settings::Style::Barlow;
        app.restyle();
        app.set_screen(750, 560);
        app.screen = Screen::Shelf(Shelf::System(0));
        // The header is laid out with the cases' height, then the other screen appears before the cases are made.
        let _ = app.spine_h(pocket_ui::media::Medium::of("gba"));
        std::thread::spawn(|| pocket_ui::media::set_shelf_scale(1080)).join().unwrap();
        let _ = header_stays_clear(&mut app, "GBA shelf beside a large screen");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// On the Mini Flip a two-line title ("The Legend of Zelda - Link's Awakening DX") pushed the line about the game
    /// ("Not played yet 4/6") down into the top of the chosen case, which cut off its N. On the Flip's and the Mini Plus's
    /// screens, at Normal and Large, in Retro and Barlow, for the tallest cases (Game Boy, GBA, SNES, PlayStation) and
    /// every game chosen: the header stays clear of every case, the line about the game always there.
    #[test]
    fn a_two_line_title_leaves_the_line_about_the_game_clear_of_every_case() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("two-lines");
        let names = ["Kirby's Dream Land 2", "Metroid II", "Tetris DX", "The Legend of Zelda - Link's Awakening DX", "Wario Land 3", "Zelda Oracle of Ages"];
        let mut two_lines_at_normal = 0;
        for (system, folder, ext) in [("gbc", "GBC", "gbc"), ("gba", "GBA", "gba"), ("snes", "SFC", "sfc"), ("psx", "PS", "cue")] {
            let systems = card_of(&d, system, folder, ext, &names);
            let zelda = systems[0].games.iter().position(|g| g.name.contains("Link's")).unwrap();
            for (w, h) in [(750, 560), (640, 480)] {
                for style in [crate::settings::Style::Retro, crate::settings::Style::Barlow] {
                    for size in [crate::settings::TextSize::Normal, crate::settings::TextSize::Large] {
                        let mut app = App::new(systems.clone(), &d.join(format!("data-{system}")));
                        app.settings.style = style;
                        app.settings.text_size = size;
                        app.restyle();
                        app.set_screen(w, h);
                        app.screen = Screen::Shelf(Shelf::System(0));
                        for sel in 0..names.len() {
                            app.sel[slot(Shelf::System(0))] = sel;
                            let what = format!("{system} {w}x{h} {style:?} {size:?} game {}", sel + 1);
                            let (lines, _) = header_stays_clear(&mut app, &what);
                            if sel == zelda && size == crate::settings::TextSize::Normal && w == 750 && lines == 2 {
                                two_lines_at_normal += 1;
                            }
                        }
                        // Home with that game to Continue: its case beside the books, the same rule.
                        app.recents.record(system, names[zelda], &systems[0].games[zelda].path, 600);
                        app.remake();
                        app.screen = Screen::Home;
                        app.home_sel = 0;
                        let _ = header_stays_clear(&mut app, &format!("Home, {system} {w}x{h} {style:?} {size:?}"));
                    }
                }
            }
        }
        // The title keeps both its lines at Normal on the Flip (the line about the game moved up, nothing cut).
        assert_eq!(two_lines_at_normal, 8, "two-line title at Normal 750x560 for every system and both letters");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The rows and their headings do not fit at once: the list scrolls with the chosen row, every row in turn whole
    /// in view (Normal and Large), and the first row comes back at the top with its heading.
    #[test]
    fn settings_scroll_to_the_last_row_and_back() {
        let d = temp("settings-scroll");
        for size in [crate::settings::TextSize::Normal, crate::settings::TextSize::Large] {
            for (w, h) in [(750, 560), (640, 480)] {
                let mut app = App::new(gba_card(&d, &["A"]), &d.join("data"));
                app.wifi = true;
                app.settings.text_size = size;
                app.set_screen(w, h);
                app.key(Key::Start);
                app.key(Key::Down); // Games & player (the tallest category, scrolls in both Normal and Large)
                app.key(Key::A);
                let cat = crate::settings::Category::Games;
                let rows = crate::settings::category_rows(cat, app.has());
                let n = rows.len();
                let (list, total) = app.settings_list(&rows);
                let (top, bottom) = app.settings_view();
                assert!(total > bottom - top, "{w}x{h}: more rows than room");
                for i in 0..n {
                    let _ = painted_at(&mut app);
                    assert_eq!(app.screen, Screen::Settings(cat, i));
                    let (_, y0, rh) = list[i];
                    let y = top + y0 - app.settings_scroll;
                    assert!(y >= top && y + rh <= bottom, "{w}x{h} {size:?}: row {i} at {y}..{} not in {top}..{bottom}", y + rh);
                    app.key(Key::Down);
                }
                let _ = painted_at(&mut app);
                assert_eq!((app.screen, app.settings_scroll), (Screen::Settings(cat, 0), 0));
            }
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The Mini v4 has no Wi-Fi: no Box art row, Allium's row without "Wi-Fi", and box art never starts (no thread,
    /// no connection made), whatever the setting says. With a chip and Wi-Fi off: it waits and says so.
    #[test]
    fn without_wi_fi_nothing_goes_online_and_the_rows_say_so() {
        let d = temp("no-wifi");
        let mut app = App::new(gba_card(&d, &["Advance Wars"]), &d.join("data"));
        app.wifi = false;
        assert!(app.settings.box_art);
        app.tick_boxart(&|| true, || -> Box<dyn crate::boxart::Remote> { panic!("no Wi-Fi chip: no connection") });
        assert_eq!(app.boxart.runs, 0);
        app.key(Key::Start);
        let rows = crate::settings::rows(app.has());
        assert!(!rows.contains(&Row::BoxArt));
        for _ in 0..rows.len() {
            let _ = painted(&mut app);
            app.key(Key::Down);
        }
        // A chip, switched off: no run, the row says it waits for Wi-Fi.
        app.wifi = true;
        app.tick_boxart(&|| false, || -> Box<dyn crate::boxart::Remote> { panic!("Wi-Fi off: no connection") });
        assert_eq!(app.boxart.runs, 0);
        assert_eq!(app.boxart.status(), crate::boxart::Status::NoWifi);
        assert_eq!(app.setting_value(Row::BoxArt), t("Waits for Wi-Fi"));
        assert!(!d.join("data/covers").exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Every screen in German keeps its buttons inside the bar (a long word drops the hints before Back, never Back).
    #[test]
    fn the_buttons_fit_the_bar_in_german_too() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::De);
        words::set(pocket_ui::i18n::Lang::De);
        let d = temp("hints");
        let mut app = App::new(gba_card(&d, &["Advance Wars", "Golden Sun"]), &d.join("data"));
        app.space.switch_on(10, Vec::new());
        app.remake();
        for screen in [Screen::Home, Screen::Shelf(Shelf::System(0)), Screen::Card(Shelf::System(0)), Screen::Stickers(Shelf::System(0), 1), Screen::SettingsHub(0), Screen::Settings(crate::settings::Category::Look, 4), Screen::SystemInfo] {
            app.screen = screen;
            let buf = painted(&mut app);
            // The bar's right border column stays the bar's colour on its whole height: nothing was written over it.
            let x = (W as i32 - LEFT + 12 - 1) as usize;
            for y in 492..530 {
                assert_eq!(buf[y * W as usize + x], bar_edge(&app), "{screen:?}: the bar's edge at y {y}");
            }
        }
        words::set(pocket_ui::i18n::Lang::En);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Just Play: A on its book (or SELECT anywhere on Home) shows a picked game on its card; Right picks another, never
    /// the same twice in a row; A plays the one shown; B goes Home. The same seed picks the same games.
    #[test]
    fn just_play_picks_a_game_shows_its_card_and_plays_it() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("justplay");
        let names = ["Advance Wars", "Golden Sun", "Kirby", "Metroid Fusion", "Mother 3"];
        let picks = |seed: u64| {
            let mut app = App::new(gba_card(&d, &names), &d.join("data"));
            app.settings.sealed = false;
            app.jp_seed = seed;
            app.home_sel = app.home_entries().iter().position(|e| *e == Shelf::JustPlay).unwrap();
            let _ = painted(&mut app);
            assert!(app.key(Key::A));
            assert_eq!(app.screen, Screen::Card(Shelf::JustPlay));
            let mut seen = vec![app.selected(Shelf::JustPlay).unwrap().title];
            for _ in 0..4 {
                assert!(app.key(Key::Right));
                let _ = painted(&mut app);
                let t = app.selected(Shelf::JustPlay).unwrap().title;
                assert_ne!(Some(&t), seen.last(), "never the same game twice in a row");
                seen.push(t);
            }
            (app, seen)
        };
        let (mut app, seen) = picks(99);
        assert_eq!(picks(99).1, seen, "the same seed, the same picks");
        let mut unique = seen.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), 5, "five picks, five different games: {seen:?}");
        // A plays the game on the card.
        assert!(app.key(Key::A));
        assert_eq!(app.screen, Screen::Insert(Shelf::JustPlay));
        let mut t = 0;
        while app.step() {
            t += 100;
            app.clock = Some(std::time::Duration::from_millis(t));
            let _ = painted(&mut app);
            assert!(t < 8000);
        }
        assert_eq!(app.start.as_ref().map(|i| i.title.clone()), seen.last().cloned());
        assert!(app.key(Key::B));
        assert_eq!(app.screen, Screen::Home);
        // SELECT on Home asks too.
        assert!(app.key(Key::Select));
        assert_eq!(app.screen, Screen::Card(Shelf::JustPlay));
        // An empty card has no Just Play.
        let empty = App::new(Vec::new(), &d.join("data-empty"));
        assert!(!empty.home_entries().contains(&Shelf::JustPlay));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// An unrelated system thumbnail never advertises a private scene.
    #[test]
    fn continue_shows_where_the_game_was_left_and_its_case_without_a_state() {
        let d = temp("continue-shot");
        let systems = gba_card(&d, &["Golden Sun"]);
        let gs = d.join("Roms/GBA/Golden Sun.gba");
        let mut app = App::on_card(systems, &d.join("data"), Some(&d));
        app.settings.sealed = false;
        app.recents.record("gba", "Golden Sun", &gs, 600);
        app.remake();
        assert_eq!(app.home_entries()[0], Shelf::Continue);
        let near = |p: u32, c: u32| (0..3).all(|i| ((p >> (i * 8)) & 0xff).abs_diff((c >> (i * 8)) & 0xff) < 30);
        let green = |buf: &[u32]| buf[(56 * W) as usize..(240 * W) as usize].iter().filter(|&&p| near(p, 0x10e040)).count();
        let without = painted(&mut app);
        assert!(header_ink(&without) > 2000, "the case stands there");
        assert!(green(&without) < 100);
        // A thumbnail alone is not an automatic state.
        solid_png(
            &crate::knows::saves_root(&d).join("states/gpSP/Golden Sun.state.auto.png"),
            240,
            160,
            [0x10, 0xe0, 0x40],
        );
        app.continue_shot = None;
        let with = painted(&mut app);
        assert_eq!(green(&with), green(&without));
        let paths = app.care_resolver().unwrap().resolve(&gs, "gpSP").unwrap();
        let file = d.join("RetroArch/.retroarch/cores/gpsp_libretro.so");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"core").unwrap();
        let (rom_size, rom_fingerprint) = crate::core_rewind::rom_fingerprint(&gs).unwrap();
        let (core_size, core_mtime_ns) = crate::core_rewind::size_and_mtime_ns(&file);
        let id = crate::core_rewind::AutoIdentity {
            rom_path: gs.clone(),
            rom_size,
            rom_fingerprint,
            core_sha256: crate::core_rewind::rom_fingerprint(&file).unwrap().1,
            core_name: "gpsp".into(),
            core_size,
            core_mtime_ns,
            core_library: "gpSP".into(),
            state_size: 4,
            ..Default::default()
        };
        let store = crate::core::play::auto_resume_store(&app.data_dir);
        let raw = 0x1708u16.to_le_bytes().repeat(128 * 96);
        let meta = store
            .commit(
                &id,
                "gba",
                1,
                b"game",
                Some(&raw),
                Some(crate::core_rewind::BatteryStamp::read(&paths).unwrap()),
                None,
            )
            .unwrap();
        app.settings.builtin_player = true;
        app.continue_shot = None;
        assert!(green(&painted(&mut app)) > 30_000);
        // A state cut short is no scene any more (Home looks at sizes and times; the player checks the content whole).
        std::fs::write(store.state_path(meta.generation, meta.writer), b"bad").unwrap();
        app.continue_shot = None;
        assert!(green(&painted(&mut app)) < 100);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The battery's charge stands left of the clock when it is known; unknown, only the clock is there.
    #[test]
    fn the_battery_stands_beside_the_clock_and_nothing_when_unknown() {
        let d = temp("battery");
        let mut app = App::new(gba_card(&d, &["Golden Sun"]), &d.join("data"));
        let corner = |buf: &[u32]| {
            let mut n = 0;
            for y in 8..44 {
                for x in 420..(W - 100) {
                    n += usize::from(buf[(y * W + x) as usize] != pal().void);
                }
            }
            n
        };
        app.battery = crate::battery::Battery::fixed(None);
        let none = corner(&painted(&mut app));
        assert_eq!(none, 0, "no battery known: nothing left of the clock");
        app.battery = crate::battery::Battery::fixed(Some(crate::battery::Charge { percent: 87, charging: false }));
        let some = corner(&painted(&mut app));
        assert!(some > 150, "the battery and its figures: {some}");
        app.battery = crate::battery::Battery::fixed(Some(crate::battery::Charge { percent: 9, charging: false }));
        let low = painted(&mut app);
        assert!(low[(8 * W) as usize..(44 * W) as usize].iter().any(|&p| p == pal().amber), "a low battery is amber");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[derive(Default)]
    struct Ran(std::rc::Rc<std::cell::RefCell<Vec<Vec<String>>>>);

    impl crate::net::Runner for Ran {
        fn run(&self, scripts: Vec<PathBuf>) {
            self.0.borrow_mut().push(scripts.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect());
        }
    }

    struct MockWifiState {
        enabled: bool,
        status: crate::wifi_ui::WifiStatus,
        scanned: Vec<crate::wifi_ui::ScannedNetwork>,
        saved: Vec<String>,
        scans: usize,
        connects: Vec<(String, crate::wifi_ui::ConnectCreds, bool)>,
        forgets: Vec<String>,
    }

    struct MockWifiBackend(std::sync::Mutex<MockWifiState>);

    impl MockWifiBackend {
        fn demo() -> std::sync::Arc<Self> {
            use crate::wifi_ui::{ScannedNetwork, WifiStatus};
            std::sync::Arc::new(Self(std::sync::Mutex::new(MockWifiState {
                enabled: true,
                status: WifiStatus::Connected {
                    ssid: "CozyHome 5G".into(),
                    ip: Some("192.0.2.42".into()),
                },
                scanned: vec![
                    ScannedNetwork { ssid: "CozyHome 5G".into(), signal_dbm: -46, bars: 4, secured: true },
                    ScannedNetwork { ssid: "GuestLounge".into(), signal_dbm: -58, bars: 3, secured: true },
                    ScannedNetwork { ssid: "RetroClub".into(), signal_dbm: -63, bars: 3, secured: true },
                    ScannedNetwork { ssid: "Library Open".into(), signal_dbm: -71, bars: 2, secured: false },
                    ScannedNetwork { ssid: "Attic Repeater".into(), signal_dbm: -84, bars: 1, secured: true },
                ],
                saved: vec!["CozyHome 5G".into(), "GuestLounge".into(), "CabinWiFi".into()],
                scans: 0,
                connects: Vec::new(),
                forgets: Vec::new(),
            })))
        }
    }

    impl crate::wifi_ui::WifiBackend for MockWifiBackend {
        fn cached_status(&self) -> Option<crate::wifi_ui::WifiStatus> {
            Some(self.status())
        }

        fn status(&self) -> crate::wifi_ui::WifiStatus {
            let g = self.0.lock().unwrap();
            if !g.enabled {
                crate::wifi_ui::WifiStatus::Off
            } else {
                g.status.clone()
            }
        }

        fn set_enabled(&self, on: bool) -> Result<(), String> {
            let mut g = self.0.lock().unwrap();
            g.enabled = on;
            if !on {
                g.status = crate::wifi_ui::WifiStatus::Off;
            } else if g.status == crate::wifi_ui::WifiStatus::Off {
                g.status = crate::wifi_ui::WifiStatus::Disconnected;
            }
            Ok(())
        }

        fn cached_scan(&self, _: &dyn Fn() -> bool) -> Option<Vec<crate::wifi_ui::ScannedNetwork>> {
            Some(self.0.lock().unwrap().scanned.clone())
        }

        fn scan_networks(&self) -> Result<Vec<crate::wifi_ui::ScannedNetwork>, String> {
            let mut g = self.0.lock().unwrap();
            g.scans += 1;
            if !g.enabled {
                return Ok(Vec::new());
            }
            Ok(g.scanned.clone())
        }

        fn saved_networks(&self) -> Vec<String> {
            self.0.lock().unwrap().saved.clone()
        }

        fn connect(&self, ssid: &str, creds: &crate::wifi_ui::ConnectCreds, hidden: bool) -> Result<crate::wifi_ui::WifiStatus, String> {
            let mut g = self.0.lock().unwrap();
            g.enabled = true;
            g.connects.push((ssid.to_string(), creds.clone(), hidden));
            if !g.saved.iter().any(|s| s == ssid) {
                g.saved.push(ssid.to_string());
            }
            let st = crate::wifi_ui::WifiStatus::Connected {
                ssid: ssid.to_string(),
                ip: Some("198.51.100.24".into()),
            };
            g.status = st.clone();
            Ok(st)
        }

        fn forget(&self, ssid: &str) -> Result<(), String> {
            let mut g = self.0.lock().unwrap();
            g.forgets.push(ssid.to_string());
            g.saved.retain(|s| s != ssid);
            if g.status.connected_ssid() == Some(ssid) {
                g.status = crate::wifi_ui::WifiStatus::Disconnected;
            }
            Ok(())
        }
    }

    #[test]
    fn rc2_password_pixels_are_masked_until_select_for_both_entry_points() {
        let d = temp("masked");
        let mut app = App::on_card(gba_card(&d, &["Golden Sun"]), &d.join("data"), Some(&d));
        app.header_time = Some("12:34");
        app.wifi = true;
        app.wifi_backend = Some(MockWifiBackend::demo());
        app.open_wifi();
        app.screen = Screen::Wifi;
        app.wifi_page.as_ref().unwrap().mgr.settle(2000);
        app.wifi_fresh();
        for hidden in [false, true] {
            let page = app.wifi_page.as_mut().unwrap();
            let entries = page.mgr.entries();
            page.sel = if hidden { entries.len() + 1 } else { entries.iter().position(|e| e.ssid == "RetroClub").unwrap() + 1 };
            assert!(app.key(Key::A));
            if hidden {
                assert!(app.key(Key::A));
                assert!(app.key(Key::Start));
            }
            let render = |app: &mut App, value: &str| {
                let crate::wifi_ui::WifiMode::Password { kb, .. } = &mut app.wifi_page.as_mut().unwrap().mode else { panic!("password page") };
                kb.text = value.to_owned();
                painted(app)
            };
            let first = render(&mut app, "aaaaaaaa");
            assert!(render(&mut app, "bbbbbbbb") == first);
            assert!(app.key(Key::Select));
            assert!(render(&mut app, "aaaaaaaa") != render(&mut app, "bbbbbbbb"));
            assert!(app.key(Key::Menu));
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Full Settings > Wi-Fi interactive flow with MockWifiBackend:
    /// open -> cached networks -> select secured network -> type password -> connect -> Connected + IP,
    /// 1-click open connect, forget saved (X), rescan (Y), toggle Off/On, join hidden, and zero idle state on close.
    #[test]
    fn wifi_page_scan_connect_password_forget_toggle_and_hidden_flow() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("wifi-flow");
        let mut app = App::on_card(gba_card(&d, &["Golden Sun"]), &d.join("data"), Some(&d));
        app.wifi = true;
        let mock = MockWifiBackend::demo();
        app.wifi_backend = Some(mock.clone());
        assert!(app.wifi_page.is_none(), "zero idle allocation before opening Wi-Fi");

        let cat = Row::Wifi.category();
        let row = crate::settings::category_rows(cat, app.has()).iter().position(|r| *r == Row::Wifi).unwrap();
        app.screen = Screen::Settings(cat, row);
        assert!(app.key(Key::A));
        assert_eq!(app.screen, Screen::Wifi);
        app.wifi_page.as_ref().unwrap().mgr.settle(2000);
        assert!(app.wifi_fresh());
        assert_eq!(mock.0.lock().unwrap().scans, 0);

        // Verify sorted list: CozyHome 5G (connected), GuestLounge (saved in-range), CabinWiFi (saved out-of-range),
        // RetroClub (unsaved secured), Library Open (unsaved open), Attic Repeater (unsaved weak).
        let entries = app.wifi_page.as_ref().unwrap().mgr.entries();
        let names: Vec<&str> = entries.iter().map(|e| e.ssid.as_str()).collect();
        assert_eq!(names, vec!["CozyHome 5G", "GuestLounge", "CabinWiFi", "RetroClub", "Library Open", "Attic Repeater"]);

        // Navigate to RetroClub (row 4: 0=Toggle, 1=CozyHome, 2=GuestLounge, 3=CabinWiFi, 4=RetroClub).
        for _ in 0..4 {
            assert!(app.key(Key::Down));
        }
        assert!(app.key(Key::A));
        assert!(matches!(app.wifi_page.as_ref().unwrap().mode, crate::wifi_ui::WifiMode::Password { ref ssid, show_password: false, .. } if ssid == "RetroClub"));

        // Toggle password visibility with Select, type 'Q' (Shift + 'q' at row 1 col 0) and 'w' (Right + A), then Start.
        assert!(app.key(Key::Select));
        assert!(matches!(app.wifi_page.as_ref().unwrap().mode, crate::wifi_ui::WifiMode::Password { show_password: true, .. }));
        assert!(app.key(Key::Select));
        assert!(app.key(Key::X)); // Shift
        assert!(app.key(Key::A)); // 'Q'
        assert!(app.key(Key::Right));
        for _ in 0..7 { assert!(app.key(Key::A)); }
        assert!(app.key(Key::Start));
        app.wifi_page.as_ref().unwrap().mgr.settle(2000);
        assert!(app.wifi_fresh());
        assert_eq!(
            app.wifi_page.as_ref().unwrap().mgr.status(),
            crate::wifi_ui::WifiStatus::Connected { ssid: "RetroClub".into(), ip: Some("198.51.100.24".into()) }
        );
        assert_eq!(
            mock.0.lock().unwrap().connects.last().unwrap(),
            &("RetroClub".into(), crate::wifi_ui::ConnectCreds::Password("Qwwwwwww".into()), false)
        );

        // 1-click switch to already-saved secured network ("GuestLounge"): uses ConnectCreds::Saved (never wipes PSK,
        // never opens keyboard, keeps CozyHome 5G, CabinWiFi and RetroClub saved!).
        let saved_idx = app.wifi_page.as_ref().unwrap().mgr.entries().iter().position(|e| e.ssid == "GuestLounge").unwrap();
        app.wifi_page.as_mut().unwrap().sel = saved_idx + 1;
        assert!(app.key(Key::A));
        assert!(matches!(app.wifi_page.as_ref().unwrap().mode, crate::wifi_ui::WifiMode::List));
        app.wifi_page.as_ref().unwrap().mgr.settle(2000);
        assert_eq!(
            mock.0.lock().unwrap().connects.last().unwrap(),
            &("GuestLounge".into(), crate::wifi_ui::ConnectCreds::Saved, false)
        );
        let all_saved = mock.0.lock().unwrap().saved.clone();
        assert!(all_saved.contains(&"CozyHome 5G".into()) && all_saved.contains(&"GuestLounge".into()) && all_saved.contains(&"RetroClub".into()));

        // 1-click connect on open network ("Library Open"): never opens keyboard, sends ConnectCreds::Open.
        let open_idx = app.wifi_page.as_ref().unwrap().mgr.entries().iter().position(|e| e.ssid == "Library Open").unwrap();
        app.wifi_page.as_mut().unwrap().sel = open_idx + 1;
        assert!(app.key(Key::A));
        assert!(matches!(app.wifi_page.as_ref().unwrap().mode, crate::wifi_ui::WifiMode::List));
        app.wifi_page.as_ref().unwrap().mgr.settle(2000);
        assert_eq!(
            mock.0.lock().unwrap().connects.last().unwrap(),
            &("Library Open".into(), crate::wifi_ui::ConnectCreds::Open, false)
        );

        // Forget saved network "CabinWiFi" via X.
        let cabin_idx = app.wifi_page.as_ref().unwrap().mgr.entries().iter().position(|e| e.ssid == "CabinWiFi").unwrap();
        app.wifi_page.as_mut().unwrap().sel = cabin_idx + 1;
        assert!(app.key(Key::X));
        app.wifi_page.as_ref().unwrap().mgr.settle(2000);
        assert!(!app.wifi_page.as_ref().unwrap().mgr.entries().iter().any(|e| e.ssid == "CabinWiFi"));
        assert!(mock.0.lock().unwrap().forgets.contains(&"CabinWiFi".to_string()));

        // Y triggers a fresh scan.
        let scans_before = mock.0.lock().unwrap().scans;
        assert!(app.key(Key::Y));
        app.wifi_page.as_ref().unwrap().mgr.settle(2000);
        assert_eq!(mock.0.lock().unwrap().scans, scans_before + 1);

        // Toggle Off on Row 0, then toggle back On.
        app.wifi_page.as_mut().unwrap().sel = 0;
        assert!(app.key(Key::A));
        app.wifi_page.as_ref().unwrap().mgr.settle(2000);
        assert_eq!(app.wifi_page.as_ref().unwrap().mgr.status(), crate::wifi_ui::WifiStatus::Off);
        assert!(app.key(Key::A));
        app.wifi_page.as_ref().unwrap().mgr.settle(2000);
        assert!(app.wifi_page.as_ref().unwrap().mgr.status().is_on());

        // Join hidden network (last row): type "q" -> Start -> empty password (open hidden) -> Start.
        let entries_len = app.wifi_page.as_ref().unwrap().mgr.entries().len();
        app.wifi_page.as_mut().unwrap().sel = entries_len + 1;
        assert!(app.key(Key::A));
        assert!(matches!(app.wifi_page.as_ref().unwrap().mode, crate::wifi_ui::WifiMode::HiddenSsid { .. }));
        assert!(app.key(Key::A)); // 'q'
        assert!(app.key(Key::Start));
        assert!(matches!(app.wifi_page.as_ref().unwrap().mode, crate::wifi_ui::WifiMode::Password { ref ssid, hidden: true, show_password: false, .. } if ssid == "q"));
        assert!(app.key(Key::Start));
        app.wifi_page.as_ref().unwrap().mgr.settle(2000);
        assert_eq!(
            mock.0.lock().unwrap().connects.last().unwrap(),
            &("q".into(), crate::wifi_ui::ConnectCreds::Open, true)
        );

        // B leaves Wi-Fi page and drops wifi_page cleanly (0 idle RAM).
        assert!(app.key(Key::B));
        assert_eq!(app.screen, Screen::Settings(cat, row));
        assert!(app.wifi_page.is_none());
        std::fs::remove_dir_all(&d).unwrap();
    }

    fn write_test_png(path: &Path, px: &[u32], w: u32, h: u32) {
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p).unwrap();
        }
        let file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
        let mut enc = png::Encoder::new(file, w, h);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut wr = enc.write_header().unwrap();
        let rgb: Vec<u8> = px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
        wr.write_image_data(&rgb).unwrap();
    }

    /// The Pocket Sync page in every view (not paired, paired with long game names, nobody showing a code, the code,
    /// a running sync, the choice) at 750x560 and 640x480, Retro and Barlow, Normal and Large: ink on the page, nothing
    /// painted into the screen's edges (no line runs off), the hints bar kept free of the note. Proof pictures with
    /// `POCKET_MINI_WRITE_PROOFS`.
    #[test]
    fn pocket_sync_page_fits_every_view_size_and_letters() {
        use crate::pocket_sync_ui::{GameRow, View};
        use pocket_ui::pocket_sync::net::{Found, Peer};
        let _env = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        std::env::set_var("POCKET_MINI_CLOCK", "14:30");
        let d = temp("pocket-sync-render");
        let mut app = App::on_card(gba_card(&d, &["Golden Sun"]), &d.join("data"), Some(&d));
        app.wifi = true;
        app.battery = crate::battery::Battery::fixed(Some(crate::battery::Charge { percent: 84, charging: false }));
        app.open_pocket_sync();
        assert_eq!(app.screen, Screen::PocketSync);
        assert!(!app.pocket_sync_busy(), "nothing runs when the page opens");
        let peer = Peer { id: "BRICK1".into(), name: "TrimUI Brick".into(), addr: "192.0.2.20:47811".into(), key: [0; 32], proto: 2 };
        let found = Found { id: "BRICK1".into(), name: "TrimUI Brick".into(), addr: "192.0.2.20:47811".parse().unwrap(), pairing: true, proto: 2 };
        let games = vec![
            GameRow { title: "Pokemon Mystery Dungeon: Red Rescue Team and the Very Long Subtitle (USA, Europe)".into(), system: "gba".into(), path: d.join("a.gba"), state: Some("Received".into()), romm: false },
            GameRow { title: "Super Mario World".into(), system: "snes".into(), path: d.join("b.sfc"), state: None, romm: true },
            GameRow { title: "Tetris".into(), system: "gb".into(), path: d.join("c.gb"), state: Some("Not synced".into()), romm: false },
        ];
        let entry = |mtime: u64| pocket_ui::pocket_sync::Entry {
            rel: "gba/Game.srm".into(), system: "gba".into(), stem: "Game".into(), ext: "srm".into(), crc: None, size: 8192, mtime,
            sha: "a".repeat(64), vv: Default::default(), asking: None, marks: Vec::new(), open_copy: false,
        };
        let sd = d.clone();
        let rom = sd.join("Roms/GBA/Game.gba");
        std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
        std::fs::write(&rom, b"rom").unwrap();
        let game = crate::pocket_sync::Game::at(&sd, "gba", &rom, sd.join("s/Game.srm"), sd.join("s/Game.rtc")).unwrap();
        let q = crate::pocket_sync::Question { here: entry(1_765_500_000), there: entry(1_765_540_000), theirs: Vec::new() };
        type Setup = Box<dyn Fn(&mut crate::pocket_sync_ui::Page)>;
        let (pe, ga, fo, ga2, q2, g2) = (peer.clone(), games.clone(), found.clone(), games.clone(), q.clone(), game.clone());
        let views: Vec<(&str, Setup)> = vec![
            ("unpaired", Box::new(|p| { p.peer = None; p.view = View::List; p.line = None; })),
            ("paired", Box::new(move |p| { p.peer = Some(pe.clone()); p.games = ga.clone(); p.view = View::List; p.sel = 1; p.line = Some("New save from TrimUI Brick. A replaced save is in sync-backups".into()); })),
            ("nobody", Box::new(|p| { p.view = View::Found(Vec::new()); p.line = None; })),
            ("code", Box::new(move |p| { p.view = View::Code { found: fo.clone(), digits: [4, 8, 1, 5, 9, 2], at: 3 }; })),
            ("working", Box::new(move |p| { p.games = ga2.clone(); p.view = View::Working("Syncing Pokemon Mystery Dungeon: Red Rescue Team and the Very Long Subtitle".into()); })),
            ("ask", Box::new(move |p| { p.peer = Some(peer.clone()); p.sel = 1; p.view = View::Ask { row: 0, game: g2.clone(), q: Box::new(q2.clone()) }; })),
        ];
        let paint_buf = |app: &mut App, w: u32, h: u32| -> Vec<u32> {
            app.set_screen(w, h);
            let mut buf = vec![0u32; (w * h) as usize];
            app.paint(&mut Canvas::new(&mut buf, w, h));
            buf
        };
        for (name, setup) in &views {
            setup(app.pocket_sync_page.as_mut().unwrap());
            for style in [crate::settings::Style::Retro, crate::settings::Style::Barlow] {
                for size in [crate::settings::TextSize::Normal, crate::settings::TextSize::Large] {
                    app.settings.colours = crate::settings::Colours::Cocoa;
                    app.settings.style = style;
                    app.settings.text_size = size;
                    app.restyle();
                    let bg = app.pal().void;
                    for (w, h) in [(750u32, 560u32), (640, 480)] {
                        let px = paint_buf(&mut app, w, h);
                        let ink = px.iter().filter(|&&c| (c & 0x00ff_ffff) != bg).count();
                        assert!(ink > 4_000, "{name} painted for {style:?}/{size:?}/{w}x{h}: {ink}");
                        let edge = (90..h - 70).flat_map(|y| [0, 1, 2, w - 3, w - 2, w - 1].map(|x| px[(y * w + x) as usize] & 0x00ff_ffff)).filter(|&c| c != bg).count();
                        assert_eq!(edge, 0, "{name}: nothing runs into the screen's edges for {style:?}/{size:?}/{w}x{h}");
                        if let Ok(out) = std::env::var("POCKET_MINI_WRITE_PROOFS") {
                            let tag = format!("pocket-sync-{name}-{w}x{h}-{style:?}-{size:?}").to_lowercase();
                            write_test_png(&PathBuf::from(out).join(format!("{tag}.png")), &px, w, h);
                        }
                    }
                }
            }
        }
        // B leaves the page and drops it: nothing of it stays.
        app.pocket_sync_page.as_mut().unwrap().view = crate::pocket_sync_ui::View::List;
        assert!(app.key(Key::B));
        assert!(app.pocket_sync_page.is_none());
        assert!(matches!(app.screen, Screen::Settings(crate::settings::Category::Connections, _)));
    }

    /// Renders Screen::Wifi (list + password keyboard) across every palette, Retro & Barlow, Normal & Large,
    /// 750x560 & 640x480, verifying real rendered pixels (signal bars, lock icon, selection, keycaps) and optionally
    /// exporting visual proof PNGs when `POCKET_MINI_WRITE_PROOFS` is set.
    #[test]
    fn wifi_page_renders_cleanly_across_palettes_styles_sizes_and_exports_proofs() {
        let _env = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("wifi-render");
        let mut app = App::on_card(gba_card(&d, &["Golden Sun"]), &d.join("data"), Some(&d));
        app.header_time = Some("14:30");
        app.wifi = true;
        app.battery = crate::battery::Battery::fixed(Some(crate::battery::Charge { percent: 84, charging: false }));
        let mock = MockWifiBackend::demo();
        app.wifi_backend = Some(mock);
        app.open_wifi();
        app.wifi_page.as_ref().unwrap().mgr.settle(2000);
        // Select a network row (CozyHome 5G) so selection highlight + icons show clearly.
        app.wifi_page.as_mut().unwrap().sel = 1;

        let paint_buf = |app: &mut App, w: u32, h: u32| -> Vec<u32> {
            app.set_screen(w, h);
            let mut buf = vec![0u32; (w * h) as usize];
            app.paint(&mut Canvas::new(&mut buf, w, h));
            buf
        };

        // Matrix check: every palette, both styles, both text sizes, both resolutions.
        for colours in crate::settings::Colours::ALL {
            for style in [crate::settings::Style::Retro, crate::settings::Style::Barlow] {
                for size in [crate::settings::TextSize::Normal, crate::settings::TextSize::Large] {
                    app.settings.colours = colours;
                    app.settings.style = style;
                    app.settings.text_size = size;
                    app.restyle();
                    let bg = app.pal().void;
                    for (w, h) in [(750u32, 560u32), (640, 480)] {
                        let px = paint_buf(&mut app, w, h);
                        let non_bg = px.iter().filter(|&&c| (c & 0x00ff_ffff) != bg).count();
                        assert!(non_bg > 8_000, "list rendered visibly for {colours:?}/{style:?}/{size:?}/{w}x{h}: {non_bg}");
                        // Signal bars & lock icons draw pixels in the right quarter of the list band.
                        let px_ref = &px;
                        let right_band_ink = (120..h.min(400))
                            .flat_map(|y| ((w * 3 / 4)..(w - 20)).map(move |x| px_ref[(y * w + x) as usize] & 0x00ff_ffff))
                            .filter(|&c| c != bg)
                            .count();
                        assert!(right_band_ink > 300, "signal bars and lock icons painted for {colours:?}/{w}x{h}: {right_band_ink}");
                    }
                }
            }
        }

        // Export the 4 visual proof PNGs when requested.
        if let Ok(out_dir) = std::env::var("POCKET_MINI_WRITE_PROOFS") {
            let out = PathBuf::from(out_dir);
            // 1. 750x560 Cocoa Retro (connected + saved & scanned networks with signal bars & locks).
            app.settings.colours = crate::settings::Colours::Cocoa;
            app.settings.style = crate::settings::Style::Retro;
            app.settings.text_size = crate::settings::TextSize::Normal;
            app.restyle();
            app.wifi_page.as_mut().unwrap().sel = 2; // GuestLounge (Saved + 3 bars + Lock)
            let p1 = paint_buf(&mut app, 750, 560);
            write_test_png(&out.join("wifi-750x560-cocoa-retro.png"), &p1, 750, 560);

            // 2. 640x480 Large Barlow (zero clipping).
            app.settings.colours = crate::settings::Colours::Cocoa;
            app.settings.style = crate::settings::Style::Barlow;
            app.settings.text_size = crate::settings::TextSize::Large;
            app.restyle();
            app.wifi_page.as_mut().unwrap().sel = 1; // CozyHome 5G (Connected)
            let p2 = paint_buf(&mut app, 640, 480);
            write_test_png(&out.join("wifi-640x480-large-barlow.png"), &p2, 640, 480);

            // 3. 750x560 Light Retro.
            app.settings.colours = crate::settings::Colours::Light;
            app.settings.style = crate::settings::Style::Retro;
            app.settings.text_size = crate::settings::TextSize::Normal;
            app.restyle();
            app.wifi_page.as_mut().unwrap().sel = 1;
            let p3 = paint_buf(&mut app, 750, 560);
            write_test_png(&out.join("wifi-750x560-light.png"), &p3, 750, 560);

            // 4. 750x560 Cocoa Retro Password Keyboard overlay for RetroClub.
            app.settings.colours = crate::settings::Colours::Cocoa;
            app.settings.style = crate::settings::Style::Retro;
            app.settings.text_size = crate::settings::TextSize::Normal;
            app.restyle();
            app.wifi_page.as_mut().unwrap().sel = 4; // RetroClub (unsaved secured)
            assert!(app.key(Key::A));
            // Type a few letters so field + caret + Show/Hide badge are clearly visible.
            for k in [Key::X, Key::A, Key::Right, Key::A, Key::Down, Key::A] {
                assert!(app.key(k));
            }
            let p4 = paint_buf(&mut app, 750, 560);
            write_test_png(&out.join("wifi-750x560-password.png"), &p4, 750, 560);
        }

        // Also test Password keyboard rendering at 640x480 Large Barlow so it never overflows.
        app.settings.colours = crate::settings::Colours::Cocoa;
        app.settings.style = crate::settings::Style::Barlow;
        app.settings.text_size = crate::settings::TextSize::Large;
        app.restyle();
        if matches!(app.wifi_page.as_ref().unwrap().mode, crate::wifi_ui::WifiMode::List) {
            app.wifi_page.as_mut().unwrap().sel = 4;
            assert!(app.key(Key::A));
        }
        let kb_px = paint_buf(&mut app, 640, 480);
        let bg = app.pal().void;
        let kb_ink = kb_px.iter().filter(|&&c| (c & 0x00ff_ffff) != bg).count();
        assert!(kb_ink > 15_000, "keyboard rendered cleanly at 640x480 Large Barlow: {kb_ink}");

        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Settings > RomM opens its page: the save sync's switch and the server's games not on the card (from a RomM in
    /// a thread); never an empty page when there is nothing to show.
    #[test]
    fn the_romm_page_lists_the_games_not_on_the_card_and_says_why_when_there_are_none() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("romm-page");
        let data = d.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let mut st = crate::romm::mock::State { auth: "Bearer tok".into(), ..Default::default() };
        st.platforms = r#"[{"id":7,"slug":"gba","fs_slug":"gba","rom_count":2}]"#.into();
        st.roms.insert(7, vec![crate::romm::mock::rom_json(1, "Golden Sun.gba", "Golden Sun", b"x"), crate::romm::mock::rom_json(2, "Mother 3.gba", "Mother 3", &[1u8; 2048])]);
        let srv = crate::romm::mock::start(st);
        std::fs::write(data.join(crate::romm::CONFIG_FILE), format!(r#"{{"server":"{}","token":"tok"}}"#, srv.url)).unwrap();
        let mut app = App::on_card(gba_card(&d, &["Golden Sun"]), &data, Some(&d));
        app.wifi = true;
        app.romm = crate::romm::Romm::load(&data);
        let rows_ink = |buf: &[u32]| buf[(110 * W) as usize..(440 * W) as usize].iter().filter(|&&p| p != pal().void).count();
        // Before Wi-Fi: the page says what it waits for.
        let cat = Row::Romm.category();
        let row = crate::settings::category_rows(cat, app.has()).iter().position(|r| *r == Row::Romm).unwrap();
        app.screen = Screen::Settings(cat, row);
        assert!(app.key(Key::A));
        assert_eq!(app.screen, Screen::Romm(0));
        let waiting = painted(&mut app);
        assert!(rows_ink(&waiting) > 500, "the save sync's row and the note");
        // Wi-Fi up: the list comes, Mother 3 is offered.
        let systems = app.systems.clone();
        app.romm.tick(true, &data, &d, &systems, &|| true, |c| Box::new(crate::romm::Https::new(c)));
        let t0 = std::time::Instant::now();
        while app.romm.busy() && t0.elapsed() < std::time::Duration::from_secs(20) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(app.romm_fresh());
        assert_eq!(app.romm_games().iter().map(|g| g.name.clone()).collect::<Vec<_>>(), ["Mother 3"]);
        let listed = painted(&mut app);
        assert!(rows_ink(&listed) > rows_ink(&waiting));
        // A on the save sync's row switches it, and it is kept.
        assert!(app.settings.romm_saves);
        assert!(app.key(Key::A));
        assert!(!app.settings.romm_saves && !app.romm.saves_on.load(std::sync::atomic::Ordering::Relaxed));
        assert!(!Settings::load(&data).romm_saves);
        // A on Mother 3: it comes down and stands on the shelf.
        srv.state.lock().unwrap().files.insert(2, vec![1u8; 2048]);
        app.net_up = || true;
        assert!(app.key(Key::Down));
        assert!(app.key(Key::A));
        let t0 = std::time::Instant::now();
        while !app.romm_fresh() && t0.elapsed() < std::time::Duration::from_secs(20) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        while app.romm.download.is_some() && t0.elapsed() < std::time::Duration::from_secs(20) {
            app.romm_fresh();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(app.systems[0].games.iter().map(|g| g.name.clone()).collect::<Vec<_>>(), ["Golden Sun", "Mother 3"]);
        assert!(app.romm_games().is_empty());
        let none = painted(&mut app);
        assert!(rows_ink(&none) > 500, "nothing left to download: the page says so");
        assert!(app.key(Key::B));
        assert_eq!(app.screen, Screen::Settings(cat, row));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Incremental `paint_dirty` must produce pixel-identical output to a full `paint` across Home moves, Shelf
    /// non-scroll and scroll moves (including tall SNES boxes whose header front shadow reaches down near the spines,
    /// Completed seals, Star/Unstar, and Sealed wrap), deferred scroll + arrival, Search picker and list moves,
    /// Settings non-scroll and scroll moves, and clock/battery-only ticks, across both screen sizes, all five colour
    /// schemes (Firefly's evening wall included), both text sizes and both letter styles.
    #[test]
    fn incremental_dirty_paint_matches_full_paint_pixel_for_pixel() {
        let _env = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // The header shows the real time: a pass during which the minute turned is run once more (`same_minute`).
        same_minute("incremental dirty paint", |_| {
            std::panic::catch_unwind(incremental_dirty_paint_pass).map_err(|e| e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default())
        });
    }

    fn incremental_dirty_paint_pass() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("dirty-exact");
        let gba_names: Vec<String> = (0..22).map(|i| format!("GBA Game {i:02} Quest")).collect();
        let snes_names: Vec<String> = (0..20).map(|i| format!("SNES Adventure {i:02}")).collect();
        let gba_refs: Vec<&str> = gba_names.iter().map(String::as_str).collect();
        let snes_refs: Vec<&str> = snes_names.iter().map(String::as_str).collect();
        let mut systems = card_of(&d, "gba", "GBA", "gba", &gba_refs);
        systems.extend(card_of(&d, "snes", "SFC", "sfc", &snes_refs));
        // Add real covers for a subset of games so cover decoding and stand-ins are exercised too.
        for i in [0, 1, 2, 5, 10, 15] {
            solid_png(&d.join(format!("Roms/GBA/Imgs/{}.png", gba_names[i])), 120, 120, [(i * 37) as u8, 120, 200]);
        }
        for i in [0, 3, 8] {
            solid_png(&d.join(format!("Roms/SFC/Imgs/{}.png", snes_names[i])), 180, 130, [200, (i * 29) as u8, 80]);
        }
        let mut app = App::new(systems, &d.join("data"));
        app.wifi = true;
        app.allium_list = true;
        app.battery = crate::battery::Battery::fixed(Some(crate::battery::Charge { percent: 87, charging: false }));
        let played = d.join(format!("Roms/GBA/{}.gba", gba_names[0]));
        app.recents.record("gba", &gba_names[0], &played, 600);
        app.favourites.set("gba", &gba_names[1], &d.join(format!("Roms/GBA/{}.gba", gba_names[1])), true);
        app.completed.toggle(&d.join(format!("Roms/GBA/{}.gba", gba_names[2])));
        app.completed.toggle(&d.join(format!("Roms/SFC/{}.sfc", snes_names[1])));
        app.remake();

        let check_step = |app: &mut App, dirty_buf: &mut Vec<u32>, expect_incremental: bool, label: &str| {
            let (w, h) = (app.w as u32, app.h as u32);
            let rects = app.paint_dirty(&mut Canvas::new(dirty_buf, w, h), true);
            if expect_incremental {
                let rs = rects.as_ref().unwrap_or_else(|| panic!("{label}: expected incremental dirty rects, got full repaint"));
                let area: i64 = rs.iter().map(|r| i64::from(r.2.max(0)) * i64::from(r.3.max(0))).sum();
                assert!(area < i64::from(w * h), "{label}: dirty area {area} not smaller than full {}", w * h);
            }
            // Reference full paint on a fresh canvas (preserving scroll/art state).
            let mut full_buf = vec![0u32; (w * h) as usize];
            app.paint_full(&mut Canvas::new(&mut full_buf, w, h));
            let diff = dirty_buf.iter().zip(&full_buf).position(|(a, b)| a != b);
            if let Some(idx) = diff {
                let (x, y) = (idx as u32 % w, idx as u32 / w);
                panic!("{label}: pixel mismatch at ({x},{y}): dirty={:#08x} full={:#08x}", dirty_buf[idx], full_buf[idx]);
            }
        };

        let configs = [
            (750u32, 560u32, crate::settings::Colours::Cocoa, crate::settings::Style::Retro, crate::settings::TextSize::Normal),
            (640, 480, crate::settings::Colours::Light, crate::settings::Style::Retro, crate::settings::TextSize::Large),
            (750, 560, crate::settings::Colours::Olive, crate::settings::Style::Barlow, crate::settings::TextSize::Large),
            (640, 480, crate::settings::Colours::Famicom, crate::settings::Style::Barlow, crate::settings::TextSize::Normal),
            (750, 560, crate::settings::Colours::Firefly, crate::settings::Style::Retro, crate::settings::TextSize::Large),
            (640, 480, crate::settings::Colours::Firefly, crate::settings::Style::Barlow, crate::settings::TextSize::Normal),
        ];

        for (w, h, colours, style, text_size) in configs {
            app.set_screen(w, h);
            app.settings.colours = colours;
            app.settings.style = style;
            app.settings.text_size = text_size;
            app.restyle();
            let tag = format!("{w}x{h} {colours:?} {style:?} {text_size:?}");
            let mut buf = vec![0u32; (w * h) as usize];

            // 1) Home moves across Continue, Recent, JustPlay, Search, Favourites, GBA, SNES and back.
            app.screen = Screen::Home;
            app.home_sel = 0;
            app.defer = false;
            assert!(app.paint_dirty(&mut Canvas::new(&mut buf, w, h), false).is_none());
            for step in 0..app.home_entries().len().saturating_sub(1) {
                assert!(app.key(Key::Right));
                check_step(&mut app, &mut buf, true, &format!("{tag} home right {step}"));
            }
            for step in 0..2 {
                assert!(app.key(Key::Left));
                check_step(&mut app, &mut buf, true, &format!("{tag} home left {step}"));
            }
            // Clock / battery-only tick on Home.
            app.battery = crate::battery::Battery::fixed(Some(crate::battery::Charge { percent: 12, charging: false }));
            check_step(&mut app, &mut buf, true, &format!("{tag} home battery tick"));
            app.battery = crate::battery::Battery::fixed(Some(crate::battery::Charge { percent: 100, charging: true }));
            check_step(&mut app, &mut buf, true, &format!("{tag} home battery charging tick"));

            // 2) GBA & SNES shelves: non-scroll moves, scroll moves, star/unstar, deferred scroll + arrival.
            for sys_idx in [0usize, 1usize] {
                app.screen = Screen::Shelf(Shelf::System(sys_idx));
                app.sel[slot(Shelf::System(sys_idx))] = 0;
                app.scroll[slot(Shelf::System(sys_idx))] = 0;
                app.defer = true;
                assert!(app.paint_dirty(&mut Canvas::new(&mut buf, w, h), false).is_none());
                for step in 0..16 {
                    assert!(app.key(Key::Right));
                    check_step(&mut app, &mut buf, true, &format!("{tag} shelf {sys_idx} defer right {step}"));
                }
                // Arrival frame after deferred scroll.
                app.defer = false;
                check_step(&mut app, &mut buf, true, &format!("{tag} shelf {sys_idx} arrival"));
                // Warm non-scroll & scroll moves back left.
                for step in 0..8 {
                    assert!(app.key(Key::Left));
                    check_step(&mut app, &mut buf, true, &format!("{tag} shelf {sys_idx} warm left {step}"));
                }
                // Star toggle updates header and hints cleanly.
                assert!(app.key(Key::Y));
                check_step(&mut app, &mut buf, false, &format!("{tag} shelf {sys_idx} star"));
                assert!(app.key(Key::Y));
                check_step(&mut app, &mut buf, false, &format!("{tag} shelf {sys_idx} unstar"));
            }

            // 3) Search picker moves and list moves.
            app.screen = Screen::Search;
            app.search = SearchState { query: "a".into(), key: 0, in_list: false, system: None };
            app.remake();
            assert!(app.paint_dirty(&mut Canvas::new(&mut buf, w, h), false).is_none());
            for step in 0..5 {
                assert!(app.key(Key::Right));
                check_step(&mut app, &mut buf, true, &format!("{tag} search picker right {step}"));
            }
            assert!(app.key(Key::Down));
            check_step(&mut app, &mut buf, true, &format!("{tag} search picker down"));

            // 4) Settings hub + category non-scroll and scroll moves.
            app.screen = Screen::SettingsHub(0);
            app.settings_scroll = 0;
            assert!(app.paint_dirty(&mut Canvas::new(&mut buf, w, h), false).is_none());
            for step in 0..crate::settings::categories(app.has()).len() {
                assert!(app.key(Key::Down));
                check_step(&mut app, &mut buf, true, &format!("{tag} settings hub down {step}"));
            }
            app.screen = Screen::Settings(crate::settings::Category::Games, 0);
            app.settings_scroll = 0;
            assert!(app.paint_dirty(&mut Canvas::new(&mut buf, w, h), false).is_none());
            let n_rows = crate::settings::category_rows(crate::settings::Category::Games, app.has()).len();
            for step in 0..n_rows.min(10) {
                assert!(app.key(Key::Down));
                let cur_r = match app.screen {
                    Screen::Settings(_, r) => r,
                    _ => 0,
                };
                let rows = crate::settings::category_rows(crate::settings::Category::Games, app.has());
                let prev_r = (cur_r + n_rows - 1) % n_rows;
                let expect_inc = app.settings_row_hint_kind(rows[prev_r]) == app.settings_row_hint_kind(rows[cur_r]);
                check_step(&mut app, &mut buf, expect_inc, &format!("{tag} settings down {step}"));
            }
            app.battery = crate::battery::Battery::fixed(Some(crate::battery::Charge { percent: 63, charging: false }));
            check_step(&mut app, &mut buf, true, &format!("{tag} settings battery tick"));
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Scrolling a shelf with `defer = true` (held button) decodes zero cover or spine PNGs from disk; once the
    /// button pauses (`defer = false`), the real covers and spine photos arrive cleanly.
    #[test]
    fn deferred_shelf_scroll_decodes_zero_covers_and_resolves_on_arrival() {
        let d = temp("defer-spines");
        let names: Vec<String> = (0..25).map(|i| format!("Game {i:02}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let systems = gba_card(&d, &refs);
        for (i, n) in names.iter().enumerate() {
            solid_png(&d.join(format!("Roms/GBA/Imgs/{n}.png")), 128, 128, [(i * 10) as u8, 80, 160]);
            if i % 3 == 0 {
                solid_png(&d.join(format!("Roms/GBA/spines/{n}.png")), 32, 320, [200, (i * 10) as u8, 40]);
            }
        }
        let mut app = App::new(systems, &d.join("data"));
        app.defer = true;
        to_system(&mut app, 0);
        app.key(Key::A);
        let mut buf = vec![0u32; (W * H) as usize];
        let _ = app.paint_dirty(&mut Canvas::new(&mut buf, W, H), false);
        assert_eq!(app.art.decoded, 0, "first deferred shelf frame decodes zero covers");
        assert_eq!(app.art.photos, 0, "first deferred shelf frame decodes zero spine photos");
        assert!(app.pending, "deferred frame marks pending");
        for _ in 0..20 {
            app.key(Key::Right);
            let _ = app.paint_dirty(&mut Canvas::new(&mut buf, W, H), true);
        }
        assert_eq!(app.art.decoded, 0, "20 deferred scroll steps decode zero covers");
        assert_eq!(app.art.photos, 0, "20 deferred scroll steps decode zero spine photos");
        assert!(app.pending);
        // Arrival: covers and real spine photos decode and match a clean full render pixel for pixel.
        app.defer = false;
        let _ = app.paint_dirty(&mut Canvas::new(&mut buf, W, H), true);
        assert!(!app.pending);
        assert!(app.art.decoded > 0, "arrival decoded cover art");
        assert!(app.art.photos > 0, "arrival decoded real spine photos");
        let mut full = vec![0u32; (W * H) as usize];
        app.paint(&mut Canvas::new(&mut full, W, H));
        assert!(buf == full, "arrival frame matches full render pixel for pixel");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn neighbor_cover_preload_hits_cache_with_zero_sync_decodes_on_step() {
        let d = temp("preload-neighbors");
        let names = ["Alpha", "Beta", "Gamma", "Delta", "Epsilon", "Zeta"];
        let systems = gba_card(&d, &names);
        for (i, n) in names.iter().enumerate() {
            solid_png(&d.join(format!("Roms/GBA/Imgs/{n}.png")), 160, 160, [(30 + i * 35) as u8, 110, (220 - i * 25) as u8]);
        }
        let mut app = App::new(systems, &d.join("data"));
        to_system(&mut app, 0);
        app.key(Key::A);
        let mut buf = vec![0u32; (W * H) as usize];
        // Initial paint on game 0 (not deferred) resolves game 0 and visible spines.
        app.defer = false;
        let _ = app.paint_dirty(&mut Canvas::new(&mut buf, W, H), false);
        assert!(!app.pending);

        // Schedule ±3 neighbor preload and wait for the background worker to finish.
        app.schedule_preload();
        app.preload.settle(5000);
        assert!(app.drain_preload(), "background worker produced preloaded neighbors");
        assert!(!app.preload.busy(), "preloader goes idle after draining so zero-polling sleep is preserved");

        // Stepping to the next 3 games with defer=true hits cache on Frame 1 with zero sync cover decodes.
        let decoded_before = app.art.decoded;
        app.defer = true;
        for step in 1..=3 {
            app.key(Key::Right);
            let _ = app.paint_dirty(&mut Canvas::new(&mut buf, W, H), true);
            assert!(!app.pending, "step {step} painted real preloaded cover on frame 1 without deferring");
            assert_eq!(app.art.decoded, decoded_before, "step {step} performed zero synchronous cover decodes");
            let mut reference = vec![0u32; (W * H) as usize];
            app.defer = false;
            app.paint(&mut Canvas::new(&mut reference, W, H));
            assert!(buf == reference, "step {step} preloaded frame matches fresh render pixel for pixel");
            app.defer = true;
            // Restore last_snap for incremental stepping.
            let _ = app.paint_dirty(&mut Canvas::new(&mut buf, W, H), false);
        }
        app.preload.stop();
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn eject_clock_starts_after_first_frame_presented_and_runs_full_duration() {
        let d = temp("eject-clock");
        let systems = gba_card(&d, &["Chrono", "Metroid", "Zelda"]);
        solid_png(&d.join("Roms/GBA/Imgs/Metroid.png"), 180, 180, [40, 160, 210]);
        let mut app = App::new(systems, &d.join("data"));
        let rom = d.join("Roms/GBA/Metroid.gba");
        app.eject_to("gba", &rom).expect("game on shelf");
        app.defer = true;
        // Real wall clock (no pinned test clock).
        app.clock = None;
        let mut buf = vec![0u32; (W * H) as usize];
        app.paint(&mut Canvas::new(&mut buf, W, H));
        assert_eq!(app.eject_frames, 1);
        assert!(app.eject_backdrop.is_none(), "frame 1 skips building the shelf backdrop over pure black so it lands immediately");

        // Simulate 120 ms of startup/handover latency before Frame 1 actually appears on /dev/fb0.
        std::thread::sleep(std::time::Duration::from_millis(120));
        app.mark_eject_presented();
        let elapsed_after_present = app.eject_elapsed();
        assert!(
            elapsed_after_present < std::time::Duration::from_millis(50),
            "startup/present delay must not eat eject duration (elapsed {:?})",
            elapsed_after_present
        );
        assert!(app.step(), "eject keeps running smoothly after frame 1 is presented");
        assert!(matches!(app.screen, Screen::Eject(_)));
        app.preload.stop();
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn eject_frame_one_skips_shelf_spines_and_case_knows_then_builds_backdrop_at_eject_out() {
        let d = temp("eject-fast-f1");
        let names = ["Alpha", "Beta", "Gamma", "Delta", "Epsilon", "Zeta", "Eta", "Theta", "Iota", "Kappa", "Lambda", "Mu"];
        let systems = gba_card(&d, &names);
        for n in &names {
            solid_png(&d.join(format!("Roms/GBA/Imgs/{n}.png")), 180, 180, [40, 160, 210]);
            solid_png(&d.join(format!("Roms/GBA/spines/{n}.png")), 40, 240, [180, 90, 40]);
        }
        let mut app = App::on_card(systems, &d.join("data"), Some(&d));
        app.defer = true;
        app.knows_delay = std::time::Duration::from_millis(180);
        let rom = d.join("Roms/GBA/Delta.gba");
        app.eject_to("gba", &rom).expect("game on shelf");

        // Frame 1 (t = 0, pure black behind rising case): only the rising cover is decoded; zero spines and zero case_knows.
        app.clock = Some(std::time::Duration::ZERO);
        let mut buf = vec![0u32; (W * H) as usize];
        app.paint(&mut Canvas::new(&mut buf, W, H));
        assert_eq!(app.eject_frames, 1);
        assert!(app.eject_backdrop.is_none(), "backdrop must not be built synchronously on frame 1");
        assert_eq!(app.art.photos, 0, "frame 1 must decode zero spine photos on the main thread");
        assert_eq!(app.knows.as_ref().unwrap().asked_count(), 0, "case_knows must not run on eject frame 1");

        // Let Core 1 warm spines during rising phase, then cross EJECT_OUT: backdrop builds cleanly, still zero case_knows.
        app.preload.settle(2000);
        app.clock = Some(EJECT_OUT + std::time::Duration::from_millis(20));
        app.paint(&mut Canvas::new(&mut buf, W, H));
        assert!(app.eject_backdrop.is_some(), "shelf backdrop is assembled when crossing EJECT_OUT");
        assert_eq!(app.knows.as_ref().unwrap().asked_count(), 0, "case_knows must not run while eject is active");

        // Once eject finishes, shelf takes over and arms the debounced case_knows timer.
        app.clock = Some(EJECT + std::time::Duration::from_millis(20));
        assert!(!app.step());
        assert!(matches!(app.screen, Screen::Shelf(_)));
        assert!(app.knows_due().is_some(), "case_knows timer is armed after eject completes");
        app.preload.stop();
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn scrolling_shelf_debounces_case_knows_until_standstill() {
        let d = temp("knows-debounce");
        let names = ["Game 01", "Game 02", "Game 03", "Game 04", "Game 05", "Game 06", "Game 07", "Game 08", "Game 09", "Game 10"];
        let systems = gba_card(&d, &names);
        let mut app = App::on_card(systems, &d.join("data"), Some(&d));
        app.defer = true;
        app.knows_delay = std::time::Duration::from_millis(180);
        to_system(&mut app, 0);
        app.key(Key::A);
        let mut buf = vec![0u32; (W * H) as usize];
        let _ = app.paint_dirty(&mut Canvas::new(&mut buf, W, H), false);

        // Rapidly scroll across 8 preloaded games (`pending == false` on frame 1): zero case_knows dispatches during scroll.
        for _ in 0..8 {
            app.schedule_preload();
            app.preload.settle(2000);
            app.drain_preload();
            assert!(app.key(Key::Right));
            let _ = app.paint_dirty(&mut Canvas::new(&mut buf, W, H), true);
            assert!(!app.pending, "preloaded step renders on frame 1 without deferring");
            assert_eq!(app.knows.as_ref().unwrap().asked_count(), 0, "case_knows must not dispatch mid-scroll");
        }
        assert!(app.knows_due().is_some(), "settle timer stays armed while resting on the final game");

        // Once standstill exceeds knows_delay, exactly one lookup fires for the resting game.
        app.tick_knows(std::time::Instant::now() + std::time::Duration::from_millis(250));
        assert_eq!(app.knows.as_ref().unwrap().asked_count(), 1, "only the resting game is queried after standstill");
        assert!(app.knows_due().is_none());
        app.knows.as_ref().unwrap().settle(2000);
        app.preload.stop();
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn insert_from_shelf_dispatches_no_case_knows_and_skips_cover_double_decode() {
        let d = temp("insert-no-knows");
        let systems = gba_card(&d, &["Advance Wars"]);
        solid_png(&d.join("Roms/GBA/Imgs/Advance Wars.png"), 200, 200, [210, 60, 40]);
        let mut app = App::on_card(systems, &d.join("data"), Some(&d));
        app.settings.sealed = false;
        app.defer = true;
        app.knows_delay = std::time::Duration::from_millis(180);
        to_system(&mut app, 0);
        app.key(Key::A);
        let _ = painted(&mut app);
        assert_eq!(app.knows.as_ref().unwrap().asked_count(), 0);
        let decoded_before = app.art.decoded;
        app.key(Key::A);
        assert!(matches!(app.screen, Screen::Insert(_)));
        app.clock = Some(std::time::Duration::ZERO);
        let _ = painted(&mut app);
        assert_eq!(app.knows.as_ref().unwrap().asked_count(), 0, "pressing A for Insert must never start a case_knows read");
        assert_eq!(app.art.decoded - decoded_before, 1);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn insert_decodes_cover_png_only_once_on_a_press() {
        let d = temp("insert-single-decode");
        let systems = gba_card(&d, &["Advance Wars"]);
        solid_png(&d.join("Roms/GBA/Imgs/Advance Wars.png"), 200, 200, [210, 60, 40]);
        let mut app = App::new(systems, &d.join("data"));
        app.settings.sealed = false;
        to_system(&mut app, 0);
        app.key(Key::A);
        let _ = painted(&mut app);
        let decoded_before_start = app.art.decoded;
        app.key(Key::A);
        assert!(matches!(app.screen, Screen::Insert(_)));
        app.clock = Some(std::time::Duration::ZERO);
        let _ = painted(&mut app);
        assert_eq!(
            app.art.decoded - decoded_before_start,
            1,
            "pressing A decodes the cover PNG once (shared by card front and cartridge label), not twice"
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn retail_case_back_renders_meta_and_screenshot_and_drops_cache_on_exit() {
        let d = temp("retail-back");
        let data = d.join("data");
        let gba = d.join("Roms/GBA/Golden Sun (USA).gba");
        let snes = d.join("Roms/SNES/Chrono Trigger (USA).sfc");
        for p in [&gba, &snes] {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"rom").unwrap();
        }
        let sys_gba = System { name: "gba".into(), fullname: "Game Boy Advance".into(), emulator: None, core: None, emulators: Vec::new(), parts: Vec::new(), games: vec![Game { name: "Golden Sun".into(), path: gba.clone() }] };
        let sys_snes = System { name: "snes".into(), fullname: "Super Nintendo".into(), emulator: None, core: None, emulators: Vec::new(), parts: Vec::new(), games: vec![Game { name: "Chrono Trigger".into(), path: snes.clone() }] };

        for (sys, rom, year, dev, syn) in [
            ("gba", &gba, 2001u16, "Camelot", "Master Psynergy and explore Weyard to stop the lighting of the Elemental Lighthouses."),
            ("snes", &snes, 1995u16, "Square", "Journey across eras from prehistory to the end of time to prevent a global catastrophe."),
        ] {
            pocket_ui::screenscraper_facts::save(
                &data,
                sys,
                rom,
                &pocket_ui::screenscraper_facts::Facts {
                    synopsis: vec![("en".into(), syn.into())],
                    genre: vec![("en".into(), "RPG".into())],
                    players: "1".into(),
                    developer: dev.into(),
                    publisher: dev.into(),
                    released: vec![("us".into(), year)],
                    rating: Some(19),
                },
            );
            solid_png(&crate::meta::shot_path(&data, sys, rom), 240, 160, [20, 210, 60]);
        }

        let mut app = App::new(vec![sys_gba, sys_snes], &data);
        app.settings.sealed = false;

        for sys_idx in [0usize, 1usize] {
            app.screen = Screen::Shelf(Shelf::System(sys_idx));
            let _ = painted(&mut app);
            assert!(app.back_cache.is_none(), "browsing shelf keeps 0 bytes in back_cache");

            app.key(Key::X);
            assert_eq!(app.screen, Screen::Card(Shelf::System(sys_idx)));
            let _ = painted(&mut app);
            assert!(app.back_cache.is_none(), "game card keeps 0 bytes in back_cache");

            app.key(Key::X);
            turn_done(&mut app);
            assert_eq!(app.screen, Screen::Back(Shelf::System(sys_idx), 2));
            let _ = painted(&mut app);
            let back = app.back_cache.as_ref().expect("back rendered on demand").1.clone();
            let green_px = back
                .px
                .iter()
                .filter(|&&px| {
                    let (r, g, b) = ((px >> 16) & 255, (px >> 8) & 255, px & 255);
                    g > 180 && r < 60 && b < 100
                })
                .count();
            assert!(green_px > 2000, "system {sys_idx}: framed in-game screenshot must appear on retail case back (green_px={green_px})");

            app.key(Key::X);
            assert_eq!(app.screen, Screen::Back(Shelf::System(sys_idx), 1), "X on the back turns the case to its front");
            turn_done(&mut app);
            assert_eq!(app.screen, Screen::Card(Shelf::System(sys_idx)));
            assert!(app.back_cache.is_none(), "back on the front drops back_cache at once");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn real_box_back_renders_fullscreen_centered_and_drops_on_exit_with_fallback_when_missing() {
        let d = temp("real-box-back");
        let data = d.join("data");
        let with_back = d.join("Roms/SNES/Chrono Trigger (USA).sfc");
        let copied_back = d.join("Roms/GBA/Golden Sun (USA).gba");
        let fallback_rom = d.join("Roms/GBA/Advance Wars (USA).gba");
        for p in [&with_back, &copied_back, &fallback_rom] {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"rom").unwrap();
        }
        // Distinct bright cyan scan in <data>/backs/ for SNES, bright magenta in <data>/screenscraper/backs/ for GBA,
        // and only a fallback green screenshot + facts for Advance Wars.
        solid_png(&crate::meta::back_path(&data, "snes", &with_back), 400, 286, [25, 220, 235]);
        solid_png(&data.join("screenscraper/backs/gba/Golden Sun (USA).png"), 360, 480, [225, 40, 210]);
        solid_png(&crate::meta::shot_path(&data, "gba", &fallback_rom), 240, 160, [20, 210, 60]);
        pocket_ui::screenscraper_facts::save(
            &data,
            "gba",
            &fallback_rom,
            &pocket_ui::screenscraper_facts::Facts {
                synopsis: vec![("en".into(), "Command armies across tactical maps.".into())],
                genre: vec![("en".into(), "Strategy".into())],
                players: "1-4".into(),
                developer: "Intelligent Systems".into(),
                publisher: "Nintendo".into(),
                released: vec![("us".into(), 2001)],
                rating: Some(18),
            },
        );

        let sys_snes = System {
            name: "snes".into(),
            fullname: "Super Nintendo".into(),
            emulator: None,
            core: None,
            emulators: Vec::new(),
            parts: Vec::new(),
            games: vec![Game { name: "Chrono Trigger".into(), path: with_back.clone() }],
        };
        let sys_gba = System {
            name: "gba".into(),
            fullname: "Game Boy Advance".into(),
            emulator: None,
            core: None,
            emulators: Vec::new(),
            parts: Vec::new(),
            games: vec![
                Game { name: "Advance Wars".into(), path: fallback_rom.clone() },
                Game { name: "Golden Sun".into(), path: copied_back.clone() },
            ],
        };

        let mut app = App::new(vec![sys_snes, sys_gba], &data);
        app.settings.sealed = false;

        // 1. SNES game with real box-2D-back renders full-screen centered without text overlay (tested at 750x560 and 640x480).
        for (sw, sh) in [(W, H), (640, 480)] {
            app.set_screen(sw, sh);
            app.screen = Screen::Shelf(Shelf::System(0));
            let _ = painted(&mut app);
            assert!(app.back_cache.is_none(), "shelf keeps 0 bytes in back_cache");

            app.key(Key::X);
            let _ = painted(&mut app);
            assert!(app.back_cache.is_none(), "card front keeps 0 bytes in back_cache");

            app.key(Key::X);
            turn_done(&mut app);
            assert_eq!(app.screen, Screen::Back(Shelf::System(0), 2));
            let frame = painted(&mut app);
            let (key, back) = app.back_cache.as_ref().expect("real back loaded on demand");
            assert!(key.back_art.is_some(), "real back path must be used");
            assert!(back.h > app.s(360), "real back must fill vertical frame above hint bar ({}x{})", back.w, back.h);
            assert!(back.w > app.s(450), "wide SNES back must fill screen horizontally ({}x{})", back.w, back.h);

            // Center of screen must contain pure cyan scan pixels (no card text overlaid on top).
            let cx = sw as usize / 2;
            let cy = sh as usize / 2;
            let center_px = frame[cy * sw as usize + cx];
            let (r, g, b) = ((center_px >> 16) & 255, (center_px >> 8) & 255, center_px & 255);
            assert!(g > 190 && b > 200 && r < 60, "expected cyan scan at center ({sw}x{sh}), got rgb({r},{g},{b})");

            // Leaving Back (X to Card or B to Shelf) drops back_cache immediately.
            app.key(Key::X);
            turn_done(&mut app);
            assert!(app.back_cache.is_none(), "returning to Card drops real back at the turn's end");
        }

        // 2. GBA game with scan in <data>/screenscraper/backs/ renders real back; sibling without scan uses fallback.
        app.set_screen(W, H);
        app.screen = Screen::Shelf(Shelf::System(1));
        app.sel[slot(Shelf::System(1))] = 1; // Golden Sun (has screenscraper/backs scan)
        app.key(Key::X);
        app.key(Key::X);
        turn_done(&mut app);
        let frame = painted(&mut app);
        assert!(app.back_cache.as_ref().unwrap().0.back_art.is_some());
        let center_px = frame[(H as usize / 2) * W as usize + (W as usize / 2)];
        let (r, g, b) = ((center_px >> 16) & 255, (center_px >> 8) & 255, center_px & 255);
        assert!(r > 190 && b > 180 && g < 80, "expected magenta scan at center, got rgb({r},{g},{b})");
        app.key(Key::B);
        assert_eq!(app.screen, Screen::Shelf(Shelf::System(1)));
        assert!(app.back_cache.is_none(), "pressing B from real back drops back_cache immediately");

        // Advance Wars (index 0): no box-2D-back -> exact fallback layout (green screenshot in left case).
        app.sel[slot(Shelf::System(1))] = 0;
        app.key(Key::X);
        app.key(Key::X);
        turn_done(&mut app);
        let _ = painted(&mut app);
        let (key, back) = app.back_cache.as_ref().expect("fallback back rendered");
        assert!(key.back_art.is_none(), "fallback must be used when no box-2D-back exists");
        let green_px = back
            .px
            .iter()
            .filter(|&&px| {
                let (r, g, b) = ((px >> 16) & 255, (px >> 8) & 255, px & 255);
                g > 180 && r < 60 && b < 100
            })
            .count();
        assert!(green_px > 2000, "fallback must keep framed screenshot (green_px={green_px})");

        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn wooden_shelf_board_has_grain_bevel_and_adapts_to_all_palettes() {
        let d = temp("wood-board");
        let mut app = App::new(gba_card(&d, &["Golden Sun (USA)"]), &d.join("data"));
        let mut means = Vec::new();
        for colours in crate::settings::Colours::ALL {
            app.settings.colours = colours;
            app.remake();
            let buf = painted(&mut app);
            let y0 = app.board_y();
            let x0 = app.s(LEFT);
            let x1 = app.w - app.s(LEFT);
            let top_row: Vec<u32> = (x0..x1).map(|x| buf[(y0 * app.w + x) as usize]).collect();
            let mid_row: Vec<u32> = (x0..x1).map(|x| buf[((y0 + 5) * app.w + x) as usize]).collect();
            let unique_mid: std::collections::HashSet<u32> = mid_row.iter().copied().collect();
            assert!(unique_mid.len() >= 8, "{colours:?}: wooden board must have grain variation (got {} unique colours)", unique_mid.len());
            let luma = |px: u32| ((px >> 16) & 255) * 30 + ((px >> 8) & 255) * 59 + (px & 255) * 11;
            let top_mean = top_row.iter().map(|&p| luma(p) as u64).sum::<u64>() / top_row.len() as u64;
            let mid_mean = mid_row.iter().map(|&p| luma(p) as u64).sum::<u64>() / mid_row.len() as u64;
            assert!(top_mean > mid_mean, "{colours:?}: sunlit bevel ({top_mean}) must be brighter than plank body ({mid_mean})");
            means.push((colours, mid_mean));
        }
        let cocoa_luma = means.iter().find(|(c, _)| *c == crate::settings::Colours::Cocoa).unwrap().1;
        let light_luma = means.iter().find(|(c, _)| *c == crate::settings::Colours::Light).unwrap().1;
        assert!(light_luma > cocoa_luma * 2, "Light oak ({light_luma}) must be clearly brighter than Cocoa walnut ({cocoa_luma})");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The Retro windows and the focus read in every colours choice: a window's rim stands out at 3:1 (WCAG's non-text
    /// contrast) from both the window and the page on all four sides, the selected row's chip at 3:1 from the window
    /// (scanlines included) it sits in, the letters beside it at 4.5:1 on that window, and both letter colours written on
    /// the chip (`ink`, and `label_dust` for a row's second line) at 4.5:1. The keys are lit along the top and have a
    /// darker lip underneath.
    #[test]
    fn retro_windows_and_the_focus_read_against_the_window_and_the_page() {
        use pocket_ui::palette::contrast;
        let mut faults = Vec::new();
        for colours in crate::settings::Colours::ALL {
            let p = colours.palette();
            for u in [2, 3] {
                let (w, h) = (360, 220);
                let mut px = vec![p.void; (w * h) as usize];
                let mut c = Canvas::new(&mut px, w as u32, h as u32);
                crate::parity::chrome_panel(&mut c, 8, 8, 316, 176, 8, u, &p, true);
                crate::parity::chrome_select(&mut c, 24, 72, 284, 56, 6, u, p.chip, p.ink, true, true);
                crate::parity::chrome_keycap(&mut c, 40, 148, 60, 24, 3, u, p.chip, true);
                let tag = format!("{colours:?} u={u}");
                for (side, x, y) in [("left", 8, 96), ("right", 8 + 315, 96), ("top", 168, 8), ("bottom", 168, 8 + 175)] {
                    let edge = c.get(x, y);
                    for (on, bg) in [("window", p.pill), ("page", p.void)] {
                        if contrast(edge, bg) < 3.0 {
                            faults.push(format!("{tag}: the window's {side} rim {edge:06x} on the {on} {bg:06x}: {:.2}:1", contrast(edge, bg)));
                        }
                    }
                }
                let focus = c.get(166, 100);
                assert_eq!(focus, p.chip, "{tag}: the focus's face");
                for y in 24..64 {
                    let ground = c.get(166, y);
                    if contrast(focus, ground) < 3.0 {
                        faults.push(format!("{tag}: the focus {focus:06x} on the window {ground:06x} at y {y}: {:.2}:1", contrast(focus, ground)));
                    }
                    for (what, ink) in [("text", p.text), ("dust", p.dust)] {
                        if contrast(ink, ground) < 4.5 {
                            faults.push(format!("{tag}: {what} on the window {ground:06x} at y {y}: {:.2}:1", contrast(ink, ground)));
                        }
                    }
                }
                for (what, ink) in [("ink", p.ink), ("label dust", p.label_dust)] {
                    if contrast(ink, focus) < 4.5 {
                        faults.push(format!("{tag}: {what} on the focus: {:.2}:1", contrast(ink, focus)));
                    }
                }
                let (lit, face, lip) = (c.get(70, 148), c.get(70, 160), c.get(70, 148 + 23));
                assert!(pocket_ui::palette::luminance(lit) > pocket_ui::palette::luminance(face), "{tag}: the key is lit along its top");
                assert!(pocket_ui::palette::luminance(lip) < pocket_ui::palette::luminance(face), "{tag}: the key has a darker lip");
            }
        }
        assert!(faults.is_empty(), "{}", faults.join("\n"));
    }

    /// In Retro the selected Settings row's pixel cursor points at the row's name: it sits on the name's line (centred
    /// on its first capital within a Retro pixel, also when the row has no second line and in Large) and leaves a gap
    /// before the name's first letter, on the hub and on a section's page, at both screens.
    #[test]
    fn the_settings_cursor_sits_beside_the_name_on_its_line() {
        use crate::settings::{Category, TextSize};
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("settings-cursor");
        let mut app = App::new(gba_card(&d, &["Advance Wars"]), &d.join("data"));
        app.settings.style = crate::settings::Style::Retro;
        for (w, h) in [(W, H), (640, 480)] {
            app.set_screen(w, h);
            for size in [TextSize::Normal, TextSize::Large] {
                app.settings.text_size = size;
                app.restyle();
                for screen in [Screen::SettingsHub(0), Screen::Settings(Category::Look, 0), Screen::Settings(Category::Look, 1)] {
                    app.settings_scroll = 0;
                    app.screen = screen;
                    let buf = painted_at(&mut app);
                    let tag = format!("{w}x{h} {size:?} {screen:?}");
                    let ink = app.pal().ink;
                    let (aw, l) = (app.w, app.s(LEFT));
                    // The selected bar: the rows where the chip's colour reaches the middle of the page.
                    let bar: Vec<i32> = (0..app.h).filter(|&y| buf[(y * aw + aw / 2) as usize] == app.pal().chip).collect();
                    assert!(!bar.is_empty(), "{tag}: a selected row");
                    let (top, bottom) = (bar[0] - app.s(4), *bar.last().unwrap() + app.s(4));
                    let rows_with = |x0: i32, x1: i32| (top..bottom).filter(|&y| (x0..x1).any(|x| buf[(y * aw + x) as usize] == ink)).collect::<Vec<i32>>();
                    let name_x = l + app.s(6);
                    let cursor = rows_with(l - app.s(8), name_x);
                    // The name's first letter, a capital: its rows are the capitals' height.
                    let name = rows_with(name_x, name_x + app.s(12));
                    assert!(!cursor.is_empty() && !name.is_empty(), "{tag}: a cursor and a name");
                    let mid = |r: &[i32]| (r[0] + r[r.len() - 1]) / 2;
                    assert!((mid(&cursor) - mid(&name)).abs() <= app.retro_u(), "{tag}: cursor rows {}..{} beside name rows {}..{}", cursor[0], cursor[cursor.len() - 1], name[0], name[name.len() - 1]);
                    let cursor_right = (l - app.s(8)..name_x).filter(|&x| (top..bottom).any(|y| buf[(y * aw + x) as usize] == ink)).max().unwrap();
                    let name_left = (name_x..name_x + app.s(60)).find(|&x| (top..bottom).any(|y| buf[(y * aw + x) as usize] == ink)).unwrap();
                    assert!(name_left - cursor_right > 2, "{tag}: a gap between the cursor ({cursor_right}) and the name ({name_left})");
                }
            }
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The companion lies asleep on Home's board after the books, at the board's right end, in whole pixels, on both
    /// screens, both letters and sizes, Cocoa and Firefly: with Off the same picture shows nothing there and nothing
    /// else on the screen changes. A card whose books fill the board leaves the pet out and every book as it was.
    #[test]
    fn the_companion_naps_on_homes_board_after_the_books_and_never_over_one() {
        use crate::companion::Pet;
        use crate::settings::{Colours, Style, TextSize};
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("companion");
        let mut app = App::new(gba_card(&d, &["Advance Wars", "Golden Sun"]), &d.join("data"));
        app.remake();
        app.screen = Screen::Home;
        for (w, h) in [(W, H), (640, 480)] {
            app.set_screen(w, h);
            for (style, size, colours) in [(Style::Retro, TextSize::Normal, Colours::Cocoa), (Style::Barlow, TextSize::Large, Colours::Firefly), (Style::Retro, TextSize::Large, Colours::Firefly), (Style::Barlow, TextSize::Normal, Colours::Cocoa)] {
                app.settings.style = style;
                app.settings.text_size = size;
                app.settings.colours = colours;
                app.restyle();
                let tag = format!("{w}x{h} {style:?} {size:?} {colours:?}");
                app.settings.companion = Pet::Off;
                app.companion_pic = None;
                let off = painted_at(&mut app);
                let books_end = app.laid_spines.iter().map(|&(x, _, sw, _)| x + sw).max().unwrap();
                for pet in [Pet::Cat, Pet::JackRussell, Pet::Maltese] {
                    app.settings.companion = pet;
                    let on = painted_at(&mut app);
                    let k = crate::companion::scale_for(app.h);
                    let pic = crate::companion::picture(pet, k).unwrap();
                    let (px, py) = (app.w - app.s(LEFT) - pic.w, app.board_y() - pic.h);
                    assert!(px > books_end + app.s(8), "{tag} {pet:?}: after the books");
                    let mut changed = 0;
                    for y in 0..app.h {
                        for x in 0..app.w {
                            let i = (y * app.w + x) as usize;
                            let inside = (px..px + pic.w).contains(&x) && (py..py + pic.h).contains(&y);
                            if !inside {
                                assert_eq!(on[i], off[i], "{tag} {pet:?}: ({x}, {y}) outside the pet changed");
                                continue;
                            }
                            let want = pic.px[((y - py) * pic.w + (x - px)) as usize];
                            if want >> 24 == 0xff {
                                assert_eq!(on[i] & 0xffffff, want & 0xffffff, "{tag} {pet:?}: ({x}, {y}) is not the picture's pixel");
                                changed += (on[i] != off[i]) as usize;
                            } else {
                                assert_eq!(on[i], off[i], "{tag} {pet:?}: ({x}, {y}) see-through, the wall stays");
                            }
                        }
                    }
                    assert!(changed > (pic.w * pic.h / 3) as usize, "{tag} {pet:?}: the pet shows ({changed} pixels)");
                }
            }
        }
        // A card whose books fill the board: no pet, every book as with Off.
        let names: Vec<String> = (0..20).map(|i| format!("sys{i}")).collect();
        let mut systems = Vec::new();
        for n in &names {
            let mut s = gba_card(&d.join(n), &["Game"]).remove(0);
            s.name = if systems.is_empty() { "gba".into() } else { n.clone() };
            systems.push(s);
        }
        let mut full = App::new(systems, &d.join("data-full"));
        full.remake();
        full.screen = Screen::Home;
        for (w, h) in [(W, H), (640, 480)] {
            full.set_screen(w, h);
            full.settings.companion = Pet::Off;
            full.companion_pic = None;
            let off = painted_at(&mut full);
            full.settings.companion = Pet::Maltese;
            assert_eq!(painted_at(&mut full), off, "{w}x{h}: a full board keeps its books, the pet has no place");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Firefly's evening shows on the wall behind Home and the shelves, at both screens, in both letters and sizes: dusk
    /// and the far ridge in the open part of the shelf row, fireflies there, the lake under the board. The header's
    /// letters stay on the plain page (no firefly or dusk under them), every letter colour reads at 4.5:1 on every row
    /// of the dusk, and the other screens and the other colours keep their plain page.
    #[test]
    fn firefly_paints_an_evening_wall_behind_home_and_the_shelves_and_keeps_every_letter_readable() {
        use crate::settings::{Colours, Style, TextSize};
        use pocket_ui::palette::contrast;
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("firefly-wall");
        let mut app = App::new(gba_card(&d, &["Advance Wars", "Golden Sun", "Metroid Fusion"]), &d.join("data"));
        app.remake();
        for (w, h) in [(W, H), (640, 480)] {
            app.set_screen(w, h);
            for style in [Style::Retro, Style::Barlow] {
                for size in [TextSize::Normal, TextSize::Large] {
                    app.settings.style = style;
                    app.settings.text_size = size;
                    app.restyle();
                    for screen in [Screen::Home, Screen::Shelf(Shelf::System(0))] {
                        let tag = format!("{w}x{h} {style:?} {size:?} {screen:?}");
                        app.screen = screen;
                        app.settings.colours = Colours::Cocoa;
                        let cocoa = app.pal();
                        assert!(wall_of(&app).iter().all(|&px| px == cocoa.void), "{tag}: Cocoa's wall is its page");
                        app.settings.colours = Colours::Firefly;
                        let p = app.pal();
                        let buf = painted_at(&mut app);
                        let wall = wall_of(&app);
                        let (aw, board) = (app.w, app.board_y());
                        let header = app.header_bottom;
                        assert!(header > 0 && header < board, "{tag}: a header was laid");
                        let under_header = (0..header).flat_map(|y| (0..aw).map(move |x| (x, y))).find(|&(x, y)| wall[(y * aw + x) as usize] != p.void);
                        assert_eq!(under_header, None, "{tag}: the header's letters sit on the plain page");
                        // The open part of the row, right of the last book or case, just above the board.
                        let open_x = app.laid_spines.iter().map(|&(x, _, sw, _)| x + sw).max().unwrap_or(0) + app.s(8);
                        let row = (board - app.s(150)..board).flat_map(|y| (open_x..aw - app.s(LEFT)).map(move |x| (x, y)));
                        let evening = row.clone().filter(|&(x, y)| buf[(y * aw + x) as usize] != p.void).count();
                        let fireflies = row.filter(|&(x, y)| buf[(y * aw + x) as usize] == crate::parity::SPARK).count();
                        if matches!(screen, Screen::Home) {
                            assert!(open_x < aw / 2, "{tag}: Home leaves an open part of the row ({open_x})");
                            assert!(fireflies as i32 >= 3 * app.retro_u() * app.retro_u(), "{tag}: fireflies over the open shelf ({fireflies} pixels)");
                        }
                        assert!(evening as i32 > (aw - app.s(LEFT) - open_x) * app.s(20), "{tag}: dusk and the ridge over the open shelf ({evening} pixels)");
                        let lake = buf[((board + app.s(24)) * aw + 2) as usize];
                        assert_ne!(lake, p.void, "{tag}: the lake under the board");
                    }
                }
            }
            // Every row of the dusk and the lake keeps every letter colour readable.
            let g = app.wall_at();
            let p = Colours::Firefly.palette();
            for y in 0..app.h {
                let ground = crate::parity::wall_row(&g, p.void, y);
                for (what, ink) in [("text", p.text), ("chalk", p.chalk), ("dust", p.dust), ("quiet", p.quiet), ("soft", p.soft), ("amber", p.amber)] {
                    assert!(contrast(ink, ground) >= 4.5, "{w}x{h}: {what} on the wall's row {y} ({ground:06x}): {:.2}:1", contrast(ink, ground));
                }
            }
            // Settings and the card keep the plain page.
            app.settings.colours = Colours::Firefly;
            for screen in [Screen::SettingsHub(0), Screen::Card(Shelf::System(0))] {
                app.screen = screen;
                assert!(wall_of(&app).iter().all(|&px| px == p.void), "{w}x{h} {screen:?}: the plain page");
            }
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn retro_chrome_uses_notched_pixel_frames_and_barlow_stays_smooth() {
        let d = temp("retro-chrome");
        let mut app = App::new(gba_card(&d, &["Advance Wars (USA)"]), &d.join("data"));
        app.screen = Screen::SettingsHub(0);
        // Retro: notched corners leave exact corner pixels of the hint bar & selection row in `p.void`.
        app.settings.style = crate::settings::Style::Retro;
        app.restyle();
        let retro_buf = painted(&mut app);
        let p = app.pal();
        let (hx, hy) = (app.s(LEFT) - app.s(12), app.s(488));
        assert_eq!(retro_buf[(hy * app.w + hx) as usize], p.void, "Retro hint bar top-left notch must be void");
        assert_eq!(retro_buf[(hy * app.w + hx + app.retro_u()) as usize], crate::parity::frame_line(&p), "Retro hint bar top border must start after notch");

        // Barlow: smooth rounded corners differ from Retro pixel chrome and stay inside edges.
        app.settings.style = crate::settings::Style::Barlow;
        app.restyle();
        let barlow_buf = painted(&mut app);
        assert_ne!(retro_buf, barlow_buf, "Retro and Barlow chrome must paint distinct styles");
        assert!(edges_clear(&retro_buf, app.w, app.h, p.void).is_none(), "Retro outer edges clear");
        assert!(edges_clear(&barlow_buf, app.w, app.h, p.void).is_none(), "Barlow outer edges clear");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn lived_in_shelf_leans_and_spaces_deterministically_within_spine_budget() {
        let d = temp("lived-in");
        let names = [
            "Advance Wars (USA)",
            "Castlevania Aria of Sorrow (USA)",
            "Fire Emblem (USA)",
            "Golden Sun (USA)",
            "Kirby Nightmare in Dream Land (USA)",
            "Mario Kart Super Circuit (USA)",
            "Metroid Fusion (USA)",
            "Pokemon Emerald (USA)",
            "Wario Land 4 (USA)",
            "Zelda Minish Cap (USA)",
        ];
        let mut app = App::new(gba_card(&d, &names), &d.join("data"));
        app.screen = Screen::Shelf(Shelf::System(0));
        let straight = painted(&mut app);
        let straight_spines = app.laid_spines.clone();

        app.settings.lived_in = true;
        app.art.forget_made();
        app.remake();
        for (w, h) in [(W, H), (640, 480)] {
            app.set_screen(w, h);
            let lived = painted_at(&mut app);
            if (w, h) == (W, H) {
                assert_ne!(straight, lived, "Lived-in shelf must visibly alter spine poses and spacing");
                assert_ne!(straight_spines, app.laid_spines, "Lived-in shelf geometry must reflect leans and breathing gaps");
            }
            assert!(app.art.spines.bytes() <= crate::art::SPINE_BYTES, "Lived-in spines must stay inside SPINE_BYTES budget");
            assert!(edges_clear(&lived, app.w, app.h, app.pal().void).is_none(), "Lived-in shelf outer edges clear on {w}x{h}");
            // Selected spine stays upright at exact board height minus lift.
            let sel_rect = app.laid_spines[0];
            assert_eq!(sel_rect.1 + sel_rect.3, app.board_y() - app.s(LIFT), "selected spine lifts cleanly upright");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn console_page_cycles_hardware_colours_and_regional_looks_and_drops_preview_on_exit() {
        let _lock = crate::ENV_LOCK.lock().unwrap();
        let d = temp("console-page");
        let mut systems = Vec::new();
        systems.extend(card_of(&d, "gba", "GBA", "gba", &["Golden Sun (USA)"]));
        systems.extend(card_of(&d, "gbc", "GBC", "gbc", &["Tetris DX (World)"]));
        systems.extend(card_of(&d, "snes", "SFC", "sfc", &["Chrono Trigger (USA)"]));
        systems.extend(card_of(&d, "megadrive", "MD", "md", &["Sonic the Hedgehog (USA)"]));
        let mut app = App::new(systems, &d.join("data"));
        // Select GBA on Home and press X to open Console Details.
        let gba_pos = app.home_entries().iter().position(|e| *e == Shelf::System(0)).unwrap();
        app.home_sel = gba_pos;
        assert!(app.key(Key::X));
        assert_eq!(app.screen, Screen::Console(0));
        let orig_buf = painted(&mut app);
        assert!(app.console_preview.as_ref().and_then(|(_, _, p)| p.as_ref()).is_some(), "GBA hardware preview decoded on demand");

        // Cycle GBA -> Milky Blue -> Pink -> Arctic White -> GBA SP; each variant produces distinct rendered pixels.
        assert!(app.key(Key::Right));
        assert_eq!(app.settings.console_colours.get("gba").map(String::as_str), Some("milky"));
        let milky_buf = painted(&mut app);
        assert_ne!(orig_buf, milky_buf, "GBA Milky Blue preview must differ from Original");

        assert!(app.key(Key::Right));
        assert_eq!(app.settings.console_colours.get("gba").map(String::as_str), Some("pink"));
        assert!(app.key(Key::Right));
        assert_eq!(app.settings.console_colours.get("gba").map(String::as_str), Some("arctic"));
        let shell = crate::parity::console_preview("gba", 290, 190).unwrap();
        let (sw, sh) = (shell.w as usize, shell.h as usize);
        assert_ne!(shell.px[(sh / 2) * sw + sw / 2], 0, "the shell's middle is plastic");
        // No one-pixel column standing apart from the shell (it would show as a bright streak when enlarged).
        for x in 1..sw - 1 {
            let mut y = 0;
            while y < sh {
                if shell.px[y * sw + x] == 0 {
                    y += 1;
                    continue;
                }
                let start = y;
                let mut attached = false;
                while y < sh && shell.px[y * sw + x] != 0 {
                    attached |= shell.px[y * sw + x - 1] != 0 || shell.px[y * sw + x + 1] != 0;
                    y += 1;
                }
                assert!(attached, "detached column at {x},{start}");
            }
        }
        assert!(app.key(Key::Right));
        assert!(app.settings.gba_sp, "fifth step selects GBA SP");
        let sp_buf = painted(&mut app);
        assert_ne!(milky_buf, sp_buf, "GBA SP preview must differ from Advance");

        // R switches to GBC -> Dandelion, R to SNES -> SNES (US console) -> Super Famicom, R to Mega Drive -> Genesis.
        assert!(app.key(Key::R));
        assert_eq!(app.screen, Screen::Console(1));
        assert!(app.key(Key::Right));
        assert_eq!(app.settings.console_colours.get("gbc").map(String::as_str), Some("dandelion"));

        assert!(app.key(Key::R));
        assert_eq!(app.screen, Screen::Console(2));
        let snes_pal = painted(&mut app);
        assert!(app.key(Key::Right));
        assert_eq!(app.settings.console_names.get("snes").map(String::as_str), Some("snes-us"));
        let snes_us = painted(&mut app);
        assert_ne!(snes_pal, snes_us, "SNES (US console) preview must differ from PAL/JP SNES");
        assert!(app.key(Key::Right));
        assert_eq!(app.settings.console_names.get("snes").map(String::as_str), Some("sfc"));
        assert_eq!(app.systems[2].fullname, "Super Famicom");

        assert!(app.key(Key::R));
        assert_eq!(app.screen, Screen::Console(3));
        assert!(app.key(Key::Right));
        assert_eq!(app.systems[3].fullname, "Genesis");

        // Leaving Console page drops preview immediately (0 bytes persistent RAM on the shelf).
        assert!(app.key(Key::B));
        assert_eq!(app.screen, Screen::Home);
        assert!(app.console_preview.is_none(), "leaving Console page must drop preview sprite immediately");

        // Persisted settings restore cleanly on next start.
        let reloaded = Settings::load(&d.join("data"));
        assert!(reloaded.gba_sp);
        assert_eq!(reloaded.console_colours.get("gbc").map(String::as_str), Some("dandelion"));
        assert_eq!(reloaded.console_names.get("megadrive").map(String::as_str), Some("genesis"));
        // Reset global console looks so other tests start clean.
        crate::parity::apply_console_looks(&Settings::default());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn home_console_launch_plays_crt_warmup_and_handheld_has_no_tv_flash() {
        let _lock = crate::ENV_LOCK.lock().unwrap();
        crate::parity::apply_console_looks(&Settings::default());
        let d = temp("crt-tail");
        let mut systems = Vec::new();
        systems.extend(card_of(&d, "snes", "SFC", "sfc", &["Chrono Trigger (USA)"]));
        systems.extend(card_of(&d, "gba", "GBA", "gba", &["Advance Wars (USA)"]));
        let mut app = App::new(systems, &d.join("data"));
        app.settings.sealed = false;

        // 1. Home console (SNES): has CRT warm-up tail with bright non-black scanline pixels after fade_end.
        app.screen = Screen::Card(Shelf::System(0));
        let _ = painted(&mut app);
        app.clock = Some(std::time::Duration::ZERO);
        app.key(Key::A);
        let _ = painted(&mut app);
        let ins = app.insert.as_ref().expect("SNES insert started");
        assert!(ins.has_crt_tail(), "SNES (home console) must play CRT warm-up tail");
        let fade_end = ins.fade_end();
        assert!(!ins.done(fade_end + std::time::Duration::from_millis(40)), "SNES insert stays alive during CRT warm-up");
        app.clock = Some(fade_end + std::time::Duration::from_millis(50));
        let crt_frame = painted(&mut app);
        let lit_pixels = crt_frame.iter().filter(|&&px| (px & 0x00ff_ffff) != 0).count();
        assert!(lit_pixels > 50, "CRT warm-up must paint bright phosphor beam pixels (got {lit_pixels})");
        app.clock = Some(fade_end + std::time::Duration::from_millis(crate::parity::CRT_TAIL_MS + 20));
        assert!(!app.step(), "SNES insert finishes cleanly after CRT tail");

        // 2. Handheld (GBA): zero CRT tail: finishes immediately at fade_end with no TV flash.
        app.screen = Screen::Card(Shelf::System(1));
        let _ = painted(&mut app);
        app.clock = Some(std::time::Duration::ZERO);
        app.key(Key::A);
        let _ = painted(&mut app);
        let ins = app.insert.as_ref().expect("GBA insert started");
        assert!(!ins.has_crt_tail(), "GBA (handheld) must never play a CRT TV flash");
        let gba_end = ins.fade_end();
        assert!(ins.done(gba_end), "GBA launch completes immediately at fade_end");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The quick filter's pill on a system shelf keeps clear rows of its own colour over and under its label (below
    /// it the Retro key's bevel) and stays above the header's case, at 750x560 and 640x480, Retro and Barlow, Normal
    /// and Large: the pill grows with the letters.
    #[test]
    fn the_filter_pill_holds_its_label_with_room_at_every_size() {
        let _lock = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("filter-pill");
        let systems = card_of(&d, "gba", "GBA", "gba", &["Advance Wars (USA)", "Golden Sun (Europe)", "Metroid Fusion (USA, Europe)"]);
        let mut app = App::new(systems, &d.join("data"));
        for g in app.systems[0].games.clone() {
            app.favourites.toggle("gba", &g.name, &g.path);
        }
        app.remake();
        app.screen = Screen::Shelf(Shelf::System(0));
        assert!(app.key(Key::Down));
        assert_eq!(app.shelf_filter, crate::parity::ShelfFilter::Favourites);
        for (w, h) in [(W, H), (640, 480)] {
            app.set_screen(w, h);
            for style in [crate::settings::Style::Retro, crate::settings::Style::Barlow] {
                for size in [crate::settings::TextSize::Normal, crate::settings::TextSize::Large] {
                    app.settings.style = style;
                    app.settings.text_size = size;
                    app.restyle();
                    let tag = format!("{w}x{h} {style:?} {size:?}");
                    let buf = painted_at(&mut app);
                    let label = format!("{}: {} (3)", t("Filter"), t(app.shelf_filter.label()));
                    let ((x, y, pw, ph), _, _) = app.filter_pill(&label);
                    let bg = app.pal().select;
                    let bevel = if app.is_retro() { app.retro_u().max(2) } else { 0 };
                    // The Retro key's light along its top edge.
                    let lit = if app.is_retro() { (app.retro_u().max(2) / 2).max(1) } else { 0 };
                    let (pad, m) = (app.s(10), 2);
                    let off = |y0: i32, y1: i32| (y0..y1).flat_map(|yy| (x + pad..x + pw - pad).map(move |xx| (xx, yy))).filter(|&(xx, yy)| buf[(yy * w as i32 + xx) as usize] != bg).count();
                    assert_eq!(off(y + lit, y + lit + m), 0, "{tag}: the label reaches the pill's top ({ph} px high)");
                    assert_eq!(off(y + ph - bevel - m, y + ph - bevel), 0, "{tag}: the label reaches the pill's bottom ({ph} px high)");
                    assert!(off(y + m, y + ph - bevel - m) > 0, "{tag}: the label is in the pill");
                    assert!(y + ph < app.s(56), "{tag}: the pill ({}) stays above the header's case ({})", y + ph, app.s(56));
                }
            }
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn shelf_filters_l2_r2_switching_and_card_badges_fit_both_screens_fonts_and_sizes() {
        let _lock = crate::ENV_LOCK.lock().unwrap();
        crate::parity::apply_console_looks(&Settings::default());
        let d = temp("parity-layout-matrix");
        let mut systems = Vec::new();
        systems.extend(card_of(&d, "gba", "GBA", "gba", &["Advance Wars (USA)", "Golden Sun (Europe)", "Metroid Fusion (USA, Europe)"]));
        systems.extend(card_of(&d, "snes", "SFC", "sfc", &["Chrono Trigger (USA)", "Super Metroid (Japan)"]));
        let mut app = App::new(systems, &d.join("data"));
        // Star + complete Advance Wars so badges & filters have matches.
        let aw = app.systems[0].games[0].path.clone();
        app.favourites.toggle("gba", "Advance Wars", &aw);
        app.completed.toggle(&aw);
        app.remake();

        // L2/R2 switch between system shelves directly.
        app.screen = Screen::Shelf(Shelf::System(0));
        assert!(app.key(Key::R2));
        assert_eq!(app.screen, Screen::Shelf(Shelf::System(1)));
        assert!(app.key(Key::L2));
        assert_eq!(app.screen, Screen::Shelf(Shelf::System(0)));

        // Up/Down cycles quick shelf filters (All -> Favourites -> Completed -> Unplayed -> All).
        assert_eq!(app.shelf_filter, crate::parity::ShelfFilter::All);
        assert_eq!(app.items(Shelf::System(0)).len(), 3);
        assert!(app.key(Key::Down));
        assert_eq!(app.shelf_filter, crate::parity::ShelfFilter::Favourites);
        assert_eq!(app.items(Shelf::System(0)).len(), 1);
        assert!(app.key(Key::Down));
        assert_eq!(app.shelf_filter, crate::parity::ShelfFilter::Completed);
        assert_eq!(app.items(Shelf::System(0)).len(), 1);
        assert!(app.key(Key::B));
        assert_eq!(app.screen, Screen::Home);
        assert_eq!(app.shelf_filter, crate::parity::ShelfFilter::All, "leaving shelf resets filter to All");

        // Full layout guard matrix: 750x560 & 640x480 x Retro & Barlow x Normal & Large across Home, Shelf, Card, Console, Settings.
        for (w, h) in [(W, H), (640, 480)] {
            app.set_screen(w, h);
            for style in [crate::settings::Style::Retro, crate::settings::Style::Barlow] {
                for size in [crate::settings::TextSize::Normal, crate::settings::TextSize::Large] {
                    app.settings.style = style;
                    app.settings.text_size = size;
                    app.restyle();
                    let tag = format!("{w}x{h} {style:?} {size:?}");
                    for scr in [Screen::Home, Screen::Shelf(Shelf::System(0)), Screen::Card(Shelf::System(0)), Screen::Console(0), Screen::SettingsHub(0), Screen::Settings(crate::settings::Category::Games, 0), Screen::SystemInfo] {
                        app.screen = scr;
                        let buf = painted_at(&mut app);
                        assert!(edges_clear(&buf, app.w, app.h, app.pal().void).is_none(), "{tag} {scr:?}: outer edges must stay clear");
                        if matches!(scr, Screen::Home | Screen::Shelf(_)) {
                            let min_top = app.laid_spines.iter().map(|s| s.1).min().unwrap_or(app.h);
                            assert!(app.header_bottom <= min_top, "{tag} {scr:?}: header ({}) overlaps spine ({min_top})", app.header_bottom);
                        }
                    }
                    // Verify region badge extraction works cleanly.
                    assert_eq!(crate::parity::rom_region(&aw), Some("USA"));
                }
            }
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn settings_four_category_navigation_remembers_category_and_hides_connections_on_mini_v4() {
        use crate::settings::Category;
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("settings-cats-nav");
        let mut app = App::on_card(gba_card(&d, &["Golden Sun"]), &d.join("data"), Some(&d));
        app.wifi = true;

        // START opens SettingsHub on category 0 (Look & sound).
        assert!(app.key(Key::Start));
        assert_eq!(app.screen, Screen::SettingsHub(0));
        let cats = crate::settings::categories(app.has());
        assert_eq!(cats, [Category::Look, Category::Games, Category::Connections, Category::System]);

        // Visit every category in turn, navigate inside, press B -> returns to the SAME category on the hub.
        for (idx, &cat) in cats.iter().enumerate() {
            assert_eq!(app.screen, Screen::SettingsHub(idx));
            assert!(app.key(Key::A));
            assert_eq!(app.screen, Screen::Settings(cat, 0));
            if crate::settings::category_rows(cat, app.has()).len() > 1 {
                assert!(app.key(Key::Down));
                assert_eq!(app.screen, Screen::Settings(cat, 1));
            }
            assert!(app.key(Key::B));
            assert_eq!(app.screen, Screen::SettingsHub(idx), "B must return to remembered category {cat:?}");
            assert!(app.key(Key::Down));
        }
        // Wrapped back to category 0; B on hub returns cleanly to Home and drops settings_snap.
        assert_eq!(app.screen, Screen::SettingsHub(0));
        assert!(app.key(Key::B));
        assert_eq!(app.screen, Screen::Home);
        assert!(app.settings_snap.is_none());

        // Mini v4 (no Wi-Fi chip): Connections is completely omitted -> 3 categories only.
        app.wifi = false;
        assert_eq!(crate::settings::categories(app.has()), [Category::Look, Category::Games, Category::System]);
        assert!(crate::settings::category_rows(Category::Connections, app.has()).is_empty());
        assert!(app.key(Key::Start));
        assert!(app.key(Key::Down)); // Games & player (1)
        assert!(app.key(Key::Down)); // System & updates (2)
        assert!(app.key(Key::A));
        assert_eq!(app.screen, Screen::Settings(Category::System, 0));
        assert!(app.key(Key::B));
        assert_eq!(app.screen, Screen::SettingsHub(2));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn settings_connections_toggles_allium_services_and_hides_them_on_onion_or_without_wifi_json() {
        use crate::settings::Category;
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("settings-connections");
        std::fs::create_dir_all(d.join(".allium/state")).unwrap();

        #[derive(Default)]
        struct Ran(std::rc::Rc<std::cell::RefCell<Vec<Vec<String>>>>);
        impl crate::net::Runner for Ran {
            fn run(&self, scripts: Vec<PathBuf>) {
                self.0.borrow_mut().push(scripts.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect());
            }
        }

        let mut app = App::on_card(gba_card(&d, &["Advance Wars"]), &d.join("data"), Some(&d));
        app.wifi = true;
        let ran = Ran::default();
        app.wifi_runner = Box::new(Ran(ran.0.clone()));

        // Without wifi.json: SSH, Web file browser and FTP are hidden.
        let before_rows = crate::settings::category_rows(Category::Connections, app.has());
        assert_eq!(before_rows, [Row::Wifi, Row::PocketSync, Row::Clock]);

        // Create Allium wifi.json -> SSH, Web file browser, FTP appear cleanly in Connections.
        let initial = r#"{"wifi":true,"ssid":"HomeNet","password":"pw123","ntp":true,"web_file_browser":false,"telnet":false,"ssh":false,"ftp":false,"syncthing":true,"scraper":false}"#;
        std::fs::write(d.join(".allium/state/wifi.json"), initial).unwrap();
        let conn_rows = crate::settings::category_rows(Category::Connections, app.has());
        assert_eq!(conn_rows, [Row::Wifi, Row::PocketSync, Row::Ssh, Row::WebFileBrowser, Row::Ftp, Row::Clock]);

        // Toggle SSH, Web file browser, and FTP on through Settings UI and verify atomic wifi.json + exact scripts.
        for (row, key, script) in [
            (Row::Ssh, "ssh", "ssh-on.sh"),
            (Row::WebFileBrowser, "web_file_browser", "dufs-on.sh"),
            (Row::Ftp, "ftp", "ftp-on.sh"),
        ] {
            app.screen = cat_row(app.has(), row);
            assert_eq!(app.setting_value(row), "Off");
            assert!(app.key(Key::A));
            assert_eq!(app.setting_value(row), "On");
            assert_eq!(ran.0.borrow().last().unwrap(), &vec![script.to_string()]);
            let v: serde_json::Value = serde_json::from_slice(&std::fs::read(d.join(".allium/state/wifi.json")).unwrap()).unwrap();
            assert_eq!(v[key], true);
            assert_eq!(v["ssid"], "HomeNet");
            assert_eq!(v["password"], "pw123");
            assert_eq!(v["ntp"], true);
            assert_eq!(v["syncthing"], true);
        }

        // Toggle Web file browser off -> dufs-off.sh, keeping ssh=true and ftp=true intact.
        app.screen = cat_row(app.has(), Row::WebFileBrowser);
        assert!(app.key(Key::A));
        assert_eq!(app.setting_value(Row::WebFileBrowser), "Off");
        assert_eq!(ran.0.borrow().last().unwrap(), &vec!["dufs-off.sh".to_string()]);
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(d.join(".allium/state/wifi.json")).unwrap()).unwrap();
        assert_eq!((v["ssh"].as_bool(), v["web_file_browser"].as_bool(), v["ftp"].as_bool()), (Some(true), Some(false), Some(true)));

        // On OnionOS: all Allium services and Clock are hidden, only Wi-Fi stays.
        app.onion = true;
        assert_eq!(crate::settings::category_rows(Category::Connections, app.has()), [Row::Wifi, Row::PocketSync]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn settings_games_and_player_persists_player_defaults_to_player_json() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("settings-player-defaults");
        let data = d.join("data");
        let mut app = App::on_card(gba_card(&d, &["Advance Wars"]), &data, Some(&d));

        assert_eq!(app.setting_value(Row::PlayerPicture), "Aspect");
        assert_eq!(app.setting_value(Row::PlayerLook), "Clean");
        assert_eq!(app.setting_value(Row::PlayerRewind), "On");
        assert_eq!(app.setting_value(Row::PlayerAutoResume), "On");

        app.screen = cat_row(app.has(), Row::PlayerPicture);
        assert!(app.key(Key::Right)); // Aspect -> Integer
        assert_eq!(app.setting_value(Row::PlayerPicture), "Integer");

        app.screen = cat_row(app.has(), Row::PlayerLook);
        assert!(app.key(Key::Right)); // Clean -> Sharp
        assert!(app.key(Key::Right)); // Sharp -> LCD
        assert!(app.key(Key::Right)); // LCD -> LCD + GBA
        assert_eq!(app.setting_value(Row::PlayerLook), "LCD + GBA");
        assert!(app.key(Key::Right));
        assert_eq!(app.setting_value(Row::PlayerLook), "Pixel Transparency");
        for sys in ["gb", "GBC", "gba"] {
            assert_eq!(crate::core::Prefs::load_for(&data, sys).look, crate::core::video::PictureLook::PixelTransparency);
        }
        for sys in ["nes", "snes", "megadrive", "psx", ""] {
            assert_eq!(crate::core::Prefs::load_for(&data, sys).look, crate::core::video::PictureLook::Lcd);
        }
        assert!(app.key(Key::Left));

        app.screen = cat_row(app.has(), Row::PlayerRewind);
        assert!(app.key(Key::A)); // On -> Off
        assert_eq!(app.setting_value(Row::PlayerRewind), "Off");

        app.screen = cat_row(app.has(), Row::PlayerAutoResume);
        assert!(app.key(Key::A)); // On -> Off
        assert_eq!(app.setting_value(Row::PlayerAutoResume), "Off");

        let saved = crate::core::Prefs::load(&data);
        assert_eq!(saved.fit, crate::core::video::Fit::Integer);
        assert_eq!(saved.look, crate::core::video::PictureLook::LcdGba);
        assert!(!saved.rewind);
        assert!(!saved.auto_resume);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn system_and_storage_info_formats_all_fields_fits_normal_and_large_and_drops_on_exit() {
        let d = temp("system-info");
        std::fs::create_dir_all(d.join(".allium")).unwrap();
        std::fs::write(d.join(".allium/version.txt"), "v1.0.2\n").unwrap();
        let mut app = App::on_card(gba_card(&d, &["Golden Sun"]), &d.join("data"), Some(&d));
        app.wifi = true;
        app.battery = crate::battery::Battery::fixed(Some(crate::battery::Charge { percent: 84, charging: true }));
        app.wifi_backend = Some(MockWifiBackend::demo());
        assert!(app.system_info_snap.is_none(), "0 idle allocation before opening System & storage");

        // Open System & storage from Settings > System & updates.
        app.screen = cat_row(app.has(), Row::SystemInfo);
        assert!(app.key(Key::A));
        assert_eq!(app.screen, Screen::SystemInfo);
        assert!(app.system_info_snap.is_some());

        let (lines, storage) = app.system_info_lines();
        assert!(storage.is_some_and(|(f, t)| t > 0 && f <= t));
        let map: std::collections::HashMap<&str, &str> = lines.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        assert!(map["Storage"].contains("free /"), "{}", map["Storage"]);
        assert!(map["Battery"].contains("84%") && map["Battery"].contains("Charging"), "{}", map["Battery"]);
        assert!(map["Wi-Fi"].contains("CozyHome 5G") && map["Wi-Fi"].contains("192.0.2.42"), "{}", map["Wi-Fi"]);
        assert_eq!(map["System"], "Allium v1.0.2");
        assert!(map["Version"].contains(env!("CARGO_PKG_VERSION")));
        assert_eq!(map["Log"], ".pocket-mini/log");

        // Renders cleanly with zero outer-edge bleed across both screens, both fonts, both sizes, both languages.
        for lang in [pocket_ui::i18n::Lang::En, pocket_ui::i18n::Lang::De] {
            let _l = pocket_ui::i18n::for_this_thread(lang);
            words::set(lang);
            for (w, h) in [(W, H), (640, 480)] {
                app.set_screen(w, h);
                for style in [crate::settings::Style::Retro, crate::settings::Style::Barlow] {
                    for size in [crate::settings::TextSize::Normal, crate::settings::TextSize::Large] {
                        app.settings.style = style;
                        app.settings.text_size = size;
                        app.restyle();
                        let buf = painted_at(&mut app);
                        let tag = format!("{lang:?} {w}x{h} {style:?} {size:?}");
                        assert_eq!(edges_clear(&buf, app.w, app.h, app.pal().void), None, "{tag}: edge bleed");
                    }
                }
            }
        }
        words::set(pocket_ui::i18n::Lang::En);

        // B returns cleanly to System & updates on Row::SystemInfo and drops the snapshot (0 idle RAM).
        assert!(app.key(Key::B));
        assert_eq!(app.screen, cat_row(app.has(), Row::SystemInfo));
        assert!(app.system_info_snap.is_none());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Renders all 4 visual proof screenshots for the 4-category Settings redesign when `POCKET_MINI_SETTINGS_PROOFS`
    /// is set to a directory, and always verifies clean bounds and distinct visual content.
    #[test]
    fn settings_redesign_renders_cleanly_and_exports_visual_proofs() {
        use crate::settings::{Category, Colours, Style, TextSize};
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        words::set(pocket_ui::i18n::Lang::En);
        let d = temp("settings-proofs");
        std::fs::create_dir_all(d.join(".allium/state")).unwrap();
        std::fs::write(d.join(".allium/version.txt"), "v1.0.2\n").unwrap();
        std::fs::write(
            d.join(".allium/state/wifi.json"),
            r#"{"wifi":true,"ssid":"CozyHome 5G","password":"demo","ntp":true,"web_file_browser":true,"telnet":false,"ssh":true,"ftp":false,"syncthing":false,"scraper":false}"#,
        )
        .unwrap();

        let mut app = App::on_card(gba_card(&d, &["Advance Wars", "Golden Sun"]), &d.join("data"), Some(&d));
        app.wifi = true;
        app.home = Some(d.join(".allium"));
        app.allium_list = true;
        app.net_up = || true;
        app.settings.builtin_player = true;
        app.settings.style = Style::Retro;
        app.settings.colours = Colours::Cocoa;
        app.settings.text_size = TextSize::Normal;
        app.battery = crate::battery::Battery::fixed(Some(crate::battery::Charge { percent: 87, charging: false }));
        app.wifi_backend = Some(MockWifiBackend::demo());
        app.restyle();

        let proof_dir = std::env::var_os("POCKET_MINI_SETTINGS_PROOFS").map(PathBuf::from);
        let save_proof = |name: &str, buf: &[u32], w: u32, h: u32| {
            if let Some(dir) = &proof_dir {
                write_test_png(&dir.join(name), buf, w, h);
            }
        };

        // 1. Settings Hub (750x560, Retro, Normal)
        app.set_screen(750, 560);
        app.screen = Screen::SettingsHub(0);
        app.settings_scroll = 0;
        let hub = painted_at(&mut app);
        assert_eq!(edges_clear(&hub, 750, 560, app.pal().void), None);
        save_proof("settings-hub-750x560-retro.png", &hub, 750, 560);

        // 2. Connections category (750x560, Retro, Normal) with Wi-Fi, SSH, Web file browser, FTP, Clock
        app.screen = Screen::Settings(Category::Connections, 1);
        app.settings_scroll = 0;
        let conn = painted_at(&mut app);
        assert_eq!(edges_clear(&conn, 750, 560, app.pal().void), None);
        assert_ne!(hub, conn);
        save_proof("settings-connections-750x560-retro.png", &conn, 750, 560);

        // 3. Games & player category (640x480, Retro, Large): 0 clipping!
        app.set_screen(640, 480);
        app.settings.text_size = TextSize::Large;
        app.restyle();
        app.screen = Screen::Settings(Category::Games, 1);
        app.settings_scroll = 0;
        let games_large = painted_at(&mut app);
        assert_eq!(edges_clear(&games_large, 640, 480, app.pal().void), None);
        save_proof("settings-games-640x480-large.png", &games_large, 640, 480);

        // 4. System & storage info view (750x560, Retro, Normal)
        app.set_screen(750, 560);
        app.settings.text_size = TextSize::Normal;
        app.restyle();
        app.open_system_info();
        let sys_info = painted_at(&mut app);
        assert_eq!(edges_clear(&sys_info, 750, 560, app.pal().void), None);
        save_proof("settings-system-info-750x560.png", &sys_info, 750, 560);

        std::fs::remove_dir_all(&d).unwrap();
    }

    /// On Home, selecting a system book (`Shelf::System`) renders the real console hardware artwork in the top-left
    /// header card (honouring chosen colour/model/region looks), keeps at most 1 slot cached, drops it off Home, and
    /// stays crisp with zero overflow across both screen sizes, both fonts, both text sizes, and every palette.
    #[test]
    fn home_system_shows_real_console_art_in_single_slot_cache_across_looks_and_palettes() {
        use crate::settings::{Colours, Style, TextSize};
        let _env = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        words::set(pocket_ui::i18n::Lang::En);
        let d = temp("home-console-art");
        let mut systems = Vec::new();
        systems.extend(card_of(&d, "gba", "GBA", "gba", &["Golden Sun (USA)", "Metroid Fusion (USA)", "Advance Wars (USA)"]));
        systems.extend(card_of(&d, "snes", "SFC", "sfc", &["Chrono Trigger (USA)", "Super Metroid (USA)"]));
        systems.extend(card_of(&d, "gbc", "GBC", "gbc", &["Tetris DX (World)"]));
        let mut app = App::new(systems, &d.join("data"));
        app.completed.toggle(&d.join("Roms/GBA/Golden Sun (USA).gba"));
        app.battery = crate::battery::Battery::fixed(Some(crate::battery::Charge { percent: 82, charging: false }));

        // Select GBA on Home and paint.
        to_system(&mut app, 0);
        let gba_buf = painted(&mut app);
        let (bw, bh) = app.home_console_box();
        let (x0, y0) = (app.s(LEFT), app.s(56));
        let pal = app.pal();
        // Count non-background, non-card-fill pixels inside the top-left console card: proves real hardware sprite pixels!
        let inner_art_px = ((y0 + 18)..(y0 + bh - 12))
            .flat_map(|y| ((x0 + 12)..(x0 + bw - 12)).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let c = gba_buf[(y * app.w + x) as usize];
                c != pal.void && c != pal.pill && c != pal.band
            })
            .count();
        assert!(inner_art_px > 2500, "top-left Home header card must draw real GBA console pixels (got {inner_art_px})");
        assert!(app.home_console_art.as_ref().is_some_and(|(s, _, _, _, p)| s == "gba" && p.is_some()), "1-slot cache holds GBA");

        // Changing GBA look (Advance Original -> Milky Blue -> GBA SP) updates the Home console art pixels immediately.
        assert!(crate::parity::step_console_look(&mut app.settings, "gba", 1));
        app.remake();
        let milky_buf = painted(&mut app);
        assert_ne!(gba_buf, milky_buf, "changing GBA shell colour must update Home console art");

        // Switching to SNES replaces the single cache slot (never accumulates multiple systems in RAM).
        to_system(&mut app, 1);
        let snes_buf = painted(&mut app);
        assert_ne!(milky_buf, snes_buf);
        assert!(app.home_console_art.as_ref().is_some_and(|(s, _, _, _, p)| s == "snes" && p.is_some()), "single slot replaced with SNES");

        // Switching SNES regional look (SNES -> SNES US -> Super Famicom) updates Home console art too.
        assert!(crate::parity::step_console_look(&mut app.settings, "snes", 1));
        app.remake();
        let snes_us_buf = painted(&mut app);
        assert_ne!(snes_buf, snes_us_buf, "regional console look must update Home console art");

        // Verify zero overflow across both screens, both fonts, both text sizes, and every palette.
        for (w, h) in [(W, H), (640, 480)] {
            app.set_screen(w, h);
            for style in [Style::Retro, Style::Barlow] {
                for size in [TextSize::Normal, TextSize::Large] {
                    for colours in Colours::ALL {
                        app.settings.style = style;
                        app.settings.text_size = size;
                        app.settings.colours = colours;
                        app.restyle();
                        let buf = painted_at(&mut app);
                        let tag = format!("{w}x{h} {style:?} {size:?} {colours:?}");
                        assert_eq!(edges_clear(&buf, app.w, app.h, &wall_of(&app)[..]), None, "{tag}: edge bleed");
                        assert!(app.header_bottom <= app.floor_over(app.s(BOOK_H), app.s(BOOK_LIFT)), "{tag}: header touches books");
                    }
                }
            }
        }

        // Leaving Home drops the 1-slot console art cache immediately (0 idle RAM on shelves).
        app.key(Key::A);
        assert!(matches!(app.screen, Screen::Shelf(Shelf::System(1))));
        assert!(app.home_console_art.is_none(), "console art cache must drop when leaving Home");
        // Reset global console look statics so other tests stay isolated.
        app.settings.gba_sp = false;
        app.settings.console_colours.clear();
        app.settings.console_names.clear();
        crate::parity::apply_console_looks(&app.settings);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Live shelf scrolling with fresh PNG covers never performs synchronous PNG decodes on the main thread:
    /// paints sharp colour/typo stand-ins immediately while `defer = true`, schedules background decoding via
    /// `Preloader`, and arrives pixel-identical to a full render with `art.decoded == 0` on the main thread.
    #[test]
    fn live_scroll_never_blocks_paint_with_sync_decode_and_preloader_delivers_cover() {
        let d = temp("nonblocking-scroll");
        let names: Vec<String> = (0..12).map(|i| format!("Adventure {i:02}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let systems = gba_card(&d, &refs);
        for (i, n) in names.iter().enumerate() {
            solid_png(&d.join(format!("Roms/GBA/Imgs/{n}.png")), 512, 512, [(40 + i * 18) as u8, 120, (220 - i * 14) as u8]);
            if i % 2 == 0 {
                solid_png(&d.join(format!("Roms/GBA/spines/{n}.png")), 48, 360, [210, (50 + i * 15) as u8, 60]);
            }
        }
        let mut app = App::new(systems, &d.join("data"));
        app.defer = true;
        to_system(&mut app, 0);
        app.key(Key::A);
        let mut buf = vec![0u32; (W * H) as usize];
        let _ = app.paint_dirty(&mut Canvas::new(&mut buf, W, H), false);
        assert_eq!(app.art.decoded, 0, "initial deferred paint must perform 0 sync cover decodes");
        assert!(app.pending, "uncached covers mark pending");

        // Rapid live scroll across 8 games: zero synchronous cover decodes, and stand-in has sharp typo pixels.
        for _ in 0..8 {
            app.key(Key::Right);
            let _ = app.paint_dirty(&mut Canvas::new(&mut buf, W, H), true);
        }
        assert_eq!(app.art.decoded, 0, "scrolling across 8 uncached games must perform 0 sync cover decodes");
        // Verify stand-in case at top-left has multiple distinct colours (case fill + band + title ink, not blank).
        let mut unique_standin = std::collections::HashSet::new();
        for y in 60..220 {
            for x in 32..190 {
                unique_standin.insert(buf[y * W as usize + x]);
            }
        }
        assert!(unique_standin.len() >= 4, "sharp colour/typo stand-in must draw band + border + title ink (got {} colours)", unique_standin.len());

        // Background worker decodes the selected cover & visible spines completely off the main thread.
        for _ in 0..10 {
            app.schedule_preload();
            app.preload.settle(5000);
            if app.drain_preload() {
                let _ = app.paint_dirty(&mut Canvas::new(&mut buf, W, H), true);
            }
            if !app.pending && !app.preload.busy() {
                break;
            }
        }
        assert_eq!(app.art.decoded, 0, "full background arrival must still perform 0 sync decodes on the main thread");
        assert!(!app.pending, "selected cover and all visible spines resolved asynchronously");

        // Resulting frame matches a fresh full render pixel for pixel.
        let mut reference = vec![0u32; (W * H) as usize];
        app.defer = false;
        app.paint(&mut Canvas::new(&mut reference, W, H));
        assert!(buf == reference, "non-blocking background arrival must match full render pixel for pixel");
        app.preload.stop();
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Home's Quick settings overlay (R on Home) toggles Brightness, Wi-Fi (+ SSID, hidden on Mini v4), Sounds,
    /// Built-in player, and Default look live, closes on B, and renders cleanly across sizes/fonts/palettes.
    #[test]
    fn quick_settings_overlay_toggles_live_hides_wifi_on_mini_v4_and_renders_cleanly() {
        use crate::settings::{Colours, Style, TextSize};
        let _env = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        words::set(pocket_ui::i18n::Lang::En);
        let d = temp("quick-settings");
        let pwm = d.join("duty_cycle");
        std::fs::write(&pwm, "50").unwrap();
        let mut systems = Vec::new();
        systems.extend(card_of(&d, "gba", "GBA", "gba", &["Golden Sun (USA)", "Metroid Fusion (USA)"]));
        systems.extend(card_of(&d, "snes", "SFC", "sfc", &["Chrono Trigger (USA)"]));

        let mut app = App::on_card(systems, &d.join("data"), Some(&d));
        app.pwm = Some(pwm.clone());
        app.wifi = true;
        app.allium_list = true;
        app.net_up = || true;
        app.wifi_backend = Some(MockWifiBackend::demo());
        app.battery = crate::battery::Battery::fixed(Some(crate::battery::Charge { percent: 79, charging: false }));
        to_system(&mut app, 0);

        // Press R on Home to open Quick settings with all 5 rows (including Wi-Fi + SSID).
        assert!(app.key(Key::R));
        assert_eq!(app.screen, Screen::QuickSettings(0));
        assert_eq!(app.quick_rows(), vec![QuickRow::Brightness, QuickRow::Wifi, QuickRow::Sounds, QuickRow::BuiltinPlayer, QuickRow::DefaultLook]);
        assert_eq!(app.quick_ssid.as_deref(), Some("CozyHome 5G"));
        assert!(app.quick_row_value(QuickRow::Wifi).0.contains("CozyHome 5G"));

        // 1. Brightness live adjust.
        assert!(app.key(Key::Right));
        assert_eq!(std::fs::read_to_string(&pwm).unwrap().trim(), "60");
        assert!(app.key(Key::Right));
        assert_eq!(std::fs::read_to_string(&pwm).unwrap().trim(), "70");
        assert!(app.key(Key::Left));
        assert_eq!(std::fs::read_to_string(&pwm).unwrap().trim(), "60");

        // 2. Wi-Fi toggle live.
        assert!(app.key(Key::Down));
        assert_eq!(app.screen, Screen::QuickSettings(1));
        assert!(app.key(Key::Right));
        assert!(!app.wifi_on_now());
        assert!(app.quick_ssid.is_none());
        assert!(app.key(Key::Right));
        assert!(app.wifi_on_now());

        // 3. Sounds toggle live.
        assert!(app.key(Key::Down));
        let was_sounds = app.settings.sounds;
        assert!(app.key(Key::Right));
        assert_eq!(app.settings.sounds, !was_sounds);
        assert_eq!(app.sounds.on, app.settings.sounds);

        // 4. Built-in player toggle live.
        assert!(app.key(Key::Down));
        assert!(app.settings.builtin_player, "on for a new install");
        assert!(app.key(Key::Right));
        assert!(!app.settings.builtin_player);
        assert!(app.key(Key::Right));
        assert!(app.settings.builtin_player);

        // 5. Default look cycles and persists in player.json.
        assert!(app.key(Key::Down));
        assert!(app.key(Key::Right));
        assert_eq!(crate::core::Prefs::load(&d.join("data")).look, crate::core::video::PictureLook::Sharp);
        assert!(app.key(Key::Right));
        assert_eq!(crate::core::Prefs::load(&d.join("data")).look, crate::core::video::PictureLook::Lcd);

        assert!(app.key(Key::Right));
        assert!(app.key(Key::Right));
        assert_eq!(app.quick_row_value(QuickRow::DefaultLook).0, "< Pixel Transparency >");
        let data = d.join("data");
        let mut gb = crate::core::Prefs::load_for(&data, "gb");
        gb.look = crate::core::video::PictureLook::Sharp;
        gb.save_for(&data, "gb");
        assert_eq!(app.quick_row_value(QuickRow::DefaultLook).0, "< Pixel Transparency >");
        assert_eq!(crate::core::Prefs::load_for(&data, "gbc").look, crate::core::video::PictureLook::PixelTransparency);
        assert_eq!(crate::core::Prefs::load_for(&data, "snes").look, crate::core::video::PictureLook::Lcd);

        // The narrow panel must retain the entire localised value including the closing arrow.
        app.set_screen(640, 480);
        app.settings.style = Style::Retro;
        app.settings.text_size = TextSize::Large;
        app.restyle();
        let name_px = app.tpx(Face::Body, 23);
        let value_px = app.tpx(Face::Body, 21);
        let inner = app.w - 2 * app.s(26) - 2 * app.s(18) - app.s(12);
        for lang in words::CHOICES.into_iter().flatten() {
            let _language = pocket_ui::i18n::for_this_thread(lang);
            let row = QuickRow::DefaultLook;
            let raw = app.quick_row_value(row).0;
            let (label, value, _) = app.quick_row_text(row, &raw, inner, name_px, value_px);
            assert_eq!(label, words::t("Default look"), "{lang:?}");
            assert_eq!(label == "Default look", lang == pocket_ui::i18n::Lang::En);
            assert_eq!(value, raw, "{lang:?}");
        }

        // Render cleanly with 0 edge bleed across both screens, both fonts, both sizes, and every palette.
        for (w, h) in [(W, H), (640, 480)] {
            app.set_screen(w, h);
            for style in [Style::Retro, Style::Barlow] {
                for size in [TextSize::Normal, TextSize::Large] {
                    for colours in Colours::ALL {
                        app.settings.style = style;
                        app.settings.text_size = size;
                        app.settings.colours = colours;
                        app.restyle();
                        let buf = painted_at(&mut app);
                        let tag = format!("{w}x{h} {style:?} {size:?} {colours:?}");
                        let p = app.pal();
                        let dim_to = if pocket_ui::palette::luminance(p.void) > 0.5 { mix(p.void, 0x000000, 140) } else { p.void };
                        let mut edge_bg = wall_of(&app);
                        pocket_ui::gfx::mix_run(&mut edge_bg, dim_to, 155);
                        assert_eq!(edges_clear(&buf, app.w, app.h, &edge_bg[..]), None, "{tag}: edge bleed");
                    }
                }
            }
        }

        // B closes immediately back to Home and drops SSID snapshot.
        assert!(app.key(Key::B));
        assert_eq!(app.screen, Screen::Home);
        assert!(app.quick_ssid.is_none());

        // On Mini v4 (no Wi-Fi chip), Wi-Fi row is hidden (only 4 rows).
        app.wifi = false;
        assert!(app.key(Key::R));
        assert_eq!(app.quick_rows(), vec![QuickRow::Brightness, QuickRow::Sounds, QuickRow::BuiltinPlayer, QuickRow::DefaultLook]);
        assert!(app.key(Key::B));
        assert_eq!(app.screen, Screen::Home);

        // Export Home console-art and Quick-settings visual proofs when `POCKET_MINI_POLISH_PROOFS` is set.
        if let Some(dir) = std::env::var_os("POCKET_MINI_POLISH_PROOFS").map(PathBuf::from) {
            std::fs::create_dir_all(&dir).unwrap();
            app.header_time = Some("14:55");
            app.wifi = true;
            app.wifi_backend = Some(MockWifiBackend::demo());
            app.wifi_switched = None;
            app.settings.sounds = true;
            app.set_screen(750, 560);
            app.settings.style = Style::Retro;
            app.settings.text_size = TextSize::Normal;
            app.settings.colours = Colours::Cocoa;
            app.settings.gba_sp = false;
            app.settings.console_colours.clear();
            app.settings.console_names.clear();
            crate::parity::apply_console_looks(&app.settings);
            app.restyle();
            app.completed.toggle(&d.join("Roms/GBA/Golden Sun (USA).gba"));
            to_system(&mut app, 0);
            let home_art = painted_at(&mut app);
            write_test_png(&dir.join("home-console-art-750x560.png"), &home_art, 750, 560);
            app.open_quick_settings();
            let quick = painted_at(&mut app);
            write_test_png(&dir.join("quick-settings-750x560.png"), &quick, 750, 560);
        }

        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Just Play on the shelf: Playing now first with its line, completed games last, and never outside the filter.
    #[test]
    fn just_play_picks_playing_now_first_says_why_and_stays_in_the_filter() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("justplay-groups");
        let names = ["Advance Wars", "Golden Sun", "Kirby", "Metroid Fusion", "Mother 3"];
        let mut app = App::new(gba_card(&d, &names), &d.join("data"));
        app.settings.sealed = false;
        let path = |n: &str| d.join(format!("Roms/GBA/{n}.gba"));
        app.stickers.insert(path("Kirby"), CaseStickers { playing: true, ..Default::default() });
        for n in ["Advance Wars", "Golden Sun", "Metroid Fusion"] {
            app.completed.toggle(&path(n));
        }
        app.remake();
        assert!(app.just_play_now(true));
        assert_eq!(app.selected(Shelf::JustPlay).unwrap().title, "Kirby");
        assert_eq!(app.jp_reason, Some("You are playing this one now"));
        let buf = painted(&mut app);
        assert!(buf.iter().any(|&p| p != pal().void));
        // Next: the open game, then the completed ones.
        assert!(app.key(Key::Right));
        assert_eq!(app.selected(Shelf::JustPlay).unwrap().title, "Mother 3");
        assert_eq!(app.jp_reason, None, "nothing sure to say about a game with no record");
        assert!(app.key(Key::Right));
        assert_eq!(app.jp_reason, Some("Completed. Time for another round?"));
        // With the Completed filter on, only completed games come.
        app.shelf_filter = crate::parity::ShelfFilter::Completed;
        for _ in 0..10 {
            assert!(app.just_play_now(true));
            let picked = app.selected(Shelf::JustPlay).unwrap().path;
            assert!(app.completed.has(&picked));
        }
        // Pure chance: no groups, its own line.
        app.shelf_filter = crate::parity::ShelfFilter::All;
        app.settings.just_play_chance = true;
        assert!(app.just_play_now(true));
        assert_eq!(app.jp_reason, Some("Picked by pure chance"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The case's back shows the save's marks as pixel icons with their numbers, above the line that stays.
    #[test]
    fn the_case_back_shows_progress_icons_above_the_line() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("back-marks");
        let mut app = App::on_card(gba_card(&d, &["Golden Sun"]), &d.join("data"), Some(&d));
        app.settings.sealed = false;
        app.remake();
        let rom = d.join("Roms/GBA/Golden Sun.gba");
        let it = app.items(Shelf::System(0))[0].clone();
        let back = |app: &mut App| app.back_of(&it, 300, 400);
        app.knows.as_ref().unwrap().put(&rom, Some(crate::knows::Answer { line: "4 of 8 essences · 9 hearts".into(), marks: Vec::new() }));
        let plain = back(&mut app);
        let heart = |pic: &Pic| pic.px.iter().filter(|&&p| p & 0xffffff == 0xd23c3c).count();
        assert_eq!(heart(&*plain), 0);
        app.knows.as_ref().unwrap().put(
            &rom,
            Some(crate::knows::Answer {
                line: "4 of 8 essences · 9 hearts".into(),
                marks: vec![crate::knows::Mark { icon: crate::knows::Icon::Gem, text: "4/8".into() }, crate::knows::Mark { icon: crate::knows::Icon::Heart, text: "9".into() }],
            }),
        );
        let marked = back(&mut app);
        let n = heart(&*marked);
        assert!(n >= 20, "the heart is drawn in whole pixels: {n}");
        assert!(marked.px.iter().any(|&p| p & 0xffffff == 0x3cb4b4), "the gem too");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Patina: a cardboard box played long shows worn edges; sealed or plastic ones and short play never do, and the
    /// tier a game reached stays after its time falls out of Recent.
    #[test]
    fn long_played_cardboard_cases_wear_and_keep_it() {
        let d = temp("patina");
        let mut app = App::new(gba_card(&d, &["Golden Sun"]), &d.join("data"));
        app.settings.sealed = false;
        let rom = d.join("Roms/GBA/Golden Sun.gba");
        app.remake();
        let fresh = app.items(Shelf::System(0))[0].clone();
        assert_eq!(fresh.patina, crate::patina::PatinaTier::None);
        let k = app.k_front(&fresh, app.sf(CARD_FRONT_H));
        let new_front = app.art.front(&mut app.text, &fresh, k);
        app.recents.record("gba", "Golden Sun", &rom, 20 * 3600);
        app.remake();
        let worn = app.items(Shelf::System(0))[0].clone();
        assert_eq!(worn.patina, crate::patina::PatinaTier::Loved);
        let worn_front = app.art.front(&mut app.text, &worn, k);
        assert_eq!((worn_front.w, worn_front.h), (new_front.w, new_front.h));
        let changed = worn_front.px.iter().zip(&new_front.px).filter(|(a, b)| a != b).count();
        assert!(changed > 20, "the corners show wear: {changed}");
        // The middle of the case (its cover) is untouched.
        let (cx, cy) = (new_front.w / 2, new_front.h / 2);
        assert_eq!(worn_front.get(cx, cy), new_front.get(cx, cy));
        // The time leaves Recent: the case keeps its wear (patina.json).
        let mut again = App::new(gba_card(&d, &["Golden Sun"]), &d.join("data"));
        again.settings.sealed = false;
        again.recents.list.clear();
        again.remake();
        assert_eq!(again.items(Shelf::System(0))[0].patina, crate::patina::PatinaTier::Loved);
        // Sealed games never wear.
        let mut sealed = App::new(gba_card(&d, &["Golden Sun"]), &d.join("data-sealed"));
        sealed.recents.list.clear();
        assert_eq!(sealed.patina_of("gba", &rom, true), crate::patina::PatinaTier::None);
        assert_eq!(sealed.patina_of("psx", &rom, false), crate::patina::PatinaTier::None, "plastic cases never wear");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The console page's GBA list: seven stops in one list for label, stepping and saved values; each colour shows its
    /// own picture on Home; a restart keeps the choice.
    #[test]
    fn the_new_console_colours_step_save_and_show() {
        let _lock = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = temp("colours");
        let mut settings = crate::settings::Settings::load(&d);
        let mut labels = Vec::new();
        let mut pics: Vec<Vec<u32>> = Vec::new();
        for _ in 0..7 {
            labels.push(crate::parity::console_look_label(&settings, "gba"));
            pics.push(crate::parity::console_preview("gba", 200, 160).map(|p| p.px).unwrap_or_default());
            assert!(crate::parity::step_console_look(&mut settings, "gba", 1));
        }
        assert_eq!(
            labels,
            ["Advance · Original", "Advance · Milky Blue", "Advance · Pink", "Advance · Arctic White", "GBA SP", "GBA SP · Flame Red", "GBA SP · Cobalt Blue"]
        );
        assert_eq!(crate::parity::console_look_label(&settings, "gba"), "Advance · Original", "round and round");
        for (i, a) in pics.iter().enumerate() {
            assert!(!a.is_empty(), "{}: a picture", labels[i]);
            for (j, b) in pics.iter().enumerate().skip(i + 1) {
                assert_ne!(a, b, "{} and {} look the same", labels[i], labels[j]);
            }
        }
        // SP Flame Red saved and read again.
        for _ in 0..5 {
            crate::parity::step_console_look(&mut settings, "gba", 1);
        }
        assert_eq!(crate::parity::console_look_label(&settings, "gba"), "GBA SP · Flame Red");
        settings.save();
        let back = crate::settings::Settings::load(&d);
        assert_eq!(crate::parity::console_look_label(&back, "gba"), "GBA SP · Flame Red");
        // GBC: Original, Dandelion, Teal.
        let mut g = crate::settings::Settings::default();
        let gbc: Vec<String> = (0..3)
            .map(|_| {
                let l = crate::parity::console_look_label(&g, "gbc");
                crate::parity::step_console_look(&mut g, "gbc", 1);
                l
            })
            .collect();
        assert_eq!(gbc, ["Original", "Dandelion", "Teal"]);
        crate::parity::apply_console_looks(&crate::settings::Settings::default());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// DOWN on a card: the save, its copies and the actions; A exports; on the copies page A twice restores and B
    /// cancels the first A; the Game check page reads only.
    #[test]
    fn saves_and_check_export_restore_and_check_from_the_card() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("care");
        std::fs::create_dir_all(d.join("RetroArch/.retroarch/cores")).unwrap();
        std::fs::write(d.join("RetroArch/.retroarch/cores/gpsp_libretro.so"), b"core").unwrap();
        let games = gba_card(&d, &["Golden Sun"]);
        let save = crate::core::resolver::Resolver::new(&d, &d.join("data")).unwrap().selected("gba", &games[0].games[0].path).unwrap().srm();
        std::fs::create_dir_all(save.parent().unwrap()).unwrap();
        std::fs::write(&save, b"SAVE-ONE").unwrap();
        let mut app = App::on_card(gba_card(&d, &["Golden Sun"]), &d.join("data"), Some(&d));
        app.settings.sealed = false;
        app.remake();
        app.screen = Screen::Card(Shelf::System(0));
        assert!(app.key(Key::Down));
        assert_eq!(app.screen, Screen::Care(Shelf::System(0), 0));
        let _ = painted(&mut app);
        assert!(app.care.as_ref().unwrap().overview.as_ref().unwrap().srm.there.is_some());
        // Restore with no copy yet: a message, the page stays.
        assert!(app.key(Key::Down));
        assert!(app.key(Key::A));
        assert_eq!(app.screen, Screen::Care(Shelf::System(0), 1));
        // Export.
        assert!(app.key(Key::Up));
        assert!(app.key(Key::A));
        assert_eq!(app.care.as_ref().unwrap().exports.len(), 1);
        assert!(app.care.as_ref().unwrap().msg.as_deref().unwrap().starts_with("Copy saved:"));
        let _ = painted(&mut app);
        std::fs::write(&save, b"SAVE-TWO").unwrap();
        // The copies page: A asks, B takes it back, A twice restores.
        assert!(app.key(Key::Down));
        assert!(app.key(Key::A));
        assert_eq!(app.screen, Screen::Restore(Shelf::System(0), 0));
        assert!(app.key(Key::A));
        assert_eq!(app.care.as_ref().unwrap().confirm, Some(0));
        let _ = painted(&mut app);
        assert!(app.key(Key::B));
        assert_eq!(app.care.as_ref().unwrap().confirm, None);
        assert_eq!(std::fs::read(&save).unwrap(), b"SAVE-TWO", "nothing restored yet");
        assert!(app.key(Key::A));
        assert!(app.key(Key::A));
        assert_eq!(std::fs::read(&save).unwrap(), b"SAVE-ONE");
        assert_eq!(app.screen, Screen::Care(Shelf::System(0), 1));
        assert_eq!(app.care.as_ref().unwrap().exports.len(), 2, "the save before it was exported first");
        // Game check: its page, nothing written.
        assert!(app.key(Key::Down));
        assert!(app.key(Key::A));
        assert_eq!(app.screen, Screen::Check(Shelf::System(0)));
        assert!(app.care.as_ref().unwrap().check.is_some());
        let _ = painted(&mut app);
        assert!(app.key(Key::B));
        assert!(app.key(Key::B));
        assert_eq!(app.screen, Screen::Card(Shelf::System(0)));
        assert!(app.care.is_none(), "the view goes with the page");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// An unfinished restore whose copies do not read: the start is refused with its reason, B goes back.
    #[test]
    fn a_blocked_start_shows_why_and_b_goes_back() {
        let d = temp("blocked");
        let mut app = App::new(gba_card(&d, &["Golden Sun"]), &d.join("data"));
        app.block("Unfinished restore, neither copy reads: both kept, games wait".into());
        let buf = painted(&mut app);
        assert!(buf.iter().any(|&p| p != pal().void));
        assert!(!app.key(Key::Right));
        assert!(app.key(Key::B));
        assert!(app.blocked.is_none());
        std::fs::remove_dir_all(&d).unwrap();
    }


    /// The new pages on both screens, in both letters and both text sizes, with long German words: nothing runs off the
    /// picture. With POCKET_MINI_PROOFS=<folder> each picture is also written there as PNG.
    #[test]
    fn saves_check_back_console_and_worn_pages_fit_every_screen() {
        let _lock = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::De);
        let proofs = std::env::var_os("POCKET_MINI_PROOFS").map(PathBuf::from);
        let d = temp("proof-pages");
        std::fs::create_dir_all(d.join("RetroArch/.retroarch/cores")).unwrap();
        for core in ["gpsp_libretro.so", "pcsx_rearmed_libretro.so", "gambatte_libretro.so"] {
            std::fs::write(d.join("RetroArch/.retroarch/cores").join(core), b"core").unwrap();
        }
        let game = gba_card(&d, &["Pokemon - Emerald Version"]);
        let saves = crate::core::resolver::Resolver::new(&d, &d.join("data")).unwrap().selected("gba", &game[0].games[0].path).unwrap().saves;
        std::fs::create_dir_all(&saves).unwrap();
        std::fs::write(saves.join("Pokemon - Emerald Version.srm"), vec![7u8; 131_072]).unwrap();
        std::fs::write(saves.join("Pokemon - Emerald Version.rtc"), vec![1u8; 16]).unwrap();
        std::fs::write(saves.join("Pokemon - Emerald Version.srm.bak"), vec![6u8; 131_072]).unwrap();
        std::fs::write(saves.join("Pokemon - Emerald Version.srm.romm-local.bak"), vec![5u8; 131_072]).unwrap();
        std::fs::write(saves.join("Pokemon - Emerald Version.srm.romm.bak"), vec![4u8; 131_072]).unwrap();
        std::fs::create_dir_all(d.join("Saves/CurrentProfile/states/gpSP")).unwrap();
        std::fs::write(d.join("Saves/CurrentProfile/states/gpSP/Pokemon - Emerald Version.state.auto"), b"ra").unwrap();
        let names = ["Golden Sun - The Lost Age", "Pokemon - Emerald Version", "Zelda - The Minish Cap"];
        let mut systems = gba_card(&d, &names);
        std::fs::create_dir_all(d.join("Roms/GBC")).unwrap();
        std::fs::write(d.join("Roms/GBC/Pokemon Crystal.gbc"), b"x").unwrap();
        systems.push(System { name: "gbc".into(), fullname: "Game Boy Color".into(), emulator: None, core: None, emulators: Vec::new(), parts: Vec::new(), games: vec![Game { name: "Pokemon Crystal".into(), path: d.join("Roms/GBC/Pokemon Crystal.gbc") }] });
        // A PS1 game with a cue sheet whose second track is missing, for the Game check.
        let ps = d.join("Roms/PS/Final Fantasy VII (Disc 1)");
        std::fs::create_dir_all(&ps).unwrap();
        std::fs::write(ps.join("Final Fantasy VII (Disc 1).cue"), b"FILE \"Final Fantasy VII (Disc 1) (Track 1).bin\" BINARY\nFILE \"Final Fantasy VII (Disc 1) (Track 2).bin\" BINARY\n").unwrap();
        std::fs::write(ps.join("Final Fantasy VII (Disc 1) (Track 1).bin"), b"data").unwrap();
        std::fs::create_dir_all(d.join("BIOS")).unwrap();
        std::fs::write(d.join("BIOS/scph5501.bin"), vec![0u8; 524_288]).unwrap();
        let ff = ps.join("Final Fantasy VII (Disc 1).cue");
        systems.push(System { name: "psx".into(), fullname: "PlayStation".into(), emulator: None, core: None, emulators: Vec::new(), parts: Vec::new(), games: vec![Game { name: "Final Fantasy VII (Disc 1)".into(), path: ff.clone() }] });
        let data = d.join("data");
        crate::gamecheck::note_problem(&data, &ff, "The core refused the game file");
        let mut app = App::on_card(systems, &data, Some(&d));
        app.settings.sealed = false;
        let emerald = d.join("Roms/GBA/Pokemon - Emerald Version.gba");
        let minish = d.join("Roms/GBA/Zelda - The Minish Cap.gba");
        app.recents.record("gba", "Zelda - The Minish Cap", &minish, 60 * 3600);
        app.remake();
        // One export to list, the Game check's report ready.
        let res = app.care_resolver().unwrap();
        crate::savecare::export(&d, &res, "gba", &emerald, "export").unwrap();
        let answer = |line: &str, marks: Vec<crate::knows::Mark>| Some(crate::knows::Answer { line: line.into(), marks });
        use crate::knows::{Icon, Mark};
        let k = app.knows.as_ref().unwrap();
        k.put(&emerald, answer("8 badges · Sceptile Lv. 52 · game clock 41:07", vec![Mark { icon: Icon::Badge, text: "8".into() }, Mark { icon: Icon::Team, text: "6".into() }]));
        k.put(&minish, answer("3 of 4 elements · 14 hearts", vec![Mark { icon: Icon::Gem, text: "3/4".into() }, Mark { icon: Icon::Heart, text: "14".into() }]));
        let idx = |app: &mut App, p: &Path| app.items(Shelf::System(0)).iter().position(|it| it.path == p).unwrap();
        let (em, mc) = (idx(&mut app, &emerald), idx(&mut app, &minish));
        let ps1 = Shelf::System(app.systems.iter().position(|s| s.name == "psx").unwrap());
        let gba = app.systems.iter().position(|s| s.name == "gba").unwrap();
        assert_eq!(gba, 0);
        for (w, h) in [(640, 480), (750, 560)] {
            app.set_screen(w, h);
            for style in [crate::settings::Style::Retro, crate::settings::Style::Barlow] {
                for size in [crate::settings::TextSize::Normal, crate::settings::TextSize::Large] {
                    app.settings.style = style;
                    app.settings.text_size = size;
                    app.restyle();
                    let p = app.pal();
                    let mut shots: Vec<(&str, Vec<u32>)> = Vec::new();
                    // Saves & check, the copies page asking, the Game check.
                    app.sel[slot(Shelf::System(0))] = em;
                    app.screen = Screen::Card(Shelf::System(0));
                    assert!(app.key(Key::Down));
                    shots.push(("saves", painted_at(&mut app)));
                    app.screen = Screen::Restore(Shelf::System(0), 0);
                    app.care.as_mut().unwrap().confirm = Some(0);
                    shots.push(("restore", painted_at(&mut app)));
                    app.care = None;
                    app.screen = Screen::Card(ps1);
                    assert!(app.key(Key::Down));
                    app.run_check(ps1);
                    shots.push(("check", painted_at(&mut app)));
                    app.care = None;
                    // The backs with their icons.
                    for (name, at) in [("back-pokemon", em), ("back-zelda", mc)] {
                        app.sel[slot(Shelf::System(0))] = at;
                        app.back_cache = None;
                        app.screen = Screen::Back(Shelf::System(0), 2);
                        shots.push((name, painted_at(&mut app)));
                    }
                    // A worn case on its card and on the shelf.
                    app.sel[slot(Shelf::System(0))] = mc;
                    app.screen = Screen::Card(Shelf::System(0));
                    shots.push(("worn-card", painted_at(&mut app)));
                    // The consoles in their new colours.
                    for (name, steps) in [("console-arctic", 3), ("console-sp-flame", 5), ("console-sp-cobalt", 6)] {
                        app.settings.gba_sp = false;
                        app.settings.console_colours.clear();
                        for _ in 0..steps {
                            crate::parity::step_console_look(&mut app.settings, "gba", 1);
                        }
                        app.console_preview = None;
                        app.screen = Screen::Console(0);
                        shots.push((name, painted_at(&mut app)));
                    }
                    // GBC Teal on its console page and in Home's corner.
                    let gbc = app.systems.iter().position(|s| s.name == "gbc").unwrap();
                    app.settings.gba_sp = false;
                    app.settings.console_colours.clear();
                    crate::parity::step_console_look(&mut app.settings, "gbc", 1);
                    crate::parity::step_console_look(&mut app.settings, "gbc", 1);
                    app.console_preview = None;
                    app.screen = Screen::Console(gbc);
                    shots.push(("console-gbc-teal", painted_at(&mut app)));
                    app.home_console_art = None;
                    app.screen = Screen::Home;
                    app.home_sel = app.home_entries().iter().position(|e| *e == Shelf::System(gbc)).unwrap();
                    shots.push(("home-gbc-teal", painted_at(&mut app)));
                    app.settings.gba_sp = false;
                    app.settings.console_colours.clear();
                    crate::parity::apply_console_looks(&app.settings);
                    for (name, buf) in &shots {
                        let what = format!("{w}x{h} {style:?} {size:?} {name}");
                        assert_eq!(edges_clear(buf, w as i32, h as i32, p.void), None, "{what}: something at the picture's edge");
                        if let Some(dir) = &proofs {
                            let file = dir.join(format!("{name}-{w}x{h}-{style:?}-{size:?}.png"));
                            let f = std::io::BufWriter::new(std::fs::File::create(&file).unwrap());
                            let mut enc = png::Encoder::new(f, w, h);
                            enc.set_color(png::ColorType::Rgb);
                            enc.set_depth(png::BitDepth::Eight);
                            let rgb: Vec<u8> = buf.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
                            enc.write_header().unwrap().write_image_data(&rgb).unwrap();
                        }
                    }
                }
            }
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Updates is an action row (never a Left/Right arrow slider): Left/Right never trigger a check or download,
    /// A checks when no offer is present, and when an update is offered A opens an explicit Install/Cancel confirmation
    /// dialog (defaulting to Cancel) where only confirming Install starts the download and swaps the binary.
    #[test]
    fn updates_row_is_an_action_and_requires_explicit_confirmation_before_download() {
        use base64::Engine;
        use ed25519_dalek::{Signer, SigningKey};
        use crate::settings::{Category, Style, TextSize};

        let _env = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        words::set(pocket_ui::i18n::Lang::En);

        let d = temp("updates-action-safety");
        let data = d.join(".pocket-mini");
        let pak = d.join("Apps/pocket-ui mini.pak");
        let chan = d.join("channel");
        std::fs::create_dir_all(pak.join("bin")).unwrap();
        std::fs::create_dir_all(data.join("update")).unwrap();
        std::fs::create_dir_all(chan.join("files/bin")).unwrap();

        let old_bin = b"pocket-mini-0.9.5-old";
        let new_bin = b"pocket-mini-1.0.0-new";
        std::fs::write(pak.join("bin/pocket-mini"), old_bin).unwrap();
        std::fs::write(pak.join("VERSION"), "0.9.5\n").unwrap();
        std::fs::write(chan.join("files/bin/pocket-mini"), new_bin).unwrap();

        let sk = SigningKey::from_bytes(&[11u8; 32]);
        let pk_hex: String = sk.verifying_key().as_bytes().iter().map(|b| format!("{b:02x}")).collect();
        std::fs::write(data.join("update/test-key.pub"), pk_hex).unwrap();
        let chan_url = format!("file://{}/update.json", chan.display());
        std::fs::write(d.join(crate::update::CHANNEL_FILE), format!("{chan_url}\n")).unwrap();

        let write_manifest = |version: &str, bin_bytes: &[u8]| {
            let rel = crate::update::MiniRelease {
                version: version.into(),
                platform: crate::update::PLATFORM.into(),
                files: vec![crate::update::FileEntry {
                    path: "bin/pocket-mini".into(),
                    sha256: pocket_ui::signed_data::sha256_hex(bin_bytes),
                    size: bin_bytes.len() as u64,
                    url: "files/bin/pocket-mini".into(),
                }],
                notes: String::new(),
            };
            let json = serde_json::to_vec(&crate::update::MiniManifest { format: 1, mini: Some(rel) }).unwrap();
            let sig = base64::engine::general_purpose::STANDARD.encode(sk.sign(&json).to_bytes());
            std::fs::write(chan.join("update.json"), &json).unwrap();
            std::fs::write(chan.join("update.json.sig"), &sig).unwrap();
        };

        // Case 1: channel has same version (no update offered).
        write_manifest("0.9.5", old_bin);
        let mut app = App::on_card(gba_card(&d, &["Golden Sun"]), &data, Some(&d));
        app.wifi = true;
        app.updates = Some(crate::updui::Updates::new(&d, &data));
        assert!(Row::Updates.opens_page(), "Updates must be an action/page row, not a slider");

        let cat = Category::System;
        let idx = crate::settings::category_rows(cat, app.has()).iter().position(|r| *r == Row::Updates).unwrap();
        app.screen = Screen::Settings(cat, idx);
        let val_idle = app.settings_row_display_value(Row::Updates);
        assert!(!val_idle.contains('<') && val_idle.ends_with('>'), "no slider arrows on Updates: {val_idle:?}");
        let hints_idle = app.settings_row_hints(Row::Updates);
        assert!(hints_idle.iter().all(|(k, _)| *k != "←/→"), "Updates footer must not advertise Left/Right: {hints_idle:?}");
        assert!(hints_idle.iter().any(|(k, v)| *k == "A" && v == &t("Check")), "idle Updates shows A Check: {hints_idle:?}");

        // Left and Right do nothing on Idle (neither check nor install).
        assert!(!app.key(Key::Left));
        assert!(!app.key(Key::Right));
        assert_eq!(app.updates.as_ref().unwrap().get(), crate::updui::State::Idle);
        assert_eq!(app.screen, Screen::Settings(cat, idx));

        // A runs a check; same version lands cleanly on UpToDate without downloading.
        assert!(app.key(Key::A));
        let t0 = std::time::Instant::now();
        while app.updates.as_ref().unwrap().busy() && t0.elapsed() < std::time::Duration::from_secs(5) {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(app.updates.as_ref().unwrap().get(), crate::updui::State::UpToDate);
        assert!(!app.key(Key::Left));
        assert!(!app.key(Key::Right));
        assert_eq!(std::fs::read(pak.join("bin/pocket-mini")).unwrap(), old_bin);

        // Case 2: channel offers a newer release 1.0.0.
        write_manifest("1.0.0", new_bin);
        assert!(app.key(Key::A));
        let t0 = std::time::Instant::now();
        while app.updates.as_ref().unwrap().busy() && t0.elapsed() < std::time::Duration::from_secs(5) {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(matches!(app.updates.as_ref().unwrap().get(), crate::updui::State::Available(ref r) if r.version == "1.0.0"));
        assert_eq!(std::fs::read(pak.join("bin/pocket-mini")).unwrap(), old_bin, "check must never install");

        let val_offer = app.settings_row_display_value(Row::Updates);
        assert!(!val_offer.contains('<') && val_offer.contains("1.0.0") && val_offer.ends_with('>'), "offer row value: {val_offer:?}");
        let hints_offer = app.settings_row_hints(Row::Updates);
        assert!(hints_offer.iter().all(|(k, _)| *k != "←/→") && hints_offer.iter().any(|(k, _)| *k == "A"), "{hints_offer:?}");

        // Left and Right on an available update must NEVER start download or open confirmation.
        assert!(!app.key(Key::Left));
        assert!(!app.key(Key::Right));
        assert_eq!(app.screen, Screen::Settings(cat, idx));
        assert!(matches!(app.updates.as_ref().unwrap().get(), crate::updui::State::Available(_)));
        assert_eq!(std::fs::read(pak.join("bin/pocket-mini")).unwrap(), old_bin);

        // First A opens explicit confirmation defaulting safely to Cancel (1), without downloading.
        assert!(app.key(Key::A));
        assert_eq!(app.screen, Screen::UpdateConfirm(1));
        assert!(matches!(app.updates.as_ref().unwrap().get(), crate::updui::State::Available(_)));
        assert_eq!(std::fs::read(pak.join("bin/pocket-mini")).unwrap(), old_bin);

        // Left/Right inside confirmation do nothing.
        assert!(!app.key(Key::Left));
        assert!(!app.key(Key::Right));
        assert_eq!(app.screen, Screen::UpdateConfirm(1));

        // Verify confirmation dialog renders cleanly across 640x480 & 750x560, Normal & Large, Retro & Barlow, EN & DE.
        let ux_proofs = std::env::var_os("POCKET_MINI_UX_PROOFS").map(PathBuf::from);
        for lang in [pocket_ui::i18n::Lang::En, pocket_ui::i18n::Lang::De] {
            let _l = pocket_ui::i18n::for_this_thread(lang);
            words::set(lang);
            for (w, h) in [(W, H), (640, 480)] {
                app.set_screen(w, h);
                for style in [Style::Retro, Style::Barlow] {
                    for size in [TextSize::Normal, TextSize::Large] {
                        app.settings.style = style;
                        app.settings.text_size = size;
                        app.restyle();
                        let buf = painted_at(&mut app);
                        let p = app.pal();
                        let dim_to = if pocket_ui::palette::luminance(p.void) > 0.5 { mix(p.void, 0x000000, 140) } else { p.void };
                        let mut edge_bg = [p.void];
                        pocket_ui::gfx::mix_run(&mut edge_bg, dim_to, 165);
                        assert_eq!(edges_clear(&buf, app.w, app.h, edge_bg[0]), None, "{lang:?} {w}x{h} {style:?} {size:?}");
                        if let Some(dir) = &ux_proofs {
                            if lang == pocket_ui::i18n::Lang::En && style == Style::Retro && matches!((w, size), (750, TextSize::Normal) | (640, TextSize::Large)) {
                                std::fs::create_dir_all(dir).unwrap();
                                write_test_png(&dir.join(format!("proof-update-confirm-{w}x{h}-{size:?}.png")), &buf, w, h);
                            }
                        }
                    }
                }
            }
        }
        words::set(pocket_ui::i18n::Lang::En);
        app.set_screen(W, H);
        app.settings.style = Style::Retro;
        app.settings.text_size = TextSize::Normal;
        app.restyle();

        // A on default Cancel closes dialog without downloading.
        assert!(app.key(Key::A));
        assert_eq!(app.screen, Screen::Settings(cat, idx));
        assert!(matches!(app.updates.as_ref().unwrap().get(), crate::updui::State::Available(_)));
        assert_eq!(std::fs::read(pak.join("bin/pocket-mini")).unwrap(), old_bin);

        // Reopen and press B: also cancels without downloading.
        assert!(app.key(Key::A));
        assert_eq!(app.screen, Screen::UpdateConfirm(1));
        assert!(app.key(Key::B));
        assert_eq!(app.screen, Screen::Settings(cat, idx));
        assert!(matches!(app.updates.as_ref().unwrap().get(), crate::updui::State::Available(_)));
        assert_eq!(std::fs::read(pak.join("bin/pocket-mini")).unwrap(), old_bin);

        // Reopen, explicitly move Up to Install now (0), and press A: NOW downloads and installs 1.0.0.
        assert!(app.key(Key::A));
        assert_eq!(app.screen, Screen::UpdateConfirm(1));
        assert!(app.key(Key::Up));
        assert_eq!(app.screen, Screen::UpdateConfirm(0));
        assert!(app.key(Key::A));
        assert_eq!(app.screen, Screen::Settings(cat, idx));
        let t0 = std::time::Instant::now();
        while app.updates.as_ref().unwrap().busy() && t0.elapsed() < std::time::Duration::from_secs(5) {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(app.updates.as_ref().unwrap().get(), crate::updui::State::Restarting("1.0.0".into()));
        assert_eq!(std::fs::read(pak.join("bin/pocket-mini")).unwrap(), new_bin);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A system book's Home header shows maker/year, name and game count only: the X key lives in the footer as a real
    /// "X Details" key, never as loose "X  Console looks" text floating under the game count.
    #[test]
    fn home_system_header_has_no_loose_key_text_and_footer_keeps_x_details() {
        use crate::settings::Style;
        let _env = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = temp("home-header-no-loose-key");
        let mut systems = card_of(&d, "gba", "GBA", "gba", &["Golden Sun", "Advance Wars"]);
        systems.extend(card_of(&d, "snes", "SFC", "sfc", &["Chrono Trigger"]));
        let mut app = App::on_card(systems, &d.join("data"), Some(&d));
        app.remake();
        for lang in [pocket_ui::i18n::Lang::En, pocket_ui::i18n::Lang::De] {
            let _l = pocket_ui::i18n::for_this_thread(lang);
            words::set(lang);
            for style in [Style::Retro, Style::Barlow] {
                app.settings.style = style;
                app.restyle();
                for i in 0..app.systems.len() {
                    to_system(&mut app, i);
                    let _ = painted_at(&mut app);
                    let chosen = Shelf::System(i);
                    let count = app.items(chosen).len();
                    let right = app.w - app.s(28);
                    let (_, _, kicker, title, meta, knows) = app.home_header_parts(chosen, count, right);
                    let tag = format!("{lang:?} {style:?} {}", app.systems[i].name);
                    assert_eq!(knows, None, "{tag}: system header must not carry a key hint line");
                    let laid = app.header_lines(&kicker, &title, &meta, knows.as_deref(), app.w, app.h);
                    for (_, _, _, _, line) in &laid.lines {
                        assert!(!line.contains(&t("Console looks")), "{tag}: loose console-looks text in header: {line:?}");
                        assert!(!line.starts_with("X "), "{tag}: loose X key text in header: {line:?}");
                    }
                    let hints = app.home_hints(chosen);
                    assert!(hints.iter().any(|(k, v)| *k == "X" && v == &t("Details")), "{tag}: footer lost X Details: {hints:?}");
                }
            }
        }
        words::set(pocket_ui::i18n::Lang::En);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn empty_home_advertises_the_menu_it_opens_on_both_hosts() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("empty-home-menu");
        let mut app = App::on_card(Vec::new(), &d.join("data"), Some(&d));
        app.allium_list = true;
        for onion in [false, true] {
            app.onion = onion;
            each_look(&mut app, |app, tag| {
                let actual = painted_at(app);
                let mut expected = actual.clone();
                let (w, h) = (app.w as u32, app.h as u32);
                app.hints(&mut Canvas::new(&mut expected, w, h), &[("START", t("Settings")), ("MENU", t("Menu")), ("R", t("Quick"))]);
                assert!(actual == expected, "{tag} onion {onion}: empty Home should advertise mini's own menu");
                assert!(app.key(Key::Menu));
                assert_eq!(app.screen, Screen::SystemMenu(0));
                assert!(app.key(Key::B));
            });
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The bar must keep its primary actions even when a translated label is long.
    #[test]
    fn home_footer_keeps_menu_search_and_scenes_visible_across_sizes_styles_and_languages() {
        use crate::settings::{Style, TextSize};
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let _env = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = temp("home-footer-priority");
        let mut systems = card_of(&d, "gba", "GBA", "gba", &["Golden Sun", "Advance Wars"]);
        systems.extend(card_of(&d, "snes", "SFC", "sfc", &["Chrono Trigger"]));
        let mut app = App::on_card(systems, &d.join("data"), Some(&d));
        app.allium_list = true;
        let rom = d.join("Roms/GBA/Golden Sun.gba");
        app.recents.record("gba", "Golden Sun", &rom, 300);
        app.remake();

        for lang in words::CHOICES.into_iter().flatten() {
            let _l = pocket_ui::i18n::for_this_thread(lang);
            words::set(lang);
            for (w, h) in [(W, H), (640, 480)] {
                app.set_screen(w, h);
                for style in [Style::Retro, Style::Barlow] {
                    for size in [TextSize::Normal, TextSize::Large] {
                        app.settings.style = style;
                        app.settings.text_size = size;
                        app.restyle();
                        let tag = format!("{lang:?} {w}x{h} {style:?} {size:?}");

                        // On Continue: A Play, X Scenes, Y Search, START Settings all survive fitting.
                        app.home_sel = app.home_entries().iter().position(|e| *e == Shelf::Continue).unwrap();
                        let cont_raw = app.home_hints(Shelf::Continue);
                        let (cont_fit, _, _, _) = app.fit_hints(&cont_raw);
                        assert!(cont_fit.iter().any(|(k, v)| k == "X" && v == &t("Scenes")), "{tag}: X Scenes missing from {cont_fit:?}");
                        assert!(cont_fit.iter().any(|(k, v)| k == "Y" && v == &t("Search")), "{tag}: Y Search missing from {cont_fit:?}");
                        assert!(cont_fit.iter().any(|(k, v)| k == "START" && v == &t("Settings")), "{tag}: START Settings missing from {cont_fit:?}");
                        for shelf in [Shelf::Continue, Shelf::JustPlay, Shelf::System(0)] {
                            let raw = app.home_hints(shelf);
                            let (shown, ..) = app.fit_hints(&raw);
                            let menu = shown.iter().position(|(k, _)| k == "MENU").unwrap_or_else(|| panic!("{tag} {shelf:?}: {shown:?}"));
                            if let Some(quick) = shown.iter().position(|(k, _)| k == "R") {
                                assert!(menu < quick, "{tag}: {shown:?}");
                            }
                        }
                        let right = app.w - app.s(28);
                        let (_, _, _, _, prompt, _) = app.home_header_parts(Shelf::JustPlay, 0, right);
                        assert_eq!(prompt, t("Press A to pick a game"));
                        let px = app.tpx(Face::Body, 21);
                        assert!(app.text.width(Face::Body, px, &prompt) <= right - app.s(LEFT + 4), "{tag}: {prompt}");
                        let book = app.spine_name(Shelf::JustPlay);
                        assert!(app.text.width(Face::Title, app.px(21), &book) <= app.s(BOOK_H) - app.s(40), "{tag}: {book}");
                        let buf = painted_at(&mut app);
                        assert_eq!(edges_clear(&buf, app.w, app.h, app.pal().void), None, "{tag} continue edge bleed");
                        let right_border = (app.w - app.s(LEFT) + app.s(12) - 1) as usize;
                        for y in (app.s(492) as usize)..(app.s(530) as usize) {
                            assert_eq!(buf[y * app.w as usize + right_border], bar_edge(&app), "{tag} continue bar overflow at y={y}");
                        }

                        // On a System book: A Open, Y Search, START Settings, R Quick all survive fitting.
                        to_system(&mut app, 0);
                        let sys_raw = app.home_hints(Shelf::System(0));
                        let (sys_fit, _, _, _) = app.fit_hints(&sys_raw);
                        assert!(sys_fit.iter().any(|(k, v)| k == "Y" && v == &t("Search")), "{tag}: Y Search missing on system {sys_fit:?}");
                        assert!(sys_fit.iter().any(|(k, v)| k == "START" && v == &t("Settings")), "{tag}: START Settings missing on system {sys_fit:?}");
                        assert!(sys_fit.iter().any(|(k, v)| k == "R" && v == &t("Quick")), "{tag}: R Quick missing on system {sys_fit:?}");
                        let buf = painted_at(&mut app);
                        assert_eq!(edges_clear(&buf, app.w, app.h, app.pal().void), None, "{tag} system edge bleed");
                    }
                }
            }
        }
        words::set(pocket_ui::i18n::Lang::En);
        // Verify Y on Home opens Search and X on Continue opens scene cards.
        app.screen = Screen::Home;
        app.home_sel = app.home_entries().iter().position(|e| *e == Shelf::Continue).unwrap();
        assert!(app.key(Key::X));
        assert!(app.cards.as_ref().unwrap().rows.is_empty(), "history alone has no private scenes");
        let actual = painted_at(&mut app);
        let (w, h) = (app.w as u32, app.h as u32);
        let mut expected = vec![app.pal().void; actual.len()];
        let mut look = crate::core::menu::Look::new(w, h, app.settings.clone());
        look.message(&mut Canvas::new(&mut expected, w, h), "No mini scenes yet", &[("B", t("Back"))]);
        assert!(actual == expected, "empty scene list should explain what is missing");
        assert!(app.key(Key::B));
        assert!(app.cards.is_none());
        assert!(app.key(Key::Y));
        assert_eq!(app.screen, Screen::Search, "Y on Home opens Search");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Y Star / Unstar updates dynamically on the Shelf AND on the Game Card (both front and back), repaints the
    /// rendered footer pixels on toggle, and works in English and German across 640x480 and 750x560.
    #[test]
    fn card_and_shelf_star_hint_updates_dynamically_on_front_and_back() {
        use crate::settings::{Style, TextSize};
        let _env = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = temp("dynamic-star-hint");
        let mut app = App::new(gba_card(&d, &["Golden Sun", "Advance Wars"]), &d.join("data"));
        let s = Shelf::System(0);

        for lang in [pocket_ui::i18n::Lang::En, pocket_ui::i18n::Lang::De] {
            let _l = pocket_ui::i18n::for_this_thread(lang);
            words::set(lang);
            for (w, h) in [(W, H), (640, 480)] {
                app.set_screen(w, h);
                for size in [TextSize::Normal, TextSize::Large] {
                    app.settings.style = Style::Retro;
                    app.settings.text_size = size;
                    app.restyle();
                    let tag = format!("{lang:?} {w}x{h} {size:?}");
                    let footer_slice = |buf: &[u32], app: &App| -> Vec<u32> {
                        let y0 = app.s(488) as usize;
                        buf[y0 * app.w as usize..].to_vec()
                    };

                    // Unstarred state on shelf and card (front + back).
                    let it = app.selected(s).unwrap();
                    assert!(!app.favourites.contains(&it.path));
                    assert!(app.shelf_hint_list(s, false).iter().any(|(k, v)| *k == "Y" && v == &t("Star")), "{tag}");
                    assert!(app.card_hint_list(s, &it, false, 0).iter().any(|(k, v)| *k == "Y" && v == &t("Star")), "{tag}");
                    assert!(app.card_hint_list(s, &it, true, 0).iter().any(|(k, v)| *k == "Y" && v == &t("Star")), "{tag}");

                    app.screen = Screen::Card(s);
                    let front_unstarred = footer_slice(&painted_at(&mut app), &app);
                    app.screen = Screen::Back(s, 2);
                    let back_unstarred = footer_slice(&painted_at(&mut app), &app);

                    // Star on card front -> hint flips to Unstar and footer pixels change on front AND back.
                    app.screen = Screen::Card(s);
                    assert!(app.key(Key::Y));
                    let it = app.selected(s).unwrap();
                    assert!(app.favourites.contains(&it.path));
                    assert!(app.shelf_hint_list(s, true).iter().any(|(k, v)| *k == "Y" && v == &t("Unstar")), "{tag}");
                    assert!(app.card_hint_list(s, &it, false, 0).iter().any(|(k, v)| *k == "Y" && v == &t("Unstar")), "{tag}");
                    assert!(app.card_hint_list(s, &it, true, 0).iter().any(|(k, v)| *k == "Y" && v == &t("Unstar")), "{tag}");
                    let front_starred = footer_slice(&painted_at(&mut app), &app);
                    assert_ne!(front_unstarred, front_starred, "{tag}: card front footer must repaint Y Unstar");
                    app.screen = Screen::Back(s, 2);
                    let back_starred = footer_slice(&painted_at(&mut app), &app);
                    assert_ne!(back_unstarred, back_starred, "{tag}: card back footer must repaint Y Unstar");

                    // Unstar on card back -> flips back to Star and restores unstarred footer pixels.
                    assert!(app.key(Key::Y));
                    let it = app.selected(s).unwrap();
                    assert!(!app.favourites.contains(&it.path));
                    assert!(app.card_hint_list(s, &it, true, 0).iter().any(|(k, v)| *k == "Y" && v == &t("Star")), "{tag}");
                    let back_restored = footer_slice(&painted_at(&mut app), &app);
                    assert_eq!(back_restored, back_unstarred, "{tag}: unstarring must restore Y Star pixels");
                }
            }
        }
        words::set(pocket_ui::i18n::Lang::En);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Opening Settings > RomM without `.pocket-mini/romm.json` shows a clear setup page instead of silently doing
    /// nothing (and starts zero network), while an absent host menu is hidden from Settings and Home hints.
    #[test]
    fn unconfigured_romm_explains_setup_and_missing_host_menu_is_hidden() {
        use crate::settings::{Category, Style, TextSize};
        let _env = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = temp("romm-setup-and-host-menu");
        let data = d.join(".pocket-mini");
        let mut app = App::on_card(gba_card(&d, &["Golden Sun"]), &data, Some(&d));
        app.wifi = true;
        app.allium_list = false;
        app.romm = crate::romm::Romm::load(&data);
        assert!(app.romm.config.is_none());

        // Host menu absent -> hidden from System & updates and Home footer.
        assert!(!crate::settings::category_rows(Category::System, app.has()).contains(&Row::Allium));
        assert!(!app.system_menu_items().contains(&MenuItem::Leave), "no way out to a host menu that is not there");

        // Host menu present -> visible in System & updates.
        app.allium_list = true;
        assert!(crate::settings::category_rows(Category::System, app.has()).contains(&Row::Allium));

        // Opening unconfigured RomM opens the setup page cleanly (no silent no-op, no network).
        let cat = Row::Romm.category();
        let row = crate::settings::category_rows(cat, app.has()).iter().position(|r| *r == Row::Romm).unwrap();
        app.screen = Screen::Settings(cat, row);
        assert!(app.key(Key::A), "A on unconfigured RomM must open the setup explanation");
        assert_eq!(app.screen, Screen::Romm(0));
        assert_eq!(app.romm.status(), crate::romm::Status::NotSetUp);
        assert!(!app.romm.busy());

        // Pressing A/Left/Right on the setup explanation does not mutate save sync or start downloads.
        let saves_before = app.settings.romm_saves;
        assert!(!app.key(Key::A));
        assert!(!app.key(Key::Left));
        assert!(!app.key(Key::Right));
        assert_eq!(app.settings.romm_saves, saves_before);
        assert_eq!(app.screen, Screen::Romm(0));

        // Renders cleanly with real instructional text and 0 edge bleed across 640x480 & 750x560, Normal & Large, EN & DE.
        for lang in [pocket_ui::i18n::Lang::En, pocket_ui::i18n::Lang::De] {
            let _l = pocket_ui::i18n::for_this_thread(lang);
            words::set(lang);
            for (w, h) in [(W, H), (640, 480)] {
                app.set_screen(w, h);
                for style in [Style::Retro, Style::Barlow] {
                    for size in [TextSize::Normal, TextSize::Large] {
                        app.settings.style = style;
                        app.settings.text_size = size;
                        app.restyle();
                        let (_, _, _, _, _, _, _, _, _, _, _, _, step1, step2, want_h, avail) = app.romm_setup_plan();
                        let buf = painted_at(&mut app);
                        let p = app.pal();
                        let tag = format!("{lang:?} {w}x{h} {style:?} {size:?}");
                        assert!(want_h <= avail, "{tag}: RomM setup instructions must fit without clipping (want={want_h}, avail={avail}, step1={step1:?}, step2={step2:?})");
                        assert_eq!(edges_clear(&buf, app.w, app.h, p.void), None, "{tag}: edge bleed");
                        let ink = buf[(app.s(110) * app.w) as usize..(app.s(470) * app.w) as usize]
                            .iter()
                            .filter(|&&c| c != p.void && c != p.pill && c != p.band)
                            .count();
                        assert!(ink > 1500, "{tag}: setup card must render readable instructions (ink={ink})");
                    }
                }
            }
        }
        words::set(pocket_ui::i18n::Lang::En);

        // B returns cleanly to Settings > Games & player on Row::Romm.
        assert!(app.key(Key::B));
        assert_eq!(app.screen, Screen::Settings(cat, row));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A download that got no answer says why in the game's own row, in every language the mini offers: never in another
    /// language's words, and the game's name stays whole beside it on both screens, in both letters and sizes.
    #[test]
    fn a_failed_download_says_why_in_every_language_beside_the_games_name() {
        use crate::settings::{Style, TextSize};
        use pocket_ui::romm::Failure;
        use std::sync::{Arc, Mutex};
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("romm-why");
        let mut app = App::new(gba_card(&d, &["Golden Sun"]), &d.join("data"));
        let game = crate::romm::Remote { id: 2, system: "gba".into(), file: "Mother 3.gba".into(), name: "Mother 3".into(), size: 1 << 20, md5: None };
        *app.romm.list.lock().unwrap() = Some(crate::romm::List { games: vec![game.clone()], skipped: 0 });
        *app.romm.status.lock().unwrap() = crate::romm::Status::Ready { synced: None };
        app.romm.config = Some(crate::romm::Config { server: "http://192.0.2.10:8080".into(), auth: crate::romm::Auth::Token("rmm_x".into()), device_id: None });
        app.screen = Screen::Romm(1);
        let mut seen = std::collections::HashSet::new();
        for lang in words::CHOICES.into_iter().flatten() {
            let _l = pocket_ui::i18n::for_this_thread(lang);
            words::set(lang);
            for why in [Failure::UnknownName, Failure::Untrusted] {
                let line = romm_words(&why);
                assert!(seen.insert(line.clone()), "{lang:?} {why:?} is said in another language: {line}");
                for (w, h) in [(W, H), (640, 480)] {
                    app.set_screen(w, h);
                    for style in [Style::Retro, Style::Barlow] {
                        for size in [TextSize::Normal, TextSize::Large] {
                            app.settings.style = style;
                            app.settings.text_size = size;
                            app.restyle();
                            let what = format!("{lang:?} {w}x{h} {style:?} {size:?}: {line}");
                            app.romm.download = None;
                            let before = painted_at(&mut app);
                            app.romm.download = Some(crate::romm::Download { game: game.clone(), progress: Default::default(), result: Arc::new(Mutex::new(Some(Err(why.clone())))) });
                            let after = painted_at(&mut app);
                            // The chosen row, from the page's own measures: the name's pixels stay, the words right of it change.
                            let (left, top) = (app.s(LEFT) + app.s(6), app.s(110) + app.s(52));
                            let px = app.px(25);
                            let end = left + app.text.width(Face::Title, px, "Mother 3");
                            let changed: Vec<i32> = (0..app.h).flat_map(|y| (0..app.w).map(move |x| (x, y))).filter(|(x, y)| before[(y * app.w + x) as usize] != after[(y * app.w + x) as usize]).inspect(|(_, y)| assert!((top..top + app.s(52)).contains(y), "{what}: something else on the page moved")).map(|(x, _)| x).collect();
                            let first = *changed.iter().min().unwrap_or_else(|| panic!("{what}: not on the page"));
                            assert!(first > end, "{what}: runs into the game's name, {first} is left of {end}");
                            assert_eq!(edges_clear(&after, app.w, app.h, &wall_of(&app)[..]), None, "{what}: something at the picture's edge");
                        }
                    }
                }
            }
        }
        words::set(pocket_ui::i18n::Lang::En);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A card with one game whose save here and RomM's wait for a choice, come about as on a handheld: an upload whose
    /// answer is lost, another handheld's save, and the upload arriving after all.
    fn two_saves_card(tag: &str) -> (PathBuf, PathBuf, crate::romm::mock::Server, crate::romm::Config) {
        use crate::romm::{mock, Auth, Config, Https};
        use pocket_ui::romm::Fetched;
        use pocket_ui::romm_net::{Answer, Net};
        /// RomM takes the upload, its answer never arrives.
        struct Lost<'a>(&'a Https);
        impl Net for Lost<'_> {
            fn call(&self, method: &str, url: &str, token: Option<&str>, json: Option<&str>) -> Answer {
                self.0.call(method, url, token, json)
            }
            fn fetch(&self, url: &str, token: &str, part: &std::path::Path, size: u64, stop: &std::sync::atomic::AtomicBool, progress: &(dyn Fn(u64) + Sync)) -> Fetched {
                self.0.fetch(url, token, part, size, stop, progress)
            }
            fn upload(&self, url: &str, token: &str, field: &str, name: &str, file: &std::path::Path) -> Answer {
                self.0.upload(url, token, field, name, file);
                Answer::none()
            }
        }
        let sd = temp(tag);
        let data = sd.join(".pocket-mini");
        std::fs::create_dir_all(sd.join("Roms/GBA")).unwrap();
        std::fs::write(sd.join("Roms/GBA/Golden Sun.gba"), b"GOLDEN-SUN-ROM").unwrap();
        let core = sd.join("RetroArch/.retroarch/cores/gpsp_libretro.so");
        std::fs::create_dir_all(core.parent().unwrap()).unwrap();
        std::fs::write(core, b"core").unwrap();
        let folder = crate::core::resolver::Resolver::new(&sd, &data).unwrap().selected("gba", &sd.join("Roms/GBA/Golden Sun.gba")).unwrap().saves;
        std::fs::create_dir_all(&folder).unwrap();
        let save = folder.join("Golden Sun.srm");
        let play = |bytes: &[u8], at: u64| {
            std::fs::write(&save, bytes).unwrap();
            std::fs::File::options().write(true).open(&save).unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(at)).unwrap();
        };
        let auth = Auth::Token("tok".into());
        let mut state = mock::State { auth: "Bearer tok".into(), ..Default::default() };
        state.platforms = r#"[{"id":7,"slug":"gba","fs_slug":"gba","name":"Game Boy Advance","rom_count":1}]"#.into();
        state.roms.insert(7, vec![mock::rom_json(1, "Golden Sun.gba", "Golden Sun", b"GOLDEN-SUN-ROM")]);
        let server = mock::start(state);
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join(crate::romm::CONFIG_FILE), format!(r#"{{"server":"{}","token":"tok"}}"#, server.url)).unwrap();
        let cfg = Config { server: server.url.clone(), auth, device_id: None };
        let net = Https::new(&cfg);
        let list = crate::romm::fetch_list(&net, &cfg.server, &["gba"], &|| false).unwrap();
        let local = crate::library::scan(&sd.join("Roms"));
        let games = crate::romm::matched(&list, &local);
        let gate = pocket_ui::romm_saves::Gate::default();
        let root = crate::knows::saves_root(&sd);
        let sync = |net: &dyn Net| crate::romm::sync_saves(net, &cfg, &data, &root, &games, &gate, &|| true);
        let elsewhere = |id: u64, bytes: &[u8], at: &str| server.state.lock().unwrap().saves.push((id, 1, bytes.to_vec(), at.into()));

        play(b"START", 1_800_000_000);
        assert_eq!(sync(&net).sent, 1);
        play(b"UNANSWERED", 1_800_000_100);
        assert_eq!(sync(&Lost(&net)).waiting, 1);
        // The mock stamps every upload 2030. Those so far lie in the past of what follows, a later one on top.
        for s in &mut server.state.lock().unwrap().saves {
            s.3 = "2028-01-01T00:00:00Z".into();
        }
        elsewhere(500, b"OTHER HANDHELD", "2029-01-01T00:00:00Z");
        assert_eq!(sync(&net).kept, 1);
        // The upload without an answer arrives after all and lies on top.
        elsewhere(501, b"UNANSWERED", "2029-02-01T00:00:00Z");
        assert_eq!(sync(&net).choose, ["Golden Sun"]);
        (sd, data, server, cfg)
    }

    /// Runs RomM once, as the shell's loop does.
    fn romm_run(app: &mut App, sd: &Path) {
        let (data, systems) = (app.data_dir.clone(), app.systems.clone());
        app.romm.tick(true, &data, sd, &systems, &|| true, |c| Box::new(crate::romm::Https::new(c)));
        let t0 = std::time::Instant::now();
        while app.romm.busy() && t0.elapsed() < std::time::Duration::from_secs(20) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(!app.romm.busy(), "the run ends");
    }

    /// The RomM page of a new start over that card.
    fn romm_page(sd: &Path, data: &Path) -> App {
        let mut app = App::new(crate::library::scan(&sd.join("Roms")), data);
        app.wifi = true;
        app.romm = crate::romm::Romm::load(data);
        app.set_screen(640, 480);
        app.screen = Screen::Romm(0);
        app
    }

    #[test]
    fn a_waiting_choice_is_on_the_romm_page_after_a_start_and_goes_once_settled() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let (sd, data, server, cfg) = two_saves_card("romm-two-start");
        let named = "Two different saves: Golden Sun";

        // A new start with no run yet, then one whose server does not answer.
        let mut app = romm_page(&sd, &data);
        assert_eq!(app.romm.status(), crate::romm::Status::NoWifi);
        assert_eq!(app.two_saves_lines().first().map(|l| l.0.as_str()), Some(named));
        let told = painted_at(&mut app);
        let waiting = std::mem::take(&mut *app.romm.choose.lock().unwrap());
        assert!(told != painted_at(&mut app), "on the page");
        *app.romm.choose.lock().unwrap() = waiting;
        app.romm.config.as_mut().unwrap().server = "http://127.0.0.1:1".into();
        romm_run(&mut app, &sd);
        assert!(matches!(app.romm.status(), crate::romm::Status::Failed(_)), "{:?}", app.romm.status());
        assert_eq!(app.two_saves_lines().first().map(|l| l.0.as_str()), Some(named));

        // A choice noted before names were kept is counted.
        std::fs::remove_file(data.join(crate::romm::CHOICE_NAMES)).unwrap();
        assert_eq!(romm_page(&sd, &data).two_saves_lines()[0].0, "Two different saves: 1");

        // Settled (RomM's newer saves are gone): the line goes, and stays gone after the next start.
        server.state.lock().unwrap().saves.retain(|s| s.0 < 501);
        app.romm.config = Some(cfg);
        app.romm.again();
        romm_run(&mut app, &sd);
        assert!(app.two_saves_lines().is_empty(), "{:?}", app.two_saves_lines());
        assert!(romm_page(&sd, &data).two_saves_lines().is_empty());
        std::fs::remove_dir_all(&sd).unwrap();
    }

    #[test]
    fn switching_the_save_sync_off_hides_the_choice_and_on_again_reads_it_anew() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let (sd, data, server, _) = two_saves_card("romm-two-switch");
        let mut app = romm_page(&sd, &data);
        romm_run(&mut app, &sd);
        assert!(!app.two_saves_lines().is_empty());

        app.key(Key::A);
        assert!(!app.settings.romm_saves);
        assert!(app.two_saves_lines().is_empty(), "off: nothing about saves");
        assert_eq!(app.romm.status(), crate::romm::Status::Ready { synced: None }, "the last run's words are gone");
        // RomM drops its newer saves meanwhile.
        server.state.lock().unwrap().saves.retain(|s| s.0 < 501);
        assert!(!app.romm.is_due(true), "off asks for no run");

        app.key(Key::A);
        assert!(app.settings.romm_saves && app.romm.is_due(true), "on asks for a run");
        romm_run(&mut app, &sd);
        assert!(app.two_saves_lines().is_empty(), "{:?}", app.two_saves_lines());
        std::fs::remove_dir_all(&sd).unwrap();
    }

    /// A game whose save here and RomM's wait for a choice is named on the RomM page, in every language, whole. The
    /// mini has no way to choose: a choice made on another handheld changes nothing here, taking RomM's newer saves away
    /// does, and this Pocket's save goes up.
    #[test]
    fn two_different_saves_are_named_on_the_romm_page_until_romm_drops_the_other() {
        use crate::romm::Https;
        use crate::settings::{Style, TextSize};
        use pocket_ui::romm_net::Net;
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let (sd, data, server, cfg) = two_saves_card("romm-two");
        let net = Https::new(&cfg);
        let list = crate::romm::fetch_list(&net, &cfg.server, &["gba"], &|| false).unwrap();
        let local = crate::library::scan(&sd.join("Roms"));
        let games = crate::romm::matched(&list, &local);
        let gate = pocket_ui::romm_saves::Gate::default();
        let root = crate::knows::saves_root(&sd);
        let save = crate::core::resolver::Resolver::new(&sd, &data).unwrap().selected("gba", &sd.join("Roms/GBA/Golden Sun.gba")).unwrap().saves.join("Golden Sun.srm");
        let play = |bytes: &[u8], at: u64| {
            std::fs::write(&save, bytes).unwrap();
            std::fs::File::options().write(true).open(&save).unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(at)).unwrap();
        };
        let sync = |net: &dyn Net| crate::romm::sync_saves(net, &cfg, &data, &root, &games, &gate, &|| true);
        let elsewhere = |id: u64, bytes: &[u8], at: &str| server.state.lock().unwrap().saves.push((id, 1, bytes.to_vec(), at.into()));
        let synced = sync(&net);
        assert_eq!((synced.choose.as_slice(), synced.waiting, synced.failed), (&["Golden Sun".to_string()][..], 0, 0), "{synced:?}");
        assert_eq!(saves_line(&synced), "Saves: 1 with two different saves");

        let mut app = App::new(crate::library::scan(&sd.join("Roms")), &data);
        app.romm.config = Some(cfg.clone());
        app.screen = Screen::Romm(0);
        for lang in words::CHOICES.into_iter().flatten() {
            let _l = pocket_ui::i18n::for_this_thread(lang);
            words::set(lang);
            for (w, h) in [(W, H), (640, 480)] {
                app.set_screen(w, h);
                for style in [Style::Retro, Style::Barlow] {
                    let mut normal = 0;
                    for size in [TextSize::Normal, TextSize::Large] {
                        app.settings.style = style;
                        app.settings.text_size = size;
                        app.restyle();
                        let what = format!("{lang:?} {w}x{h} {style:?} {size:?}");
                        *app.romm.status.lock().unwrap() = crate::romm::Status::Ready { synced: Some(crate::romm::Synced::default()) };
                        app.romm.choose.lock().unwrap().clear();
                        assert!(app.two_saves_lines().is_empty(), "{what}: nothing waits");
                        let quiet = painted_at(&mut app);
                        *app.romm.status.lock().unwrap() = crate::romm::Status::Ready { synced: Some(synced.clone()) };
                        *app.romm.choose.lock().unwrap() = crate::romm::waiting_choices(&data);
                        let lines = app.two_saves_lines();
                        let meaning = words::t("Not synced. This Pocket can't choose. Check the saves in RomM.");
                        let said = |names: bool| lines.iter().filter(|l| l.1 == names).map(|l| l.0.as_str()).collect::<Vec<_>>().join(" ");
                        assert_eq!(said(true), format!("{}: Golden Sun", words::t("Two different saves")), "{what}");
                        assert_eq!(said(false), meaning, "{what}: said whole");
                        assert!(lines.len() <= 5, "{what}: {lines:?}");
                        if lang != pocket_ui::i18n::Lang::En {
                            assert!(!lines[0].0.starts_with("Two different") && !meaning.starts_with("Not synced"), "{what}: in English");
                        }
                        let told = painted_at(&mut app);
                        assert!(told != quiet, "{what}: not on the page");
                        // From the first painted row that changed to the last: taller letters at Large. Below the header
                        // only: its clock may turn over between two pictures.
                        let below_header = app.s(100) as usize;
                        let changed: Vec<usize> = told.iter().zip(&quiet).enumerate().filter(|(_, (a, b))| a != b).map(|(i, _)| i / app.w as usize).filter(|y| *y >= below_header).collect();
                        let tall = changed.last().unwrap() - changed.first().unwrap();
                        // The one row (the save sync's) ends here: no letter of a line reaches into it.
                        let row_end = (app.s(110) + app.s(48)) as usize;
                        assert!(*changed.first().unwrap() >= row_end, "{what}: a line over the row");
                        // Clear of the button hints: they begin at 488 and paint over a line that runs under them.
                        let hints = app.s(484) as usize;
                        assert!(*changed.last().unwrap() < hints, "{what}: a line over the button hints");
                        let status = app.romm.status();
                        *app.romm.status.lock().unwrap() = crate::romm::Status::NoWifi;
                        app.romm.choose.lock().unwrap().clear();
                        let without = painted_at(&mut app);
                        *app.romm.choose.lock().unwrap() = crate::romm::waiting_choices(&data);
                        let with = painted_at(&mut app);
                        let differ: Vec<usize> = with.iter().zip(&without).enumerate().filter(|(_, (a, b))| a != b).map(|(i, _)| i / app.w as usize).filter(|y| *y >= below_header).collect();
                        let first = differ.first().copied();
                        assert!(first.is_some_and(|y| y >= row_end), "{what}: with no Wi-Fi a line over the row, {first:?}");
                        let last = differ.last().copied();
                        assert!(last.is_some_and(|y| y < hints), "{what}: with no Wi-Fi a line over the button hints, {last:?}");
                        assert_eq!(edges_clear(&with, app.w, app.h, &wall_of(&app)[..]), None, "{what}: with no Wi-Fi something at the picture's edge");
                        *app.romm.status.lock().unwrap() = status;
                        match size {
                            TextSize::Normal => normal = tall,
                            TextSize::Large => assert!(tall > normal, "{what}: {tall} rows, Normal {normal}"),
                        }
                        assert_eq!(edges_clear(&told, app.w, app.h, &wall_of(&app)[..]), None, "{what}: something at the picture's edge");
                    }
                }
            }
        }
        words::set(pocket_ui::i18n::Lang::En);

        // Another handheld plays on and its save becomes RomM's: this Pocket still differs.
        play(b"HERE, PLAYED ON", 1_800_000_200);
        elsewhere(502, b"CHOSEN ELSEWHERE", "2029-03-01T00:00:00Z");
        assert_eq!(sync(&net).choose, ["Golden Sun"]);
        // RomM's newer saves deleted there: this Pocket's save goes up.
        server.state.lock().unwrap().saves.retain(|s| s.0 < 501);
        let synced = sync(&net);
        assert_eq!((synced.choose.len(), synced.sent), (0, 1), "{synced:?}");
        assert_eq!(server.state.lock().unwrap().saves.last().unwrap().2, b"HERE, PLAYED ON");
        assert_eq!(std::fs::read(&save).unwrap(), b"HERE, PLAYED ON");
        std::fs::remove_dir_all(&sd).unwrap();
    }

    #[test]
    fn switching_the_save_sync_during_a_run_asks_for_another_and_the_settings_row_follows_the_switch() {
        use crate::romm::Https;
        use pocket_ui::romm::Fetched;
        use pocket_ui::romm_net::{Answer, Net};
        use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
        /// A server that answers only once it is let through: the run stays under way till then.
        struct Held(Https, std::sync::Arc<AtomicBool>);
        impl Net for Held {
            fn call(&self, method: &str, url: &str, token: Option<&str>, json: Option<&str>) -> Answer {
                while !self.1.load(SeqCst) {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                self.0.call(method, url, token, json)
            }
            fn fetch(&self, url: &str, token: &str, part: &std::path::Path, size: u64, stop: &AtomicBool, progress: &(dyn Fn(u64) + Sync)) -> Fetched {
                self.0.fetch(url, token, part, size, stop, progress)
            }
            fn upload(&self, url: &str, token: &str, field: &str, name: &str, file: &std::path::Path) -> Answer {
                self.0.upload(url, token, field, name, file)
            }
        }
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let (sd, data, _server, _) = two_saves_card("romm-two-busy");
        let mut app = romm_page(&sd, &data);
        let go = std::sync::Arc::new(AtomicBool::new(false));
        let (systems, held) = (app.systems.clone(), go.clone());
        app.romm.tick(true, &data, &sd, &systems, &|| true, |c| Box::new(Held(Https::new(c), held)));
        assert!(app.romm.busy());
        app.key(Key::A);
        app.key(Key::A);
        assert!(app.settings.romm_saves && !app.romm.is_due(true), "never two runs at once");
        go.store(true, SeqCst);
        let t0 = std::time::Instant::now();
        while app.romm.busy() && t0.elapsed() < std::time::Duration::from_secs(20) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(app.romm.is_due(true), "the switch during the run asks for another");

        // A run that synced ends after the sync was switched off: the Settings row says off.
        app.settings.romm_saves = false;
        *app.romm.status.lock().unwrap() = crate::romm::Status::Ready { synced: Some(crate::romm::Synced { same: 1, ..Default::default() }) };
        assert!(app.romm_about().starts_with("Save sync off · "), "{}", app.romm_about());
        // On, with no run since: not said to be off.
        app.settings.romm_saves = true;
        *app.romm.status.lock().unwrap() = crate::romm::Status::Ready { synced: None };
        assert!(app.romm_about().starts_with("Saves: next time · "), "{}", app.romm_about());
        std::fs::remove_dir_all(&sd).unwrap();
    }

    /// RomM 5.5.2: a game whose save matches but RomM holds others too (another slot, a newer save from another
    /// emulator) is said on the RomM page, never passed off as "in step".
    #[test]
    fn other_saves_on_romm_are_said_never_in_step() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        assert_eq!(saves_line(&crate::romm::Synced { same: 3, ..Default::default() }), "Saves in step with RomM");
        let line = saves_line(&crate::romm::Synced { same: 2, elsewhere: 1, ..Default::default() });
        assert_eq!(line, "Saves: 1 with other saves on RomM");
        let line = saves_line(&crate::romm::Synced { sent: 1, elsewhere: 2, ..Default::default() });
        assert_eq!(line, "Saves: 1 up, 2 with other saves on RomM");
    }

    fn held(key: Key) -> Press {
        Press { key, held: true }
    }

    fn press(key: Key) -> Press {
        Press { key, held: false }
    }

    /// Hold to scroll, as on pocket-ui 0.11.1: a held arrow walks Settings' rows and a list row's values (Colours),
    /// but a held Left, Right or A flips a switch or a two-way choice (Sounds, Clock) once, never back and forth while
    /// held; Quick settings' Wi-Fi switch never repeats, its Brightness slider does.
    #[test]
    fn held_buttons_walk_lists_and_sliders_but_never_flip_a_switch_twice() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("hold-repeat");
        let mut app = App::new(gba_card(&d, &["Advance Wars", "Golden Sun"]), &d.join("data"));
        let at = |app: &App, r: Row| cat_row(app.has(), r);
        // A switch: one press and six repeats of Right, then of A: each flips it once.
        app.screen = at(&app, Row::Sounds);
        assert!(app.settings.sounds);
        app.press_batch(&[press(Key::Right), held(Key::Right), held(Key::Right), held(Key::Right), held(Key::Right), held(Key::Right), held(Key::Right)]);
        assert!(!app.settings.sounds, "held Right switched Sounds off once");
        app.press_batch(&[press(Key::A), held(Key::A), held(Key::A), held(Key::A), held(Key::A)]);
        assert!(app.settings.sounds, "held A switched Sounds on once");
        // A two-way choice: Clock 24 or 12 hours.
        app.screen = at(&app, Row::ClockFormat);
        app.press_batch(&[press(Key::Right), held(Key::Right), held(Key::Right), held(Key::Right)]);
        assert_eq!(app.settings.clock, crate::settings::ClockFormat::H12);
        // A list of choices walks with the held button: Cocoa and four steps on.
        app.screen = at(&app, Row::Colours);
        app.press_batch(&[press(Key::Right), held(Key::Right), held(Key::Right), held(Key::Right)]);
        assert_eq!(app.settings.colours, crate::settings::Colours::Rose);
        // The rows themselves: a held Down walks them.
        let Screen::Settings(cat, first) = at(&app, Row::Colours) else { unreachable!() };
        app.screen = Screen::Settings(cat, first);
        app.press_batch(&[press(Key::Down), held(Key::Down), held(Key::Down)]);
        assert_eq!(app.screen, Screen::Settings(cat, first + 3));
        // Quick settings: the slider repeats, the switches do not.
        app.wifi = true;
        app.screen = Screen::QuickSettings(0);
        let rows = app.quick_rows();
        for (i, row) in rows.iter().enumerate() {
            app.screen = Screen::QuickSettings(i);
            assert_eq!(app.held_acts(Key::Right), matches!(row, QuickRow::Brightness | QuickRow::DefaultLook), "{row:?}");
            assert!(!app.held_acts(Key::A), "{row:?}");
        }
        // Every Settings row: Left and Right repeat exactly on the rows that walk three values or more.
        let has = crate::settings::Has { wifi: true, screenscraper: true, home: true, onion: false, allium_services: true, host_menu: true, light: true };
        for cat in crate::settings::categories(has) {
            for (r, row) in crate::settings::category_rows(cat, has).into_iter().enumerate() {
                app.screen = Screen::Settings(cat, r);
                let lists = matches!(row, Row::Brightness | Row::Language | Row::Colours | Row::Companion | Row::Sleep | Row::ShelfSpace | Row::PlayerPicture | Row::PlayerLook);
                assert_eq!(app.held_acts(Key::Right) && app.held_acts(Key::Left), lists, "{row:?}");
                assert!(app.held_acts(Key::Down) && app.held_acts(Key::Up), "{row:?}");
            }
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A held button never carries into the page its press opened: Up on a game's card opens its "Where was I?"
    /// keyboard and the repeats do not move on in it; Down opens Saves & check and the repeats do not walk its actions.
    /// On the shelf the same held Right walks the games.
    #[test]
    fn a_held_button_does_not_carry_into_the_page_it_opened() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("hold-page");
        let mut app = App::new(gba_card(&d, &["Advance Wars", "Golden Sun", "Metroid Fusion", "Minish Cap"]), &d.join("data"));
        let shelf = Shelf::System(0);
        app.screen = Screen::Shelf(shelf);
        let was = app.sel[slot(shelf)];
        app.press_batch(&[press(Key::Right), held(Key::Right), held(Key::Right)]);
        assert_eq!(app.sel[slot(shelf)], was + 3, "a held Right walks the shelf");
        app.screen = Screen::Card(shelf);
        app.press_batch(&[press(Key::Up), held(Key::Up), held(Key::Up)]);
        assert_eq!(app.screen, Screen::Note(shelf));
        let kb = app.note_kb.as_ref().expect("the keyboard is open");
        let fresh = crate::whereami::keyboard(None);
        assert_eq!((kb.row, kb.col), (fresh.row, fresh.col), "the held Up stayed on the card");
        app.note_kb = None;
        app.screen = Screen::Card(shelf);
        app.press_batch(&[press(Key::Down), held(Key::Down), held(Key::Down)]);
        assert_eq!(app.screen, Screen::Care(shelf, 0), "the held Down stayed on the card");
        // A new press on the page it opened acts as ever.
        app.press_batch(&[press(Key::Down)]);
        assert_eq!(app.screen, Screen::Care(shelf, 1));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Settings > Look & sound > Clock on 12 hours: the time at the top reads "2:55 PM", Connections' clock line too,
    /// and every page's top line ends before it: on the Mini Plus in Retro Large and German, Settings' crumb, Search
    /// with a long console name and Saves & check with a long game name leave a gap of the page before the time.
    #[test]
    fn twelve_hours_at_the_top_and_every_top_line_ends_before_it() {
        let _env = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("POCKET_MINI_CLOCK", "14:55");
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::De);
        words::set(pocket_ui::i18n::Lang::De);
        let d = temp("twelve");
        let long = "The Legend of Zelda The Minish Cap and Four Swords Adventures Edition";
        let mut app = App::new(gba_card(&d, &["Advance Wars", long]), &d.join("data"));
        assert_eq!(app.clock_text(), "14:55");
        app.settings.clock = crate::settings::ClockFormat::H12;
        assert_eq!(app.clock_text(), "2:55 PM");
        assert_eq!(crate::settings::clock_words(crate::settings::ClockFormat::H12, 0, 5), "12:05 AM");
        assert_eq!(crate::settings::clock_words(crate::settings::ClockFormat::H12, 12, 0), "12:00 PM");
        assert_eq!(crate::settings::clock_words(crate::settings::ClockFormat::H24, 9, 7), "09:07");
        let shelf = Shelf::System(0);
        app.sel[slot(shelf)] = 1;
        app.search.system = Some(0);
        for (w, h) in [(640u32, 480u32), (750, 560)] {
            for style in [crate::settings::Style::Retro, crate::settings::Style::Barlow] {
                for size in [crate::settings::TextSize::Normal, crate::settings::TextSize::Large] {
                    (app.settings.style, app.settings.text_size) = (style, size);
                    app.restyle();
                    app.set_screen(w, h);
                    for screen in [cat_row(app.has(), Row::ClockFormat), Screen::Search, Screen::Care(shelf, 0), Screen::Home] {
                        app.screen = screen;
                        let buf = painted_at(&mut app);
                        let now = app.clock_text();
                        let (x0, y0, _, bh) = app.clock_bounds(&now, app.battery.now());
                        let gap = app.s(6);
                        let void = app.pal().void;
                        let wall = wall_of(&app);
                        for y in y0..y0 + bh {
                            for x in (x0 - gap).max(0)..x0 {
                                let i = (y * app.w + x) as usize;
                                assert!(buf[i] == void || buf[i] == wall[i], "{w}x{h} {style:?} {size:?} {screen:?}: ink at ({x}, {y}) runs into the time");
                            }
                        }
                    }
                }
            }
        }
        std::env::remove_var("POCKET_MINI_CLOCK");
        words::set(pocket_ui::i18n::Lang::En);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Home's Continue after two weeks away: the game's "Where was I?" line shows in the header, in the amber the
    /// card gives it; three days after the last play, or without a line, the header is as it was.
    #[test]
    fn continue_shows_the_where_was_i_line_after_two_weeks_away() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("remind");
        let systems = gba_card(&d, &["Golden Sun"]);
        let rom = systems[0].games[0].path.clone();
        let data = d.join("data");
        let mut app = App::new(systems, &data);
        app.recents.record("gba", "Golden Sun", &rom, 3600);
        app.remake();
        app.home_sel = app.home_entries().iter().position(|e| *e == Shelf::Continue).unwrap();
        app.screen = Screen::Home;
        let amber = |app: &mut App| {
            let buf = painted_at(app);
            let a = app.pal().amber;
            buf.iter().filter(|&&p| p == a).count()
        };
        let now = pocket_ui::play_time::now_secs();
        // Both screens, both letters and both sizes: Large letters keep the line too (the line about the game moves up
        // under the title to make room).
        for (w, h) in [(750u32, 560u32), (640, 480)] {
            for style in [crate::settings::Style::Retro, crate::settings::Style::Barlow] {
                for size in [crate::settings::TextSize::Normal, crate::settings::TextSize::Large] {
                    (app.settings.style, app.settings.text_size) = (style, size);
                    app.restyle();
                    app.set_screen(w, h);
                    let tag = format!("{w}x{h} {style:?} {size:?}");
                    let mut base = None;
                    for (days, line) in [(15, false), (3, true), (15, true), (14, true)] {
                        app.recents.list[0].last_played = now - days * 86_400 - 60;
                        let _ = std::fs::remove_dir_all(data.join("where"));
                        if line {
                            crate::whereami::write(&data, &rom, "Water Temple: small key behind the falls").unwrap();
                        }
                        app.where_line = None;
                        app.rev = app.rev.wrapping_add(1);
                        let shown = amber(&mut app);
                        let base = *base.get_or_insert(shown);
                        if days >= 14 && line {
                            assert!(shown > base + 40, "{tag}: {days} days, line {line}: {shown} amber pixels, {base} without");
                        } else {
                            assert_eq!(shown, base, "{tag}: {days} days, line {line}: the header as without a line");
                        }
                    }
                }
            }
        }
        assert!(crate::whereami::remind(now - 14 * 86_400, now));
        assert!(!crate::whereami::remind(now - 14 * 86_400 + 1, now));
        assert!(!crate::whereami::remind(now + 3600, now), "a clock set back never reminds");
        assert!(!crate::whereami::remind(0, now));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The screens the new windows are checked on: both Miyoo pictures, both letters, both sizes.
    fn each_look(app: &mut App, mut check: impl FnMut(&mut App, &str)) {
        for (w, h) in [(750u32, 560u32), (640, 480)] {
            for style in [crate::settings::Style::Retro, crate::settings::Style::Barlow] {
                for size in [crate::settings::TextSize::Normal, crate::settings::TextSize::Large] {
                    (app.settings.style, app.settings.text_size) = (style, size);
                    app.restyle();
                    app.set_screen(w, h);
                    app.rev = app.rev.wrapping_add(1);
                    check(app, &format!("{w}x{h} {style:?} {size:?}"));
                }
            }
        }
    }

    /// A window painted on the screen: inside the picture, its words ending inside it, clear of the button bar
    /// (`hints` at 488 of 560), nothing at the picture's edges. Proof pictures (JPEG-sized PNGs are made from them) with
    /// `POCKET_MINI_WRITE_PROOFS`.
    fn panel_fits(app: &mut App, tag: &str, name: &str) {
        app.panel_laid = None;
        let buf = painted_at(app);
        let (top, bottom, end) = app.panel_laid.unwrap_or_else(|| panic!("{tag}: no window painted"));
        assert!(top >= app.s(40), "{tag}: the window starts under the clock ({top})");
        assert!(end <= bottom, "{tag}: the words end at {end}, the window at {bottom}");
        assert!(bottom <= app.s(488), "{tag}: the window ({bottom}) reaches into the button bar");
        let edge = edges_clear(&buf, app.w, app.h, app.pal().void);
        assert!(edge.is_none() || app.firefly_wall(), "{tag}: ink at the picture's edge {edge:?}");
        if let Ok(out) = std::env::var("POCKET_MINI_WRITE_PROOFS") {
            write_test_png(&PathBuf::from(out).join(format!("{name}-{}.png", tag.replace(' ', "-"))), &buf, app.w as u32, app.h as u32);
        }
    }

    /// MENU on Home opens pocket-ui mini's own menu, never ends the app: Continue, back to the shelf, Settings, Device,
    /// the setup guide and the way out, which hands over to the system's menu only when chosen. Without a host menu
    /// there is no way out row; MENU or B close the menu. (Revert-proof: with MENU on Home handing over at once, the
    /// first assertions fail.)
    #[test]
    fn menu_on_home_opens_the_own_menu_and_leaving_is_a_choice() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("system-menu");
        let systems = gba_card(&d, &["Golden Sun", "Advance Wars"]);
        let gs = systems[0].games[0].path.clone();
        let mut app = App::new(systems, &d.join("data"));
        app.allium_list = true;
        app.recents.record("gba", "Golden Sun", &gs, 600);
        app.remake();
        assert!(app.key(Key::Menu), "MENU on Home changes the screen");
        assert!(!app.to_allium, "MENU on Home never ends the app");
        assert_eq!(app.screen, Screen::SystemMenu(0));
        assert_eq!(app.system_menu_items(), vec![MenuItem::Continue, MenuItem::Shelf, MenuItem::Settings, MenuItem::Device, MenuItem::Setup, MenuItem::Leave]);
        each_look(&mut app, |app, tag| panel_fits(app, tag, "menu"));
        app.set_screen(750, 560);
        assert!(app.key(Key::Menu));
        assert_eq!(app.screen, Screen::Home, "MENU again closes it");
        // Every row does what it says.
        let open = |app: &mut App, item: MenuItem| {
            app.screen = Screen::Home;
            app.key(Key::Menu);
            let at = app.system_menu_items().iter().position(|i| *i == item).unwrap();
            for _ in 0..at {
                app.key(Key::Down);
            }
            app.key(Key::A)
        };
        open(&mut app, MenuItem::Settings);
        assert_eq!(app.screen, Screen::SettingsHub(0));
        open(&mut app, MenuItem::Device);
        assert_eq!(app.screen, Screen::Settings(crate::settings::Category::Device, 0));
        open(&mut app, MenuItem::Setup);
        assert_eq!(app.screen, Screen::Setup(0, 0));
        open(&mut app, MenuItem::Shelf);
        assert_eq!(app.screen, Screen::Home);
        open(&mut app, MenuItem::Continue);
        assert_eq!(app.screen, Screen::Insert(Shelf::Continue), "Continue goes straight into the game");
        assert!(!app.to_allium);
        open(&mut app, MenuItem::Leave);
        assert!(app.to_allium, "Exit to Allium hands over, chosen on purpose");
        // No host menu: no way out row, and nothing ever hands over.
        let mut app = App::new(gba_card(&d, &["A"]), &d.join("data2"));
        app.allium_list = false;
        assert!(app.key(Key::Menu));
        assert!(!app.system_menu_items().contains(&MenuItem::Leave));
        assert!(!app.system_menu_items().contains(&MenuItem::Continue), "nothing played: no Continue row");
        for _ in 0..8 {
            app.key(Key::Down);
        }
        app.key(Key::B);
        assert_eq!(app.screen, Screen::Home);
        assert!(!app.to_allium);
        assert!(app.home_hints(Shelf::System(0)).iter().any(|(k, v)| *k == "MENU" && *v == t("Menu")), "the bar names the menu");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The first-start guide: three pages (language and look, companion, built-in player), Left and Right change the
    /// real settings, A goes on, B back, START skips; finished or skipped it is kept as done and never offered again. A
    /// settings file from before the guide counts as done. Allium's home screen is explained, never switched on.
    #[test]
    fn the_setup_guide_has_three_pages_comes_once_and_never_switches_the_home_screen() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("setup-guide");
        let data = d.join("data");
        let base = d.join(".allium");
        std::fs::create_dir_all(base.join("bin")).unwrap();
        std::fs::write(base.join("bin/allium-launcher"), b"allium's own launcher").unwrap();
        let mut app = App::new(gba_card(&d, &["Golden Sun"]), &data);
        app.home = Some(base.clone());
        assert!(!app.settings.setup_done, "a new card is not set up");
        assert!(app.offer_setup());
        assert_eq!(app.screen, Screen::Setup(0, 0));
        assert_eq!(SETUP_PAGES.len(), 3);
        each_look(&mut app, |app, tag| {
            for page in 0..3u8 {
                app.screen = Screen::Setup(page, 0);
                panel_fits(app, tag, &format!("setup{}", page + 1));
            }
        });
        let english = app.setup_notes(2);
        for lang in words::CHOICES.into_iter().flatten() {
            let _l = pocket_ui::i18n::for_this_thread(lang);
            let notes = app.setup_notes(2);
            assert!(notes.iter().any(|(note, _)| note.contains("MENU")));
            if lang != pocket_ui::i18n::Lang::En {
                assert!(notes.iter().zip(&english).all(|(local, en)| local != en), "{lang:?}: {notes:?}");
            }
            each_look(&mut app, |app, tag| panel_fits(app, tag, &format!("player-{lang:?}")));
        }
        app.set_screen(750, 560);
        app.screen = Screen::Setup(0, 0);
        let (lang0, colours0) = (app.settings.lang, app.settings.colours);
        app.key(Key::Right);
        assert_ne!(app.settings.lang, lang0, "Right on Language changes it");
        app.key(Key::Down);
        app.key(Key::Right);
        assert_ne!(app.settings.colours, colours0, "Right on Colours changes them");
        app.settings.lang = lang0;
        words::set(pocket_ui::i18n::Lang::En);
        assert!(app.key(Key::A));
        assert_eq!(app.screen, Screen::Setup(1, 0));
        let pet0 = app.settings.companion;
        app.key(Key::Right);
        assert_ne!(app.settings.companion, pet0, "Right on Companion picks another");
        app.key(Key::A);
        assert_eq!(app.screen, Screen::Setup(2, 0));
        app.key(Key::B);
        assert_eq!(app.screen, Screen::Setup(1, 0), "B goes a page back");
        app.key(Key::A);
        let notes: Vec<String> = app.setup_notes(2).into_iter().map(|(n, _)| n).collect();
        assert!(notes[0].contains("GBA") && notes[0].contains("SNES") && notes[0].contains("Mega Drive"), "{notes:?}");
        assert!(notes.iter().any(|n| n.contains("MENU pauses") && n.contains("separate saves") && n.contains("system launcher") && n.contains("original save")), "{notes:?}");
        assert!(notes.iter().any(|n| n.contains("at power on") && n.contains("stays off")), "Allium's home screen explained: {notes:?}");
        assert!(app.settings.builtin_player, "a new install plays in the built-in player");
        // Every row of every page walked both ways: the home screen is never switched on.
        for page in 0..3u8 {
            for r in 0..SETUP_PAGES[page as usize].len() {
                app.screen = Screen::Setup(page, r);
                app.key(Key::Right);
                app.key(Key::Left);
            }
        }
        assert!(!crate::home::is_on(&base), "the guide never switches the home screen");
        assert_eq!(std::fs::read(base.join("bin/allium-launcher")).unwrap(), b"allium's own launcher");
        app.screen = Screen::Setup(2, 0);
        app.key(Key::Right);
        assert!(!app.settings.builtin_player, "Right on the last page switches the player off when chosen");
        app.key(Key::Right);
        assert!(app.settings.builtin_player, "and on again");
        app.key(Key::A);
        assert_eq!(app.screen, Screen::Home);
        assert!(crate::settings::Settings::load(&data).setup_done, "kept as done");
        assert!(!app.offer_setup(), "never offered again");
        // Skipped with START on the first page: done too, the player as it was.
        let mut skip = App::new(gba_card(&d, &["Golden Sun"]), &d.join("data-skip"));
        assert!(skip.offer_setup());
        skip.key(Key::Start);
        assert_eq!(skip.screen, Screen::Home);
        assert!(crate::settings::Settings::load(&d.join("data-skip")).setup_done && skip.settings.builtin_player);
        // A player from before the guide (a settings file without the marker): never asked.
        let old = d.join("data-old");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("settings.json"), r#"{"sounds":false,"colours":"Olive"}"#).unwrap();
        let mut was = App::new(gba_card(&d, &["Golden Sun"]), &old);
        assert!(was.settings.setup_done && !was.offer_setup(), "an existing player never sees it unasked");
        std::fs::write(old.join("settings.json"), r#"{"sounds":false,"setup_done":false}"#).unwrap();
        assert!(!crate::settings::Settings::load(&old).setup_done, "a file that says not done is believed");
        // OnionOS has no Allium home screen to explain.
        app.onion = true;
        assert!(!app.setup_notes(2).iter().any(|(n, _)| n.contains("at power on")));
        words::set(pocket_ui::i18n::Lang::En);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Continue on Home offers the three games played last (Up and Down), each with the picture of where it was left
    /// and its "Where was I?" line; A plays the one chosen. Only the chosen one's picture is ever made, one held at a
    /// time (128 MB: nothing decoded ahead). (Revert-proof: with all three pictures made at once, the load count fails.)
    #[test]
    fn continue_offers_three_games_on_home_and_makes_only_the_chosen_picture() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("continue-three");
        let names = ["Golden Sun", "Advance Wars", "Metroid Fusion", "Mother 3"];
        let colours: [[u8; 3]; 4] = [[200, 30, 30], [30, 200, 30], [30, 30, 200], [200, 200, 30]];
        let systems = gba_card(&d, &names);
        let data = d.join("data");
        let core = d.join("RetroArch/.retroarch/cores/gpsp_libretro.so");
        std::fs::create_dir_all(core.parent().unwrap()).unwrap();
        std::fs::write(&core, b"core").unwrap();
        let states = d.join("Saves/CurrentProfile/states/gpSP");
        for (n, c) in names.iter().zip(colours) {
            std::fs::create_dir_all(&states).unwrap();
            std::fs::write(states.join(format!("{n}.state.auto")), b"state").unwrap();
            solid_png(&states.join(format!("{n}.state.auto.png")), 240, 160, c);
        }
        let paths: Vec<PathBuf> = systems[0].games.iter().map(|g| g.path.clone()).collect();
        let mut app = App::on_card(systems, &data, Some(&d));
        // The system launcher's own resume pictures: the built-in player's way has its own Continue tests.
        app.settings.builtin_player = false;
        for i in (0..4).rev() {
            app.recents.record("gba", names[i], &paths[i], 600);
        }
        assert_eq!(app.recents.list[0].path, paths[0]);
        app.remake();
        app.home_sel = app.home_entries().iter().position(|e| *e == Shelf::Continue).unwrap();
        app.screen = Screen::Home;
        assert_eq!(app.continue_loads, 0, "nothing made before Home is painted");
        let rgb = |c: [u8; 3]| (u32::from(c[0]) << 16) | (u32::from(c[1]) << 8) | u32::from(c[2]);
        let shows = |buf: &[u32], c: [u8; 3]| buf.iter().filter(|&&p| p & 0xffffff == rgb(c)).count();
        let buf = painted_at(&mut app);
        assert_eq!(app.continue_loads, 1, "one picture: the chosen game's");
        assert!(shows(&buf, colours[0]) > 2000, "where Golden Sun was left");
        let _ = painted_at(&mut app);
        assert_eq!(app.continue_loads, 1, "painted again: the held picture, nothing made again");
        let keys = app.home_hints(Shelf::Continue);
        let (shown, ..) = app.fit_hints(&keys);
        assert!(shown.iter().any(|(k, _)| k == "MENU"), "the menu stays on the bar: {shown:?}");
        for (step, want) in [(1usize, 1usize), (2, 2), (3, 0)] {
            assert!(app.key(Key::Down));
            assert_eq!(app.continue_at, want);
            let buf = painted_at(&mut app);
            assert_eq!(app.continue_loads, 1 + step as u32, "one picture made per move, step {step}");
            assert_eq!(app.continue_shot.as_ref().map(|(p, _)| p.clone()), Some(paths[want].clone()), "the one held is the chosen game's");
            assert!(shows(&buf, colours[want]) > 2000, "step {step}: its picture shows");
            if let Ok(out) = std::env::var("POCKET_MINI_WRITE_PROOFS") {
                write_test_png(&PathBuf::from(out).join(format!("continue-750x560-scene{}.png", want + 1)), &buf, app.w as u32, app.h as u32);
            }
            for other in (0..4).filter(|o| *o != want) {
                assert_eq!(shows(&buf, colours[other]), 0, "step {step}: no other game's picture ({other})");
            }
        }
        assert_eq!(app.continue_peak, 1, "the old picture let go before the next is read: never two at once");
        assert_eq!(app.continue_loads, 4);
        // The fourth game played is not on Continue (three at most): Up from the first goes to the third.
        app.key(Key::Up);
        assert_eq!(app.continue_at, 2);
        // An older game's "Where was I?" line shows at once (the last one's after two weeks away, as before).
        let amber = |app: &mut App| {
            let buf = painted_at(app);
            let a = app.pal().amber;
            buf.iter().filter(|&&p| p == a).count()
        };
        app.continue_at = 1;
        app.sel[slot(Shelf::Continue)] = 1;
        app.where_line = None;
        app.rev = app.rev.wrapping_add(1);
        let without = amber(&mut app);
        crate::whereami::write(&data, &paths[1], "Next: the Green Earth campaign").unwrap();
        app.where_line = None;
        app.rev = app.rev.wrapping_add(1);
        assert!(amber(&mut app) > without + 40, "the second game's line shows under its title");
        // A plays the chosen game, at once.
        assert!(app.key(Key::A));
        assert_eq!(app.screen, Screen::Insert(Shelf::Continue));
        let mut t = 0;
        while app.step() {
            t += 100;
            app.clock = Some(std::time::Duration::from_millis(t));
            let _ = painted_at(&mut app);
            assert!(t < 5000);
        }
        assert_eq!(app.start.as_ref().map(|i| i.path.clone()), Some(paths[1].clone()), "the game chosen on Continue starts");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The Continue carousel keeps its controls beside the position in every letter style and size.
    #[test]
    fn the_continue_carousel_shows_its_place_in_every_look() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("continue-place");
        let names = ["Mother 3", "Monomyth", "EarthBound"];
        let systems = gba_card(&d, &names);
        let core = d.join("RetroArch/.retroarch/cores/gpsp_libretro.so");
        std::fs::create_dir_all(core.parent().unwrap()).unwrap();
        std::fs::write(&core, b"core").unwrap();
        let states = d.join("Saves/CurrentProfile/states/gpSP");
        std::fs::create_dir_all(&states).unwrap();
        for (n, c) in names.iter().zip([[200u8, 30, 30], [30, 200, 30], [30, 30, 200]]) {
            std::fs::write(states.join(format!("{n}.state.auto")), b"state").unwrap();
            solid_png(&states.join(format!("{n}.state.auto.png")), 240, 160, c);
        }
        let paths: Vec<PathBuf> = systems[0].games.iter().map(|g| g.path.clone()).collect();
        let mut app = App::on_card(systems, &d.join("data"), Some(&d));
        for i in (0..3).rev() {
            app.recents.record("gba", names[i], &paths[i], 4 * 3600 + 1800);
        }
        app.remake();
        app.home_sel = app.home_entries().iter().position(|e| *e == Shelf::Continue).unwrap();
        app.screen = Screen::Home;
        let mut missing = Vec::new();
        each_look(&mut app, |app, tag| {
            let buf = painted_at(app);
            let right = app.w - app.s(28);
            let count = app.items(Shelf::Continue).len();
            let (_, (fw, _), kicker, title, meta, knows) = app.home_header_parts(Shelf::Continue, count, right);
            let px = app.tpx(Face::Body, 21);
            let room = right - app.game_text_x(fw);
            let wide = app.text.width(Face::Body, px, &meta);
            assert!(wide <= room, "{tag}: {meta:?} is {wide} px, the line has {room}");
            let laid = app.header_lines(&kicker, &title, &meta, knows.as_deref(), room, app.h);
            let line = &laid.lines[0].4;
            if !line.ends_with("↑/↓ 1/3") || app.key_width(laid.lines[0].1, line) > room {
                missing.push(format!("{tag}: {line:?}"));
            }
            let edge = edges_clear(&buf, app.w, app.h, app.pal().void);
            assert!(edge.is_none() || app.firefly_wall(), "{tag}: ink at the picture's edge {edge:?}");
            if let Ok(out) = std::env::var("POCKET_MINI_WRITE_PROOFS") {
                write_test_png(&PathBuf::from(out).join(format!("continue-place-{}.png", tag.replace(' ', "-"))), &buf, app.w as u32, app.h as u32);
            }
        });
        assert!(missing.is_empty(), "the carousel gives no place: {missing:#?}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A game that does not start says why on the screen at once: the reason, what the Game check finds missing, and
    /// which way can still play it, never only a line in the log. A or B close it; after a failed built-in start, A
    /// still starts the system's way. (Revert-proof: without the start help the page has no finding.)
    #[test]
    fn a_failed_start_says_why_on_the_screen_with_what_the_check_found() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("start-help");
        let mut systems = gba_card(&d, &["Golden Sun"]);
        let broken = d.join("Roms/GBA/Broken.gba");
        std::fs::write(&broken, b"").unwrap();
        systems[0].games.push(Game { name: "Broken".into(), path: broken.clone() });
        let mut app = App::on_card(systems, &d.join("data"), Some(&d));
        let it = app.items(Shelf::System(0)).iter().find(|i| i.path == broken).cloned().unwrap();
        app.start_failed(&it, "Allium has no emulator set up for this game");
        let help = app.start_help.clone().expect("the start help is shown");
        assert_eq!(help.title, "Broken");
        assert_eq!(help.reason, "Allium has no emulator set up for this game");
        assert!(help.lines.iter().any(|(l, s)| *l == crate::gamecheck::Level::Problem && s.contains("The game file is empty")), "{:?}", help.lines);
        assert!(help.lines.len() <= START_HELP_LINES);
        each_look(&mut app, |app, tag| panel_fits(app, tag, "start-help"));
        app.set_screen(750, 560);
        let buf = painted_at(&mut app);
        assert!(buf.iter().filter(|&&p| p == app.pal().amber).count() > 200, "the reason and the problem in amber");
        assert!(!app.key(Key::Left), "other buttons wait");
        assert!(app.key(Key::B));
        assert!(app.start_help.is_none() && app.screen == Screen::Home);
        // A failed start in the built-in player: the same page, with the system's way on A.
        app.recents.record("gba", "Broken", &broken, 0);
        app.remake();
        app.recover("Game could not start".into(), Some(FailedGame::of(&it)));
        let help = app.start_help.clone().unwrap();
        assert!(help.way.as_deref().is_some_and(|w| w.contains("system's own launcher")));
        assert!(help.lines.iter().any(|(_, s)| s.contains("The game file is empty")));
        panel_fits(&mut app, "750x560 failure", "start-failure");
        assert!(app.key(Key::A));
        let Screen::Insert(s) = app.screen else { panic!("A starts it") };
        assert_eq!(app.selected(s).map(|i| i.path.clone()), Some(broken.clone()));
        assert!(app.system_once && app.start_help.is_none() && app.failure.is_none() && app.failed.is_none());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A failed start's page belongs to exactly the game that failed (its file, system and title), never to whatever
    /// is first on Continue: its diagnosis names that game and A starts that game, found by its file. A game whose file
    /// is gone (a scene card's game removed from the card) gets the page with no A at all: nothing else ever starts.
    /// (Revert-proof: taking Continue's first for the page and its A starts "Golden Sun" and shows its name.)
    #[test]
    fn a_failed_start_never_starts_another_game() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("failed-exact");
        let systems = gba_card(&d, &["Golden Sun", "Advance Wars", "Metroid Fusion"]);
        let paths: Vec<PathBuf> = systems[0].games.iter().map(|g| g.path.clone()).collect();
        let mut app = App::on_card(systems, &d.join("data"), Some(&d));
        app.set_screen(750, 560);
        // Continue's first is Golden Sun; Advance Wars is the one that failed.
        app.recents.record("gba", "Advance Wars", &paths[1], 0);
        app.recents.record("gba", "Golden Sun", &paths[0], 0);
        app.remake();
        assert_eq!(app.recents.list[0].path, paths[0]);
        let it = app.items(Shelf::System(0)).iter().find(|i| i.path == paths[1]).cloned().unwrap();
        app.recover("Core stopped during launch".into(), Some(FailedGame::of(&it)));
        assert_eq!(app.start_help.as_ref().map(|h| h.title.as_str()), Some("Advance Wars"), "the page names the game that failed");
        // Continue changes order before A (the index read again): A still starts the failed game.
        app.recents.record("gba", "Metroid Fusion", &paths[2], 0);
        app.remake();
        assert!(app.key(Key::A));
        let Screen::Insert(s) = app.screen else { panic!("A starts the failed game") };
        assert_eq!(app.selected(s).map(|i| i.path.clone()), Some(paths[1].clone()), "the failed game, not Continue's first");
        assert!(app.system_once);

        // A scene's game removed from the card: "Game not found", that game's file named, A starts nothing.
        app.screen = Screen::Home;
        app.system_once = false;
        let gone = d.join("Roms/GBA/Private Scene.gba");
        app.choose_game(&gone, "gpsp".into());
        assert_eq!(app.failure.as_deref(), Some("Game not found"));
        let help = app.start_help.clone().expect("the page for the missing game");
        assert_eq!(help.title, "Private Scene");
        assert!(help.way.is_none(), "no other way offered for a game that is not there");
        assert!(help.lines.iter().any(|(_, l)| l.contains("The game file is missing")), "{:?}", help.lines);
        let _ = painted_at(&mut app);
        assert!(!app.key(Key::A), "A starts nothing");
        assert_eq!(app.screen, Screen::Home);
        assert!(!app.system_once && app.failure.is_some());
        assert!(app.key(Key::B));
        assert!(app.failure.is_none() && app.failed.is_none());

        // A game removed after the page opened: A starts nothing either.
        app.recover("Game could not start".into(), Some(FailedGame::of(&it)));
        std::fs::remove_file(&paths[1]).unwrap();
        assert!(!app.key(Key::A));
        assert_eq!(app.screen, Screen::Home);
        // No game known at all: the page, without A.
        app.failure = None;
        app.recover("Game could not start".into(), None);
        assert!(app.start_help.is_none() && !app.key(Key::A));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The player's built-in start failed and the system's own launcher then failed too: the shelf says so at once for
    /// exactly that game (its variables, `core::play::back_failed`), and A offers the system's launcher no more.
    /// (Revert-proof: without the game in the variables the page is empty; without `system_tried` A starts it again.)
    #[test]
    fn a_start_that_failed_both_ways_says_why_for_that_game() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("failed-twice");
        let systems = gba_card(&d, &["Golden Sun", "Advance Wars"]);
        let paths: Vec<PathBuf> = systems[0].games.iter().map(|g| g.path.clone()).collect();
        let mut app = App::on_card(systems, &d.join("data"), Some(&d));
        app.recents.record("gba", "Golden Sun", &paths[0], 0);
        app.remake();
        let sent = FailedGame { rom: paths[1].clone(), system: "gba".into(), title: "Advance Wars".into(), system_tried: true };
        let vars: HashMap<&str, std::ffi::OsString> = sent.env_pairs().into_iter().collect();
        let got = FailedGame::from_lookup(|k| vars.get(k).cloned()).expect("the game comes back");
        assert_eq!(got, sent);
        assert!(FailedGame::from_lookup(|_| None).is_none());
        app.recover("Allium has no emulator set up for this game".into(), Some(got));
        let help = app.start_help.clone().expect("said on the screen");
        assert_eq!(help.title, "Advance Wars");
        assert_eq!(help.reason, "Allium has no emulator set up for this game");
        assert!(help.way.is_none(), "the system's launcher was tried: not offered again");
        assert!(!app.key(Key::A));
        assert_eq!(app.screen, Screen::Home);
        // The player alone failed: A offers the system's way for that game.
        let once = FailedGame { system_tried: false, ..sent };
        let vars: HashMap<&str, std::ffi::OsString> = once.env_pairs().into_iter().collect();
        app.recover("Core stopped during launch".into(), FailedGame::from_lookup(|k| vars.get(k).cloned()));
        assert!(app.start_help.as_ref().is_some_and(|h| h.way.is_some()));
        assert!(app.key(Key::A));
        let Screen::Insert(s) = app.screen else { panic!("A starts it") };
        assert_eq!(app.selected(s).map(|i| i.path.clone()), Some(paths[1].clone()));
        // Allium: a game that is gone is not blamed on a missing emulator.
        assert_eq!(crate::launch::no_start_reason(crate::os::Os::Allium, &d, &d.join("Roms/GBA/Gone.gba")), "Game not found");
        assert_eq!(crate::launch::no_start_reason(crate::os::Os::Allium, &d, &paths[0]), "Allium has no emulator set up for this game");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The insert scene starts the game it began with, by its file: a RomM download that puts a game in front of it
    /// on the shelf during the scene does not make it start the game now at its old place, and the card after it shows
    /// that game; a game gone off the shelf by the end starts nothing and its page says "Game not found".
    /// (Revert-proof: reading the selection again at the end starts "Golden Sun".)
    #[test]
    fn the_insert_scene_starts_the_game_it_began_with() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("insert-pin");
        let systems = gba_card(&d, &["Golden Sun", "Metroid Fusion"]);
        let fusion = systems[0].games[1].path.clone();
        let mut app = App::on_card(systems, &d.join("data"), Some(&d));
        app.set_screen(750, 560);
        let s = Shelf::System(0);
        let run = |app: &mut App| {
            let mut t = 0;
            let _ = painted_at(app);
            while app.step() {
                t += 100;
                app.clock = Some(std::time::Duration::from_millis(t));
                let _ = painted_at(app);
                assert!(t < 10_000, "the scene ends");
            }
            app.clock = None;
        };
        let begin = |app: &mut App| {
            app.sel[slot(s)] = app.items(s).iter().position(|it| it.path == fusion).unwrap();
            app.screen = Screen::Card(s);
            assert!(app.key(Key::A));
            assert_eq!(app.screen, Screen::Insert(s));
        };
        let arrives = |app: &mut App, name: &str| {
            let p = d.join(format!("Roms/GBA/{name}.gba"));
            std::fs::write(&p, b"x").unwrap();
            let systems = std::sync::Arc::make_mut(&mut app.systems);
            systems[0].games.push(Game { name: name.into(), path: p });
            systems[0].games.sort_by_cached_key(|g| g.name.to_lowercase());
            app.remake();
        };
        begin(&mut app);
        let _ = painted_at(&mut app);
        // A download sorts in front of it while the scene runs: its old place now holds Golden Sun.
        arrives(&mut app, "Advance Wars");
        assert_ne!(app.selected(s).map(|i| i.path), Some(fusion.clone()), "the place it began at holds another game now");
        run(&mut app);
        assert_eq!(app.start.as_ref().map(|i| i.path.clone()), Some(fusion.clone()), "the game the scene began with starts");
        assert_eq!(app.selected(s).map(|i| i.path), Some(fusion.clone()), "the card after it is that game's");
        assert_eq!(app.screen, Screen::Card(s));

        // Gone off the shelf during the scene: nothing starts, the page says so for that file.
        app.start = None;
        begin(&mut app);
        let _ = painted_at(&mut app);
        let systems = std::sync::Arc::make_mut(&mut app.systems);
        systems[0].games.retain(|g| g.path != fusion);
        app.remake();
        run(&mut app);
        assert!(app.start.is_none(), "no other game starts in its place");
        assert_eq!(app.failure.as_deref(), Some("Game not found"));
        assert_eq!(app.start_help.as_ref().map(|h| h.title.as_str()), Some("Metroid Fusion"));
        assert_eq!(app.screen, Screen::Home);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A RomM download that brings a new system sorted in front of the running scene's: the scene stays on its own
    /// system's shelf, finds its game, starts it and lands on its card; Home and each shelf's place keep theirs.
    /// (Revert-proof: keeping the old system index makes the scene look on the new system's shelf: "Game not found".)
    #[test]
    fn a_new_romm_system_keeps_the_running_scene_on_its_shelf() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("insert-new-system");
        let systems = gba_card(&d, &["Golden Sun", "Metroid Fusion"]);
        let fusion = systems[0].games[1].path.clone();
        let mut app = App::on_card(systems, &d.join("data"), Some(&d));
        app.set_screen(750, 560);
        let s = Shelf::System(0);
        app.sel[slot(s)] = 1;
        app.screen = Screen::Card(s);
        assert!(app.key(Key::A));
        assert_eq!(app.screen, Screen::Insert(s));
        let _ = painted_at(&mut app);
        // "Atari 2600" sorts before "Game Boy Advance": the new system takes index 0.
        let dir = d.join("Roms/ATARI");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("Pitfall.a26");
        std::fs::write(&p, b"x").unwrap();
        let g = crate::romm::Remote { id: 9, system: "atari2600".into(), file: "Pitfall.a26".into(), name: "Pitfall".into(), size: 1, md5: None };
        app.romm.finished_download(g, p);
        assert!(app.romm_fresh());
        assert_eq!(app.systems[0].name, "atari2600", "the new system sorts in front");
        assert_eq!(app.screen, Screen::Insert(Shelf::System(1)), "the scene stays on its system's shelf");
        assert_eq!(app.sel[slot(Shelf::System(1))], 1, "its shelf keeps its place");
        let mut t = 0;
        while app.step() {
            t += 100;
            app.clock = Some(std::time::Duration::from_millis(t));
            let _ = painted_at(&mut app);
            assert!(t < 10_000, "the scene ends");
        }
        app.clock = None;
        assert!(app.failure.is_none(), "the game is still on the card");
        assert_eq!(app.start.as_ref().map(|i| i.path.clone()), Some(fusion.clone()), "the game the scene began with starts");
        assert_eq!(app.screen, Screen::Card(Shelf::System(1)));
        assert_eq!(app.selected(Shelf::System(1)).map(|i| i.path), Some(fusion));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A scene whose game left the shelf before its first frame: no scene is made, so it ends at once with that file's
    /// "Game not found" page instead of waiting for ever. (Revert-proof: step keeps returning true, nothing ends it.)
    #[test]
    fn a_scene_whose_game_is_gone_before_its_first_frame_ends() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("insert-gone-first");
        let systems = gba_card(&d, &["Golden Sun", "Metroid Fusion"]);
        let fusion = systems[0].games[1].path.clone();
        let mut app = App::on_card(systems, &d.join("data"), Some(&d));
        app.set_screen(750, 560);
        let s = Shelf::System(0);
        app.sel[slot(s)] = 1;
        app.screen = Screen::Card(s);
        assert!(app.key(Key::A));
        assert_eq!(app.screen, Screen::Insert(s));
        let systems = std::sync::Arc::make_mut(&mut app.systems);
        systems[0].games.retain(|g| g.path != fusion);
        app.remake();
        let mut n = 0;
        loop {
            let _ = painted_at(&mut app);
            app.clock = Some(std::time::Duration::from_millis(100 * n));
            if !app.step() {
                break;
            }
            n += 1;
            assert!(n < 100, "the scene never ends");
        }
        app.clock = None;
        assert!(app.insert.is_none() && app.insert_rom.is_none());
        assert!(app.start.is_none(), "no other game starts in its place");
        assert_eq!(app.failure.as_deref(), Some("Game not found"));
        assert_eq!(app.start_help.as_ref().map(|h| h.title.as_str()), Some("Metroid Fusion"));
        assert_eq!(app.screen, Screen::Home);
        assert!(!app.animating());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The failure page's words name A only while A starts the game: its file gone since the page opened, the line
    /// that says "A" goes with A's hint. (Revert-proof: painting the help as it was made keeps naming A.)
    #[test]
    fn the_start_help_names_a_only_while_a_starts_the_game() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("help-way-a");
        let systems = gba_card(&d, &["Golden Sun", "Advance Wars"]);
        let game = systems[0].games[0].path.clone();
        let mut app = App::on_card(systems, &d.join("data"), Some(&d));
        app.set_screen(750, 560);
        let it = app.items(Shelf::System(0)).iter().find(|i| i.path == game).cloned().unwrap();
        app.recover("Core stopped during launch".into(), Some(FailedGame::of(&it)));
        let shown = app.shown_start_help().unwrap();
        assert!(shown.way.as_deref().is_some_and(|w| w.ends_with(": A")), "{:?}", shown.way);
        let with_a = painted_at(&mut app);
        std::fs::remove_file(&game).unwrap();
        let shown = app.shown_start_help().unwrap();
        assert!(shown.way.is_none(), "no words about A once A starts nothing: {:?}", shown.way);
        let without = painted_at(&mut app);
        assert_ne!(with_a, without, "the page painted again without the line");
        assert!(!app.key(Key::A), "A starts nothing");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Opening the scene cards lets Continue's picture go first: one picture in memory, never Continue's and a
    /// card's at once. (Revert-proof: without letting it go, Continue's picture stays held under the cards.)
    #[test]
    fn opening_the_cards_lets_continues_picture_go_first() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("cards-one-pic");
        let systems = gba_card(&d, &["Golden Sun"]);
        let rom = systems[0].games[0].path.clone();
        let mut app = App::on_card(systems, &d.join("data"), Some(&d));
        app.set_screen(750, 560);
        let pic = Rc::new(Pic::new(64, 48, 0xff102030));
        app.continue_shot = Some((rom.clone(), Some(pic.clone())));
        app.recover("Core stopped during launch".into(), Some(FailedGame::by_file(&rom)));
        assert!(app.key(Key::X), "X opens the cards");
        assert!(app.cards.is_some());
        assert!(app.continue_shot.is_none(), "Continue's picture let go");
        assert_eq!(Rc::strong_count(&pic), 1, "held by nobody but this test");
        let _ = painted_at(&mut app);
        assert!(app.continue_shot.is_none(), "not made again under the cards");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The start help is a page over Home: no snapshot is kept under it, and closing it paints Home whole, so Home never
    /// takes buttons while the help still stands on the display. (Revert-proof: with the help left out of the snapshot
    /// rule, B repaints nothing and the help's pixels stay.)
    #[test]
    fn closing_the_start_help_paints_home_whole() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("help-snap");
        let systems = gba_card(&d, &["Golden Sun", "Advance Wars"]);
        let mut app = App::on_card(systems, &d.join("data"), Some(&d));
        app.header_time = Some("12:34");
        app.battery = crate::battery::Battery::fixed(Some(crate::battery::Charge { percent: 80, charging: false }));
        for (w, h) in [(750u32, 560u32), (640, 480)] {
            app.set_screen(w, h);
            app.screen = Screen::Home;
            app.defer = false;
            let mut buf = vec![0u32; (w * h) as usize];
            let _ = app.paint_dirty(&mut Canvas::new(&mut buf, w, h), false);
            let _ = app.paint_dirty(&mut Canvas::new(&mut buf, w, h), true);
            let home = buf.clone();
            let it = app.items(Shelf::System(0))[1].clone();
            app.start_failed(&it, "Allium could not start the game");
            let _ = app.paint_dirty(&mut Canvas::new(&mut buf, w, h), true);
            assert!(app.last_snap.is_none(), "{w}x{h}: no snapshot under the start help");
            assert_ne!(buf, home, "{w}x{h}: the help shows");
            for key in [Key::B, Key::A, Key::Menu] {
                app.start_failed(&it, "Allium could not start the game");
                let _ = app.paint_dirty(&mut Canvas::new(&mut buf, w, h), true);
                assert!(app.key(key));
                let _ = app.paint_dirty(&mut Canvas::new(&mut buf, w, h), true);
                let mut full = vec![0u32; (w * h) as usize];
                app.paint_full(&mut Canvas::new(&mut full, w, h));
                assert!(buf == full, "{w}x{h} {key:?}: Home painted whole after the help");
                assert!(buf == home, "{w}x{h} {key:?}: nothing of the help left");
            }
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The Device page's battery row follows the charge at once, also within the same minute (the clock unchanged):
    /// "Not readable" turning into a number repaints the row, not only the corner by the clock.
    /// (Revert-proof: the clock-only repaint leaves "Not readable" in the row.)
    #[test]
    fn the_device_page_battery_row_follows_a_change_within_the_minute() {
        use crate::settings::Category;
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("device-battery");
        let mut app = App::new(gba_card(&d, &["Golden Sun"]), &d.join("data"));
        app.header_time = Some("12:34");
        for (w, h) in [(750u32, 560u32), (640, 480)] {
            app.set_screen(w, h);
            app.battery = crate::battery::Battery::fixed(None);
            app.screen = Screen::Settings(Category::Device, 0);
            let mut buf = vec![0u32; (w * h) as usize];
            let _ = app.paint_dirty(&mut Canvas::new(&mut buf, w, h), false);
            let before = buf.clone();
            for b in [Some(crate::battery::Charge { percent: 73, charging: true }), Some(crate::battery::Charge { percent: 72, charging: false }), None] {
                app.battery = crate::battery::Battery::fixed(b);
                let _ = app.paint_dirty(&mut Canvas::new(&mut buf, w, h), true);
                let mut full = vec![0u32; (w * h) as usize];
                app.paint_full(&mut Canvas::new(&mut full, w, h));
                assert!(buf == full, "{w}x{h} {b:?}: the Device page shows the charge everywhere");
            }
            assert!(buf == before, "{w}x{h}: back to Not readable");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The Device page (menu, then Device) gathers battery, storage, Wi-Fi, light, clock, sleep and updates, and only
    /// what this handheld and its system support: no Wi-Fi row without a chip, no light without a backlight to set, no
    /// sleep timer on OnionOS. Unknown battery says so. B goes back to the menu; a page opened from here comes back here.
    /// (Revert-proof: listing every row regardless of the handheld fails the matrix.)
    #[test]
    fn the_device_page_shows_only_what_this_handheld_supports() {
        use crate::settings::{device_rows, Category, Has};
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        assert_eq!(
            device_rows(Has { wifi: true, light: true, ..Has::default() }),
            vec![Row::Battery, Row::SystemInfo, Row::Wifi, Row::Brightness, Row::ClockFormat, Row::Sleep, Row::Updates],
            "Allium with Wi-Fi and a light"
        );
        assert_eq!(device_rows(Has { wifi: false, light: true, ..Has::default() }), vec![Row::Battery, Row::SystemInfo, Row::Brightness, Row::ClockFormat, Row::Sleep, Row::Updates], "Mini v4: no Wi-Fi");
        assert_eq!(device_rows(Has { wifi: true, light: true, onion: true, ..Has::default() }), vec![Row::Battery, Row::SystemInfo, Row::Wifi, Row::Brightness, Row::ClockFormat, Row::Updates], "OnionOS keeps its own sleep");
        assert_eq!(device_rows(Has::default()), vec![Row::Battery, Row::SystemInfo, Row::ClockFormat, Row::Sleep, Row::Updates], "no light to set: no row");
        assert!(!crate::settings::categories(Has { wifi: true, light: true, ..Has::default() }).contains(&Category::Device), "not a second entry on the Settings hub");
        let d = temp("device-page");
        let mut app = App::new(gba_card(&d, &["Golden Sun"]), &d.join("data"));
        app.allium_list = true;
        assert!(app.pwm.is_none() && !app.wifi);
        assert_eq!(crate::settings::category_rows(Category::Device, app.has()), device_rows(app.has()));
        assert!(!device_rows(app.has()).contains(&Row::Brightness) && !device_rows(app.has()).contains(&Row::Wifi));
        app.key(Key::Menu);
        let at = app.system_menu_items().iter().position(|i| *i == MenuItem::Device).unwrap();
        app.screen = Screen::SystemMenu(at);
        app.key(Key::A);
        assert_eq!(app.screen, Screen::Settings(Category::Device, 0));
        app.battery = crate::battery::Battery::fixed(None);
        assert_eq!(app.setting_value(Row::Battery), t("Not readable"), "unknown: said, never an empty gap");
        app.battery = crate::battery::Battery::fixed(Some(crate::battery::Charge { percent: 73, charging: true }));
        assert_eq!(app.setting_value(Row::Battery), "73 % · Charging");
        assert_eq!(app.settings_row_display_value(Row::Battery), "73 % · Charging", "read-only: no arrows");
        assert!(!app.key(Key::Right), "the battery row changes nothing");
        each_look(&mut app, |app, tag| {
            let buf = painted_at(app);
            assert!(edges_clear(&buf, app.w, app.h, app.pal().void).is_none(), "{tag}: Device page at the edges");
            if let Ok(out) = std::env::var("POCKET_MINI_WRITE_PROOFS") {
                write_test_png(&PathBuf::from(out).join(format!("device-{}.png", tag.replace(' ', "-"))), &buf, app.w as u32, app.h as u32);
            }
        });
        app.set_screen(750, 560);
        // System & storage from here, and back here.
        app.key(Key::Down);
        app.key(Key::A);
        assert_eq!(app.screen, Screen::SystemInfo);
        app.key(Key::B);
        assert_eq!(app.screen, Screen::Settings(Category::Device, 1), "back to the Device page, not System & updates");
        app.key(Key::B);
        assert_eq!(app.screen, Screen::SystemMenu(at), "B: back to the menu");
        // From Settings the same page goes back to System & updates as before.
        app.screen = app.back_to_settings(Row::SystemInfo);
        assert_eq!(app.screen, Screen::Settings(Category::System, crate::settings::category_rows(Category::System, app.has()).iter().position(|r| *r == Row::SystemInfo).unwrap()));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The guide names a few recommended systems, and Settings keeps the same player switch.
    #[test]
    fn the_built_in_player_is_recommended_for_the_tested_light_systems_and_stays_a_choice() {
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("player-recommended");
        let mut app = App::new(gba_card(&d, &["Golden Sun"]), &d.join("data"));
        assert!(app.settings.builtin_player, "on for a new install");
        let about = t(Row::BuiltinPlayer.about(false));
        let guide = &app.setup_notes(2)[0];
        assert!(guide.1, "the recommendation stands out (amber)");
        for (slug, name) in [("gb", "GB"), ("gbc", "GBC"), ("gba", "GBA"), ("nes", "NES"), ("snes", "SNES"), ("megadrive", "Mega Drive")] {
            assert!(crate::core_registry::RECOMMENDED_BUILTIN.contains(&slug));
            assert!(guide.0.contains(name), "the guide names {name}");
        }
        assert!(about.contains("Game Boy") && about.contains("SNES") && about.contains("Mega Drive"), "{about}");
        // The row is the same switch in Settings, the guide and Quick settings.
        let cat = Row::BuiltinPlayer.category();
        let r = crate::settings::category_rows(cat, app.has()).iter().position(|w| *w == Row::BuiltinPlayer).unwrap();
        app.screen = Screen::Settings(cat, r);
        app.key(Key::Right);
        assert!(!app.settings.builtin_player);
        app.key(Key::Right);
        assert!(app.settings.builtin_player);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Builds a realistic card with `count` systems (using all 20 known Miyoo systems first, then numbered extra
    /// systems up to `count`), each containing one ROM file so Home has `count` system books.
    fn many_systems_card(d: &Path, count: usize) -> Vec<System> {
        let mut systems = Vec::with_capacity(count);
        for i in 0..count {
            let (id, fullname, ext) = if i < crate::library::SYSTEMS.len() {
                let (_, sys_id, exts) = crate::library::SYSTEMS[i];
                (sys_id.to_string(), crate::library::full_name(sys_id), exts[0])
            } else {
                let n = i + 1;
                (format!("extra{n}"), format!("Extra Console {n}"), "bin")
            };
            let dir = d.join("Roms").join(&id);
            std::fs::create_dir_all(&dir).unwrap();
            let title = format!("Quest {i:02}");
            let rom = dir.join(format!("{title}.{ext}"));
            std::fs::write(&rom, b"rom").unwrap();
            systems.push(System {
                name: id,
                fullname,
                emulator: None,
                core: None,
                emulators: Vec::new(),
                parts: Vec::new(),
                games: vec![Game { name: title, path: rom }],
            });
        }
        systems.sort_by_cached_key(|s| s.fullname.to_lowercase());
        systems
    }

    /// Verifies that the selected Home book is strictly inside `[LEFT, w - LEFT]`, lifted, underlined by the active
    /// shelf marker, free of overlap with neighbouring books or header ink, and flanked by edge scroll arrows iff
    /// more entries lie off-screen in that direction.
    fn assert_home_viewport_valid(app: &App, buf: &[u32], tag: &str) {
        let entries = app.home_entries();
        assert!(!entries.is_empty(), "{tag}: non-empty Home entries");
        let sel = app.home_sel.min(entries.len() - 1);
        let l = app.s(LEFT);
        let right = app.w - l;
        let board = app.board_y();
        let lift_by = app.s(BOOK_LIFT);
        let p = app.pal();

        assert!(!app.laid_spines.is_empty(), "{tag}: at least one book laid");
        assert!(app.home_scroll <= sel, "{tag}: home_scroll {} > sel {}", app.home_scroll, sel);
        assert!(
            sel < app.home_scroll + app.laid_spines.len(),
            "{tag}: sel {} outside visible range {}..{}",
            sel,
            app.home_scroll,
            app.home_scroll + app.laid_spines.len()
        );

        let mut lifted_slots = Vec::new();
        for (k, &(bx, by, bw, bh)) in app.laid_spines.iter().enumerate() {
            assert!(bx >= l, "{tag}: book {k} starts left of margin ({bx} < {l})");
            assert!(bx + bw <= right, "{tag}: book {k} overflows right margin ({} > {right})", bx + bw);
            assert!(bw > 0 && bh > 0, "{tag}: book {k} degenerate ({bw}x{bh})");
            assert!(
                app.header_bottom + app.s(CLEAR) <= by,
                "{tag}: header bottom {} + {} overlaps book {k} top {by}",
                app.header_bottom,
                app.s(CLEAR)
            );
            if k > 0 {
                let (px, _, pw, _) = app.laid_spines[k - 1];
                assert!(px + pw < bx, "{tag}: book {k} overlaps previous book ({} >= {bx})", px + pw);
            }
            if by + bh == board - lift_by {
                lifted_slots.push(k);
            } else {
                assert_eq!(by + bh, board, "{tag}: resting book {k} does not sit on board");
            }
        }
        let want_slot = sel - app.home_scroll;
        assert_eq!(lifted_slots, vec![want_slot], "{tag}: selected book (slot {want_slot}) must be the sole lifted book");

        // Verify real shelf marker pixels exist directly underneath the selected book (board's soft shadow blends over
        // the marker band, so compare each marker pixel against the unmarked shadowed board-underside at x = l - 4).
        let (sx, _, sw, _) = app.laid_spines[want_slot];
        let mark_y = board + app.s(16);
        let mark_h = app.s(4);
        let ref_x = (l - app.s(4)).max(1);
        let chan_diff = |a: u32, b: u32| -> u32 {
            let dr = ((a >> 16) & 0xff).abs_diff((b >> 16) & 0xff);
            let dg = ((a >> 8) & 0xff).abs_diff((b >> 8) & 0xff);
            let db = (a & 0xff).abs_diff(b & 0xff);
            dr + dg + db
        };
        let marker_px: usize = (mark_y..mark_y + mark_h)
            .flat_map(|y| {
                let bg = buf[(y * app.w + ref_x) as usize];
                (sx..sx + sw).map(move |x| (buf[(y * app.w + x) as usize], bg))
            })
            .filter(|&(c, bg)| chan_diff(c, bg) >= 24)
            .count();
        assert!(marker_px >= (sw * 2) as usize, "{tag}: shelf marker missing under selected book ({marker_px} px)");

        // Verify left/right margin scroll arrows appear iff off-screen books exist on that side.
        let has_left = app.home_scroll > 0;
        let has_right = app.home_scroll + app.laid_spines.len() < entries.len();
        let mid = board - app.s(BOOK_H) / 2;
        let band_y0 = (mid - app.s(14)).max(0);
        let band_y1 = (mid + app.s(14)).min(board);
        let left_arrow_px: usize = (band_y0..band_y1)
            .flat_map(|y| (1..l).map(move |x| buf[(y * app.w + x) as usize]))
            .filter(|&c| (c & 0xffffff) == (p.select & 0xffffff))
            .count();
        let right_arrow_px: usize = (band_y0..band_y1)
            .flat_map(|y| (right..app.w - 1).map(move |x| buf[(y * app.w + x) as usize]))
            .filter(|&c| (c & 0xffffff) == (p.select & 0xffffff))
            .count();
        assert_eq!(left_arrow_px > 0, has_left, "{tag}: left scroll arrow mismatch (px={left_arrow_px}, expected={has_left})");
        assert_eq!(right_arrow_px > 0, has_right, "{tag}: right scroll arrow mismatch (px={right_arrow_px}, expected={has_right})");

        if app.settings.colours != crate::settings::Colours::Firefly {
            assert!(edges_clear(buf, app.w, app.h, p.void).is_none(), "{tag}: outer 1 px frame touched");
        }
    }

    #[test]
    fn home_shelf_scrolls_smoothly_across_1_8_15_22_and_30_systems_with_pixel_exact_dirty_paints() {
        use crate::settings::{Colours, Style, TextSize};
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("home-many-systems");

        for &sys_count in &[1usize, 8, 15, 22, 30] {
            let sub = d.join(format!("c{sys_count}"));
            let systems = many_systems_card(&sub, sys_count);
            let first_game = systems[0].games[0].clone();
            let first_sys = systems[0].name.clone();
            let mut app = App::new(systems, &sub.join("data"));
            app.header_time = Some("14:55");
            // Add Continue + Recent + Favourites on the 15- and 22-system cards to exercise variable-width Continue too.
            if sys_count == 15 || sys_count == 22 {
                app.recents.record(&first_sys, &first_game.name, &first_game.path, 300);
                app.favourites.set(&first_sys, &first_game.name, &first_game.path, true);
                app.remake();
            }

            let configs: &[(u32, u32, Colours, Style, TextSize)] = if sys_count == 22 {
                &[
                    (640, 480, Colours::Cocoa, Style::Retro, TextSize::Normal),
                    (640, 480, Colours::Cocoa, Style::Retro, TextSize::Large),
                    (640, 480, Colours::Light, Style::Barlow, TextSize::Large),
                    (750, 560, Colours::Cocoa, Style::Retro, TextSize::Normal),
                    (750, 560, Colours::Firefly, Style::Retro, TextSize::Large),
                    (750, 560, Colours::Cocoa, Style::Barlow, TextSize::Normal),
                    (750, 560, Colours::Cocoa, Style::Barlow, TextSize::Large),
                ]
            } else {
                &[
                    (640, 480, Colours::Cocoa, Style::Retro, TextSize::Normal),
                    (750, 560, Colours::Cocoa, Style::Barlow, TextSize::Large),
                ]
            };

            for &(w, h, colours, style, text_size) in configs {
                app.set_screen(w, h);
                app.settings.colours = colours;
                app.settings.style = style;
                app.settings.text_size = text_size;
                app.restyle();
                app.screen = Screen::Home;
                app.home_sel = 0;
                app.home_scroll = 0;
                app.defer = false;
                let total = app.home_entries().len();
                let mut dirty_buf = vec![0u32; (w * h) as usize];
                assert!(app.paint_dirty(&mut Canvas::new(&mut dirty_buf, w, h), false).is_none());
                assert_home_viewport_valid(&app, &dirty_buf, &format!("{sys_count}sys {w}x{h} {colours:?} {style:?} {text_size:?} start"));

                // Walk all the way from first entry to last entry.
                for step in 1..total {
                    assert!(app.key(Key::Right), "{sys_count}sys step right {step}");
                    let rects = app.paint_dirty(&mut Canvas::new(&mut dirty_buf, w, h), true);
                    assert!(rects.is_some(), "{sys_count}sys {w}x{h} right {step}: expected incremental paint");
                    let saved_snap = app.last_snap.clone();
                    let full_buf = painted_at(&mut app);
                    app.last_snap = saved_snap;
                    assert_eq!(dirty_buf, full_buf, "{sys_count}sys {w}x{h} {colours:?} {style:?} {text_size:?} right {step}: dirty != full");
                    assert_home_viewport_valid(&app, &dirty_buf, &format!("{sys_count}sys {w}x{h} right {step}"));
                }
                assert!(!app.key(Key::Right), "{sys_count}sys: right at end stops cleanly");

                // Clock/battery-only tick while scrolled to the end.
                app.battery = crate::battery::Battery::fixed(Some(crate::battery::Charge { percent: 55, charging: false }));
                let rects = app.paint_dirty(&mut Canvas::new(&mut dirty_buf, w, h), true);
                assert!(rects.is_some(), "{sys_count}sys {w}x{h}: clock/battery tick while scrolled");
                let saved_snap = app.last_snap.clone();
                let full_buf = painted_at(&mut app);
                app.last_snap = saved_snap;
                assert_eq!(dirty_buf, full_buf, "{sys_count}sys {w}x{h}: battery tick dirty != full");

                // Walk all the way back to index 0.
                for step in (0..total - 1).rev() {
                    assert!(app.key(Key::Left), "{sys_count}sys step left {step}");
                    let rects = app.paint_dirty(&mut Canvas::new(&mut dirty_buf, w, h), true);
                    assert!(rects.is_some(), "{sys_count}sys {w}x{h} left {step}: expected incremental paint");
                    let saved_snap = app.last_snap.clone();
                    let full_buf = painted_at(&mut app);
                    app.last_snap = saved_snap;
                    assert_eq!(dirty_buf, full_buf, "{sys_count}sys {w}x{h} {colours:?} {style:?} {text_size:?} left {step}: dirty != full");
                    assert_home_viewport_valid(&app, &dirty_buf, &format!("{sys_count}sys {w}x{h} left {step}"));
                }
                assert!(!app.key(Key::Left), "{sys_count}sys: left at 0 stops cleanly");
                assert_eq!(app.home_scroll, 0, "{sys_count}sys {w}x{h}: back at scroll 0");
            }
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn home_shelf_many_systems_handles_all_languages_jumps_and_proof_renders() {
        use crate::settings::{Colours, Style, TextSize};
        use pocket_ui::i18n::Lang;
        let d = temp("home-many-langs");
        let systems = many_systems_card(&d, 22);
        let last_sys_name = systems[21].name.clone();
        let last_rom = systems[21].games[0].path.clone();
        let first_sys_name = systems[0].name.clone();
        let first_game = systems[0].games[0].clone();
        let mut app = App::new(systems, &d.join("data"));
        app.header_time = Some("14:55");
        app.recents.record(&first_sys_name, &first_game.name, &first_game.path, 3600);
        app.favourites.set(&first_sys_name, &first_game.name, &first_game.path, true);
        app.remake();
        let total = app.home_entries().len();
        assert!(total >= 25, "expected Continue+Recent+JustPlay+Search+Favourites+22 systems, got {total}");

        // 1) All 6 mini languages across both screen sizes, both fonts, both text sizes at start, mid, and end.
        for lang in [Lang::En, Lang::De, Lang::Es, Lang::Fr, Lang::It, Lang::Pt] {
            let _guard = pocket_ui::i18n::for_this_thread(lang);
            app.settings.lang = Some(lang);
            app.restyle();
            for (w, h) in [(640u32, 480u32), (750, 560)] {
                app.set_screen(w, h);
                for style in [Style::Retro, Style::Barlow] {
                    for text_size in [TextSize::Normal, TextSize::Large] {
                        app.settings.style = style;
                        app.settings.text_size = text_size;
                        app.restyle();
                        app.screen = Screen::Home;
                        for (label, target) in [("top", 0usize), ("mid", 15usize), ("end", total - 1)] {
                            app.home_sel = target;
                            app.home_scroll = 0;
                            let buf = painted_at(&mut app);
                            assert_home_viewport_valid(&app, &buf, &format!("{lang:?} {w}x{h} {style:?} {text_size:?} {label}"));
                        }
                    }
                }
            }
        }

        // 2) Returning to Home after L2 system-shelf wrap and eject_to the last system scrolls Home onto that book.
        let _guard = pocket_ui::i18n::for_this_thread(Lang::En);
        app.settings.lang = Some(Lang::En);
        app.settings.style = Style::Retro;
        app.settings.text_size = TextSize::Normal;
        app.set_screen(640, 480);
        app.restyle();
        app.screen = Screen::Shelf(Shelf::System(0));
        app.home_sel = 0;
        app.home_scroll = 0;
        assert!(app.key(Key::L2), "L2 wraps from first system to last system");
        assert_eq!(app.screen, Screen::Shelf(Shelf::System(21)));
        assert!(app.key(Key::B), "B returns to Home");
        assert_eq!(app.screen, Screen::Home);
        let buf = painted_at(&mut app);
        assert_eq!(app.home_entries()[app.home_sel], Shelf::System(21));
        assert_home_viewport_valid(&app, &buf, "after L2 wrap to last system");

        app.home_scroll = 0;
        assert!(app.eject_to(&last_sys_name, &last_rom).is_some());
        assert!(app.key(Key::A));
        assert!(app.key(Key::B));
        assert_eq!(app.screen, Screen::Home);
        let buf = painted_at(&mut app);
        assert_eq!(app.home_entries()[app.home_sel], Shelf::System(21));
        assert_home_viewport_valid(&app, &buf, "after eject_to last system");

        // 3) Console page and Search system switcher stay safe across all 22 systems.
        app.screen = Screen::Console(0);
        for _ in 0..23 {
            assert!(app.key(Key::R));
        }
        assert_eq!(app.screen, Screen::Console(1));
        let _ = painted_at(&mut app);
        app.screen = Screen::Search;
        for _ in 0..23 {
            assert!(app.key(Key::R));
        }
        let _ = painted_at(&mut app);

        // 4) Optional proof PNG export when POCKET_MINI_WRITE_PROOFS is set.
        if let Ok(out) = std::env::var("POCKET_MINI_WRITE_PROOFS") {
            let out = PathBuf::from(out);
            std::fs::create_dir_all(&out).unwrap();
            let renders = [
                (640u32, 480u32, Colours::Cocoa, Style::Retro, TextSize::Normal, Lang::En, "640-retro-normal"),
                (640, 480, Colours::Cocoa, Style::Retro, TextSize::Large, Lang::En, "640-retro-large"),
                (640, 480, Colours::Cocoa, Style::Barlow, TextSize::Normal, Lang::En, "640-barlow-normal"),
                (640, 480, Colours::Cocoa, Style::Barlow, TextSize::Large, Lang::En, "640-barlow-large"),
                (750, 560, Colours::Cocoa, Style::Retro, TextSize::Normal, Lang::En, "750-retro-normal"),
                (750, 560, Colours::Cocoa, Style::Retro, TextSize::Large, Lang::En, "750-retro-large"),
                (750, 560, Colours::Cocoa, Style::Barlow, TextSize::Normal, Lang::En, "750-barlow-normal"),
                (750, 560, Colours::Cocoa, Style::Barlow, TextSize::Large, Lang::En, "750-barlow-large"),
                (640, 480, Colours::Light, Style::Retro, TextSize::Large, Lang::De, "640-light-retro-large-de"),
                (750, 560, Colours::Firefly, Style::Retro, TextSize::Normal, Lang::En, "750-firefly-retro-normal"),
            ];
            for (w, h, colours, style, text_size, lang, stem) in renders {
                let _lg = pocket_ui::i18n::for_this_thread(lang);
                app.set_screen(w, h);
                app.settings.colours = colours;
                app.settings.style = style;
                app.settings.text_size = text_size;
                app.settings.lang = Some(lang);
                app.restyle();
                app.screen = Screen::Home;
                for (pos_name, idx) in [("top", 0usize), ("mid", 15usize), ("bot", total - 1)] {
                    app.home_sel = idx;
                    app.home_scroll = 0;
                    let buf = painted_at(&mut app);
                    assert_home_viewport_valid(&app, &buf, &format!("proof {stem}-{pos_name}"));
                    write_test_png(&out.join(format!("home-22sys-{stem}-{pos_name}.png")), &buf, w, h);
                }
            }
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    // ---- the consoles' logos on Home's books ---------------------------------------------------------------------

    /// A logo of `w` x `h` in one colour, see-through at its corners and through its middle.
    fn logo_png(w: u32, h: u32, [r, g, b]: [u8; 3]) -> Vec<u8> {
        let solid = |x: u32, y: u32| !((x < w / 8 && y < h / 4) || (y > h * 2 / 5 && y < h * 3 / 5 && x > w / 4 && x < w * 3 / 4));
        let px: Vec<u8> = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).flat_map(|(x, y)| if solid(x, y) { [r, g, b, 255] } else { [0; 4] }).collect();
        let mut out = Vec::new();
        let mut e = png::Encoder::new(&mut out, w, h);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        e.write_header().unwrap().write_image_data(&px).unwrap();
        out
    }

    const PINK: [u8; 3] = [255, 150, 240];
    const AQUA: [u8; 3] = [120, 255, 250];

    /// The player's own logo of `key` on the card.
    fn own_logo(data: &Path, key: &str, png: &[u8]) {
        let path = pocket_ui::media::system_spine::own_path(data, key);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, png).unwrap();
    }

    /// As the main loop does between two paints: what is wanted read on its thread, then taken over.
    fn logos_in(app: &mut App) -> bool {
        app.schedule_preload();
        app.logos.settle();
        app.drain_preload()
    }

    /// Home's picture and the room for the words on the book of system `i`.
    fn book(app: &App, page: &[u32], i: usize) -> Vec<u32> {
        let at = app.home_entries().iter().position(|e| *e == Shelf::System(i)).unwrap() - app.home_scroll;
        let (x, y, _, _) = app.laid_spines[at];
        let (w, h) = app.book_room();
        let (x, y) = (x + app.s(3), y + app.s(34));
        (y..y + h).flat_map(|y| page[(y * app.w + x) as usize..][..w as usize].iter().copied()).collect()
    }

    fn of_colour(px: &[u32], c: [u8; 3]) -> usize {
        let near = |p: u32| c.iter().zip([16, 8, 0]).all(|(c, at)| ((p >> at) as u8).abs_diff(*c) < 24);
        px.iter().filter(|p| near(**p)).count()
    }

    fn three_consoles(d: &Path) -> Vec<System> {
        let mut systems = card_of(d, "gba", "GBA", "gba", &["Golden Sun"]);
        systems.extend(card_of(d, "gb", "GB", "gb", &["Tetris"]));
        systems.extend(card_of(d, "megadrive", "MD", "md", &["Sonic the Hedgehog"]));
        systems
    }

    /// The player's own logo stands on its console's book without Wi-Fi, in a dark and in the light look; a console
    /// without a readable one keeps its name, and nothing else on Home changes. Painting never reads the card for it.
    #[test]
    fn a_console_s_logo_stands_on_its_book_and_the_others_keep_their_names() {
        let _env = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _lang = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
        let d = temp("logo-own");
        let data = d.join("data");
        for colours in [crate::settings::Colours::Cocoa, crate::settings::Colours::Light] {
            own_logo(&data, "gba", &logo_png(300, 90, PINK));
            own_logo(&data, "gb", b"no picture");
            let mut app = App::new(three_consoles(&d), &data);
            assert!(!app.wifi);
            app.settings.colours = colours;
            app.defer = true;
            let names = painted(&mut app);
            assert_eq!(app.logos.reads(), 0, "the first page waits for no logo");
            assert_eq!(of_colour(&book(&app, &names, 0), PINK), 0);
            assert!(logos_in(&mut app) && app.pending, "the page is painted again");
            let mut page = names.clone();
            app.paint_dirty(&mut Canvas::new(&mut page, W, H), true);
            assert!(of_colour(&book(&app, &page, 0), PINK) > 400, "{colours:?}: the logo is on the book");
            for (i, what) in [(1, "a broken picture"), (2, "no picture")] {
                assert!(book(&app, &page, i) == book(&app, &names, i), "{colours:?}: the name stays with {what}");
            }
            let (x, y, w, h) = app.laid_spines[app.home_entries().iter().position(|e| *e == Shelf::System(0)).unwrap()];
            let outside = |at: usize| !((x..x + w).contains(&(at as i32 % app.w)) && (y..y + h).contains(&(at as i32 / app.w)));
            assert!((0..page.len()).filter(|at| outside(*at)).all(|at| page[at] == names[at]), "only its book changes");
            assert!(!app.pending && app.knows_due().is_none(), "nothing is left to wait for");

            // Warm: the pictures gone from the card, Home walked through and painted whole, a shelf and back.
            std::fs::remove_dir_all(data.join("system-spines")).unwrap();
            let reads = app.logos.reads();
            let first = app.home_sel;
            for key in [Key::Right, Key::Right, Key::Right, Key::Left, Key::Left, Key::Left] {
                app.key(key);
                app.paint_dirty(&mut Canvas::new(&mut page, W, H), true);
                assert!(of_colour(&book(&app, &page, 0), PINK) > 400);
                assert!(!logos_in(&mut app));
            }
            assert_eq!(app.home_sel, first);
            app.screen = Screen::Shelf(Shelf::System(0));
            assert_eq!(of_colour(&painted(&mut app), PINK), 0, "a shelf of games shows no console logo");
            app.screen = Screen::Home;
            let back = painted(&mut app);
            assert!(of_colour(&book(&app, &back, 0), PINK) > 400);
            assert_eq!(app.logos.reads(), reads, "{colours:?}: read once");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Mega Drive shown as Genesis (Console details) has the Genesis logo, and the other way round.
    #[test]
    fn a_console_shown_under_its_other_name_has_that_name_s_logo() {
        let _env = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = temp("logo-region");
        let data = d.join("data");
        own_logo(&data, "megadrive", &logo_png(300, 60, PINK));
        own_logo(&data, "genesis", &logo_png(260, 80, AQUA));
        let mut app = App::new(three_consoles(&d), &data);
        app.settings.screenscraper = false;
        let shows = |app: &mut App, logo: [u8; 3], not: [u8; 3]| {
            app.screen = Screen::Home;
            let _ = painted(app);
            logos_in(app);
            let page = painted(app);
            let book = book(app, &page, 2);
            assert!(of_colour(&book, logo) > 300 && of_colour(&book, not) == 0);
        };
        shows(&mut app, PINK, AQUA);
        for (logo, not) in [(AQUA, PINK), (PINK, AQUA)] {
            app.screen = Screen::Console(2);
            assert!(app.key(Key::Right));
            shows(&mut app, logo, not);
        }
        app.settings.console_names.clear();
        crate::parity::apply_console_looks(&app.settings);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Another picture size: the logos are made again at it, the same as after a start at that size.
    #[test]
    fn another_screen_size_makes_the_logos_again() {
        let _env = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = temp("logo-size");
        let data = d.join("data");
        own_logo(&data, "gba", &logo_png(300, 90, PINK));
        let start = |w, h| {
            let mut app = App::new(three_consoles(&d), &data);
            app.header_time = Some("12:00");
            app.set_screen(w, h);
            let _ = painted_at(&mut app);
            assert!(logos_in(&mut app));
            app
        };
        let mut app = start(W, H);
        let _ = painted_at(&mut app);
        for (w, h) in [(640, 480), (W, H)] {
            app.set_screen(w, h);
            assert_eq!(app.logos.held(), (0, 0));
            let _ = painted_at(&mut app);
            assert!(logos_in(&mut app));
            let page = painted_at(&mut app);
            assert!(of_colour(&book(&app, &page, 0), PINK) > 250, "{w}x{h}");
            assert!(page == painted_at(&mut start(w, h)), "{w}x{h}: as after a start at it");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A game's start gives the logos' memory back, also what is being read; back on Home they are there again.
    #[test]
    fn a_game_s_start_drops_the_logos_and_home_has_them_again() {
        let _env = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = temp("logo-start");
        let data = d.join("data");
        own_logo(&data, "gba", &logo_png(300, 90, PINK));
        let mut app = App::new(three_consoles(&d), &data);
        app.header_time = Some("12:00");
        to_system(&mut app, 0);
        let _ = painted(&mut app);
        assert!(logos_in(&mut app));
        let home = painted(&mut app);
        assert!(app.logos.held().1 > 0);
        app.key(Key::A);
        let _ = painted(&mut app);
        app.logos.forget("gba");
        app.schedule_logos();
        app.key(Key::A);
        app.clock = Some(std::time::Duration::ZERO);
        let _ = painted(&mut app);
        assert!(app.insert.is_some());
        app.schedule_preload();
        app.logos.settle();
        assert!(!app.logos.busy() && app.logos.held() == (0, 0), "nothing held or read during the scene");
        // The start failed, or the game has ended.
        app.insert = None;
        app.clock = None;
        app.screen = Screen::Home;
        app.remake();
        let _ = painted(&mut app);
        assert!(logos_in(&mut app));
        assert!(painted(&mut app) == home, "Home as before the start");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// More consoles than logos are held: walked through from end to end and back, every book on the screen has its
    /// logo and the cache keeps to its count and its bytes; the console whose picture is too large keeps its name.
    #[test]
    fn thirty_consoles_keep_the_logo_cache_within_its_bounds() {
        let _env = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = temp("logo-many");
        let data = d.join("data");
        const HUGE: usize = 4;
        let mut systems = Vec::new();
        for i in 0..30 {
            let name = format!("console{i:02}");
            own_logo(&data, &name, &if i == HUGE { logo_png(1200, 100, PINK) } else { logo_png(120, 36, PINK) });
            systems.extend(card_of(&d, &name, &name, "bin", &["Game"]));
        }
        let mut app = App::new(systems, &data);
        let last = app.home_entries().len() - 1;
        for sel in (0..=last).chain((0..last).rev()) {
            app.home_sel = sel;
            let _ = painted(&mut app);
            logos_in(&mut app);
            let (count, bytes) = app.logos.held();
            assert!(count <= 24 && bytes <= 2 << 20, "{count} logos in {bytes} bytes");
            let page = painted(&mut app);
            let entries = app.home_entries();
            for at in app.home_scroll..app.home_scroll + app.laid_spines.len() {
                let Shelf::System(i) = entries[at] else { continue };
                assert_eq!(of_colour(&book(&app, &page, i), PINK) > 100, i != HUGE, "console {i} with entry {sel} chosen");
            }
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A step on Home among more logos than are held reads the one logo that comes near and is quiet then: no logo that
    /// is still wanted makes room for another, and Home is painted again once at most. The same after a jump.
    #[test]
    fn a_step_among_thirty_logos_reads_one_and_is_quiet() {
        let _env = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = temp("logo-step");
        let data = d.join("data");
        let mut systems = Vec::new();
        for i in 0..30 {
            let name = format!("console{i:02}");
            own_logo(&data, &name, &logo_png(120, 36, PINK));
            systems.extend(card_of(&d, &name, &name, "bin", &["Game"]));
        }
        for (w, h) in [(W, H), (640, 480), (1920, 1080)] {
            let mut app = App::new(systems.clone(), &data);
            app.set_screen(w, h);
            let entries = app.home_entries();
            let last = entries.len() - 1;
            // Chooses `sel` and goes on as the main loop does until nothing comes any more: the logos read for it and
            // how often Home had to be painted again.
            let choose = |app: &mut App, sel: usize| {
                let before = app.logos.reads();
                app.home_sel = sel;
                let mut again = 0;
                for quiet in 0.. {
                    let _ = painted_at(app);
                    let came = logos_in(app);
                    let (count, bytes) = app.logos.held();
                    assert!(count <= 24 && bytes <= 2 << 20, "{w}x{h}: {count} logos in {bytes} bytes");
                    again += usize::from(came);
                    if !came && !app.logos.busy() {
                        break;
                    }
                    assert!(quiet < 40, "{w}x{h}: entry {sel} never comes to rest");
                }
                let page = painted_at(app);
                for at in app.home_scroll..app.home_scroll + app.laid_spines.len() {
                    let Shelf::System(i) = entries[at] else { continue };
                    assert!(of_colour(&book(app, &page, i), PINK) > 100, "{w}x{h}: console {i} with entry {sel} chosen");
                }
                (app.logos.reads() - before, again)
            };
            assert_eq!(choose(&mut app, 0), (24, 1), "{w}x{h}: as many as are held");
            for sel in (1..=last).chain((0..last).rev()) {
                let (reads, again) = choose(&mut app, sel);
                assert!(reads <= 1 && again == reads, "{w}x{h}: the step to entry {sel} reads {reads} logos and paints {again} times");
            }
            for sel in [last, 0] {
                assert_eq!(choose(&mut app, sel), (6, 1), "{w}x{h}: the jump to entry {sel} reads what is not held");
            }
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// ScreenScraper as a folder with one console's logo in it and an account that has said the day's limit.
    fn logo_server(d: &Path, data: &Path, id: u32, media: &str, png: &[u8]) -> PathBuf {
        let answers = d.join("answers");
        std::fs::create_dir_all(answers.join(format!("systems/{id}"))).unwrap();
        std::fs::write(answers.join(format!("systems/{id}/{media}.png")), png).unwrap();
        let user = r#"{"response":{"ssuser":{"id":"robo","maxthreads":"1","maxdownloadspeed":"0","maxrequestspermin":"6000","maxrequestsperday":"20000","maxrequestskoperday":"2000","requeststoday":"0","requestskotoday":"0"}}}"#;
        std::fs::write(answers.join("ssuserInfos.json"), user).unwrap();
        std::fs::create_dir_all(data).unwrap();
        std::fs::write(data.join(crate::scraper::ACCOUNT_FILE), r#"{"user":"robo","password":"pw"}"#).unwrap();
        answers
    }

    /// A run of ScreenScraper to its end, as the main loop starts it.
    fn scraped(app: &mut App, answers: &Path) {
        crate::memory::SAMPLE.with(|s| s.set(Some((128 << 20, 100 << 20, 8 << 20))));
        app.tick_scraper(&|| true, || Box::new(crate::scraper::Replay(answers.to_path_buf())));
        crate::memory::SAMPLE.with(|s| s.set(None));
        let t0 = std::time::Instant::now();
        while app.scraper.busy() {
            assert!(t0.elapsed() < std::time::Duration::from_secs(20), "the run ends");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// A logo that comes while the name stands on the book takes its place at once, for that console alone; the games'
    /// colours, in memory and on the card, stay as they are. As Genesis the console gets another run for that logo.
    #[test]
    fn a_logo_that_comes_takes_the_name_s_place_and_leaves_the_games_colours_alone() {
        let _env = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = temp("logo-comes");
        let data = d.join("data");
        let answers = logo_server(&d, &data, 1, "wheel(wor)", &logo_png(300, 90, PINK));
        std::fs::write(answers.join("systems/1/logo-monochrome(us).png"), logo_png(300, 60, [0; 3])).unwrap();
        std::fs::rename(answers.join("systems/1/logo-monochrome(us).png"), d.join("genesis.png")).unwrap();
        std::env::set_var("POCKET_MINI_SCREENSCRAPER_REPLAY", &answers);
        let systems = three_consoles(&d);
        for s in &systems {
            let rom = &s.games[0].path;
            solid_png(&rom.with_file_name("Imgs").join(rom.with_extension("png").file_name().unwrap()), 64, 64, [210, 30, 40]);
        }
        let mut app = App::new(systems, &data);
        app.wifi = true;
        app.settings.box_art = false;
        app.settings.screenscraper = true;
        for i in 0..3 {
            app.screen = Screen::Shelf(Shelf::System(i));
            let _ = painted(&mut app);
        }
        let colours = std::fs::read(data.join("colours.tsv")).unwrap();
        assert_eq!(app.art.colour_entries(), 3);
        app.screen = Screen::Home;
        let _ = painted(&mut app);
        assert!(!logos_in(&mut app), "no logo yet");
        let names = painted(&mut app);

        scraped(&mut app, &answers);
        app.take_scraper();
        assert!(app.knows_due().is_some(), "Home looks for it soon");
        app.logos.settle();
        assert!(app.drain_preload() && app.pending);
        let mut page = names.clone();
        app.paint_dirty(&mut Canvas::new(&mut page, W, H), true);
        assert!(of_colour(&book(&app, &page, 2), PINK) > 400, "the logo is on the Mega Drive's book");
        assert!((0..2).all(|i| book(&app, &page, i) == book(&app, &names, i)), "the others keep their names");
        assert_eq!(app.art.colour_entries(), 3, "no game's colours are forgotten");
        assert!(std::fs::read(data.join("colours.tsv")).unwrap() == colours, "colours.tsv is the same file");

        // Shown as Genesis: a finished run is no reason to wait for the next start.
        std::fs::rename(d.join("genesis.png"), answers.join("systems/1/logo-monochrome(us).png")).unwrap();
        let runs = app.scraper.runs;
        app.screen = Screen::Console(2);
        assert!(app.key(Key::Right));
        scraped(&mut app, &answers);
        assert_eq!(app.scraper.runs, runs + 1);
        assert!(pocket_ui::media::system_spine::cache_path(&data, "genesis").is_file());
        app.settings.console_names.clear();
        crate::parity::apply_console_looks(&app.settings);
        std::env::remove_var("POCKET_MINI_SCREENSCRAPER_REPLAY");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Settings > pocket-ui covers only is about the pictures in `Imgs/`: switched on, off and on for the next start,
    /// the console's logo (the player's own or ScreenScraper's) and a game's own spine stay where they are.
    #[test]
    fn covers_only_leaves_the_consoles_logos_and_the_games_own_spines() {
        let _env = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = temp("logo-covers-only");
        let data = d.join("data");
        let systems = three_consoles(&d);
        solid_png(&d.join("Roms/GBA/Imgs/Golden Sun.png"), 64, 64, [210, 30, 40]);
        solid_png(&d.join("Roms/GBA/spines/Golden Sun.png"), 40, 400, [250, 0, 250]);
        own_logo(&data, "gba", &logo_png(300, 90, PINK));
        pocket_ui::media::system_spine::keep(&data, "gb", pocket_ui::media::system_spine::Source::Wheel, "wor", &logo_png(200, 70, AQUA)).unwrap();
        let shows = |app: &mut App, when: &str| {
            app.screen = Screen::Home;
            let _ = painted(app);
            logos_in(app);
            let page = painted(app);
            assert!(of_colour(&book(app, &page, 0), PINK) > 400, "{when}: the player's own logo");
            assert!(of_colour(&book(app, &page, 1), AQUA) > 400, "{when}: ScreenScraper's logo");
            let game = app.items(Shelf::System(0))[0].clone();
            assert_eq!(game.cover.is_some(), !app.settings.ignore_imgs, "{when}: the Imgs/ cover");
            assert!(game.spine.is_some_and(|p| p.ends_with("spines/Golden Sun.png")), "{when}: the game's own spine");
        };
        let mut app = App::new(systems.clone(), &data);
        app.settings.screenscraper = false;
        app.settings.box_art = false;
        shows(&mut app, "off");
        for when in ["on", "off again", "on again"] {
            app.screen = cat_row(app.has(), Row::OwnBoxArt);
            assert!(app.key(Key::A));
            shows(&mut app, when);
        }
        drop(app);
        let mut next = App::new(systems, &data);
        assert!(next.settings.ignore_imgs);
        shows(&mut next, "the next start");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
