//! ScreenScraper.fr as a second source of box art and the pictures the libretro collection has none of: the box's back,
//! its spine, the whole box as one texture, the cartridge or disc label (docs/SCREENSCRAPER.md). Prepared for 0.8; the
//! settings row and the renderer's use of the new pictures are later steps.
//!
//! * **Only with pocket-ui's developer id.** ScreenScraper's API is for free frontends that present themselves and get a
//!   `devid`/`devpassword`. The release build gets them from the release tool's environment (`build.rs`,
//!   `$OUT_DIR/screenscraper_dev.txt`), never from the repository; a build without them has no ScreenScraper at all ([`available`]).
//! * **The player's own account is optional** ([`login`], [`save_login`]): `<data>/screenscraper/login`, readable by its
//!   owner only (`secret::write_private`), never logged, never on a command line. It brings the account's quota.
//! * **A game is asked for by its checksum** (`jeuInfos.php`): the CRC-32 `rom_id` works out (for a zip or 7z the one
//!   its directory states, with the unpacked size), the size, the file name and ScreenScraper's id of the system. Systems
//!   without a checksum (discs) are left out: the API wants one. Pictures come one by one from `mediaJeu.php`, as PNG,
//!   at most [`Face::max_edge`] pixels on a side, in the ROM's region first, then `wor`, `us`, `eu` ([`pick_media`]).
//! * **Its rules, kept** ([`Client`]): one request at a time (one thread, whatever `maxthreads` allows), at most
//!   `maxrequestspermin` a minute, downloads no faster than `maxdownloadspeed`, the day's counts checked before each
//!   request. 429 waits and tries again twice; 430 and 431 end the day ([`Refusal`], kept in `state.json` until
//!   tomorrow in France); 401, 403, 423 and 426 end the run with a line for the player.
//! * **Where the pictures go** ([`path`]): box art, screenshot and title screen where the libretro ones live
//!   (`covers/`, `snaps/`, `titles/`, so the library shows them as it is), the new faces in folders of their own beside
//!   them (`boxbacks/`, `boxsides/`, `boxtextures/`, `supports/`, `supporttextures/`). A picture already there is never
//!   replaced (a player's own cover stays). What ScreenScraper said of each game is kept in
//!   `<data>/screenscraper/<system>.tsv` ([`Index`]): a stopped run goes on from there, a game it does not know is not
//!   asked for again (that costs the day's quota of unknown games) until its file changes.
//! * **A console's logo** for its system's spine ([`Client::download_system_spine`], `mediaSysteme.php`) goes by the same
//!   lane and the same day's count, only once the day's limit is known. It is kept apart from the player's own logos
//!   (`media::system_spine`); one ScreenScraper doesn't have is not asked for again for a day ([`SPINE_MISS_TTL`]).
//!
//! Every function that talks to the server blocks: a worker's job, never the UI thread. The HTTP is `romm_net`'s: the
//! system's curl on Linux (the whole address, with the ids, goes in through stdin), Android's HTTPS on Android.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant, SystemTime};

use serde_json::Value;

use crate::romm_net::{Answer, Net};

include!("screenscraper_mask.rs");

/// The API's address. Only `https://`.
pub const API: &str = "https://api.screenscraper.fr/api2";
/// The folder under the data folder with the login, the index and the day's state.
pub const DIR: &str = "screenscraper";
const LOGIN_FILE: &str = "login";
/// The line for Settings → About → Credits and the Box art page (the data and the pictures are CC BY-NC-SA 4.0).
pub const CREDIT: &str = "Data and media: ScreenScraper.fr (CC BY-NC-SA 4.0)";

/// `CREDIT` in the interface's language with the licence's name held together by no-break spaces: a line never breaks
/// inside it (0.8 check video on the Brick: "(CC" / "BY-NC-SA 4.0)" beside the hint bar). The tables keep plain spaces
/// (the Italian typography fix takes no-break spaces out of them).
pub fn credit_shown() -> String {
    // French's " :" likewise: a line never starts with the colon.
    crate::i18n::tr(CREDIT).replace("CC BY-NC-SA 4.0", "CC\u{a0}BY-NC-SA\u{a0}4.0").replace(" :", "\u{a0}:")
}
/// The largest picture that is downloaded (a box texture at 2048 pixels is 2 to 6 MB as PNG).
pub const MAX_MEDIA_BYTES: u64 = 12 << 20;
/// Requests without an answer in a row after which a run stops (`covers::GIVE_UP_AFTER`).
pub const GIVE_UP_AFTER: usize = 3;
/// Misses in a row after which an arcade folder's sets are not asked for by name any more this run
/// (`arcade_names`): a folder of names ScreenScraper doesn't use would otherwise spend the day's unknown games, and with
/// them every other system's look-ups.
pub const ARCADE_MISSES: usize = 10;
/// An arcade folder whose sets on the card ScreenScraper has missed this many times, and found none of, is not asked
/// for by name again (until its files change): two runs' worth of [`ARCADE_MISSES`].
pub const ARCADE_HOLD: usize = 2 * ARCADE_MISSES;
/// How long a 429 ("too many threads/requests") is waited out before the request is tried again.
pub const BUSY_WAIT: Duration = Duration::from_secs(30);
/// How often a request answered 429 is tried again before the run stops.
const BUSY_RETRIES: usize = 2;
/// The pause between two requests while the account's per-minute limit is not known yet (before `ssuserInfos`).
const DEFAULT_GAP: Duration = Duration::from_millis(1200);

// ---- the developer id -------------------------------------------------------------------------------------------

/// pocket-ui's developer id for the API. Never printed or logged.
#[derive(Clone, PartialEq, Eq)]
pub struct Dev {
    pub id: String,
    pub password: String,
    pub softname: String,
}

impl std::fmt::Debug for Dev {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Dev").field("softname", &self.softname).finish_non_exhaustive()
    }
}

/// Unpacks what `build.rs` put in `$OUT_DIR/screenscraper_dev.txt` (hex of the masked `id\npassword\nsoftname`).
pub fn unpack_dev(packed: &str) -> Option<Dev> {
    if packed.len() % 2 != 0 {
        return None;
    }
    let bytes: Option<Vec<u8>> = (0..packed.len()).step_by(2).map(|i| u8::from_str_radix(packed.get(i..i + 2)?, 16).ok()).collect();
    let text = String::from_utf8(screenscraper_mask(&bytes?)).ok()?;
    let mut parts = text.splitn(3, '\n');
    let (id, password, softname) = (parts.next()?, parts.next()?, parts.next()?);
    (!id.is_empty() && !password.is_empty() && !softname.is_empty())
        .then(|| Dev { id: id.to_string(), password: password.to_string(), softname: softname.to_string() })
}

/// The id this build was made with; None in every build without it (the feature is not there).
pub fn dev() -> Option<Dev> {
    // `build.rs` writes the packed id (empty without one) into the build's own folder, never into a printed line.
    Some(include_str!(concat!(env!("OUT_DIR"), "/screenscraper_dev.txt")).trim()).filter(|p| !p.is_empty()).and_then(unpack_dev)
}

/// ScreenScraper is in this build: the settings row shows only then.
pub fn available() -> bool {
    dev().is_some()
}

/// The settings row shows (Settings → Games → Box art & downloads → ScreenScraper): in a build with the id, and in a
/// made-up run's snapshots and tests that ask for it (`POCKETUI_SCREENSCRAPER_ROW=1` with `POCKETUI_MOCK`), where nothing is
/// ever sent.
pub fn shown() -> bool {
    if let Some(on) = SHOWN_HERE.with(|s| s.get()) {
        return on;
    }
    available() || (std::env::var_os("POCKETUI_MOCK").is_some() && std::env::var_os("POCKETUI_SCREENSCRAPER_ROW").is_some_and(|v| v == "1"))
}

thread_local! {
    static SHOWN_HERE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Tests: [`shown`] answers `on` on this thread until the guard goes (a build with and one without the id, side by
/// side; nothing is ever sent, `dev` stays as built).
pub fn shown_for_this_thread(on: bool) -> ShownHere {
    let before = SHOWN_HERE.with(|s| s.replace(Some(on)));
    ShownHere { before, _here: std::marker::PhantomData }
}

/// See [`shown_for_this_thread`].
pub struct ShownHere {
    before: Option<bool>,
    /// Dropped on the thread that made it (not `Send`), so it puts back that thread's answer.
    _here: std::marker::PhantomData<*const ()>,
}

impl Drop for ShownHere {
    fn drop(&mut self) {
        SHOWN_HERE.with(|s| s.set(self.before));
    }
}

/// Which of ScreenScraper's pictures the player wants shown (Settings → Games → Box art & downloads, the three rows under
/// ScreenScraper): each one Off shows exactly what pocket-ui draws without it, also for pictures already on the card,
/// and is not downloaded. The box backs are Off by default (owner 26.11.2026): pocket-ui's own back, with how far the
/// player is, has its charm.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Show {
    /// The real spines on the shelf (`box-2D-side`).
    pub spines: bool,
    /// The real label on the cartridge (`support-texture`, `support-2D`; `real_label`).
    pub labels: bool,
    /// The box's real back, turned over (`box-2D-back`; `game_box`).
    pub backs: bool,
    /// The game's real manual: Details → Game manual (`manuel`, fetched only when opened; `app_manual`).
    pub manuals: bool,
}

impl Default for Show {
    fn default() -> Show {
        Show { spines: true, labels: true, backs: false, manuals: true }
    }
}

/// The four kinds of ScreenScraper picture, in `Show`'s order, as Settings (the rows under ScreenScraper) and the 0.8.0
/// Real box pictures card name them.
pub const PICTURE_NAMES: [&str; 4] = ["Real spines", "Real labels", "Real box backs", "Real manuals"];

impl Show {
    /// Kind `i` (`PICTURE_NAMES`: 0 spines, 1 labels, 2 box backs, 3 manuals) shown.
    pub fn get(self, i: usize) -> bool {
        match i {
            0 => self.spines,
            1 => self.labels,
            2 => self.backs,
            _ => self.manuals,
        }
    }

    /// Kind `i` switched (`PICTURE_NAMES`).
    pub fn flip(&mut self, i: usize) {
        let flag = match i {
            0 => &mut self.spines,
            1 => &mut self.labels,
            2 => &mut self.backs,
            _ => &mut self.manuals,
        };
        *flag = !*flag;
    }

    /// Whether any of the four kinds is shown.
    pub fn any(self) -> bool {
        (0..PICTURE_NAMES.len()).any(|i| self.get(i))
    }

    /// Whether `face` is shown, and so fetched: what is not shown is not downloaded. Box art always (the library's own).
    pub fn fetches(self, face: Face) -> bool {
        match face {
            // A series' logo is its spine: shown and fetched with the real spines.
            Face::BoxSide => self.spines,
            Face::SupportTexture | Face::Support => self.labels,
            Face::BoxBack => self.backs,
            _ => true,
        }
    }
}

/// Structured live progress while a ScreenScraper run is active (`RowState::progress`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct LiveProgress {
    pub done: usize,
    pub total: usize,
    pub found: usize,
}

/// What the settings row and status card show besides On/Off: the account signed in, live run progress,
/// what the last run found or why it ended, and the day's request count.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct RowState {
    pub on: bool,
    /// The four rows under it: which pictures are shown (and fetched).
    pub show: Show,
    /// The account's name; None: a guest.
    pub user: Option<String>,
    /// "Looking up 3 of 120 games…", "42 new pictures.", a [`Refusal::message`]; None before the first run.
    pub line: Option<String>,
    /// Today's requests and the day's limit, as the last answer said (0 limit: not known).
    pub today: (u32, u32),
    /// Live lookup and found counts while a scraping run is active.
    pub progress: Option<LiveProgress>,
    /// Whether the current line represents a warning or refusal (wrong login, daily limit, unreachable).
    pub alert: bool,
}

impl RowState {
    /// The row in a snapshot (`setup:extras-screenscraper=<state>`, docs/dev/tests.md): `off`, `on`, `running`, `signed`,
    /// `quota`, `paused` (On; the page shows Pictures Off), `offline`.
    pub fn demo(state: &str) -> RowState {
        let on = state != "off";
        match state {
            "running" => RowState {
                on,
                user: Some("player".into()),
                line: Some("Looking up 12 of 140 games…".into()),
                today: (168, 20000),
                progress: Some(LiveProgress { done: 12, total: 140, found: 7 }),
                alert: false,
                show: Show::default(),
            },
            "signed" => RowState {
                on,
                user: Some("player".into()),
                line: Some("42 new pictures.".into()),
                today: (168, 20000),
                progress: None,
                alert: false,
                show: Show::default(),
            },
            "quota" => RowState {
                on,
                user: None,
                line: Some(Refusal::QuotaToday.message().into()),
                today: (10000, 10000),
                progress: None,
                alert: true,
                show: Show::default(),
            },
            _ => RowState { on, ..RowState::default() },
        }
    }
}

// ---- the player's login -----------------------------------------------------------------------------------------

/// The player's ScreenScraper account (`ssid`, `sspassword`). Never printed or logged.
#[derive(Clone, PartialEq, Eq)]
pub struct Login {
    pub user: String,
    pub password: String,
}

impl Drop for Login {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.password);
    }
}

impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Login").field("user", &self.user).finish_non_exhaustive()
    }
}

fn dir(data_dir: &Path) -> PathBuf {
    data_dir.join(DIR)
}

/// The login the player gave, if any.
pub fn login(data_dir: &Path) -> Option<Login> {
    // Only strip the file's line ending. Spaces can be part of a password.
    let text = zeroize::Zeroizing::new(std::fs::read_to_string(dir(data_dir).join(LOGIN_FILE)).ok()?);
    let (user, password) = text.split_once('\n')?;
    let (user, password) = (user.trim(), password.trim_end_matches(['\r', '\n']));
    (!user.is_empty() && !password.is_empty()).then(|| Login { user: user.to_string(), password: password.to_string() })
}

/// Keeps the player's login, readable by its owner only.
pub fn save_login(data_dir: &Path, login: &Login) -> std::io::Result<()> {
    let bad = |what: &str| std::io::Error::new(std::io::ErrorKind::InvalidInput, what.to_string());
    if login.user.trim().is_empty() || login.user.contains('\n') {
        return Err(bad("user name"));
    }
    if login.password.is_empty() || login.password.contains('\n') {
        return Err(bad("password"));
    }
    let text = zeroize::Zeroizing::new(format!("{}\n{}\n", login.user.trim(), login.password));
    crate::secret::write_private(&dir(data_dir).join(LOGIN_FILE), text.as_bytes())
}

/// Signs out: the login goes; the pictures and the index stay.
pub fn forget_login(data_dir: &Path) -> bool {
    match std::fs::remove_file(dir(data_dir).join(LOGIN_FILE)) {
        Ok(()) => true,
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

/// The account's quota and the day's count, or a refusal (None if there was no answer).
pub type LoginAnswer = Result<(Quota, (u32, u32)), Option<Refusal>>;

/// One check for Settings and the web companion. Book the request against the same daily limits as a scan.
pub fn verify_login(data_dir: &Path, login: &Login, stop: &(dyn Fn() -> bool + Sync)) -> LoginAnswer {
    let dev = dev().ok_or(None)?;
    let net = crate::romm_net::system();
    let clock = RealClock::new();
    let mut client = Client::new(net.as_ref(), &clock, API, dev, Some(login.clone())).ok_or(None)?;
    client.keep_day(data_dir);
    let quota = client.user_info(stop).map_err(Some)?.ok_or(None)?;
    Ok((quota, client.day_count()))
}

// ---- systems ------------------------------------------------------------------------------------------------------

/// ScreenScraper's `systemeid` for a ROCKNIX system id (`systemesListe.php`; the same numbers as ROCKNIX's own
/// EmulationStation scraper), by the system's other names too (`covers::art_system`). None: a system it has no id for.
pub fn system_id(system: &str) -> Option<u32> {
    Some(match crate::covers::art_system(system) {
        "megadrive" | "genesis" => 1,
        "mastersystem" => 2,
        "nes" | "famicom" => 3,
        "snes" | "sfc" => 4,
        "gb" => 9,
        "gbc" => 10,
        "virtualboy" => 11,
        "gba" => 12,
        "gamecube" => 13,
        "n64" => 14,
        "nds" => 15,
        "wii" => 16,
        "3ds" | "n3ds" => 17,
        "wiiu" => 18,
        "sega32x" => 19,
        "segacd" | "megacd" | "megacdjp" => 20,
        "gamegear" => 21,
        "saturn" => 22,
        "dreamcast" => 23,
        "ngp" => 25,
        "atari2600" => 26,
        "atarijaguar" | "jaguar" => 27,
        "atarilynx" => 28,
        "3do" => 29,
        "pcengine" | "tg16" => 31,
        "xbox" => 32,
        "atari5200" => 40,
        "atari7800" => 41,
        "atarist" => 42,
        "atari800" => 43,
        "wonderswan" => 45,
        "wonderswancolor" => 46,
        "colecovision" => 48,
        "psx" => 57,
        "ps2" => 58,
        "ps3" => 59,
        "psp" => 61,
        "psvita" => 62,
        "amiga" => 64,
        "c64" => 66,
        "neocd" | "neogeocd" => 70,
        "vic20" => 73,
        "zxspectrum" => 76,
        "channelf" => 80,
        "ngpc" => 82,
        "vectrex" => 102,
        "odyssey2" | "videopac" => 104,
        "supergrafx" => 105,
        "fds" => 106,
        "sg-1000" | "sg1000" => 109,
        "msx" => 113,
        "pcenginecd" | "tg16cd" => 114,
        "intellivision" => 115,
        "msx2" => 116,
        "n64dd" => 122,
        "scummvm" => 123,
        "amigacd32" => 130,
        "cdi" => 133,
        "dos" => 135,
        "neogeo" => 142,
        // Arcade sets: by their set's name (`romnom`), under ScreenScraper's arcade ("Mame") and its Capcom boards.
        "arcade" | "fbneo" | "fbn" | "mame" => 75,
        "cps1" => 6,
        "cps2" => 7,
        "cps3" => 8,
        // Flycast's and Supermodel's arcade boards, by set name too (`arcade_names::Board`). NAOMI 2 has no id of its own.
        "atomiswave" => 53,
        "model3" => 55,
        "naomi" => 56,
        "xbox360" => 33,
        "amstradcpc" => 65,
        "pcfx" => 72,
        "satellaview" => 107,
        "sufami" => 108,
        "msx2+" => 117,
        "msxturbor" => 118,
        "lutro" => 206,
        "openbor" => 214,
        "pico-8" => 234,
        "j2me" => 302,
        "supervision" => 207,
        "pc-9800" | "pc98" => 208,
        "pokemini" => 211,
        "tic-80" | "tic80" => 222,
        _ => return None,
    })
}

// ---- what a game is asked for by ---------------------------------------------------------------------------------

/// What identifies a game file to the API: a CRC-32 and the size it is of, and the file's name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub crc: u32,
    pub size: u64,
    /// Without its copier header (NES, SNES, PC Engine, Lynx), or N64 bytes in big-endian order: asked for when the
    /// file as it is was not found.
    pub alt: Option<(u32, u64)>,
    /// The file's name with its extension (`romnom`).
    pub name: String,
}

/// The copier header `rom_id`'s second checksum leaves out, by system (its size).
fn header_size(system: &str) -> u64 {
    match system {
        "nes" | "famicom" | "fds" => 16,
        "snes" | "sfc" | "pcengine" | "tg16" => 512,
        "atarilynx" => 64,
        _ => 0,
    }
}

/// The file's size and modification time as `rom_id`'s cache keys them.
fn stamp(rom: &Path) -> Option<(u64, u64)> {
    let m = crate::background_io::metadata(rom).ok()?;
    let mtime = m.modified().ok()?.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    Some((m.len(), mtime))
}

/// Whether `rom` is an Android SAF placeholder whose on-disk bytes are not the game's contents.
fn is_placeholder(rom: &Path) -> bool {
    #[cfg(any(not(target_os = "android"), feature = "handheld"))]
    {
        crate::android_handheld::picked::is_placeholder(rom)
    }
    #[cfg(all(target_os = "android", not(feature = "handheld")))]
    {
        let _ = rom;
        false
    }
}

/// The game file's logical byte size: the Android-listed document size for SAF placeholders, else the file's size on disk.
fn logical_size(rom: &Path) -> Option<u64> {
    if is_placeholder(rom) {
        #[cfg(any(not(target_os = "android"), feature = "handheld"))]
        {
            return Some(crate::android_handheld::picked::placeholder_size(rom).unwrap_or(0));
        }
    }
    stamp(rom).map(|(size, _)| size)
}

/// The identity of a game file: from `rom_id`'s cache when it has the file, else worked out here (the same reading).
/// None for what has no checksum (a disc system, a rar, a zip of several games, a file over `rom_id::MAX_HASH`, or an
/// Android SAF placeholder whose bytes are not on disk).
/// An arcade set has none that counts (its zip's packing is the packer's): it is asked for by its set's name only
/// ([`Client::game_by_name`]), its size keeps the index line to this file (`crc` 0).
pub fn identity(system: &str, rom: &Path, sums: Option<&crate::rom_id::Cache>) -> Option<Identity> {
    let name = rom.file_name()?.to_str()?.to_string();
    if crate::arcade_names::is_arcade(system) {
        crate::arcade_names::set_of(rom)?;
        let size = logical_size(rom)?;
        return Some(Identity { crc: 0, size, alt: None, name });
    }
    if is_placeholder(rom) {
        return None;
    }
    // A console's other folder names are checked as the console ("gg" as "gamegear": its list, its copier header).
    let system = crate::covers::art_system(system);
    let ext = rom.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    crate::rom_id::dat_name(system)?;
    if matches!(ext.as_str(), "zip" | "7z") {
        // The game inside, as the zip's directory states it: its CRC and its unpacked size.
        let (crc, size) = crate::archive::rom_crc(rom, crate::rom_id::archive_extensions(system))?;
        return Some(Identity { crc, size, alt: None, name });
    }
    let (size, mtime) = stamp(rom)?;
    let known = sums.and_then(|c| c.sums_of(rom, (size, mtime)));
    let found = match known {
        Some(found) => found,
        None => crate::rom_id::checksums(system, rom).ok()?,
    }?;
    let alt = found.alt.map(|crc| (crc, size.saturating_sub(header_size(system))));
    Some(Identity { crc: found.crc, size, alt, name })
}

// ---- regions -----------------------------------------------------------------------------------------------------

/// The regions a file name's No-Intro / GoodTools tags name, in ScreenScraper's short names ("(USA, Europe)" →
/// `us`, `eu`).
pub fn rom_regions(stem: &str) -> Vec<&'static str> {
    let mut out = Vec::new();
    let mut add = |r: &'static str| {
        if !out.contains(&r) {
            out.push(r);
        }
    };
    let mut rest = stem;
    while let Some(open) = rest.find('(') {
        let Some(close) = rest[open..].find(')') else { break };
        let group = &rest[open + 1..open + close];
        rest = &rest[open + close + 1..];
        for tag in group.split(',').map(str::trim) {
            let region = match tag.to_ascii_lowercase().as_str() {
                "world" | "w" => "wor",
                "usa" | "u" | "us" => "us",
                "europe" | "e" | "eu" => "eu",
                "japan" | "j" | "jp" => "jp",
                "ju" => {
                    add("jp");
                    "us"
                }
                "ue" => {
                    add("us");
                    "eu"
                }
                "germany" | "g" => "de",
                "france" | "f" => "fr",
                "spain" | "s" => "sp",
                "italy" | "i" => "it",
                "netherlands" => "nl",
                "sweden" => "se",
                "uk" | "united kingdom" => "uk",
                "korea" | "k" => "kr",
                "china" | "c" => "cn",
                "taiwan" => "tw",
                "brazil" | "b" => "br",
                "australia" | "a" => "au",
                "canada" => "ca",
                "asia" => "asi",
                _ => continue,
            };
            add(region);
        }
    }
    out
}

/// The regions a picture is looked for in, best first: the ROM's own (what ScreenScraper says of the ROM, else its
/// file name), then `wor`, `us`, `eu`, then `jp` and ScreenScraper's own (`ss`).
pub fn region_order(rom_said: &[String], stem: &str) -> Vec<String> {
    let mut order: Vec<String> = Vec::new();
    let named: Vec<String> = if rom_said.is_empty() { rom_regions(stem).into_iter().map(str::to_string).collect() } else { rom_said.to_vec() };
    for r in named.into_iter().chain(["wor", "us", "eu", "jp", "ss"].map(str::to_string)) {
        if !order.contains(&r) {
            // Europe's boxes are often under the UK's own code (Mario Kart DS has `uk`, no `eu`; live 26.11.2026).
            let eu = r == "eu";
            order.push(r);
            if eu && !order.iter().any(|o| o == "uk") {
                order.push("uk".to_string());
            }
        }
    }
    order
}

// ---- pictures ----------------------------------------------------------------------------------------------------

/// A picture of a game ScreenScraper may have.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum Face {
    /// The box's front (`box-2D`): `covers/`, where the libretro box art lives.
    Cover,
    /// The game running (`ss`): `snaps/`.
    Snap,
    /// The title screen (`sstitle`): `titles/`.
    Title,
    /// The box's back (`box-2D-back`).
    BoxBack,
    /// The box's spine (`box-2D-side`).
    BoxSide,
    /// The whole box unfolded (`box-texture`).
    BoxTexture,
    /// The cartridge or disc as a picture (`support-2D`).
    Support,
    /// The cartridge's or disc's label as a texture (`support-texture`).
    SupportTexture,
    /// The game's map (`maps`): not one of the box's faces and never fetched by a run over the library (not in
    /// [`Face::ALL`]); only for the lower screen while playing (`lower_reading`, `manual::fetch_map`).
    Map,
}

impl Face {
    pub const ALL: [Face; 8] = [Face::Cover, Face::Snap, Face::Title, Face::BoxBack, Face::BoxSide, Face::BoxTexture, Face::Support, Face::SupportTexture];

    /// ScreenScraper's media type.
    pub fn media(self) -> &'static str {
        match self {
            Face::Cover => "box-2D",
            Face::Snap => "ss",
            Face::Title => "sstitle",
            Face::BoxBack => "box-2D-back",
            Face::BoxSide => "box-2D-side",
            Face::BoxTexture => "box-texture",
            Face::Support => "support-2D",
            Face::SupportTexture => "support-texture",
            Face::Map => "maps",
        }
    }

    /// The folder under the data folder.
    pub fn folder(self) -> &'static str {
        match self {
            Face::Cover => "covers",
            Face::Snap => "snaps",
            Face::Title => "titles",
            Face::BoxBack => "boxbacks",
            Face::BoxSide => "boxsides",
            Face::BoxTexture => "boxtextures",
            Face::Support => "supports",
            Face::SupportTexture => "supporttextures",
            Face::Map => "maps",
        }
    }

    pub fn from_media(media: &str) -> Option<Face> {
        Face::ALL.into_iter().find(|f| f.media() == media)
    }

    /// The longest side the picture is asked for at (`maxwidth`/`maxheight`): the Brick's 1024x768 shows a cover at
    /// most about 700 pixels high; a cartridge or disc support picture needs at most 512 pixels on a side (lean on
    /// disk and fast to decode, still sharp on 2560x1600); a texture is cut into faces, so it gets twice that.
    pub fn max_edge(self) -> u32 {
        match self {
            Face::Support => 512,
            Face::Snap | Face::Title => 640,
            Face::BoxTexture | Face::SupportTexture | Face::Map => 2048,
            _ => 1024,
        }
    }
}

/// Where a picture of a game is kept, whether or not it is there yet: `<data>/<folder>/<system>/<rom stem>.png`, the
/// same rule as the box art (`covers::cover_path`) and the libretro pictures (`game_pictures::path`).
pub fn path(data_dir: &Path, face: Face, system: &str, rom: &Path) -> PathBuf {
    let stem = rom.file_stem().and_then(|s| s.to_str()).unwrap_or("unknown");
    crate::media_place::dir(data_dir).join(face.folder()).join(system).join(format!("{stem}.png"))
}

/// A picture of the game that is on the card (from here, the libretro collection or the player), for the renderer's
/// later use of the new faces. Box art: the one the library shows (`covers::active_cover_path`).
pub fn existing(data_dir: &Path, face: Face, system: &str, rom: &Path) -> Option<PathBuf> {
    let p = match face {
        Face::Cover => crate::covers::active_cover_path(data_dir, system, rom),
        _ => path(data_dir, face, system, rom),
    };
    crate::background_io::exists(&p).then_some(p)
}

/// One picture `jeuInfos` lists for a game.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Media {
    pub kind: String,
    pub region: String,
    /// Which disc, card or floppy of a set it is of (`support`, from 1); None for a picture of the whole game or of a
    /// game on one medium.
    pub support: Option<u32>,
    pub format: String,
}

impl Media {
    /// The picture as `media=` asks for it: `support-2D(us)[1]`, `box-2D(eu)`, `support-2D[1]` without a region. The
    /// number is part of its name: `support-2D(us)` is answered with `NOMEDIA` where only `support-2D(us)[1]` exists.
    pub fn asked_as(&self) -> String {
        let region = if self.region.is_empty() { String::new() } else { format!("({})", self.region) };
        let support = self.support.map(|n| format!("[{n}]")).unwrap_or_default();
        format!("{}{region}{support}", self.kind)
    }
}

/// The place of a picture's region in `order`; one not in it comes last.
fn region_rank(order: &[String], region: &str) -> usize {
    order.iter().position(|r| r == region).unwrap_or(order.len())
}

/// The picture of `face` to fetch from what a game has, for disc `disc` of its set (1: the only disc, the first one, or
/// a playlist; only a disc's or cartridge's own picture differs from disc to disc): one of that very disc, a picture
/// without a number counting as disc 1's; then one of the plain type before one with the number in its type
/// (`support-2D-2`); then the first region of `order` that has one, else any; then the one without a number, then the
/// lowest number.
pub fn pick_media<'m>(medias: &'m [Media], face: Face, order: &[String], disc: u32) -> Option<&'m Media> {
    let disc = if matches!(face, Face::Support | Face::SupportTexture) { disc } else { 1 };
    let numbered = |m: &'m Media| {
        if m.kind == face.media() { Some((m, false, m.support)) } else { support_number(&m.kind, face).map(|n| (m, true, Some(n))) }
    };
    medias
        .iter()
        .filter_map(numbered)
        .min_by_key(|(m, in_type, n)| (n.unwrap_or(1) != disc, *in_type, region_rank(order, &m.region), *n))
        .map(|(m, ..)| m)
}

/// Of `medias` that are for the whole set (manuals, maps), the one to fetch: the first region of `order` that has one,
/// else any; its number only decides between two of one region (none first, then the lowest).
fn first_by_region<'m>(medias: impl Iterator<Item = &'m Media>, order: &[String]) -> Option<&'m Media> {
    medias.min_by_key(|m| (region_rank(order, &m.region), m.support))
}

/// Which disc of its set the game file `rom` is, from 1. A playlist starts at its first disc. Else what the file's own
/// name says ("(Disc 2)", "Disk B"), then the Redump list's (`listed`, for "SLES_556.73.bin"), then `rom_support`,
/// ScreenScraper's number for the ROM (0: not said).
fn disc_of(rom: &Path, listed: Option<&str>, rom_support: u32) -> u32 {
    if is_playlist(rom) {
        return 1;
    }
    let said = |name: &str| {
        crate::multidisc::parse_disc_stem(name).map(|d| match d.order {
            crate::multidisc::DiscOrder::Number(n) => n,
            crate::multidisc::DiscOrder::Letter(c) => (c as u32).saturating_sub('A' as u32) + 1,
        })
    };
    let stem = rom.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
    said(stem).or_else(|| listed.and_then(|l| said(Path::new(l).file_stem()?.to_str()?))).unwrap_or(rom_support).max(1)
}

fn is_playlist(rom: &Path) -> bool {
    rom.extension().is_some_and(|e| e.eq_ignore_ascii_case("m3u"))
}

/// Whether ScreenScraper may list the game's disc or label pictures by number: every disc system, and on any other
/// system a playlist or a file named as one of a set ("(Disk 1)").
fn may_be_a_set(system: &str, rom: &Path) -> bool {
    disc::rom_type(system) == "iso"
        || is_playlist(rom)
        || rom.file_stem().and_then(|s| s.to_str()).is_some_and(|s| crate::multidisc::parse_disc_stem(s).is_some())
}

/// The number in a numbered support picture's type: 2 for `support-2D-2` asked as [`Face::Support`]. None for the plain
/// type, another type, and every face that isn't a disc's or cartridge's own.
fn support_number(kind: &str, face: Face) -> Option<u32> {
    if !matches!(face, Face::Support | Face::SupportTexture) {
        return None;
    }
    let number = kind.strip_prefix(face.media())?.strip_prefix('-')?;
    number.bytes().all(|b| b.is_ascii_digit()).then(|| number.parse().ok())?
}

// ---- answers -----------------------------------------------------------------------------------------------------

/// A number in an answer: ScreenScraper sends most as strings ("20000").
fn num(v: &Value, key: &str) -> u32 {
    match v.get(key) {
        Some(Value::Number(n)) => n.as_u64().map_or(0, |n| n.min(u32::MAX as u64) as u32),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

fn text(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// Which medium of a set a listed picture is of: its `support`, else the `[2]` that ends the `media` in its address.
/// None for a picture without a number.
fn media_support(m: &Value) -> Option<u32> {
    let from_address = || {
        let address = text(m, "url");
        let media = address.split(['?', '&']).find_map(|p| p.strip_prefix("media="))?;
        let media = media.replace("%5B", "[").replace("%5b", "[").replace("%5D", "]").replace("%5d", "]");
        media.strip_suffix(']')?.rsplit_once('[')?.1.parse().ok()
    };
    Some(num(m, "support")).filter(|n| *n > 0).or_else(from_address).filter(|n| *n > 0)
}

/// What `ssuser` says of the account's limits and today's use (`ssuserInfos`, and every `jeuInfos`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Quota {
    /// The account's name; empty for a guest.
    pub user: String,
    pub max_threads: u32,
    /// KB/s; 0: not said.
    pub max_kbps: u32,
    pub per_min: u32,
    pub per_day: u32,
    pub ko_per_day: u32,
    pub today: u32,
    pub ko_today: u32,
}

impl Quota {
    pub fn from_ssuser(u: &Value) -> Quota {
        // The documentation spells the per-minute limit two ways.
        let per_min = match num(u, "maxrequestspermin") {
            0 => num(u, "maxrequestsperdmin"),
            n => n,
        };
        Quota {
            user: text(u, "id"),
            max_threads: num(u, "maxthreads"),
            max_kbps: num(u, "maxdownloadspeed"),
            per_min,
            per_day: num(u, "maxrequestsperday"),
            ko_per_day: num(u, "maxrequestskoperday"),
            today: num(u, "requeststoday"),
            ko_today: num(u, "requestskotoday"),
        }
    }

    /// The day's limit is reached, before the server says so.
    pub fn day_over(&self) -> Option<Refusal> {
        if self.per_day > 0 && self.today >= self.per_day {
            Some(Refusal::QuotaToday)
        } else if self.ko_per_day > 0 && self.ko_today >= self.ko_per_day {
            Some(Refusal::UnknownToday)
        } else {
            None
        }
    }

    /// The pause between two requests that keeps under the per-minute limit.
    pub fn gap(&self) -> Duration {
        match self.per_min {
            0 => DEFAULT_GAP,
            n => Duration::from_millis(60_000u64.div_ceil(n as u64)),
        }
    }
}

/// The series a game is part of (`familles`) and its place in it (`numeros`), for the series shelf (`series_of`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Series {
    /// The series' names, the main one first (`principale`), each in English (or world-wide) where ScreenScraper has it,
    /// else in its first language (most come only in French).
    pub families: Vec<String>,
    /// Its number in the series, when ScreenScraper gives a plain number.
    pub number: Option<u32>,
}

/// `items` with every key once: the first one of each stays, in the order they come in.
pub(crate) fn first_of_each<T, K: PartialEq + ?Sized>(items: impl IntoIterator<Item = T>, key: impl Fn(&T) -> &K) -> Vec<T> {
    let mut out: Vec<T> = Vec::new();
    for item in items {
        if !out.iter().any(|known| key(known) == key(&item)) {
            out.push(item);
        }
    }
    out
}

/// A list of ScreenScraper's named things (`familles`, `numeros`): each one's name once, the main ones first.
fn named(list: Option<&Value>) -> Vec<String> {
    let Some(items) = list.and_then(Value::as_array) else { return Vec::new() };
    let mut out: Vec<(bool, String)> = items
        .iter()
        .filter_map(|it| {
            let names = it.get("noms").and_then(Value::as_array)?;
            let pick = |lang: &str| names.iter().find(|n| text(n, "langue") == lang).map(|n| text(n, "text"));
            let name = pick("en").or_else(|| pick("wor")).or_else(|| names.first().map(|n| text(n, "text")))?;
            let name = name.trim().to_string();
            (!name.is_empty() && !name.contains(['\t', '\n', ';'])).then(|| (text(it, "principale") == "1", name))
        })
        .collect();
    out.sort_by_key(|(main, _)| !*main);
    first_of_each(out.into_iter().map(|(_, n)| n), |n| n)
}

/// What `jeuInfos` says of a game, as far as the pictures need it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Game {
    pub id: u64,
    /// ScreenScraper's system of the game (`jeu.systeme.id`), which `mediaJeu` wants: not always the one asked by (a
    /// Game Boy Color game in the Game Boy folder is under 10, its parent 9; live 26.11.2026). 0: not said.
    pub system: u32,
    /// The regions ScreenScraper gives the ROM (`rom.romregions`, "fr,us").
    pub rom_regions: Vec<String>,
    /// Which disc of its set the ROM is (`rom.romnumsupport`); 0: not said.
    pub rom_support: u32,
    /// The checksum of the ROM the answer is about (`rom.romcrc`); None: not said.
    pub rom_crc: Option<u32>,
    pub medias: Vec<Media>,
    pub series: Series,
}

/// The game and the account's numbers from a `jeuInfos` answer; None for one that isn't (an error page).
pub fn parse_game(body: &[u8]) -> Option<(Game, Option<Quota>)> {
    let v: Value = serde_json::from_slice(body).ok()?;
    let response = v.get("response")?;
    let jeu = response.get("jeu")?;
    let id: u64 = text(jeu, "id").parse().ok()?;
    let system = jeu.get("systeme").map_or(0, |s| num(s, "id"));
    let rom_regions = jeu
        .get("rom")
        .map(|r| text(r, "romregions"))
        .unwrap_or_default()
        .split(',')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let rom_support = jeu.get("rom").map_or(0, |r| num(r, "romnumsupport"));
    let rom_crc = jeu.get("rom").and_then(|r| u32::from_str_radix(text(r, "romcrc").trim(), 16).ok());
    let medias = jeu
        .get("medias")
        .and_then(Value::as_array)
        .map(|list| {
            let of_parent = |wanted: &dyn Fn(&str) -> bool| -> Vec<Media> {
                list.iter()
                    .filter(|m| wanted(&text(m, "parent")))
                    .map(|m| Media { kind: text(m, "type"), region: text(m, "region").to_ascii_lowercase(), support: media_support(m), format: text(m, "format") })
                    .filter(|m| !m.kind.is_empty())
                    .collect()
            };
            let mut medias = of_parent(&|p| p.is_empty() || p == "jeu");
            // A disc's or cartridge's own picture may hang on the ROM instead of the game. The game's come first, so
            // one of the same type, region and number is still the one taken; nothing else of a ROM's is.
            for m in of_parent(&|p| p == "rom") {
                let support = [Face::Support, Face::SupportTexture].iter().any(|f| m.kind == f.media() || support_number(&m.kind, *f).is_some());
                if support && !medias.iter().any(|g| (&g.kind, &g.region, g.support) == (&m.kind, &m.region, m.support)) {
                    medias.push(m);
                }
            }
            medias
        })
        .unwrap_or_default();
    let quota = response.get("ssuser").map(Quota::from_ssuser);
    let series = Series { families: named(jeu.get("familles")), number: named(jeu.get("numeros")).iter().find_map(|n| n.parse().ok()) };
    Some((Game { id, system, rom_regions, rom_support, rom_crc, medias, series }, quota))
}

/// The account's numbers from an `ssuserInfos` answer.
pub fn parse_user(body: &[u8]) -> Option<Quota> {
    let v: Value = serde_json::from_slice(body).ok()?;
    v.get("response")?.get("ssuser").map(Quota::from_ssuser)
}

// ---- refusals ----------------------------------------------------------------------------------------------------

/// Why a run ended before its games did: each has the player's line ([`Refusal::message`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// 401: the server is too busy for guests and accounts that are not active; or 429 that did not pass.
    Busy,
    /// 403 for pocket-ui's developer id.
    DevRefused,
    /// 403 for the player's login.
    LoginRefused,
    /// 423: the API is closed.
    Closed,
    /// 426: this version of pocket-ui is not accepted any more.
    Outdated,
    /// 430, or the day's count reached: that's it for today.
    QuotaToday,
    /// 431, or the day's count of unknown games reached: that's it for today.
    UnknownToday,
    /// pocket-ui's own brake for a guest (`GUEST_GAMES_PER_DAY`, `GUEST_SHARE`): that's it for today on this handheld.
    DayDone,
    /// A picture's 403 that nothing tells the cause of.
    PicturesRefused,
    /// No answer [`GIVE_UP_AFTER`] times in a row.
    Unreachable,
}

impl Refusal {
    /// The player's line (a toast or the row's text).
    pub fn message(self) -> &'static str {
        match self {
            Refusal::Busy => "ScreenScraper is busy right now. Try again later, or sign in with your ScreenScraper account.",
            Refusal::DevRefused => "ScreenScraper doesn't accept this pocket-ui version. An update will fix it.",
            Refusal::LoginRefused => "ScreenScraper didn't accept your name or password. Check them in Box art & downloads.",
            Refusal::Closed => "ScreenScraper is closed for now. Try again later.",
            Refusal::Outdated => "ScreenScraper wants a newer pocket-ui. Update pocket-ui to download from it.",
            Refusal::QuotaToday => "That's all ScreenScraper allows for today. The rest comes tomorrow.",
            Refusal::UnknownToday => "ScreenScraper didn't know many of your games today. The rest comes tomorrow.",
            Refusal::DayDone => "That's all for today. The rest comes tomorrow.",
            Refusal::PicturesRefused => "ScreenScraper didn't hand out pictures just now. Try again later.",
            Refusal::Unreachable => "Couldn't reach ScreenScraper. Try again later.",
        }
    }

    /// It ends the day, not only this run.
    pub fn for_today(self) -> bool {
        matches!(self, Refusal::QuotaToday | Refusal::UnknownToday | Refusal::DayDone)
    }

    /// The short name the day's file and the log use.
    pub fn code(self) -> &'static str {
        match self {
            Refusal::Busy => "busy",
            Refusal::DevRefused => "dev",
            Refusal::LoginRefused => "login",
            Refusal::Closed => "closed",
            Refusal::Outdated => "outdated",
            Refusal::QuotaToday => "quota",
            Refusal::UnknownToday => "unknown",
            Refusal::DayDone => "day",
            Refusal::PicturesRefused => "pictures",
            Refusal::Unreachable => "unreachable",
        }
    }

    pub(crate) const ALL: [Self; 10] = [
        Self::Busy, Self::DevRefused, Self::LoginRefused, Self::Closed, Self::Outdated,
        Self::QuotaToday, Self::UnknownToday, Self::DayDone, Self::PicturesRefused, Self::Unreachable,
    ];

    fn from_code(code: &str) -> Option<Refusal> {
        Self::ALL.into_iter().find(|r| r.code() == code)
    }
}

/// What a status means for the run; None: one that is about this request only (200, 400, 404, 5xx).
pub fn refusal_for(status: u16, body: &[u8], with_login: bool) -> Option<Refusal> {
    Some(match status {
        401 => Refusal::Busy,
        403 => {
            // The same status for both ids; the text says which: "Vérifier vos identifiants développeur" or "Vérifier
            // les identifiants utilisateurs" (live, 26.11.2026). A guest never sends a login, so a user line for one
            // is the developer id's fault only when it names it.
            let t = String::from_utf8_lossy(body).to_lowercase();
            let dev = t.contains("veloppeur") || t.contains("developer") || t.contains("devid");
            if with_login && !dev { Refusal::LoginRefused } else { Refusal::DevRefused }
        }
        423 => Refusal::Closed,
        426 => Refusal::Outdated,
        430 => Refusal::QuotaToday,
        431 => Refusal::UnknownToday,
        _ => return None,
    })
}

// ---- the day's state ---------------------------------------------------------------------------------------------

/// Unix seconds when the next day starts in France (ScreenScraper's counts are by French day), taken as UTC+1: in
/// summer that is an hour after the real start, never before it.
pub fn next_french_day(now_unix: u64) -> u64 {
    const DAY: u64 = 86_400;
    const OFFSET: u64 = 3_600;
    ((now_unix + OFFSET) / DAY + 1) * DAY - OFFSET
}

fn now_unix() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The French day `now` (Unix seconds) is in, as [`next_french_day`] counts days (UTC+1).
pub fn french_day(now_unix: u64) -> u64 {
    (now_unix + 3_600) / 86_400
}

/// A guest asks ScreenScraper for at most this many games a day on one handheld; pictures of
/// games already known come on top of it, within [`GUEST_SHARE`].
pub const GUEST_GAMES_PER_DAY: u32 = 1000;
/// A guest uses at most this share (in percent) of the requests a day ScreenScraper allows it, every request counted
/// (`jeuInfos` and each `mediaJeu`): the guests' quota is shared.
pub const GUEST_SHARE: u32 = 50;
/// Requests whose answer says the day's limit (`jeuInfos`, `ssuserInfos`) a quota sends a day while no answer has said
/// it yet: never a run's worth on a guess, and no picture at all. Counted in the day's file.
pub const PROBES: u32 = 5;
/// The day's counts, per quota: `{"guest": {…}, "user:<name>": {…}}`, or `{"broken": <day>}`.
const DAY_FILE: &str = "day.json";

/// What one quota (a guest's, or an account's) has used today on this handheld, kept in the handheld's data folder so a
/// new start, a new run or a second games card the same day goes on counting. Counts only grow within a day: the
/// server's own counts (which move in steps of ten) raise them, never lower them; only a booking whose request didn't go
/// after all is taken back ([`Client::unreserve`]). Changed only through [`book`] and
/// its siblings, under one lock for the whole program, on the file as it is on the card.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ledger {
    /// [`french_day`] these counts are of.
    pub day: u64,
    /// Requests booked (every `jeuInfos`, `ssuserInfos` and `mediaJeu`, before it goes).
    pub requests: u32,
    /// Of those, the ones that found nothing (404).
    pub ko: u32,
    /// Games asked for (`jeuInfos` for a game not in the index).
    pub games: u32,
    /// Requests booked while the day's limit was not known ([`PROBES`] at most).
    pub probes: u32,
    /// The day's limits as the last answer said them (0: not said yet).
    pub per_day: u32,
    pub ko_per_day: u32,
    /// The day ended (430, 431, a broken file): nothing more is asked until the next day.
    pub over: Option<Refusal>,
}

/// What a request is booked as ([`book`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Booking {
    /// `jeuInfos` for a game not in the index: a request and a game, in one.
    Game,
    /// A request whose answer says the day's limit (`jeuInfos` again, `ssuserInfos`).
    Ask,
    /// A picture (`mediaJeu`, `mediaSysteme`): only on a known limit.
    Media,
}

/// Why a request was not booked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotBooked {
    Refused(Refusal),
    /// A guest's games are used up for today: this new game waits for tomorrow; known games' pictures go on.
    GameHeld,
}

/// Whose quota counts: a guest's, or the account's.
pub fn quota_of(login: Option<&Login>) -> String {
    login.map_or_else(|| "guest".to_string(), |l| format!("user:{}", l.user.to_lowercase()))
}

/// The day's file could not be read as one, or not written: no request goes until it can be (a
/// full, read-only or damaged card must not start the day afresh).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unreadable;

/// The one owner of the day's file in the program: every client (spines, labels, a sign-in's check, …) books under it.
static DAY: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn day_file(data_dir: &Path) -> PathBuf {
    dir(data_dir).join(DAY_FILE)
}

/// A quota's entry as the file has it, checked field by field: every count a whole number, the day's end one of the
/// known ones or none. Anything else is a damaged entry (None).
fn entry_from(v: &Value) -> Option<Ledger> {
    let o = v.as_object()?;
    let n = |k: &str| o.get(k)?.as_u64().filter(|&n| n <= u32::MAX as u64).map(|n| n as u32);
    let over = match o.get("over")? {
        Value::Null => None,
        Value::String(code) => Some(Refusal::from_code(code)?),
        _ => return None,
    };
    Some(Ledger { day: o.get("day")?.as_u64()?, requests: n("requests")?, ko: n("ko")?, games: n("games")?, probes: n("probes")?, per_day: n("per_day")?, ko_per_day: n("ko_per_day")?, over })
}

fn entry_to(l: &Ledger) -> Value {
    serde_json::json!({
        "day": l.day, "requests": l.requests, "ko": l.ko, "games": l.games, "probes": l.probes,
        "per_day": l.per_day, "ko_per_day": l.ko_per_day, "over": l.over.map(Refusal::code),
    })
}

/// The day's file as it is: none is a new one; one that can't be read, isn't an object, or has a damaged entry or
/// marker is `Unreadable`. Read directly, never through `background_io`, whose reads a game's start cancels: an
/// empty answer must never pass for an empty file.
fn read_days(data_dir: &Path) -> Result<serde_json::Map<String, Value>, Unreadable> {
    let days = match std::fs::read_to_string(day_file(data_dir)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(serde_json::Map::new()),
        Err(_) => return Err(Unreadable),
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(m)) => m,
            _ => return Err(Unreadable),
        },
    };
    let fine = days.iter().all(|(k, v)| if k == "broken" { v.as_u64().is_some() } else { entry_from(v).is_some() });
    if fine { Ok(days) } else { Err(Unreadable) }
}

/// Under the program's one lock: the day's file read as it is now, `who`'s counts for the day `now` is in (a new day
/// starts at nought, keeping the limits), `f` on them, and the file written back when they changed. A day marked broken
/// holds every quota (nothing is written then).
fn transact<R>(data_dir: &Path, who: &str, now: u64, f: impl FnOnce(&mut Ledger) -> R) -> Result<(R, Ledger), Unreadable> {
    let _owner = DAY.lock().unwrap_or_else(|e| e.into_inner());
    let mut days = read_days(data_dir)?;
    let today = french_day(now);
    if days.get("broken").and_then(Value::as_u64) == Some(today) {
        let mut l = Ledger { day: today, over: Some(Refusal::DayDone), ..Ledger::default() };
        let r = f(&mut l);
        return Ok((r, Ledger { over: Some(Refusal::DayDone), ..l }));
    }
    let mut l = days.get(who).and_then(entry_from).unwrap_or(Ledger { day: today, ..Ledger::default() });
    // Forward only: an answer booked on the day before (`Client::note`) never turns a newer day back.
    if l.day < today {
        l = l.next_day(now);
    }
    let before = l.clone();
    let r = f(&mut l);
    // Written only when the counts changed: a look (`Ledger::load`, `day_over`) never writes, so a look at another day
    // can't drop today's broken mark.
    if l != before {
        days.remove("broken");
        days.insert(who.to_string(), entry_to(&l));
        let _ = std::fs::create_dir_all(dir(data_dir));
        crate::fsutil::write_atomic(&day_file(data_dir), Value::Object(days).to_string().as_bytes()).map_err(|_| Unreadable)?;
    }
    Ok((r, l))
}

/// Books one request of `login`'s quota at `now`, before it goes: the day turned over first, its limits checked, the
/// request (and for a new game the game, in the same booking) counted, all on the card. The counts after it come back.
pub fn book(data_dir: &Path, login: Option<&Login>, kind: Booking, now: u64) -> Result<Ledger, NotBooked> {
    let guest = login.is_none();
    match transact(data_dir, &quota_of(login), now, |l| l.book(kind, guest)) {
        Ok((Ok(()), l)) => Ok(l),
        Ok((Err(why), _)) => Err(why),
        Err(Unreadable) => Err(NotBooked::Refused(Refusal::DayDone)),
    }
}

/// What an answer said, taken in under the same lock: the limits, and counts only raised (`Ledger::take`); a day's end
/// (`over`); a miss (`ko`). False when the file can't be kept (the next booking then refuses).
pub fn note(data_dir: &Path, login: Option<&Login>, now: u64, f: impl FnOnce(&mut Ledger)) -> bool {
    transact(data_dir, &quota_of(login), now, f).is_ok()
}

impl Ledger {
    /// `who`'s counts for the day `now` is in, as the file has them (`Unreadable`: there and damaged).
    pub fn load(data_dir: &Path, who: &str, now: u64) -> Result<Ledger, Unreadable> {
        transact(data_dir, who, now, |_| ()).map(|((), l)| l)
    }

    /// The same quota on the day `now` is in: nothing used yet, the limits last said kept.
    pub fn next_day(&self, now: u64) -> Ledger {
        Ledger { day: french_day(now), per_day: self.per_day, ko_per_day: self.ko_per_day, ..Ledger::default() }
    }

    /// Puts these counts in place of `who`'s (setting up a day in tests and tools). False when the file can't be read
    /// as one (nothing is written over it then) or written.
    pub fn save(&self, data_dir: &Path, who: &str) -> bool {
        let me = self.clone();
        transact(data_dir, who, self.day * 86_400, move |l| *l = me).is_ok()
    }

    /// The day's file broke: it starts again as `{"broken": <today>}`, which holds every quota back for the rest of the
    /// day (it can't tell what today used); tomorrow every quota starts afresh. False when even that can't be written.
    pub fn reset_broken(data_dir: &Path, now: u64) -> bool {
        let _owner = DAY.lock().unwrap_or_else(|e| e.into_inner());
        if read_days(data_dir).is_ok() {
            return true;
        }
        let _ = std::fs::create_dir_all(dir(data_dir));
        crate::fsutil::write_atomic(&day_file(data_dir), serde_json::json!({ "broken": french_day(now) }).to_string().as_bytes()).is_ok()
    }

    /// The requests a day this quota may use: an account's whole day, a guest's [`GUEST_SHARE`] of its own. None while
    /// no answer has said the day's limit.
    pub fn allowed(&self, guest: bool) -> Option<u32> {
        match self.per_day {
            0 => None,
            n if guest => Some(n * GUEST_SHARE / 100),
            n => Some(n),
        }
    }

    /// What ends the day before the next request (None: it may be sent, `book` has the rest). A limit of nought is
    /// reached, never "no limit".
    pub fn limit(&self, guest: bool) -> Option<Refusal> {
        if self.over.is_some() {
            return self.over;
        }
        if let Some(allowed) = self.allowed(guest) {
            if self.requests >= allowed {
                return Some(if guest { Refusal::DayDone } else { Refusal::QuotaToday });
            }
        }
        if self.ko_per_day > 0 && self.ko >= self.ko_per_day {
            return Some(Refusal::UnknownToday);
        }
        (self.per_day == 0 && self.probes >= PROBES).then_some(Refusal::Unreachable)
    }

    /// A guest may still ask for another game today.
    pub fn game_allowed(&self, guest: bool) -> bool {
        !guest || self.games < GUEST_GAMES_PER_DAY
    }

    /// One booking on these counts (`book`).
    fn book(&mut self, kind: Booking, guest: bool) -> Result<(), NotBooked> {
        if let Some(r) = self.limit(guest) {
            return Err(NotBooked::Refused(r));
        }
        if self.per_day == 0 {
            // Only requests that bring the limit, and only a few.
            if kind == Booking::Media {
                return Err(NotBooked::Refused(Refusal::Unreachable));
            }
            self.probes += 1;
        }
        if kind == Booking::Game {
            if !self.game_allowed(guest) {
                return Err(NotBooked::GameHeld);
            }
            self.games += 1;
        }
        self.requests = self.requests.saturating_add(1);
        Ok(())
    }

    /// Takes [`Ledger::book`]'s last booking, of `kind`, back.
    fn unbook(&mut self, kind: Booking) {
        if self.per_day == 0 {
            self.probes = self.probes.saturating_sub(1);
        }
        if kind == Booking::Game {
            self.games = self.games.saturating_sub(1);
        }
        self.requests = self.requests.saturating_sub(1);
    }

    /// What an answer's `ssuser` said: the limits, and today's counts where they are higher than this handheld's.
    pub fn take(&mut self, q: &Quota) {
        if q.per_day > 0 {
            self.per_day = q.per_day;
        }
        if q.ko_per_day > 0 {
            self.ko_per_day = q.ko_per_day;
        }
        self.requests = self.requests.max(q.today);
        self.ko = self.ko.max(q.ko_today);
    }
}

/// The day's end that holds for `login`'s quota at `now` (a guest's day and an account's are separate); a damaged day's
/// file holds every quota back.
pub fn day_over(data_dir: &Path, login: Option<&Login>, now: u64) -> Option<Refusal> {
    match Ledger::load(data_dir, &quota_of(login), now) {
        Ok(l) => l.limit(login.is_none()),
        Err(Unreadable) => Some(Refusal::DayDone),
    }
}

// ---- the index ---------------------------------------------------------------------------------------------------

/// What ScreenScraper said of one game file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    /// Known: its id, its system (0: the one asked by) and the pictures it has.
    Found { game: u64, system: u32, medias: Vec<Media>, rom_regions: Vec<String>, rom_support: RomSupport, series: Series },
    /// Not known by this checksum: not asked again until the file changes.
    Missing,
}

/// Which disc of its set a known game's file is, and whether its line has its pictures' numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RomSupport {
    /// A line from before pictures were kept with their number: its disc and label pictures can't be relied on
    /// ([`misses_numbers`]).
    Unnumbered,
    /// Such a line once its game was asked for again, whatever came of it ([`tried`]): never asked for by its id any more,
    /// not even to learn the day's limit.
    Asked,
    /// The file's disc, as far as ScreenScraper's answer is surely about this file (0: not said).
    Disc(u32),
}

impl RomSupport {
    /// The file's disc; 0: not said.
    fn disc(self) -> u32 {
        match self {
            RomSupport::Disc(n) => n,
            RomSupport::Unnumbered | RomSupport::Asked => 0,
        }
    }

    /// Its mark in the index line; None: a line without one.
    fn mark(self) -> Option<String> {
        match self {
            RomSupport::Unnumbered => None,
            RomSupport::Asked => Some("#?".to_string()),
            RomSupport::Disc(n) => Some(format!("#{n}")),
        }
    }

    fn from_mark(mark: Option<&str>) -> RomSupport {
        match mark {
            None => RomSupport::Unnumbered,
            Some("?") => RomSupport::Asked,
            Some(n) => RomSupport::Disc(n.parse().unwrap_or(0)),
        }
    }

    /// The same once the game was asked for by its id.
    fn asked(self) -> RomSupport {
        if self == RomSupport::Unnumbered { RomSupport::Asked } else { self }
    }
}

/// `<data>/screenscraper/<system>.tsv`: one line per game file, `stem  crc  size  state`, state `-` (not known) or
/// `<game id> <rom regions> #<rom support>,<type(region)[support].format>,…`. Valid for a file while its CRC and size are
/// the same. The `#` marks a line whose pictures have their numbers, `#?` an older one that was asked for again
/// ([`RomSupport`]); a version that doesn't know it passes over it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Index {
    files: BTreeMap<String, (u32, u64, Entry)>,
}

fn index_file(data_dir: &Path, system: &str) -> PathBuf {
    dir(data_dir).join(format!("{system}.tsv"))
}

fn media_text(m: &Media) -> String {
    let support = m.support.map(|n| format!("[{n}]")).unwrap_or_default();
    format!("{}({}){support}.{}", m.kind, m.region, m.format)
}

fn media_from(s: &str) -> Option<Media> {
    let (kind, rest) = s.split_once('(')?;
    let (region, rest) = rest.split_once(')')?;
    let (support, format) = match rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
        Some((n, format)) => (Some(n.parse().ok()?), format),
        None => (None, rest),
    };
    Some(Media { kind: kind.to_string(), region: region.to_string(), support, format: format.trim_start_matches('.').to_string() })
}

/// Whether the known game's line is from before pictures were kept with their number and may be of a set: its disc and
/// label pictures were asked for without it, answered with `NOMEDIA` and taken off the line. It is asked for once more
/// when one of them is still missing.
fn misses_numbers(entry: &Entry, system: &str, rom: &Path) -> bool {
    matches!(entry, Entry::Found { rom_support: RomSupport::Unnumbered, .. }) && may_be_a_set(system, rom)
}

/// The line as it is noted right before its one more question goes: all it knows, and the mark that it was asked.
fn tried(entry: &Entry) -> Entry {
    let mut entry = entry.clone();
    if let Entry::Found { rom_support, .. } = &mut entry {
        *rom_support = rom_support.asked();
    }
    entry
}

/// The known game `old` with what a later answer about the same game (`new`, asked for by its id) says: its pictures are
/// added, and nothing known before is lost when the answer lacks it (a manual, a map, a box back, the series). Only a
/// picture kept without its number gives way to the numbered ones of its type, a disc's own in every region, any other in
/// its own region: it doesn't exist under the plain name. Its series are added after the known ones, each once. An answer
/// to an id says nothing of the ROM, so what the line says of it stays, except that the regions the file names itself
/// (`own`) are used where there are any.
fn refreshed(old: &Entry, new: Game, own: Vec<String>) -> Entry {
    let Entry::Found { game, system, medias, rom_regions, rom_support, series } = old else { return old.clone() };
    let own_print = |m: &Media| m.kind == Face::Support.media() || m.kind == Face::SupportTexture.media();
    let given_way = |m: &Media| {
        m.support.is_none() && new.medias.iter().any(|n| n.support.is_some() && n.kind == m.kind && (n.region == m.region || own_print(m)))
    };
    let same = |a: &Media, b: &Media| (&a.kind, &a.region, a.support) == (&b.kind, &b.region, b.support);
    let families = first_of_each(series.families.iter().cloned().chain(new.series.families), |name| name);
    let kept: Vec<Media> = medias.iter().filter(|m| !given_way(m) && !new.medias.iter().any(|n| same(n, m))).cloned().collect();
    Entry::Found {
        game: *game,
        system: if new.system == 0 { *system } else { new.system },
        medias: new.medias.into_iter().chain(kept).collect(),
        rom_regions: if own.is_empty() { rom_regions.clone() } else { own },
        rom_support: rom_support.asked(),
        series: Series { families, number: new.series.number.or(series.number) },
    }
}

impl Index {
    pub fn load(data_dir: &Path, system: &str) -> Index {
        let text = crate::background_io::read_to_string(index_file(data_dir, system)).unwrap_or_default();
        let files = text
            .lines()
            .filter_map(|l| {
                let f: Vec<&str> = l.split('\t').collect();
                // The series' two columns came later (`series_of`): a line without them has none.
                let (stem, crc, size, state, families, number) = match f[..] {
                    [stem, crc, size, state] => (stem, crc, size, state, "-", "-"),
                    [stem, crc, size, state, families, number] => (stem, crc, size, state, families, number),
                    _ => return None,
                };
                let entry = if state == "-" {
                    Entry::Missing
                } else {
                    let mut parts = state.splitn(3, ' ');
                    // `<game id>` or `<game id>@<system id>` (a game under another system than the folder's).
                    let id = parts.next()?;
                    let (game, system) = match id.split_once('@') {
                        Some((g, s)) => (g.parse().ok()?, s.parse().ok()?),
                        None => (id.parse().ok()?, 0),
                    };
                    let regions = parts.next().unwrap_or("-");
                    let rom_regions = if regions == "-" { Vec::new() } else { regions.split(',').map(str::to_string).collect() };
                    let listed = parts.next().unwrap_or("");
                    let rom_support = RomSupport::from_mark(listed.split(',').find_map(|m| m.strip_prefix('#')));
                    let medias = listed.split(',').filter_map(media_from).collect();
                    let families = if families == "-" { Vec::new() } else { first_of_each(families.split(';').map(str::to_string), |name| name) };
                    Entry::Found { game, system, medias, rom_regions, rom_support, series: Series { families, number: number.parse().ok() } }
                };
                Some((stem.to_string(), (u32::from_str_radix(crc, 16).ok()?, size.parse().ok()?, entry)))
            })
            .collect();
        Index { files }
    }

    pub fn save(&self, data_dir: &Path, system: &str) -> std::io::Result<()> {
        let mut out = String::new();
        for (stem, (crc, size, entry)) in &self.files {
            let (state, families, number) = match entry {
                Entry::Missing => ("-".to_string(), "-".to_string(), "-".to_string()),
                Entry::Found { game, system, medias, rom_regions, rom_support, series } => {
                    let regions = if rom_regions.is_empty() { "-".to_string() } else { rom_regions.join(",") };
                    let id = if *system == 0 { game.to_string() } else { format!("{game}@{system}") };
                    let families = if series.families.is_empty() { "-".to_string() } else { series.families.join(";") };
                    let number = series.number.map_or_else(|| "-".to_string(), |n| n.to_string());
                    let listed: Vec<String> = rom_support.mark().into_iter().chain(medias.iter().map(media_text)).collect();
                    (format!("{id} {regions} {}", listed.join(",")), families, number)
                }
            };
            out.push_str(&format!("{stem}\t{crc:08X}\t{size}\t{state}\t{families}\t{number}\n"));
        }
        std::fs::create_dir_all(dir(data_dir))?;
        crate::fsutil::write_atomic(&index_file(data_dir, system), out.as_bytes())
    }

    /// What is known of the file `stem` with this identity (a changed file is unknown again).
    pub fn get(&self, stem: &str, id: &Identity) -> Option<&Entry> {
        self.files.get(stem).filter(|(crc, size, _)| (*crc, *size) == (id.crc, id.size)).map(|(_, _, e)| e)
    }

    /// The line that stands for the file `rom`: its own ([`Index::get`]), else a known game's under the identity 1.0.0
    /// gave the same playlist ([`disc::former_identity`]).
    fn line(&self, system: &str, rom: &Path, stem: &str, id: &Identity) -> Option<&Entry> {
        self.get(stem, id).or_else(|| {
            let former = disc::former_identity(system, rom, id)?;
            self.get(stem, &former).filter(|e| matches!(e, Entry::Found { .. }))
        })
    }

    pub fn set(&mut self, stem: &str, id: &Identity, entry: Entry) {
        self.files.insert(stem.to_string(), (id.crc, id.size, entry));
    }

    /// Of the files `present` (stem and size of each on the card now), at least `n` ScreenScraper didn't know and none it
    /// did. Lines of files that are gone or changed don't count: a new pack in the folder starts afresh.
    pub fn only_misses(&self, n: usize, present: &HashMap<String, u64>) -> bool {
        let mut misses = 0;
        for (stem, (_, size, e)) in &self.files {
            if present.get(stem) != Some(size) {
                continue;
            }
            match e {
                Entry::Missing => misses += 1,
                Entry::Found { .. } => return false,
            }
        }
        misses >= n
    }

    /// Forgets a file ("Refresh artwork" on the game card).
    pub fn remove(&mut self, stem: &str) {
        self.files.remove(stem);
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}

/// "Refresh artwork": the game's line goes, so the next run asks for it afresh. The pictures stay; the game card's
/// look-up removes the ones it shows itself (`rom_id::forget`).
pub fn forget(data_dir: &Path, system: &str, rom: &Path) {
    let stem = rom.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
    let mut index = Index::load(data_dir, system);
    if index.files.contains_key(stem) {
        index.remove(stem);
        let _ = index.save(data_dir, system);
    }
}

/// "Refresh artwork" on the game's card, ScreenScraper's part: the game's line in the index, the pictures only
/// ScreenScraper brings (spine, back, box texture, disc or cartridge label, logo) and its description and facts go,
/// so a wrong match leaves nothing behind and the next run asks afresh. Box art, title screen and screenshot are
/// `rom_id::forget`'s.
pub fn forget_all(data_dir: &Path, system: &str, rom: &Path) {
    forget(data_dir, system, rom);
    for face in [Face::BoxSide, Face::BoxBack, Face::BoxTexture, Face::Support, Face::SupportTexture] {
        let _ = std::fs::remove_file(path(data_dir, face, system, rom));
    }
    crate::screenscraper_facts::forget(data_dir, system, rom);
}

/// The series of each game ScreenScraper knows in `system`, by ROM stem (`<data>/screenscraper/<system>.tsv`): for
/// the series shelf, read on its own thread, never on the UI's. Games it doesn't know, and games without a series, are
/// not in it.

pub fn series_of(data_dir: &Path, system: &str) -> HashMap<String, (Vec<String>, Option<u32>)> {
    Index::load(data_dir, system)
        .files
        .into_iter()
        .filter_map(|(stem, (_, _, e))| match e {
            Entry::Found { series, .. } if !series.families.is_empty() || series.number.is_some() => Some((stem, (series.families, series.number))),
            _ => None,
        })
        .collect()
}

// ---- the client --------------------------------------------------------------------------------------------------

/// Time for the client: the real one, or the tests' (which only counts).
pub trait Clock {
    fn now(&self) -> Duration;
    /// The wall clock's Unix seconds, for the day's counts (tests set it to stand at midnight).
    fn unix(&self) -> u64 {
        now_unix()
    }
    /// Waits `d` unless `stop` says so first; false when it was stopped.
    fn wait(&self, d: Duration, stop: &dyn Fn() -> bool) -> bool;
}

/// The real clock: waits in short steps so a stop (a game starts, B) is seen within a fifth of a second.
pub struct RealClock(Instant);

impl RealClock {
    pub fn new() -> RealClock {
        RealClock(Instant::now())
    }
}

impl Default for RealClock {
    fn default() -> Self {
        RealClock::new()
    }
}

impl Clock for RealClock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }

    fn wait(&self, d: Duration, stop: &dyn Fn() -> bool) -> bool {
        let end = Instant::now() + d;
        loop {
            if stop() {
                return false;
            }
            let now = Instant::now();
            if now >= end {
                return true;
            }
            std::thread::sleep((end - now).min(Duration::from_millis(200)));
        }
    }
}

/// The answer to one request, for the request only (what ends the run is a [`Refusal`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    Ok(Vec<u8>),
    /// 404: not known.
    NotFound,
    /// 400: the request was wrong for this game (a name ScreenScraper refuses).
    Bad,
    /// No answer, a server error or a page that is no answer: asked again on the next run.
    NoAnswer,
    /// Not sent: a guest's games are used up for today ([`NotBooked::GameHeld`]), or the card didn't take the note that a
    /// question that may go only once goes now ([`Client::game_by_id`]).
    Held,
}

/// A picture's download.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Got {
    /// In place.
    Saved,
    /// ScreenScraper has none (`NOMEDIA`, 404) or sent what pocket-ui can't show.
    Nothing,
    /// No answer: tried again on the next run.
    NoAnswer,
}

/// What came of asking for a console's logo ([`Client::download_system_spine`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemSpineFetch {
    /// A new one is on the card.
    Saved,
    /// There is one already: the player's own, or ScreenScraper's.
    Present,
    /// ScreenScraper has none for this console (asked now, or within the last day).
    Missing,
    /// None is ever asked for: ScreenScraper has no logo of this console's own, or its name is no file name.
    Unsupported,
    /// Not asked: nothing has said the day's limit yet. As soon as an answer has, it can be.
    LimitUnknown,
    /// Asked, and the connection failed: there is no point in asking for another one now.
    Unreachable,
    /// Not asked (stopped, no card), or no usable answer: again on the next run.
    Skipped,
}

/// How long a logo ScreenScraper doesn't have is not asked for again (seconds).
pub const SPINE_MISS_TTL: u64 = 86_400;
/// The logos it doesn't have, `quota  key  media  region  unix seconds`, a line each. The quota's name is hashed: the
/// account's stands in the login's file only.
const SPINE_MISSES: &str = "system-spines-missing.tsv";

/// The logos a quota was told don't exist, each of a console's name, a kind and a region.
struct SpineMisses {
    file: PathBuf,
    who: String,
    now: u64,
    lines: Vec<String>,
}

impl SpineMisses {
    fn load(data_dir: &Path, login: Option<&Login>, now: u64) -> SpineMisses {
        let file = dir(data_dir).join(SPINE_MISSES);
        // A time ahead of the clock counts for nothing: a clock set back must not hold a logo off for longer.
        let fresh = |line: &&str| line.rsplit('\t').next().and_then(|at| at.parse::<u64>().ok()).is_some_and(|at| at <= now && now - at < SPINE_MISS_TTL);
        let lines = std::fs::read_to_string(&file).map(|t| t.lines().filter(fresh).map(str::to_string).collect()).unwrap_or_default();
        let who = crate::fsutil::sha256_hex(quota_of(login).as_bytes())[..16].to_string();
        SpineMisses { file, who, now, lines }
    }

    fn line(&self, key: &str, media: &str, region: &str) -> String {
        format!("{}\t{key}\t{media}\t{region}\t", self.who)
    }

    fn has(&self, key: &str, media: &str, region: &str) -> bool {
        let line = self.line(key, media, region);
        self.lines.iter().any(|l| l.starts_with(&line))
    }

    /// A card that refuses it only costs the question again.
    fn add(&mut self, key: &str, media: &str, region: &str) {
        self.lines.push(format!("{}{}", self.line(key, media, region), self.now));
        let text: String = self.lines.iter().flat_map(|l| [l, "\n"]).collect();
        let _ = crate::fsutil::write_atomic(&self.file, text.as_bytes());
    }
}

/// ScreenScraper's id of the console whose logo `key` shows; None: it has none for it, or another one's.
fn system_spine_id(key: &str) -> Option<u32> {
    if crate::media::system_spine::borrows_a_logo(key) {
        return None;
    }
    system_id(if key == "snes-us" { "snes" } else { key })
}

/// The way to ScreenScraper: one request at a time, at the account's pace, within its day.
pub struct Client<'a> {
    net: &'a dyn Net,
    clock: &'a dyn Clock,
    base: String,
    dev: Dev,
    login: Option<Login>,
    pub quota: Quota,
    /// When the last request ended (the clock's time).
    last: Option<Duration>,
    /// Requests in a row without an answer.
    pub silent: usize,
    /// The counts of the quota of `login` as the last booking left them (what the run looks at; the file decides),
    /// and the data folder of the day's file ([`Client::keep_day`]).
    pub ledger: Ledger,
    day_dir: Option<PathBuf>,
    /// The day the last request was booked on: its answer is counted on that day (review round 4), even when it
    /// comes after midnight.
    booked_day: u64,
    /// The last picture's connection failed (no answer, or one that broke off).
    no_connection: bool,
    /// The account was asked for the day's limit because a logo needed it: once is enough.
    limit_asked: bool,
}

/// A part of an answer the day's file still has to take (`UNSAVED`).
#[derive(Clone, Debug)]
enum Unsaved {
    Miss,
    Over(Refusal),
    Quota(Quota),
}


/// One request at a time on the whole handheld, whatever asks (the run, a sign-in's check): ScreenScraper's `maxthreads`
/// is 1 for guests and most accounts.
static LANE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Answers' parts the card refused to take (a miss, a day's end, a limit), for every client in the program: whoever books
/// next writes them first, and nothing goes until they are written (review round 5: they lived in the client that got
/// them, which a run's end dropped). Per data folder, quota and the day the request was booked on.
static UNSAVED: std::sync::Mutex<Vec<(PathBuf, String, u64, Unsaved)>> = std::sync::Mutex::new(Vec::new());

/// Writes one answer's part on `day` of `who`'s counts in `data_dir` (a newer day is left as it is). The counts after
/// it, or Err when the card refused it.
fn write_part(data_dir: &Path, who: &str, day: u64, part: &Unsaved) -> Result<Option<Ledger>, Unreadable> {
    let mut after = None;
    transact(data_dir, who, day * 86_400, |l| {
        if l.day == day {
            match part {
                Unsaved::Miss => l.ko = l.ko.saturating_add(1),
                Unsaved::Over(why) => l.over = Some(*why),
                Unsaved::Quota(q) => l.take(q),
            }
            after = Some(l.clone());
        }
    })?;
    Ok(after)
}

/// Writes the parts still waiting for `data_dir` (every quota's); true when none is left.
fn write_unsaved(data_dir: &Path) -> bool {
    let mut waiting = UNSAVED.lock().unwrap_or_else(|e| e.into_inner());
    waiting.retain(|(dir, who, day, part)| dir != data_dir || write_part(dir, who, *day, part).is_err());
    !waiting.iter().any(|(dir, ..)| dir == data_dir)
}

/// ScreenScraper's own "there is none", sent as a page with status 200.
fn says_none(body: &[u8]) -> bool {
    body.trim_ascii().starts_with(b"NOMEDIA")
}

/// `s` for an address's query.
fn enc(s: &str) -> String {
    crate::covers::percent_encode(s)
}

impl<'a> Client<'a> {
    /// A client of [`API`]. `base` other than an `https://` address is refused (None).
    pub fn new(net: &'a dyn Net, clock: &'a dyn Clock, base: &str, dev: Dev, login: Option<Login>) -> Option<Client<'a>> {
        base.starts_with("https://").then(|| Client {
            net,
            clock,
            base: base.trim_end_matches('/').to_string(),
            dev,
            login,
            quota: Quota::default(),
            last: None,
            silent: 0,
            ledger: Ledger { day: french_day(now_unix()), ..Ledger::default() },
            day_dir: None,
            booked_day: 0,
            no_connection: false,
            limit_asked: false,
        })
    }

    /// The player's own account is in the requests (else a guest's).
    pub fn signed_in(&self) -> bool {
        self.login.is_some()
    }

    /// The ids every request carries. Only ever in an address handed to `Net` (stdin for curl), never logged.
    fn url(&self, endpoint: &str, params: &[(&str, String)]) -> zeroize::Zeroizing<String> {
        use zeroize::Zeroizing;
        let dev_password = Zeroizing::new(enc(&self.dev.password));
        let mut url = format!("{}/{endpoint}?devid={}&devpassword={}&softname={}&output=json",
            self.base, enc(&self.dev.id), dev_password.as_str(), enc(&self.dev.softname));
        for (k, v) in params {
            url.push_str(&format!("&{k}={}", enc(v)));
        }
        if let Some(l) = &self.login {
            url.push_str(&format!("&ssid={}&sspassword=", enc(&l.user)));
            url.push_str(&Zeroizing::new(enc(&l.password)));
        }
        Zeroizing::new(url)
    }

    /// Counts this quota's day in `data_dir` (`Ledger`): what earlier runs, starts and cards used today counts on.
    pub fn keep_day(&mut self, data_dir: &Path) {
        self.day_dir = Some(data_dir.to_path_buf());
        let now = self.clock.unix();
        self.ledger = match Ledger::load(data_dir, &quota_of(self.login.as_ref()), now) {
            Ok(l) => l,
            // A damaged day's file: today is over for every quota (it can't tell what today used).
            Err(Unreadable) => {
                Ledger::reset_broken(data_dir, now);
                Ledger { day: french_day(now), over: Some(Refusal::DayDone), ..Ledger::default() }
            }
        };
    }

    /// What ends this quota's day, as the counts last read say (`book` decides on the file itself). Counts of a day that
    /// has passed say nothing of today's.
    pub fn day_limit(&self) -> Option<Refusal> {
        if self.day_dir.is_none() {
            return Some(Refusal::DayDone);
        }
        if self.ledger.day != french_day(self.clock.unix()) {
            return None;
        }
        self.ledger.limit(self.login.is_none())
    }

    /// The day's limit is known (an answer said it, today or before).
    pub fn limit_known(&self) -> bool {
        self.ledger.per_day > 0
    }

    /// The day's count for the row ("Today: 168 of 5000 lookups"), as the day's file has it now (not the counts this
    /// client saw last: midnight, another client): booked requests and the share this quota may use (0: not known).
    pub fn day_count(&self) -> (u32, u32) {
        let l = match &self.day_dir {
            Some(d) => Ledger::load(d, &quota_of(self.login.as_ref()), self.clock.unix()).unwrap_or_else(|_| self.ledger.clone()),
            None => self.ledger.clone(),
        };
        (l.requests, l.allowed(self.login.is_none()).unwrap_or(0))
    }

    /// Books the request about to go, on the card (`book`): nothing goes without a day's file to count it in, nor before
    /// the answers it couldn't write yet are written.
    fn reserve(&mut self, kind: Booking) -> Result<(), NotBooked> {
        let Some(d) = self.day_dir.clone() else { return Err(NotBooked::Refused(Refusal::DayDone)) };
        if !write_unsaved(&d) {
            return Err(NotBooked::Refused(Refusal::DayDone));
        }
        self.ledger = book(&d, self.login.as_ref(), kind, self.clock.unix())?;
        self.booked_day = self.ledger.day;
        Ok(())
    }

    /// Takes back the booking just made: its request didn't go after all. The caller has held `LANE` since. A card that
    /// refuses this leaves it counted.
    fn unreserve(&mut self, kind: Booking) {
        let (Some(d), day) = (self.day_dir.clone(), self.booked_day) else { return };
        let undone = transact(&d, &quota_of(self.login.as_ref()), day * 86_400, |l| {
            if l.day == day {
                l.unbook(kind);
            }
        });
        if let Ok(((), l)) = undone {
            self.ledger = l;
        }
    }

    /// Writes an answer's part on the day its request was booked on (a newer day is left as it is); kept for the next
    /// booking when the card refuses it.
    fn apply(&mut self, day: u64, part: Unsaved) {
        let Some(d) = self.day_dir.clone() else { return };
        let who = quota_of(self.login.as_ref());
        match write_part(&d, &who, day, &part) {
            Ok(Some(l)) if l.day >= self.ledger.day => self.ledger = l,
            Ok(_) => {}
            Err(Unreadable) => UNSAVED.lock().unwrap_or_else(|e| e.into_inner()).push((d, who, day, part)),
        }
    }

    /// The day ended (430, 431): kept for this quota until the next French day.
    pub fn end_day(&mut self, why: Refusal) {
        let day = if self.booked_day == 0 { french_day(self.clock.unix()) } else { self.booked_day };
        self.apply(day, Unsaved::Over(why));
    }

    /// An answer's parts that count for the quota, taken in before the next request may be booked (the caller holds
    /// `LANE`): a miss, the day's end, the `ssuser` limits.
    fn answered(&mut self, status: u16, refusal: Option<Refusal>, body: &[u8]) {
        self.last = Some(self.clock.now());
        let day = self.booked_day;
        if status == 404 {
            self.apply(day, Unsaved::Miss);
        }
        if let Some(why) = refusal.filter(|r| r.for_today()) {
            self.apply(day, Unsaved::Over(why));
        }
        if status == 200 {
            if let Some(q) = serde_json::from_slice::<Value>(body).ok().and_then(|v| v.get("response")?.get("ssuser").map(Quota::from_ssuser)) {
                self.apply(day, Unsaved::Quota(q.clone()));
                self.quota = Quota { max_threads: q.max_threads.max(self.quota.max_threads), ..q };
            }
        }
    }

    /// Waits for the request's turn: the day's count first, then the per-minute pace.
    fn turn(&mut self, stop: &dyn Fn() -> bool) -> Result<bool, Refusal> {
        if let Some(r) = self.day_limit() {
            return Err(r);
        }
        if let Some(last) = self.last {
            let due = last + self.quota.gap();
            let now = self.clock.now();
            if due > now && !self.clock.wait(due - now, stop) {
                return Ok(false);
            }
        }
        Ok(!stop())
    }


    /// One API request at the account's pace, booked as an [`Booking::Ask`]; 429 is waited out [`BUSY_RETRIES`] times.
    /// `Ok(None)`: stopped.
    pub fn get(&mut self, endpoint: &str, params: &[(&str, String)], stop: &(dyn Fn() -> bool + Sync)) -> Result<Option<Reply>, Refusal> {
        self.get_as(Booking::Ask, endpoint, params, stop)
    }

    fn get_as(&mut self, kind: Booking, endpoint: &str, params: &[(&str, String)], stop: &(dyn Fn() -> bool + Sync)) -> Result<Option<Reply>, Refusal> {
        self.send(kind, endpoint, params, None, stop)
    }

    /// `once`: this may go to the server a single time, ever. It is called when the request is booked and nothing holds it
    /// back any more, and notes that on the card; only when that worked (true) the request goes, else [`Reply::Held`]. A
    /// 429 is waited out but not asked again.
    fn send(&mut self, mut kind: Booking, endpoint: &str, params: &[(&str, String)], mut once: Option<&mut dyn FnMut() -> bool>, stop: &(dyn Fn() -> bool + Sync)) -> Result<Option<Reply>, Refusal> {
        let url = self.url(endpoint, params);
        let mut busy = 0;
        loop {
            if !self.turn(stop)? {
                return Ok(None);
            }
            let lane = LANE.lock().unwrap_or_else(|e| e.into_inner());
            match self.reserve(kind) {
                Ok(()) => {}
                Err(NotBooked::Refused(r)) => return Err(r),
                Err(NotBooked::GameHeld) => return Ok(Some(Reply::Held)),
            }
            // A stop that came while this waited (Off, a sign-out): checked right before it goes.
            if stop() {
                self.unreserve(kind);
                return Ok(None);
            }
            if once.as_mut().is_some_and(|note| !note()) {
                self.unreserve(kind);
                return Ok(Some(Reply::Held));
            }
            // A game is counted once; a retry after 429 is one more request of it.
            kind = if kind == Booking::Game { Booking::Ask } else { kind };
            let Answer { status, body } = self.net.call("GET", &url, None, None);
            // What the answer says of the quota is in the day's file before the next request may be booked.
            let refusal = refusal_for(status, &body, self.login.is_some());
            self.answered(status, refusal, &body);
            drop(lane);
            if let Some(r) = refusal {
                return Err(r);
            }
            let reply = match status {
                200 => Reply::Ok(body),
                404 => Reply::NotFound,
                400 => Reply::Bad,
                429 if busy < BUSY_RETRIES => {
                    busy += 1;
                    if !self.clock.wait(BUSY_WAIT, stop) {
                        return Ok(None);
                    }
                    if once.is_some() {
                        Reply::NoAnswer
                    } else {
                        continue;
                    }
                }
                429 => return Err(Refusal::Busy),
                _ => Reply::NoAnswer,
            };
            self.silent = if reply == Reply::NoAnswer { self.silent + 1 } else { 0 };
            if self.silent >= GIVE_UP_AFTER {
                return Err(Refusal::Unreachable);
            }
            return Ok(Some(reply));
        }
    }

    /// Whether the server's name can be found now, so that a request would leave the handheld ([`Net::resolves`]).
    fn reachable(&self) -> bool {
        self.net.resolves(&self.base)
    }

    /// The account's limits and today's use (`ssuserInfos`). Only for an account: a guest's is refused (403).
    pub fn user_info(&mut self, stop: &(dyn Fn() -> bool + Sync)) -> Result<Option<Quota>, Refusal> {
        match self.get("ssuserInfos.php", &[], stop)? {
            Some(Reply::Ok(body)) => {
                // Its `ssuser` is in the day's file already, once (`answered`, under the lane): only read here.
                Ok(parse_user(&body))
            }
            _ => Ok(None),
        }
    }

    /// The game a file is, by its checksum (`jeuInfos`). `new_game`: it counts as one of the day's games (a guest's
    /// are limited, [`Reply::Held`] when they are used up); the second try without a copier header doesn't.
    pub fn game(&mut self, system_id: u32, crc: u32, size: u64, name: &str, new_game: bool, stop: &(dyn Fn() -> bool + Sync)) -> Result<Option<Reply>, Refusal> {
        let params = [
            ("systemeid", system_id.to_string()),
            ("romtype", "rom".to_string()),
            ("crc", format!("{crc:08X}")),
            ("romtaille", size.to_string()),
            ("romnom", name.to_string()),
        ];
        self.get_as(if new_game { Booking::Game } else { Booking::Ask }, "jeuInfos.php", &params, stop)
    }

    /// An arcade set by its set's name alone (`romnom` "sf2ce.zip"): no checksum and no size, which are the zip's and
    /// would only make ScreenScraper miss it (each miss counts against the day's unknown games).
    pub fn game_by_name(&mut self, system_id: u32, name: &str, new_game: bool, stop: &(dyn Fn() -> bool + Sync)) -> Result<Option<Reply>, Refusal> {
        let params = [("systemeid", system_id.to_string()), ("romtype", "rom".to_string()), ("romnom", name.to_string())];
        self.get_as(if new_game { Booking::Game } else { Booking::Ask }, "jeuInfos.php", &params, stop)
    }

    /// A game already known, by ScreenScraper's id for it (`gameid`): one question instead of a search. Its answer lists the
    /// game's pictures and says nothing of the ROM. `once`: see [`Client::send`].
    fn game_by_id(&mut self, system_id: u32, game: u64, once: Option<&mut dyn FnMut() -> bool>, stop: &(dyn Fn() -> bool + Sync)) -> Result<Option<Reply>, Refusal> {
        let params = [("systemeid", system_id.to_string()), ("gameid", game.to_string())];
        self.send(Booking::Ask, "jeuInfos.php", &params, once, stop)
    }

    /// A disc or large card image by what it says of itself and its name (`romtype`: `"iso"` for discs, `"rom"` for
    /// 3DS/DS/Vita cards, [`disc::steps`]: `serialnum`, `romnom`, `romtaille`), no checksum.
    pub fn game_disc(&mut self, system_id: u32, rom_type: &str, step: &disc::Step, new_game: bool, stop: &(dyn Fn() -> bool + Sync)) -> Result<Option<Reply>, Refusal> {
        let mut params = vec![("systemeid", system_id.to_string()), ("romtype", rom_type.to_string())];
        params.extend(step.params.iter().cloned());
        self.get_as(if new_game { Booking::Game } else { Booking::Ask }, "jeuInfos.php", &params, stop)
    }

    /// Misses may still be spent on guesses by name (arcade sets): under half of the day's unknown games used, the rest
    /// kept for the games asked for by their checksum, which ScreenScraper nearly always knows. While no answer has said
    /// the day's limits (a guest's first look-ups) only the day's first request: the few probes of such a day
    /// ([`PROBES`]) are not spent on guesses that bring no limits back.
    pub fn misses_to_spare(&self) -> bool {
        self.misses_to_spare_for(false)
    }

    /// Like [`misses_to_spare`], but when `allow_probe` is true (a pure Android SAF library with no hashable files to
    /// save probes for) allows up to [`PROBES`] attempts while the day's limits are still unknown so a single miss on
    /// the first game does not lock out the rest of the library.
    fn misses_to_spare_for(&self, allow_probe: bool) -> bool {
        let l = &self.ledger;
        if l.day != french_day(self.clock.unix()) {
            return true;
        }
        if l.per_day == 0 {
            return if allow_probe { l.probes < PROBES } else { l.probes == 0 };
        }
        l.ko_per_day == 0 || l.ko < l.ko_per_day / 2
    }

    /// Downloads one picture into `dest` (by way of `<dest>.part`) unless something is there; kept only as a PNG
    /// pocket-ui will decode (a JPEG sent in spite of `outputformat=png` is made into one, `image::settle_as_png`). Paced like every request, and no faster than the account's download speed. `Ok(None)`:
    /// stopped (Off, a game started), the download given up at once; [`Got::Nothing`] only for ScreenScraper's own
    /// "none" (`NOMEDIA`, 404), never for a stop or a card that refused the file (those are tried again).
    pub fn download(&mut self, system_id: u32, game: u64, face: Face, media: &Media, dest: &Path, stop: &(dyn Fn() -> bool + Sync)) -> Result<Option<Got>, Refusal> {
        if crate::background_io::exists(dest) {
            return Ok(Some(Got::Saved));
        }
        let edge = face.max_edge().to_string();
        let params = [
            ("systemeid", system_id.to_string()),
            ("jeuid", game.to_string()),
            ("media", media.asked_as()),
            ("outputformat", "png".to_string()),
            ("maxwidth", edge.clone()),
            ("maxheight", edge),
        ];
        let url = self.url("mediaJeu.php", &params);
        if let Some(d) = dest.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        self.fetch_picture(&url, &dest.with_extension("part"), MAX_MEDIA_BYTES, stop, &mut |part| {
            // Decoded whole before it is kept: a PNG whose header is right and whose picture is broken would
            // otherwise stay on the card as "there" and never show.
            if crate::image::settle_as_png(part) {
                // A card that refuses the name: tried again on the next run, the picture stays listed.
                if std::fs::rename(part, dest).is_ok() { Got::Saved } else { Got::NoAnswer }
            } else if std::fs::read(part).is_ok_and(|b| says_none(&b)) {
                Got::Nothing
            } else {
                // An error page or a broken file: no answer this time.
                Got::NoAnswer
            }
        })
    }

    /// Fetches the picture at `url` into `part` (at most `max` bytes), booked as a [`Booking::Media`]; `keep` looks at the whole
    /// file, puts it where it belongs and says what it was. `part` is gone afterwards. `Ok(None)`: stopped.
    fn fetch_picture(&mut self, url: &str, part: &Path, max: u64, stop: &(dyn Fn() -> bool + Sync), keep: &mut dyn FnMut(&Path) -> Got) -> Result<Option<Got>, Refusal> {
        let mut busy = 0;
        loop {
            if !self.turn(stop)? {
                return Ok(None);
            }
            let _ = std::fs::remove_file(part);
            let started = self.clock.now();
            // A stop while it downloads (Off, a game) ends the transfer, not only the run after it.
            let stopping = AtomicBool::new(stop());
            let fetched = {
                let _lane = LANE.lock().unwrap_or_else(|e| e.into_inner());
                match self.reserve(Booking::Media) {
                    Ok(()) => {}
                    Err(NotBooked::Refused(r)) => return Err(r),
                    Err(NotBooked::GameHeld) => return Ok(Some(Got::NoAnswer)),
                }
                if stop() {
                    self.unreserve(Booking::Media);
                    return Ok(None);
                }
                let fetched = self.net.fetch(url, "", part, max, &stopping, &|_| {
                    if stop() {
                        stopping.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                });
                // A miss or the day's end in the file before the next request may be booked (a picture's answer has
                // no `ssuser`; a 403 is told apart below, without the lane).
                let status = match fetched {
                    Fetched::Status(s) => s,
                    Fetched::Done => 200,
                    _ => 0,
                };
                let refusal = (status != 403).then(|| refusal_for(status, b"", self.login.is_some())).flatten();
                self.answered(if status == 404 { 404 } else { 0 }, refusal, b"");
                fetched
            };
            use crate::romm::Fetched;
            self.no_connection = matches!(fetched, Fetched::Unreachable | Fetched::Unanswered(_) | Fetched::Broke);
            let got = match fetched {
                Fetched::Done => {
                    let bytes = std::fs::metadata(part).map_or(0, |m| m.len());
                    // The account's download speed: the rest of the time this picture should have taken.
                    if self.quota.max_kbps > 0 {
                        let should = Duration::from_millis(bytes * 1000 / (self.quota.max_kbps as u64 * 1024));
                        let took = self.clock.now().saturating_sub(started);
                        if should > took && !self.clock.wait(should - took, stop) {
                            let _ = std::fs::remove_file(part);
                            return Ok(None);
                        }
                    }
                    if stop() {
                        let _ = std::fs::remove_file(part);
                        return Ok(None);
                    }
                    keep(part)
                }
                Fetched::Status(429) if busy < BUSY_RETRIES => {
                    busy += 1;
                    if !self.clock.wait(BUSY_WAIT, stop) {
                        return Ok(None);
                    }
                    continue;
                }
                Fetched::Status(429) => {
                    let _ = std::fs::remove_file(part);
                    return Err(Refusal::Busy);
                }
                Fetched::Status(403) => {
                    let _ = std::fs::remove_file(part);
                    // The picture's 403 comes without ScreenScraper's line: only a refused login is known for sure (the
                    // account's own answer says so); anything else gets the neutral line, never "update pocket-ui"
                    // on a guess.
                    // A definite answer of the account's (a refused login, the day's end, closed…) is passed on.
                    if self.login.is_some() {
                        match self.user_info(stop) {
                            Err(r) if r != Refusal::Unreachable => return Err(r),
                            _ => {}
                        }
                    }
                    return Err(Refusal::PicturesRefused);
                }
                Fetched::Status(status) => {
                    let _ = std::fs::remove_file(part);
                    if let Some(r) = refusal_for(status, b"", self.login.is_some()) {
                        return Err(r);
                    }
                    if status == 404 { Got::Nothing } else { Got::NoAnswer }
                }
                Fetched::Stopped => {
                    let _ = std::fs::remove_file(part);
                    return Ok(None);
                }
                Fetched::NoSpace | Fetched::CantWrite => Got::NoAnswer,
                Fetched::Unreachable | Fetched::Unanswered(_) | Fetched::Broke => Got::NoAnswer,
            };
            let _ = std::fs::remove_file(part);
            self.silent = if got == Got::NoAnswer { self.silent + 1 } else { 0 };
            if self.silent >= GIVE_UP_AFTER {
                return Err(Refusal::Unreachable);
            }
            return Ok(Some(got));
        }
    }

    /// Fetches the logo of the console `key` (`media::system_spine::key`) when the card has none: ScreenScraper's
    /// one-colour logo in the first region that has it, and only when no region has one, the coloured one. With a logo
    /// of the player's own nothing is asked for. Nothing goes before the day's limit is known (the day's file, a game's
    /// answer, or the account, asked once; a guest has no account to ask).
    pub fn download_system_spine(&mut self, data_dir: &Path, key: &str, limits: crate::media::system_spine::Limits, stop: &(dyn Fn() -> bool + Sync)) -> Result<SystemSpineFetch, Refusal> {
        use crate::media::system_spine::{self as spine, Source};
        let stop = &|| stop() || crate::background_io::paused() || crate::background_io::cancelled();
        let Some(key) = spine::key(key) else { return Ok(SystemSpineFetch::Unsupported) };
        if spine::own_there(data_dir, &key) {
            return Ok(SystemSpineFetch::Present);
        }
        let Some(system_id) = system_spine_id(&key) else { return Ok(SystemSpineFetch::Unsupported) };
        if spine::cached(data_dir, &key, limits).is_some() {
            return Ok(SystemSpineFetch::Present);
        }
        if stop() || !crate::media_place::writable(data_dir) {
            return Ok(SystemSpineFetch::Skipped);
        }
        let mut misses = SpineMisses::load(data_dir, self.login.as_ref(), self.clock.unix());
        let wanted: Vec<(Source, &str, &str)> = [Source::Monochrome, Source::Wheel]
            .into_iter()
            .filter_map(|s| Some((s, s.media()?)))
            .flat_map(|(s, media)| spine::regions(&key).iter().map(move |region| (s, media, *region)))
            .filter(|(_, media, region)| !misses.has(&key, media, region))
            .collect();
        if wanted.is_empty() {
            return Ok(SystemSpineFetch::Missing);
        }
        self.keep_day(data_dir);
        if !self.limit_known() && self.signed_in() && !self.limit_asked {
            self.limit_asked = true;
            self.user_info(stop)?;
        }
        if !self.limit_known() {
            return Ok(if stop() { SystemSpineFetch::Skipped } else { SystemSpineFetch::LimitUnknown });
        }
        let Ok(folder) = spine::cache_folder(data_dir) else { return Ok(SystemSpineFetch::Skipped) };
        let part = folder.join(format!("{key}.part"));
        for (source, media, region) in wanted {
            if spine::own_there(data_dir, &key) {
                return Ok(SystemSpineFetch::Present);
            }
            let params = [("systemeid", system_id.to_string()), ("media", format!("{media}({region})")), ("outputformat", "png".to_string())];
            let url = self.url("mediaSysteme.php", &params);
            let (mut own_came, mut unusable) = (false, false);
            let got = self.fetch_picture(&url, &part, spine::MAX_FILE, stop, &mut |part| {
                let small = std::fs::metadata(part).is_ok_and(|m| m.len() <= spine::MAX_FILE);
                let Some(bytes) = small.then(|| std::fs::read(part).ok()).flatten() else { return Got::NoAnswer };
                if says_none(&bytes) {
                    return Got::Nothing;
                }
                match spine::usable(&bytes, source, limits) {
                    Some(true) => {}
                    // The server did answer: that says nothing against it (`GIVE_UP_AFTER`), nor that it has none.
                    Some(false) => {
                        unusable = true;
                        return Got::Nothing;
                    }
                    None => return Got::NoAnswer,
                }
                own_came = spine::own_there(data_dir, &key);
                if own_came {
                    return Got::Saved;
                }
                // The artwork moved, or its card went, while this came: not into the place it no longer has.
                let same_place = crate::media_place::writable(data_dir) && spine::cache_path(data_dir, &key).parent() == Some(folder.as_path());
                if same_place && spine::keep(data_dir, &key, source, region, &bytes).is_ok() { Got::Saved } else { Got::NoAnswer }
            })?;
            match got {
                Some(Got::Saved) => return Ok(if own_came { SystemSpineFetch::Present } else { SystemSpineFetch::Saved }),
                Some(Got::Nothing) if !unusable => misses.add(&key, media, region),
                Some(Got::NoAnswer) if self.no_connection => return Ok(SystemSpineFetch::Unreachable),
                // Not another region or the coloured one in its place, and nothing noted: only a "none" says there is none.
                Some(Got::Nothing | Got::NoAnswer) | None => return Ok(SystemSpineFetch::Skipped),
            }
        }
        Ok(SystemSpineFetch::Missing)
    }
}

// ---- the job -----------------------------------------------------------------------------------------------------

/// How a run ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    /// Every game was looked at.
    Done,
    /// Stopped (a game started, B): the next run goes on from here.
    Stopped,
    Refused(Refusal),
}

/// What a run got through.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    /// Games asked for (`jeuInfos`).
    pub asked: usize,
    /// Of those, the ones ScreenScraper knew.
    pub found: usize,
    /// Pictures saved.
    pub pictures: usize,
    /// Games left out because they have no checksum (rar, a zip of several games) or a system ScreenScraper has no id
    /// for, discs whose file can't be read, and arcade sets and discs without a serial not asked for by name (not a
    /// set, a BIOS, a folder that keeps missing: `ARCADE_MISSES`).
    pub no_checksum: usize,
    /// Games a guest's brake held back for tomorrow (`GUEST_GAMES_PER_DAY`): not looked up today; the pictures of the
    /// games already known still came.
    pub held: usize,
    pub ended: Ended,
}

/// Where a run is, for the row's progress line: games looked at of all, pictures saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
    pub pictures: usize,
}

/// The order games are looked up in, library order within each group: cartridges the local No-Intro list recognised
/// (ScreenScraper nearly always knows them, and their answers say the day's limits), then discs with a serial read
/// off them, then the rest (other cartridges, discs asked by name), arcade sets last (guesses by a set's name).
pub fn prioritize_recognized(games: &mut [(String, PathBuf)], names: &crate::rom_id::Names, serials: &crate::disc_serial::Cache) {
    games.sort_by_key(|(system, rom)| {
        if crate::arcade_names::is_arcade(system) {
            3
        } else if crate::rom_id::dat_name(crate::covers::art_system(system)).is_some() && names.contains_key(rom) {
            0
        } else if (disc::is_disc(system) || crate::disc_serial::family(system).is_some()) && serials.has_serial(rom) {
            1
        } else {
            2
        }
    });
}

/// The card's own front cover only rules out another front cover. The library's cover cache and existing
/// media for each other face are checked by `run_until`.
pub fn games_for_pass<'a>(
    games: &'a [(String, PathBuf)],
    want: &[Face],
    gamelist: &crate::gamelist::Index,
) -> std::borrow::Cow<'a, [(String, PathBuf)]> {
    if want == [Face::Cover] {
        return std::borrow::Cow::Owned(games.iter().filter(|(sys, rom)| !gamelist.has_box_art(sys, rom)).cloned().collect());
    }
    std::borrow::Cow::Borrowed(games)
}

/// Whether a cartridge game whose checksum was not worked out should fall back to serial-and-name lookup
/// (`disc::ask_for`, strictly checked by `disc::judge`). Limited strictly to intended cases: Android SAF placeholders
/// of supported systems (including `.zip` and `.7z` placeholders whose central directory is not on disk) and loose
/// large Nintendo DS ROMs over `MAX_HASH` (128-512 MB). Non-placeholder archives (`.rar`, `.zip`, `.7z`), `.rar`
/// placeholders, and unsupported systems stay skipped.
fn fallback_to_serial_or_name(system: &str, rom: &Path) -> bool {
    if system_id(system).is_none() {
        return false;
    }
    let art_sys = crate::covers::art_system(system);
    let ext = rom.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    if ext == "rar" {
        return false;
    }
    if is_placeholder(rom) {
        return crate::rom_id::dat_name(art_sys).is_some() || disc::is_disc(art_sys);
    }
    if matches!(ext.as_str(), "zip" | "7z") {
        return false;
    }
    // Large loose Nintendo DS cartridge images over MAX_HASH (128-512 MB).
    art_sys == "nds" && matches!(ext.as_str(), "nds" | "dsi") && stamp(rom).is_some_and(|(size, _)| size > crate::rom_id::MAX_HASH)
}

/// The preferred and secondary support label faces for a game, matching `real_label::Target::faces`.
fn support_faces_for(system: &str, rom: &Path) -> [Face; 2] {
    let name = rom.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    if let Some(target) = crate::real_label::Target::of(system, name) {
        target.faces()
    } else if crate::media::Game::of(system, name).is_round() {
        [Face::Support, Face::SupportTexture]
    } else {
        [Face::SupportTexture, Face::Support]
    }
}

/// Whether a downloaded support label file at `path` decodes and prepares into a usable label for `(system, rom)`.
fn support_usable(path: &Path, face: Face, system: &str, rom: &Path) -> bool {
    let name = rom.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    match crate::real_label::Target::of(system, name) {
        Some(target) => crate::real_label::make(path, face, target).is_some(),
        None => crate::image::png_size(path).is_some(),
    }
}

/// Orders `want` so that when both support faces are requested, the medium's preferred support face is tried before its
/// fallback while keeping all other faces in their original order.
fn ordered_want(system: &str, rom: &Path, want: &[Face]) -> Vec<Face> {
    let both = want.contains(&Face::SupportTexture) && want.contains(&Face::Support);
    if !both {
        return want.to_vec();
    }
    let [preferred, secondary] = support_faces_for(system, rom);
    let mut emitted_first = false;
    want.iter()
        .map(|&f| {
            if f == Face::SupportTexture || f == Face::Support {
                if !emitted_first {
                    emitted_first = true;
                    preferred
                } else {
                    secondary
                }
            } else {
                f
            }
        })
        .collect()
}

/// How many modified games accumulate per system before flushing `<system>.tsv` to disk.
const INDEX_FLUSH_EVERY: usize = 16;

struct BatchIndex {
    index: Index,
    dirty: bool,
    dirty_games: usize,
}

struct IndexBatch<'a> {
    data_dir: &'a Path,
    by_sys: HashMap<String, BatchIndex>,
    last_sys: Option<String>,
}

impl<'a> IndexBatch<'a> {
    fn new(data_dir: &'a Path) -> Self {
        Self { data_dir, by_sys: HashMap::new(), last_sys: None }
    }

    fn ensure_sys(&mut self, sys: &str) -> &mut BatchIndex {
        if self.last_sys.as_deref() != Some(sys) {
            if let Some(prev) = self.last_sys.take() {
                self.flush_sys(&prev);
            }
            self.last_sys = Some(sys.to_string());
        }
        if !self.by_sys.contains_key(sys) {
            self.by_sys.insert(
                sys.to_string(),
                BatchIndex { index: Index::load(self.data_dir, sys), dirty: false, dirty_games: 0 },
            );
        }
        self.by_sys.get_mut(sys).expect("system index inserted")
    }

    fn get(&mut self, sys: &str) -> &Index {
        &self.ensure_sys(sys).index
    }

    fn set(&mut self, sys: &str, stem: &str, id: &Identity, entry: Entry) {
        let slot = self.ensure_sys(sys);
        slot.index.set(stem, id, entry);
        slot.dirty = true;
    }

    /// Puts the line on the card now (with whatever waits); false when the card doesn't take it, and nothing is changed.
    fn set_now(&mut self, sys: &str, stem: &str, id: &Identity, entry: Entry) -> bool {
        let data_dir = self.data_dir;
        let slot = self.ensure_sys(sys);
        let before = slot.index.files.get(stem).cloned();
        slot.index.set(stem, id, entry);
        let saved = slot.index.save(data_dir, sys).is_ok();
        if saved {
            slot.dirty = false;
            slot.dirty_games = 0;
        } else if let Some(before) = before {
            slot.index.files.insert(stem.to_string(), before);
        } else {
            slot.index.files.remove(stem);
        }
        saved
    }

    fn note_game_done(&mut self, sys: &str) {
        if let Some(slot) = self.by_sys.get_mut(sys) {
            if slot.dirty {
                slot.dirty_games += 1;
                if slot.dirty_games >= INDEX_FLUSH_EVERY {
                    slot.index.save(self.data_dir, sys).ok();
                    slot.dirty = false;
                    slot.dirty_games = 0;
                }
            }
        }
    }

    fn flush_sys(&mut self, sys: &str) {
        if let Some(slot) = self.by_sys.get_mut(sys) {
            if slot.dirty {
                slot.index.save(self.data_dir, sys).ok();
                slot.dirty = false;
                slot.dirty_games = 0;
            }
        }
    }

    fn flush_all(&mut self) {
        for (sys, slot) in &mut self.by_sys {
            if slot.dirty {
                slot.index.save(self.data_dir, sys).ok();
                slot.dirty = false;
                slot.dirty_games = 0;
            }
        }
    }
}

impl Drop for IndexBatch<'_> {
    fn drop(&mut self) {
        self.flush_all();
    }
}

/// Fetches the `want`ed pictures that are missing for `games` (system id, ROM path): `ssuserInfos` once for the
/// account's limits, then for each game its line in the index or one `jeuInfos`, then a `mediaJeu` per missing
/// picture. `stop` is asked before every request and while waiting; `progress` after each game.
pub fn run_until(
    client: &mut Client,
    data_dir: &Path,
    games: &[(String, PathBuf)],
    want: &[Face],
    progress: &dyn Fn(Progress),
    stop: &(dyn Fn() -> bool + Sync),
) -> Run {
    let stop = &|| stop() || crate::background_io::paused();
    let mut run = Run { asked: 0, found: 0, pictures: 0, no_checksum: 0, held: 0, ended: Ended::Done };
    // Settings → Games → RomM → Box art from RomM first: a game the paired RomM has a cover for gets that one, and
    // ScreenScraper is asked only for the box art RomM couldn't give (`romm::covers_first`; off, nothing is asked).
    if want.contains(&Face::Cover) {
        crate::romm::covers_first(data_dir, games, stop);
    }
    // This quota's day on this handheld (a guest's and an account's apart): what earlier runs used counts.
    client.keep_day(data_dir);
    // A day's end ScreenScraper said is already in the day's file (`Client::answered`, under the lane); one the counts
    // themselves say (the guest's brake, the probes) needs no writing: they say it again.
    let end = |_: &mut Client, run: Run, why: Refusal| -> Run { Run { ended: Ended::Refused(why), ..run } };
    if let Some(why) = client.day_limit() {
        return Run { ended: Ended::Refused(why), ..run };
    }
    // The games that lack a wanted picture at all (nothing is asked for a game that has them; when both support faces
    // are requested, a usable preferred support file already satisfies the support slot).
    let both_support = want.contains(&Face::SupportTexture) && want.contains(&Face::Support);
    let lacks = |f: Face, sys: &str, rom: &Path| {
        if existing(data_dir, f, sys, rom).is_some() {
            return false;
        }
        let [preferred, secondary] = support_faces_for(sys, rom);
        if both_support && f == secondary {
            if let Some(p) = existing(data_dir, preferred, sys, rom) {
                return !support_usable(&p, preferred, sys, rom);
            }
        }
        true
    };
    let todo: Vec<&(String, PathBuf)> =
        games.iter().filter(|(sys, rom)| !crate::fsutil::is_empty_file(rom) && want.iter().any(|&f| lacks(f, sys, rom))).collect();
    if todo.is_empty() {
        return run;
    }
    // `ssuserInfos` once, before the run's first request: a run with nothing to ask costs none.
    let mut account_read = false;
    let mut read_account = |client: &mut Client| -> Result<bool, Refusal> {
        // Only for an account: ScreenScraper answers a guest's `ssuserInfos` with 403 ("Vérifier les identifiants
        // utilisateurs", live 26.11.2026); a guest's limits come with each `jeuInfos` answer instead.
        if !account_read && client.signed_in() {
            account_read = true;
            client.user_info(stop)?;
        }
        Ok(!stop())
    };
    let sums = crate::rom_id::Cache::load(data_dir);
    // Discs (`disc`): the serials read off them and the names their lists give, loaded at the first disc.
    let mut discs: Option<(crate::disc_serial::Cache, crate::rom_id::Names)> = None;
    // The same lists, for a disc whose serial is first read here.
    let mut lists = crate::disc_serial::KnownCache::default();
    let mut indexes = IndexBatch::new(data_dir);
    // Arcade sets asked for by name (`arcade_names`): the FBNeo list once, and each folder's misses in a row this run.
    let mut sets: Option<Option<HashMap<String, String>>> = None;
    let mut arcade_misses: HashMap<String, usize> = HashMap::new();
    let mut present: HashMap<String, HashMap<String, u64>> = HashMap::new();
    let has_real_non_arcade = todo.iter().any(|(s, r)| !crate::arcade_names::is_arcade(s) && !is_placeholder(r));
    let total = todo.len();
    'games: for (done, (sys, rom)) in todo.into_iter().enumerate() {
        if stop() {
            run.ended = Ended::Stopped;
            break;
        }
        let by_name = crate::arcade_names::is_arcade(sys);
        let hopeless = by_name && !crate::arcade_names::worth_asking(sys, rom, sets.get_or_insert_with(|| crate::arcade_names::load_table(data_dir)).as_ref());
        // A disc or large card system (3DS, Wii U, PS3, Vita): by its serial and its name ([`disc::steps`]), never by
        // a checksum. A cartridge game that has no checksum (a large > 64 MB DS ROM, an Android SAF placeholder, or a
        // supported system without a No-Intro list; never a `.rar` or multi-game archive) falls back to the same
        // serial-and-name lookup, strictly verified by `disc::judge`.
        let mut ask_by_disc = |discs: &mut Option<(crate::disc_serial::Cache, crate::rom_id::Names)>| {
            let (serials, names) = discs.get_or_insert_with(|| (crate::disc_serial::Cache::load(data_dir), crate::disc_serial::known(data_dir, games)));
            match disc::ask_for(sys, rom, serials, names, &mut |serial| lists.name(data_dir, sys, serial), stop) {
                Some((id, ask)) => (Some(id), Some(ask)),
                None => (None, None),
            }
        };
        let (id, ask) = if disc::is_disc(sys) {
            ask_by_disc(&mut discs)
        } else {
            match identity(sys, rom, Some(&sums)) {
                Some(id) => (Some(id), None),
                None if !by_name && fallback_to_serial_or_name(sys, rom) => ask_by_disc(&mut discs),
                None => (None, None),
            }
        };
        // A look-up stopped while it read the disc: the run goes on from here next time.
        if stop() {
            run.ended = Ended::Stopped;
            break;
        }
        // A guess by name (an arcade set, a disc without a serial): kept from spending the day's unknown games.
        let guess = by_name || ask.as_ref().is_some_and(|a| a.serial.is_none());
        let (false, Some(system_id), Some(id)) = (hopeless, system_id(sys), id) else {
            run.no_checksum += 1;
            progress(Progress { done: done + 1, total, pictures: run.pictures });
            continue;
        };
        let stem = rom.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_string();
        // While no answer has said the day's limit (a new handheld's first run over an index from a card), a known game
        // is asked for again: its answer says the limit, before any picture goes on a guess. Not an arcade set it
        // didn't know: asked by name again it would only miss again. Nor an older line that had its one more question.
        let in_index = indexes.get(sys).line(sys, rom, &stem, &id).cloned();
        let game_known = matches!(in_index, Some(Entry::Found { .. }));
        // A disc found by its name this run (not its serial): its pictures' misses are guarded like a guess's.
        let mut name_found = false;
        let mut index_dirty = false;
        let was_known = in_index.is_some();
        // A set's line without its pictures' numbers is asked for once more when a disc or label picture is missing. Until
        // then the line goes on standing for the game, without those pictures.
        let outdated = in_index.as_ref().is_some_and(|e| {
            misses_numbers(e, sys, rom) && want.iter().any(|&f| matches!(f, Face::Support | Face::SupportTexture) && lacks(f, sys, rom))
        });
        let known = if !outdated && (client.limit_known() || (guess && in_index == Some(Entry::Missing))) { in_index.clone() } else { None };
        // An arcade folder whose names keep missing (another naming, a folder of something else) stops costing the day's
        // unknown games: after `ARCADE_MISSES` misses in a row this run, and for good once `ARCADE_HOLD` of its files on
        // the card missed and none was found (until they change); never past half of the day's unknown games
        // (`misses_to_spare`, asked below once the account's counts are read: counts read before that are stale, and a
        // failed read must not hold the folder back for the day).
        let held_back = guess && known.is_none() && !game_known && {
            let here = present.entry(sys.clone()).or_insert_with(|| {
                games.iter().filter(|(s, _)| s == sys).filter_map(|(_, r)| Some((r.file_stem()?.to_str()?.to_string(), logical_size(r)?))).collect()
            });
            arcade_misses.get(sys).is_some_and(|&n| n >= ARCADE_MISSES) || indexes.get(sys).only_misses(ARCADE_HOLD, here)
        };
        if held_back {
            run.no_checksum += 1;
            progress(Progress { done: done + 1, total, pictures: run.pictures });
            continue;
        }
        let allow_probe = !by_name && is_placeholder(rom) && !has_real_non_arcade;
        let entry = match known {
            Some(e) => e,
            None => 'asked: {
                match read_account(client) {
                    Err(why) => return end(client, run, why),
                    Ok(false) => return Run { ended: Ended::Stopped, ..run },
                    Ok(true) => {}
                }
                // A game known by its id is never searched for again: one question by that id, whose answer adds to what is
                // known and can't take anything away.
                if let Some(old @ Entry::Found { game, system, .. }) = &in_index {
                    // The account's answer may just have said the limit. A look-up only for a set's numbers waits for a
                    // day with misses to spare.
                    if client.limit_known() && (!outdated || !client.misses_to_spare()) {
                        break 'asked old.clone();
                    }
                    // Asked for by its id before: never again, not even to learn the limit. Its pictures wait until another
                    // game's answer or the account says it.
                    if matches!(old, Entry::Found { rom_support: RomSupport::Asked, .. }) {
                        progress(Progress { done: done + 1, total, pictures: run.pictures });
                        continue 'games;
                    }
                    let system = if *system == 0 { system_id } else { *system };
                    // For a line without its numbers this is the one look-up it gets, whatever comes back: that is on the
                    // card before the request goes. Offline nothing goes, and nothing is noted.
                    let mut note = || indexes.set_now(sys, &stem, &id, tried(old));
                    let once: Option<&mut dyn FnMut() -> bool> = if misses_numbers(old, sys, rom) {
                        if !client.reachable() {
                            return end(client, run, Refusal::Unreachable);
                        }
                        Some(&mut note)
                    } else {
                        None
                    };
                    let reply = match client.game_by_id(system, *game, once, stop) {
                        Err(why) => return end(client, run, why),
                        Ok(None) => return Run { ended: Ended::Stopped, ..run },
                        Ok(Some(reply)) => reply,
                    };
                    if reply != Reply::Held {
                        run.asked += 1;
                    }
                    if let Reply::Ok(body) = &reply {
                        if let Some((new, _)) = parse_game(body).filter(|(new, _)| new.id == *game) {
                            crate::screenscraper_facts::add(data_dir, sys, rom, crate::screenscraper_facts::parse(body));
                            let own = ask.as_ref().map_or_else(Vec::new, |a| a.own_regions(&stem));
                            indexes.set(sys, &stem, &id, refreshed(old, new, own));
                            index_dirty = true;
                        }
                    }
                    let now = indexes.get(sys).line(sys, rom, &stem, &id).cloned();
                    if !client.limit_known() {
                        // No picture goes on a guess at the day's limit.
                        if index_dirty {
                            indexes.note_game_done(sys);
                        }
                        progress(Progress { done: done + 1, total, pictures: run.pictures });
                        continue 'games;
                    }
                    break 'asked now.unwrap_or_else(|| old.clone());
                }
                // The account's counts are read now (`ssuserInfos`): a day already half spent on unknown games asks no
                // arcade set or disc by its name alone, and no disc at all once its limits are known (a disc's chain
                // ends in names; its serial alone, asked again each run, would spend a miss every time).
                if (guess || (ask.is_some() && client.limit_known())) && !client.misses_to_spare_for(allow_probe) {
                    run.no_checksum += 1;
                    progress(Progress { done: done + 1, total, pictures: run.pictures });
                    continue 'games;
                }
                let mut asked = None;
                let mut held = false;
                // The file as it is, then without its copier header (asked only when the first is not known). The first
                // is booked as one of the day's games (a guest's brake: only new look-ups wait for tomorrow, the
                // pictures of known games go on under the day's requests); a known game asked again only to learn the
                // day's limit is not a new one.
                if let Some(ask) = &ask {
                    // A disc: each question of the chain only while the one before found nothing sure; a name only
                    // while the day has unknown games to spare. An answer that isn't surely this disc keeps nothing.
                    for (i, step) in disc::steps(ask).into_iter().enumerate() {
                        // A question left for a day with misses to spare: nothing is noted, it is asked again then.
                        if step.by != disc::By::Serial && !client.misses_to_spare_for(allow_probe) {
                            if asked == Some(Entry::Missing) {
                                asked = None;
                            }
                            break;
                        }
                        match client.game_disc(system_id, disc::rom_type(sys), &step, i == 0 && !was_known, stop) {
                            Ok(Some(Reply::Held)) => {
                                held = true;
                                break;
                            }
                            Err(why) => return end(client, run, why),
                            Ok(None) => return Run { ended: Ended::Stopped, ..run },
                            Ok(Some(Reply::Ok(body))) => match (parse_game(&body), disc::judge(&body, ask, &step, system_id)) {
                                (Some((game, _)), Some(sure)) => {
                                    name_found = sure != disc::Sure::Serial;
                                    crate::screenscraper_facts::save(data_dir, sys, rom, &crate::screenscraper_facts::parse(&body));
                                    // A serial or a title finds the game, not always this disc's ROM of it. A title may
                                    // find another region's: the regions the file names itself come first then.
                                    let rom_support = RomSupport::Disc(if sure == disc::Sure::SameFile { game.rom_support } else { 0 });
                                    let own = if sure == disc::Sure::Title { ask.own_regions(&stem) } else { Vec::new() };
                                    let rom_regions = if own.is_empty() { game.rom_regions } else { own };
                                    asked = Some(Entry::Found { game: game.id, system: game.system, medias: game.medias, rom_regions, rom_support, series: game.series });
                                    break;
                                }
                                // Another game, or one not surely this disc: the next question may find it.
                                (Some(_), None) => asked = Some(Entry::Missing),
                                (None, _) => {
                                    asked = None;
                                    break;
                                }
                            },
                            Ok(Some(Reply::NotFound)) => asked = Some(Entry::Missing),
                            // A name ScreenScraper refuses: the next question.
                            Ok(Some(Reply::Bad)) => {}
                            // No answer: asked again on the next run, not noted as unknown.
                            Ok(Some(Reply::NoAnswer)) => {
                                asked = None;
                                break;
                            }
                        }
                    }
                }
                for (i, (crc, size)) in std::iter::once((id.crc, id.size)).chain(id.alt).enumerate().filter(|_| ask.is_none()) {
                    let asked_now = if by_name {
                        client.game_by_name(system_id, &id.name, !was_known, stop)
                    } else {
                        client.game(system_id, crc, size, &id.name, i == 0 && !was_known, stop)
                    };
                    match asked_now {
                        Ok(Some(Reply::Held)) => {
                            held = true;
                            break;
                        }
                        Err(why) => return end(client, run, why),
                        Ok(None) => return Run { ended: Ended::Stopped, ..run },
                        Ok(Some(Reply::Ok(body))) => match parse_game(&body) {
                            // Its `ssuser` was taken in under the lane (`Client::answered`), once.
                            Some((game, _)) => {
                                // The description, genre, players and dates came with it: kept for the card, no
                                // request of their own (`screenscraper_facts`).
                                crate::screenscraper_facts::save(data_dir, sys, rom, &crate::screenscraper_facts::parse(&body));
                                // Which disc the ROM is counts only when it is the very file, not one found by its name.
                                let rom_support = RomSupport::Disc(if !by_name && game.rom_crc == Some(crc) { game.rom_support } else { 0 });
                                asked = Some(Entry::Found { game: game.id, system: game.system, medias: game.medias, rom_regions: game.rom_regions, rom_support, series: game.series });
                                break;
                            }
                            None => break,
                        },
                        Ok(Some(Reply::NotFound)) => asked = Some(Entry::Missing),
                        Ok(Some(Reply::Bad | Reply::NoAnswer)) => break,
                    }
                }
                if held {
                    run.held += 1;
                } else {
                    run.asked += 1;
                }
                if guess {
                    match asked {
                        Some(Entry::Missing) => *arcade_misses.entry(sys.clone()).or_default() += 1,
                        Some(Entry::Found { .. }) => {
                            arcade_misses.remove(sys);
                        }
                        None => {}
                    }
                }
                // The same disc, found by its name before its serial could be read, and not found with it: what was known
                // stays.
                if asked == Some(Entry::Missing) {
                    let unread = disc::identities_without_serial(sys, rom, &id);
                    let index = indexes.get(sys);
                    if let Some(old) = unread.iter().find_map(|id| index.get(&stem, id).filter(|e| matches!(e, Entry::Found { .. }))) {
                        asked = Some(tried(old));
                    }
                }
                let Some(entry) = asked else {
                    progress(Progress { done: done + 1, total, pictures: run.pictures });
                    continue 'games;
                };
                indexes.set(sys, &stem, &id, entry.clone());
                index_dirty = true;
                entry
            }
        };
        if let Entry::Found { game, system: game_system, medias, rom_regions, rom_support, series } = &entry {
            // `mediaJeu` by the game's own system, which may not be the folder's.
            let media_system = if *game_system == 0 { system_id } else { *game_system };
            run.found += 1;
            let order = region_order(rom_regions, &stem);
            let disc = disc_of(rom, ask.as_ref().and_then(|a| a.list_file.as_deref()), rom_support.disc());
            let unnumbered = misses_numbers(&entry, sys, rom);
            // Pictures `jeuInfos` lists but `mediaJeu` answers with nothing (`NOMEDIA`): left out of the index, so no
            // later run asks for them again.
            let mut nothing: Vec<Media> = Vec::new();
            let [preferred_support, secondary_support] = support_faces_for(sys, rom);
            let mut preferred_support_ok = false;
            for face in ordered_want(sys, rom, want) {
                if both_support && face == secondary_support && preferred_support_ok {
                    continue;
                }
                if let Some(p) = existing(data_dir, face, sys, rom) {
                    if both_support && face == preferred_support {
                        preferred_support_ok = support_usable(&p, face, sys, rom);
                    }
                    continue;
                }
                if unnumbered && matches!(face, Face::Support | Face::SupportTexture) {
                    continue;
                }
                let Some(media) = pick_media(medias, face, &order, disc) else { continue };
                match read_account(client) {
                    Err(why) => return end(client, run, why),
                    Ok(false) => return Run { ended: Ended::Stopped, ..run },
                    Ok(true) => {}
                }
                // A picture's 404 counts as an unknown game too: an arcade set's wait for a day with misses to spare
                // (the account's counts read first).
                if (guess || name_found) && !client.misses_to_spare() {
                    break;
                }
                let dest = path(data_dir, face, sys, rom);
                match client.download(media_system, *game, face, media, &dest, stop) {
                    Err(why) => return end(client, run, why),
                    Ok(None) => return Run { ended: Ended::Stopped, ..run },
                    Ok(Some(Got::Saved)) => {
                        run.pictures += 1;
                        if both_support && face == preferred_support {
                            preferred_support_ok = support_usable(&dest, face, sys, rom);
                        }
                    }
                    Ok(Some(Got::Nothing)) => nothing.push(media.clone()),
                    Ok(Some(Got::NoAnswer)) => {}
                }
            }
            if !nothing.is_empty() {
                let medias = medias.iter().filter(|m| !nothing.contains(m)).cloned().collect();
                indexes.set(sys, &stem, &id, Entry::Found { game: *game, system: *game_system, medias, rom_regions: rom_regions.clone(), rom_support: *rom_support, series: series.clone() });
                index_dirty = true;
            }
        }
        if index_dirty {
            indexes.note_game_done(sys);
        }
        progress(Progress { done: done + 1, total, pictures: run.pictures });
    }
    indexes.flush_all();
    run
}

/// A game's real manual (`manuel`): fetched when the player opens it, kept as its pages' pictures.
#[path = "screenscraper_manual.rs"]
pub mod manual;

/// Disc games: asked for by their serial and their name, every answer checked ([`disc::judge`]).
#[path = "screenscraper_disc.rs"]
pub mod disc;

#[cfg(test)]
#[path = "screenscraper_tests.rs"]
mod tests;
