//! The "Runs on" page: which emulator plays a game or a console, and the RetroArch settings of the games RetroArch
//! plays (`emu_choice`). Opened with START on a game's card or a console page, and from the pause menu (Options).
//!
//! It works like the pause menu's Options: the rows show what is in use, Left/Right change them, and nothing is kept
//! until "Save changes" (for this console, for this game, or back to the defaults). Saving gives the App the
//! system.cfg edits to write (`Action::Save`); the page updates itself from them. Painting is in the binary
//! (`app_emu_choice.rs`); nothing here touches a file, so every path is a plain test.

use std::collections::HashMap;

use crate::emu_choice::{self, Cfg, Ctx, EsEmulator, From, Kind, Level, Runner, RA_SETTINGS};
use crate::pad::Button;

/// What the page is about, gathered by the App when it opens.
#[derive(Clone, Debug, Default)]
pub struct Subject {
    /// ROCKNIX's system id ("gba") and its full name.
    pub system: String,
    pub system_name: String,
    /// The game: its name and its file name. None: the console as a whole.
    pub game: Option<(String, String)>,
    pub emulators: Vec<EsEmulator>,
    /// `emu_choice::Ctx` for the console (pocket-core's core, what stands in for the default).
    pub pocket_core: Option<String>,
    pub pocket_cores: &'static [&'static str],
    pub default_override: Option<(String, String)>,
    /// The console's other games and the console as a whole: a save here must not leave one of them without its emulator
    /// (`EmuChoicePage::lost_by_others`). Empty where everything the console can start with is installed, and on Android.
    pub others: Vec<OtherStart>,
    /// pocket-core takes the game's file; pocket-core couldn't start it before (`fallback.json`).
    pub file_ok: bool,
    pub fell_back: bool,
    /// Android's handheld view: the page speaks of the phone's ways (our player, apps) instead of ROCKNIX's emulators.
    pub phone: Option<PhoneSubject>,
}

/// What another game of the console starts with where nobody chose. It can differ from the page's game: a Game Boy Advance
/// game with mGBA's moment starts with mGBA, a new one with gpSP (`h700_gba::default_core`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OtherStart {
    /// The game's file name. None: the console as a whole.
    pub file: Option<String>,
    pub pocket_core: Option<String>,
    pub file_ok: bool,
    pub fell_back: bool,
}

/// Runs on's value where nothing plays the console, the words of Settings › Games › Emulators.
pub const NO_EMULATOR: &str = "No emulator yet";
/// Its line on a Linux handheld.
const NO_EMULATOR_LINE: &str = "No emulator on this handheld plays this console yet.";

/// What the page needs to know about a phone (`play_route`, `app_runs_on_android`).
#[derive(Clone, Debug, Default)]
pub struct PhoneSubject {
    /// The emulator apps that take the system: package and the name the phone shows.
    pub labels: Vec<(String, String)>,
    /// pocket-ui's own player for the system: its core, whether it is on the phone, what the download is. None where the
    /// own player has no core for the system (PS2, Xbox, Wii U).
    pub own: Option<OwnCore>,
    /// Optional download cores (`azahar`, `dolphin`): installed standalone apps stay the default until the player chooses
    /// our core (`play_route::app_first`).
    pub app_first: bool,
    /// Dual-screen Android handheld: current `Play on` value (Top screen / Lower screen), `None` on single-screen
    /// devices or Linux. Hidden for dual-screen split systems (`second_display::is_split_system`).
    pub play_on: Option<crate::second_display::PlayOn>,
}

/// The Download row's line while this version has no download channel: an emulator app on the phone that takes the system is named,
/// with where to choose it; without one the page says plainly that the system can't be played here. Never "an emulator app can
/// play it" on a phone that has none (Odin 2 Mini 13.11.: N64, PSP, DS and Dreamcast said so with no app installed).
pub fn closed_line(labels: &[(String, String)]) -> String {
    match labels.first() {
        Some((_, app)) => format!("This version of pocket-ui can't download this system. {app} on this device plays it: choose it under Runs on."),
        None => "This version of pocket-ui can't play this system, and no emulator app on this device plays it.".to_string(),
    }
}

/// The notice when a game's saved way is our player with a core this version can't get (`Phone::unreachable_choice`).
pub const UNAVAILABLE_NOTICE: &str = "This game's saved way can't play here in this version. Choose another one under Runs on.";

/// Runs on's line for a choice of our own player that this version can't keep (a saved `own:azahar` / `own:dolphin`
/// whose core is neither on the phone nor offered): the way back, never a dead Download row.
pub fn unavailable_line(labels: &[(String, String)]) -> String {
    match labels.first() {
        Some((_, app)) => format!("pocket-ui's own player can't play this system in this version. Press Left to choose {app} or the default, then Save changes."),
        None => "pocket-ui's own player can't play this system in this version, and no emulator app on this device plays it. Install one, then choose it here.".to_string(),
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnCore {
    pub core: String,
    /// The core as the download channel names it ("PSP"), and its size in bytes.
    pub name: String,
    pub size: u64,
    pub present: bool,
    /// The channel has an address and offers this core. Without it a core that isn't on the phone is no choice at all:
    /// the page offers neither it nor a Download row (`EmuChoicePage::own_unavailable`).
    pub channel_open: bool,
}

/// How the Download row stands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Download {
    #[default]
    Idle,
    /// Running: the line it shows ("Downloading · 4.1 MB / 18.6 MB").
    Busy(String),
    /// It ended without the core: why, in a sentence.
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Row {
    RunsOn,
    /// Android: adds our player's core for this system; only while our player is the way and its core is not there.
    Download,
    /// Dual-screen Android handheld: play single-screen games on the top or lower display (`second_display::PlayOn`).
    PlayOn,
    /// An entry of `RA_SETTINGS`.
    Ra(usize),
    /// The pause menu of a RetroArch game: its HOME shortcuts (`shortcut_list`), a page of the App's.
    Shortcuts,
    Save,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SaveChoice {
    Console,
    Game,
    Defaults,
    /// B with a change not saved: leave the page and keep what was saved before (`EmuChoicePage::closing`).
    Discard,
}

impl SaveChoice {
    pub fn label(self) -> &'static str {
        match self {
            SaveChoice::Console => "For this console",
            SaveChoice::Game => "For this game",
            SaveChoice::Defaults => "Restore defaults",
            SaveChoice::Discard => "Leave unchanged",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mode {
    List,
    /// "Save changes" is open, on this choice.
    Save {
        sel: usize,
    },
}

/// What a press asks the App to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Nothing,
    Close,
    /// Android: fetch this core (the Download row).
    Download { core: String },
    /// Write these to system.cfg (None removes the key); `clear_fallback`: pocket-core was chosen for a game it
    /// couldn't start before, so it gets another try (`fallback.json`).
    Save {
        edits: Vec<(String, Option<String>)>,
        clear_fallback: bool,
    },
    /// Open the list of the game's HOME shortcuts (the Shortcuts row).
    Shortcuts,
    /// "Save changes" would have left games with an emulator that isn't here (`EmuChoicePage::unplayable`): nothing
    /// changed, the page's note says why.
    Refused,
}

/// `EmuChoicePage::mark`: the selection, the mode, the runner, `Play on`, and the RetroArch values.
pub type Mark = (usize, Mode, String, crate::second_display::PlayOn, Vec<(&'static str, String)>);

pub struct EmuChoicePage {
    pub subject: Subject,
    /// system.cfg as it is now (the page's own copy, kept up to date with its saves), and as ROCKNIX ships it.
    cfg: Cfg,
    shipped: Cfg,
    /// What can be picked, and whether it is installed.
    choices: Vec<(Runner, bool)>,
    /// What isn't installed among what only the other games can start with (`Subject::others`).
    absent: Vec<Runner>,
    /// What runs when nothing is chosen at this page's level (`default_runner`): first in the list, as "Default (…)".
    default: Runner,
    /// The values on screen.
    pub runner: Runner,
    pub ra: HashMap<&'static str, String>,
    /// Dual-screen Android `Play on` value on screen and its last saved value.
    pub play_on: crate::second_display::PlayOn,
    play_on_saved: crate::second_display::PlayOn,
    pending_play_on_save: Option<(SaveChoice, crate::second_display::PlayOn)>,
    pub sel: usize,
    pub mode: Mode,
    /// Shown after a save ("Saved for this game.").
    pub note: Option<String>,
    /// Android: the Download row's state.
    pub download: Download,
    /// The Shortcuts row: the pause menu of a running RetroArch game (`app_shortcut_list`).
    pub shortcuts: bool,
    /// B was pressed with a change not saved yet: the save choices are open with "Leave unchanged" among them, any of them
    /// (and B again, as Leave unchanged) leaves the page (RG556 walk 03.12.2026: B dropped the pick without a word, the game started in the old app).
    pub closing: bool,
}

impl EmuChoicePage {
    /// `installed`: whether ROCKNIX can start a pair here (`emu_choice::installed` with the real file system).
    pub fn new(subject: Subject, cfg: Cfg, shipped: Cfg, installed: impl Fn(&Runner) -> bool) -> EmuChoicePage {
        let initial_play_on = subject.phone.as_ref().and_then(|p| p.play_on).unwrap_or_default();
        let mut page = EmuChoicePage {
            subject,
            cfg,
            shipped,
            choices: Vec::new(),
            absent: Vec::new(),
            default: Runner::default(),
            runner: Runner::default(),
            ra: HashMap::new(),
            play_on: initial_play_on,
            play_on_saved: initial_play_on,
            pending_play_on_save: None,
            sel: 0,
            mode: Mode::List,
            note: None,
            download: Download::Idle,
            shortcuts: false,
            closing: false,
        };
        // A phone's own core that is neither on it nor offered (an optional download core while this version has no
        // download channel) is never a choice: only a saved choice still shows it, with the way back (`own_unavailable`).
        let own_gone = page.own_unavailable();
        page.choices = emu_choice::choices(&page.ctx(page.subject.fell_back))
            .into_iter()
            .map(|r| {
                let ok = installed(&r) && !(own_gone && r.is_pocket_core());
                (r, ok)
            })
            .collect();
        let others = std::mem::take(&mut page.subject.others);
        page.set_others(others, installed);
        page.reload();
        page
    }

    /// The console's other games as they are now (`Subject::others`), at the start and again before a save. `installed` as in
    /// [`Self::new`].
    pub fn set_others(&mut self, others: Vec<OtherStart>, installed: impl Fn(&Runner) -> bool) {
        self.subject.others = others;
        self.keep_distinct_others();
        let mut absent = Vec::new();
        for o in &self.subject.others {
            for r in emu_choice::choices(&Ctx { file_ok: true, ..self.ctx_of(o) }) {
                if !absent.contains(&r) && !self.choices.iter().any(|(c, _)| *c == r) && !installed(&r) {
                    absent.push(r);
                }
            }
        }
        self.absent = absent;
    }

    /// One of the other games stands for all that start alike; one with lines of its own in system.cfg stays itself.
    fn keep_distinct_others(&mut self) {
        let mut others = std::mem::take(&mut self.subject.others);
        let mut seen = Vec::new();
        others.retain(|o| {
            let Some(file) = o.file.as_deref() else { return true };
            let sys = self.subject.system.as_str();
            if self.file() == Some(file) {
                return false;
            }
            if ["emulator", "core"].iter().any(|n| self.cfg.get(&emu_choice::key(sys, Some(file), Level::Game, n)).is_some()) {
                return true;
            }
            let alike = (o.pocket_core.clone(), o.file_ok, o.fell_back, emu_choice::game_default(&self.ctx_of(o), file));
            let new = !seen.contains(&alike);
            if new {
                seen.push(alike);
            }
            new
        });
        self.subject.others = others;
    }

    fn ctx_of<'a>(&'a self, o: &'a OtherStart) -> Ctx<'a> {
        Ctx { pocket_core: o.pocket_core.as_deref(), file_ok: o.file_ok, fell_back: o.fell_back, ..self.ctx(false) }
    }

    fn ctx(&self, fell_back: bool) -> Ctx<'_> {
        let s = &self.subject;
        Ctx {
            system: &s.system,
            emulators: &s.emulators,
            pocket_core: s.pocket_core.as_deref(),
            pocket_cores: s.pocket_cores,
            file_ok: s.file_ok,
            fell_back,
            default_override: s.default_override.as_ref().map(|(e, c)| (e.as_str(), c.as_str())),
            rocknix_first: s.phone.as_ref().map_or_else(|| crate::hostsys::rocknix_first(&s.system), |p| p.app_first),
        }
    }

    fn file(&self) -> Option<&str> {
        self.subject.game.as_ref().map(|(_, f)| f.as_str())
    }

    /// The values in use, from system.cfg.
    fn in_use(&self) -> (Runner, HashMap<&'static str, String>) {
        let (sys, file) = (self.subject.system.as_str(), self.file());
        let ra = RA_SETTINGS
            .iter()
            .map(|s| (s.key, emu_choice::effective_value(&self.cfg, sys, file, s)))
            .collect();
        (self.resolved().runner, ra)
    }

    /// A save that didn't reach the file (the Brick's late write error): the page stands on what the file says again, so
    /// the next Save changes writes the choice instead of finding it already there.
    /// A change made after that save and not saved yet stays on the page.
    pub fn restore(&mut self, cfg: Cfg) {
        let draft = self.unsaved().then(|| (self.runner.clone(), self.ra.clone()));
        self.cfg = cfg;
        self.reload();
        if let Some((runner, ra)) = draft {
            (self.runner, self.ra) = (runner, ra);
        }
    }

    fn reload(&mut self) {
        (self.runner, self.ra) = self.in_use();
        self.default = self.default_runner();
    }

    /// What the game starts with without a choice of its own (the console's choice, else the default), or the console
    /// without one (pocket-core where it hosts the system, else ROCKNIX's default). Picking it and saving removes the
    /// level's emulator lines, so a player can always go back to the default (`edits`). A game pocket-core couldn't
    /// start counts with pocket-core: choosing it gives pocket-core another try.
    fn default_runner(&self) -> Runner {
        let (sys, file) = (self.subject.system.as_str(), self.file());
        let level = if file.is_some() { Level::Game } else { Level::Console };
        let mut cfg = self.cfg.clone();
        cfg.apply(&[(emu_choice::key(sys, file, level, "emulator"), None), (emu_choice::key(sys, file, level, "core"), None)]);
        emu_choice::resolve(&self.ctx(false), &cfg, file).runner
    }

    /// What the game (or the console) starts with now.
    pub fn resolved(&self) -> emu_choice::Resolved {
        emu_choice::resolve(&self.ctx(self.subject.fell_back), &self.cfg, self.file())
    }

    /// The rows top to bottom: the RetroArch settings only while RetroArch is chosen.
    pub fn rows(&self) -> Vec<Row> {
        let mut v = vec![Row::RunsOn];
        if self.download_offered() {
            v.push(Row::Download);
        }
        if self.play_on_offered() {
            v.push(Row::PlayOn);
        }
        if self.runner.kind() == Kind::RetroArch {
            v.extend(
                RA_SETTINGS
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| s.applies(&self.subject.system))
                    .map(|(i, _)| Row::Ra(i)),
            );
        }
        if self.shortcuts {
            v.push(Row::Shortcuts);
        }
        v.push(Row::Save);
        v
    }

    /// Dual-screen Android handheld: `Play on` shows for single-screen systems/cores only (hidden on Linux,
    /// single-screen Android, DS, 3DS, and GBA on GBA DS).
    pub fn play_on_offered(&self) -> bool {
        let Some(phone) = &self.subject.phone else { return false };
        if phone.play_on.is_none() {
            return false;
        }
        let core = (!self.runner.core.is_empty()).then_some(self.runner.core.as_str());
        !crate::second_display::is_split_system(&self.subject.system, core)
    }

    /// Pending `Play on` write emitted alongside `Action::Save`, taken once by the App.
    pub fn take_play_on_save(&mut self) -> Option<(SaveChoice, crate::second_display::PlayOn)> {
        self.pending_play_on_save.take()
    }

    /// Synchronises `Play on` with the real persisted value after the host writes it; surfaces write failures instead of
    /// keeping a stale optimistic value.
    pub fn sync_play_on(&mut self, stored: crate::second_display::PlayOn, write_ok: bool) {
        self.play_on = stored;
        self.play_on_saved = stored;
        if let Some(phone) = self.subject.phone.as_mut() {
            if phone.play_on.is_some() {
                phone.play_on = Some(stored);
            }
        }
        if !write_ok {
            self.note = Some("Couldn't save the screen choice.".to_string());
            self.closing = false;
        }
    }

    /// Android: our player is what plays now, its core is not on the phone and the download channel offers it: the page
    /// says so in a row of its own. Without an offer there is no row at all, only Runs on's way back (`own_unavailable`).
    pub fn download_offered(&self) -> bool {
        self.runner.is_pocket_core() && self.subject.phone.as_ref().and_then(|p| p.own.as_ref()).is_some_and(|o| !o.present && o.channel_open)
    }

    /// Android: our player's core for this system is neither on the phone nor offered by an open download channel
    /// (Azahar or Dolphin while this version ships no download address). Our player is then no choice on this page.
    pub fn own_unavailable(&self) -> bool {
        self.subject.phone.as_ref().and_then(|p| p.own.as_ref()).is_some_and(|o| !o.present && !o.channel_open)
    }

    pub fn row(&self) -> Row {
        let rows = self.rows();
        rows[self.sel.min(rows.len() - 1)]
    }

    pub fn save_choices(&self) -> Vec<SaveChoice> {
        // Leaving with a change: keep it for the console (or the game), or leave it.
        if self.closing {
            return if self.subject.game.is_some() {
                vec![SaveChoice::Console, SaveChoice::Game, SaveChoice::Discard]
            } else {
                vec![SaveChoice::Console, SaveChoice::Discard]
            };
        }
        if self.subject.game.is_some() {
            vec![SaveChoice::Console, SaveChoice::Game, SaveChoice::Defaults]
        } else {
            vec![SaveChoice::Console, SaveChoice::Defaults]
        }
    }

    pub fn label(&self, row: Row) -> &'static str {
        match row {
            Row::RunsOn => "Runs on",
            Row::Download => "Download",
            Row::PlayOn => "Play on",
            Row::Ra(i) => RA_SETTINGS[i].name,
            Row::Shortcuts => crate::shortcut_list::TITLE,
            Row::Save => "Save changes",
        }
    }

    pub fn runner_label(&self, r: &Runner) -> String {
        if let Some(phone) = &self.subject.phone {
            return match phone.labels.iter().find(|(package, _)| *package == r.emulator) {
                // Consoles with named built-in cores (DS, PlayStation with SwanStation, Game Boys with arqGBA / GBA DS, optional Azahar / Dolphin): each says its name.
                _ if r.is_pocket_core() && !r.core.is_empty() && (self.subject.system=="nds" || !self.subject.pocket_cores.is_empty()) => format!("pocket-ui · {}",emu_choice::core_label(&r.core)),
                _ if r.is_pocket_core() => "pocket-ui player".to_string(),
                Some((_, name)) => name.clone(),
                None => emu_choice::emulator_label(&r.emulator),
            };
        }
        emu_choice::label(r, &self.subject.emulators)
    }

    /// Whether the emulator on show can start here; one the console's list doesn't name counts as there.
    fn runner_installed(&self) -> bool {
        self.installed(&self.runner)
    }

    fn installed(&self, runner: &Runner) -> bool {
        self.choices.iter().find(|(r, _)| r == runner).map_or_else(|| !self.absent.contains(runner), |(_, ok)| *ok)
    }

    /// `next` would take a start that works away, or is a choice made at `level` for something that isn't here.
    fn lost(&self, now: &emu_choice::Resolved, next: &emu_choice::Resolved, level: From) -> bool {
        let named = |r: &Runner| !r.emulator.is_empty();
        next.runner != now.runner
            && named(&next.runner)
            && !self.installed(&next.runner)
            && ((named(&now.runner) && self.installed(&now.runner)) || next.from == level)
    }

    /// The emulator that isn't here and that another game of the console would be left with under `after`: each with its
    /// own default, which the page's game need not share.
    fn lost_by_others(&self, after: &Cfg) -> Option<Runner> {
        self.subject.others.iter().find_map(|o| {
            let (ctx, file) = (self.ctx_of(o), o.file.as_deref());
            let next = emu_choice::resolve(&ctx, after, file);
            self.lost(&emu_choice::resolve(&ctx, &self.cfg, file), &next, From::Console).then_some(next.runner)
        })
    }

    /// The emulator that isn't here and that `edits` would give to games that don't start with it now: the page's game
    /// (or console) losing one that works, or the console's other games getting one from this game. What was saved
    /// before its emulator went stays as it is, and saving it again where it already stands is no change.
    /// Android has a way of its own for this (`own_unavailable`).
    fn unplayable(&self, edits: &[(String, Option<String>)], clear_fallback: bool) -> Option<Runner> {
        if self.subject.phone.is_some() {
            return None;
        }
        let mut after = self.cfg.clone();
        after.apply(edits);
        let (now, next) = (self.resolved(), emu_choice::resolve(&self.ctx(self.subject.fell_back && !clear_fallback), &after, self.file()));
        // Another game of the console without a choice of its own: a file its emulator takes, no failed start.
        let others = Ctx { file_ok: true, ..self.ctx(false) };
        let (now_others, next_others) = (emu_choice::resolve(&others, &self.cfg, None), emu_choice::resolve(&others, &after, None));
        [(now, next, From::Game), (now_others, next_others, From::Console)]
            .into_iter()
            .find(|(now, next, level)| self.lost(now, next, *level))
            .map(|(_, next, _)| next.runner)
            .or_else(|| self.lost_by_others(&after))
    }

    pub fn value(&self, row: Row) -> String {
        match row {
            // Nothing plays it (Android without an app for it, a console without an emulator): as the Emulators list says it,
            // never "Default ()".
            // On Android a system only an app plays names that app, as the shelf card and the console page do.
            Row::RunsOn if self.runner.emulator.is_empty() => {
                self.subject.phone.as_ref().and_then(|_| crate::consoles::app_missing(&self.subject.system)).unwrap_or_else(|| NO_EMULATOR.to_string())
            }
            // The default can be missing too (the console's choice, or a core that isn't in the card's package). Its core's
            // name alone: with the emulator's in front, a small screen would cut off the end, which is what matters here.
            Row::RunsOn if self.runner == self.default && self.subject.phone.is_none() && !self.runner_installed() => {
                let label = self.runner_label(&self.runner);
                format!("Default ({} (not installed))", label.rsplit(" · ").next().unwrap_or(&label))
            }
            Row::RunsOn if self.runner == self.default => format!("Default ({})", self.runner_label(&self.runner)),
            // A choice saved before what plays it went: said in the row itself, not only in its explanation.
            Row::RunsOn if self.subject.phone.is_none() && !self.runner_installed() => format!("{} (not installed)", self.runner_label(&self.runner)),
            Row::RunsOn => self.runner_label(&self.runner),
            Row::Ra(i) => {
                let s = &RA_SETTINGS[i];
                s.value_label(self.ra.get(s.key).map_or(s.unset, String::as_str))
            }
            Row::Download => self.download_value(),
            Row::PlayOn => self.play_on.label().to_string(),
            Row::Shortcuts | Row::Save => ">".to_string(),
        }
    }

    fn download_value(&self) -> String {
        let Some(own) = self.subject.phone.as_ref().and_then(|p| p.own.as_ref()) else { return String::new() };
        match &self.download {
            Download::Busy(line) => line.clone(),
            Download::Failed(why) => why.clone(),
            Download::Idle if !own.channel_open => "Not available here".to_string(),
            Download::Idle => format!("{} · {:.1} MB", own.name, own.size as f64 / 1_000_000.0),
        }
    }

    /// The selected row's explanation, and what its value means.
    pub fn describe(&self, row: Row) -> [String; 2] {
        match row {
            Row::RunsOn if self.subject.phone.is_some() => {
                let what = match self.subject.game {
                    Some(_) => "Which way plays this game: pocket-ui's own player or another emulator app on this device.",
                    None => "Which way plays this console's games: pocket-ui's own player or another emulator app on this device.",
                }
                .to_string();
                let choice = if self.runner.emulator.is_empty() {
                    return [what, closed_line(&self.subject.phone.as_ref().map_or(&[][..], |p| &p.labels[..]))];
                } else if self.runner.is_pocket_core() {
                    if self.own_unavailable() {
                        return [what, unavailable_line(self.subject.phone.as_ref().map_or(&[][..], |p| &p.labels[..]))];
                    } else if self.download_offered() {
                        "This system is not installed yet. Choose Download now to add it on Wi-Fi."
                    } else if self.runner.core == crate::armgba::GBA_DS_CORE {
                        return [what, emu_choice::note(&self.runner, &self.subject.system)];
                    } else {
                        "pocket-ui's own player: Continue where you left off, Save & quit and the shelf's start and end."
                    }
                } else {
                    "Another app starts the game and brings you back here. Continue and the pause menu are then that app's own."
                };
                [what, choice.to_string()]
            }
            Row::Download => {
                let open = self.subject.phone.as_ref().and_then(|p| p.own.as_ref()).is_some_and(|o| o.channel_open);
                [
                    "Adds this system to pocket-ui's own player. It downloads on unmetered Wi-Fi.".to_string(),
                    if open { "This system is not installed yet. Choose Download now to add it on Wi-Fi.".to_string() } else { closed_line(self.subject.phone.as_ref().map_or(&[][..], |p| &p.labels[..])) },
                ]
            }
            Row::PlayOn => {
                let what = match self.subject.game {
                    Some(_) => "Which display plays this game on a dual-screen handheld.",
                    None => "Which display plays this console's games on a dual-screen handheld.",
                };
                let choice = match self.play_on {
                    crate::second_display::PlayOn::Top => crate::option_table::PLAY_ON_TOP,
                    crate::second_display::PlayOn::Lower => crate::option_table::PLAY_ON_LOWER,
                };
                [what.to_string(), choice.to_string()]
            }
            Row::RunsOn => {
                let what = match self.subject.game {
                    Some(_) => "Which emulator plays this game. Save states don't carry over to another one.",
                    None => "Which emulator plays this console's games. Save states don't carry over to another one.",
                }
                .to_string();
                if self.runner.emulator.is_empty() {
                    return [what, NO_EMULATOR_LINE.to_string()];
                }
                let installed = self.runner_installed();
                let mut choice = emu_choice::note(&self.runner, &self.subject.system);
                if !installed {
                    choice = format!("Not installed on this Pocket, so it can't start. {choice}");
                }
                [what, choice]
            }
            Row::Ra(i) => {
                let s = &RA_SETTINGS[i];
                let mut what = s.desc.to_string();
                if s.key == "shaderset" && emu_choice::shader_presets().is_empty() {
                    what.push_str(" No presets found yet.");
                }
                [what, "RetroArch reads it the next time the game starts.".to_string()]
            }
            Row::Shortcuts => [crate::shortcut_list::ROW_DESC.to_string(), String::new()],
            Row::Save => ["Keeps these choices for this console or this game.".to_string(), self.level_line()],
        }
    }

    /// Which settings are in use, as the pause menu's Options says it.
    pub fn level_line(&self) -> String {
        let r = self.resolved();
        if r.from == From::Fallback {
            return format!(
                "pocket-core couldn't start this game before, so it runs with {}. Choose pocket-core and save to try again.",
                self.runner_label(&r.runner)
            );
        }
        match self.level() {
            Some(Level::Game) => "Using this game's settings.".to_string(),
            Some(Level::Console) => "Using this console's settings.".to_string(),
            None => "Using the defaults.".to_string(),
        }
    }

    /// The deepest level with a setting of the page's: the game's keys, else the console's (an emulator choice or a
    /// RetroArch value other than ROCKNIX's shipped one), else none.
    pub fn level(&self) -> Option<Level> {
        let sys = &self.subject.system;
        let names = || ["emulator", "core"].into_iter().chain(RA_SETTINGS.iter().map(|s| s.key));
        if let Some(f) = self.file() {
            if names().any(|n| self.cfg.get(&emu_choice::key(sys, Some(f), Level::Game, n)).is_some()) {
                return Some(Level::Game);
            }
        }
        let console = names().any(|n| {
            let k = emu_choice::key(sys, None, Level::Console, n);
            match n {
                "emulator" | "core" => self.cfg.get(&k).is_some(),
                _ => self.cfg.get(&k) != self.shipped.get(&k),
            }
        });
        console.then_some(Level::Console)
    }

    /// The line under the page while RetroArch is chosen: its shortcuts on this Pocket (pocket-core's, `ra_hotkeys`).
    pub fn footer(&self) -> Option<&'static str> {
        (self.runner.kind() == Kind::RetroArch).then_some("RetroArch's shortcuts: HOME + R1 save, HOME + L1 load, HOME + R2 fast-forward, hold HOME + L2 to rewind (with Rewind on).")
    }

    /// Changes on screen that aren't saved yet.
    pub fn unsaved(&self) -> bool {
        let (runner, ra) = self.in_use();
        runner != self.runner
            || (self.runner.kind() == Kind::RetroArch && ra != self.ra)
            || (self.play_on_offered() && self.play_on != self.play_on_saved)
    }

    /// The values Left/Right step through on a RetroArch row: its choices, the presets found on the Pocket for the
    /// shader, and the value in use when it is none of them (set in ES: kept, not lost).
    fn ra_values(&self, i: usize) -> Vec<String> {
        let s = &RA_SETTINGS[i];
        let mut v: Vec<String> = s.choices.iter().map(|c| c.value.to_string()).collect();
        if s.key == "shaderset" {
            v.extend(emu_choice::shader_presets().iter().cloned());
        }
        if let Some(now) = self.ra.get(s.key) {
            if !v.contains(now) {
                v.push(now.clone());
            }
        }
        v
    }

    /// Left/Right (and A) change `row`: Runs on only when there is another emulator to step to.
    pub fn changes(&self, row: Row) -> bool {
        match row {
            Row::RunsOn => self.runners().len() > 1,
            Row::Download | Row::Shortcuts => false,
            _ => true,
        }
    }

    /// The runners Left/Right step through: the default first, then the installed ones and the one in use.
    fn runners(&self) -> Vec<Runner> {
        let mut v = vec![self.default.clone()];
        v.extend(
            self.choices
                .iter()
                .filter(|(r, ok)| (*ok || *r == self.runner) && *r != self.default)
                .map(|(r, _)| r.clone()),
        );
        v
    }

    fn step(&mut self, row: Row, delta: i32) {
        let walk = |list: &[String], now: &str| -> Option<String> {
            let n = list.len() as i32;
            (n > 0).then(|| {
                let i = list.iter().position(|v| v == now).map_or(0, |i| i as i32);
                list[(i + delta).rem_euclid(n) as usize].clone()
            })
        };
        match row {
            // No wrap: Left always ends on "Default (…)", and never jumps from the first core to the last emulator.
            Row::RunsOn => {
                let list = self.runners();
                let i = list.iter().position(|r| *r == self.runner).map_or(0, |i| i as i32);
                self.runner = list[(i + delta).clamp(0, list.len() as i32 - 1) as usize].clone();
            }
            Row::Ra(i) => {
                let key = RA_SETTINGS[i].key;
                let now = self.ra.get(key).cloned().unwrap_or_default();
                if let Some(v) = walk(&self.ra_values(i), &now) {
                    self.ra.insert(key, v);
                }
            }
            Row::PlayOn => {
                if delta != 0 {
                    self.play_on = self.play_on.toggle();
                }
            }
            Row::Download | Row::Shortcuts | Row::Save => {}
        }
        self.note = None;
    }

    /// A button: `confirm`/`cancel` are the App's A and B.
    pub fn press(&mut self, b: Button, confirm: Button, cancel: Button) -> Action {
        match self.mode {
            Mode::List => {
                let n = self.rows().len();
                let row = self.row();
                match b {
                    Button::Up => self.sel = (self.sel + n - 1) % n,
                    Button::Down => self.sel = (self.sel + 1) % n,
                    Button::Left => self.step(row, -1),
                    Button::Right => self.step(row, 1),
                    b if b == confirm && row == Row::Save => self.mode = Mode::Save { sel: 0 },
                    b if b == confirm && row == Row::Download => return self.download_pressed(),
                    b if b == confirm && row == Row::Shortcuts => return Action::Shortcuts,
                    b if b == confirm => self.step(row, 1),
                    // A change not saved yet: B asks where it goes instead of dropping it without a word.
                    b if b == cancel && self.unsaved() => {
                        self.closing = true;
                        self.mode = Mode::Save { sel: 0 };
                    }
                    b if b == cancel => return Action::Close,
                    _ => {}
                }
                // Rows come and go with the runner; the selection stays on Runs on or Save changes.
                let rows = self.rows();
                if self.sel >= rows.len() {
                    self.sel = rows.len() - 1;
                }
                Action::Nothing
            }
            Mode::Save { sel } => {
                let choices = self.save_choices();
                let n = choices.len();
                match b {
                    Button::Up | Button::Left => self.mode = Mode::Save { sel: (sel + n - 1) % n },
                    Button::Down | Button::Right => self.mode = Mode::Save { sel: (sel + 1) % n },
                    // B on the question B asked: leave unchanged (the second B leaves; B never keeps a player on the page).
                    b if b == cancel && self.closing => {
                        self.mode = Mode::List;
                        self.closing = false;
                        return Action::Close;
                    }
                    b if b == cancel => self.mode = Mode::List,
                    b if b == confirm && choices[sel.min(n - 1)] == SaveChoice::Discard => {
                        self.mode = Mode::List;
                        self.closing = false;
                        return Action::Close;
                    }
                    b if b == confirm => {
                        let choice = choices[sel.min(n - 1)];
                        let (mut edits, clear_fallback, note) = self.edits(choice);
                        // Only what changes goes to the file: no line removed that isn't there, none rewritten as it is.
                        edits.retain(|(k, v)| self.cfg.get(k) != v.as_deref().filter(|v| !v.is_empty()));
                        // Before anything changes: the page's copy, the App's cache and the file follow from here.
                        if let Some(gone) = self.unplayable(&edits, clear_fallback) {
                            self.mode = Mode::List;
                            self.closing = false;
                            self.note = Some(format!("Not saved: {} isn't installed on this Pocket, so games couldn't start with it.", self.runner_label(&gone)));
                            return Action::Refused;
                        }
                        self.cfg.apply(&edits);
                        if clear_fallback {
                            self.subject.fell_back = false;
                        }
                        if self.play_on_offered() {
                            if choice == SaveChoice::Defaults {
                                self.pending_play_on_save = Some((SaveChoice::Defaults, crate::second_display::PlayOn::Top));
                                self.play_on = crate::second_display::PlayOn::Top;
                                self.play_on_saved = crate::second_display::PlayOn::Top;
                            } else if self.play_on != self.play_on_saved {
                                self.pending_play_on_save = Some((choice, self.play_on));
                                self.play_on_saved = self.play_on;
                            }
                        }
                        self.reload();
                        self.mode = Mode::List;
                        // What was missing before stays saved, but the games still don't start with it.
                        let gone = self.subject.phone.is_none() && !self.runner.emulator.is_empty() && !self.runner_installed();
                        self.note = Some(if gone {
                            format!("Saved, but {} isn't installed on this Pocket, so games can't start with it.", self.runner_label(&self.runner))
                        } else {
                            note
                        });
                        return Action::Save { edits, clear_fallback };
                    }
                    _ => {}
                }
                Action::Nothing
            }
        }
    }

    /// A on the Download row: the host fetches the core, unless it is already busy or the channel isn't open.
    fn download_pressed(&mut self) -> Action {
        let Some(own) = self.subject.phone.as_ref().and_then(|p| p.own.clone()) else { return Action::Nothing };
        if !own.channel_open || self.download_busy() {
            return Action::Nothing;
        }
        self.download = Download::Busy(String::new());
        self.note = None;
        Action::Download { core: own.core }
    }

    /// A on the Download row does something: the channel is open and no download runs.
    pub fn download_ready(&self) -> bool {
        self.subject.phone.as_ref().and_then(|p| p.own.as_ref()).is_some_and(|o| o.channel_open) && !self.download_busy()
    }

    pub fn download_busy(&self) -> bool {
        matches!(self.download, Download::Busy(_))
    }

    /// The host's word on the download: the core is on the phone now (the row goes, our player is ready), it failed, or
    /// how far it is.
    pub fn download_state(&mut self, state: Download, installed: Option<bool>) {
        if installed == Some(true) {
            if let Some(own) = self.subject.phone.as_mut().and_then(|p| p.own.as_mut()) {
                own.present = true;
            }
            for (_, ok) in &mut self.choices {
                *ok = true;
            }
            self.download = Download::Idle;
            self.note = Some("System installed. You can start your game now.".to_string());
            let rows = self.rows().len();
            self.sel = self.sel.min(rows - 1);
        } else {
            self.download = state;
        }
    }

    /// The system.cfg edits of a save, whether the game's fallback ends, and what the page says afterwards.
    pub fn edits(&self, choice: SaveChoice) -> (Vec<(String, Option<String>)>, bool, String) {
        let sys = self.subject.system.as_str();
        let file = self.file();
        let ra_shown = self.runner.kind() == Kind::RetroArch;
        let applicable = || RA_SETTINGS.iter().filter(|s| s.applies(sys));
        let set = |k: String, v: &str| (k, Some(v.to_string()));
        let del = |k: String| (k, None);
        let mut edits: Vec<(String, Option<String>)> = Vec::new();
        let game_keys = |edits: &mut Vec<(String, Option<String>)>| {
            if let Some(f) = file {
                for n in ["emulator", "core"].into_iter().chain(RA_SETTINGS.iter().map(|s| s.key)) {
                    let k = emu_choice::key(sys, Some(f), Level::Game, n);
                    if self.cfg.get(&k).is_some() {
                        edits.push(del(k));
                    }
                }
            }
        };
        let pocket_retry = self.runner.is_pocket_core() && self.subject.fell_back;
        match choice {
            SaveChoice::Console => {
                let (ek, ck) = (
                    emu_choice::key(sys, None, Level::Console, "emulator"),
                    emu_choice::key(sys, None, Level::Console, "core"),
                );
                // What this page shows when nobody chose: pocket-core for the console, ROCKNIX's default for a game
                // pocket-core doesn't take (a file type its core doesn't open). Saving that is no choice: the console's lines go, as ES's AUTO.
                let mut unchosen = self.cfg.clone();
                unchosen.apply(&[(ek.clone(), None), (ck.clone(), None)]);
                if let Some(f) = file {
                    unchosen.apply(&[
                        (emu_choice::key(sys, Some(f), Level::Game, "emulator"), None),
                        (emu_choice::key(sys, Some(f), Level::Game, "core"), None),
                    ]);
                }
                let auto = emu_choice::resolve(&self.ctx(self.subject.fell_back && !pocket_retry), &unchosen, file).runner;
                // A game with a runner of its own by default (Jeanne d'Arc): what its page saves for the console is a
                // choice for the other games too, even when it matches what this one starts with.
                let own_default = file.is_some_and(|f| emu_choice::game_default(&self.ctx(false), f).is_some());
                // Nor do the lines go while another game plays only because of them: its own default isn't here.
                let mut cleared = self.cfg.clone();
                cleared.apply(&[(ek.clone(), None), (ck.clone(), None)]);
                if self.runner == auto && !own_default && self.lost_by_others(&cleared).is_none() {
                    edits.extend([del(ek), del(ck)]);
                } else {
                    edits.push(set(ek, &self.runner.emulator));
                    edits.push(if self.runner.core.is_empty() { del(ck) } else { set(ck, &self.runner.core) });
                }
                if ra_shown {
                    for s in applicable() {
                        let k = emu_choice::key(sys, None, Level::Console, s.key);
                        let below = emu_choice::below_console(&self.cfg, s.key).unwrap_or_else(|| s.unset.to_string());
                        let v = self.ra.get(s.key).cloned().unwrap_or_else(|| s.unset.to_string());
                        edits.push(if v == below { del(k) } else { set(k, &v) });
                    }
                }
                game_keys(&mut edits);
                (edits, pocket_retry, "Saved for this console.".to_string())
            }
            SaveChoice::Game => {
                let Some(f) = file else { return (edits, false, String::new()) };
                let (ek, ck) = (
                    emu_choice::key(sys, Some(f), Level::Game, "emulator"),
                    emu_choice::key(sys, Some(f), Level::Game, "core"),
                );
                // What the game would run with from the console's side (pocket-core given another try if chosen).
                let mut without_game = self.cfg.clone();
                without_game.apply(&[(ek.clone(), None), (ck.clone(), None)]);
                let console = emu_choice::resolve(&self.ctx(self.subject.fell_back && !pocket_retry), &without_game, Some(f)).runner;
                let mut own = false;
                if self.runner == console {
                    edits.extend([del(ek), del(ck)]);
                } else {
                    own = true;
                    edits.push(set(ek, &self.runner.emulator));
                    edits.push(if self.runner.core.is_empty() { del(ck) } else { set(ck, &self.runner.core) });
                }
                let mut unreadable = false;
                if ra_shown {
                    if emu_choice::findable(f) {
                        for s in applicable() {
                            let k = emu_choice::key(sys, Some(f), Level::Game, s.key);
                            let v = self.ra.get(s.key).cloned().unwrap_or_else(|| s.unset.to_string());
                            if v == emu_choice::console_value(&self.cfg, sys, s) {
                                edits.push(del(k));
                            } else {
                                own = true;
                                edits.push(set(k, &v));
                            }
                        }
                    } else {
                        unreadable = self
                            .ra
                            .iter()
                            .any(|(k, v)| RA_SETTINGS.iter().any(|s| s.key == *k && *v != emu_choice::console_value(&self.cfg, sys, s)));
                    }
                }
                let note = if unreadable && crate::card_host::without_rocknix() {
                    "Saved the emulator for this game. RetroArch settings can't be kept for this file name; save them for the console instead."
                } else if unreadable {
                    "Saved the emulator for this game. ROCKNIX can't read RetroArch settings for this file name; save them for the console instead."
                } else if own || (self.play_on_offered() && self.play_on != self.play_on_saved) {
                    "Saved for this game."
                } else {
                    "Nothing differs from the console's settings: the game uses those."
                };
                (edits, pocket_retry, note.to_string())
            }
            // Nothing to write: the page closes (`press`).
            SaveChoice::Discard => return (Vec::new(), false, String::new()),
            SaveChoice::Defaults => {
                edits.push(del(emu_choice::key(sys, None, Level::Console, "emulator")));
                edits.push(del(emu_choice::key(sys, None, Level::Console, "core")));
                for s in RA_SETTINGS {
                    let k = emu_choice::key(sys, None, Level::Console, s.key);
                    let shipped = self.shipped.get(&k).map(str::to_string);
                    if self.cfg.get(&k).map(str::to_string) != shipped {
                        edits.push((k, shipped));
                    }
                }
                game_keys(&mut edits);
                (edits, false, "Back to the defaults.".to_string())
            }
        }
    }

    /// Where the page stands, for the menu sounds and haptics.
    pub fn mark(&self) -> Mark {
        let mut ra: Vec<(&'static str, String)> = self.ra.iter().map(|(k, v)| (*k, v.clone())).collect();
        ra.sort();
        (self.sel, self.mode, format!("{}/{}", self.runner.emulator, self.runner.core), self.play_on, ra)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gba() -> Vec<EsEmulator> {
        let e = |name: &str, cores: &[&str], default: Option<usize>| EsEmulator {
            name: name.into(),
            cores: cores.iter().map(|c| c.to_string()).collect(),
            default_core: default,
        };
        vec![
            e("retroarch", &["mgba", "vbam", "vba_next", "beetle_gba", "skyemu", "gpsp"], Some(0)),
            e("nanoboyadvance", &["nanoboyadvance-sa"], None),
            e("mednafen", &["gba"], None),
            e("skyemu", &["skyemu-sa"], None),
        ]
    }

    fn subject(game: Option<&str>) -> Subject {
        Subject {
            system: "gba".into(),
            system_name: "Game Boy Advance".into(),
            game: game.map(|f| (f.trim_end_matches(".gba").to_string(), f.to_string())),
            emulators: gba(),
            pocket_core: Some("mgba".into()),
            pocket_cores: &[],
            default_override: None,
            others: Vec::new(),
            file_ok: true,
            fell_back: false,
            phone: None,
        }
    }

    const SHIPPED: &str = "gba.ratio=3/2\nglobal.ratio=core\nglobal.rewind=0\nglobal.runahead=0\nglobal.autosave=1\n";

    fn page(game: Option<&str>, cfg: &str) -> EmuChoicePage {
        EmuChoicePage::new(subject(game), Cfg::parse(cfg), Cfg::parse(SHIPPED), |r| r.core != "gpsp")
    }

    /// Jeanne d'Arc starts in standalone PPSSPP by default; "Save for this console" on its page must still reach the
    /// other PSP games, and pocket-core chosen there must win over the game's own default.
    #[test]
    fn saving_for_the_console_from_a_game_with_its_own_default_applies_to_the_console() {
        let e = |name: &str, cores: &[&str], default: Option<usize>| EsEmulator { name: name.into(), cores: cores.iter().map(|c| c.to_string()).collect(), default_core: default };
        let file = "Jeanne d'Arc (USA).chd";
        let psp = || Subject {
            system: "psp".into(),
            system_name: "PSP".into(),
            game: Some(("Jeanne d'Arc (USA)".into(), file.into())),
            emulators: vec![e("ppsspp", &["ppsspp-sa"], Some(0)), e("retroarch", &["ppsspp"], None)],
            pocket_core: Some("ppsspp".into()),
            pocket_cores: &[],
            default_override: None,
            others: Vec::new(),
            file_ok: true,
            fell_back: false,
            phone: None,
        };
        let mut p = EmuChoicePage::new(psp(), Cfg::default(), Cfg::default(), |_| true);
        assert_eq!(p.runner, Runner::new("ppsspp", "ppsspp-sa"), "the page shows what the game starts with");
        let edits = save(&mut p, SaveChoice::Console);
        assert!(edits.contains(&("psp.emulator".into(), Some("ppsspp".into()))), "{edits:?}");
        assert!(edits.contains(&("psp.core".into(), Some("ppsspp-sa".into()))), "{edits:?}");
        let mut p = EmuChoicePage::new(psp(), Cfg::default(), Cfg::default(), |_| true);
        p.runner = Runner::new("pocket-core", "ppsspp");
        let edits = save(&mut p, SaveChoice::Console);
        assert!(edits.contains(&("psp.emulator".into(), Some("pocket-core".into()))), "{edits:?}");
        assert_eq!(p.resolved().runner, Runner::new("pocket-core", "ppsspp"), "the console's choice wins over the game default");
    }

    const A: Button = Button::East;
    const B: Button = Button::South;

    /// Saves through the buttons; returns every key the save decides on (`edits`, before the unchanged ones are
    /// left out of what goes to the file).
    fn save(p: &mut EmuChoicePage, choice: SaveChoice) -> Vec<(String, Option<String>)> {
        p.sel = p.rows().iter().position(|r| *r == Row::Save).unwrap();
        assert_eq!(p.press(A, A, B), Action::Nothing);
        let at = p.save_choices().iter().position(|c| *c == choice).unwrap();
        p.mode = Mode::Save { sel: at };
        let (all, _, _) = p.edits(choice);
        let before = p.cfg.clone();
        match p.press(A, A, B) {
            Action::Save { edits, .. } => {
                // What goes to the file is what changes.
                assert!(edits.iter().all(|(k, v)| before.get(k) != v.as_deref()), "{edits:?}");
                assert!(all.iter().filter(|(k, v)| before.get(k) != v.as_deref()).all(|e| edits.contains(e)));
            }
            other => panic!("{other:?}"),
        }
        all
    }

    /// The Brick's write failed after the page had taken the choice as saved; Save changes again found
    /// nothing to change and said "Saved" while the old emulator still started. After `restore` the same choice is
    /// written again.
    #[test]
    fn a_save_that_did_not_reach_the_file_can_be_saved_again() {
        let mut p = page(None, "");
        let pick_retroarch = |p: &mut EmuChoicePage| {
            p.sel = p.rows().iter().position(|r| *r == Row::RunsOn).unwrap();
            for _ in 0..12 {
                if p.runner.emulator == "retroarch" {
                    return;
                }
                p.press(Button::Right, A, B);
            }
            panic!("no RetroArch among the choices");
        };
        pick_retroarch(&mut p);
        let first = save(&mut p, SaveChoice::Console);
        assert!(first.iter().any(|(k, v)| k == "gba.emulator" && v.as_deref() == Some("retroarch")), "{first:?}");
        // A newer change made before the failure came back stays.
        let mut newer = page(None, "");
        pick_retroarch(&mut newer);
        save(&mut newer, SaveChoice::Console);
        newer.sel = newer.rows().iter().position(|r| *r == Row::RunsOn).unwrap();
        let saved = newer.runner.clone();
        newer.press(Button::Right, A, B);
        let draft = newer.runner.clone();
        assert_ne!(draft, saved, "a change after the save");
        newer.restore(Cfg::default());
        assert_eq!(newer.runner, draft, "the newer, unsaved change stays");
        p.restore(Cfg::default());
        assert_ne!(p.runner.emulator, "retroarch", "the page shows what the file says");
        pick_retroarch(&mut p);
        let at = p.save_choices().iter().position(|c| *c == SaveChoice::Console).unwrap();
        p.sel = p.rows().iter().position(|r| *r == Row::Save).unwrap();
        p.press(A, A, B);
        p.mode = Mode::Save { sel: at };
        match p.press(A, A, B) {
            Action::Save { edits, .. } => assert!(edits.iter().any(|(k, _)| k == "gba.emulator"), "written again: {edits:?}"),
            other => panic!("{other:?}"),
        }
    }

    /// A RetroArch game's pause menu lists its HOME shortcuts from here (its Options is this page): a row above Save
    /// changes that A opens and Left/Right leave alone. Elsewhere (the shelf, Android) the page has no such row.
    #[test]
    fn a_retroarch_games_page_in_the_pause_menu_has_a_shortcuts_row() {
        let cfg = format!("{SHIPPED}gba[\"Zelda.gba\"].emulator=retroarch\ngba[\"Zelda.gba\"].core=mgba\n");
        let mut p = page(Some("Zelda.gba"), &cfg);
        assert!(!p.rows().contains(&Row::Shortcuts), "not on the shelf's page");
        p.shortcuts = true;
        let rows = p.rows();
        assert_eq!(rows[rows.len() - 2..], [Row::Shortcuts, Row::Save], "{rows:?}");
        p.sel = rows.len() - 2;
        assert!(!p.changes(Row::Shortcuts));
        assert_eq!(p.press(Button::Right, A, B), Action::Nothing);
        assert!(!p.unsaved(), "Left/Right change nothing there");
        assert_eq!(p.press(A, A, B), Action::Shortcuts);
        assert_eq!(p.label(Row::Shortcuts), "Shortcuts");
        assert_eq!(p.footer(), Some("RetroArch's shortcuts: HOME + R1 save, HOME + L1 load, HOME + R2 fast-forward, hold HOME + L2 to rewind (with Rewind on)."));
    }

    #[test]
    fn opens_on_what_runs_and_steps_through_installed_choices() {
        let mut p = page(Some("Zelda.gba"), SHIPPED);
        assert_eq!(p.value(Row::RunsOn), "Default (pocket-core · mGBA)");
        assert_eq!(p.rows(), [Row::RunsOn, Row::Save], "no RetroArch rows for pocket-core");
        let mut seen = Vec::new();
        for _ in 0..12 {
            p.press(Button::Right, A, B);
            seen.push(p.value(Row::RunsOn));
        }
        assert!(seen.contains(&"RetroArch · VBA-M".to_string()));
        assert!(!seen.iter().any(|s| s.contains("gpSP")), "not installed: skipped");
        assert!(seen.contains(&"Standalone · NanoBoyAdvance".to_string()));
        // On RetroArch the RetroArch rows appear, with what setsettings.sh would use now.
        p.runner = Runner::new("retroarch", "mgba");
        let rows = p.rows();
        assert_eq!(rows.len(), 2 + RA_SETTINGS.iter().filter(|s| s.applies("gba")).count(), "phone games' D-pad row is not a GBA's");
        assert!(RA_SETTINGS.iter().any(|s| !s.applies("gba")));
        assert_eq!(p.value(Row::Ra(0)), "3:2", "gba.ratio from the shipped file");
        assert_eq!(p.value(Row::Ra(6)), "On", "global.autosave=1");
        assert!(p.unsaved());
    }

    /// 06.11. on a real Pocket: there was no way back to the default core but naming it, and Left on mGBA jumped to
    /// "Standalone · SkyEmu" (the end of the list) instead of gpSP.
    // ROCKNIX H700 (`pocket_cores`); the Brick names gpSP/mGBA in its own es_systems.cfg (`emu_choice`'s Brick tests).
    #[cfg(not(feature = "brick"))]
    #[test]
    fn default_comes_first_and_left_stops_there() {
        // H700: pocket-core plays GBA with gpSP, mGBA beside it.
        let mut s = subject(Some("Aero.gba"));
        s.pocket_core = Some("gpsp".into());
        s.pocket_cores = crate::h700_gba::CORES;
        let cfg = format!("{SHIPPED}gba[\"Aero.gba\"].emulator=pocket-core\ngba[\"Aero.gba\"].core=mgba\n");
        let mut p = EmuChoicePage::new(s.clone(), Cfg::parse(&cfg), Cfg::parse(SHIPPED), |_| true);
        assert_eq!(p.value(Row::RunsOn), "pocket-core · mGBA");
        assert_eq!(p.level_line(), "Using this game's settings.");
        p.press(Button::Left, A, B);
        assert_eq!(p.value(Row::RunsOn), "Default (pocket-core · gpSP)");
        p.press(Button::Left, A, B);
        assert_eq!(p.value(Row::RunsOn), "Default (pocket-core · gpSP)", "the start of the list: no wrap to the end");
        let edits = save(&mut p, SaveChoice::Game);
        assert!(edits.contains(&("gba[\"Aero.gba\"].core".into(), None)), "the game's own choice goes: {edits:?}");
        assert_eq!(p.level_line(), "Using the defaults.");
        assert_eq!(p.value(Row::RunsOn), "Default (pocket-core · gpSP)");
        // At the end of the list Right stays too.
        for _ in 0..30 {
            p.press(Button::Right, A, B);
        }
        let last = p.value(Row::RunsOn);
        p.press(Button::Right, A, B);
        assert_eq!(p.value(Row::RunsOn), last);
        // mGBA as the default (a Retroid Pocket with gpSP beside it): Left from gpSP goes to the default, never past it.
        s.pocket_core = Some("mgba".into());
        let mut p = EmuChoicePage::new(s, Cfg::parse(SHIPPED), Cfg::parse(SHIPPED), |_| true);
        p.press(Button::Right, A, B);
        assert_eq!(p.value(Row::RunsOn), "pocket-core · gpSP");
        p.press(Button::Left, A, B);
        p.press(Button::Left, A, B);
        assert_eq!(p.value(Row::RunsOn), "Default (pocket-core · mGBA)");
    }

    /// On a game's page the default is what the console gives it: back to "Default" drops only the game's choice.
    #[test]
    fn a_games_default_is_the_consoles_choice() {
        let cfg = format!("{SHIPPED}gba.emulator=retroarch\ngba.core=vbam\ngba[\"Zelda.gba\"].emulator=retroarch\ngba[\"Zelda.gba\"].core=mgba\n");
        let mut p = page(Some("Zelda.gba"), &cfg);
        assert_eq!(p.value(Row::RunsOn), "RetroArch · mGBA");
        for _ in 0..30 {
            p.press(Button::Left, A, B);
        }
        assert_eq!(p.value(Row::RunsOn), "Default (RetroArch · VBA-M)");
        let edits = save(&mut p, SaveChoice::Game);
        assert!(edits.contains(&("gba[\"Zelda.gba\"].emulator".into(), None)), "{edits:?}");
        assert!(!edits.iter().any(|(k, _)| k.starts_with("gba.")), "the console's choice stays: {edits:?}");
        assert_eq!(p.level_line(), "Using this console's settings.");
    }

    #[test]
    fn an_es_choice_is_shown_and_kept() {
        // Chosen in EmulationStation, gpSP isn't installed: still shown, marked, and kept unless changed.
        let p = page(
            Some("Zelda.gba"),
            &format!("{SHIPPED}gba.emulator=retroarch\ngba.core=gpsp\ngba.shaderset=crt/crt-royale.slangp\n"),
        );
        assert_eq!(p.value(Row::RunsOn), "Default (gpSP (not installed))", "the console's choice is the game's default");
        assert!(p.describe(Row::RunsOn)[1].starts_with("Not installed"));
        assert_eq!(p.value(Row::Ra(3)), "crt-royale", "a shader chosen in ES");
        assert_eq!(p.level(), Some(Level::Console));
        assert_eq!(p.level_line(), "Using this console's settings.");
        assert!(!p.unsaved());
    }

    /// The save choice on the real page: the edits, or None when it was refused.
    fn try_save(p: &mut EmuChoicePage, choice: SaveChoice) -> Option<Vec<(String, Option<String>)>> {
        p.mode = Mode::Save { sel: p.save_choices().iter().position(|c| *c == choice).unwrap() };
        match p.press(A, A, B) {
            Action::Save { edits, .. } => Some(edits),
            Action::Refused => None,
            other => panic!("{other:?}"),
        }
    }

    /// A game kept a core that went (gpSP isn't here): saving it for the console would break the console's other games.
    /// The game's own line stays, and an emulator that is here can still be saved for all of them.
    #[test]
    fn a_missing_core_is_not_spread_from_a_game_to_the_console() {
        let own = "gba[\"Zelda.gba\"].emulator=retroarch\ngba[\"Zelda.gba\"].core=gpsp\n";
        for console in ["", "gba.emulator=retroarch\ngba.core=vbam\n"] {
            let cfg = format!("{SHIPPED}{own}{console}");
            let mut p = page(Some("Zelda.gba"), &cfg);
            assert_eq!(p.value(Row::RunsOn), "RetroArch · gpSP (not installed)");
            assert_eq!(try_save(&mut p, SaveChoice::Console), None);
            assert_eq!(p.note.as_deref(), Some("Not saved: RetroArch · gpSP isn't installed on this Pocket, so games couldn't start with it."));
            assert_eq!(p.cfg.choice_lines(), Cfg::parse(&cfg).choice_lines(), "nothing changed");
            assert_eq!((p.mode, p.value(Row::RunsOn).as_str()), (Mode::List, "RetroArch · gpSP (not installed)"), "still on show");
            // Where it already stands it is no change.
            assert_eq!(try_save(&mut p, SaveChoice::Game), Some(Vec::new()));
            p.runner = Runner::new("retroarch", "mgba");
            let edits = try_save(&mut p, SaveChoice::Console).expect("mGBA is here");
            assert!(edits.contains(&("gba.core".into(), Some("mgba".into()))), "{edits:?}");
        }
    }

    /// The console's choice (gpSP) went: a game with an emulator that is here must not lose it for that, whichever save
    /// does it. On the console's own page a missing default doesn't take the place of a working choice either.
    #[test]
    fn a_missing_default_does_not_replace_a_choice_that_works() {
        let cfg = format!("{SHIPPED}gba.emulator=retroarch\ngba.core=gpsp\ngba[\"Zelda.gba\"].emulator=retroarch\ngba[\"Zelda.gba\"].core=vbam\n");
        for choice in [SaveChoice::Game, SaveChoice::Console] {
            let mut p = page(Some("Zelda.gba"), &cfg);
            assert_eq!(p.value(Row::RunsOn), "RetroArch · VBA-M");
            for _ in 0..9 { p.press(Button::Left, A, B); }
            assert_eq!(p.value(Row::RunsOn), "Default (gpSP (not installed))");
            assert_eq!(try_save(&mut p, choice), None, "{choice:?}");
            assert_eq!(p.cfg.choice_lines(), Cfg::parse(&cfg).choice_lines(), "{choice:?}");
            assert_eq!(p.resolved().runner, Runner::new("retroarch", "vbam"));
        }
        // The console's defaults are here, so going back to them mends both.
        assert!(try_save(&mut page(Some("Zelda.gba"), &cfg), SaveChoice::Defaults).is_some());

        // Nothing but VBA-M here: the console's default is gone.
        let only = |game: Option<&str>, cfg: &str| EmuChoicePage::new(subject(game), Cfg::parse(cfg), Cfg::parse(SHIPPED), |r| r.core == "vbam");
        let cfg = format!("{SHIPPED}gba.emulator=retroarch\ngba.core=vbam\n");
        for game in [None, Some("Zelda.gba")] {
            assert_eq!(try_save(&mut only(game, &cfg), SaveChoice::Defaults), None, "{game:?}");
        }
        let mut p = only(None, &cfg);
        for _ in 0..9 { p.press(Button::Left, A, B); }
        assert_eq!(p.value(Row::RunsOn), "Default (mGBA (not installed))");
        assert_eq!(try_save(&mut p, SaveChoice::Console), None);
        // Without a working choice there is nothing to lose, and VBA-M can be chosen from there.
        let mut p = only(None, SHIPPED);
        assert_eq!(try_save(&mut p, SaveChoice::Defaults), Some(Vec::new()));
        p.press(Button::Up, A, B);
        p.sel = 0;
        p.press(Button::Right, A, B);
        assert_eq!(p.value(Row::RunsOn), "RetroArch · VBA-M");
        assert!(try_save(&mut p, SaveChoice::Console).is_some());
    }

    /// Saving again what was missing already is no loss, so it isn't refused, but "Saved for this console." alone promised
    /// games that start. With an emulator that is here the old words stay.
    #[test]
    fn a_save_with_a_missing_core_says_that_games_cannot_start() {
        let gone = |name: &str| format!("Saved, but {name} isn't installed on this Pocket, so games can't start with it.");
        let chosen = format!("{SHIPPED}gba.emulator=retroarch\ngba.core=gpsp\n");
        for (game, choice, plain) in [(None, SaveChoice::Console, "Saved for this console."), (Some("Zelda.gba"), SaveChoice::Console, "Saved for this console."),
                                      (Some("Zelda.gba"), SaveChoice::Game, "Nothing differs from the console's settings: the game uses those.")] {
            // The console's choice went.
            let mut p = page(game, &chosen);
            assert!(try_save(&mut p, choice).is_some(), "{game:?} {choice:?}");
            assert_eq!(p.note.as_deref(), Some(gone("RetroArch · gpSP").as_str()), "{game:?} {choice:?}");
            // Nobody chose, and the default itself is missing: also after Restore defaults.
            for choice in [choice, SaveChoice::Defaults] {
                let mut p = EmuChoicePage::new(subject(game), Cfg::parse(SHIPPED), Cfg::parse(SHIPPED), |r| r.core == "vbam");
                assert!(try_save(&mut p, choice).is_some());
                assert_eq!(p.note.as_deref(), Some(gone("pocket-core · mGBA").as_str()), "{game:?} {choice:?}");
            }
            // It is here.
            let mut p = page(game, SHIPPED);
            assert!(try_save(&mut p, choice).is_some());
            assert_eq!(p.note.as_deref(), Some(plain));
        }
        // The game's own choice went.
        let mut p = page(Some("Zelda.gba"), &format!("{SHIPPED}gba[\"Zelda.gba\"].emulator=retroarch\ngba[\"Zelda.gba\"].core=gpsp\n"));
        assert_eq!(try_save(&mut p, SaveChoice::Game), Some(Vec::new()));
        assert_eq!(p.note.as_deref(), Some(gone("RetroArch · gpSP").as_str()));
    }

    /// The words for a file name RetroArch settings can't be kept for name ROCKNIX only where it reads them.
    #[cfg(all(feature = "brick", target_os = "linux"))]
    #[test]
    fn a_file_name_without_settings_names_rocknix_only_where_it_is() {
        let odd = "Zelda \"2\".gba";
        assert!(!emu_choice::findable(odd));
        crate::paperplane::check_hosts(|h| {
            let mut p = page(Some(odd), SHIPPED);
            p.runner = Runner::new("retroarch", "mgba");
            p.ra.insert("integerscale", "1".into());
            let (_, _, note) = p.edits(SaveChoice::Game);
            assert!(note.starts_with("Saved the emulator for this game.") && note.contains("RetroArch settings"), "{note}");
            assert_eq!(note.contains("ROCKNIX"), h == "linux", "{h}: {note}");
        });
    }

    /// What the console's other games start with by default need not be the page's own: a console's choice they play by is
    /// neither taken for the default and dropped, nor reset, from whichever page.
    #[test]
    fn a_consoles_choice_stays_while_another_game_needs_it() {
        const CORES: &[&str] = &["gpsp", "mgba"];
        let other = |file: Option<&str>, core: &str| OtherStart { file: file.map(str::to_string), pocket_core: Some(core.into()), file_ok: true, fell_back: false };
        let open = |game: Option<&str>, core: &str, file_ok: bool, others: Vec<OtherStart>, gone: &str, chosen: &str| {
            let s = Subject { pocket_core: Some(core.into()), pocket_cores: CORES, file_ok, others, ..subject(game) };
            let cfg = format!("{SHIPPED}gba.emulator=pocket-core\ngba.core={chosen}\n");
            EmuChoicePage::new(s, Cfg::parse(&cfg), Cfg::parse(SHIPPED), |r| !(r.is_pocket_core() && r.core == gone))
        };
        // The page's game has mGBA's moment, gpSP is gone: the console as a whole and its new games would ask for gpSP.
        for others in [vec![other(None, "gpsp")], vec![other(Some("New.gba"), "gpsp"), other(Some("Newer.gba"), "gpsp")]] {
            let mut p = open(Some("Played.gba"), "mgba", true, others.clone(), "gpsp", "mgba");
            assert_eq!(p.subject.others.len(), 1, "games that start alike are looked at once");
            assert_eq!(try_save(&mut p, SaveChoice::Console), Some(Vec::new()), "the choice stays");
            assert_eq!(try_save(&mut p, SaveChoice::Defaults), None);
            assert_eq!(p.note.as_deref(), Some("Not saved: pocket-core · gpSP isn't installed on this Pocket, so games couldn't start with it."));
            assert_eq!(p.cfg.get("gba.core"), Some("mgba"));
            // Everything is here: the lines go as before.
            assert_eq!(try_save(&mut open(Some("Played.gba"), "mgba", true, others, "", "mgba"), SaveChoice::Console).map(|e| e.len()), Some(2));
        }
        // From the page of a file pocket-core doesn't take, whose own list names no pocket-core core.
        let mut p = open(Some("Odd.gb"), "gpsp", false, vec![other(Some("Played.gba"), "mgba")], "mgba", "gpsp");
        assert_eq!(try_save(&mut p, SaveChoice::Defaults), None);
        // The page's own game is not another one.
        let p = open(Some("Played.gba"), "mgba", true, vec![other(Some("Played.gba"), "mgba")], "mgba", "gpsp");
        assert!(p.subject.others.is_empty());
    }

    /// B asks where a change goes. A refused answer brings the page back with the reason, and B still leaves.
    #[test]
    fn a_refused_save_from_the_leaving_question_keeps_the_way_out() {
        let cfg = format!("{SHIPPED}gba.emulator=retroarch\ngba.core=gpsp\ngba[\"Zelda.gba\"].emulator=retroarch\ngba[\"Zelda.gba\"].core=vbam\n");
        let mut p = page(Some("Zelda.gba"), &cfg);
        for _ in 0..9 { p.press(Button::Left, A, B); }
        assert_eq!(p.press(B, A, B), Action::Nothing);
        assert!(p.closing);
        assert_eq!(try_save(&mut p, SaveChoice::Game), None);
        assert!(!p.closing && p.mode == Mode::List && p.note.is_some());
        assert_eq!((p.press(B, A, B), p.press(B, A, B)), (Action::Nothing, Action::Close));
    }

    #[test]
    fn saving_for_the_console_writes_rocknix_keys_and_drops_the_games() {
        let mut p = page(
            Some("Zelda.gba"),
            &format!("{SHIPPED}gba[\"Zelda.gba\"].core=vbam\ngba[\"Zelda.gba\"].emulator=retroarch\n"),
        );
        assert_eq!(p.value(Row::RunsOn), "RetroArch · VBA-M");
        assert_eq!(p.level(), Some(Level::Game));
        p.runner = Runner::new("retroarch", "mgba");
        p.ra.insert("rewind", "1".into());
        let edits = save(&mut p, SaveChoice::Console);
        let get = |k: &str| edits.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone());
        assert_eq!(get("gba.emulator"), Some(Some("retroarch".into())));
        assert_eq!(get("gba.core"), Some(Some("mgba".into())));
        assert_eq!(get("gba.rewind"), Some(Some("1".into())));
        assert_eq!(
            get("gba.ratio"),
            Some(Some("3/2".into())),
            "differs from global.ratio, so it stays the console's"
        );
        assert_eq!(get("gba.autosave"), Some(None), "same as global.autosave: no line of its own");
        assert_eq!(get("gba[\"Zelda.gba\"].core"), Some(None), "the game's own choice goes");
        assert_eq!(p.level_line(), "Using this console's settings.");
        assert_eq!(p.note.as_deref(), Some("Saved for this console."));
        // Back to pocket-core, the default: the console's lines go, as ES writes AUTO.
        p.runner = Runner::new("pocket-core", "mgba");
        let edits = save(&mut p, SaveChoice::Console);
        assert!(edits.contains(&("gba.emulator".into(), None)) && edits.contains(&("gba.core".into(), None)));
        assert!(
            !edits.iter().any(|(k, _)| k == "gba.rewind"),
            "RetroArch rows are left alone while pocket-core is chosen"
        );
    }

    #[test]
    fn saving_for_the_game_keeps_only_what_differs() {
        let mut p = page(Some("Zelda.gba"), SHIPPED);
        p.runner = Runner::new("retroarch", "vbam");
        p.ra.insert("integerscale", "1".into());
        let edits = save(&mut p, SaveChoice::Game);
        let get = |k: &str| edits.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone());
        assert_eq!(get("gba[\"Zelda.gba\"].emulator"), Some(Some("retroarch".into())));
        assert_eq!(get("gba[\"Zelda.gba\"].core"), Some(Some("vbam".into())));
        assert_eq!(get("gba[\"Zelda.gba\"].integerscale"), Some(Some("1".into())));
        assert_eq!(get("gba[\"Zelda.gba\"].ratio"), Some(None), "the console's 3:2: nothing of its own");
        assert_eq!(p.level(), Some(Level::Game));
        assert_eq!(p.note.as_deref(), Some("Saved for this game."));
        // The same as the console: nothing of its own.
        let mut q = page(Some("Other.gba"), SHIPPED);
        let edits = save(&mut q, SaveChoice::Game);
        assert!(edits.iter().all(|(_, v)| v.is_none()));
        assert_eq!(q.note.as_deref(), Some("Nothing differs from the console's settings: the game uses those."));
        // A console page has no "For this game".
        assert_eq!(page(None, SHIPPED).save_choices(), [SaveChoice::Console, SaveChoice::Defaults]);
    }

    #[test]
    fn restore_defaults_goes_back_to_the_shipped_file() {
        let cfg = format!("{SHIPPED}gba.emulator=retroarch\ngba.core=vbam\ngba.ratio=16/9\ngba.rewind=1\ngba[\"Zelda.gba\"].core=gpsp\n");
        let mut p = page(Some("Zelda.gba"), &cfg);
        let edits = save(&mut p, SaveChoice::Defaults);
        assert!(edits.contains(&("gba.ratio".into(), Some("3/2".into()))), "{edits:?}");
        assert!(edits.contains(&("gba.rewind".into(), None)));
        assert!(edits.contains(&("gba.emulator".into(), None)));
        assert!(edits.contains(&("gba[\"Zelda.gba\"].core".into(), None)));
        assert_eq!(p.value(Row::RunsOn), "Default (pocket-core · mGBA)");
        assert_eq!(p.level(), None);
        assert_eq!(p.level_line(), "Using the defaults.");
    }

    #[test]
    fn a_game_pocket_core_couldnt_start_gets_another_try_when_chosen() {
        let mut s = subject(Some("Broken.gba"));
        s.fell_back = true;
        let mut p = EmuChoicePage::new(s, Cfg::parse(SHIPPED), Cfg::parse(SHIPPED), |_| true);
        assert_eq!(p.value(Row::RunsOn), "RetroArch · mGBA");
        assert!(p.level_line().starts_with("pocket-core couldn't start this game before"));
        p.runner = Runner::new("pocket-core", "mgba");
        p.sel = p.rows().len() - 1;
        p.press(A, A, B);
        p.mode = Mode::Save { sel: 1 };
        let Action::Save { edits, clear_fallback } = p.press(A, A, B) else { panic!() };
        assert!(clear_fallback);
        assert!(edits.iter().all(|(_, v)| v.is_none()), "pocket-core is the default: no keys, just the retry");
        assert_eq!(p.value(Row::RunsOn), "Default (pocket-core · mGBA)");
    }

    #[test]
    fn rows_skip_rewind_and_run_ahead_where_rocknix_switches_them_off() {
        let mut s = subject(None);
        s.system = "n64".into();
        s.pocket_core = None;
        s.emulators = vec![EsEmulator {
            name: "retroarch".into(),
            cores: vec!["mupen64plus_next".into()],
            default_core: Some(0),
        }];
        let p = EmuChoicePage::new(s, Cfg::default(), Cfg::default(), |_| true);
        let names: Vec<&str> = p.rows().iter().map(|r| p.label(*r)).collect();
        assert!(!names.contains(&"Rewind") && !names.contains(&"Run-ahead"), "{names:?}");
        assert!(names.contains(&"Shader"));
        assert!(p.footer().is_some_and(|f| f.contains("HOME + R2")));
    }

    #[test]
    fn walking_and_cancelling() {
        let mut p = page(None, SHIPPED);
        p.runner = Runner::new("retroarch", "mgba");
        let n = p.rows().len();
        p.press(Button::Up, A, B);
        assert_eq!(p.sel, n - 1, "wraps to Save changes");
        p.press(A, A, B);
        assert_eq!(p.mode, Mode::Save { sel: 0 });
        p.press(B, A, B);
        assert_eq!(p.mode, Mode::List);
        // RetroArch on screen, not saved: B asks first (03.12.2026), B again leaves it unchanged.
        assert_eq!(p.press(B, A, B), Action::Nothing);
        assert!(p.closing);
        assert_eq!(p.press(B, A, B), Action::Close);
        assert_eq!(p.mode, Mode::List);
        // Leaving RetroArch takes its rows away; the selection stays inside the list.
        p.sel = 3;
        p.runner = Runner::new("pocket-core", "mgba");
        p.press(Button::Right, A, B);
        assert!(p.sel < p.rows().len());
    }

    // ---- Android's handheld view (`play_route`, `app_runs_on_android`) ----

    fn app(package: &str) -> EsEmulator {
        EsEmulator { name: package.into(), cores: vec![], default_core: None }
    }

    /// PSP on an Odin: our core to download (18.6 MB), PPSSPP and its gold edition installed.
    fn phone_page(present: bool, channel_open: bool, cfg: &str) -> EmuChoicePage {
        let subject = Subject {
            system: "psp".into(),
            system_name: "PlayStation Portable".into(),
            game: Some(("Lumines".into(), "Lumines.iso".into())),
            emulators: vec![app("org.ppsspp.ppsspp"), app("org.ppsspp.ppssppgold")],
            pocket_core: Some("ppsspp".into()),
            pocket_cores: &[],
            default_override: None,
            others: Vec::new(),
            file_ok: true,
            fell_back: false,
            phone: Some(PhoneSubject {
                labels: vec![("org.ppsspp.ppsspp".into(), "PPSSPP".into()), ("org.ppsspp.ppssppgold".into(), "PPSSPP Gold".into())],
                own: Some(OwnCore { core: "ppsspp".into(), name: "PSP".into(), size: 18_600_000, present, channel_open }),
                app_first: false,
                play_on: None,
            }),
        };
        EmuChoicePage::new(subject, Cfg::parse(cfg), Cfg::default(), |r| !r.is_pocket_core() || present)
    }

    /// A saved choice that is gone says so in the player's language, plain and between the selected row's arrows: the lines for
    /// "pocket-core · {s}" and its like, which keep the emulator's name, must not take the note for a part of it.
    #[test]
    fn a_missing_choice_is_named_in_every_language() {
        use crate::i18n::{tr_in, Lang};
        for lang in Lang::ALL.into_iter().filter(|l| *l != Lang::En) {
            let note = tr_in(lang, "Cemu (not installed)").replace("Cemu", "");
            assert!(!note.contains("not installed"), "{lang:?}: {note}");
            for (kind, core) in [("pocket-core", "gpSP"), ("pocket-core", "Mupen64Plus-Next"), ("RetroArch", "mGBA"), ("Standalone", "DuckStation")] {
                for (before, after) in [("", ""), ("‹ ", " ›")] {
                    let said = tr_in(lang, &format!("{before}{kind} · {core} (not installed){after}"));
                    assert!(said.contains(core) && said.contains(&note) && !said.contains("not installed"), "{lang:?}: {said}");
                    // The default's row, and the line that says why it wasn't saved.
                    let default = tr_in(lang, &format!("{before}Default ({core} (not installed)){after}"));
                    assert!(default.contains(core) && default.contains(&note) && !default.contains("Default"), "{lang:?}: {default}");
                    let refused = tr_in(lang, &format!("Not saved: {kind} · {core} isn't installed on this Pocket, so games couldn't start with it."));
                    assert!(refused.contains(core) && !refused.contains("installed on this") && !refused.contains("{"), "{lang:?}: {refused}");
                    let saved = tr_in(lang, &format!("Saved, but {kind} · {core} isn't installed on this Pocket, so games can't start with it."));
                    assert!(saved.contains(core) && !saved.contains("installed on this") && !saved.contains("Saved") && !saved.contains("{"), "{lang:?}: {saved}");
                }
            }
        }
    }

    /// Snapshots 03.12.2026: GameCube on a phone without an app for it said "No emulator yet" in Settings › Games ›
    /// Emulators, and A there opened a Runs on reading "Default ()" with a line about "another app". Red before: the empty
    /// runner was labelled as the default. The same for a Linux console without an emulator. RG556 QA 06.12.2026: on Android
    /// the page names the missing app as the shelf card and the console page do ("Cemu (not installed)"), not "No emulator yet".
    #[test]
    fn a_console_nothing_plays_says_so_instead_of_an_empty_default() {
        for (system, app) in [("gc", "Dolphin (not installed)"), ("wiiu", "Cemu (not installed)")] {
            // The console page's and the shelf card's words (`app_not_installed`).
            assert_eq!(crate::consoles::app_missing(system).as_deref(), Some(app));
            let subject = |phone: bool| Subject {
                system: system.into(),
                system_name: system.into(),
                game: None,
                emulators: Vec::new(),
                pocket_core: None,
                pocket_cores: &[],
                default_override: None,
                others: Vec::new(),
                file_ok: true,
                fell_back: false,
                phone: phone.then(PhoneSubject::default),
            };
            for phone in [true, false] {
                let page = EmuChoicePage::new(subject(phone), Cfg::default(), Cfg::default(), |_| true);
                assert_eq!(page.value(Row::RunsOn), if phone { app } else { "No emulator yet" }, "{system} phone {phone}");
                let [_, line] = page.describe(Row::RunsOn);
                assert!(!line.is_empty() && !line.contains("Another app starts"), "{system} phone {phone}: {line}");
            }
        }
    }

    fn press(p: &mut EmuChoicePage, b: Button) -> Action {
        p.press(b, Button::East, Button::South)
    }

    /// RG556 walk 03.12.2026: Right picked another emulator, B left the page, and the game started in the old one with no
    /// word. B with a change not saved asks where it goes (for the console, for the game, or leave it); each of them leaves
    /// the page, and B there is Leave unchanged.
    #[test]
    fn b_with_a_change_not_saved_asks_instead_of_dropping_it() {
        let mut p = page(Some("Golden Sun.gba"), "");
        let was = p.runner.clone();
        press(&mut p, Button::Right);
        assert!(p.unsaved() && p.runner != was, "Right picked another emulator");
        assert_eq!(press(&mut p, Button::South), Action::Nothing, "B doesn't close with a change on screen");
        assert!(p.closing && p.mode == Mode::Save { sel: 0 });
        assert_eq!(p.save_choices(), [SaveChoice::Console, SaveChoice::Game, SaveChoice::Discard]);
        // B again: leave unchanged, the page closes (B never keeps a player on the page).
        assert_eq!(press(&mut p, Button::South), Action::Close);
        // Leave unchanged with A: the same.
        let mut p = page(Some("Golden Sun.gba"), "");
        press(&mut p, Button::Right);
        press(&mut p, Button::South);
        press(&mut p, Button::Down);
        press(&mut p, Button::Down);
        assert_eq!(press(&mut p, Button::East), Action::Close);
        // For this console: saved, and the page knows it was leaving (the host closes it).
        let mut p = page(None, "");
        press(&mut p, Button::Right);
        press(&mut p, Button::South);
        assert_eq!(p.save_choices(), [SaveChoice::Console, SaveChoice::Discard], "a console's page has no game to keep it for");
        assert!(matches!(press(&mut p, Button::East), Action::Save { .. }));
        assert!(p.closing && !p.unsaved());
        // Nothing changed: B closes at once, as before.
        let mut p = page(None, "");
        assert_eq!(press(&mut p, Button::South), Action::Close);
    }

    #[test]
    fn phone_every_row_is_reached_with_up_and_down_and_b_closes() {
        let mut p = phone_page(false, true, "");
        assert_eq!(p.rows(), [Row::RunsOn, Row::Download, Row::Save]);
        let mut seen = vec![p.row()];
        for _ in 0..3 {
            press(&mut p, Button::Down);
            seen.push(p.row());
        }
        assert_eq!(seen, [Row::RunsOn, Row::Download, Row::Save, Row::RunsOn], "Down visits every row and wraps");
        press(&mut p, Button::Up);
        assert_eq!(p.row(), Row::Save);
        press(&mut p, Button::Up);
        assert_eq!(p.row(), Row::Download);
        assert_eq!(press(&mut p, Button::South), Action::Close);
    }

    #[test]
    fn phone_the_download_row_downloads_once_and_only_while_the_channel_is_open() {
        let mut p = phone_page(false, true, "");
        press(&mut p, Button::Down);
        assert!(p.download_ready() && p.changes(Row::Download) == false);
        assert_eq!(p.value(Row::Download), "PSP · 18.6 MB");
        // Left/Right do nothing on it; A asks the host, then nothing more while it runs.
        assert_eq!(press(&mut p, Button::Right), Action::Nothing);
        assert_eq!(press(&mut p, Button::East), Action::Download { core: "ppsspp".into() });
        assert!(p.download_busy() && !p.download_ready());
        assert_eq!(press(&mut p, Button::East), Action::Nothing);
        p.download_state(Download::Busy("Downloading · 4.0 MB / 18.6 MB".into()), None);
        assert_eq!(p.value(Row::Download), "Downloading · 4.0 MB / 18.6 MB");
        // Failed: the reason is in the row and A tries again.
        p.download_state(Download::Failed("Downloads wait for unmetered Wi-Fi.".into()), None);
        assert_eq!(p.value(Row::Download), "Downloads wait for unmetered Wi-Fi.");
        assert_eq!(press(&mut p, Button::East), Action::Download { core: "ppsspp".into() });
        // Installed: the row is gone, the selection stays on a row, our player is ready.
        p.download_state(Download::Idle, Some(true));
        assert_eq!(p.rows(), [Row::RunsOn, Row::Save]);
        assert!(p.row() == Row::Save || p.row() == Row::RunsOn);
        assert!(p.note.as_deref().is_some_and(|n| n.starts_with("System installed")));
        // A closed channel: no dead Download row at all, and A does nothing.
        let mut closed = phone_page(false, false, "");
        assert_eq!(closed.rows(), [Row::RunsOn, Row::Save]);
        assert_eq!((closed.download_ready(), press(&mut closed, Button::East)), (false, Action::Nothing));
    }

    /// 0.11: Azahar and Dolphin are optional download cores, and this version ships no download address
    /// (`android/core-channel.url`). A fresh APK offered "pocket-ui · Azahar" in Runs on and a Download row reading "Not
    /// available here". Now our player is only a choice where its core is on the phone (a test build) or really offered;
    /// an installed app stays the way, and a saved own choice explains the way back instead of a dead row.
    fn optional_core_page(system: &str, core: &str, present: bool, channel_open: bool, apps: &[(&str, &str)], cfg: &str) -> EmuChoicePage {
        let subject = Subject {
            system: system.into(),
            system_name: system.into(),
            game: None,
            emulators: apps.iter().map(|(p, _)| app(p)).collect(),
            pocket_core: Some(core.into()),
            pocket_cores: if core == "azahar" { &["azahar"] } else { &["dolphin"] },
            default_override: None,
            others: Vec::new(),
            file_ok: true,
            fell_back: false,
            phone: Some(PhoneSubject {
                labels: apps.iter().map(|(p, l)| (p.to_string(), l.to_string())).collect(),
                own: Some(OwnCore { core: core.into(), name: String::new(), size: 0, present, channel_open }),
                app_first: !present && !channel_open || !apps.is_empty(),
                play_on: None,
            }),
        };
        // The host's own test (`App::open_emu_choice`) is left out on purpose: the page alone must not offer the core.
        EmuChoicePage::new(subject, Cfg::parse(cfg), Cfg::default(), |_| true)
    }

    #[test]
    fn phone_an_optional_core_nobody_offers_is_no_choice_and_a_saved_one_explains_the_way_back() {
        for (system, core) in [("3ds", "azahar"), ("gamecube", "dolphin"), ("wii", "dolphin")] {
            let app_pkg = if core == "azahar" { ("org.azahar_emu.azahar", "Azahar") } else { ("org.dolphinemu.dolphinemu", "Dolphin") };
            // An installed app, no channel: the app is the default and the only way; Right finds nothing of ours.
            let mut p = optional_core_page(system, core, false, false, &[app_pkg], "");
            assert_eq!(p.runner.emulator, app_pkg.0, "{system}");
            assert_eq!(p.rows(), [Row::RunsOn, Row::Save], "{system}: no Download row");
            assert!(!p.changes(Row::RunsOn), "{system}: nothing to step to");
            press(&mut p, Button::Right);
            assert!(!p.runner.is_pocket_core(), "{system}: our player is not offered");
            // A saved own choice from a build that had the core: shown, explained, and Left leads back to the app.
            let saved = format!("{system}.emulator=pocket-core\n{system}.core={core}");
            let mut p = optional_core_page(system, core, false, false, &[app_pkg], &saved);
            assert!(p.runner.is_pocket_core(), "{system}: the saved choice is visible");
            assert_eq!(p.rows(), [Row::RunsOn, Row::Save], "{system}: still no dead Download row");
            let words = p.describe(Row::RunsOn).join(" ");
            assert!(words.contains("can't play this system in this version") && words.contains(app_pkg.1), "{system}: {words}");
            assert!(!words.contains("Download now") && !words.contains("Not available"), "{system}: {words}");
            press(&mut p, Button::Left);
            assert_eq!(p.runner.emulator, app_pkg.0, "{system}: Left goes back to the app");
            assert!(p.unsaved(), "{system}: and Save changes keeps it");
            // No app either: the line says what is missing.
            let p = optional_core_page(system, core, false, false, &[], &saved);
            let words = p.describe(Row::RunsOn).join(" ");
            assert!(words.contains("no emulator app on this device"), "{system}: {words}");
            // A test build with the core already on the phone keeps it as a full choice.
            let mut p = optional_core_page(system, core, true, false, &[app_pkg], "");
            assert!(p.changes(Row::RunsOn), "{system}: a present core is a choice");
            press(&mut p, Button::Right);
            assert!(p.runner.is_pocket_core(), "{system}");
            assert_eq!(p.rows(), [Row::RunsOn, Row::Save], "{system}: present, nothing to download");
            // An open channel that offers it: a choice with its Download row.
            let mut p = optional_core_page(system, core, false, true, &[app_pkg], "");
            press(&mut p, Button::Right);
            assert!(p.runner.is_pocket_core(), "{system}");
            assert_eq!(p.rows(), [Row::RunsOn, Row::Download, Row::Save], "{system}");
        }
    }

    #[test]
    fn phone_the_page_names_the_phones_ways_and_a_chosen_app_takes_the_download_row_away() {
        let p = phone_page(false, true, "");
        assert_eq!(p.value(Row::RunsOn), "Default (pocket-ui player)");
        let words = p.describe(Row::RunsOn).join(" ");
        assert!(words.contains("not installed yet") && !words.contains("ROCKNIX") && !words.contains("Pocket"), "{words}");
        // The console's choice of an app: the game starts there by default, no download, the app's own name.
        let p = phone_page(false, true, "psp.emulator=org.ppsspp.ppssppgold");
        assert_eq!(p.value(Row::RunsOn), "Default (PPSSPP Gold)");
        assert_eq!(p.rows(), [Row::RunsOn, Row::Save]);
        let words = p.describe(Row::RunsOn).join(" ");
        assert!(words.contains("Another app starts the game") && !words.contains("RetroArch"), "{words}");
        // Left/Right step through the ways: the default, then PPSSPP.
        let mut p = phone_page(true, true, "");
        assert_eq!(p.rows(), [Row::RunsOn, Row::Save], "a core on the phone has no Download row");
        press(&mut p, Button::Right);
        assert_eq!(p.value(Row::RunsOn), "PPSSPP");
    }

    #[test]
    fn phone_a_saved_choice_is_a_plain_emulator_key() {
        let mut p = phone_page(true, true, "");
        press(&mut p, Button::Right);
        press(&mut p, Button::Down);
        press(&mut p, Button::East);
        let Action::Save { edits, .. } = press(&mut p, Button::East) else { panic!("saved") };
        assert!(edits.contains(&("psp.emulator".into(), Some("org.ppsspp.ppsspp".into()))), "{edits:?}");
    }

    #[test]
    fn phone_nds_keeps_built_in_default_and_offers_watermelonds_by_friendly_name() {
        let phone = crate::play_route::Phone::from_json(
            r#"{"apps": {"nds": [{"p": "me.magnum.melondualds", "l": "WatermelonDS"}]}, "cores": ["melondsds", "dsperate"]}"#,
        );
        let subject = Subject {
            system: "nds".into(),
            system_name: "Nintendo DS".into(),
            game: Some(("Mario Kart DS".into(), "Mario Kart DS.nds".into())),
            emulators: phone.apps_for("nds").iter().map(|a| app(&a.package)).collect(),
            pocket_core: phone.own_core("nds").map(str::to_string),
            pocket_cores: crate::ds::CORES,
            default_override: None,
            others: Vec::new(),
            file_ok: true,
            fell_back: false,
            phone: Some(PhoneSubject {
                labels: phone.apps_for("nds").iter().map(|a| (a.package.clone(), a.label.clone())).collect(),
                own: Some(OwnCore { core: "melondsds".into(), name: "Nintendo DS".into(), size: 0, present: true, channel_open: false }),
                app_first: false,
                play_on: None,
            }),
        };
        let mut p = EmuChoicePage::new(subject, Cfg::default(), Cfg::default(), |_| true);
        assert_eq!(p.value(Row::RunsOn), "Default (pocket-ui · melonDS DS)");
        press(&mut p, Button::Right);
        assert_eq!(p.value(Row::RunsOn), "pocket-ui · DSperate");
        press(&mut p, Button::Right);
        assert_eq!(p.value(Row::RunsOn), "WatermelonDS");
        assert_eq!(p.runner, Runner::new("me.magnum.melondualds", ""));
        // Even if phone.labels omits the package, runner_label still resolves to the friendly name.
        assert_eq!(p.runner_label(&Runner::new("me.magnum.melondualds.nightly", "")), "WatermelonDS");
        assert_eq!(p.runner_label(&Runner::new("me.magnum.melondualds.playstore", "")), "WatermelonDS");
        // Save for this game writes the package key for the game without breaking the console default.
        let (edits, _, _) = p.edits(SaveChoice::Game);
        assert!(edits.contains(&("nds[\"Mario Kart DS.nds\"].emulator".into(), Some("me.magnum.melondualds".into()))), "{edits:?}");
        // Save for this console writes nds.emulator=me.magnum.melondualds.
        let (edits, _, _) = p.edits(SaveChoice::Console);
        assert!(edits.contains(&("nds.emulator".into(), Some("me.magnum.melondualds".into()))), "{edits:?}");
    }

    #[test]
    fn phone_n64_keeps_built_in_default_and_offers_external_launchers_by_friendly_name() {
        let phone = crate::play_route::Phone::from_json(
            r#"{"apps": {"n64": [
                {"p": "io.github.gopher64.gopher64", "l": "Gopher64"},
                {"p": "com.joeysretro.joey64", "l": "Joey64"},
                {"p": "org.mupen64plusae.v3.fzurita.pro", "l": "M64Plus FZ Pro"},
                {"p": "org.mupen64plusae.v3.fzurita", "l": "M64Plus FZ"},
                {"p": "com.retroarch.aarch64", "l": "RetroArch"}
            ]}, "cores": ["mupen64plus_next"]}"#,
        );
        let subject = Subject {
            system: "n64".into(),
            system_name: "Nintendo 64".into(),
            game: Some(("Super Mario 64".into(), "Super Mario 64.z64".into())),
            emulators: phone.apps_for("n64").iter().map(|a| app(&a.package)).collect(),
            pocket_core: phone.own_core("n64").map(str::to_string),
            pocket_cores: &[],
            default_override: None,
            others: Vec::new(),
            file_ok: true,
            fell_back: false,
            phone: Some(PhoneSubject {
                labels: phone.apps_for("n64").iter().map(|a| (a.package.clone(), a.label.clone())).collect(),
                own: Some(OwnCore { core: "mupen64plus_next".into(), name: "Nintendo 64".into(), size: 0, present: true, channel_open: false }),
                app_first: false,
                play_on: None,
            }),
        };
        let mut p = EmuChoicePage::new(subject, Cfg::default(), Cfg::default(), |_| true);
        assert_eq!(p.value(Row::RunsOn), "Default (pocket-ui player)");
        for (expected_label, expected_pkg) in [
            ("Gopher64", "io.github.gopher64.gopher64"),
            ("Joey64", "com.joeysretro.joey64"),
            ("M64Plus FZ Pro", "org.mupen64plusae.v3.fzurita.pro"),
            ("M64Plus FZ", "org.mupen64plusae.v3.fzurita"),
            ("RetroArch", "com.retroarch.aarch64"),
        ] {
            press(&mut p, Button::Right);
            assert_eq!(p.value(Row::RunsOn), expected_label);
            assert_eq!(p.runner, Runner::new(expected_pkg, ""));
        }
        // Even if phone.labels omits the package, runner_label still resolves to the friendly name.
        assert_eq!(p.runner_label(&Runner::new("org.mupen64plusae.v3.alpha", "")), "M64Plus FZ");
        // Move back to Joey64 and verify Save for this game and Save for this console edits.
        press(&mut p, Button::Left);
        press(&mut p, Button::Left);
        press(&mut p, Button::Left);
        assert_eq!(p.runner, Runner::new("com.joeysretro.joey64", ""));
        let (edits, _, _) = p.edits(SaveChoice::Game);
        assert!(edits.contains(&("n64[\"Super Mario 64.z64\"].emulator".into(), Some("com.joeysretro.joey64".into()))), "{edits:?}");
        let (edits, _, _) = p.edits(SaveChoice::Console);
        assert!(edits.contains(&("n64.emulator".into(), Some("com.joeysretro.joey64".into()))), "{edits:?}");
    }

    #[test]
    fn phone_gba_offers_gba_ds_with_its_label_and_note_while_keeping_default() {
        let subject = Subject {
            system: "gba".into(),
            system_name: "Game Boy Advance".into(),
            game: Some(("Golden Sun".into(), "Golden Sun.gba".into())),
            emulators: Vec::new(),
            pocket_core: Some("armgba".into()),
            pocket_cores: &["mgba", "armgba", "gba_ds"],
            others: Vec::new(),
            file_ok: true,
            fell_back: false,
            default_override: None,
            phone: Some(PhoneSubject {
                labels: Vec::new(),
                own: Some(OwnCore { core: "armgba".into(), name: String::new(), size: 0, present: true, channel_open: false }),
                app_first: false,
                play_on: None,
            }),
        };
        let mut p = EmuChoicePage::new(subject, Cfg::default(), Cfg::default(), |_| true);
        assert_eq!(p.value(Row::RunsOn), "Default (pocket-ui · arqGBA)");
        let mut labels = vec![p.value(Row::RunsOn)];
        for _ in 0..4 {
            press(&mut p, Button::Right);
            labels.push(p.value(Row::RunsOn));
            if p.value(Row::RunsOn) == "pocket-ui · GBA DS" {
                let note = p.describe(Row::RunsOn).join(" ");
                assert!(note.contains("GBA DS") && note.contains("in-game saves are shared"), "{note}");
                break;
            }
        }
        assert!(labels.contains(&"pocket-ui · GBA DS".to_string()), "{labels:?}");
        assert!(labels.contains(&"pocket-ui · mGBA".to_string()), "{labels:?}");
        // Choosing GBA DS writes pocket-core + core=gba_ds for both console and per-game saves.
        let edits_game = save(&mut p, SaveChoice::Game);
        assert!(edits_game.contains(&("gba[\"Golden Sun.gba\"].emulator".into(), Some("pocket-core".into()))), "{edits_game:?}");
        assert!(edits_game.contains(&("gba[\"Golden Sun.gba\"].core".into(), Some("gba_ds".into()))), "{edits_game:?}");
        let mut p_console = EmuChoicePage::new(
            Subject {
                system: "gba".into(),
                system_name: "Game Boy Advance".into(),
                game: None,
                emulators: Vec::new(),
                pocket_core: Some("armgba".into()),
                pocket_cores: &["mgba", "armgba", "gba_ds"],
                others: Vec::new(),
                file_ok: true,
                fell_back: false,
                default_override: None,
                phone: Some(PhoneSubject {
                    labels: Vec::new(),
                    own: Some(OwnCore { core: "armgba".into(), name: String::new(), size: 0, present: true, channel_open: false }),
                    app_first: false,
                    play_on: None,
                }),
            },
            Cfg::default(),
            Cfg::default(),
            |_| true,
        );
        while p_console.value(Row::RunsOn) != "pocket-ui · GBA DS" {
            press(&mut p_console, Button::Right);
        }
        let edits_console = save(&mut p_console, SaveChoice::Console);
        assert!(edits_console.contains(&("gba.emulator".into(), Some("pocket-core".into()))), "{edits_console:?}");
        assert!(edits_console.contains(&("gba.core".into(), Some("gba_ds".into()))), "{edits_console:?}");
    }

    #[test]
    fn phone_psx_keeps_pcsx_rearmed_default_and_offers_swanstation_by_name() {
        let phone = crate::play_route::Phone::from_json(
            r#"{"apps": {"psx": [{"p": "com.github.stenzek.duckstation", "l": "DuckStation"}]}, "cores": ["pcsx_rearmed", "swanstation"]}"#,
        );
        let subject = Subject {
            system: "psx".into(),
            system_name: "PlayStation".into(),
            game: Some(("Crash Bandicoot".into(), "Crash.chd".into())),
            emulators: phone.apps_for("psx").iter().map(|a| app(&a.package)).collect(),
            pocket_core: phone.own_core("psx").map(str::to_string),
            pocket_cores: &["pcsx_rearmed", "swanstation"],
            default_override: None,
            others: Vec::new(),
            file_ok: true,
            fell_back: false,
            phone: Some(PhoneSubject {
                labels: phone.apps_for("psx").iter().map(|a| (a.package.clone(), a.label.clone())).collect(),
                own: Some(OwnCore { core: "pcsx_rearmed".into(), name: "PlayStation".into(), size: 0, present: true, channel_open: false }),
                app_first: false,
                play_on: None,
            }),
        };
        let mut p = EmuChoicePage::new(subject, Cfg::default(), Cfg::default(), |_| true);
        assert_eq!(p.value(Row::RunsOn), "Default (pocket-ui · PCSX ReARMed)");
        press(&mut p, Button::Right);
        assert_eq!(p.value(Row::RunsOn), "pocket-ui · SwanStation");
        assert_eq!(p.runner, Runner::new(emu_choice::POCKET_CORE, "swanstation"));
        let (game_edits, _, _) = p.edits(SaveChoice::Game);
        assert!(game_edits.contains(&("psx[\"Crash.chd\"].emulator".into(), Some(emu_choice::POCKET_CORE.into()))), "{game_edits:?}");
        assert!(game_edits.contains(&("psx[\"Crash.chd\"].core".into(), Some("swanstation".into()))), "{game_edits:?}");
        let (console_edits, _, _) = p.edits(SaveChoice::Console);
        assert!(console_edits.contains(&("psx.emulator".into(), Some(emu_choice::POCKET_CORE.into()))), "{console_edits:?}");
        assert!(console_edits.contains(&("psx.core".into(), Some("swanstation".into()))), "{console_edits:?}");
        press(&mut p, Button::Right);
        assert_eq!(p.value(Row::RunsOn), "DuckStation");
        assert_eq!(p.runner, Runner::new("com.github.stenzek.duckstation", ""));
    }

    #[test]
    fn phone_3ds_and_dolphin_keep_standalone_default_and_offer_downloadable_built_in_core() {
        for (system, sys_name, file, pkg, app_label, core, core_label_str, offer_name, offer_size) in [
            ("3ds", "Nintendo 3DS", "Kart7.3ds", "org.azahar_emu.azahar", "Azahar", "azahar", "pocket-ui · Azahar", "Nintendo 3DS", 12_000_000u64),
            ("gamecube", "GameCube", "Melee.rvz", "org.dolphinemu.dolphinemu", "Dolphin Emulator", "dolphin", "pocket-ui · Dolphin", "GameCube / Wii", 10_000_000u64),
            ("wii", "Wii", "Galaxy.rvz", "org.dolphinemu.dolphinemu", "Dolphin Emulator", "dolphin", "pocket-ui · Dolphin", "GameCube / Wii", 10_000_000u64),
        ] {
            let pocket_cores: &'static [&'static str] = if core == "azahar" { &["azahar"] } else { &["dolphin"] };
            let subject = Subject {
                system: system.into(),
                system_name: sys_name.into(),
                game: Some((file.into(), file.into())),
                emulators: vec![app(pkg)],
                pocket_core: Some(core.into()),
                pocket_cores,
                default_override: None,
                others: Vec::new(),
                file_ok: true,
                fell_back: false,
                phone: Some(PhoneSubject {
                    labels: vec![(pkg.into(), app_label.into())],
                    own: Some(OwnCore { core: core.into(), name: offer_name.into(), size: offer_size, present: false, channel_open: true }),
                    app_first: true,
                    play_on: None,
                }),
            };
            let mut p = EmuChoicePage::new(subject, Cfg::default(), Cfg::default(), |_| true);
            assert_eq!(p.value(Row::RunsOn), format!("Default ({app_label})"), "{system}");
            assert_eq!(p.rows(), [Row::RunsOn, Row::Save], "{system}: no download row while standalone app is selected");
            press(&mut p, Button::Right);
            assert_eq!(p.value(Row::RunsOn), core_label_str, "{system}");
            assert_eq!(p.rows(), [Row::RunsOn, Row::Download, Row::Save], "{system}: download row appears for optional core");
            let (edits, _, _) = p.edits(SaveChoice::Console);
            assert!(edits.contains(&(format!("{system}.emulator"), Some(emu_choice::POCKET_CORE.into()))), "{system}: {edits:?}");
            assert!(edits.contains(&(format!("{system}.core"), Some(core.into()))), "{system}: {edits:?}");
        }
    }

    #[test]
    fn phone_play_on_row_shows_only_on_dual_screen_and_hides_for_split_systems_and_gba_ds() {
        use crate::second_display::PlayOn;
        // Single-screen Android (`play_on: None`): no Play on row.
        let single = Subject {
            system: "snes".into(),
            system_name: "Super Nintendo".into(),
            game: None,
            emulators: Vec::new(),
            pocket_core: Some("snes9x".into()),
            pocket_cores: &[],
            others: Vec::new(),
            file_ok: true,
            fell_back: false,
            default_override: None,
            phone: Some(PhoneSubject {
                labels: Vec::new(),
                own: Some(OwnCore { core: "snes9x".into(), name: String::new(), size: 0, present: true, channel_open: false }),
                app_first: false,
                play_on: None,
            }),
        };
        let p_single = EmuChoicePage::new(single, Cfg::default(), Cfg::default(), |_| true);
        assert!(!p_single.rows().contains(&Row::PlayOn), "single-screen Android hides Play on");

        // Dual-screen Android on SNES: Play on row appears, toggles Top <-> Lower, marks unsaved, emits save choice.
        let dual_snes = Subject {
            system: "snes".into(),
            system_name: "Super Nintendo".into(),
            game: None,
            emulators: Vec::new(),
            pocket_core: Some("snes9x".into()),
            pocket_cores: &[],
            others: Vec::new(),
            file_ok: true,
            fell_back: false,
            default_override: None,
            phone: Some(PhoneSubject {
                labels: Vec::new(),
                own: Some(OwnCore { core: "snes9x".into(), name: String::new(), size: 0, present: true, channel_open: false }),
                app_first: false,
                play_on: Some(PlayOn::Top),
            }),
        };
        let mut p = EmuChoicePage::new(dual_snes, Cfg::default(), Cfg::default(), |_| true);
        assert_eq!(p.rows(), [Row::RunsOn, Row::PlayOn, Row::Save]);
        assert_eq!(p.value(Row::PlayOn), "Top screen");
        assert!(!p.unsaved());
        press(&mut p, Button::Down);
        assert_eq!(p.row(), Row::PlayOn);
        press(&mut p, Button::Right);
        assert_eq!(p.value(Row::PlayOn), "Lower screen");
        assert!(p.unsaved());
        let _ = save(&mut p, SaveChoice::Console);
        assert_eq!(p.take_play_on_save(), Some((SaveChoice::Console, PlayOn::Lower)));
        assert!(!p.unsaved());

        // Dual-screen Android on NDS: Play on is hidden even when play_on is Some.
        let dual_nds = Subject {
            system: "nds".into(),
            system_name: "Nintendo DS".into(),
            game: None,
            emulators: Vec::new(),
            pocket_core: Some("melondsds".into()),
            pocket_cores: crate::ds::CORES,
            others: Vec::new(),
            file_ok: true,
            fell_back: false,
            default_override: None,
            phone: Some(PhoneSubject {
                labels: Vec::new(),
                own: Some(OwnCore { core: "melondsds".into(), name: String::new(), size: 0, present: true, channel_open: false }),
                app_first: false,
                play_on: Some(PlayOn::Top),
            }),
        };
        let p_nds = EmuChoicePage::new(dual_nds, Cfg::default(), Cfg::default(), |_| true);
        assert!(!p_nds.rows().contains(&Row::PlayOn), "NDS must hide Play on");

        // Dual-screen Android on GBA: Play on is visible on arqGBA and disappears dynamically when switching to GBA DS!
        let dual_gba = Subject {
            system: "gba".into(),
            system_name: "Game Boy Advance".into(),
            game: None,
            emulators: Vec::new(),
            pocket_core: Some("armgba".into()),
            pocket_cores: &["mgba", "armgba", "gba_ds"],
            others: Vec::new(),
            file_ok: true,
            fell_back: false,
            default_override: None,
            phone: Some(PhoneSubject {
                labels: Vec::new(),
                own: Some(OwnCore { core: "armgba".into(), name: String::new(), size: 0, present: true, channel_open: false }),
                app_first: false,
                play_on: Some(PlayOn::Top),
            }),
        };
        let mut p_gba = EmuChoicePage::new(dual_gba, Cfg::default(), Cfg::default(), |_| true);
        assert!(p_gba.rows().contains(&Row::PlayOn), "GBA on arqGBA offers Play on");
        while p_gba.value(Row::RunsOn) != "pocket-ui · GBA DS" {
            press(&mut p_gba, Button::Right);
        }
        assert!(!p_gba.rows().contains(&Row::PlayOn), "switching GBA to GBA DS hides Play on");
    }

    #[test]
    fn untouched_game_play_on_override_is_not_written_as_console_default_on_emulator_change() {
        use crate::second_display::PlayOn;
        // Game with existing per-game `Play on = Lower` override on a dual-screen Android handheld.
        let subject = Subject {
            system: "snes".into(),
            system_name: "Super Nintendo".into(),
            game: Some(("Super Metroid".into(), "Super Metroid.sfc".into())),
            emulators: Vec::new(),
            pocket_core: Some("snes9x".into()),
            pocket_cores: &["snes9x", "bsnes"],
            others: Vec::new(),
            file_ok: true,
            fell_back: false,
            default_override: None,
            phone: Some(PhoneSubject {
                labels: vec![("com.retroarch".into(), "RetroArch".into())],
                own: Some(OwnCore { core: "snes9x".into(), name: String::new(), size: 0, present: true, channel_open: false }),
                app_first: false,
                play_on: Some(PlayOn::Lower),
            }),
        };
        let mut p = EmuChoicePage::new(subject, Cfg::default(), Cfg::default(), |_| true);
        assert_eq!(p.value(Row::PlayOn), "Lower screen");
        // Change ONLY the emulator (Runs on), leave Play on untouched, save "For this console".
        assert_eq!(p.row(), Row::RunsOn);
        press(&mut p, Button::Right);
        assert!(p.unsaved());
        let _ = save(&mut p, SaveChoice::Console);
        assert_eq!(p.take_play_on_save(), None, "untouched game Play on override must NOT become console default");

        // Explicitly changing Play on emits the save target.
        while p.row() != Row::PlayOn {
            press(&mut p, Button::Down);
        }
        assert_eq!(p.row(), Row::PlayOn);
        press(&mut p, Button::Right);
        assert_eq!(p.value(Row::PlayOn), "Top screen");
        let _ = save(&mut p, SaveChoice::Game);
        assert_eq!(p.take_play_on_save(), Some((SaveChoice::Game, PlayOn::Top)));

        // Write failure reloads the real stored value and surfaces an error note (and prevents closing).
        p.closing = true;
        p.sync_play_on(PlayOn::Lower, false);
        assert_eq!(p.play_on, PlayOn::Lower);
        assert_eq!(p.value(Row::PlayOn), "Lower screen");
        assert!(!p.closing, "failed write must keep page open so the error note is visible");
        assert!(p.note.as_deref().is_some_and(|n| n.contains("Couldn't save")), "{:?}", p.note);

        // Restore defaults explicitly requests clearing Play on even when already Top.
        p.sync_play_on(PlayOn::Top, true);
        let _ = save(&mut p, SaveChoice::Defaults);
        assert_eq!(p.take_play_on_save(), Some((SaveChoice::Defaults, PlayOn::Top)));
    }
}
