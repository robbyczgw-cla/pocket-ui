//! A message on the shelf after a game could not start. pocket-core leaves its reason in a file
//! (a missing BIOS, a ROM set the core rejects); pocket-ui shows it when the game exits, instead of just dropping
//! back to the shelf without a word.
//!
//! The one rule for messages (docs/DESIGN.md, "Messages"): a short confirmation is a toast, which goes by itself
//! (`toast_len` in main.rs); a notice is for what went wrong or needs a decision, and it stays until A or B (or a tap)
//! closes it, so a player who looked away still reads the reason.

use crate::gfx::Canvas;
use crate::palette::*;
use crate::text::{Face, Text};

pub const ERROR_FILE: &str = "/tmp/pocket-core.error";
/// [`ERROR_FILE`]; host test runs (`POCKET_CORE_TEST`) keep theirs in their own temporary folder, as the command pipe.
pub fn error_file() -> std::path::PathBuf {
    if std::env::var_os("POCKET_CORE_TEST").is_some() { std::env::temp_dir().join("pocket-core.error") } else { ERROR_FILE.into() }
}
/// The last line of every notice: how it goes away.
pub const CLOSE_HINT: &str = "Press A to close.";
/// The room the status corner (time, Wi-Fi, battery) takes at the top line's right end, and the place its left end.
const CORNER: i32 = 300;
/// How far the page under a notice goes toward its background colour (of 255): the shelf stays there, quieter.
const SCRIM: u8 = 150;

/// Under a game's error: where the report is (SELECT + START held opens the question that has "Report a problem").
pub const REPORT_HINT: &str = "To report it, hold SELECT + START and choose Report a problem.";

/// pocket-core's reason is a BIOS file it doesn't find (`hostsys::missing_bios`, the Brick's `brick_profile::missing_bios`:
/// "<System> needs a BIOS file in roms/bios: …").
fn names_a_missing_bios(text: &str) -> bool {
    text.to_ascii_lowercase().contains(" needs a bios file in roms/bios")
}

/// Where A on a notice leads (docs/DESIGN.md "Messages": a notice says what went wrong and leads on to where it is
/// put right). B always closes; SELECT opens the manual at [`Notice::more`] where the notice has one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Go {
    /// Settings → Games → Game check, opened on this game's finding when it has one (`game_check_page::Focus`).
    GameCheck { rom: std::path::PathBuf, system: String, name: String },
    /// Settings → Games → Game check, the whole card: a notice about files it can't read, with no one game to name.
    GameCheckAll,
    /// Settings → System → Advanced → Time, to set the clock.
    Time,
    /// Settings → System → Storage: what takes up the space.
    Storage,
    /// Settings → System → Backup & reset: the saves copied away first.
    Backup,
    /// Settings → System → Updates: an emulator that is missing comes with an update.
    Updates,
    /// Settings → Connections → Web companion: its Saves tab downloads every save to a computer, which works on a card
    /// that can't be written any more (where Backup & reset, which writes to the card, can't).
    Web,
    /// The clock is wrong before a game that keeps time (`rtc_games`): A sets it, B starts the game as it is.
    ClockFirst { system: String, name: String, path: std::path::PathBuf },
    /// The game's Continue can't be protected right now (`frozen::unprotected`), so nothing was started: A tries again, X
    /// starts the game without it, B goes back.
    Unprotected { system: String, name: String, path: std::path::PathBuf },
    /// An import of saves isn't finished with the game (`save_import::ImportPending`), so nothing was started: A tries again,
    /// B goes back. `missing`: a kept moment was found nowhere, and X plays the game without it.
    Import { system: String, name: String, path: std::path::PathBuf, missing: bool },
    /// A save of another system is on the games card and pocket-ui doesn't read it (`foreign_save`), so nothing was
    /// started: A starts the game (copying the save if it fits, else as new), B goes back.
    ForeignSave { system: String, name: String, path: std::path::PathBuf },
}

impl Go {
    /// The notice's last line with this way on: what A does, then SELECT (with `more`), then B.
    pub fn actions(&self, more: bool) -> &'static str {
        match (self, more) {
            (Go::GameCheck { .. } | Go::GameCheckAll, true) => "Press A to check it in Game check, SELECT for more, B to close.",
            (Go::GameCheck { .. } | Go::GameCheckAll, false) => "Press A to check it in Game check, B to close.",
            (Go::Time, true) => "Press A to set the clock, SELECT for more, B to close.",
            (Go::Time, false) => "Press A to set the clock, B to close.",
            (Go::Storage, true) => "Press A to see what takes up space, SELECT for more, B to close.",
            (Go::Storage, false) => "Press A to see what takes up space, B to close.",
            (Go::Backup, true) => "Press A to back up your saves, SELECT for more, B to close.",
            (Go::Backup, false) => "Press A to back up your saves, B to close.",
            (Go::Updates, true) => "Press A to look for updates, SELECT for more, B to close.",
            (Go::Updates, false) => "Press A to look for updates, B to close.",
            (Go::Web, true) => "Press A to copy saves to a computer, SELECT for more, B to close.",
            (Go::Web, false) => "Press A to copy saves to a computer, B to close.",
            (Go::ClockFirst { .. }, true) => "Press A to set the clock, B to play anyway, SELECT for more.",
            (Go::ClockFirst { .. }, false) => "Press A to set the clock, B to play anyway.",
            (Go::Unprotected { .. }, true) => "Press A to try again, X to start without Continue, SELECT for more, B to go back.",
            (Go::Unprotected { .. }, false) => "Press A to try again, X to start without Continue, B to go back.",
            (Go::Import { missing: true, .. }, _) => "Press A to try again, X to play without this moment, B to go back.",
            (Go::Import { missing: false, .. }, _) => "Press A to try again, B to go back.",
            (Go::ForeignSave { .. }, true) => "Press A to start, SELECT for more, B to go back.",
            (Go::ForeignSave { .. }, false) => "Press A to start, B to go back.",
        }
    }

    /// A's word on the notice's hint bar ([`Notice::keys`]): where it goes, as short as a hint is.
    pub fn label(&self) -> &'static str {
        match self {
            Go::GameCheck { .. } | Go::GameCheckAll => CHECK_CLOSELY,
            Go::Time | Go::ClockFirst { .. } => "Set the clock",
            Go::Storage => "See what takes space",
            Go::Backup => "Back up saves",
            Go::Updates => "Look for updates",
            Go::Web => "Copy to a computer",
            Go::Unprotected { .. } | Go::Import { .. } => TRY_AGAIN,
            Go::ForeignSave { .. } => START_GAME,
        }
    }
}

/// The words of the notice's hint bar ([`Notice::keys`]): A where it leads, SELECT the manual, B away.
pub const CHECK_CLOSELY: &str = "Check closely";
pub const MORE_ABOUT_THIS: &str = "More about this";
pub const CLOSE: &str = "Close";
pub const PLAY_ANYWAY: &str = "Play anyway";
pub const TRY_AGAIN: &str = "Try again";
pub const START_GAME: &str = "Start the game";
pub const WITHOUT_CONTINUE: &str = "Start without it";
pub const WITHOUT_MOMENT: &str = "Play without this moment";
pub const BACK: &str = "Back";

/// The last line of a notice with nothing for A to do but a page of the manual for SELECT.
/// B closes, as on every notice that leads somewhere (A closes it too, but is never taught: on the next card it goes on).
pub const MORE_HINT: &str = "Press SELECT for more, B to close.";

/// The places of the manual notices send SELECT to: `page#heading` (`manual::Reader::open_at`). Every one is checked to
/// be a page of the manual with that heading, on every build (`more_places_are_in_the_manual`).
pub mod more {
    pub const START_FAILED: &str = "troubleshooting#will-my-games-start";
    pub const CRASH: &str = "troubleshooting#unexpected-shutdowns-and-crashes";
    pub const SETTINGS_RESET: &str = "troubleshooting#settings-reset-to-defaults";
    pub const LOOK: &str = "settings#choose-a-look";
    pub const ADD_GAMES: &str = "quick-manual#add-your-games";
    pub const ARTWORK: &str = "library#artwork--match";
    pub const TOOLS: &str = "settings-system#tools";
    #[cfg(not(feature = "brick"))]
    pub const STREAM: &str = "pc-streaming#if-it-does-not-start";
    pub const CONTROLS: &str = "controls-settings#controller-setup";
    pub const CARD_UPDATE: &str = "updates#no-wi-fi-update-from-the-card";
    pub const BIOS: &str = "game-check";
    pub const ZIP: &str = "troubleshooting#a-zip-game-says-it-holds-several-games-is-damaged-or-cant-be-opened";
    pub const UPDATES: &str = "updates#the-updates-page";
    pub const CLOCK: &str = "settings-system#time";
    pub const GAME_CLOCK: &str = "pause-menu-saves#games-with-a-clock";
    pub const NEARLY_FULL: &str = "storage#when-the-sd-card-is-nearly-full";
    pub const CARD_CHECK: &str = "storage#sd-card-check";
    pub const SAVES: &str = "pause-menu-saves#when-your-progress-cant-be-saved";
    #[cfg(feature = "brick")]
    pub const SECOND_CARD: &str = "copy-games#which-folder";
    #[cfg(not(feature = "brick"))]
    pub const SECOND_CARD: &str = "copy-games#with-a-second-sd-card";
    pub const BATTERY: &str = "settings-system#battery";
    pub const STUCK: &str = "continue#a-game-that-got-stuck";
    /// A big emulator's Continue that didn't load (`standalone::UNLOADED_FOR`).
    pub const NOT_RESUMED: &str = "continue#a-moment-that-didnt-load";
    /// A Continue that can't be protected before its start (`frozen::unprotected`).
    pub const UNPROTECTED: &str = "continue#when-your-moment-cant-be-protected";
    pub const BACKUP: &str = "settings-system#backup--reset";
    pub const SLEEP: &str = "settings-system#sleep--power";
    /// Game check's own page: files it can't read, what it finds and how to put it right.
    pub const GAME_CHECK: &str = "game-check";
    /// Saves on a RomM server that didn't sync.
    pub const ROMM: &str = "romm#when-something-goes-wrong";
    /// Saves between paired Pockets that didn't sync.
    pub const POCKET_SYNC: &str = "sync#your-other-pockets";
    /// A save with two versions to choose from.
    pub const TWO_VERSIONS: &str = "sync#two-versions-of-a-save";
    /// Another emulator than the usual plays a game.
    pub const EMULATOR: &str = "options#emulator";
    /// pocket-ui that didn't start, EmulationStation in its place, an update that went back.
    #[cfg(feature = "brick")]
    pub const SAFE_MODE: &str = "index#after-an-update";
    #[cfg(not(feature = "brick"))]
    pub const SAFE_MODE: &str = "safe-mode#what-happens-when-pocket-ui-keeps-stopping";
    /// Help & tools › Last restart: what its code says (`restart_code`).
    #[cfg(feature = "brick")]
    pub const LAST_RESTART: &str = "index#last-restart-code";
    #[cfg(not(feature = "brick"))]
    pub const LAST_RESTART: &str = "safe-mode#last-restart-code";
    /// Continue's saved moment: started fresh, shared, gone.
    pub const CONTINUE: &str = "continue";
    /// When no specific topic fits, explain how to report the problem.
    pub const TROUBLE: &str = "troubleshooting#report-a-problem";
    pub const ALL: &[&str] = &[
        START_FAILED, CRASH, SETTINGS_RESET, LOOK, ADD_GAMES, ARTWORK, CONTROLS, BIOS, ZIP, UPDATES, CARD_UPDATE, CLOCK,
        TOOLS, GAME_CLOCK, NEARLY_FULL, CARD_CHECK, SAVES, SECOND_CARD, BATTERY, STUCK, NOT_RESUMED, UNPROTECTED, BACKUP, SLEEP, GAME_CHECK,
        ROMM, POCKET_SYNC, TWO_VERSIONS, EMULATOR, SAFE_MODE, LAST_RESTART, CONTINUE, TROUBLE,
        #[cfg(not(feature = "brick"))]
        STREAM,
    ];
}

/// Where a notice leads by what it says (docs/DESIGN.md "Messages"): the one table for every notice, so a message
/// needs no code of its own to lead on, and a notice that waited behind another (`App::warn`) still does. The words
/// are the English ones the code writes (a notice is translated when it is painted). A caller that knows more (the
/// game's own file for Game check, `start_failed::lead_on`; the clock question) sets its own with [`Notice::go`] and
/// [`Notice::more`]. Other notices explain how to report the problem.
/// A only where a page puts it right and only on pocket-ui OS: Android's Storage has Hidden games only, and its
/// handheld view has its own ways to the rest.
pub fn lead_for(text: &str, android: bool) -> (Option<Go>, &'static str) {
    let contains = |words: &[&str]| words.iter().any(|w| text.contains(w));
    let os = |go: Go| (!android).then_some(go);
    // The fixed words of each message, never a word that could be in a name (a game's, a paired Pocket's): the rules
    // for messages with a name in them come first ("Not synced with BIOS Pocket" went to Game check).
    // Messages that begin with their fixed words (`sync_conflict_page::notice`, `pocket_sync_page::shelf_line`): the
    // name after them can't steer them.
    if text.starts_with("Two memory card versions: ") || text.starts_with("Two save versions: ") {
        return (None, more::TWO_VERSIONS);
    }
    if text.starts_with("Not synced with ") || (text.contains(" not synced with ") && text.split(' ').next().is_some_and(|n| n.parse::<usize>().is_ok())) {
        return (None, more::POCKET_SYNC);
    }
    if text.contains(" ended at once with an error. The log has the details") {
        return (None, more::TOOLS);
    }
    #[cfg(not(feature = "brick"))]
    if text.starts_with("Couldn't start the stream.") {
        return (None, more::STREAM);
    }
    if text.ends_with(" isn't on your shelf right now.") || text.starts_with("No games here yet.") {
        return (None, more::ADD_GAMES);
    }
    if contains(&["RomM ·", "RomM's", "to RomM", "from RomM", "reach RomM", "RomM took", "with RomM"]) {
        return (None, more::ROMM);
    }
    if contains(&["Game check says why", "Game check say why", "Settings › Games › Game check"]) {
        return (Some(Go::GameCheckAll), more::GAME_CHECK);
    }
    if contains(&["the last version that worked is back"]) {
        return (os(Go::Updates), more::SAFE_MODE);
    }
    if contains(&["EmulationStation opened last time"]) {
        return (None, more::SAFE_MODE);
    }
    if contains(&["Share this code when you report a problem"]) {
        return (None, more::LAST_RESTART);
    }
    if crate::crash::is_notice(text) {
        return (None, more::CRASH);
    }
    if text == crate::settings::DAMAGED_NOTE {
        return (None, more::SETTINGS_RESET);
    }
    if text == crate::settings::RETIRED_LOOK_NOTE {
        return (None, more::LOOK);
    }
    if text.starts_with("Controls for ") && text.ends_with(" were reset to match this controller.") {
        return (None, more::CONTROLS);
    }
    if text == crate::emu_choice_page::UNAVAILABLE_NOTICE || text.contains("which isn't installed. Get it from") {
        return (None, more::EMULATOR);
    }
    if text.starts_with("Game couldn't start") || matches!(text, crate::save_trouble::START_FAILED | crate::android_handheld::AZAHAR_SETUP) {
        return (None, more::START_FAILED);
    }
    if contains(&["needs a BIOS file", "No Saturn BIOS", "BIOS files come from"]) {
        return (None, more::BIOS);
    }
    if contains(&[" didn't start", "None of the games tried would start"]) {
        return (None, more::START_FAILED);
    }
    if contains(&["SD card full", "SD card is full", "card is nearly full"]) {
        return (os(Go::Storage), more::NEARLY_FULL);
    }
    if contains(&["read-only", "can't be written", "can't save new progress"]) {
        return (os(Go::Web), more::CARD_CHECK);
    }
    if contains(&["so this game plays with", "No app on this device plays"]) {
        return (None, more::EMULATOR);
    }
    if contains(&["got stuck", "was stuck"]) {
        return (None, more::STUCK);
    }
    if contains(&["started fresh", "saved moment", "save states"]) {
        return (None, more::CONTINUE);
    }
    if contains(&["battery", "Battery"]) {
        return (None, more::BATTERY);
    }
    if contains(&["picture picker", "that picture", "That picture is", "change the cover", "isn't in your library anymore"]) {
        return (None, more::ARTWORK);
    }
    if contains(&["SD card", "save", "Save"]) {
        return (None, more::SAVES);
    }
    (None, more::TROUBLE)
}

/// The closest section in the shorter Android manual.
fn nearest_page(place: &str) -> &'static str {
    match place {
        more::CRASH | more::LAST_RESTART => "settings#unexpected-shutdowns-and-crashes",
        more::SETTINGS_RESET => "settings#settings-reset-to-defaults",
        more::ARTWORK => "quick-manual#box-art-and-screenscraper",
        more::UPDATES | more::CARD_UPDATE => "settings#updates",
        more::EMULATOR => "settings#emulators",
        more::START_FAILED | more::BIOS | more::ZIP => "playing#starting-a-game",
        more::CONTINUE | more::STUCK | more::NOT_RESUMED => "playing#continue",
        more::BATTERY => "playing#low-battery",
        more::SLEEP => "playing#sleep",
        more::GAME_CLOCK | more::SAVES => "playing#the-pause-menu",
        more::BACKUP => "settings#save-backup",
        more::TROUBLE => "settings#report-a-problem",
        _ => "settings",
    }
}

pub struct Notice {
    text: String,
    /// A takes the player there (`Go`), instead of only closing the card.
    go: Option<Go>,
    /// SELECT opens the manual here (`more`); None: SELECT is what it always is.
    more: Option<&'static str>,
    /// A game that didn't start: the card says how to report it.
    report: bool,
    /// The hint that a newer pocket-ui is ready: A goes to Settings → System → Updates, B closes (`update_hint`).
    updates: bool,
    /// Android's installer is at work (`update_hint::android_progress`): B cancels it, A only closes the card.
    cancels: bool,
    /// An update on the card (`update::card`): A installs it, B closes.
    card: bool,
}

impl Notice {
    /// Takes the reason pocket-core left behind, if any (and removes it, so it shows once).
    pub fn take() -> Option<Notice> {
        Self::take_from(&error_file())
    }

    pub fn take_from(file: &std::path::Path) -> Option<Notice> {
        let text = std::fs::read_to_string(file).ok()?;
        let _ = std::fs::remove_file(file);
        let text = text.trim();
        (!text.is_empty()).then(|| Notice {
            text: text.to_string(),
            // A missing BIOS is the player's to add, no fault to report (the Brick's device check 02.12.2026).
            report: !names_a_missing_bios(text),
            updates: false,
            cancels: false,
            card: false,
            go: None,
            more: None,
        })
        .map(|n| {
            let place = lead_for(&n.text, crate::device::android_profile()).1;
            n.more(place)
        })
    }

    /// After a pocket-core game: its reason for not starting, else that its last save didn't reach the card
    /// (`save_trouble`, the note pocket-core leaves while saves fail), else that a stuck game's Continue was kept
    /// (`freeze_guard::KEPT`). Each shows once.
    pub fn take_after_game() -> Option<Notice> {
        let trouble = crate::save_trouble::take();
        // A Quit that kept the Continue of a stuck game (`freeze_guard`): read (and gone) whatever else is said.
        let kept = crate::freeze_guard::take_kept(std::path::Path::new(crate::freeze_guard::KEPT_FILE));
        Notice::take().or_else(|| trouble.map(|t| t.lead_on(Notice::new(t.after_quit())))).or_else(|| kept.map(|k| Notice::new(k).more(more::STUCK)))
    }

    /// After a standalone emulator's game: a save state pocket-ui parked for a save or load that couldn't go back
    /// (`save_trouble::STATE_NOT_BACK`), else that its Continue never loaded and is kept (`standalone::UNLOADED_FOR`), else
    /// that a stuck game's Continue was kept (`freeze_guard::KEPT`). Each shows once; call it before `standalone::exited`.
    pub fn take_after_standalone() -> Option<Notice> {
        let kept = crate::freeze_guard::take_kept_standalone();
        let not_resumed = crate::standalone::take_not_resumed();
        match crate::save_trouble::take_state_not_back() {
            Some(text) => Some(Notice::new(text).more(more::SAVES)),
            None => not_resumed
                .map(|t| Notice::new(t).more(if t == crate::standalone::NOT_RESUMED_NO_ROOM { more::NEARLY_FULL } else { more::NOT_RESUMED }))
                .or_else(|| kept.map(|k| Notice::new(k).more(more::STUCK))),
        }
    }

    /// A message of pocket-ui's own. It leads where its words are about ([`lead_for`]).
    pub fn new(text: impl Into<String>) -> Notice {
        let text = text.into();
        let (go, place) = lead_for(&text, crate::device::android_profile());
        let n = Notice { text, report: false, updates: false, cancels: false, card: false, go: None, more: None }.more(place);
        // Through `go`, which knows where A can't lead on this handheld.
        match go {
            Some(go) => n.go(go),
            None => n,
        }
    }

    /// The same notice (its report hint, its way of closing) in other words (`start_failed`).
    pub fn reworded(self, text: String) -> Notice {
        Notice { text, ..self }
    }

    /// "pocket-ui <version> is ready": the card whose A opens the Updates page.
    pub fn update_ready(version: &str) -> Notice {
        Notice { text: crate::update_hint::text(version), report: false, updates: true, cancels: false, card: false, go: None, more: None }
    }

    /// Android's handheld view while its installer works: what it is doing, and with `cancels` the line that B stops it.
    pub fn update_progress(text: impl Into<String>, cancels: bool) -> Notice {
        Notice { text: text.into(), report: false, updates: false, cancels, card: false, go: None, more: None }
    }

    /// "Update to pocket-ui … found on the card": A opens Settings → System → Updates and installs it (`app_card_update`).
    pub fn card_update(version: &str) -> Notice {
        Notice { text: crate::update::card::found(version), report: false, updates: true, cancels: false, card: true, go: None, more: None }
    }

    /// A leads there (`Go::actions` is the card's last line). Not to the web companion on a handheld without Wi-Fi
    /// (`device::no_wifi_chip`): it could not open there, so the card keeps SELECT and B only.
    pub fn go(self, go: Go) -> Notice {
        let go = (go != Go::Web || !crate::device::no_wifi_chip()).then_some(go);
        Notice { go, ..self }
    }

    /// Use the closest Android section if its shorter manual lacks the requested page.
    pub fn more(self, place: &'static str) -> Notice {
        let available = |p: &str| crate::manual::page(p.split('#').next().unwrap_or(p)).is_some();
        let place = [place, nearest_page(place)].into_iter().find(|p| available(p));
        Notice { more: place, ..self }
    }

    /// Leads nowhere: no A to a page, no SELECT to the manual. A card painted where neither can go (the pause menu's
    /// cards over a running game, where SELECT is the menu's), so neither its line nor its bar promises them.
    pub fn without_leads(self) -> Notice {
        Notice { go: None, more: None, ..self }
    }

    /// Where A leads, if anywhere but away.
    pub fn leads_to(&self) -> Option<&Go> {
        self.go.as_ref()
    }

    /// The manual's place for SELECT.
    pub fn more_at(&self) -> Option<&'static str> {
        self.more
    }

    /// The notice's own hint bar, painted where the page's bar was (it gave way, `kit::HintsHidden`): A where it leads,
    /// SELECT its page of the manual, B away. The keys are what [`Notice::actions`] says in a sentence, for a card that
    /// has no bar under it. A tap on one is that key (`App::close_notice_touch`).
    pub fn keys(&self) -> Vec<(&'static str, &'static str)> {
        let mut keys = Vec::new();
        if self.card {
            keys.push(("A", "Install"));
        } else if self.updates {
            // Android's card leaves A to the shelf; it says where the install is in its own words (`update_hint`).
            if !crate::device::android_profile() {
                keys.push(("A", "Updates"));
            }
        } else if let Some(go) = &self.go {
            keys.push(("A", go.label()));
        }
        if matches!(self.go, Some(Go::Unprotected { .. })) {
            keys.push(("X", WITHOUT_CONTINUE));
        }
        if matches!(self.go, Some(Go::Import { missing: true, .. })) {
            keys.push(("X", WITHOUT_MOMENT));
        }
        if self.more.is_some() && !self.card && !self.updates && !self.cancels {
            keys.push(("SELECT", MORE_ABOUT_THIS));
        }
        keys.push(match (&self.go, self.cancels) {
            (_, true) => ("B", "Cancel"),
            (Some(Go::ClockFirst { .. }), _) => ("B", PLAY_ANYWAY),
            (Some(Go::Unprotected { .. } | Go::Import { .. }), _) => ("B", BACK),
            _ => ("B", CLOSE),
        });
        keys
    }

    /// The card's last line: how it goes away, and where else it leads.
    pub fn actions(&self) -> &'static str {
        if self.card {
            crate::update::card::FOUND_ACTIONS
        } else if self.updates {
            crate::update_hint::actions(crate::device::android_profile())
        } else if self.cancels {
            crate::update_hint::ANDROID_CANCEL
        } else if let Some(go) = &self.go {
            go.actions(self.more.is_some())
        } else if self.more.is_some() {
            MORE_HINT
        } else {
            CLOSE_HINT
        }
    }

    /// A player error with a report hint, including a crash during play.
    pub fn reports(&self) -> bool {
        self.report
    }

    /// pocket-core's reason is a BIOS file it doesn't find ("Sega CD needs a BIOS file in roms/bios: …"): a game that
    /// didn't start, with no report line.
    pub fn names_a_missing_bios(&self) -> bool {
        names_a_missing_bios(&self.text)
    }

    /// Without the report line: a reason the player can fix (a BIOS, a zip) is no problem to report.
    pub fn without_report(self) -> Notice {
        Notice { report: false, ..self }
    }

    /// Whether A on this notice installs the update on the card.
    pub fn installs_from_card(&self) -> bool {
        self.card
    }

    /// Whether B on this card stops Android's installer.
    pub fn cancels_update(&self) -> bool {
        self.cancels
    }

    /// Whether A on this card goes to Settings → System → Updates instead of only closing it.
    pub fn opens_updates(&self) -> bool {
        self.updates
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether it is up: always, until the shelf drops it (`App::close_notice`).
    pub fn active(&self) -> bool {
        true
    }

    /// A card at the top of the screen, the OSD's surface and corners (`osd`), as wide as the text needs. It stays
    /// clear of the top line's ends (the place, the status corner) or, when it needs more room, spans the screen and
    /// covers them whole: never half a clock peeking out beside it.
    /// Returns the card's bottom edge (0 when nothing was painted), so the toast can go below it.
    pub fn paint(&self, c: &mut Canvas, text: &mut Text) -> i32 {
        self.paint_card(c, text, true)
    }

    /// The card above its own hint bar ([`Notice::keys`], `App::paint_shelf_notice`): the keys say what the last line
    /// would, so it goes, and the card is shorter. Android's update card keeps its line: it says where the install is.
    pub fn paint_over_keys(&self, c: &mut Canvas, text: &mut Text) -> i32 {
        let says_more = self.updates && !self.card && crate::device::android_profile();
        self.paint_card(c, text, says_more)
    }

    fn paint_card(&self, c: &mut Canvas, text: &mut Text, with_actions: bool) -> i32 {
        if !self.active() {
            return 0;
        }
        let clear = c.w - 2 * (MARGIN + CORNER);
        let (report, actions) = (self.report, with_actions.then(|| self.actions()));
        let mut wrapped = |max: i32| {
            let mut lines = text.wrap_prose(Face::Body, 30, &self.text, max - 64);
            let own = lines.len();
            if report {
                lines.extend(text.wrap_prose(Face::Body, 30, REPORT_HINT, max - 64));
            }
            // "Press A to close." stays one line, as it always was; a longer line wraps.
            match actions {
                None => {}
                Some(CLOSE_HINT) => lines.push(CLOSE_HINT.to_string()),
                Some(actions) => lines.extend(text.wrap_prose(Face::Body, 30, actions, max - 64)),
            }
            (lines, own)
        };
        let (mut lines, mut own) = wrapped(clear);
        // One line of its own (and the closing line) fits between the ends of the top line; more spans the screen.
        if lines.len() > if report || actions.is_none() { 1 } else { 2 } {
            (lines, own) = wrapped(c.w - 2 * crate::kit::PAD);
        }
        let mut w = lines.iter().map(|l| text.width(Face::Body, 30, l)).max().unwrap_or(0) + 64;
        if w > clear {
            w = c.w - 2 * crate::kit::PAD;
        }
        // Taller lines with larger text (Settings → Text size).
        let (step, grow) = (crate::type_scale::line(30, 12), crate::type_scale::grow(30));
        let h = 52 + grow + lines.len() as i32 * step - 8;
        let (x, y) = (c.w / 2 - w / 2, crate::osd::TOP);
        // A sheet over the darkened page, as Pixel Path's paragraph and Report a problem have it: the
        // card owns A and B, and a title it cuts through doesn't compete with its words. The page stays there, quieter:
        // for the snapshot checks of Settings → Text size only what lies under the card is not read.
        c.shade_rect(0, 0, c.w, c.h, crate::palette::pal().void, SCRIM);
        crate::text::boxes::covered_since(usize::MAX, c, (x, y, w, h));
        let retro = crate::retro::on();
        if retro {
            // Retro (`retro`): a pixel window, the alert mark a column of its blocks.
            crate::retro::frame(c, x, y, w, h, crate::palette::pal().pill);
            let u = crate::retro::U;
            let mut by = y + 5 * u;
            while by + 2 * u <= y + h - 4 * u {
                c.rect(x + 4 * u, by, 2 * u, 2 * u, crate::palette::pal().alert);
                by += 3 * u;
            }
        } else {
            c.round_rect(x, y, w, h, crate::osd::H / 2, SPINE);
            c.rect(x + 16, y + 20, 6, h - 40, ALERT);
        }
        for (i, l) in lines.iter().enumerate() {
            let colour = match (retro, i < own) {
                (true, true) => crate::palette::pal().chalk,
                (true, false) => crate::palette::pal().dust,
                (false, true) => CHALK,
                (false, false) => DUST,
            };
            text.draw(c, Face::Body, 30, x + 40, y + 46 + grow * 7 / 10 + i as i32 * step, colour, l);
        }
        y + h
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every place a notice's SELECT opens is a page of this build's manual with that heading (the Brick's leaves pages
    /// out: `manual::BRICK_SKIPS`).
    #[test]
    fn more_places_are_in_the_manual() {
        for &place in more::ALL {
            let target = Notice::new("x").more(place).more_at().expect(place);
            if !crate::device::android_profile() {
                assert_eq!(target, place);
            }
            assert_ne!(target, "troubleshooting", "{place} opens Known limits");
            assert!(crate::manual::has_place(target), "{place} -> {target}: missing manual section");
            let page = target.split('#').next().unwrap();
            assert!(!crate::manual::title(crate::manual::page(page).unwrap()).is_empty(), "{target}");
        }
        assert!(!crate::manual::has_place("troubleshooting#no-such-heading"));
    }

    #[test]
    fn unexpected_stop_notices_show_the_explanation_on_the_first_screen() {
        use crate::{crash, kit, manual, scaled_layout};

        let dir = crate::testutil::TestDir::new("notice-restart");
        let error = dir.join("pocket-core.error");
        crash::record_unclean(&dir, 100, 90, &[], None);
        let shutdown = Notice::new(crash::take_marker(&dir).unwrap());
        crash::record(&dir, None, "pocket-ui", 110, "panic", "shelf");
        let app = Notice::new(crash::take_marker(&dir).unwrap());
        crash::record(&dir, Some(&error), "gba", 120, "panic", "player");
        let game = Notice::take_from(&error).unwrap();
        assert!(game.reports());
        // The shelf also offers Game check on errors from the player.
        let after_game = crate::start_failed::lead_on(game, "Demo", "gba", &dir.join("Demo.gba"));
        assert!(matches!(after_game.leads_to(), Some(Go::GameCheck { .. })));

        let android = crate::device::android_profile();
        let expected = if android { "settings#unexpected-shutdowns-and-crashes" } else { "troubleshooting#unexpected-shutdowns-and-crashes" };
        let panel = if cfg!(feature = "brick") { (1024, 768) } else { (640, 480) };
        let draw = |panel: (u32, u32)| {
            scaled_layout::set_step(scaled_layout::logical_size(panel), panel);
            let mut pixels = vec![0; (panel.0 * panel.1) as usize];
            let mut c = Canvas::screen(&mut pixels, panel, scaled_layout::step());
            let mut text = Text::new();
            text.set_translate(false);
            let left = kit::PAD + kit::BTN_PAD;
            let top = kit::header_bottom(c.h) + 12;
            let bottom = kit::hint_bar_top(c.h) - 16;
            let width = c.w - 2 * left;
            let mut reader = manual::Reader::new();
            for n in [&shutdown, &app, &after_game] {
                assert!(n.keys().contains(&("SELECT", MORE_ABOUT_THIS)));
                let place = n.more_at().unwrap();
                assert!(reader.open_at(place), "{place}");
                let (_, drawn) = crate::text::boxes::capture_drawn(|| reader.paint(&mut c, &mut text, left, top, width, bottom - top));
                let visible = drawn.iter().filter(|((_, y, _, end), cut, _)| !cut && *y >= top && *end <= bottom)
                    .map(|(_, _, word)| word.as_str()).collect::<Vec<_>>().join(" ");
                println!("{} -> {place} on {panel:?}: {visible}", n.text());
                assert_eq!(place, expected, "{} opened {visible}", n.text());
                assert!(visible.starts_with("Unexpected shutdowns and crashes"), "{visible}");
                assert!(visible.contains("restart pocket-ui") && visible.contains("games and saves are safe"), "{visible}");
                assert!(visible.contains("Report a problem"), "{visible}");
                reader.scroll_by(1000);
            }
        };
        draw(panel);
        // Pixelify at Large can wrap the section title and push the reporting instructions below the fold.
        let _font = crate::font_style::for_this_thread(crate::font_style::FontStyle::Retro, crate::font_style::RetroLetters::Pixelify);
        crate::type_scale::set(crate::type_scale::TextSize::Large);
        draw((1024, 768));

        // The Android profile is cached for the lifetime of the process.
        #[cfg(not(feature = "brick"))]
        if !android {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "notice::tests::unexpected_stop_notices_show_the_explanation_on_the_first_screen",
                    "notice::tests::more_places_are_in_the_manual", "--nocapture"])
                .env(crate::device::ANDROID_PROFILE_ENV, "1")
                .output().unwrap();
            let output = String::from_utf8_lossy(&out.stdout);
            println!("{output}");
            assert!(out.status.success() && output.contains("2 passed"), "{}", String::from_utf8_lossy(&out.stderr));
        }
    }

    /// The last line names every way the card leads, in the order A, SELECT, B; a notice that leads nowhere keeps
    /// "Press A to close.".
    #[test]
    fn the_last_line_says_where_a_and_select_lead() {
        // Every notice has a page of the manual now (`lead_for`): only one whose build has no such page closes plainly.
        assert_eq!(Notice { more: None, ..Notice::new("x") }.actions(), CLOSE_HINT);
        assert_eq!(Notice::new("x").more(more::CLOCK).actions(), MORE_HINT);
        let n = Notice::new("x").go(Go::Time).more(more::CLOCK);
        assert_eq!(n.actions(), "Press A to set the clock, SELECT for more, B to close.");
        assert_eq!(Notice { more: None, ..Notice::new("x") }.go(Go::Backup).actions(), "Press A to back up your saves, B to close.");
        let ask = Notice::new("x").go(Go::ClockFirst { system: "gbc".into(), name: "P".into(), path: "/p.gbc".into() });
        assert!(ask.actions().contains("B to play anyway"), "{}", ask.actions());
        let kept = Notice::new("x").go(Go::Unprotected { system: "gbc".into(), name: "P".into(), path: "/p.gbc".into() }).more(more::UNPROTECTED);
        assert_eq!(kept.actions(), "Press A to try again, X to start without Continue, SELECT for more, B to go back.");
        let import = |missing| Notice::new("x").go(Go::Import { system: "gbc".into(), name: "P".into(), path: "/p.gbc".into(), missing });
        assert_eq!(import(true).actions(), "Press A to try again, X to play without this moment, B to go back.");
        assert_eq!(import(false).actions(), "Press A to try again, B to go back.", "nothing is known to be gone: there is nothing to do without");
        let foreign = Notice::new("x").go(Go::ForeignSave { system: "gb".into(), name: "P".into(), path: "/p.gb".into() });
        assert_eq!(Notice { more: None, ..foreign }.actions(), "Press A to start, B to go back.");
        let foreign_more = Notice::new("x").go(Go::ForeignSave { system: "gb".into(), name: "P".into(), path: "/p.gb".into() }).more(more::SECOND_CARD);
        assert_eq!(foreign_more.actions(), "Press A to start, SELECT for more, B to go back.");
        // The update cards keep their own lines.
        assert_eq!(Notice::update_ready("1.0").go(Go::Time).actions(), crate::update_hint::actions(crate::device::android_profile()));
        for line in [n.actions(), ask.actions(), kept.actions(), import(true).actions(), import(false).actions(), MORE_HINT] {
            assert!(!line.contains('!') && !line.contains('—') && !line.contains('–'), "{line}");
        }
    }

    /// 0.9 (A2 + A7): every notice leads on from one table, by what it says: A to the page that puts it right where
    /// there is one, SELECT to the manual's page about it, whoever made the notice (`App::warn`, a notice that waited
    /// behind another, pocket-core's reason). The texts are the real ones the code writes. Red before: only the few
    /// callers that set `go`/`more` by hand led anywhere; "Could not save: is the SD card full?" and every other
    /// `warn` only closed, and a notice that waited behind another lost its way on.
    #[test]
    fn every_notice_leads_on_by_what_it_says() {
        let os = |text: &str| lead_for(text, false);
        // A where a page puts it right.
        assert_eq!(os(crate::storage_page::save_failed(false)), (Some(Go::Storage), more::NEARLY_FULL));
        assert_eq!(os("Some game files can't be read. Settings › Games › Game check says why."), (Some(Go::GameCheckAll), more::GAME_CHECK));
        assert_eq!(os("1 game file can't be read. Settings › Games › Game check says why."), (Some(Go::GameCheckAll), more::GAME_CHECK));
        assert_eq!(os(crate::card_health::READ_ONLY_NOTICE), (Some(Go::Web), more::CARD_CHECK));
        assert_eq!(os("Version 0.9.0 didn't start properly, so the last version that worked is back."), (Some(Go::Updates), more::SAFE_MODE));
        // Android: its Storage page has Hidden games only, and no Web companion or Updates page of this kind.
        assert_eq!(lead_for(crate::storage_page::save_failed(true), true).0, None);
        assert_eq!(lead_for(crate::card_health::READ_ONLY_NOTICE, true).0, None);
        // SELECT only: the manual's page about it.
        let name = "Pocket CD Demo";
        for (text, place) in [
            (crate::fallback::not_started_notice_on("psx", name, Some("PlayStation needs a BIOS file in roms/bios: scph5501.bin")), more::BIOS),
            (crate::fallback::not_started_notice_on("gba", name, None), more::START_FAILED),
            (crate::fallback::port_not_started_notice(name), more::START_FAILED),
            (crate::fallback::core_missing_here(name, "mgba"), more::START_FAILED),
            (crate::fallback::no_gpu_notice(name), more::START_FAILED),
            (crate::android_games::not_started(name), more::START_FAILED),
            ("EmulationStation opened last time because pocket-ui couldn't start.".to_string(), more::SAFE_MODE),
            ("Last restart D140AK: the device shut down unexpectedly on 2026-12-06 (version 0.9.0). Share this code when you report a problem or ask in chat.".to_string(), more::LAST_RESTART),
            (crate::frozen::SHARED.to_string(), more::CONTINUE),
            (crate::frozen::REFUSED.to_string(), more::CONTINUE),
            (crate::frozen::CHANGED.to_string(), more::CONTINUE),
            (crate::swap_note::saturn_without_bios("YabaSanshiro"), more::BIOS),
            ("Not synced with Pocket Two: pair again".to_string(), more::POCKET_SYNC),
            ("Two memory card versions: Zelda. Pick in Settings › Connections › Syncthing".to_string(), more::TWO_VERSIONS),
            ("Couldn't reach RomM · playing this Pocket's save".to_string(), more::ROMM),
            (crate::settings::DAMAGED_NOTE.to_string(), more::SETTINGS_RESET),
            (crate::tools::never_started("Demo", 0, false, false).unwrap(), more::TOOLS),
            #[cfg(not(feature = "brick"))]
            (crate::moonlight::never_started(0, false, false).unwrap().to_string(), more::STREAM),
            (crate::stale_controls::reset_line("saturn"), more::CONTROLS),
            (crate::save_trouble::START_FAILED.to_string(), more::START_FAILED),
            (crate::emu_choice_page::UNAVAILABLE_NOTICE.to_string(), more::EMULATOR),
            (crate::document_check::app_missing("ps2").unwrap().to_string(), more::EMULATOR),
            (crate::android_handheld::AZAHAR_SETUP.to_string(), more::START_FAILED),
            (crate::covers::custom::Refused::TooBig.message().to_string(), more::ARTWORK),
            ("No games here yet. Add a game first".to_string(), more::ADD_GAMES),
            ("Could not finish restoring an older save. Check the SD card before starting.".to_string(), more::SAVES),
            ("The emulator choice couldn't be saved on the card. Nothing was changed.".to_string(), more::SAVES),
            (crate::settings::RETIRED_LOOK_NOTE.to_string(), more::LOOK),
        ] {
            assert_eq!(os(&text), (None, place), "{text}");
        }
        // Notice::new takes the table's way, and a caller's own `go`/`more` still win (`start_failed::lead_on`).
        let n = Notice::new(crate::storage_page::save_failed(false));
        if !crate::device::android_profile() {
            assert_eq!((n.leads_to(), n.more_at()), (Some(&Go::Storage), Some(more::NEARLY_FULL)));
        }
        assert_eq!(Notice::new("x").more(more::CLOCK).more_at(), Some(more::CLOCK));
        assert_eq!(Notice::new("x").go(Go::Time).leads_to(), Some(&Go::Time));
        // A name in the message never steers it.
        assert_eq!(os("Not synced with BIOS Pocket: pair again"), (None, more::POCKET_SYNC));
        assert_eq!(os("3 saves not synced with Pocket Two"), (None, more::POCKET_SYNC));
        assert_eq!(os("Two save versions: Not Synced With Demo. Open the game's card to choose"), (None, more::TWO_VERSIONS));
        assert_eq!(os("Two memory card versions: BIOS Agent. Pick in Settings › Connections › Syncthing"), (None, more::TWO_VERSIONS));
        assert_eq!(os("BIOS Agent didn't start. Its emulator crashed while loading the game."), (None, more::START_FAILED));
        assert_eq!(os("See Settings › Games › Game check"), (Some(Go::GameCheckAll), more::GAME_CHECK));
        // A message without a specific topic still tells the player how to report it.
        assert_eq!(os("Something nobody wrote a rule for."), (None, more::TROUBLE));
        assert_eq!(Notice::new("Something nobody wrote a rule for.").more_at(), Some("troubleshooting#report-a-problem"));
    }

    /// 0.9 (A2 + A7): the notice's own hint bar names what its keys do, A where it leads ("Check closely" for Game
    /// check), SELECT "More about this", B away; the keys are the same everywhere, whatever the notice says. Red before:
    /// no notice had a bar (the page's gave way and nothing stood in its place).
    /// On a card that turned read-only, "A Copy saves" read like a copy on the card itself (beside
    /// "Back up saves"), while A opens the web companion, whose Saves tab downloads them to a computer. A names where
    /// they go, as its last line does ("Press A to copy saves to a computer").
    #[test]
    fn copying_saves_off_says_where_they_go() {
        assert!(Go::Web.label().contains("computer"), "{}", Go::Web.label());
        assert!(Go::Web.actions(false).contains("to a computer"), "{}", Go::Web.actions(false));
    }

    #[test]
    fn a_notice_has_its_own_keys() {
        let check = Go::GameCheck { rom: "/roms/psx/Game.cue".into(), system: "psx".into(), name: "Game".into() };
        let n = Notice { go: Some(check), more: Some(more::START_FAILED), ..Notice::new("Game didn't start.") };
        assert_eq!(n.keys(), [("A", CHECK_CLOSELY), ("SELECT", MORE_ABOUT_THIS), ("B", CLOSE)]);
        let plain = Notice { go: None, more: None, ..Notice::new("x") };
        assert_eq!(plain.keys(), [("B", CLOSE)]);
        let ask = Notice { go: Some(Go::ClockFirst { system: "gbc".into(), name: "P".into(), path: "/p.gbc".into() }), more: Some(more::GAME_CLOCK), ..Notice::new("x") };
        assert_eq!(ask.keys(), [("A", "Set the clock"), ("SELECT", MORE_ABOUT_THIS), ("B", PLAY_ANYWAY)]);
        let kept = Notice { go: Some(Go::Unprotected { system: "gbc".into(), name: "P".into(), path: "/p.gbc".into() }), more: Some(more::UNPROTECTED), ..Notice::new("x") };
        assert_eq!(kept.keys(), [("A", TRY_AGAIN), ("X", WITHOUT_CONTINUE), ("SELECT", MORE_ABOUT_THIS), ("B", BACK)]);
        let import = |missing| Notice { go: Some(Go::Import { system: "gbc".into(), name: "P".into(), path: "/p.gbc".into(), missing }), more: None, ..Notice::new("x") };
        assert_eq!(import(true).keys(), [("A", TRY_AGAIN), ("X", WITHOUT_MOMENT), ("B", BACK)]);
        assert_eq!(import(false).keys(), [("A", TRY_AGAIN), ("B", BACK)]);
        let foreign = Notice { go: Some(Go::ForeignSave { system: "gb".into(), name: "P".into(), path: "/p.gb".into() }), more: Some(more::SECOND_CARD), ..Notice::new("x") };
        assert_eq!(foreign.keys(), [("A", START_GAME), ("SELECT", MORE_ABOUT_THIS), ("B", CLOSE)]);
        assert_eq!(Notice::card_update("1.0").keys(), [("A", "Install"), ("B", CLOSE)]);
        assert_eq!(Notice::update_progress("x", true).keys(), [("B", "Cancel")]);
        // Every A word is short enough for a hint, and no word of the bar is a sentence.
        for go in [Go::GameCheckAll, Go::Time, Go::Storage, Go::Backup, Go::Updates, Go::Web] {
            assert!(go.label().split_whitespace().count() <= 4 && !go.label().ends_with('.'), "{}", go.label());
        }
    }

    #[test]
    fn file_source_rule_notice_files() {
        let d = crate::testutil::TestDir::new("notice-file-rule");
        let file = d.join("core.error");
        for (label, bytes) in crate::file_faults::faults(b"The game needs a BIOS file.") {
            let _ = std::fs::remove_file(&file);
            if let Some(bytes) = bytes { std::fs::write(&file, bytes).unwrap(); }
            let notice = Notice::take_from(&file);
            if label == "valid" {
                let n = notice.as_ref().unwrap();
                assert_eq!(n.text(), "The game needs a BIOS file.");
                assert!(n.report, "pocket-core error keeps its report hint");
            }
            if let Some(notice) = notice { assert!(!notice.text().trim().is_empty(), "{label}: blank notice"); }
        }
        std::fs::write(&file, crate::fallback::NO_GPU_DIAGNOSTIC).unwrap();
        let reworded = Notice::take_from(&file).unwrap().reworded(crate::fallback::no_gpu_notice("Mario Kart 64"));
        assert!(reworded.report, "reworded hosted notice retains the report hint");
        assert!(reworded.text().contains("graphics driver"), "{}", reworded.text());
    }

    /// Brick device check 02.12.2026: the missing-BIOS notice said "To report it, hold SELECT + START…" as if pocket-ui
    /// had failed. The report line belongs to unexpected failures only. Missed before: the file test above only checked
    /// that the hint is kept. Every BIOS message pocket-core writes (`hostsys`'s and the Brick's) goes without it.
    #[test]
    fn a_missing_bios_notice_has_no_report_line() {
        let d = crate::testutil::TestDir::new("notice-bios-report");
        let file = d.join("core.error");
        let dir = d.join("bios");
        std::fs::create_dir_all(&dir).unwrap();
        let mut messages: Vec<String> = ["segacd", "psx", "neogeo", "pcenginecd", "saturn"]
            .iter()
            .filter_map(|s| crate::hostsys::find(s).and_then(|h| h.missing_bios(&dir)))
            .collect();
        messages.push("PC Engine CD needs a BIOS file in Roms/bios: syscard3.pce".into());
        assert!(messages.len() >= 3, "{messages:?}");
        for m in &messages {
            std::fs::write(&file, m).unwrap();
            let n = Notice::take_from(&file).unwrap();
            assert!(!n.report, "no report line under: {m}");
        }
        std::fs::write(&file, "The core could not load the game.").unwrap();
        assert!(Notice::take_from(&file).unwrap().report, "an unexpected failure keeps it");
    }
}
