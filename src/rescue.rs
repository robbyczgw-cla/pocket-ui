//! The way back when pocket-ui won't start, and EmulationStation only when asked for (docs/ARCHITECTURE.md, "Rescue
//! path"). Three parts, all without painting (that is `app_rescue.rs` in the binary), so every path is a plain test:
//!
//! * The contract with the launcher `deploy/run-pocket-ui.sh`: pocket-ui's exit codes (a test reads the script and
//!   checks that the numbers match), the first-picture mark of its black screen guard, the note it leaves when it
//!   handed over to EmulationStation by itself, and which other version "Use previous version" goes to (the same
//!   rule as the script's `other_good` / `other_previous`).
//! * Safe mode (`--safe` or `POCKETUI_SAFE=1`): the rescue page. What happened (the launcher's reason, the last line of
//!   `crash.log`, the launcher's last lines), and Restart normally · Use previous version · Reset pocket-ui settings ·
//!   Open ROCKNIX's menu… · Power off.
//! * A system pocket-ui doesn't run on yet (`POCKETUI_UNSUPPORTED`, set by the launcher: ROCKNIX with KWin in place of
//!   sway): the same page, cut down to what helps there. It says so and offers EmulationStation and Power off.
//! * The dialog in front of EmulationStation (SELECT + START held, Escape, Settings → About, the rescue page), with
//!   the warning about the two things in it that harm this device.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::pad::Button;

/// Exit code: start pocket-ui again, normally (the rescue page's Restart, the dialog's Restart pocket-ui, the command
/// FIFO's `quit`, a closed window). Never EmulationStation.
pub const RESTART_CODE: i32 = 0;
/// Exit code: the player asked for EmulationStation (after the warning). The launcher hands over to it.
pub const OPEN_ES_CODE: i32 = 77;
/// Exit code: the rescue page's "Use previous version". The launcher switches `current`, then starts normally.
pub const PREVIOUS_CODE: i32 = 78;

/// The argument the launcher starts safe mode with.
pub const SAFE_ARG: &str = "--safe";
/// The same as an environment variable (`POCKETUI_SAFE=1`), for dev.env and tests.
pub const SAFE_ENV: &str = "POCKETUI_SAFE";
/// Why the launcher started safe mode: one sentence.
pub const REASON_ENV: &str = "POCKETUI_SAFE_REASON";
/// The file the launcher's black screen guard waits for: pocket-ui creates it once its first picture is on screen.
pub const FRAME_FILE_ENV: &str = "POCKETUI_FRAME_FILE";
/// In the app's root: why the launcher handed over to EmulationStation by itself; shown once at the next start.
pub const ES_NOTE_FILE: &str = "es-fallback";
/// Set by the launcher when the system is one pocket-ui doesn't run on yet (`deploy/run-pocket-ui.sh`, `kwin_session`).
pub const UNSUPPORTED_ENV: &str = "POCKETUI_UNSUPPORTED";

/// Why the system is one pocket-ui doesn't run on yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unsupported {
    /// ROCKNIX after 20261202: KWin draws the screen instead of sway. pocket-ui needs sway's window control to put its
    /// menu over a running game (`control.rs`), so it doesn't start there; EmulationStation does.
    Kwin,
}

impl Unsupported {
    /// The launcher's `POCKETUI_UNSUPPORTED` value; None for anything else.
    pub fn from_env(value: Option<&str>) -> Option<Unsupported> {
        match value.map(str::trim) {
            Some("kwin") => Some(Unsupported::Kwin),
            _ => None,
        }
    }
}

/// The unsupported system page's words: the headline, the line under the title, and what to do.
pub const UNSUPPORTED_HEADLINE: &str = "This ROCKNIX version isn't supported yet.";
pub const UNSUPPORTED_SAFE: &str = "Your games and saves are safe.";
pub const UNSUPPORTED_WHAT_TO_DO: &str =
    "Open ROCKNIX's menu below to keep playing. pocket-ui runs on ROCKNIX 20261202 and on the pocket-ui OS SD card.";

/// The launcher's link to the last version that ran long enough with a picture.
pub const KNOWN_GOOD: &str = "known-good";

/// Safe mode was asked for, by the argument or the environment.
pub fn safe_mode_requested(args: &[String], env: Option<&str>) -> bool {
    args.iter().any(|a| a == SAFE_ARG) || env.is_some_and(|v| v.trim() == "1")
}

static FRAME_NOTED: AtomicBool = AtomicBool::new(false);

/// The first picture is on screen: tells the launcher's black screen guard (`POCKETUI_FRAME_FILE`). Once per process,
/// on a thread of its own: nothing for the UI thread to wait for. Nothing when the launcher didn't ask.
pub fn note_first_frame() {
    if FRAME_NOTED.swap(true, Ordering::Relaxed) {
        return;
    }
    let Some(path) = std::env::var_os(FRAME_FILE_ENV).filter(|p| !p.is_empty()) else { return };
    std::thread::spawn(move || {
        if let Err(e) = std::fs::write(&path, b"") {
            eprintln!("rescue: couldn't note the first picture in {}: {e}", Path::new(&path).display());
        }
    });
}

/// The note the launcher left when it handed the screen to EmulationStation by itself, as a sentence for the notice;
/// removed, so it is shown once.
pub fn take_es_note(root: &Path) -> Option<String> {
    let file = root.join(ES_NOTE_FILE);
    let text = std::fs::read_to_string(&file).ok()?;
    let _ = std::fs::remove_file(&file);
    let why = text.lines().next().unwrap_or_default().trim().trim_end_matches('.').to_string();
    Some(if why.is_empty() {
        "EmulationStation opened last time because pocket-ui couldn't start.".to_string()
    } else {
        format!("EmulationStation opened last time: {why}.")
    })
}

/// The release a link of the app's root points at ("releases/1.2.3"), if it is a link.
fn link(root: &Path, name: &str) -> Option<String> {
    std::fs::read_link(root.join(name)).ok().map(|p| p.to_string_lossy().into_owned())
}

/// The version "Use previous version" switches to: `known-good` if it isn't `current` and has a pocket-ui, else
/// `previous` on the same terms (run-pocket-ui.sh, `other_good` and `other_previous`). Its name ("1.2.3", "dev").
pub fn other_version(root: &Path) -> Option<String> {
    let current = link(root, "current")?;
    [KNOWN_GOOD, "previous"]
        .iter()
        .filter_map(|name| link(root, name))
        .find(|target| *target != current && is_executable(&root.join(target).join("pocket-ui")))
        .map(|target| target.trim_start_matches("releases/").to_string())
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// What the rescue page says happened.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WhatHappened {
    /// The launcher's sentence (`POCKETUI_SAFE_REASON`); None when safe mode was started by hand.
    pub reason: Option<String>,
    /// The last line of `crash.log`.
    pub last_crash: Option<String>,
    /// The launcher's last lines in its log, oldest first.
    pub launcher: Vec<String>,
}

/// How many of the launcher's lines the page shows.
const LAUNCHER_LINES: usize = 3;
/// Only the end of a log is read.
const TAIL_BYTES: u64 = 32 * 1024;

/// The last `TAIL_BYTES` of a file, as text (the first, cut line dropped).
fn tail(path: &Path) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else { return String::new() };
    let len = f.metadata().map_or(0, |m| m.len());
    let from = len.saturating_sub(TAIL_BYTES);
    if f.seek(SeekFrom::Start(from)).is_err() {
        return String::new();
    }
    let mut bytes = Vec::new();
    let _ = f.take(TAIL_BYTES).read_to_end(&mut bytes);
    let text = String::from_utf8_lossy(&bytes).into_owned();
    if from > 0 {
        text.split_once('\n').map_or(String::new(), |(_, rest)| rest.to_string())
    } else {
        text
    }
}

impl WhatHappened {
    /// From the launcher's reason, `<data dir>/crash.log` and the launcher's log.
    pub fn read(reason: Option<String>, data_dir: &Path, log: &Path) -> WhatHappened {
        let last_crash = tail(&data_dir.join(crate::crash::LOG_FILE)).lines().rev().map(str::trim).find(|l| !l.is_empty()).map(str::to_string);
        let log = tail(log);
        let mut launcher: Vec<String> = log.lines().rev().filter_map(|l| l.strip_prefix("launcher: ")).take(LAUNCHER_LINES).map(str::to_string).collect();
        launcher.reverse();
        WhatHappened {
            reason: reason.map(|r| r.trim().to_string()).filter(|r| !r.is_empty()),
            last_crash,
            launcher,
        }
    }

    /// The headline: the launcher's reason, or that safe mode was asked for.
    pub fn headline(&self) -> String {
        self.reason.clone().unwrap_or_else(|| "Safe mode opened manually.".to_string())
    }
}

/// What "Reset pocket-ui settings" leaves where it is: the logs and crash.log (what happened), and the file sharing
/// and remote access passwords, which belong to this Pocket and must not change. File sharing's switch is a setting:
/// `reset_settings` turns it off in there.
pub const KEPT_ON_RESET: [&str; 4] = ["logs", crate::crash::LOG_FILE, "share", "remote"];

/// Where `reset_settings` moves the data folder's contents: `<data dir>.rescue-<stamp>` beside it.
pub fn backup_dir(data_dir: &Path, stamp: &str) -> PathBuf {
    let mut name = data_dir.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(format!(".rescue-{stamp}"));
    data_dir.with_file_name(name)
}

/// "20261023-140307" for a Unix time (UTC), for the backup's name.
pub fn stamp(unix_secs: u64) -> String {
    let t = crate::crash::timestamp(unix_secs);
    // "2026-10-23 14:03:07 UTC"
    t.chars().filter(|c| c.is_ascii_digit() || *c == ' ').collect::<String>().split_whitespace().collect::<Vec<_>>().join("-")
}

/// settings.json chose the Easy look: `theme` "big", or the switch it had before it was a look (`big_shelf`). False when the
/// file can't be read: the page then offers what it always did.
pub fn easy_look(data_dir: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(data_dir.join("settings.json")) else { return false };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { return false };
    v.get("theme").and_then(|t| t.as_str()) == Some("big") || v.get("big_shelf").and_then(|b| b.as_bool()) == Some(true)
}

/// Sets the look in settings.json from Easy to the standard one (Shelf) and changes nothing else: every other key is
/// written back as it was read (safe mode's way out of a start that fails only in Easy). The write replaces the file
/// at once (`fsutil::write_json`).
pub fn leave_easy(data_dir: &Path) -> io::Result<()> {
    let path = data_dir.join("settings.json");
    let mut v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path)?).map_err(io::Error::other)?;
    let Some(map) = v.as_object_mut() else { return Err(io::Error::other("settings.json is not an object")) };
    map.insert("theme".into(), serde_json::Value::String("shelf".into()));
    map.remove("big_shelf");
    crate::fsutil::write_json(&path, &v)
}

/// Moves everything in the data folder except `KEPT_ON_RESET` into `backup_dir` (renames on the same card: instant,
/// nothing deleted). Games and saves live elsewhere (`/storage/roms`) and are not touched. pocket-ui starts like new
/// afterwards (first-start setup included). Returns the backup folder.
pub fn reset_settings(data_dir: &Path, stamp: &str) -> io::Result<PathBuf> {
    let backup = backup_dir(data_dir, stamp);
    std::fs::create_dir(&backup)?;
    let mut entries: Vec<_> = std::fs::read_dir(data_dir)?.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name();
        if KEPT_ON_RESET.iter().any(|k| name == *k) {
            continue;
        }
        std::fs::rename(e.path(), backup.join(&name))?;
    }
    crate::wifi::set_share_wanted(&data_dir.join("share"), false);
    Ok(backup)
}

/// A row of the rescue page, top to bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    RestartNormally,
    /// The look was Easy: switch to the standard look and start normally (`leave_easy`).
    StandardLook,
    PreviousVersion,
    ResetSettings,
    OpenEs,
    PowerOff,
}

/// Where the way back to EmulationStation is, on the first start's welcome (test 2: a player did not find it).
pub const BACK_HINT: &str = "To go back to EmulationStation: Settings › System › Back to EmulationStation, or hold SELECT + START.";
/// Settings → System's row and Quick settings' row (HOME): the dialog of `LEAVE_TITLE`.
pub const BACK_ROW: &str = "Back to EmulationStation";
/// Under that row in Settings.
pub const BACK_ROW_HELP: &str = "Closes pocket-ui and returns to EmulationStation (or hold SELECT + START).";
/// Under that row in Quick settings.
pub const BACK_QUICK_HELP: &str = "Closes pocket-ui, EmulationStation comes back.";

/// The dialogs: in front of EmulationStation, and in front of a reset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogKind {
    /// SELECT + START held or Escape on the shelf: Cancel, Restart pocket-ui, Report a problem, Open EmulationStation.
    Leave,
    /// The same in Android's handheld view (`Leave` there, `DialogKind::here`): Cancel, Restart pocket-ui, Report a problem.
    /// No EmulationStation; Android's Home leaves (night notes 03.12.2026: SELECT + START opened nothing on Android).
    AndroidLeave,
    /// Settings → About and the rescue page: Cancel, Open EmulationStation.
    OpenEs,
    /// The rescue page's reset: Cancel, Reset.
    Reset,
    /// Settings → Games → Shelf space switched on with this many places: Cancel, the games played last, the favourites
    /// (`shelf_space::Fill`, `app_crate`).
    ShelfSpace(u32),
    /// Android: how to set up an emulator app once (`SetupApp`: Dolphin, NetherSX2, DuckStation, Azahar). `start`: before the
    /// first game in it (Cancel, Start the game); else from the game's card (OK).
    AppSetup { app: SetupApp, start: bool },
    /// Before a start: files that a game and the patch beside it both wrote into up to 0.9 (`softpatch::Shared`). Cancel,
    /// the original's, the patch's.
    OldFiles(crate::softpatch::Group),
    /// Before a start: the chosen patch isn't on the card any more. Cancel, the original.
    PatchGone,
}

/// Android (idea 4, 02.12.2026): the emulator apps whose pad, touch buttons and picture can't be set from a start, so a card
/// names their own settings once, before the first game in them, and the game's card keeps it as a row. Their settings live
/// in the app's private storage (shared_prefs, Android/data); intents carry only the game. Checked against the apps
/// themselves: NetherSX2 and DuckStation in the APKs of the RG556 (their English labels; NetherSX2's paths seen on the
/// RG556 on 03.12.2026: in a game, Back opens its menu, the controller icon its pad page with Touchscreen and Port 1, the
/// gear General; DuckStation's APK has the same screens; `TouchscreenController/AutoHide` is
/// off by default, `UI/EmulationActivityOrientation` "Use Device Setting"), Azahar in its source (azahar-emu/azahar,
/// 02.12.2026: overlay on, `screen_orientation` 2 = Android's user turn, no auto-hide), Dolphin by hand on the Mini V2.
/// ARMSX2 needs none: its touch buttons hide by themselves on a handheld with its pad ("Auto", ARMSX2 2.9 source), and the
/// turn is held by the pause menu's service (`OrientationHold.java`), as for NetherSX2 and DuckStation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SetupApp {
    Dolphin,
    NetherSx2,
    DuckStation,
    Azahar,
}

/// NetherSX2's card (`SetupApp::NetherSx2`).
pub const NETHERSX2_TITLE: &str = "Setting up NetherSX2";
pub const NETHERSX2_STEPS: [&str; 5] = [
    "PS2 games play in the NetherSX2 app. Set it up once, there:",
    "1. Pad: in a game, press Back, then the controller icon › Port 1 › Automatic Mapping, and choose your pad.",
    "2. Touch buttons off: on the same page, Touchscreen, and turn on Hide With External Controller.",
    "3. Picture: the gear icon › General › Emulation Screen Orientation: Landscape.",
    "4. Back to the shelf: press Back and choose Exit Game.",
];
/// DuckStation's card (`SetupApp::DuckStation`).
pub const DUCKSTATION_TITLE: &str = "Setting up DuckStation";
pub const DUCKSTATION_STEPS: [&str; 5] = [
    "PlayStation games play in the DuckStation app. Set it up once, there:",
    "1. Pad: in a game, press Back, then the controller icon › Port 1, and let it map your pad automatically.",
    "2. Touch buttons off: on the same page, Touchscreen, and turn on Auto-Hide Touchscreen Controller.",
    "3. Picture: the gear icon › General › Emulation Screen Orientation: Landscape.",
    "4. Back to the shelf: press Back and choose Exit Game.",
];
/// Azahar's card (`SetupApp::Azahar`).
pub const AZAHAR_TITLE: &str = "Setting up Azahar";
pub const AZAHAR_STEPS: [&str; 5] = [
    "3DS games play in the Azahar app. Open it once to choose its folder, then set it up there:",
    "1. Pad: Settings, Gamepad › Auto-Map Controller, then press each button it asks for.",
    "2. Touch buttons off: in a game, press Back, then Overlay Options and turn off Show Controller Overlay.",
    "3. Picture: Settings, Layout › Screen Orientation: Landscape.",
    "4. Back to the shelf: press Back and choose Close Game.",
];
/// Under the row on the game's card, for every app's card.
pub const SETUP_ROW_LINE: &str = DOLPHIN_ROW_LINE;

impl SetupApp {
    pub const ALL: [SetupApp; 4] = [SetupApp::Dolphin, SetupApp::NetherSx2, SetupApp::DuckStation, SetupApp::Azahar];

    /// The app a package is, when it has a card. NetherSX2's Turnip builds keep its screens; AzaharPlus is Azahar's fork.
    /// Lime3DS (older, its own labels) and ARMSX2 have none.
    pub fn of_package(package: &str) -> Option<SetupApp> {
        if is_dolphin(package) {
            return Some(SetupApp::Dolphin);
        }
        match package {
            "xyz.aethersx2.android" | "xyz.nethersx2.android" | "xyz.aethersx2.tturnip" | "xyz.aethersx2.cturnip" => Some(SetupApp::NetherSx2),
            "com.github.stenzek.duckstation" => Some(SetupApp::DuckStation),
            "org.azahar_emu.azahar" | "io.github.azaharplus.android" => Some(SetupApp::Azahar),
            _ => None,
        }
    }

    /// Its name in `--snapshot setup:<key>[-start]` and in the mark of `first_game::tell_setup_once`.
    pub fn key(self) -> &'static str {
        match self {
            SetupApp::Dolphin => "dolphin",
            SetupApp::NetherSx2 => "nethersx2",
            SetupApp::DuckStation => "duckstation",
            SetupApp::Azahar => "azahar",
        }
    }

    pub fn from_key(key: &str) -> Option<SetupApp> {
        SetupApp::ALL.into_iter().find(|a| a.key() == key)
    }

    pub fn title(self) -> &'static str {
        match self {
            SetupApp::Dolphin => DOLPHIN_TITLE,
            SetupApp::NetherSx2 => NETHERSX2_TITLE,
            SetupApp::DuckStation => DUCKSTATION_TITLE,
            SetupApp::Azahar => AZAHAR_TITLE,
        }
    }

    pub fn steps(self) -> &'static [&'static str] {
        match self {
            SetupApp::Dolphin => &DOLPHIN_STEPS,
            SetupApp::NetherSx2 => &NETHERSX2_STEPS,
            SetupApp::DuckStation => &DUCKSTATION_STEPS,
            SetupApp::Azahar => &AZAHAR_STEPS,
        }
    }
}

/// The Dolphin app's packages start with this (Dolphin and its builds): GameCube and Wii on Android are played there.
pub const DOLPHIN_PACKAGE: &str = "org.dolphinemu";
/// The card's title and the game card's row.
pub const DOLPHIN_TITLE: &str = "Setting up Dolphin";
/// Under the row on the game's card.
pub const DOLPHIN_ROW_LINE: &str = "Controller, touch buttons, picture, the way back";
/// Dolphin's own names for its settings (its Android app, 2026): it takes no start options for the overlay or the pad,
/// so the player sets them once there (19.11.2026, a hand test on the Mini V2: small picture, touch buttons, pad not mapped).
pub const DOLPHIN_STEPS: [&str; 5] = [
    "GameCube and Wii games play in the Dolphin app. Set it up once, there:",
    "1. Pad: Settings, GameCube Input › GameCube Controller 1: Standard Controller, then its Device: your built-in pad. Wii: the same in Wii Input.",
    "2. Touch buttons off: in a game, press Back, then Overlay Controls › Toggle Controls › Toggle All.",
    "3. Picture: Screen Orientation During Emulation: Landscape, and Graphics Settings, Aspect Ratio: Auto.",
    "4. Back to the shelf: hold Back, or press Back and choose Exit Emulation.",
];

/// Whether `package` is the Dolphin app.
pub fn is_dolphin(package: &str) -> bool {
    package == DOLPHIN_PACKAGE || package.starts_with("org.dolphinemu.")
}

/// A choice in a dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Cancel,
    RestartUi,
    BackToNextui,
    OpenEs,
    Reset,
    /// "Report a problem": the dialog is where a player looks when something is wrong (`app_report`).
    Report,
    /// Shelf space: the games played last go on the shelf first.
    FillRecent,
    /// Shelf space: the favourites go on the shelf first.
    FillFavourites,
    /// Shelf space: favourites and recently played interleaved without duplicates.
    FillBoth,
    /// Dolphin's card before the first GameCube or Wii game: the game starts.
    StartGame,
    /// Dolphin's card from the game's card: read, closed.
    Ok,
    /// The old files are the unpatched game's.
    OfOriginal,
    /// The old files are the patch's: the row has its name (`Dialog::label`).
    OfPatch,
    PlayOriginal,
}

impl Choice {
    #[cfg(not(feature = "brick"))]
    pub fn label(self) -> &'static str {
        match self {
            Choice::Cancel => "Cancel",
            Choice::RestartUi => "Restart pocket-ui",
            Choice::BackToNextui => "Back to NextUI",
            Choice::OpenEs => "Open EmulationStation",
            Choice::Reset => "Reset settings",
            Choice::Report => crate::report::ROW,
            Choice::FillRecent => "The games I played last",
            Choice::FillFavourites => "My favourites",
            Choice::FillBoth => "Mix of favourites & recent",
            Choice::StartGame => "Start the game",
            Choice::Ok => "OK",
            Choice::OfOriginal => "The original's",
            Choice::OfPatch => "The patch's",
            Choice::PlayOriginal => "Play the original",
        }
    }

    #[cfg(feature = "brick")]
    pub fn label(self) -> &'static str {
        match self {
            Choice::Cancel => "Cancel",
            Choice::RestartUi => "Restart pocket-ui",
            Choice::BackToNextui => "Back to NextUI",
            Choice::OpenEs if crate::darkos::host() => "Back to EmulationStation", Choice::OpenEs => "Open EmulationStation",
            Choice::Reset => "Reset settings",
            Choice::Report => crate::report::ROW,
            Choice::FillRecent => "The games I played last",
            Choice::FillFavourites => "My favourites",
            Choice::FillBoth => "Mix of favourites & recent",
            Choice::StartGame => "Start the game",
            Choice::Ok => "OK",
            Choice::OfOriginal => "The original's",
            Choice::OfPatch => "The patch's",
            Choice::PlayOriginal => "Play the original",
        }
    }
}

/// The warning before EmulationStation, one paragraph each (docs/ES-REPLACEMENT-GAPS, 5.3).
pub const ES_WARNING: [&str; 3] = [
    "EmulationStation is ROCKNIX's menu. pocket-ui stays installed; restart the Pocket to return.",
    "In EmulationStation, do not use Updates. On this Pocket a system update there also rewrites the bootloader that Android needs.",
    "Do not use Factory reset either. It deletes pocket-ui and its settings.",
];

/// SELECT + START on the Brick's own card: there is no NextUI on it (docs/TRIMUI-BRICK-STANDALONE.md), and `start.sh` starts pocket-ui
/// again whenever it ends. The dialog said "Back to NextUI?" and then came back to pocket-ui (settings walk 06.11.). Android's
/// handheld view says the same (`DialogKind::AndroidLeave`).
const BRICK_CARD_LEAVE: &str = "Restart pocket-ui?";

/// pocket-ui is the card's own frontend, with no EmulationStation or other menu behind it: the Brick's own card,
/// BaseOS and PaperPlaneOS. Its way out is a restart, and Safe mode offers no ROCKNIX menu.
#[cfg(feature = "brick")]
fn card_restarts_itself() -> bool {
    crate::card_host::here_or_own_brick()
}
const BRICK_CARD_LEAVE_BODY: &str = "Restarts pocket-ui in seconds. Your games, saves and settings stay untouched.";

/// A dialog over the page: a title, what to know, and a short list of choices; Cancel first and selected, so A
/// pressed by mistake does nothing.
#[derive(Clone, Debug, PartialEq)]
pub struct Dialog {
    pub kind: DialogKind,
    pub sel: usize,
    /// Reset: where the settings will go, for the text.
    pub backup: Option<String>,
    /// The patch it is about, by its name.
    pub patch: Option<String>,
}

/// What a press in a dialog asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogOut {
    Stay,
    /// B, or Cancel chosen.
    Close,
    Chose(Choice),
}

impl DialogKind {
    /// The kind a device shows for this one: SELECT + START's `Leave` is `AndroidLeave` (Restart pocket-ui, Report a
    /// problem) in Android's handheld view (`device::android_profile`), whose ways out are no Linux handheld's, and on
    /// BaseOS and PaperPlaneOS (`card_host::here`), which have no EmulationStation and no other frontend to go back to.
    pub fn here(self, android: bool) -> DialogKind {
        self.here_on(android, crate::card_host::here())
    }

    /// [`DialogKind::here`] for explicit hosts (tests).
    pub fn here_on(self, android: bool, card_host: bool) -> DialogKind {
        match self {
            DialogKind::Leave if android || card_host => DialogKind::AndroidLeave,
            k => k,
        }
    }
}

impl Dialog {
    pub fn new(kind: DialogKind) -> Dialog {
        Dialog { kind, sel: 0, backup: None, patch: None }
    }

    pub fn title(&self) -> &'static str {
        match self.kind {
            #[cfg(feature = "brick")] DialogKind::Leave if card_restarts_itself() => BRICK_CARD_LEAVE, #[cfg(feature = "brick")] DialogKind::Leave if crate::device::brick() => "Back to NextUI?", #[cfg(feature = "brick")] DialogKind::Leave | DialogKind::OpenEs if crate::darkos::host() => crate::darkos::LEAVE_TITLE,
            DialogKind::Leave => "Leave pocket-ui?",
            DialogKind::AndroidLeave => BRICK_CARD_LEAVE,
            DialogKind::OpenEs => "Open EmulationStation?",
            DialogKind::Reset => "Reset pocket-ui settings?",
            DialogKind::ShelfSpace(_) => "Which games go on the shelf?",
            DialogKind::AppSetup { app, .. } => app.title(),
            DialogKind::OldFiles(crate::softpatch::Group::Saves) => "Whose saves are these?",
            DialogKind::OldFiles(crate::softpatch::Group::States) => "Whose save states are these?",
            DialogKind::PatchGone => "The patch is gone",
        }
    }

    /// A choice's row: the patch goes by its own name (`is_literal_label`), every other choice by its English key for
    /// `Text::draw` to translate once.
    pub fn label(&self, choice: Choice) -> String {
        match (choice, &self.patch) {
            (Choice::OfPatch, Some(patch)) => patch.clone(),
            _ => choice.label().to_string(),
        }
    }

    /// True when [`Dialog::label`] returns a file name rather than a UI key, so the painter renders it literally.
    pub fn is_literal_label(&self, choice: Choice) -> bool {
        matches!((choice, &self.patch), (Choice::OfPatch, Some(_)))
    }

    /// The paragraphs under the title.
    pub fn body(&self) -> Vec<String> {
        match self.kind {
            #[cfg(feature = "brick")] DialogKind::Leave | DialogKind::OpenEs if crate::darkos::host() => vec![crate::darkos::LEAVE_BODY.to_string()], DialogKind::OpenEs => ES_WARNING.iter().map(|s| s.to_string()).collect(),
            #[cfg(feature = "brick")] DialogKind::Leave if card_restarts_itself() => vec![BRICK_CARD_LEAVE_BODY.to_string()], #[cfg(feature = "brick")] DialogKind::Leave if crate::device::brick() => vec!["Back to NextUI. Your games, saves and settings stay as they are.".to_string()],
            DialogKind::AndroidLeave => vec![BRICK_CARD_LEAVE_BODY.to_string()],
            DialogKind::Leave => std::iter::once(format!("Restart pocket-ui starts it afresh. {}", ES_WARNING[0])).chain(ES_WARNING[1..].iter().map(|s| s.to_string())).collect(),
            DialogKind::Reset => vec![
                format!(
                    "Your look, Curator, favourites, history, covers and extras move to {}. Nothing is deleted.",
                    self.backup.as_deref().unwrap_or("a backup folder beside them")
                ),
                "Games, saves, and file-sharing/SSH passwords stay safe. pocket-ui then restarts with first-time setup."
                    .to_string(),
            ],
            DialogKind::ShelfSpace(n) => vec![format!(
                "Your shelf holds {n} games; the rest wait in the crate below. Open Crate on Home to swap games in or out."
            )],
            DialogKind::AppSetup { app, .. } => app.steps().iter().map(|s| s.to_string()).collect(),
            DialogKind::OldFiles(group) => vec![
                match group {
                    crate::softpatch::Group::Saves => "Older versions kept one in-game save for the original and the patch. Which one did you play?",
                    crate::softpatch::Group::States => "Older versions kept one set of save states for the original and the patch. Which one did you play?",
                }
                .to_string(),
                "From now on each has its own. Nothing is deleted.".to_string(),
            ],
            DialogKind::PatchGone => {
                vec![format!("{} isn't on the SD card any more. The original has saves of its own.", self.patch.as_deref().unwrap_or("The patch"))]
            }
        }
    }

    pub fn choices(&self) -> &'static [Choice] {
        match self.kind {
            #[cfg(feature = "brick")] DialogKind::Leave if card_restarts_itself() => &[Choice::Cancel, Choice::RestartUi], #[cfg(feature = "brick")] DialogKind::Leave if crate::device::brick() => &[Choice::Cancel, Choice::BackToNextui], #[cfg(feature = "brick")] DialogKind::Leave if crate::darkos::host() => &[Choice::Cancel, Choice::OpenEs],
            DialogKind::Leave => &[Choice::Cancel, Choice::RestartUi, Choice::Report, Choice::OpenEs],
            DialogKind::AndroidLeave => &[Choice::Cancel, Choice::RestartUi, Choice::Report],
            DialogKind::OpenEs => &[Choice::Cancel, Choice::OpenEs],
            DialogKind::Reset => &[Choice::Cancel, Choice::Reset],
            DialogKind::ShelfSpace(_) => &[Choice::Cancel, Choice::FillRecent, Choice::FillFavourites, Choice::FillBoth],
            DialogKind::AppSetup { start: true, .. } => &[Choice::Cancel, Choice::StartGame],
            DialogKind::AppSetup { start: false, .. } => &[Choice::Ok],
            DialogKind::OldFiles(_) => &[Choice::Cancel, Choice::OfOriginal, Choice::OfPatch],
            DialogKind::PatchGone => &[Choice::Cancel, Choice::PlayOriginal],
        }
    }

    pub fn press(&mut self, b: Button, confirm: Button, cancel: Button) -> DialogOut {
        let n = self.choices().len();
        match b {
            Button::Up | Button::Left => self.sel = (self.sel + n - 1) % n,
            Button::Down | Button::Right => self.sel = (self.sel + 1) % n,
            b if b == cancel => return DialogOut::Close,
            b if b == confirm => {
                return match self.choices()[self.sel.min(n - 1)] {
                    Choice::Cancel | Choice::Ok => DialogOut::Close,
                    c => DialogOut::Chose(c),
                }
            }
            _ => {}
        }
        DialogOut::Stay
    }
}

/// Just before EmulationStation opens (asked for): its own update check off (`updates.enabled=0` in system.cfg, under
/// ROCKNIX's lock), so it doesn't offer the system update that rewrites the bootloader on this device
/// (EmulationStation's NetworkThread checks only while it is 1). The player can switch it on again there.
pub fn before_es() {
    if Path::new(crate::system_cfg::PATH).exists() && crate::system_cfg::get("updates.enabled").is_none_or(|v| v.trim() != "0") {
        let ok = crate::system_cfg::set("updates.enabled", "0");
        println!("rescue: EmulationStation's update check switched off: {}", if ok { "done" } else { "failed" });
    }
}

/// The exit code for a choice that leaves pocket-ui.
pub fn exit_code(c: Choice) -> Option<i32> {
    match c {
        Choice::RestartUi | Choice::BackToNextui => Some(RESTART_CODE),
        Choice::OpenEs => Some(OPEN_ES_CODE),
        Choice::Cancel | Choice::Reset | Choice::Report | Choice::FillRecent | Choice::FillFavourites | Choice::FillBoth | Choice::StartGame | Choice::Ok | Choice::OfOriginal | Choice::OfPatch | Choice::PlayOriginal => None,
    }
}

/// What a press on the rescue page asks the safe-mode app to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Nothing,
    /// End with this code (the launcher takes it from there).
    Exit(i32),
    /// Move the settings aside (`reset_settings`), then say where they went.
    ResetSettings,
    /// Set the look from Easy to the standard one (`leave_easy`), then start normally.
    StandardLook,
    PowerOff,
}

/// The rescue page: the rows, the selection and an open dialog.
#[derive(Clone, Debug, PartialEq)]
pub struct RescuePage {
    pub sel: usize,
    pub what: WhatHappened,
    /// The version "Use previous version" goes to; no row without one.
    pub previous: Option<String>,
    pub dialog: Option<Dialog>,
    /// What the last action did ("Settings moved to …").
    pub message: Option<String>,
    /// Where the settings would go, for the reset dialog.
    pub backup: String,
    /// The settings were moved: Reset is done.
    pub reset_done: bool,
    /// The system is one pocket-ui doesn't run on yet: only EmulationStation and Power off.
    pub unsupported: Option<Unsupported>,
    /// settings.json chose the Easy look (`easy_look`): the page offers the standard look.
    pub easy: bool,
}

impl RescuePage {
    pub fn new(what: WhatHappened, previous: Option<String>, backup: String) -> RescuePage {
        RescuePage { sel: 0, what, previous, dialog: None, message: None, backup, reset_done: false, unsupported: None, easy: false }
    }

    /// The page on a system pocket-ui doesn't run on yet: what it means and what to do, EmulationStation selected.
    pub fn for_unsupported(why: Unsupported) -> RescuePage {
        let what = WhatHappened { reason: Some(UNSUPPORTED_HEADLINE.to_string()), last_crash: None, launcher: Vec::new() };
        RescuePage { unsupported: Some(why), ..RescuePage::new(what, None, String::new()) }
    }

    /// The page's title.
    pub fn title(&self) -> &'static str {
        if self.unsupported.is_some() { "pocket-ui" } else { "Safe mode" }
    }

    /// The line under the title.
    pub fn subtitle(&self) -> &'static str {
        if self.unsupported.is_some() {
            UNSUPPORTED_SAFE
        } else {
            "Safe mode: only recovery tools are loaded. Your games and saves are safe."
        }
    }

    /// What to do, under the headline in the panel; None on the ordinary rescue page.
    pub fn what_to_do(&self) -> Option<&'static str> {
        self.unsupported.map(|_| UNSUPPORTED_WHAT_TO_DO)
    }

    pub fn rows(&self) -> Vec<Row> {
        if self.unsupported.is_some() {
            // Restart, the previous version and a reset all start pocket-ui again on the same system: no way out.
            return vec![Row::OpenEs, Row::PowerOff];
        }
        let mut rows = vec![Row::RestartNormally];
        if self.easy && !self.reset_done {
            rows.push(Row::StandardLook);
        }
        if self.previous.is_some() {
            rows.push(Row::PreviousVersion);
        }
        if !self.reset_done {
            rows.push(Row::ResetSettings);
        }
        #[cfg(feature = "brick")]
        let standalone = crate::brick_profile::standalone() || card_restarts_itself();
        #[cfg(not(feature = "brick"))]
        let standalone = false;
        if !standalone {
            rows.push(Row::OpenEs);
        }
        rows.push(Row::PowerOff);
        rows
    }

    pub fn row(&self) -> Row {
        let rows = self.rows();
        rows[self.sel.min(rows.len() - 1)]
    }

    pub fn label(&self, row: Row) -> String {
        match row {
            Row::RestartNormally => "Restart normally".into(),
            Row::StandardLook => "Start with the standard look".into(),
            Row::PreviousVersion => format!("Use previous version ({})", self.previous.as_deref().unwrap_or("?")),
            Row::ResetSettings => "Reset pocket-ui settings…".into(),
            // Straight there, no warning first: there is nothing else to go back to on this system. Named in plain words,
            // as the page's advice line names it.
            Row::OpenEs if self.unsupported.is_some() => "Open ROCKNIX's menu".into(),
            // ROCKNIX's menu in plain words, as the page for an unsupported system says it (no other frontend named on the
            // page); the warning comes first.
            Row::OpenEs => "Open ROCKNIX's menu…".into(),
            Row::PowerOff => "Power off".into(),
        }
    }

    /// The line under the list for the selected row.
    pub fn describe(&self, row: Row) -> &'static str {
        match row {
            Row::RestartNormally => "Launch pocket-ui normally. If it crashes again, safe mode returns.",
            Row::StandardLook => "Switch from Easy to the Shelf look and start. Everything else stays as it is.",
            Row::PreviousVersion => "Roll back to the version that ran before this one. Your games and settings stay safe.",
            Row::ResetSettings => "Back up your settings and start fresh. Your games and saves stay safe.",
            Row::OpenEs if self.unsupported.is_some() => "Switch to ROCKNIX's menu. Your games are there too.",
            Row::OpenEs => "Switch to ROCKNIX's menu (warning first).",
            Row::PowerOff => "Switch the Pocket off.",
        }
    }

    pub fn press(&mut self, b: Button, confirm: Button, cancel: Button) -> Action {
        if let Some(d) = self.dialog.as_mut() {
            return match d.press(b, confirm, cancel) {
                DialogOut::Stay => Action::Nothing,
                DialogOut::Close => {
                    self.dialog = None;
                    Action::Nothing
                }
                DialogOut::Chose(Choice::Reset) => {
                    self.dialog = None;
                    Action::ResetSettings
                }
                DialogOut::Chose(c) => {
                    self.dialog = None;
                    exit_code(c).map_or(Action::Nothing, Action::Exit)
                }
            };
        }
        let n = self.rows().len();
        match b {
            Button::Up => self.sel = (self.sel + n - 1) % n,
            Button::Down => self.sel = (self.sel + 1) % n,
            b if b == confirm => {
                return match self.row() {
                    Row::RestartNormally => Action::Exit(RESTART_CODE),
                    Row::StandardLook => Action::StandardLook,
                    Row::PreviousVersion => Action::Exit(PREVIOUS_CODE),
                    Row::ResetSettings => {
                        self.dialog = Some(Dialog { backup: Some(self.backup.clone()), ..Dialog::new(DialogKind::Reset) });
                        Action::Nothing
                    }
                    Row::OpenEs if self.unsupported.is_some() => Action::Exit(OPEN_ES_CODE),
                    Row::OpenEs => {
                        self.dialog = Some(Dialog::new(DialogKind::OpenEs));
                        Action::Nothing
                    }
                    Row::PowerOff => Action::PowerOff,
                }
            }
            _ => {}
        }
        Action::Nothing
    }

    /// The reset has run: the row goes, the page says where the settings are.
    pub fn reset_finished(&mut self, result: Result<PathBuf, String>) {
        match result {
            Ok(dir) => {
                self.reset_done = true;
                self.sel = 0;
                self.message = Some(format!("Settings moved to {}. Restart normally to start fresh.", dir.display()));
            }
            Err(e) => self.message = Some(format!("Couldn't move the settings: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {

    /// SELECT + START and Safe mode on every host: only ROCKNIX and dArkOS have a menu of their own to go back to.
    #[cfg(all(feature = "brick", target_os = "linux"))]
    #[test]
    fn leave_dialog_per_host() {
        crate::paperplane::check_hosts(|h| {
            let words = |kind| Dialog::new(kind).choices().iter().map(|c| c.label()).collect::<Vec<_>>();
            let restart = ["Cancel", "Restart pocket-ui"];
            let menu = matches!(h, "darkos" | "linux");
            assert_eq!(words(DialogKind::Leave.here(false)), match h {
                "paperplane" | "baseos" => vec!["Cancel", "Restart pocket-ui", crate::report::ROW],
                "brick-card" => restart.to_vec(),
                "darkos" => vec!["Cancel", "Back to EmulationStation"],
                _ => vec!["Cancel", "Restart pocket-ui", crate::report::ROW, "Open EmulationStation"],
            });
            // Opened as the plain dialog, no card of our own offers another menu either.
            if !menu { assert_eq!(words(DialogKind::Leave), restart); }
            for kind in [DialogKind::Leave, DialogKind::Leave.here(false)] {
                let text = Dialog::new(kind).body().join(" ");
                assert_eq!(text.contains("EmulationStation"), menu, "{text}");
            }
            let page = RescuePage::new(WhatHappened::default(), None, String::new());
            let labels: Vec<_> = page.rows().into_iter().map(|r| page.label(r)).collect();
            assert_eq!(labels.iter().any(|l| l.contains("menu")), menu, "{labels:?}");
        });
    }

    /// BaseOS has no EmulationStation and no ROCKNIX menu: SELECT + START's dialog says "Restart pocket-ui", even where
    /// it is opened as the plain Leave, and Safe mode offers no ROCKNIX menu. Red before: the plain Leave offered
    /// EmulationStation there and Safe mode listed "Open ROCKNIX's menu".
    #[cfg(feature = "brick")]
    #[test]
    fn baseos_restarts_pocket_ui_and_never_offers_rocknix_or_emulationstation() {
        const CHILD: &str = "POCKETUI_TEST_BASEOS_RESCUE";
        if std::env::var_os(CHILD).is_none() {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["rescue::tests::baseos_restarts_pocket_ui_and_never_offers_rocknix_or_emulationstation", "--exact"])
                .env(CHILD, "1")
                .env("POCKETUI_HOST", "baseos")
                .env("POCKETUI_DEVICE", "rg35xx-plus")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && stdout.contains("1 passed"), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
            return;
        }
        for kind in [DialogKind::Leave, DialogKind::Leave.here(false)] {
            let d = Dialog::new(kind);
            assert_eq!(d.title(), BRICK_CARD_LEAVE, "{kind:?}");
            assert!(d.choices().contains(&Choice::RestartUi) && !d.choices().contains(&Choice::OpenEs), "{kind:?}: {:?}", d.choices());
            assert!(d.body().iter().all(|p| !p.contains("EmulationStation") && !p.contains("ROCKNIX")), "{kind:?}: {:?}", d.body());
        }
        let page = RescuePage::new(WhatHappened { reason: None, last_crash: None, launcher: Vec::new() }, Some("0.12.0".into()), String::new());
        assert!(!page.rows().contains(&Row::OpenEs), "{:?}", page.rows());
    }
    use super::*;

    /// A start that fails only in the Easy look (a big card at 0.9.0 stayed black until the launcher gave up) left the
    /// player in safe mode with a reset as the only way back to a shelf. Safe mode now offers the standard look: it
    /// changes the look alone and starts normally.
    #[test]
    fn safe_mode_offers_the_standard_look_only_for_easy_and_changes_nothing_else() {
        let dir = crate::testutil::TestDir::new("rescue-easy");
        let file = dir.join("settings.json");
        let what = || WhatHappened { reason: None, last_crash: None, launcher: Vec::new() };
        // Not Easy, or no settings at all: the page as it always was.
        assert!(!easy_look(&dir));
        std::fs::write(&file, r#"{"theme": "cabinet", "onboarded": true}"#).unwrap();
        assert!(!easy_look(&dir));
        assert!(!RescuePage { easy: easy_look(&dir), ..RescuePage::new(what(), None, String::new()) }.rows().contains(&Row::StandardLook));
        // Easy, also as the switch it was before it became a look.
        for easy in [r#"{"theme": "big", "onboarded": true, "favourites_first": true, "language": "de"}"#, r#"{"theme": "cabinet", "big_shelf": true, "language": "de"}"#] {
            std::fs::write(&file, easy).unwrap();
            assert!(easy_look(&dir), "{easy}");
            let mut page = RescuePage { easy: easy_look(&dir), ..RescuePage::new(what(), Some("0.8.3".into()), String::new()) };
            assert_eq!(page.rows()[..2], [Row::RestartNormally, Row::StandardLook], "right under Restart normally");
            page.sel = 1;
            assert_eq!(page.label(page.row()), "Start with the standard look");
            assert_eq!(page.press(Button::South, Button::South, Button::East), Action::StandardLook);
            let before: serde_json::Value = serde_json::from_str(easy).unwrap();
            leave_easy(&dir).unwrap();
            let after: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
            assert_eq!(after["theme"], "shelf", "{after}");
            assert!(after.get("big_shelf").is_none(), "{after}");
            for (k, v) in before.as_object().unwrap().iter().filter(|(k, _)| *k != "theme" && *k != "big_shelf") {
                assert_eq!(&after[k], v, "{k} stays as it was");
            }
            assert!(!easy_look(&dir), "not Easy any more");
            assert_eq!(crate::settings::Settings::load(&dir).theme, crate::settings::Theme::Shelf, "the start reads the standard look");
        }
        // After a reset there is nothing left to switch.
        std::fs::write(&file, r#"{"theme": "big"}"#).unwrap();
        let page = RescuePage { easy: true, reset_done: true, ..RescuePage::new(what(), None, String::new()) };
        assert!(!page.rows().contains(&Row::StandardLook));
        // A file that can't be read is said, not overwritten.
        std::fs::write(&file, "{ broken").unwrap();
        assert!(leave_easy(&dir).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ broken");
    }

    /// Dolphin's card (19.11.2026): before the first GameCube or Wii game, A on "Start the game" (selected) starts it and B
    /// or Cancel starts nothing; from the game's card it is read and closed with OK. The steps name Dolphin's own settings.
    #[test]
    fn dolphin_s_card_starts_the_game_or_just_closes() {
        let mut d = Dialog { sel: 1, ..Dialog::new(DialogKind::AppSetup { app: SetupApp::Dolphin, start: true }) };
        assert_eq!(d.choices(), &[Choice::Cancel, Choice::StartGame]);
        assert_eq!(d.press(Button::South, Button::South, Button::East), DialogOut::Chose(Choice::StartGame));
        assert_eq!(d.press(Button::East, Button::South, Button::East), DialogOut::Close);
        d.sel = 0;
        assert_eq!(d.press(Button::South, Button::South, Button::East), DialogOut::Close, "Cancel starts nothing");
        let mut read = Dialog::new(DialogKind::AppSetup { app: SetupApp::Dolphin, start: false });
        assert_eq!(read.choices(), &[Choice::Ok]);
        assert_eq!(read.press(Button::South, Button::South, Button::East), DialogOut::Close);
        let body = read.body().join(" ");
        for name in ["GameCube Input", "Standard Controller", "Device", "Overlay Controls", "Toggle Controls", "Aspect Ratio", "Exit Emulation"] {
            assert!(body.contains(name), "{name}: {body}");
        }
        assert!(is_dolphin("org.dolphinemu.dolphinemu") && is_dolphin("org.dolphinemu.mmjr") && !is_dolphin("com.armsx2"));
    }

    /// The apps with a setup card (02.12.2026: NetherSX2 on the RG556 came up turned, with its touch buttons over the
    /// game): every package the handheld view starts them by has one; ARMSX2 (hides its touch buttons by itself), PPSSPP,
    /// RetroArch and hakuX have none. Each card has the four steps (pad, touch buttons, picture, the way back).
    #[test]
    fn the_emulator_apps_that_need_it_have_a_setup_card() {
        for (package, app) in [
            ("org.dolphinemu.dolphinemu", SetupApp::Dolphin),
            ("xyz.aethersx2.android", SetupApp::NetherSx2),
            ("xyz.nethersx2.android", SetupApp::NetherSx2),
            ("xyz.aethersx2.tturnip", SetupApp::NetherSx2),
            ("com.github.stenzek.duckstation", SetupApp::DuckStation),
            ("org.azahar_emu.azahar", SetupApp::Azahar),
            ("io.github.azaharplus.android", SetupApp::Azahar),
        ] {
            assert_eq!(SetupApp::of_package(package), Some(app), "{package}");
        }
        for package in ["com.armsx2", "come.nanodata.armsx2", "org.ppsspp.ppsspp", "com.retroarch.aarch64", "com.rfandango.haku_x", "io.github.lime3ds.android"] {
            assert_eq!(SetupApp::of_package(package), None, "{package}");
        }
        for app in SetupApp::ALL {
            assert_eq!(SetupApp::from_key(app.key()), Some(app));
            let steps = app.steps();
            assert_eq!(steps.len(), 5, "{app:?}");
            for (i, start) in ["1. Pad:", "2. Touch buttons off:", "3. Picture:", "4. Back to the shelf:"].iter().enumerate() {
                assert!(steps[i + 1].starts_with(start), "{app:?}: {}", steps[i + 1]);
            }
            let d = Dialog::new(DialogKind::AppSetup { app, start: true });
            assert_eq!(d.title(), app.title());
            assert_eq!(d.choices(), &[Choice::Cancel, Choice::StartGame]);
        }
        assert_eq!(exit_code(Choice::StartGame), None);
    }
    use crate::testutil::TestDir;

    const A: Button = Button::East;
    const B: Button = Button::South;

    fn tmp(name: &str) -> crate::testutil::TestDir {
        TestDir::new(&format!("rescue-{name}"))
    }

    #[test]
    fn the_exit_codes_are_the_launchers() {
        let launcher = include_str!("../deploy/run-pocket-ui.sh");
        let code = |name: &str| launcher.lines().find_map(|l| l.strip_prefix(&format!("CODE_{name}="))?.trim().parse::<i32>().ok());
        assert_eq!(code("OPEN_ES"), Some(OPEN_ES_CODE));
        assert_eq!(code("PREVIOUS"), Some(PREVIOUS_CODE));
        assert_eq!(code("UPDATE"), Some(crate::update::RESTART_CODE));
        assert_eq!(RESTART_CODE, 0);
        // Exit 0 means start again; it may never hand over to EmulationStation.
        assert!(launcher.contains("    0)\n      if [ $framed = 1 ]; then"), "exit 0 with a picture restarts");
        let distinct = [RESTART_CODE, OPEN_ES_CODE, PREVIOUS_CODE, crate::update::RESTART_CODE, crate::update::WATCHDOG_EXIT, 126, 127];
        for (i, a) in distinct.iter().enumerate() {
            assert!(!distinct[i + 1..].contains(a), "{a} twice");
        }
        assert!(launcher.contains("POCKETUI_FRAME_FILE") && launcher.contains("POCKETUI_SAFE_REASON") && launcher.contains("run_ui --safe"));
        assert!(launcher.contains(&format!("\"$ROOT/{ES_NOTE_FILE}\"")) && launcher.contains(KNOWN_GOOD));
    }

    #[test]
    fn safe_mode_by_argument_or_environment() {
        assert!(safe_mode_requested(&["pocket-ui".into(), "--safe".into()], None));
        assert!(safe_mode_requested(&["pocket-ui".into()], Some("1")));
        assert!(!safe_mode_requested(&["pocket-ui".into()], Some("0")));
        assert!(!safe_mode_requested(&["pocket-ui".into(), "--snapshot".into()], None));
    }

    #[test]
    fn the_es_note_is_shown_once() {
        let d = tmp("note");
        assert_eq!(take_es_note(&d), None);
        std::fs::write(d.join(ES_NOTE_FILE), "pocket-ui could not start, not even in safe mode (exit 139)\n").unwrap();
        assert_eq!(
            take_es_note(&d).as_deref(),
            Some("EmulationStation opened last time: pocket-ui could not start, not even in safe mode (exit 139).")
        );
        assert_eq!(take_es_note(&d), None);
    }

    fn release(root: &Path, v: &str, with_ui: bool) {
        let dir = root.join("releases").join(v);
        std::fs::create_dir_all(&dir).unwrap();
        if with_ui {
            crate::testutil::write_executable(&dir.join("pocket-ui"), "#!/bin/sh\n");
        }
    }

    #[test]
    fn the_previous_version_follows_the_launchers_rule() {
        let root = tmp("previous");
        let ln = |target: &str, name: &str| {
            let _ = std::fs::remove_file(root.join(name));
            std::os::unix::fs::symlink(target, root.join(name)).unwrap();
        };
        assert_eq!(other_version(&root), None, "no current: a flat install");
        release(&root, "2.0", true);
        release(&root, "1.0", true);
        release(&root, "0.9", true);
        release(&root, "broken", false);
        ln("releases/2.0", "current");
        assert_eq!(other_version(&root), None);
        ln("releases/1.0", "previous");
        assert_eq!(other_version(&root).as_deref(), Some("1.0"));
        ln("releases/0.9", KNOWN_GOOD);
        assert_eq!(other_version(&root).as_deref(), Some("0.9"), "known-good first");
        ln("releases/2.0", KNOWN_GOOD);
        assert_eq!(other_version(&root).as_deref(), Some("1.0"), "known-good is current: previous");
        ln("releases/broken", "previous");
        assert_eq!(other_version(&root), None, "one without a pocket-ui is no way back");
    }

    #[test]
    fn what_happened_reads_the_ends_of_the_logs() {
        let d = tmp("what");
        std::fs::write(d.join("crash.log"), "2026-10-22 10:00:00 UTC pocket-ui panicked at a.rs:1:1: old\n2026-10-23 10:00:00 UTC pocket-ui panicked at b.rs:2:2: new\n\n").unwrap();
        let log = d.join("pocket-ui.log");
        let mut text = "x\n".repeat(20_000);
        text.push_str("launcher: one\nexit code 139\nlauncher: two\nlauncher: three\nsomething else\nlauncher: four\n");
        std::fs::write(&log, text).unwrap();
        let w = WhatHappened::read(Some(" pocket-ui stopped 4 times in a row (exit 139). ".into()), &d, &log);
        assert_eq!(w.reason.as_deref(), Some("pocket-ui stopped 4 times in a row (exit 139)."));
        assert_eq!(w.last_crash.as_deref(), Some("2026-10-23 10:00:00 UTC pocket-ui panicked at b.rs:2:2: new"));
        assert_eq!(w.launcher, ["two", "three", "four"]);
        assert_eq!(w.headline(), "pocket-ui stopped 4 times in a row (exit 139).");
        let none = WhatHappened::read(None, &d.join("nothing"), &d.join("nothing.log"));
        assert_eq!(none, WhatHappened::default());
        assert_eq!(none.headline(), "Safe mode opened manually.");
    }

    #[test]
    fn a_reset_moves_the_settings_aside_and_keeps_logs_and_passwords() {
        let d = tmp("reset");
        let data = d.join("pocket-ui");
        for dir in ["logs", "share", "remote", "covers/nes", "store"] {
            std::fs::create_dir_all(data.join(dir)).unwrap();
        }
        for f in ["settings.json", "crash.log", "library.json", "covers/nes/a.png", "share/password", "share/on"] {
            std::fs::write(data.join(f), f).unwrap();
        }
        assert_eq!(stamp(1_792_764_187), "20261023-140307");
        let backup = reset_settings(&data, "20261023-140307").unwrap();
        assert_eq!(backup, d.join("pocket-ui.rescue-20261023-140307"));
        for kept in ["logs", "share/password", "remote", "crash.log"] {
            assert!(data.join(kept).exists(), "{kept} stays");
        }
        assert!(!crate::wifi::share_wanted(&data.join("share")), "file sharing's switch goes back to off, its password stays");
        for moved in ["settings.json", "library.json", "covers/nes/a.png", "store"] {
            assert!(!data.join(moved).exists() && backup.join(moved).exists(), "{moved} moved");
        }
        assert!(reset_settings(&data, "20261023-140307").is_err(), "never over an earlier backup");
    }

    #[test]
    fn dialogs_start_on_cancel_and_say_what_harms_the_device() {
        let mut d = Dialog::new(DialogKind::Leave);
        assert_eq!(d.choices(), [Choice::Cancel, Choice::RestartUi, Choice::Report, Choice::OpenEs]);
        assert_eq!(d.press(A, A, B), DialogOut::Close, "A at once is Cancel");
        assert_eq!(d.press(Button::Down, A, B), DialogOut::Stay);
        assert_eq!(d.press(A, A, B), DialogOut::Chose(Choice::RestartUi));
        d.press(Button::Down, A, B);
        assert_eq!(d.press(A, A, B), DialogOut::Chose(Choice::Report), "something is wrong: the report is one row from Restart");
        assert_eq!(exit_code(Choice::Report), None, "the report doesn't leave pocket-ui");
        d.press(Button::Down, A, B);
        assert_eq!(d.press(A, A, B), DialogOut::Chose(Choice::OpenEs));
        assert_eq!(d.press(Button::Down, A, B), DialogOut::Stay, "wraps around");
        assert_eq!(d.sel, 0);
        assert_eq!(d.press(B, A, B), DialogOut::Close);
        let body = Dialog::new(DialogKind::OpenEs).body().join(" ");
        assert!(body.contains("Updates") && body.contains("bootloader") && body.contains("Factory reset") && body.contains("deletes pocket-ui"));
        assert_eq!(Dialog::new(DialogKind::OpenEs).choices(), [Choice::Cancel, Choice::OpenEs]);
        assert_eq!(exit_code(Choice::OpenEs), Some(77));
        assert_eq!(exit_code(Choice::RestartUi), Some(0));
    }

    /// Android's handheld view (night notes 03.12.2026: SELECT + START held opened nothing there): its own dialog, Cancel
    /// first, Restart and Report, never EmulationStation; the Linux handhelds keep theirs.
    #[test]
    fn select_start_on_android_asks_to_restart_or_report() {
        assert_eq!(DialogKind::Leave.here(false), DialogKind::Leave);
        assert_eq!(DialogKind::OpenEs.here(true), DialogKind::OpenEs, "only SELECT + START's dialog changes");
        let mut d = Dialog::new(DialogKind::Leave.here(true));
        assert_eq!(d.kind, DialogKind::AndroidLeave);
        assert_eq!(d.choices(), [Choice::Cancel, Choice::RestartUi, Choice::Report]);
        assert_eq!(d.title(), "Restart pocket-ui?");
        assert!(d.body().iter().all(|p| !p.contains("EmulationStation") && !p.contains("Pocket")), "no Linux way out: {:?}", d.body());
        assert_eq!(d.press(A, A, B), DialogOut::Close, "A at once is Cancel");
        d.press(Button::Down, A, B);
        assert_eq!(d.press(A, A, B), DialogOut::Chose(Choice::RestartUi));
        d.press(Button::Down, A, B);
        assert_eq!(d.press(A, A, B), DialogOut::Chose(Choice::Report));
        assert_eq!(d.press(Button::Down, A, B), DialogOut::Stay, "wraps around");
        assert_eq!(d.sel, 0);
        assert_eq!(d.press(B, A, B), DialogOut::Close);
    }

    /// BaseOS on the H700 has no EmulationStation and no frontend to go back to: SELECT + START offered "Open
    /// EmulationStation" there (its exit only ended pocket-ui and BaseOS started it again) with ROCKNIX's warnings.
    /// It asks to restart or report, as Android's view does; ROCKNIX keeps its dialog.
    #[test]
    fn select_start_on_baseos_never_offers_emulationstation() {
        let d = Dialog::new(DialogKind::Leave.here_on(false, true));
        assert_eq!(d.kind, DialogKind::AndroidLeave);
        assert_eq!(d.choices(), [Choice::Cancel, Choice::RestartUi, Choice::Report]);
        assert!(!d.choices().contains(&Choice::OpenEs));
        let text = format!("{} {}", d.title(), d.body().join(" "));
        assert!(!text.contains("EmulationStation") && !text.contains("ROCKNIX") && !text.contains("Pocket"), "{text}");
        assert_eq!(exit_code(Choice::RestartUi), Some(0), "BaseOS's start script ends the session cleanly and BaseOS starts it again");
        assert_eq!(DialogKind::Leave.here_on(false, false), DialogKind::Leave, "ROCKNIX keeps EmulationStation");
        assert_eq!(DialogKind::OpenEs.here_on(false, true), DialogKind::OpenEs, "only SELECT + START's dialog changes");
    }

    #[test]
    fn the_rescue_page_rows_and_what_they_do() {
        let mut p = RescuePage::new(WhatHappened::default(), Some("1.0".into()), "/x.rescue".into());
        assert_eq!(p.rows(), [Row::RestartNormally, Row::PreviousVersion, Row::ResetSettings, Row::OpenEs, Row::PowerOff]);
        assert_eq!(p.label(Row::PreviousVersion), "Use previous version (1.0)");
        assert_eq!(p.press(A, A, B), Action::Exit(RESTART_CODE));
        p.press(Button::Down, A, B);
        assert_eq!(p.press(A, A, B), Action::Exit(PREVIOUS_CODE));
        p.press(Button::Down, A, B);
        assert_eq!(p.press(A, A, B), Action::Nothing, "the reset asks first");
        assert_eq!(p.dialog.as_ref().map(|d| d.kind), Some(DialogKind::Reset));
        assert!(p.dialog.as_ref().unwrap().body()[0].contains("/x.rescue"));
        assert_eq!(p.press(B, A, B), Action::Nothing);
        assert!(p.dialog.is_none(), "B closes the dialog, nothing done");
        p.press(A, A, B);
        p.press(Button::Down, A, B);
        assert_eq!(p.press(A, A, B), Action::ResetSettings);
        p.reset_finished(Ok("/x.rescue".into()));
        assert_eq!(p.rows(), [Row::RestartNormally, Row::PreviousVersion, Row::OpenEs, Row::PowerOff], "done once");
        assert!(p.message.as_deref().unwrap().contains("/x.rescue"));
        p.sel = 2;
        p.press(A, A, B);
        assert_eq!(p.dialog.as_ref().map(|d| d.kind), Some(DialogKind::OpenEs));
        p.press(Button::Down, A, B);
        assert_eq!(p.press(A, A, B), Action::Exit(OPEN_ES_CODE));
        p.sel = 3;
        assert_eq!(p.press(A, A, B), Action::PowerOff);
        assert_eq!(p.press(B, A, B), Action::Nothing, "B on the page itself goes nowhere: there is nothing behind it");
        let without = RescuePage::new(WhatHappened::default(), None, String::new());
        assert!(!without.rows().contains(&Row::PreviousVersion));
    }

    /// ROCKNIX with KWin (after 20261202): the launcher starts only this page. A opens EmulationStation at once (no
    /// warning to read past), nothing on it starts pocket-ui again on the same system, and it says games and saves are
    /// safe and what to do.
    #[test]
    fn on_a_kwin_system_the_page_offers_emulationstation_first() {
        assert_eq!(Unsupported::from_env(Some("kwin")), Some(Unsupported::Kwin));
        assert_eq!(Unsupported::from_env(Some(" kwin\n")), Some(Unsupported::Kwin));
        assert_eq!(Unsupported::from_env(Some("")), None);
        assert_eq!(Unsupported::from_env(None), None);
        let mut p = RescuePage::for_unsupported(Unsupported::Kwin);
        assert_eq!(p.rows(), [Row::OpenEs, Row::PowerOff]);
        assert_eq!(p.row(), Row::OpenEs, "EmulationStation is selected");
        assert_eq!(p.label(Row::OpenEs), "Open ROCKNIX's menu");
        assert_eq!(p.what.headline(), "This ROCKNIX version isn't supported yet.");
        assert!(p.what.last_crash.is_none() && p.what.launcher.is_empty());
        assert_eq!(p.subtitle(), "Your games and saves are safe.");
        assert!(p.what_to_do().is_some_and(|t| t.contains("Open ROCKNIX's menu") && !t.contains("EmulationStation") && t.contains("20261202")));
        assert_eq!(p.press(A, A, B), Action::Exit(OPEN_ES_CODE));
        assert!(p.dialog.is_none());
        p.press(Button::Down, A, B);
        assert_eq!(p.press(A, A, B), Action::PowerOff);
        assert_eq!(p.press(B, A, B), Action::Nothing);
        let ordinary = RescuePage::new(WhatHappened::default(), None, String::new());
        assert_eq!((ordinary.title(), ordinary.what_to_do()), ("Safe mode", None));
        assert!(ordinary.rows().contains(&Row::RestartNormally));
    }

    #[test]
    fn shelf_space_dialog_offers_recent_favourites_and_both() {
        let mut d = Dialog { sel: 1, ..Dialog::new(DialogKind::ShelfSpace(20)) };
        assert_eq!(d.choices(), [Choice::Cancel, Choice::FillRecent, Choice::FillFavourites, Choice::FillBoth]);
        assert_eq!(Choice::FillBoth.label(), "Mix of favourites & recent");
        assert_eq!(exit_code(Choice::FillBoth), None);
        assert_eq!(d.press(A, A, B), DialogOut::Chose(Choice::FillRecent));
        assert_eq!(d.press(Button::Down, A, B), DialogOut::Stay);
        assert_eq!(d.press(A, A, B), DialogOut::Chose(Choice::FillFavourites));
        assert_eq!(d.press(Button::Down, A, B), DialogOut::Stay);
        assert_eq!(d.press(A, A, B), DialogOut::Chose(Choice::FillBoth));
    }

    #[test]
    fn dialog_labels_stay_english_keys_and_mark_patch_names_literal() {
        let _lang = crate::i18n::for_this_thread(crate::i18n::Lang::De);
        assert_ne!(crate::i18n::tr("Cancel"), "Cancel");
        let leave = Dialog::new(DialogKind::Leave);
        for &choice in leave.choices() {
            assert_eq!(leave.label(choice), choice.label(), "keep English key for Text::draw: {choice:?}");
            assert!(!leave.is_literal_label(choice), "{choice:?}");
        }
        let unnamed = Dialog::new(DialogKind::OldFiles(crate::softpatch::Group::Saves));
        assert_eq!(unnamed.label(Choice::OfPatch), "The patch's");
        assert!(!unnamed.is_literal_label(Choice::OfPatch));

        let named = Dialog { patch: Some("Cancel".into()), ..unnamed };
        assert_eq!(named.label(Choice::Cancel), "Cancel");
        assert!(!named.is_literal_label(Choice::Cancel));
        assert_eq!(named.label(Choice::OfOriginal), "The original's");
        assert!(!named.is_literal_label(Choice::OfOriginal));
        assert_eq!(named.label(Choice::OfPatch), "Cancel");
        assert!(named.is_literal_label(Choice::OfPatch));
    }
}
