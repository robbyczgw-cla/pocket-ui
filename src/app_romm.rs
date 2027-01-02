//! Part of the pocket-ui binary: the App's side of `pocket_ui::romm` and `pocket_ui::romm_page` (docs/ROMM.md).
//! Settings → Games → RomM with its pairing screen (the code, a QR code of RomM's approval page), the list's refresh (after
//! pairing, from the page, and once a while after each start when online), and a RomM game's download at its first start:
//! the launch's preparation fetches it (`app_launch::prepare`) while the start's scene runs, with its bar over the scene
//! as Java's first load has (`app_loading`), and B stops it. Every request runs on a thread; the UI thread hands work over
//! and paints.
//!
//! Save sync (`romm_saves`, docs/ROMM.md "Saves"): a RomM game's save is synced right before it starts (at most
//! [`SAVES_BEFORE_START`]; the start's note says what came) and after it ends (the shelf's line); saves that couldn't
//! go up go with the next sync, and after each read of the list. While it is on, Pocket Sync leaves RomM's games alone.
//!
//! BIOS files (`romm_bios`): after the first download of a system's game its BIOS files come before it starts (at most
//! [`BIOS_BEFORE_START`]; later ones land while it plays), and Download BIOS files on the page fetches every missing one.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use pocket_ui::gfx::Canvas;
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::romm::{self, Account, Catalog, Entry, Failure, Progress};
use pocket_ui::romm_download::{self, BatchProgress, BatchSheet, RunReport, SheetMode, SheetOut};
use pocket_ui::romm_pairing::{Slot, Verified};
use pocket_ui::romm_saves::{self, choice};
use pocket_ui::romm_states;
use pocket_ui::romm_moment::{Launch, Step, SAVES_BEFORE_START, WAKE_GRACE};
use pocket_ui::romm_page::{self, Action, ChoiceAct, ChoiceEnd, Event, Row, RommPage, SaveChoice, Summary, View};
use pocket_ui::text::Face;
use pocket_ui::touch::Area;

use super::{App, SettingsPage, UserEvent, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD};

/// The name in Settings (a product's name: the same in every language).
pub(crate) const SETTINGS_NAME: &str = "RomM";
/// The typed address before it is paired, in `<data>/romm/`.
const SERVER_FILE: &str = "server";
/// After a start, the list is read again this long after the first frame (when paired and online, no game running).
const REFRESH_AFTER_START: Duration = Duration::from_secs(40);
/// The longest a first download's start waits for its system's BIOS files from RomM; the rest land while it plays.
const BIOS_BEFORE_START: Duration = Duration::from_secs(15);
const ROUTE_POLL: Duration = Duration::from_millis(50);

/// News from the threads.
#[derive(Debug)]
pub(crate) enum RommNews {
    Page(Event),
    /// Paired: the account and its token (already kept on the card by the thread).
    Paired(Box<Result<Verified, Failure>>, Slot),
    /// The list was read (and kept), or why not.
    Listed(u64, Result<Arc<Catalog>, Failure>),
    /// Covers came from RomM: the shelf looks again.
    Covers,
    /// Time for the list's read after a start.
    StartRefresh,
    /// A warning was on the shelf its time: the next waiting one may come.
    NextWarning,
    /// Unpaired: the account, token and list are gone from the card; the shelf is read again.
    Forgotten,
    /// A game's save sync ended (after the game, or a waiting save's): the shelf's line (the book is read from the card).
    Saves { line: Option<String>, came: bool },
    /// Box art for was decided by a new pairing's first list (`romm_shelf::Prefs::decide`).
    Shelf(pocket_ui::romm_shelf::Prefs),
    /// Show games changed and is kept: the shelf is read again.
    Rescan,
    /// Box art from RomM first was switched on and is kept: games without box art get RomM's covers now.
    FirstOn,
    /// A card's art couldn't start (another art download ran): the card may ask again.
    CardArtLater(PathBuf),
    /// A count of the page (`App::romm_count`, its number): the sizes, and the pictures Delete art would remove.
    Counted(u64, romm_page::Sizes, Vec<pocket_ui::romm_shelf::ArtFile>),
    /// A read of the library ended (changed or not).
    ScanDone,
    /// Installs sent from RomM's web page (`app_romm_installs`).
    Installs(super::app_romm_installs::News),
    /// One game in a background single or shelf download landed on disk.
    BatchGameDone { path: PathBuf, fresh: bool },
    /// Periodic progress wake for an active background RomM download.
    BatchTick,
    /// A background single or shelf RomM download finished: its report, and which run it was (`RommUi::batch_gen`).
    BatchDone(Box<RunReport>, u64),
    /// A manual single-game save sync from a game card finished.
    ManualSyncDone { path: PathBuf, line: String, is_error: bool, came: bool },
    /// A look at a game's two saves ended, or a choice between them (`ChoiceUi`).
    Choice(Box<ChoiceNews>),
    /// Where RomM's save of the open choice came from.
    ChoiceFrom(u64, String),
    /// Background computation of RomM-owned save paths finished (`romm_saves_owned_update`).
    SavesOwned { gen: u64, found: Result<OwnedGames, OwnedUnknown> },
    /// Background scan of pending save/state retries finished (`romm_saves_retry`).
    RetryReady { wake: Option<Arc<romm_saves::Wake>>, candidates: Vec<(String, PathBuf)>, dirs: Arc<Vec<pocket_ui::library::SysInfo>> },
}

/// The games whose saves are RomM's, and RomM's list where it had to be read again for them ([`OwnedAsk`]).
#[derive(Debug)]
pub(crate) struct OwnedGames {
    pub(crate) games: Vec<PathBuf>,
    catalog: Option<Arc<Catalog>>,
}

/// Why it can't be told which games' saves are RomM's.
#[derive(Debug, PartialEq)]
pub(crate) struct OwnedUnknown {
    why: String,
    /// A new list from the server may tell; no new list mends a damaged `es_systems.cfg`.
    ask_server: bool,
}

/// What a worker needs to say which games' saves are RomM's.
pub(crate) struct OwnedAsk {
    pub(crate) gen: u64,
    /// The pairing as RomM's page has it, never read again: a read that fails is no "not paired".
    account: Account,
    /// None: RomM's list on the card could not be read; the worker reads it again.
    catalog: Option<Arc<Catalog>>,
}

impl OwnedAsk {
    /// The games, or why they can't be told: an unreadable list is never an empty one.
    pub(crate) fn run(self, data_dir: &Path, es: &Path, shown: &[PathBuf], hidden: &[PathBuf]) -> Result<OwnedGames, OwnedUnknown> {
        let (cat, again) = match self.catalog {
            Some(cat) => (cat, None),
            None => {
                // There was one: gone now, or of a pairing that can't be read, says nothing about its games.
                let read = romm::read_catalog(data_dir, &self.account).and_then(|c| c.ok_or_else(|| "no list for this pairing any more".to_string()));
                let cat = Arc::new(read.map_err(|why| OwnedUnknown { why, ask_server: true })?);
                (cat.clone(), Some(cat))
            }
        };
        Ok(OwnedGames { games: compute_romm_owned_games(&cat, es, shown, hidden)?, catalog: again })
    }
}

/// State of a manual single-game save sync started from a game card.
enum ManualSyncState {
    Running(PathBuf),
    Done { path: PathBuf, line: String },
}

/// The choice between two saves of a game (`romm_saves::choice`), open over its card.
struct ChoiceUi {
    page: SaveChoice,
    path: PathBuf,
    job: Arc<SaveSync>,
    /// Which opening it is: news of one closed since changes nothing on the screen.
    gen: u64,
    /// The player went back.
    stop: Arc<AtomicBool>,
}

#[derive(Debug)]
pub(crate) struct ChoiceNews {
    gen: u64,
    path: PathBuf,
    end: ChoiceEnd,
    /// A save or Continue here was replaced.
    came: bool,
}

/// One RomM game's save sync: the way to RomM and where the save is (`romm_saves`). Made on the UI thread, run on a
/// worker.
pub(crate) struct SaveSync {
    rom_id: u64,
    /// The game's name, for the lines.
    game: String,
    /// The game's system and file: where its save is is found when the sync runs (on Android only once the game is on
    /// the card, after its first download).
    system: String,
    path: PathBuf,
    /// Closed while a game runs or starts (the App's one, `RommUi::gate`).
    gate: Arc<romm_saves::Gate>,
    /// The Sync saves switch as the page has it this moment (`RommUi::on`): off stops a sync under way before it writes.
    on: Arc<AtomicBool>,
    /// RomM's files of the game (start file first) with their sizes and MD5s: only RomM's game gets RomM's save
    /// (`romm_saves::is_romms_file`).
    files: Vec<romm_saves::GameFile>,
    /// Exact launched ROM file hint so RomM 5.5+ save channels bind to that file when a ROM has multiple files.
    rom_file: romm_saves::RomFileHint,
    /// Non-archive ROM extensions for this system so archive inner-MD5 verification selects the exact entry launch picks.
    wanted_exts: Vec<String>,
    server: String,
    token: String,
    device_id: Option<String>,
    data: PathBuf,
    /// What the sync before the start did, for the start's note.
    before: std::sync::Mutex<Option<romm_saves::Outcome>>,
    /// This start downloaded the game from RomM a moment ago: it is RomM's file whatever the note of it
    /// (`romm_saves::note_romms_file`, written on a thread) says yet. RomM's checksum may not be of the file as it lands
    /// (a zipped game's is of the ROM inside), so without this the first start skipped the save another Pocket left.
    just_downloaded: AtomicBool,
    /// Core playing this game on pocket-core when known, sent in RomM 5.5+ snapshots so RomM's bridge and other
    /// clients recognize the core instead of seeing an unknown frontend name.
    core: Option<String>,
    /// Before a start: what will play it (the emulator, the core) and the recent games' mark of its Continue, for the
    /// Continue sync (`romm_states::before_start`).
    runner: Option<(String, String, Option<pocket_ui::frozen::Mark>)>,
    /// After a game: the core of the session that ended and when it began (seconds since 1970), so the Continue it kept
    /// goes up (`romm_states::note_session`).
    session: Option<(String, u64)>,
    /// What the Continue sync before the start did, for the start's note.
    before_continue: std::sync::Mutex<Option<romm_states::Down>>,
    /// One stop flag for the route, save and Continue. An install publishes its result before releasing the gate.
    launch: romm_saves::LaunchSave,
    wake: Option<Arc<romm_saves::Wake>>,
    awake: Instant,
    network: Arc<pocket_ui::net_state::NetState>,
    wait_thread: std::sync::OnceLock<std::thread::Thread>,
    waiting: AtomicBool,
    syncing: AtomicBool,
}

impl SaveSync {
    /// Only RomM's game itself syncs (`romm_saves::is_romms_file`), its save and its Continue.
    fn romms_file(&self) -> bool {
        if self.just_downloaded.load(Ordering::Acquire) {
            return true;
        }
        let wanted: Vec<&str> = self.wanted_exts.iter().map(String::as_str).collect();
        romm_saves::is_romms_file(&self.data, self.rom_id, &self.files, &wanted)
    }

    fn run(&self) -> romm_saves::Outcome {
        self.run_report().outcome
    }

    fn run_report(&self) -> romm_saves::SyncReport {
        if !self.romms_file() {
            println!("romm: no save sync for {}: it isn't RomM's file", self.path.display());
            return romm_saves::SyncReport { outcome: romm_saves::Outcome::Same, unsynced: romm_saves::UnsyncedSaves::None };
        }
        let Some(place) = save_place(&self.system, &self.game, &self.path) else {
            println!("romm: no save sync for {}: its emulator keeps its saves its own way", self.path.display());
            return romm_saves::SyncReport { outcome: romm_saves::Outcome::Same, unsynced: romm_saves::UnsyncedSaves::None };
        };
        let r = self.with_ctx(|ctx| match &self.wake {
            Some(pass) => romm_saves::sync_wake(ctx, self.rom_id, Some(&self.rom_file), &*place, pass),
            None if self.runner.is_none() => romm_saves::sync_game_report(ctx, self.rom_id, Some(&self.rom_file), &*place),
            None => romm_saves::sync_launch(ctx, self.rom_id, Some(&self.rom_file), &*place, &self.launch),
        });
        if r.unsynced != romm_saves::UnsyncedSaves::None {
            println!("romm: save of {} (game {}): {:?} (unsynced on RomM: {:?})", place.name(), self.rom_id, r.outcome, r.unsynced);
        } else {
            println!("romm: save of {} (game {}): {:?}", place.name(), self.rom_id, r.outcome);
        }
        r
    }

    /// The way to RomM for one of this game's syncs.
    fn with_ctx<T>(&self, f: impl FnOnce(&romm_saves::Ctx) -> T) -> T {
        let net = pocket_ui::romm_net::system();
        // Still wanted when it runs: the same pairing, allowed to keep saves, the switch on (asked under the sync's lock).
        let wanted = || {
            self.on.load(Ordering::Acquire)
                && romm::account(&self.data).is_some_and(|a| a.server == self.server && a.saves)
                && romm::token(&self.data).as_deref() == Some(self.token.as_str())
                && romm_saves::Book::load(&self.data).on != Some(false)
        };
        let emulator = self.core.as_deref().filter(|c| !c.is_empty()).unwrap_or("pocket-ui");
        let ctx = romm_saves::Ctx {
            net: &*net,
            server: &self.server,
            token: &self.token,
            device_id: self.device_id.as_deref(),
            data_dir: &self.data,
            emulator,
            wanted: &wanted,
            gate: &self.gate,
        };
        f(&ctx)
    }

    /// The in-game save here as the Continue sync names it (`romm_states::save_word`), and whether RomM has that very
    /// save (the save sync agreed on it). None when the game's save has no place pocket-ui knows.
    fn save_here(&self) -> Option<(String, bool)> {
        let place = save_place(&self.system, &self.game, &self.path)?;
        let bytes = place.read().ok()?;
        let word = romm_states::save_word(bytes.as_ref().map(|(b, _)| b.as_slice()));
        let on_romm = romm_saves::Book::load(&self.data).save_on_romm(self.rom_id, &word);
        Some((word, on_romm))
    }

    /// Before the start, after the save sync: RomM's Continue of the core this start plays with, when it is newer.
    fn continue_down(&self) -> Option<romm_states::Down> {
        self.continue_down_report().map(|r| r.down)
    }

    fn continue_down_report(&self) -> Option<romm_states::DownReport> {
        let (emulator, core, mark) = self.runner.as_ref()?;
        if emulator != romm_states::EMULATOR || !self.romms_file() || pocket_ui::achievements::hardcore::skips_moments(&self.system, &self.path) {
            return None;
        }
        let moments = moments_place(&self.system, &self.path, core)?;
        let (save, _) = self.save_here()?;
        let d = self.with_ctx(|ctx| romm_states::before_start_report(ctx, self.rom_id, Some(&self.rom_file), core, &moments, mark.as_ref(), &save, &self.launch.stop));
        if d.foreign_states > 0 {
            println!("romm: Continue of game {} for {core}: {:?} ({} unmanaged state(s) on RomM)", self.rom_id, d.down, d.foreign_states);
        } else {
            println!("romm: Continue of game {} for {core}: {:?}", self.rom_id, d.down);
        }
        Some(d)
    }

    /// After a game (or a waiting one's turn): the Continue the session kept goes up once its save is on RomM.
    fn continue_up(&self) -> romm_states::Up {
        if !self.romms_file() {
            return romm_states::Up::Nothing;
        }
        if let Some((core, started)) = &self.session {
            if let Some(m) = moments_place(&self.system, &self.path, core) {
                romm_states::note_session(&self.data, self.rom_id, core, &m, *started);
            }
        }
        let Some((save, on_romm)) = self.save_here() else { return romm_states::Up::Nothing };
        let (system, path) = (self.system.clone(), self.path.clone());
        let u = self.with_ctx(|ctx| romm_states::send_pending_for(ctx, self.rom_id, Some(&self.rom_file), &|core| moments_place(&system, &path, core), &save, on_romm));
        if u != romm_states::Up::Nothing {
            println!("romm: Continue of game {} up: {u:?}", self.rom_id);
        }
        u
    }

    /// One clock for the route, the save and the optional Continue. B stops
    /// waiting for any of the three without cancelling the game itself.
    fn before_start(self: &Arc<Self>) {
        if self.gate.ticket().is_none() {
            return;
        }
        let began = Instant::now();
        let online = route_now();
        let awake = began.saturating_duration_since(self.awake);
        let (wifi, configured) = if !online && awake < WAKE_GRACE {
            wifi_at_launch(&self.network)
        } else {
            (false, false)
        };
        let resume = (online || (wifi && configured)) && self.runner.as_ref().is_some_and(|(emulator, core, _)| {
            emulator == romm_states::EMULATOR && romm_states::valid_core(core)
                && pocket_ui::settings::romm_states(&self.data)
                && !pocket_ui::achievements::hardcore::skips_moments(&self.system, &self.path)
        });
        let launch = Launch::new(awake, wifi, configured, resume);
        let _ = self.wait_thread.set(std::thread::current());
        let left = launch_route(launch, || began.elapsed(), || online || route_now(), &self.launch.stop, &self.waiting, std::thread::park_timeout);
        self.syncing.store(left.is_some(), Ordering::Release);
        self.waiting.store(false, Ordering::Release);
        let Some(left) = left else {
            *self.before.lock().unwrap_or_else(|e| e.into_inner()) = Some(romm_saves::Outcome::Waiting(Failure::Unreachable));
            return;
        };
        self.sync_before_launch(Instant::now() + left);
        self.syncing.store(false, Ordering::Release);
    }

    fn sync_before_launch(self: &Arc<Self>, deadline: Instant) {
        let save_deadline = deadline.min(Instant::now() + SAVES_BEFORE_START);
        let (tx, rx) = std::sync::mpsc::channel();
        let (ctx_tx, ctx_rx) = std::sync::mpsc::channel();
        let me = self.clone();
        spawn("romm-save-start", move || {
            let o = me.run();
            let late = matches!(o, romm_saves::Outcome::Late);
            if tx.send(o).is_ok() && !late && !me.launch.stop.load(Ordering::Acquire) {
                if let Some(d) = me.continue_down() {
                    let _ = ctx_tx.send(d);
                }
            }
        });
        let o = self.launch.outcome(self.receive(&rx, save_deadline));
        let late = matches!(o, romm_saves::Outcome::Late);
        *self.before.lock().unwrap_or_else(|e| e.into_inner()) = Some(o);
        if !late && self.runner.is_some() {
            let d = self.receive(&ctx_rx, deadline).or_else(|| self.launch.stop.load(Ordering::Acquire).then_some(romm_states::Down::Late));
            *self.before_continue.lock().unwrap_or_else(|e| e.into_inner()) = d;
        }
    }

    fn receive<T>(&self, rx: &std::sync::mpsc::Receiver<T>, deadline: Instant) -> Option<T> {
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || self.launch.stop.load(Ordering::Acquire) {
                self.launch.stop.store(true, Ordering::Release);
                self.gate.close();
                return rx.try_recv().ok();
            }
            match rx.recv_timeout(left.min(Duration::from_millis(10))) {
                Ok(value) => return Some(value),
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return None,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }

    /// The start's note: what the sync before it did, when that is worth a word.
    pub(crate) fn start_note(&self) -> Option<String> {
        let o = self.before.lock().unwrap_or_else(|e| e.into_inner()).clone()?;
        let cont = self.before_continue.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let book = romm_saves::Book::load(&self.data);
        let waits = book.games.get(&self.rom_id).is_some_and(|b| b.waiting);
        romm_page::start_note_with_continue_in(pocket_ui::i18n::current(), &o, cont.as_ref(), &self.game, waits, HISTORY)
    }

    /// After the game (or a waiting save's turn): the sync, then the book and the line for the shelf.
    fn after(&self) -> RommNews {
        let o = self.run();
        if self.wake.as_ref().is_some_and(|pass| pass.cancelled()) {
            return RommNews::Saves { line: None, came: false };
        }
        // The sync after the game ran: the game's "played" mark goes (a game that started meanwhile keeps it).
        if !matches!(o, romm_saves::Outcome::Late) {
            romm_saves::clear_played(&self.data, self.rom_id);
        }
        let synced = matches!(o, romm_saves::Outcome::Sent | romm_saves::Outcome::Fetched { .. } | romm_saves::Outcome::KeptOurs | romm_saves::Outcome::KeptTheirs { .. } | romm_saves::Outcome::KeptAside);
        let mut first = false;
        // The book is written only after a sync that did something (one refused after unpairing writes nothing).
        let book = if synced {
            romm_saves::update_book(&self.data, |b| {
                first = !b.told;
                b.told = true;
            })
        } else {
            romm_saves::Book::load(&self.data)
        };
        let waits = book.games.get(&self.rom_id).is_some_and(|b| b.waiting);
        // The Continue goes after its save (not after a sync that a starting game cut short).
        let up = if self.wake.is_some() || matches!(o, romm_saves::Outcome::Late) { romm_states::Up::Nothing } else { self.continue_up() };
        let line = romm_page::after_game_line(&o, &up, first, waits, HISTORY, &self.game);
        let came = matches!(o, romm_saves::Outcome::Fetched { .. } | romm_saves::Outcome::KeptTheirs { .. });
        RommNews::Saves { line, came }
    }

    /// Whether RomM can be asked at all: said at once instead of after a wait.
    fn online() -> bool {
        pocket_ui::device::android_profile() || pocket_ui::proc::mock() || has_route()
    }

    /// The two saves the player has to choose from, when there are two.
    fn choice_open(&self) -> Option<choice::Seen> {
        choice::open(&self.data, self.rom_id, &*save_place(&self.system, &self.game, &self.path)?)
    }

    /// The two saves for the choice's page, and whether a save came meanwhile.
    fn choice_look(&self) -> (ChoiceEnd, bool) {
        let mut came = false;
        let end = romm_page::choice_look(&|| self.choice_open(), &mut || {
            let (line, is_error, c) = self.manual();
            came |= c;
            (line, is_error)
        });
        (end, came)
    }

    /// Carries out what the player chose for what was `seen`.
    fn choose(&self, seen: &choice::Seen, pick: choice::Choice, stop: &AtomicBool) -> (ChoiceEnd, bool) {
        let done = if !Self::online() {
            choice::Resolved::Offline(Failure::Unreachable)
        } else if !self.romms_file() {
            choice::Resolved::Failed("the file isn't RomM's any more".into())
        } else if let Some(place) = save_place(&self.system, &self.game, &self.path) {
            self.with_ctx(|ctx| choice::resolve(ctx, self.rom_id, Some(&self.rom_file), &*place, seen, pick, stop))
        } else {
            choice::Resolved::Failed("the save has no place here".into())
        };
        println!("romm: {pick:?} chosen for game {}: {done:?}", self.rom_id);
        let mut came = done == choice::Resolved::Done && pick == choice::Choice::Romms;
        let end = romm_page::choice_end(&done, pick, HISTORY, &|| self.choice_open(), &mut || {
            let (line, is_error, c) = self.manual();
            came |= c;
            (line, is_error)
        });
        (end, came)
    }

    /// The handheld RomM's save came from, as the choice names it.
    fn choice_from(&self, seen: &choice::Seen) -> Option<String> {
        let device = seen.conflict.remote.device.as_deref()?;
        if self.device_id.as_deref() == Some(device) {
            return Some("From this Pocket".into());
        }
        if !Self::online() {
            return None;
        }
        let name = self.with_ctx(|ctx| romm_saves::device_name(ctx.net, ctx.server, ctx.token, device, ctx.device_id))?;
        Some(format!("From {}", pocket_ui::i18n::keep_name(&name)))
    }

    /// Manual single-game save sync triggered from the game's card: syncs only this game's battery save and Continue
    /// state, returning `(message, is_error, came)`.
    fn manual(&self) -> (String, bool, bool) {
        if !Self::online() {
            return (Failure::Unreachable.words(), true, false);
        }
        if !self.romms_file() {
            return ("This file doesn't match RomM's game.".into(), true, false);
        }
        if save_place(&self.system, &self.game, &self.path).is_none() {
            return ("Save sync isn't available for this game.".into(), true, false);
        }
        let report = self.run_report();
        let o = report.outcome;
        if !matches!(o, romm_saves::Outcome::Late) {
            romm_saves::clear_played(&self.data, self.rom_id);
        }
        let synced = matches!(
            o,
            romm_saves::Outcome::Sent
                | romm_saves::Outcome::Fetched { .. }
                | romm_saves::Outcome::KeptOurs
                | romm_saves::Outcome::KeptTheirs { .. }
                | romm_saves::Outcome::KeptAside
        );
        if synced {
            romm_saves::update_book(&self.data, |b| b.told = true);
        }
        if matches!(
            o,
            romm_saves::Outcome::Late
                | romm_saves::Outcome::Waiting(_)
                | romm_saves::Outcome::NotFetched(_)
                | romm_saves::Outcome::Failed(_)
        ) {
            let (line, is_error) = romm_page::manual_sync_line(&o, &romm_states::Up::Nothing, None, HISTORY);
            return (line, is_error, false);
        }
        let up = self.continue_up();
        let down = self.continue_down_report();
        let reported = romm_saves::manual_outcome(o.clone(), &romm_saves::Book::load(&self.data), self.rom_id);
        let (line, is_error) = romm_page::manual_sync_line_for(&reported, report.unsynced, &up, down.as_ref(), HISTORY);
        let came = matches!(o, romm_saves::Outcome::Fetched { .. } | romm_saves::Outcome::KeptTheirs { .. })
            || matches!(down.as_ref().map(|d| &d.down), Some(romm_states::Down::Came));
        (line, is_error, came)
    }
}

/// Where a save RomM's newer one replaced is kept: the game card's Older saves (the save history), or on Android a
/// backup folder.
const HISTORY: bool = !cfg!(target_os = "android");

/// Where a game's battery save is on this Pocket, as pocket-core writes it, and how RomM's goes there: the save history's
/// way on a card (`romm_saves::HistoryPlace`), Android's player's folder with a backup first (`romm_saves::BackupPlace`).
/// None for a game whose emulator keeps its saves its own way (a standalone emulator, ScummVM).
fn save_place(system: &str, name: &str, path: &Path) -> Option<Box<dyn romm_saves::Place>> {
    #[cfg(not(target_os = "android"))]
    {
        let t = pocket_ui::save_history_page::target_for_game(system, name, path)?;
        // DS with a DraStic `.dsv` (or an older `.srm`) still beside it: pocket-core takes that one in (`dsv`), and the
        // `.sav` it writes then carries the time of the import, not of the play. Such a game doesn't sync: neither RomM's
        // save over the DraStic one, nor the old DraStic progress over RomM's newer save.
        if system == "nds" && legacy_ds_save(&t.sram_path) {
            return None;
        }
        Some(Box::new(romm_saves::HistoryPlace {
            history_root: pocket_ui::save_history::default_root(),
            save_root: pocket_ui::save_history::default_save_root(),
            states_dir: pocket_ui::slots::states_dir(),
            system: system.to_string(),
            rom_stem: t.rom_stem,
            sram_path: t.sram_path,
        }))
    }
    #[cfg(target_os = "android")]
    {
        let _ = name;
        let (sram_path, states) = android_places(system, path)?;
        let backups = super::app_android::pocket_sync_layout().keyed()?.backups.clone();
        Some(Box::new(romm_saves::BackupPlace { sram_path, backups, states }))
    }
}

/// Where `core` keeps the game's Continue moments as pocket-core (on Android its player) writes them
/// (`romm_states::Moments`). None where the game's files have no place pocket-ui knows.
fn moments_place(system: &str, path: &Path, core: &str) -> Option<romm_states::Moments> {
    #[cfg(not(target_os = "android"))]
    {
        // DS and Game Boy Advance moments carry their maker beside them (`pocket_core`'s exit save).
        let mark_beside = system == "nds" || pocket_ui::armgba::is_system(system);
        Some(romm_states::Moments { base: pocket_ui::slots::base_for_core_at(system, path, core), rom: path.to_path_buf(), mark_beside })
    }
    #[cfg(target_os = "android")]
    {
        // Android's player: `<files>/states/<key>/<game>`, its maker always beside it (`frozen_phone`).
        let (_, states) = android_places(system, path)?;
        let stem = path.file_stem()?;
        let base = pocket_ui::frozen_phone::namespace(&states?.join(stem), core);
        Some(romm_states::Moments { base, rom: path.to_path_buf(), mark_beside: true })
    }
}

/// Android's player's battery save of a game and its states folder (`<files>/saves/<key>/<game>.srm`,
/// `<files>/states/<key>`).
#[cfg(target_os = "android")]
fn android_places(system: &str, path: &Path) -> Option<(PathBuf, Option<PathBuf>)> {
    // Android's player names every battery save `<game>.srm` (`libretro::Core::load`), DS too.
    pocket_ui::save_history_page::save_ext_for(system)?;
    let layout = super::app_android::pocket_sync_layout();
    let k = layout.keyed()?;
    // Keyed from the very file the player starts (a disc's `.cue`, not a track of the same name beside it).
    let root = k.roots.iter().find(|r| path.starts_with(r))?;
    let folder = path.strip_prefix(root).ok()?.components().next()?.as_os_str().to_str()?.to_ascii_lowercase();
    let key = (k.key)(path, &folder)?;
    let stem = path.file_stem()?.to_str()?;
    let sram_path = k.saves.join(key).join(format!("{stem}.srm"));
    // The player's states sit beside its saves: `<files>/states/<key>` for `<files>/saves/<key>`.
    let states = sram_path.parent().and_then(|key| Some(key.parent()?.parent()?.join("states").join(key.file_name()?)));
    Some((sram_path, states))
}

/// One RomM game's download at its first start, shared by the launch's preparation and the screen.
pub(crate) struct RommFetch {
    pub progress: Progress,
    /// The download began (the file wasn't there): the bar shows.
    pub started: AtomicBool,
    entry: Entry,
    server: String,
    token: String,
    /// The game's save sync before it starts, when saves sync.
    pub(crate) saves: Option<Arc<SaveSync>>,
    /// The data folder: a download is noted there as RomM's file (`romm_saves::note_romms_file`).
    data: PathBuf,
    /// The game's files as RomM lists them (for that note).
    files: Vec<romm_saves::GameFile>,
    /// es_systems.cfg: RomM's platforms of the game's system, for its BIOS files after a first download.
    es: PathBuf,
    /// RomM refused this pairing its BIOS files (`romm_bios::State::refused`), shared with the page.
    bios_refused: Arc<AtomicBool>,
    /// The BIOS folders, looked at when a first download is done ([`bios_dirs`]).
    bios_dirs: Arc<dyn Fn() -> Vec<PathBuf> + Send + Sync>,
    /// The way to the server (`romm_net::system`).
    net: fn() -> Box<dyn romm::Net>,
}

impl RommFetch {
    /// Runs in the launch's preparation: the game is fetched unless it is on the card already.
    pub(crate) fn run(&self, path: &Path) -> Result<(), Failure> {
        if path.exists() {
            if let Some(s) = &self.saves {
                s.before_start();
                romm_saves::mark_played(&self.data, self.entry.id);
            }
            return Ok(());
        }
        self.started.store(true, Ordering::Relaxed);
        println!("romm: downloading {} ({} bytes)", self.entry.file, self.entry.size);
        let net = (self.net)();
        let md5s = romm_saves::md5s_by_name(&self.files);
        let installed = romm::download_installed(&*net, &self.server, &self.token, &self.entry, &md5s, path, &self.progress);
        match &installed {
            Ok(true) => println!("romm: {} downloaded", self.entry.file),
            Ok(false) => println!("romm: {} was put on the card meanwhile; kept as it is", self.entry.file),
            Err(f) => println!("romm: {} not downloaded: {f:?}", self.entry.file),
        }
        // Only a game this call put in place is RomM's for sure (a file that appeared meanwhile goes by its checksum).
        let fresh = matches!(installed, Ok(true));
        let result = installed.map(|_| ());
        if fresh {
            self.bios_after_download();
            // Noted on a thread: it never waits for another game's sync to let this one start.
            let (data, id, files) = (self.data.clone(), self.entry.id, self.files.iter().map(|f| romm_saves::GameFile { path: f.path.clone(), size: f.size, md5: f.md5.clone() }).collect::<Vec<_>>());
            spawn("romm-note", move || {
                romm_saves::note_romms_file(&data, id, &files);
            });
        }
        // A first start: the save another Pocket left on RomM comes with the game (the file is RomM's: it came from there).
        if let (Ok(()), Some(s)) = (&result, &self.saves) {
            s.just_downloaded.store(fresh, Ordering::Release);
            s.before_start();
            romm_saves::mark_played(&self.data, self.entry.id);
        }
        result
    }

    /// The first download of a game of its system: that system's BIOS files from RomM, before the game starts (at most
    /// [`BIOS_BEFORE_START`], then they go on landing beside the game). Whatever happens, the game starts.
    fn bios_after_download(&self) {
        if self.bios_refused.load(Ordering::Acquire) {
            return;
        }
        let (server, token, data, es, system, refused) = (self.server.clone(), self.token.clone(), self.data.clone(), self.es.clone(), self.entry.system.clone(), self.bios_refused.clone());
        let (net, dirs) = (self.net, self.bios_dirs.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        spawn("romm-bios-start", move || {
            bios_for_system(&*net(), &server, &token, &data, &es, &system, &dirs(), &refused);
            let _ = tx.send(());
        });
        if rx.recv_timeout(BIOS_BEFORE_START).is_err() {
            println!("romm: bios still downloading, the game starts");
        }
    }

    /// "4.2 MB / 312 MB": no words, so nothing to translate (a pattern "{s} of {s2}" turned "The Legend of Zelda" German).
    pub(crate) fn line(&self) -> String {
        let (done, total) = (self.progress.done.load(Ordering::Relaxed), self.progress.total.load(Ordering::Relaxed));
        if self.progress.stop.load(Ordering::Relaxed) {
            return "Stopping".into();
        }
        if total == 0 {
            return "Asking RomM".into();
        }
        format!("{} / {}", pocket_ui::storage_space::size(done), pocket_ui::storage_space::size(total))
    }
}

/// What the App keeps of RomM: the pairing, the list for starts, the open page.
pub(crate) struct RommUi {
    awake: Instant,
    pub(crate) account: Option<Account>,
    pub(crate) token: Option<String>,
    pub(crate) catalog: Option<Arc<Catalog>>,
    /// The list is on the card but could not be read: which games are RomM's is unknown, not "none".
    catalog_unread: bool,
    /// The address typed before pairing.
    server: Option<String>,
    page: Option<RommPage>,
    refreshing: bool,
    pairing_gen: u64,
    /// The save sync's book (`romm_saves`): the switch, what waits, when it last synced.
    pub(crate) book: romm_saves::Book,
    /// Closed while a game runs or starts: no RomM save is written then (`romm_saves::Gate`).
    pub(crate) gate: Arc<romm_saves::Gate>,
    /// A save sync's line that came while a game ran: said when the shelf is back.
    line_later: Option<String>,
    /// The Sync saves switch this moment, shared with every sync (`SaveSync::on`).
    on: Arc<AtomicBool>,
    /// When a save sync's warning went on the shelf (`App::romm_notice`).
    warned_at: Option<std::time::Instant>,
    /// Warnings waiting their turn on the shelf, oldest first: each one is shown, none replaces another.
    warnings: std::collections::VecDeque<String>,
    /// The download of the start under way, if it is a RomM game.
    pub(crate) fetch: Option<Arc<RommFetch>>,
    /// Show games and Box art for (`romm_shelf`).
    pub(crate) shelf: pocket_ui::romm_shelf::Prefs,
    /// Not-downloaded games whose card asked for their pictures this session (once each).
    card_art: std::collections::HashSet<PathBuf>,
    /// The latest count's number, and the pictures it counted: what Delete art may remove once asked.
    count_gen: u64,
    counted: Option<Vec<pocket_ui::romm_shelf::ArtFile>>,
    /// Show games changed while a read of the library ran: read again when it ends.
    rescan_again: bool,
    /// A read of the library has ended this start: the art for downloaded games knows which games are on the card.
    scanned_once: bool,
    /// Installs sent from RomM's web page (`romm_installs`).
    pub(crate) installs: pocket_ui::romm_installs::Asker,
    /// RomM refused this pairing its BIOS files (`romm_bios::State::refused`).
    bios_refused: Arc<AtomicBool>,
    /// Active background RomM download without launching (single game or shelf batch).
    batch: Option<Arc<BatchProgress>>,
    /// The number of the latest run started: a run's end that isn't the current one's changes nothing (a new pairing
    /// stopped it, and another run may already go).
    batch_gen: u64,
    /// A run a game start paused: its title, whether it was one game's, and the games left (system, path). It goes on
    /// once the game has ended (`romm_resume_batch`).
    resume: Option<(String, bool, Vec<(String, PathBuf)>)>,
    /// When Quick settings' "Download this shelf" is counted (`romm_quick_sync`), and how many RomM news came so far.
    offer: romm_download::OfferCache,
    news_count: u64,
    /// Shelf download sheet (confirm / live progress / summary).
    sheet: Option<BatchSheet>,
    /// Latest manual single-game save sync from a game card.
    manual_sync: Option<ManualSyncState>,
    /// The choice between two saves, open over a game's card, and how many were opened so far.
    choice: Option<ChoiceUi>,
    choice_gen: u64,
    /// Monotonic generation for async `romm_saves_owned_update` workers.
    owned_gen: u64,
}

impl RommUi {
    /// Discard work tied to the previous login, including a list still being fetched.
    pub(crate) fn account_changed(&mut self, data: &Path, verified: Option<Verified>) {
        let r = self;
        let keep = verified.as_ref().is_some_and(Verified::same_account);
        r.pairing_gen += 1;
        r.refreshing = false;
        r.account = None;
        r.token = None;
        if !keep {
            r.catalog = None;
            r.catalog_unread = false;
        }
        r.on.store(false, Ordering::Release);
        r.gate.cancel_wake();
        r.book = romm_saves::Book::default();
        r.card_art.clear();
        r.bios_refused.store(false, Ordering::Release);
        if let Some(b) = r.batch.take() {
            b.request_stop();
        }
        r.sheet = None;
        r.manual_sync = None;
        r.close_choice();
        r.resume = None;

        let Some(verified) = verified else { return };
        let (account, token) = verified.into_parts();
        r.server = None;
        r.account = Some(account.clone());
        r.token = Some(token);
        r.shelf = pocket_ui::romm_shelf::Prefs::load(data);
        if keep {
            if r.catalog.is_none() {
                let read = romm::read_catalog(data, &account);
                r.catalog_unread = read.is_err();
                r.catalog = read.ok().flatten().map(Arc::new);
            }
            // The same server may have been typed another way before: its list goes by the address used now.
            if let Some(c) = r.catalog.as_mut().filter(|c| c.server != account.server) {
                Arc::make_mut(c).server.clone_from(&account.server);
            }
            r.book = romm_saves::Book::load(data);
        }
        r.on.store(r.book.on != Some(false), Ordering::Release);
        if let Some(p) = r.page.as_mut() {
            p.event(Event::Paired(Ok(account)));
            p.saves = saves_of(&r.book);
            p.just_paired &= p.saves.on;
            p.shelf = r.shelf;
            p.error = None;
        }
    }

    /// The choice goes; one under way stops before its next step.
    fn close_choice(&mut self) {
        if let Some(c) = self.choice.take() {
            c.stop.store(true, Ordering::Release);
        }
    }

    /// The book as it is on the card now (news of syncs can arrive out of order); the switch is the page's.
    fn read_book(&mut self, data: &Path) {
        let mut book = romm_saves::Book::load(data);
        book.on = self.book.on;
        if let Some(p) = self.page.as_mut() {
            p.saves = saves_of(&book);
        }
        self.book = book;
    }

    /// The on-screen keyboard while the page shows it.
    pub(crate) fn keyboard(&mut self) -> Option<&mut pocket_ui::keyboard::Keyboard> {
        match &mut self.page.as_mut()?.view {
            View::Keyboard(_, kb, _) => Some(kb),
            _ => None,
        }
    }

    fn on_wake(&mut self, now: Instant, idle: bool) -> Option<(Arc<romm_saves::Wake>, Arc<Catalog>)> {
        self.awake = now;
        if !idle || self.token.is_none() || !romm_saves::enabled(self.account.as_ref()?, &self.book) {
            return None;
        }
        Some((self.gate.romm_woke()?, self.catalog.clone()?))
    }

    pub(crate) fn load(data_dir: &Path) -> RommUi {
        Self::load_for(data_dir, romm::account(data_dir))
    }

    /// RomM's state for the pairing that was read.
    fn load_for(data_dir: &Path, account: Option<Account>) -> RommUi {
        let server = std::fs::read_to_string(romm::dir(data_dir).join(SERVER_FILE)).ok().and_then(|s| romm::normalize_server(&s).ok());
        let book = romm_saves::Book::load(data_dir);
        let on = Arc::new(AtomicBool::new(book.on != Some(false)));
        let catalog = account.as_ref().map_or(Ok(None), |a| romm::read_catalog(data_dir, a));
        RommUi {
            awake: Instant::now(),
            token: account.as_ref().and_then(|_| romm::token(data_dir)),
            catalog_unread: catalog.is_err(),
            catalog: catalog.ok().flatten().map(Arc::new),
            account,
            server,
            page: None,
            refreshing: false,
            pairing_gen: 0,
            book,
            gate: Arc::new(romm_saves::Gate::default()),
            line_later: None,
            warned_at: None,
            warnings: Default::default(),
            on,
            fetch: None,
            shelf: pocket_ui::romm_shelf::Prefs::load(data_dir),
            card_art: Default::default(),
            count_gen: 0,
            counted: None,
            rescan_again: false,
            scanned_once: false,
            installs: Default::default(),
            bios_refused: Arc::new(AtomicBool::new(account_paired_and_refused(data_dir))),
            batch: None,
            batch_gen: 0,
            resume: None,
            offer: Default::default(),
            news_count: 0,
            sheet: None,
            manual_sync: None,
            choice: None,
            choice_gen: 0,
            owned_gen: 0,
        }
    }

    /// Which games' saves are RomM's is asked anew; an answer to an older question no longer counts. None: no game's, and
    /// that is certain (not paired, saves not synced, or no list was read since the pairing).
    pub(crate) fn owned_ask(&mut self) -> Option<OwnedAsk> {
        self.owned_gen = self.owned_gen.wrapping_add(1);
        let account = self.account.clone().filter(|a| romm_saves::enabled(a, &self.book))?;
        (self.catalog.is_some() || self.catalog_unread).then(|| OwnedAsk { gen: self.owned_gen, account, catalog: self.catalog.clone() })
    }

    /// RomM's list was read again after all ([`OwnedAsk::run`]); true: it is the one in use now.
    fn catalog_came(&mut self, cat: Option<Arc<Catalog>>) -> bool {
        let Some(cat) = cat.filter(|c| self.catalog.is_none() && self.account.as_ref().is_some_and(|a| a.server == c.server)) else {
            return false;
        };
        self.catalog = Some(cat);
        self.catalog_unread = false;
        true
    }
}

/// Whether the paired account was refused its BIOS files (read once when RomM's state loads).
fn account_paired_and_refused(data_dir: &Path) -> bool {
    romm::account(data_dir).is_some() && pocket_ui::romm_bios::state(data_dir).refused
}

/// The BIOS folders the emulators read now (`hostsys::bios_dirs`; on Android the `bios` folder of each games folder,
/// looked at now): RomM's BIOS files go into the first, and a file in any of them is there already.
fn bios_dirs() -> Vec<PathBuf> {
    pocket_ui::hostsys::games_bios_dirs_now().unwrap_or_else(|| vec![pocket_ui::hostsys::bios_dir()])
}

/// A system's first RomM game landed: its BIOS files from RomM (`romm_bios::after_first_download`, once per system),
/// said in the log; a refusal is kept for the page.
#[allow(clippy::too_many_arguments)]
fn bios_for_system(net: &dyn romm::Net, server: &str, token: &str, data: &Path, es: &Path, system: &str, dirs: &[PathBuf], refused: &AtomicBool) {
    let systems = pocket_ui::library::all_systems(es).unwrap_or_default();
    let result = pocket_ui::romm_bios::after_first_download(net, server, token, data, &systems, system, dirs, &AtomicBool::new(false));
    match &result {
        Some(Ok(r)) => println!("romm: bios for {system}: {} downloaded, {} here already, {} failed", r.downloaded.len(), r.already, r.failed),
        Some(Err(f)) => println!("romm: bios for {system} not downloaded: {f:?}"),
        None => {}
    }
    if matches!(result, Some(Err(Failure::NoAccess))) {
        refused.store(true, Ordering::Release);
    }
}

/// Starts a named thread; false (and said in the log) when the system has none to give.
fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> bool {
    match std::thread::Builder::new().name(name.into()).spawn(f) {
        Ok(_) => true,
        Err(e) => {
            eprintln!("romm: can't start a thread for {name}: {e}");
            false
        }
    }
}

impl App {
    fn send_romm(proxy: &winit::event_loop::EventLoopProxy<UserEvent>, n: RommNews) {
        let _ = proxy.send_event(UserEvent::Romm(n));
    }

    /// "12 games >", "Not paired >" for the Settings list, from memory.
    pub(crate) fn romm_list_value(&self) -> String {
        let Some(r) = self.romm.shown() else { return ">".into() };
        match (&r.account, &r.catalog) {
            (Some(_), Some(c)) => format!("{} >", romm_page::games_line(c.games.len())),
            (Some(_), None) => "Paired >".into(),
            (None, _) => "Not paired >".into(),
        }
    }

    pub(crate) fn open_romm(&mut self) -> Option<SettingsPage> {
        let states_on = self.romm_states_on;
        let r = self.romm.get_mut();
        let summary = r.catalog.as_deref().map(Summary::of);
        let mut page = RommPage::new(r.account.clone(), r.server.clone(), summary);
        page.saves = saves_of(&r.book);
        page.states_on = states_on;
        page.shelf = r.shelf;
        page.bios.refused = r.bios_refused.load(Ordering::Acquire);
        if r.refreshing {
            page.busy = Some("Reading the list of games");
        }
        r.page = Some(page);
        self.romm_count();
        Some(SettingsPage::Romm)
    }

    /// The RomM games on the card, and the art of the others that Delete art would remove: counted on a thread from the list
    /// (not the shelf, which may show downloaded games only), reported to the page.
    pub(crate) fn romm_count(&mut self) {
        let Some(cat) = self.romm.get().catalog.clone() else { return };
        // The newest count is the one that counts: an older one that ends later is dropped (`RommNews::Counted`).
        let r = self.romm.get_mut();
        r.count_gen += 1;
        let gen = r.count_gen;
        let (proxy, data, es, games) = (self.proxy.clone(), self.data_dir.clone(), self.es_systems.clone(), self.all_games());
        spawn("romm-count", move || {
            let (on_card, remote, here) = romm_split(&cat, &es, games);
            let files = pocket_ui::romm_shelf::art_files(&data, &remote, &here);
            let art_games = files.iter().map(|f| &f.rom).collect::<std::collections::HashSet<_>>().len();
            let sizes = romm_page::Sizes { on_card, art_files: files.len(), art_bytes: files.iter().map(|f| f.len).sum(), art_games };
            Self::send_romm(&proxy, RommNews::Counted(gen, sizes, files));
        });
    }

    /// A not-downloaded RomM game's card opened while Box art is for downloaded games: its RomM cover, box art and
    /// pictures for this game only, on a thread, once a session; the shelf looks again when they came.
    pub(crate) fn romm_card_art(&mut self, system: &str, path: &Path) {
        if self.art_off || pocket_ui::wifi::ip().is_none() || !pocket_ui::romm_shelf::is_remote(path) {
            return;
        }
        let wanted_pictures = self.pictures.wanted();
        // Not read yet: `card_facts_came` asks again once it is.
        if self.romm.loaded().is_none() {
            return;
        }
        let r = self.romm.get_mut();
        if !r.shelf.art_downloaded_only() || !r.card_art.insert(path.to_path_buf()) {
            return;
        }
        let (Some(account), Some(token), Some(cat)) = (&r.account, &r.token, &r.catalog) else { return };
        let (server, token, cat) = (account.server.clone(), token.clone(), cat.clone());
        let (proxy, data, game) = (self.proxy.clone(), self.data_dir.clone(), (system.to_string(), path.to_path_buf()));
        spawn("romm-card-art", move || {
            // One art download at a time: while another runs (it leaves this game out) this one waits its turn, a minute at
            // most and never into a game; else the card may ask again.
            let mut claim = None;
            for _ in 0..60 {
                claim = pocket_ui::covers::claim();
                if claim.is_some() || pocket_ui::covers::game_on() {
                    break;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
            let Some(_claim) = claim else {
                Self::send_romm(&proxy, RommNews::CardArtLater(game.1));
                return;
            };
            // A merged shelf (Mega Drive with Genesis) shows the game under another id than its folder's, the list's.
            let own = pocket_ui::region_pairs::own_system(&game.0, &game.1);
            let Some(entry) = cat.find(own, &game.1).or_else(|| cat.find(&game.0, &game.1)).cloned() else { return };
            let net = pocket_ui::romm_net::system();
            let from_romm = romm::fetch_cover(&*net, &server, &token, &data, &entry, &game.1);
            let games = [game.clone()];
            let covers: &[(String, PathBuf)] = if from_romm || pocket_ui::covers::cover_path(&data, &game.0, &game.1).exists() { &[] } else { &games };
            let pictures = pocket_ui::game_pictures::missing(&data, &games, &Default::default());
            let run = pocket_ui::game_pictures::run_until(&pocket_ui::game_pictures::Libretro, &data, covers, wanted_pictures.then_some(&pictures[..]), |_, _, _| {}, || pocket_ui::covers::game_on());
            println!("romm: card art for {}: {} from RomM, {} found", game.1.display(), from_romm as u8, run.found);
            Self::send_romm(&proxy, RommNews::Covers);
        });
    }

    pub(crate) fn romm_input(&mut self, b: Button) -> Option<SettingsPage> {
        let Some(page) = self.romm.get_mut().page.as_mut() else {
            return Some(super::settings_back(SETTINGS_NAME));
        };
        let action = page.press(b, CONFIRM, CANCEL);
        if matches!(action, Action::ExchangeCode { .. }) {
            // A previous QR attempt may have been cancelled on this page.
            page.cancel = Arc::new(AtomicBool::new(false));
        }
        let cancel = page.cancel.clone();
        let (proxy, data) = (self.proxy.clone(), self.data_dir.clone());
        match action {
            Action::Nothing => {}
            Action::Close => {
                self.romm.get_mut().page = None;
                return Some(super::settings_back(SETTINGS_NAME));
            }
            Action::SaveServer(server) => {
                self.romm.get_mut().server = Some(server.clone());
                spawn("romm-server", move || {
                    let _ = std::fs::create_dir_all(romm::dir(&data));
                    let _ = pocket_ui::fsutil::write_atomic(&romm::dir(&data).join(SERVER_FILE), server.as_bytes());
                });
            }
            Action::StartPairing { server } => self.romm_pair(server, None, cancel),
            Action::ExchangeCode { server, code } => self.romm_pair(server, Some(code), cancel),
            Action::Refresh => self.romm_refresh(true),
            Action::SetShelf(prefs) => self.romm_set_shelf(prefs),
            Action::FreeArt => {
                let Some(cat) = self.romm.get().catalog.clone() else { return Some(SettingsPage::Romm) };
                // Only what the question's size counted (`romm_count`), and of that only what still qualifies now.
                let confirmed = self.romm.get_mut().counted.take().unwrap_or_default();
                // Their cards may fetch them again this session.
                self.romm.get_mut().card_art.clear();
                let (es, games) = (self.es_systems.clone(), self.all_games());
                spawn("romm-free-art", move || {
                    // Counted again now: a download since the count keeps its game's pictures.
                    let (_, remote, here) = romm_split(&cat, &es, games);
                    let now: std::collections::HashSet<PathBuf> = pocket_ui::romm_shelf::art_files(&data, &remote, &here).into_iter().map(|f| f.path).collect();
                    let files: Vec<_> = confirmed.iter().filter(|f| now.contains(&f.path)).cloned().collect();
                    let freed = pocket_ui::romm_shelf::delete_art(&data, &files);
                    println!("romm: deleted {} pictures of games not on the card ({freed} bytes)", files.len());
                    Self::send_romm(&proxy, RommNews::Page(Event::Freed(freed)));
                    Self::send_romm(&proxy, RommNews::Covers);
                });
            }
            Action::FetchBios => {
                let r = self.romm.get();
                let (Some(account), Some(token)) = (r.account.clone(), r.token.clone()) else { return Some(SettingsPage::Romm) };
                let (es, refused) = (self.es_systems.clone(), r.bios_refused.clone());
                spawn("romm-bios", move || {
                    let net = pocket_ui::romm_net::system();
                    let systems = pocket_ui::library::all_systems(&es).unwrap_or_default();
                    let say = |done: usize, all: usize| Self::send_romm(&proxy, RommNews::Page(Event::BiosWorking(done, all)));
                    let result = pocket_ui::romm_bios::fetch_missing(&*net, &account.server, &token, &data, &systems, None, &bios_dirs(), &AtomicBool::new(false), &say);
                    match &result {
                        Ok(r) => println!("romm: bios: {} downloaded, {} here already, {} failed, {} left out", r.downloaded.len(), r.already, r.failed, r.unsafe_names),
                        Err(f) => println!("romm: bios not downloaded: {f:?}"),
                    }
                    refused.store(result == Err(Failure::NoAccess), Ordering::Release);
                    Self::send_romm(&proxy, RommNews::Page(Event::Bios(result)));
                });
            }
            Action::SetSaves(on) => {
                self.romm_saves_switch(on);
                let r = self.romm.get_mut();
                r.book.on = Some(on);
                println!("romm: save sync {}", if on { "on" } else { "off" });
                // Presses in a row: only the last one's thread writes (threads may run in any order).
                static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                let mine = LAST.fetch_add(1, Ordering::AcqRel) + 1;
                spawn("romm-saves-switch", move || {
                    // The switch only: the versions stay in the book (they hold for when it is on again).
                    romm_saves::update_book(&data, |b| {
                        if LAST.load(Ordering::Acquire) == mine {
                            b.on = Some(on);
                        }
                    });
                });
                self.romm_saves_owned_update();
            }
            Action::SetStates(on) => {
                // In settings.json at once: the Continue sync reads it there on its worker (`settings::romm_states`), so a
                // sync under way sees it before it sends or takes a Continue.
                self.romm_states_on = on;
                println!("romm: Continue sync {}", if on { "on" } else { "off" });
                self.save_settings();
                // Off: a sync under way stops before its next request, and no moment kept until now goes up, even when
                // it is On again before that moment's turn (the book is cleared on a worker: it waits for a sync).
                if !on {
                    let data = self.data_dir.clone();
                    let at = romm_states::switched_off(&data);
                    spawn("romm-states-off", move || romm_states::forget_pending(&data, at));
                }
            }
            Action::Unpair => {
                if let Some(slot) = Slot::take(&data) {
                    self.romm_unpair(Some(slot));
                } else {
                    self.romm_busy();
                }
            }
        }
        Some(SettingsPage::Romm)
    }

    fn romm_busy(&mut self) {
        self.open_romm();
        if let Some(page) = self.romm.get_mut().page.as_mut() {
            page.error = Some("Another sign-in is in progress.".into());
        }
    }

    fn romm_pair(&mut self, server: String, code: Option<String>, cancel: Arc<AtomicBool>) {
        let data = self.data_dir.clone();
        let Some(slot) = Slot::take(&data) else { return self.romm_busy() };
        self.romm.get_mut().server = Some(server.clone());
        let proxy = self.proxy.clone();
        if !spawn("romm-pair", move || {
            let _ = std::fs::create_dir_all(romm::dir(&data));
            let _ = pocket_ui::fsutil::write_atomic(&romm::dir(&data).join(SERVER_FILE), server.as_bytes());
            let stopped = || cancel.load(Ordering::Acquire);
            let show = |p| Self::send_romm(&proxy, RommNews::Page(Event::Code(Ok(p))));
            let result = slot.pair(&*pocket_ui::romm_net::system(), &server, code.as_deref(), &stopped, &show)
                .and_then(|verified| verified.save(&data));
            Self::send_romm(&proxy, RommNews::Paired(Box::new(result), slot));
        }) {
            if let Some(p) = self.romm.get_mut().page.as_mut() {
                p.event(Event::Paired(Err(Failure::Unreachable)));
            }
        }
    }

    /// The browser has already removed the login when its edit reaches this point.
    fn romm_unpair(&mut self, local: Option<Slot>) {
        let r = self.romm.get_mut();
        r.account_changed(&self.data_dir, None);
        let shelf = r.shelf;
        if r.page.is_some() {
            self.open_romm();
        }
        let (proxy, data, es) = (self.proxy.clone(), self.data_dir.clone(), self.es_systems.clone());
        spawn("romm-unpair", move || {
            let _ = pocket_ui::romm_shelf::Prefs::update(&data, |p| *p = shelf);
            if local.is_some() {
                romm::forget(&data);
                romm_states::forget(&data);
            }
            let dirs: Vec<PathBuf> = pocket_ui::library::all_systems(&es).unwrap_or_default().into_iter().map(|s| s.path).collect();
            romm::forget_parts(&dirs);
            Self::send_romm(&proxy, RommNews::Forgotten);
            drop(local);
        });
    }

    pub(crate) fn romm_account_changed(&mut self, verified: Option<Verified>) {
        let Some(verified) = verified else { return self.romm_unpair(None) };
        self.romm.get_mut().account_changed(&self.data_dir, Some(verified));
        self.romm_saves_owned_update();
        self.romm_refresh(false);
        self.romm_installs_paired();
    }

    /// Show games and Box art for as chosen on the RomM page or Quick settings' RomM games row: kept, and the shelf read
    /// again when Show games changed.
    fn romm_set_shelf(&mut self, prefs: pocket_ui::romm_shelf::Prefs) {
        let (proxy, data) = (self.proxy.clone(), self.data_dir.clone());
        let r = self.romm.get_mut();
        let art_changed = r.shelf.art != prefs.art;
        let first_on = prefs.romm_first && !r.shelf.romm_first;
        r.shelf = prefs;
        if let Some(p) = r.page.as_mut().filter(|p| p.shelf != prefs) {
            p.event(Event::Shelf(prefs));
        }
        println!("romm: show games {:?}, box art for {:?}, from RomM first {}", prefs.games, prefs.art, prefs.romm_first);
        static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let mine = LAST.fetch_add(1, Ordering::AcqRel) + 1;
        spawn("romm-shelf", move || {
            // One writer at a time (`Prefs::update`), and of presses in a row only the last one writes.
            let mut before = None;
            let kept = pocket_ui::romm_shelf::Prefs::update(&data, |p| {
                if LAST.load(Ordering::Acquire) == mine {
                    before = Some(p.games);
                    *p = prefs;
                }
            });
            // The box art download reads Box art from RomM first from the file (`romm::covers_first`): it starts once
            // the choice is written.
            if first_on && kept.as_ref().is_ok_and(|p| p.romm_first) {
                Self::send_romm(&proxy, RommNews::FirstOn);
            }
            match (kept, before) {
                // `library::load_with` reads Show games from the file: the shelf is read again once it is written.
                (Ok(p), Some(b)) if b != p.games => Self::send_romm(&proxy, RommNews::Rescan),
                (Err(e), _) => println!("romm: can't keep Show games, Box art for and Box art from RomM first: {e}"),
                _ => {}
            }
        });
        if art_changed {
            self.romm_count();
            if !prefs.art_downloaded_only() {
                self.auto_covers("RomM box art for all games");
            }
        }
    }

    /// Quick settings' RomM games row (`quick::Row::RommGames`): a change from it goes the RomM page's way, and the row
    /// shows Show games as it is now. Only while paired, on the shelf, never in Kids Mode. Every turn of the event loop
    /// (from memory: `loaded`, nothing waits for `<data>/romm/`), and right after the panel takes a button, so it opens
    /// with its rows right. "Download this shelf" is counted only while the panel is open, once per shelf, list and
    /// change (`romm_download::OfferCache`); a running download's value is read from memory.
    pub(crate) fn romm_quick_sync(&mut self) {
        let kids = self.kids_live();
        let Some(r) = self.romm.loaded() else {
            let games = self.sys.set_romm_games(None);
            let offer = self.sys.set_romm_download(None);
            self.romm_quick_changed(games || offer);
            return;
        };
        let (paired, shelf) = (r.account.is_some(), r.shelf);
        if let Some(games) = self.sys.take_romm_change().filter(|g| paired && !kids && *g != shelf.games) {
            self.romm_set_shelf(pocket_ui::romm_shelf::Prefs { games, ..shelf });
        }
        let games = self.romm.loaded().map(|r| r.shelf.games);
        let mut changed = self.sys.set_romm_games(games.filter(|_| paired && !kids));
        if !paired || kids || pocket_ui::device::darkos_port() {
            self.romm.get_mut().offer = Default::default();
            changed |= self.sys.set_romm_download(None);
            self.romm_quick_changed(changed);
            return;
        }
        let key = self.romm_offer_key();
        let open = self.sys.is_open();
        let r = self.romm.get_mut();
        let running = r.batch.is_some();
        match r.offer.work(open, running, key) {
            romm_download::OfferWork::Keep => {}
            romm_download::OfferWork::Progress => {
                let value = r.batch.as_ref().map(|b| (b.quick_value(), true));
                changed |= self.sys.set_romm_download(value);
            }
            romm_download::OfferWork::Count => {
                let offer = self.romm_shelf_offer();
                changed |= self.sys.set_romm_download(offer);
            }
        }
        self.romm_quick_changed(changed);
    }

    /// The open panel's RomM rows say something else now: painted, without waiting for a button. This is asked every
    /// loop turn, so the same value again must not paint.
    fn romm_quick_changed(&self, changed: bool) {
        if changed && self.sys.is_open() {
            self.request_redraw();
        }
    }

    /// What the shelf offer is counted for ([`romm_download::OfferKey`]).
    fn romm_offer_key(&self) -> romm_download::OfferKey {
        let place = match self.screen {
            super::Screen::Games(s) => (1, s),
            super::Screen::Favorites => (2, 0),
            super::Screen::Home => (3, self.sel),
            _ => (0, 0),
        };
        let r = self.romm.get();
        romm_download::OfferKey {
            place,
            catalog: r.catalog.as_ref().map_or(0, |c| Arc::as_ptr(c) as usize),
            news: r.news_count,
            remote: pocket_ui::romm_shelf::remote_gen(),
            favourites: self.favorites.list.len(),
        }
    }

    /// Reads the server's list on a thread (once at a time). `asked`: from the page (said there), else quietly.
    pub(crate) fn romm_refresh(&mut self, asked: bool) {
        let r = self.romm.get_mut();
        let (Some(account), Some(token)) = (r.account.clone(), r.token.clone()) else { return };
        if r.refreshing {
            return;
        }
        r.refreshing = true;
        let generation = r.pairing_gen;
        if asked {
            if let Some(p) = r.page.as_mut() {
                p.busy = Some("Reading the list of games");
            }
        }
        let old = r.catalog.clone();
        let (proxy, data, es) = (self.proxy.clone(), self.data_dir.clone(), self.es_systems.clone());
        spawn("romm-list", move || {
            let net = pocket_ui::romm_net::system();
            let (systems, whole) = pocket_ui::library::all_systems_status(&es).map_or((Vec::new(), false), |(s, status)| (s, status.is_clean()));
            let result = romm::fetch_catalog(&*net, &account.server, &token, &systems, &AtomicBool::new(false)).and_then(|mut cat| {
                // With a damaged system list, or one that lost a system, the server's games of the systems left out are not
                // in it: what the list before it says of them stays, here and on the card.
                let old = old.or_else(|| romm::read_catalog(&data, &account).ok().flatten().map(Arc::new));
                if whole {
                    cat.keep_absent(old.as_deref(), &systems);
                } else {
                    cat.keep_from(old.as_deref());
                }
                if romm::token(&data).as_deref() != Some(token.as_str()) {
                    return Err(Failure::Stopped);
                }
                romm::save_catalog(&data, &cat).map_err(|_| Failure::CantWrite)?;
                Ok(Arc::new(cat))
            });
            match &result {
                Ok(c) => println!("romm: list read, {} games ({} not for this Pocket)", c.games.len(), c.skipped),
                Err(f) => println!("romm: list not read: {f:?}"),
            }
            let cat = result.as_ref().ok().cloned();
            // A new pairing's first list decides Box art for by its size (`romm_shelf`).
            let mut prefs = pocket_ui::romm_shelf::Prefs::load(&data);
            if let Some(c) = &cat {
                if prefs.art == pocket_ui::romm_shelf::Art::Undecided {
                    let mut decided = false;
                    if let Ok(p) = pocket_ui::romm_shelf::Prefs::update(&data, |p| decided = p.decide(c.games.len())) {
                        prefs = p;
                        if decided {
                            println!("romm: box art for {:?} ({} games)", prefs.art, c.games.len());
                            Self::send_romm(&proxy, RommNews::Shelf(prefs));
                        }
                    }
                }
            }
            Self::send_romm(&proxy, RommNews::Listed(generation, result));
            // Then RomM's covers for the games that have none yet, quietly, never while a game runs (only the games on the
            // card while Box art is for downloaded games: the others get theirs when their card opens).
            let Some(cat) = cat else { return };
            let dirs: std::collections::HashMap<String, PathBuf> = systems.into_iter().map(|s| (s.id, s.path)).collect();
            let mut got = 0;
            for e in &cat.games {
                if pocket_ui::covers::game_on() {
                    break;
                }
                let Some(dir) = dirs.get(&e.system) else { continue };
                if prefs.art_downloaded_only() && !pocket_ui::background_io::exists(e.path_in(dir)) {
                    continue;
                }
                if romm::fetch_cover(&*net, &account.server, &token, &data, e, &e.path_in(dir)) {
                    got += 1;
                }
            }
            if got > 0 {
                println!("romm: {got} covers from RomM");
                Self::send_romm(&proxy, RommNews::Covers);
            }
        });
    }

    pub(crate) fn romm_news(&mut self, n: RommNews) {
        // Before RomM's state was read and its notice handled, news waits, in the order it came (`App::later_ready`).
        let Some(n) = self.romm_early.admit(n) else { return };
        // Anything RomM says may change what Quick settings offers to download (`romm_quick_sync`).
        let r = self.romm.get_mut();
        r.news_count = r.news_count.wrapping_add(1);
        match n {
            RommNews::Page(e) => {
                if let Some(p) = self.romm.get_mut().page.as_mut() {
                    p.event(e);
                }
            }
            RommNews::Paired(result, _slot) => match *result {
                Ok(verified) => self.romm_account_changed(Some(verified)),
                Err(f) => {
                    if let Some(p) = r.page.as_mut() {
                        p.event(if f == Failure::OldServer { Event::Code(Err(f)) } else { Event::Paired(Err(f)) });
                    }
                }
            },
            RommNews::Listed(generation, result) => {
                if generation != r.pairing_gen {
                    return;
                }
                r.refreshing = false;
                // A list of a server this Pocket is no longer paired with (a read that began before a new pairing) is none.
                let result = result.and_then(|c| if r.account.as_ref().is_some_and(|a| a.server == c.server) { Ok(c) } else { Err(Failure::Stopped) });
                let summary = result.as_ref().map(|c| Summary::of(c)).map_err(Clone::clone);
                if let Ok(cat) = &result {
                    r.catalog = Some(cat.clone());
                    r.catalog_unread = false;
                }
                if let Some(p) = r.page.as_mut() {
                    p.event(Event::Listed(summary));
                }
                if result.is_ok() {
                    self.library_rescan("RomM list read");
                    self.romm_saves_owned_update();
                    self.romm_saves_retry();
                    // The open page's counts follow the new list.
                    if self.romm.get().page.is_some() {
                        self.romm_count();
                    }
                }
            }
            RommNews::Shelf(prefs) => {
                let r = self.romm.get_mut();
                r.shelf = prefs;
                if let Some(p) = r.page.as_mut() {
                    p.event(Event::Shelf(prefs));
                }
            }
            RommNews::Rescan => {
                if !self.library_rescan("RomM show games") {
                    self.romm.get_mut().rescan_again = true;
                }
            }
            RommNews::FirstOn => self.auto_covers("Box art from RomM first"),
            RommNews::Counted(gen, sizes, files) => {
                let r = self.romm.get_mut();
                if gen == r.count_gen {
                    r.counted = Some(files);
                    if let Some(p) = r.page.as_mut() {
                        p.event(Event::Sizes(sizes));
                    }
                }
            }
            RommNews::ScanDone => {
                let r = self.romm.get_mut();
                let again = std::mem::take(&mut r.rescan_again);
                // An art run that waited for this (`App::art_games`), also after a read that found nothing new: it goes now
                // that the read published which RomM games are on the card.
                let known = pocket_ui::romm_shelf::remote_known();
                let first = known && !std::mem::replace(&mut r.scanned_once, true) && r.shelf.art_downloaded_only();
                let waited = known && pocket_ui::romm_shelf::ART_WAITED.swap(false, Ordering::AcqRel);
                if again {
                    self.library_rescan("RomM show games");
                }
                // Search's RomM games off the shelf follow the read (`app_search`).
                self.find_off_shelf_check();
                if first || waited {
                    self.auto_covers("RomM games on the card known");
                }
            }
            RommNews::CardArtLater(path) => {
                self.romm.get_mut().card_art.remove(&path);
            }
            RommNews::Covers => {
                self.covers.clear();
                self.pictures_changed();
                self.cabinet.covers_changed();
                self.look_previews = None;
            }
            RommNews::Forgotten => {
                if r.account.is_some() { return; }
                self.romm_saves_owned_update();
                self.library_rescan("RomM unpaired");
            }
            RommNews::Saves { line, came } => {
                self.romm.get_mut().read_book(&self.data_dir);
                // The line only on the shelf, and never over a game (as Pocket Sync's): one that comes while a game starts
                // or runs waits for the shelf.
                if let Some(line) = line {
                    if self.running.is_none() && self.pending_launch.is_none() {
                        self.romm_notice(line);
                    } else {
                        self.romm_line_later(line);
                    }
                }
                if came {
                    // The case and Continue read saves: look again.
                    self.curator.touch();
                    self.case_saves_came();
                }
            }
            RommNews::NextWarning => {
                // Only on the shelf: during a game the warnings keep waiting (they come when it ends).
                if self.running.is_none() && self.pending_launch.is_none() {
                    let r = self.romm.get_mut();
                    if r.warned_at.is_none_or(|t| t.elapsed() >= WARNING_FOR) {
                        if let Some(next) = r.warnings.pop_front() {
                            self.romm_warn_now(next);
                        }
                    }
                }
            }
            // No redraw for a tick (`app_romm_installs`).
            RommNews::Installs(n) => return self.romm_installs_news(n),
            RommNews::BatchGameDone { path, fresh } => {
                if fresh {
                    self.romm_news(RommNews::Rescan);
                }
                self.romm_refresh_open_card(&path);
            }
            RommNews::BatchTick => {
                if let Some(path) = self.card.as_ref().map(|o| o.path.clone()) {
                    if self.romm.loaded().and_then(|r| r.batch.as_ref()).is_some_and(|b| b.includes(&path)) {
                        self.romm_refresh_open_card(&path);
                    }
                }
            }
            RommNews::BatchDone(report, gen) => {
                let r = self.romm.get_mut();
                // An older run's end (a new pairing stopped it): the run that goes now keeps its place.
                if r.batch.is_none() || gen != r.batch_gen {
                    return;
                }
                r.batch = None;
                // Paused for a game: it goes on with the games left once the game has ended, quietly.
                if report.paused && !report.left.is_empty() {
                    r.resume = Some((report.title.clone(), report.single_name.is_some(), report.left.clone()));
                    if let Some(sheet) = r.sheet.as_mut() {
                        sheet.finish(*report);
                    }
                    if self.running.is_none() && self.pending_launch.is_none() {
                        self.romm_resume_batch();
                    }
                    return;
                }
                let line = report.summary_line();
                let show_notice = r.sheet.is_none();
                if let Some(sheet) = r.sheet.as_mut() {
                    sheet.finish(*report);
                }
                if let Some(path) = self.card.as_ref().map(|o| o.path.clone()) {
                    self.romm_refresh_open_card(&path);
                }
                if self.romm.get().page.is_some() {
                    self.romm_count();
                }
                if show_notice {
                    if self.running.is_none() && self.pending_launch.is_none() {
                        self.romm_notice(line);
                    } else {
                        self.romm_line_later(line);
                    }
                }
            }
            RommNews::ManualSyncDone { path, line, is_error, came } => {
                let r = self.romm.get_mut();
                r.read_book(&self.data_dir);
                r.manual_sync = Some(ManualSyncState::Done { path: path.clone(), line: line.clone() });
                self.romm_refresh_open_card(&path);
                self.romm_say(line, is_error);
                if came {
                    self.curator.touch();
                    self.case_saves_came();
                }
            }
            RommNews::Choice(news) => {
                let ChoiceNews { gen, path, end, came } = *news;
                let r = self.romm.get_mut();
                r.read_book(&self.data_dir);
                if matches!(&r.manual_sync, Some(ManualSyncState::Running(p)) if *p == path) {
                    r.manual_sync = None;
                }
                match (end.next, r.choice.as_mut().filter(|c| c.gen == gen)) {
                    (Some(seen), Some(c)) => c.page.show(seen, end.say.map(|(line, _)| line)),
                    // Closed meanwhile: the card's row says that there is still something to choose.
                    (Some(_), None) => {}
                    (None, open) => {
                        if open.is_some() {
                            r.choice = None;
                        }
                        if let Some((line, is_error)) = end.say {
                            r.manual_sync = Some(ManualSyncState::Done { path: path.clone(), line: line.clone() });
                            self.romm_say(line, is_error);
                        }
                    }
                }
                self.romm_refresh_open_card(&path);
                if came {
                    self.curator.touch();
                    self.case_saves_came();
                }
            }
            RommNews::ChoiceFrom(gen, from) => {
                if let Some(c) = self.romm.get_mut().choice.as_mut().filter(|c| c.gen == gen) {
                    c.page.from = Some(from);
                }
            }
            RommNews::StartRefresh => {
                if self.romm.loaded().is_none_or(|r| r.account.is_none()) {
                    return;
                }
                self.romm_refresh_if_free();
            }
            RommNews::SavesOwned { gen, found } => {
                if self.romm.get().owned_gen != gen {
                    return;
                }
                match found {
                    Ok(OwnedGames { games, catalog }) => {
                        self.pocket_sync_set_owned(games);
                        if self.romm.get_mut().catalog_came(catalog) {
                            self.library_rescan("RomM list read");
                            self.romm_saves_retry();
                        }
                    }
                    Err(OwnedUnknown { why, ask_server }) => {
                        eprintln!("romm: which saves are RomM's is not known ({why}): Pocket Sync waits");
                        let tries = self.pocket_sync_owned_unread();
                        // A damaged list stays damaged: a new one from the server takes its place.
                        if tries > 1 && ask_server {
                            self.romm_refresh_if_free();
                        }
                    }
                }
                return;
            }
            RommNews::RetryReady { candidates, dirs, wake } => {
                if self.running.is_some() || self.pending_launch.is_some() || candidates.is_empty()
                    || wake.as_ref().is_some_and(|pass| pass.cancelled())
                {
                    return;
                }
                let jobs: Vec<Arc<SaveSync>> = candidates
                    .into_iter()
                    .filter_map(|(system, path)| {
                        let mut job = self.romm_save_job_with_dirs(&system, &path, Some(&dirs))?;
                        job.wake = wake.clone();
                        Some(Arc::new(job))
                    })
                    .collect();
                if jobs.is_empty() {
                    return;
                }
                let proxy = self.proxy.clone();
                spawn("romm-save-retry", move || {
                    for job in jobs {
                        if job.wake.as_ref().is_some_and(|pass| pass.cancelled()) {
                            break;
                        }
                        Self::send_romm(&proxy, job.after());
                    }
                });
                return;
            }
        }
        self.request_redraw();
    }

    /// What a sync or a choice from the game's card did, unless a game starts or runs by now.
    fn romm_say(&mut self, line: String, is_error: bool) {
        if self.running.is_some() || self.pending_launch.is_some() {
            return;
        }
        if is_error {
            self.romm_notice(line);
        } else {
            self.toast = Some((line, std::time::Instant::now()));
        }
    }

    /// The list from the server, when online and no game runs or starts.
    fn romm_refresh_if_free(&mut self) {
        let online = pocket_ui::status_corner::status().wifi || pocket_ui::device::android_profile();
        if self.running.is_none() && self.pending_launch.is_none() && online {
            self.romm_refresh(false);
        }
    }

    pub(crate) fn romm_woke(&mut self) {
        // Not read yet: its notice begins this (`App::later_ready`); the event loop never waits for the card here.
        if self.romm.loaded().is_none() {
            return;
        }
        let idle = self.running.is_none() && self.pending_launch.is_none();
        let Some((pass, cat)) = self.romm.get_mut().on_wake(Instant::now(), idle) else { return };
        let last = self.recents.list.first().map(|g| (g.system.clone(), g.path.clone()));
        let (data, es, proxy) = (self.data_dir.clone(), self.es_systems.clone(), self.proxy.clone());
        spawn("romm-wake", move || {
            if let Some(news) = wake_saves(pass.clone(), &data, &es, &cat, last, route_now, |delay| pass.pause(delay)) {
                Self::send_romm(&proxy, news);
            }
        });
    }

    fn launch_save(&self) -> Option<&SaveSync> {
        self.pending_launch.as_ref()?;
        self.romm.loaded()?.fetch.as_ref()?.saves.as_deref()
    }

    pub(crate) fn skip_romm_wait(&self, button: Button) -> bool {
        if button != CANCEL {
            return false;
        }
        let Some(save) = self.launch_save() else { return false };
        if !save.waiting.load(Ordering::Acquire) && !save.syncing.load(Ordering::Acquire) {
            return false;
        }
        save.launch.stop.store(true, Ordering::Release);
        if let Some(worker) = save.wait_thread.get() { worker.unpark(); }
        true
    }

    pub(crate) fn paint_romm_wait(&mut self, c: &mut Canvas) -> bool {
        let Some(save) = self.launch_save() else { return false };
        let title = if save.waiting.load(Ordering::Acquire) {
            "Waiting for Wi-Fi"
        } else if save.syncing.load(Ordering::Acquire) {
            "Syncing with RomM…"
        } else {
            return false;
        };
        let top = pocket_ui::kit::hint_bar_top(c.h);
        pocket_ui::palette::scoped(0, || {
            let (size, title) = self.text.fit_sizes(Face::Body, &[28, 26, 24, 22], title, c.w - 88);
            let w = self.text.width(Face::Body, size, &title);
            let h = pocket_ui::type_scale::px(size) as i32;
            let (x, y) = ((c.w - w + 40) / 2, top - 24);
            c.round_rect(x - 52, y - h * 4 / 5 - 6, w + 68, h + 12, 10, 0x161616);
            let turn = if pocket_ui::motion::level() == pocket_ui::motion::Motion::Off { 0 } else {
                (self.launch_at.map_or(0, |t| t.elapsed().as_millis()) / 125) as i32
            };
            super::app_frozen::spinner(c, x - 26, y - 10, turn);
            self.text.draw(c, Face::Body, size, x, y, pal().chalk, &title);
            c.rect(0, top, c.w, c.h - top, pal().void);
            pocket_ui::kit::page_hints(c, &mut self.text, &[("B", "Skip")]);
        });
        true
    }

    /// After the first frame: the list is read once again a while later, when paired. Which games' saves are RomM's is
    /// worked out once its state was read (`App::later_ready`); Pocket Sync stays closed until then.
    pub(crate) fn romm_after_start(&mut self) {
        // Whether it is paired is asked when the time comes (`StartRefresh`): nothing of `<data>/romm/` is read here.
        self.romm_installs_start();
        let proxy = self.proxy.clone();
        spawn("romm-later", move || {
            std::thread::sleep(REFRESH_AFTER_START);
            Self::send_romm(&proxy, RommNews::StartRefresh);
        });
    }

    /// A RomM game that landed without a start (sent from RomM's page): its system's BIOS files on a thread, as after a
    /// start's first download.
    pub(crate) fn romm_bios_after_install(&mut self, system: &str) {
        let r = self.romm.get();
        let (Some(account), Some(token)) = (r.account.clone(), r.token.clone()) else { return };
        if r.bios_refused.load(Ordering::Acquire) {
            return;
        }
        let (data, es, system, refused) = (self.data_dir.clone(), self.es_systems.clone(), system.to_string(), r.bios_refused.clone());
        spawn("romm-bios-install", move || bios_for_system(&*pocket_ui::romm_net::system(), &account.server, &token, &data, &es, &system, &bios_dirs(), &refused));
    }

    /// A start of `path`: its download when it is a RomM game (the preparation fetches it unless it is on the card).
    pub(crate) fn romm_fetch_for(&mut self, game: &pocket_ui::frozen::Game) -> Option<Arc<RommFetch>> {
        let (system, path) = (game.system.as_str(), game.path.as_path());
        // A start: an install from RomM's page or background download stops first (one download at a time). A shelf or
        // card download pauses and goes on after the game (`romm_resume_batch`).
        self.romm_installs_pause();
        if let Some(b) = self.romm.loaded().and_then(|r| r.batch.as_ref()) {
            b.pause_for_game();
        }
        // `get`: a start right after the first frame waits the few milliseconds the read of `<data>/romm/` may still take.
        let r = self.romm.get();
        r.gate.cancel_wake();
        let (Some(account), Some(token), Some(cat)) = (&r.account, &r.token, &r.catalog) else { return None };
        let entry = cat.find(system, path)?.clone();
        let (server, token) = (account.server.clone(), token.clone());
        let files = game_files(cat, &entry, path);
        let bios_refused = r.bios_refused.clone();
        // The start's Continue comes from RomM too, for the core that plays it (`romm_states`).
        let saves = self.romm_save_job(system, path).map(|mut j| {
            if game.emulator == romm_states::EMULATOR && !game.core.is_empty() {
                j.core = Some(game.core.clone());
            }
            j.runner = Some((game.emulator.clone(), game.core.clone(), game.mark.clone()));
            Arc::new(j)
        });
        Some(Arc::new(RommFetch { progress: Progress::default(), started: AtomicBool::new(false), entry, server, token, saves, data: self.data_dir.clone(), files, es: self.es_systems.clone(), bios_refused, bios_dirs: Arc::new(bios_dirs), net: pocket_ui::romm_net::system }))
    }

    /// A RomM game's save sync, when saves sync and the game's save is one pocket-core writes in a place of its own. A
    /// game that shares its file name with another of its system (`frozen::SHARED`: they share a save and states) is
    /// left out: whose save would it be.
    pub(crate) fn romm_save_sync(&mut self, system: &str, path: &Path) -> Option<Arc<SaveSync>> {
        self.romm_save_job(system, path).map(Arc::new)
    }

    /// [`App::romm_save_sync`] before it is shared, for a start or a game's end to add what they know.
    fn romm_save_job(&mut self, system: &str, path: &Path) -> Option<SaveSync> {
        self.romm_save_job_with_dirs(system, path, None)
    }

    fn romm_save_job_with_dirs(&mut self, system: &str, path: &Path, cached_dirs: Option<&[pocket_ui::library::SysInfo]>) -> Option<SaveSync> {
        let r = self.romm.get();
        let (Some(account), Some(token), Some(cat)) = (&r.account, &r.token, &r.catalog) else { return None };
        if !romm_saves::enabled(account, &r.book) {
            return None;
        }
        let entry = cat.find(system, path)?;
        let (rom_id, game, server, token, device_id, gate, on) = (entry.id, entry.name.clone(), account.server.clone(), token.clone(), account.device_id.clone(), r.gate.clone(), r.on.clone());
        let files = game_files(cat, entry, path);
        let rom_file = rom_file_hint(entry, &files);
        // Only RomM's game itself, where its download goes: another game of the card with the same file name elsewhere
        // (a subfolder, another build) is not RomM's and keeps its own save. Compare filenames case-insensitively inside
        // the system folder so FAT32/exFAT cards still sync when a file differs only in letter case.
        let owned_dirs;
        let dirs: &[pocket_ui::library::SysInfo] = match cached_dirs {
            Some(d) => d,
            None => {
                owned_dirs = pocket_ui::library::all_systems(&self.es_systems).unwrap_or_default();
                &owned_dirs
            }
        };
        if !dirs.iter().filter(|s| s.id == system).any(|s| same_rom_path(&entry.path_in(&s.path), path, entry.launch.is_some())) {
            return None;
        }
        let mut wanted_exts: Vec<String> = dirs
            .iter()
            .filter(|s| s.id == system)
            .flat_map(|s| s.extensions.iter())
            .filter(|e| !matches!(e.as_str(), "zip" | "7z" | "rar"))
            .cloned()
            .collect();
        wanted_exts.extend(
            pocket_ui::hostsys::shelf_extensions(system)
                .iter()
                .filter(|e| !matches!(**e, "zip" | "7z" | "rar"))
                .map(|e| e.to_string()),
        );
        wanted_exts.sort();
        wanted_exts.dedup();
        if self.romm_save_ambiguous_with_dirs(system, path, dirs) {
            println!("romm: no save sync for {}: another game of its system has the same name", path.display());
            return None;
        }
        let (emu, core) = self.runner_for_path(system, path);
        let core = (emu == romm_states::EMULATOR && !core.is_empty()).then_some(core);
        Some(SaveSync {
            rom_id,
            game,
            system: system.to_string(),
            path: path.to_path_buf(),
            gate,
            on,
            files,
            rom_file,
            wanted_exts,
            server,
            token,
            device_id,
            data: self.data_dir.clone(),
            before: Default::default(),
            just_downloaded: AtomicBool::new(false),
            core,
            runner: None,
            session: None,
            before_continue: Default::default(),
            launch: romm_saves::LaunchSave::default(),
            wake: None,
            awake: self.romm.get().awake,
            network: self.sys.net(),
            wait_thread: Default::default(),
            waiting: AtomicBool::new(false),
            syncing: AtomicBool::new(false),
        })
    }

    /// The (system, name) of every game on the card as the RomM save sync tells games apart: the system's own folders
    /// and any folder the library takes for it by name, the file's name without its ending, small letters. Shown and
    /// hidden games, while their file is there.
    fn romm_game_names_with(&self, infos: &[pocket_ui::library::SysInfo]) -> Vec<(String, String, PathBuf)> {
        let shown: Vec<PathBuf> = self.systems.iter().flat_map(|s| s.games.iter().map(|g| g.path.clone())).collect();
        let hidden: Vec<PathBuf> = self.library.hidden_games().map(Path::to_path_buf).collect();
        romm_game_names_from(infos, &shown, &hidden)
    }

    /// A RomM game the save sync can't tell apart for sure: another game of its system has the same name (in any case
    /// of letters, in any folder, shown or hidden: twins, a translation beside it, several "Disc 1.cue"). Such a game
    /// doesn't sync; its card says so (`romm_card_line`).
    fn romm_save_ambiguous(&self, system: &str, path: &Path) -> bool {
        let infos = pocket_ui::library::all_systems(&self.es_systems).unwrap_or_default();
        self.romm_save_ambiguous_with_dirs(system, path, &infos)
    }

    fn romm_save_ambiguous_with_dirs(&self, system: &str, path: &Path, infos: &[pocket_ui::library::SysInfo]) -> bool {
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()).map(str::to_lowercase) else { return true };
        self.romm_game_names_with(infos).iter().any(|(sys, st, p)| sys == system && *st == stem && p != path)
    }

    /// The game card's quiet RomM line: a RomM game whose saves would sync but can't, for its name.
    pub(crate) fn romm_card_line(&self, system: &str, path: &Path) -> Option<String> {
        let r = self.romm.shown()?;
        let (Some(account), Some(cat)) = (&r.account, &r.catalog) else { return None };
        if !romm_saves::enabled(account, &r.book) || cat.find(system, path).is_none() {
            return None;
        }
        self.romm_save_ambiguous(system, path).then(|| "Not synced: the name isn't unique".to_string())
    }

    /// A game starts (or a start that stopped waiting for its save): no RomM save is written until it ends. Waits for a
    /// write under way (one rename, rarely).
    pub(crate) fn romm_saves_game_starts(&mut self) {
        if let Some(r) = self.romm.loaded() {
            r.gate.close();
            if let Some(b) = &r.batch {
                b.pause_for_game();
            }
        }
        self.romm_installs_pause();
    }

    /// A game has ended (or its start never began): a shelf or card download it paused goes on with the games left.
    /// The `.part` pieces resume where they stopped; games downloaded meanwhile are skipped (`Plan::build`).
    pub(crate) fn romm_resume_batch(&mut self) {
        let Some(r) = self.romm.loaded() else { return };
        if r.batch.is_some() || self.running.is_some() || self.pending_launch.is_some() {
            return;
        }
        let Some((title, single, left)) = self.romm.get_mut().resume.take() else { return };
        let r = self.romm.get();
        let (Some(_), Some(_), Some(cat)) = (&r.account, &r.token, &r.catalog) else { return };
        let candidates: Vec<romm_download::Item> = left
            .into_iter()
            .filter_map(|(system, path)| {
                let entry = cat.find(&system, &path)?.clone();
                let files = game_files(cat, &entry, &path);
                Some(romm_download::Item { entry, path, files })
            })
            .collect();
        let plan = romm_download::Plan::build_on(title.clone(), candidates, &|p: &Path| self.romm_room(p), single);
        if plan.items.is_empty() {
            return;
        }
        if !plan.has_room() {
            self.romm_notice(Failure::NoRoom(plan.missing_bytes).words());
            return;
        }
        self.romm_start_batch(plan);
        self.toast = Some((format!("RomM download goes on · {}", pocket_ui::i18n::keep_name(&title)), std::time::Instant::now()));
    }

    /// A line for the shelf once the game ends. Warnings (something to know about a save) all wait their turn; of the
    /// plain "sent" lines only the last one is kept, and only said when no warning is.
    pub(crate) fn romm_line_later(&mut self, line: String) {
        let r = self.romm.get_mut();
        if plain_line(&line) {
            r.line_later = Some(line);
        } else if !r.warnings.contains(&line) {
            r.warnings.push_back(line);
        }
    }

    /// A save sync's line on the shelf. A warning shown a moment ago stays for its time: a plain line then isn't said,
    /// another warning waits its turn.
    pub(crate) fn romm_notice(&mut self, line: String) {
        let r = self.romm.get_mut();
        let busy = r.warned_at.is_some_and(|t| t.elapsed() < WARNING_FOR);
        if plain_line(&line) {
            if busy || !r.warnings.is_empty() {
                return;
            }
            self.notice = Some(pocket_ui::notice::Notice::new(line).more(pocket_ui::notice::more::ROMM));
            return;
        }
        if busy {
            if !r.warnings.contains(&line) {
                r.warnings.push_back(line);
            }
            return;
        }
        self.romm_warn_now(line);
    }

    /// A warning on the shelf now; the next waiting one comes after its time.
    fn romm_warn_now(&mut self, line: String) {
        let r = self.romm.get_mut();
        r.warned_at = Some(std::time::Instant::now());
        self.notice = Some(pocket_ui::notice::Notice::new(line).more(pocket_ui::notice::more::ROMM));
        let proxy = self.proxy.clone();
        spawn("romm-next-warning", move || {
            std::thread::sleep(WARNING_FOR);
            Self::send_romm(&proxy, RommNews::NextWarning);
        });
    }

    /// A game ended, or a start never began: RomM saves may be written again, and a line that came meanwhile is said.
    pub(crate) fn romm_saves_no_game(&mut self) {
        if self.romm.loaded().is_none() {
            return;
        }
        self.romm_resume_batch();
        let r = self.romm.get_mut();
        r.gate.open();
        let plain = r.line_later.take();
        if !r.warnings.is_empty() {
            // A moment after the game's own words on the way back (a save problem, a stuck game): none replaces these.
            r.warned_at = None;
            let proxy = self.proxy.clone();
            spawn("romm-warnings", move || {
                std::thread::sleep(AFTER_GAME_WORDS);
                Self::send_romm(&proxy, RommNews::NextWarning);
            });
        } else if let Some(line) = plain {
            self.romm_notice(line);
        }
    }

    /// A game ended: its save goes to RomM (or RomM's newer one comes), on a thread; the shelf's line when it is done.
    /// `session`: the emulator and core that played, and when the session began (seconds since 1970): the Continue it
    /// kept goes up too (`romm_states`).
    pub(crate) fn romm_saves_after_game(&mut self, system: &str, path: &Path, session: Option<(&str, &str, u64)>) {
        self.romm_saves_no_game();
        if !path.exists() {
            return;
        }
        if let Some(mut job) = self.romm_save_job(system, path) {
            if let Some((_, core, _)) = session.filter(|(emulator, core, _)| *emulator == romm_states::EMULATOR && !core.is_empty()) {
                job.core = Some(core.to_string());
            }
            job.session = session.filter(|(emulator, ..)| *emulator == romm_states::EMULATOR).map(|(_, core, started)| (core.to_string(), started));
            let job = Arc::new(job);
            let proxy = self.proxy.clone();
            spawn("romm-save-after", move || Self::send_romm(&proxy, job.after()));
        }
        // Started from Search while Show games keeps it off the shelf: downloaded now, so the shelf shows it.
        if self.off_shelf_system(system, path).is_some() {
            self.library_rescan("a RomM game downloaded");
        }
        // And every save that waits, of any game: RomM may answer again (they run one after the other).
        self.romm_saves_retry();
    }

    /// Saves that couldn't go up yet go now, one after the other (after the list was read: RomM answers).
    /// Reads retry books, `es_systems.cfg`, and ROM existence off the UI thread.
    fn romm_saves_retry(&mut self) {
        if self.running.is_some() {
            return;
        }
        let r = self.romm.get();
        let (Some(account), Some(_), Some(cat)) = (&r.account, &r.token, &r.catalog) else { return };
        if !romm_saves::enabled(account, &r.book) {
            return;
        }
        let book_retry = r.book.to_retry();
        let cat = Arc::clone(cat);
        let data = self.data_dir.clone();
        let es = self.es_systems.clone();
        let proxy = self.proxy.clone();
        spawn("romm-retry-scan", move || {
            let (candidates, dirs) = romm_retry_candidates(&data, &es, &cat, book_retry);
            if !candidates.is_empty() {
                Self::send_romm(&proxy, RommNews::RetryReady { candidates, dirs: Arc::new(dirs), wake: None });
            }
        });
    }

    /// Tells Pocket Sync which games RomM save sync owns now: every RomM game while it is on, none while it is off.
    /// Runs `es_systems.cfg` resolution and catalog traversal on a worker thread so the UI thread never blocks.
    /// Until the list is there Pocket Sync moves nothing, and one that can't be read is asked for again.
    pub(crate) fn romm_saves_owned_update(&mut self) {
        self.pocket_sync_owned_unknown();
        let Some(ask) = self.romm.get_mut().owned_ask() else {
            self.pocket_sync_set_owned(Vec::new());
            return;
        };
        let (data, es) = (self.data_dir.clone(), self.es_systems.clone());
        let shown: Vec<PathBuf> = self.systems.iter().flat_map(|s| s.games.iter().map(|g| g.path.clone())).collect();
        let hidden: Vec<PathBuf> = self.library.hidden_games().map(Path::to_path_buf).collect();
        let proxy = self.proxy.clone();
        let began = spawn("romm-owned", move || {
            let gen = ask.gen;
            let found = ask.run(&data, &es, &shown, &hidden);
            Self::send_romm(&proxy, RommNews::SavesOwned { gen, found });
        });
        if !began {
            self.pocket_sync_owned_failed();
        }
    }

    /// The Sync saves switch for syncs under way (set at once on a press; the book on the card follows on a thread).
    fn romm_saves_switch(&mut self, on: bool) {
        let r = self.romm.get_mut();
        r.on.store(on, Ordering::Release);
        if !on { r.gate.cancel_wake(); }
    }

    /// The start's download is under way (its bar shows instead of "Loading the game…").
    pub(crate) fn romm_downloading(&self) -> bool {
        self.romm.loaded().and_then(|r| r.fetch.as_ref()).is_some_and(|f| f.started.load(Ordering::Relaxed))
    }

    /// Something moves on the page: a thread works, or the pairing waits for its code or the approval.
    pub(crate) fn romm_animating(&self) -> bool {
        self.romm.loaded().is_some_and(|r| {
            r.page.as_ref().is_some_and(|p| p.busy.is_some() || matches!(p.view, View::Pairing { .. }))
                || (r.sheet.is_some() && r.batch.is_some())
        })
    }

    // ---- single-game download, shelf batch download, and single-game save sync ------------------------------------

    /// True when a RomM sheet is open: the shelf download, or the choice between two saves over a game's card.
    pub(crate) fn romm_sheet_open(&self) -> bool {
        self.romm.loaded().is_some_and(|r| r.sheet.is_some() || r.choice.is_some())
    }

    /// Selection mark for UI sounds while a RomM sheet is open.
    pub(crate) fn romm_sheet_mark(&self) -> Option<(u8, usize)> {
        if let Some(c) = self.romm.loaded().and_then(|r| r.choice.as_ref()) {
            return Some((3 + c.page.busy as u8, c.page.sel));
        }
        self.romm.loaded().and_then(|r| r.sheet.as_ref()).map(|s| match &s.mode {
            SheetMode::Confirm(_) => (0, 0),
            SheetMode::Running { sel, .. } => (1, *sel),
            SheetMode::Done(_) => (2, 0),
        })
    }

    /// Quiet shelf status note while a background RomM download runs.
    pub(crate) fn romm_download_shelf_note(&self) -> Option<String> {
        self.romm.loaded().and_then(|r| r.batch.as_ref()).map(|b| b.shelf_note())
    }

    /// Rebuilds the open card's rows if the open card is `path` (e.g. Download disappears once the file lands, or Sync
    /// saves updates with its result).
    fn romm_refresh_open_card(&mut self, path: &Path) {
        if self.card.as_ref().is_some_and(|o| o.path == path) {
            self.card_rows_again();
        }
    }

    /// Game card row to download an undownloaded RomM game without starting the emulator.
    pub(crate) fn romm_download_card_row(&self, system: &str, path: &Path) -> Option<pocket_ui::game_card::CuratorRow> {
        if self.kids_live() || pocket_ui::device::darkos_port() || path.exists() {
            return None;
        }
        let r = self.romm.shown()?;
        let (Some(_), Some(_), Some(cat)) = (&r.account, &r.token, &r.catalog) else { return None };
        let own = pocket_ui::region_pairs::own_system(system, path);
        let entry = cat.find(own, path).or_else(|| cat.find(system, path))?;
        if let Some(b) = r.batch.as_ref().filter(|b| b.includes(path)) {
            return Some(pocket_ui::game_card::CuratorRow {
                kind: pocket_ui::game_card::RowKind::RommDownload,
                title: "Downloading".into(),
                line: b.card_line(path),
            });
        }
        let line = if entry.size > 0 {
            format!("Download from RomM · {}", pocket_ui::storage::size_localized(entry.size))
        } else {
            "Download from RomM".into()
        };
        Some(pocket_ui::game_card::CuratorRow {
            kind: pocket_ui::game_card::RowKind::RommDownload,
            title: "Download".into(),
            line,
        })
    }

    /// Game card row to sync a downloaded RomM game's saves and Continue state now.
    pub(crate) fn romm_sync_card_row(&self, system: &str, path: &Path) -> Option<pocket_ui::game_card::CuratorRow> {
        if self.kids_live() || !path.exists() {
            return None;
        }
        let r = self.romm.shown()?;
        let (Some(account), Some(_), Some(cat)) = (&r.account, &r.token, &r.catalog) else { return None };
        if !romm_saves::enabled(account, &r.book) {
            return None;
        }
        let own = pocket_ui::region_pairs::own_system(system, path);
        let entry = cat.find(own, path).or_else(|| cat.find(system, path))?;
        if self.romm_save_ambiguous(own, path) {
            return None;
        }
        save_place(own, &entry.name, path)?;
        let line = match &r.manual_sync {
            Some(ManualSyncState::Running(p)) if p == path => "Syncing with RomM…".to_string(),
            _ if r.book.conflict(entry.id).is_some() => {
                let (title, line) = romm_page::TWO_SAVES_ROW;
                return Some(pocket_ui::game_card::CuratorRow { kind: pocket_ui::game_card::RowKind::RommSyncSaves, title: title.into(), line: line.into() });
            }
            Some(ManualSyncState::Done { path: p, line }) if p == path => line.clone(),
            _ if r.book.games.get(&entry.id).is_some_and(|b| b.waiting) => "A save is waiting to go to RomM".to_string(),
            _ => "Sync this game's save with RomM".to_string(),
        };
        Some(pocket_ui::game_card::CuratorRow {
            kind: pocket_ui::game_card::RowKind::RommSyncSaves,
            title: "Sync saves".into(),
            line,
        })
    }

    /// The storage `path` downloads to and its free bytes (`Plan::build_on`), `POCKETUI_FREE_BYTES` in a made-up run.
    fn romm_room(&self, path: &Path) -> Option<(u64, u64)> {
        if std::env::var_os("POCKETUI_MOCK").is_some() {
            if let Ok(v) = std::env::var("POCKETUI_FREE_BYTES") {
                return v.trim().parse().ok().map(|free| (0, free));
            }
        }
        romm_download::room_for(path)
    }

    /// A on the game card's Download row: starts downloading this game without launching it, or
    /// stops it if it is already downloading.
    pub(crate) fn romm_card_download(&mut self) {
        let Some((system, name, path)) = self.card.as_ref().map(|o| (o.system.clone(), o.name.clone(), o.path.clone())) else {
            return;
        };
        if path.exists() {
            self.toast = Some((format!("Already on this Pocket · {}", pocket_ui::i18n::keep_name(&name)), std::time::Instant::now()));
            self.romm_refresh_open_card(&path);
            return;
        }
        if let Some(b) = self.romm.get().batch.clone() {
            if b.includes(&path) {
                // One game's download stops; a shelf's goes on without this game (the row said which).
                if b.single || b.total_games <= 1 {
                    b.request_stop();
                } else {
                    b.remove(&path);
                }
                self.romm_refresh_open_card(&path);
            } else {
                self.romm.get_mut().sheet = Some(BatchSheet::running(b.title.clone()));
            }
            return;
        }
        let own = pocket_ui::region_pairs::own_system(&system, &path).to_string();
        let item = {
            let r = self.romm.get();
            let (Some(_), Some(_), Some(cat)) = (&r.account, &r.token, &r.catalog) else { return };
            let Some(entry) = cat.find(&own, &path).or_else(|| cat.find(&system, &path)).cloned() else { return };
            let files = game_files(cat, &entry, &path);
            romm_download::Item { entry, path: path.clone(), files }
        };
        let plan = romm_download::Plan::build_on(name.clone(), vec![item], &|p: &Path| self.romm_room(p), true);
        if !plan.has_room() {
            self.romm_notice(Failure::NoRoom(plan.missing_bytes).words());
            return;
        }
        if plan.items.is_empty() {
            return;
        }
        self.romm_start_batch(plan);
        self.romm_refresh_open_card(&path);
        self.toast = Some((format!("Downloading from RomM · {}", pocket_ui::i18n::keep_name(&name)), std::time::Instant::now()));
    }

    /// A on the game card's Sync saves row: runs RomM save and Continue sync for this game only. With two different saves
    /// the row opens the choice between them instead.
    pub(crate) fn romm_card_sync_saves(&mut self) {
        let Some((system, path)) = self.card.as_ref().map(|o| (o.system.clone(), o.path.clone())) else {
            return;
        };
        if matches!(&self.romm.get().manual_sync, Some(ManualSyncState::Running(p)) if *p == path) {
            return;
        }
        let own = pocket_ui::region_pairs::own_system(&system, &path).to_string();
        let Some(mut job) = self.romm_save_job(&own, &path).or_else(|| self.romm_save_job(&system, &path)) else {
            self.romm_notice("Save sync isn't available for this game.".into());
            return;
        };
        let (emulator, core) = self.runner_for_path(&own, &path);
        if emulator == romm_states::EMULATOR && !core.is_empty() {
            let mark = self.recents.list.iter().find(|r| r.path == path).and_then(|r| r.frozen.clone());
            job.core = Some(core.clone());
            job.runner = Some((emulator, core, mark));
        }
        if self.romm.get().book.conflict(job.rom_id).is_some() {
            self.romm_open_choice(path, job);
            return;
        }
        self.romm.get_mut().manual_sync = Some(ManualSyncState::Running(path.clone()));
        self.romm_refresh_open_card(&path);
        let proxy = self.proxy.clone();
        spawn("romm-save-manual", move || {
            let (line, is_error, came) = job.manual();
            Self::send_romm(&proxy, RommNews::ManualSyncDone { path, line, is_error, came });
        });
    }

    /// Opens the choice between the game's two saves; a thread reads them.
    fn romm_open_choice(&mut self, path: PathBuf, job: SaveSync) {
        let r = self.romm.get_mut();
        r.close_choice();
        r.choice_gen += 1;
        let (gen, job) = (r.choice_gen, Arc::new(job));
        r.choice = Some(ChoiceUi { page: SaveChoice::new(job.game.clone()), path: path.clone(), job: job.clone(), gen, stop: Default::default() });
        let proxy = self.proxy.clone();
        spawn("romm-save-look", move || {
            let (end, came) = job.choice_look();
            Self::send_romm_choice(&proxy, &job, ChoiceNews { gen, path, end, came });
        });
    }

    /// The news of a choice, and after it where RomM's save came from (asking takes its time).
    fn send_romm_choice(proxy: &winit::event_loop::EventLoopProxy<UserEvent>, job: &SaveSync, news: ChoiceNews) {
        let (gen, next) = (news.gen, news.end.next.clone());
        Self::send_romm(proxy, RommNews::Choice(Box::new(news)));
        if let Some(from) = next.and_then(|seen| job.choice_from(&seen)) {
            Self::send_romm(proxy, RommNews::ChoiceFrom(gen, from));
        }
    }

    fn romm_choice_input(&mut self, b: Button) {
        let r = self.romm.get_mut();
        let Some(c) = r.choice.as_mut() else { return };
        match c.page.press(b, CONFIRM, CANCEL) {
            ChoiceAct::None => {}
            ChoiceAct::Close => r.close_choice(),
            ChoiceAct::Keep(seen, pick) => {
                let (job, gen, path, stop) = (c.job.clone(), c.gen, c.path.clone(), c.stop.clone());
                r.manual_sync = Some(ManualSyncState::Running(path.clone()));
                self.romm_refresh_open_card(&path);
                let proxy = self.proxy.clone();
                spawn("romm-save-choice", move || {
                    let (end, came) = job.choose(&seen, pick, &stop);
                    Self::send_romm_choice(&proxy, &job, ChoiceNews { gen, path, end, came });
                });
            }
        }
    }

    /// The choice between two saves: what it is about, a row for each save, and what becomes of the other one.
    fn paint_romm_choice(&mut self, c: &mut Canvas, page: &SaveChoice) {
        use pocket_ui::type_scale;
        c.clear(pal().void);
        self.sheet_header_sizes(c, romm_page::TWO_SAVES_ROW.0, &[50, 42, 37, 32]);
        let rows = page.rows();
        let foot = match () {
            _ if page.busy => "Keeping…",
            _ if rows.is_empty() => "Syncing with RomM…",
            _ if HISTORY => "The other one stays in Older saves.",
            _ => "The other one stays in the backup folder.",
        };
        let _ = pocket_ui::kit::footer(c, &mut self.text, &mut self.hits, page.hints(), foot, 2, pal().text);
        let foot_top = pocket_ui::kit::footer_reserved_top(c.h, 2);
        let (pad, left) = (NU_PAD, NU_PAD + NU_BTN_PAD);
        let width = c.w - 2 * left;
        // The rows keep their height; the words above them take what is left.
        let row_h = type_scale::px(37) as i32 + type_scale::line(28, 8) + 36;
        let mut y = pocket_ui::kit::header_bottom(c.h) + 18 + type_scale::px(37) as i32;
        let game = self.text.fit_name(Face::Title, 37, &page.game, width);
        self.text.draw_name(c, Face::Title, 37, left, y, pal().chalk, &game);
        let step = type_scale::line(28, 8);
        y += step + 8;
        let bottom = foot_top - 2 * (row_h + 8) - 24;
        // Why the last choice didn't count stands here, not beside the hints: it is too long for the foot in Large text.
        let (words, color) = match &page.message {
            Some(why) => (why.as_str(), pal().alert),
            None => ("This Pocket and RomM have different saves of this game. Choose which one to keep playing.", pal().dust),
        };
        y = self.text.paragraph(c, Face::Body, 28, (left, y), width, step, bottom, color, words);
        y += 4;
        for (i, row) in rows.iter().enumerate() {
            let selected = i == page.sel;
            self.hits.row(Area::new(pad, y, c.w - 2 * pad, row_h), i);
            if selected {
                pocket_ui::kit::selection(c, pad, y, c.w - 2 * pad, row_h);
            }
            let (fg, dim) = if selected { (pal().ink, pal().label_dust) } else { (pal().text, pal().dust) };
            let base = y + 18 + type_scale::px(37) as i32 * 4 / 5;
            let label = self.text.fit(Face::Title, 37, row.label, width);
            self.text.draw(c, Face::Title, 37, left, base, fg, &label);
            let (px, line) = self.text.fit_sizes(Face::Body, &[28, 26, 24], &row.line, width);
            self.text.draw(c, Face::Body, px, left, base + type_scale::line(28, 14), dim, &line);
            y += row_h + 8;
        }
        self.hits.list(page.sel, rows.len(), 0.0, (row_h + 8) as f32);
    }

    /// The console shelf or Favourites shelf the user is currently browsing (or highlighting on Home).
    fn romm_active_shelf(&self) -> Option<(String, Vec<(String, PathBuf)>)> {
        let system_games = |s: usize| -> Option<(String, Vec<(String, PathBuf)>)> {
            let sys = self.systems.get(s)?;
            let games = sys.games.iter().map(|g| (sys.own_id(&g.path).to_string(), g.path.clone())).collect();
            Some((sys.fullname.clone(), games))
        };
        let fav_games = || -> (String, Vec<(String, PathBuf)>) {
            let games = self
                .favorite_items()
                .into_iter()
                .filter_map(|item| match item {
                    super::Item::Game(s, g) => {
                        let sys = self.systems.get(s)?;
                        let game = sys.games.get(g)?;
                        Some((sys.own_id(&game.path).to_string(), game.path.clone()))
                    }
                    _ => None,
                })
                .collect();
            ("Favourites".to_string(), games)
        };
        match self.screen {
            super::Screen::Games(s) => system_games(s),
            super::Screen::Favorites => Some(fav_games()),
            super::Screen::Home => match self.items.get(self.sel).copied() {
                Some(super::Item::System(s)) => system_games(s),
                Some(super::Item::Favorites) => Some(fav_games()),
                _ => None,
            },
            _ => None,
        }
    }

    /// Quick settings offer for `Row::RommDownload`: active progress if running, else count and total size of
    /// undownloaded RomM games on the current console or Favourites shelf.
    fn romm_shelf_offer(&self) -> Option<(String, bool)> {
        if pocket_ui::device::darkos_port() {
            return None;
        }
        let r = self.romm.loaded()?;
        if r.account.is_none() || r.token.is_none() {
            return None;
        }
        if let Some(b) = &r.batch {
            return Some((b.quick_value(), true));
        }
        let cat = r.catalog.as_ref()?;
        let (_, games) = self.romm_active_shelf()?;
        let mut count = 0usize;
        let mut bytes = 0u64;
        let mut seen = std::collections::HashSet::new();
        for (sys, path) in games {
            if !seen.insert(path.clone()) || !pocket_ui::romm_shelf::is_remote(&path) {
                continue;
            }
            if let Some(entry) = cat.find(&sys, &path) {
                count += 1;
                bytes = bytes.saturating_add(entry.size);
            }
        }
        if count == 0 {
            return None;
        }
        Some((format!("{} · {}", romm_page::games_line(count), pocket_ui::storage::size_localized(bytes)), false))
    }

    /// Opens the RomM shelf download sheet from Quick settings (`Row::RommDownload`).
    pub(crate) fn romm_open_shelf_download(&mut self) {
        if let Some(b) = self.romm.get().batch.clone() {
            self.romm.get_mut().sheet = Some(BatchSheet::running(b.title.clone()));
            return;
        }
        let Some((title, games)) = self.romm_active_shelf() else { return };
        let candidates: Vec<romm_download::Item> = {
            let r = self.romm.get();
            let Some(cat) = r.catalog.as_ref() else { return };
            games
                .into_iter()
                .filter_map(|(sys, path)| {
                    let entry = cat.find(&sys, &path)?.clone();
                    let files = game_files(cat, &entry, &path);
                    Some(romm_download::Item { entry, path, files })
                })
                .collect()
        };
        let plan = romm_download::Plan::build_on(title, candidates, &|p: &Path| self.romm_room(p), false);
        if plan.items.is_empty() {
            self.toast = Some(("All games on this shelf are already on this Pocket.".into(), std::time::Instant::now()));
            return;
        }
        self.romm.get_mut().sheet = Some(BatchSheet::confirm(plan));
    }

    /// Starts downloading `plan` sequentially on a background thread without launching any game.
    fn romm_start_batch(&mut self, plan: romm_download::Plan) {
        self.romm_installs_pause();
        let r = self.romm.get_mut();
        let (Some(account), Some(token)) = (r.account.clone(), r.token.clone()) else { return };
        let progress = Arc::new(BatchProgress::new(&plan));
        r.batch = Some(progress.clone());
        // A new run replaces what a game paused.
        r.resume = None;
        r.batch_gen = r.batch_gen.wrapping_add(1);
        let gen = r.batch_gen;
        let (proxy, data, es, refused) = (self.proxy.clone(), self.data_dir.clone(), self.es_systems.clone(), r.bios_refused.clone());
        let tick_progress = progress.clone();
        let tick_proxy = proxy.clone();
        let finished = Arc::new(AtomicBool::new(false));
        let tick_finished = finished.clone();
        spawn("romm-batch-tick", move || {
            let mut last = (0u64, 0usize);
            while !tick_finished.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(250));
                if tick_finished.load(Ordering::Acquire) {
                    break;
                }
                let now = (tick_progress.overall_done(), tick_progress.done_games.load(Ordering::Relaxed));
                if now != last {
                    last = now;
                    // Bytes that move keep the Pocket awake (`romm_download_keeps_awake`).
                    tick_progress.note_moved_at(std::time::Instant::now());
                    Self::send_romm(&tick_proxy, RommNews::BatchTick);
                }
            }
        });
        let (fail_finished, fail_proxy, title) = (finished.clone(), proxy.clone(), plan.title.clone());
        let single_name = plan.single.then(|| plan.items.first().map_or_else(|| plan.title.clone(), |i| i.entry.name.clone()));
        let total = plan.items.len();
        let started = spawn("romm-batch", move || {
            let net = pocket_ui::romm_net::system();
            let systems = pocket_ui::library::all_systems(&es).unwrap_or_default();
            let dirs = bios_dirs();
            let report = romm_download::run_batch(
                &*net,
                &account.server,
                &token,
                &data,
                &systems,
                &dirs,
                &refused,
                &plan,
                &progress,
                &|item, fresh| Self::send_romm(&proxy, RommNews::BatchGameDone { path: item.path.clone(), fresh }),
            );
            finished.store(true, Ordering::Release);
            Self::send_romm(&proxy, RommNews::BatchDone(Box::new(report), gen));
        });
        // No thread for the run: the tick thread ends, and the run ends at once with the reason, never stuck "downloading".
        if !started {
            fail_finished.store(true, Ordering::Release);
            let report = RunReport {
                title,
                total,
                downloaded: 0,
                skipped: 0,
                failed: 0,
                stopped: false,
                error: Some(Failure::CantWrite),
                single_name,
                paused: false,
                left: Vec::new(),
            };
            Self::send_romm(&fail_proxy, RommNews::BatchDone(Box::new(report), gen));
        }
    }

    /// Since when a running RomM download keeps auto-sleep off (`BatchProgress::awake_since`): its start or the last
    /// time its bytes moved, capped as updates are (`update::busy_blocks_sleep`).
    pub(crate) fn romm_download_awake_since(&self) -> Option<std::time::Instant> {
        self.romm.loaded().and_then(|r| r.batch.as_ref()).map(|b| b.awake_since())
    }

    pub(crate) fn romm_sheet_input(&mut self, b: Button) {
        if self.romm.get().choice.is_some() {
            return self.romm_choice_input(b);
        }
        let out = {
            let Some(sheet) = self.romm.get_mut().sheet.as_mut() else { return };
            sheet.press(b, CONFIRM, CANCEL)
        };
        match out {
            SheetOut::None => {}
            SheetOut::Close => {
                self.romm.get_mut().sheet = None;
            }
            SheetOut::Start(plan) => {
                self.romm_start_batch(plan);
            }
            SheetOut::Stop => {
                if let Some(b) = self.romm.get().batch.as_ref() {
                    b.request_stop();
                }
            }
        }
    }

    /// Paints the choice between two saves, or the RomM shelf download sheet (`Confirm`, `Running`, `Done`).
    pub(crate) fn paint_romm_sheet(&mut self, c: &mut Canvas) {
        if let Some(page) = self.romm.get().choice.as_ref().map(|u| u.page.clone()) {
            return self.paint_romm_choice(c, &page);
        }
        let (sheet, batch) = {
            let r = self.romm.get_mut();
            let Some(sheet) = r.sheet.take() else { return };
            (sheet, r.batch.clone())
        };
        c.clear(pal().void);
        let heading = sheet.heading();
        self.sheet_header(c, &heading);
        let hints = sheet.hints();
        let (footer_text, footer_color) = match &sheet.mode {
            SheetMode::Confirm(p) if !p.has_room() => ("Free up space on this Pocket, then try again.", pal().alert),
            SheetMode::Confirm(_) => ("Games download into their console folders without starting.", pal().text),
            SheetMode::Running { sel: 0, .. } => ("The download keeps going while you browse and pauses while you play.", pal().text),
            SheetMode::Running { .. } => ("Stops after the current piece. Already downloaded games stay.", pal().text),
            SheetMode::Done(_) => ("Downloaded games stay on this Pocket and play offline.", pal().text),
        };
        let _ = pocket_ui::kit::footer(c, &mut self.text, &mut self.hits, hints, footer_text, 2, footer_color);
        let foot_top = pocket_ui::kit::footer_reserved_top(c.h, 2);
        let (pad, left) = (NU_PAD, NU_PAD + NU_BTN_PAD);
        let right = c.w - pad;
        let width = right - NU_BTN_PAD - left;
        let top = pocket_ui::kit::header_bottom(c.h) + 18;
        let px28 = pocket_ui::type_scale::px(28) as i32;
        let px24 = pocket_ui::type_scale::px(24) as i32;
        let step28 = pocket_ui::type_scale::line(28, 8);
        let step24 = pocket_ui::type_scale::line(24, 8);
        let row_h = pocket_ui::type_scale::row(56, 34).min((foot_top - top) / 4).max(pocket_ui::type_scale::px(34) as i32 + 12);

        match &sheet.mode {
            SheetMode::Confirm(plan) => {
                let mut lines: Vec<(String, u32, u32)> = Vec::new();
                lines.push((romm_download::plan_count_line(plan.items.len(), plan.total_bytes), 28, pal().chalk));
                if plan.skipped_existing > 0 {
                    lines.push((romm_download::skipped_line(plan.skipped_existing), 24, pal().dust));
                }
                if let Some((space, alert)) = romm_download::space_line(plan.free_bytes, plan.missing_bytes) {
                    lines.push((space, 24, if alert { pal().alert } else { pal().dust }));
                }
                let mut wrapped: Vec<(String, u32, u32, i32)> = Vec::new();
                let mut content_h = 20;
                for (text, size, color) in lines {
                    let step = if size == 28 { step28 } else { step24 };
                    for l in self.text.wrap_prose(Face::Body, size, &text, width) {
                        wrapped.push((l, size, color, step));
                        content_h += step;
                    }
                    content_h += 8;
                }
                let panel_h = (content_h + 12).min(foot_top - top - row_h - 32).max(80);
                pocket_ui::kit::panel(c, pad, top, c.w - 2 * pad, panel_h);
                let mut y = top + 16 + px28 * 4 / 5;
                for (l, size, color, step) in wrapped {
                    if y + 4 > top + panel_h {
                        break;
                    }
                    self.text.draw(c, Face::Body, size, left, y, color, &l);
                    y += step;
                }
                if plan.has_room() && !plan.items.is_empty() {
                    let ry = top + panel_h + 18;
                    if ry + row_h <= foot_top - 6 {
                        pocket_ui::kit::selection(c, pad, ry, right - pad, row_h);
                        let label = if plan.items.len() == 1 { "Download game" } else { "Download all games" };
                        let base = ry + row_h / 2 + pocket_ui::type_scale::mid(34);
                        self.text.draw(c, Face::Body, 34, left, base, pal().ink, label);
                        let val = pocket_ui::storage::size_localized(plan.total_bytes);
                        pocket_ui::kit::row_value(c, &mut self.text, 34, right - NU_BTN_PAD, base, &val, true);
                    }
                }
            }
            SheetMode::Running { sel, .. } => {
                let (current_line, bytes_left, bytes_right, fraction) = match &batch {
                    Some(b) => {
                        let name = b.active_name();
                        let title_line = if b.single || b.total_games <= 1 {
                            name
                        } else {
                            format!("{} / {} · {name}", b.index(), b.total_games)
                        };
                        let right_line = if b.single || b.total_games <= 1 {
                            String::new()
                        } else {
                            format!(
                                "{} / {}",
                                pocket_ui::storage_space::size(b.overall_done()),
                                pocket_ui::storage_space::size(b.overall_total),
                            )
                        };
                        (title_line, b.current_bytes_line(), right_line, b.overall_fraction())
                    }
                    None => ("Starting download".into(), String::new(), String::new(), 0.0),
                };
                let panel_h = (px28 + 26 + 14 + 22 + px24 + 28).min(foot_top - top - 2 * row_h - 36).max(96);
                pocket_ui::kit::panel(c, pad, top, c.w - 2 * pad, panel_h);
                let mut y = top + 16 + px28 * 4 / 5;
                let shown = self.text.fit_name(Face::Body, 28, &current_line, width);
                self.text.draw_name(c, Face::Body, 28, left, y, pal().chalk, &shown);
                y += 22;
                c.round_rect(left, y, width, 12, 6, pal().spine);
                let filled = (width as f32 * fraction) as i32;
                if filled > 0 {
                    c.round_rect(left, y, filled.max(12), 12, 6, pal().chalk);
                }
                y += 12 + 16 + px24 * 4 / 5;
                if y <= top + panel_h - 6 {
                    let rw = if bytes_right.is_empty() { 0 } else { self.text.width(Face::Body, 24, &bytes_right) + 20 };
                    let bl = self.text.fit(Face::Body, 24, &bytes_left, (width - rw).max(80));
                    self.text.draw(c, Face::Body, 24, left, y, pal().dust, &bl);
                    if !bytes_right.is_empty() {
                        self.text.draw_right(c, Face::Body, 24, right - NU_BTN_PAD, y, pal().dust, &bytes_right);
                    }
                }
                let rows = [("Keep browsing", false), ("Stop download", true)];
                let ry0 = top + panel_h + 18;
                for (i, (label, is_stop)) in rows.iter().enumerate() {
                    let ry = ry0 + i as i32 * (row_h + 6);
                    if ry + row_h > foot_top - 4 {
                        break;
                    }
                    let selected = *sel == i;
                    if selected {
                        pocket_ui::kit::selection(c, pad, ry, right - pad, row_h);
                    }
                    let fg = match (selected, *is_stop) {
                        (true, _) => pal().ink,
                        (false, true) => pal().alert,
                        (false, false) => pal().text,
                    };
                    let base = ry + row_h / 2 + pocket_ui::type_scale::mid(34);
                    self.text.draw(c, Face::Body, 34, left, base, fg, label);
                }
            }
            SheetMode::Done(report) => {
                let status = if report.ok() {
                    "Download complete"
                } else if report.stopped {
                    "Download stopped"
                } else {
                    "Download finished"
                };
                let summary = report.summary_line();
                let color = if report.error.is_some() || report.failed > 0 { pal().alert } else { pal().chalk };
                let wrapped = self.text.wrap_prose(Face::Body, 28, &summary, width);
                let panel_h = (px24 + 20 + wrapped.len() as i32 * step28 + 32).min(foot_top - top - row_h - 32).max(96);
                pocket_ui::kit::panel(c, pad, top, c.w - 2 * pad, panel_h);
                let mut y = top + 16 + px24 * 4 / 5;
                self.text.draw(c, Face::Body, 24, left, y, pal().dust, status);
                y += step24 + 6;
                for l in wrapped {
                    if y + 4 > top + panel_h {
                        break;
                    }
                    self.text.draw(c, Face::Body, 28, left, y, color, &l);
                    y += step28;
                }
                let ry = top + panel_h + 18;
                if ry + row_h <= foot_top - 6 {
                    pocket_ui::kit::selection(c, pad, ry, right - pad, row_h);
                    let base = ry + row_h / 2 + pocket_ui::type_scale::mid(34);
                    self.text.draw(c, Face::Body, 34, left, base, pal().ink, "Close");
                }
            }
        }
        self.romm.get_mut().sheet = Some(sheet);
    }

    /// Where the page's selection stands: a change is what the menu sounds answer.
    pub(crate) fn romm_row(&self) -> Option<(usize, bool, u8)> {
        self.romm.loaded().and_then(|r| r.page.as_ref()).map(|p| (p.sel, p.paired(), match p.view {
            View::List => 0,
            View::Pairing { .. } => 1,
            View::Keyboard(..) => 2,
        }))
    }

    /// `--snapshot romm[:paired|:pairing|:code|:typing|:error|:old|:signedout|:busy|:unpair|:nolist|:empty|:artfirst|:artfirston]` draws the page with
    /// made-up data.
    pub(crate) fn romm_snapshot(&mut self, state: &str) -> bool {
        let Some(rest) = state.strip_prefix("romm") else { return false };
        let mode = rest.trim_start_matches(':');
        if matches!(mode, "batch-confirm" | "batch-nospace" | "batch-progress" | "batch-done" | "card-download" | "card-sync" | "card-sync-done" | "card-conflict" | "save-choice" | "save-choice-changed") {
            return self.romm_qol_snapshot(mode);
        }
        // Save sync (`romm_saves`): `saves` its row with the last sync, `savesoff` switched off, `saveswait` two saves that
        // wait, `savesread` a pairing that may only read ("Pair again"), `justpaired` the line right after pairing. Sync Continue
        // states (`romm_states`): `states` its row, `statesoff` switched off.
        // Show games and Box art for (`romm_shelf`): `big` a new pairing's list of 12,345 games (art for downloaded games, the
        // page says why), `free` Delete art asking with the size, `downloaded` Show games: Downloaded.
        // Box art from RomM first (`romm::covers_first`): `artfirst` its row Off, `artfirston` switched on.
        // Download BIOS files (`romm_bios`): `bios` its row, `biosbusy` 2 of 5 files, `biosdone` 3 downloaded, `biosall` all
        // here already, `biosnone` RomM has none, `biosread` a pairing RomM refused them ("Pair again").
        let account = Account { server: "http://192.0.2.10:8080".into(), user: "sam".into(), device_id: None, saves: mode != "savesread" };
        let summary = Summary { games: 214, systems: 9, skipped: 12, fetched: now_secs().saturating_sub(300), cut: false };
        let paired = matches!(mode, "paired" | "busy" | "unpair" | "signedout" | "nolist" | "empty" | "saves" | "savesoff" | "saveswait" | "savesread" | "states" | "statesoff" | "justpaired" | "big" | "free" | "downloaded" | "artfirst" | "artfirston" | "bios" | "biosbusy" | "biosdone" | "biosall" | "biosnone" | "biosread");
        let server = (!mode.is_empty() && mode != "typing").then(|| account.server.clone());
        let summary = match mode {
            "nolist" => None,
            "empty" => Some(Summary { games: 0, systems: 0, skipped: 7, ..summary }),
            "big" | "free" | "downloaded" => Some(Summary { games: 12_345, systems: 21, ..summary }),
            _ => paired.then_some(summary),
        };
        let mut page = RommPage::new(paired.then(|| account.clone()), server, summary);
        let (a, b) = (Button::East, Button::South);
        let at = |page: &RommPage, row: Row| page.rows().iter().position(|r| *r == row).unwrap_or(0);
        match mode {
            "pairing" => {
                page.sel = 1;
                page.press(a, a, b);
            }
            "code" => {
                page.sel = 1;
                page.press(a, a, b);
                page.event(Event::Code(Ok(romm::Pairing {
                    device_code: "d".into(),
                    user_code: "M9JXERPY".into(),
                    url: "http://192.0.2.10:8080/pair/device?user_code=M9JXERPY".into(),
                    interval: 5,
                    expires_in: 600,
                })));
            }
            "typing" => {
                page.press(a, a, b);
                if let View::Keyboard(_, kb, _) = &mut page.view {
                    kb.text = "192.0.2.10:8080".into();
                }
            }
            "error" => page.error = Some(Failure::Unreachable.words()),
            "notool" => page.error = Some(Failure::NoTool.words()),
            "noname" => page.error = Some(Failure::UnknownName.words()),
            "certificate" => page.error = Some(Failure::Untrusted.words()),
            "old" => {
                page.sel = 1;
                page.press(a, a, b);
                page.event(Event::Code(Err(Failure::OldServer)));
            }
            "signedout" => page.error = Some(Failure::SignedOut.words()),
            "busy" => page.busy = Some("Reading the list of games"),
            "unpair" => {
                page.sel = at(&page, Row::Unpair);
                page.press(a, a, b);
            }
            "big" | "free" | "downloaded" => {
                let mut shelf = pocket_ui::romm_shelf::Prefs::default().for_new_pairing();
                shelf.decide(12_345);
                if mode == "downloaded" {
                    shelf.games = pocket_ui::romm_shelf::Games::Downloaded;
                }
                page.event(Event::Shelf(shelf));
                page.event(Event::Sizes(romm_page::Sizes { on_card: 87, art_files: 31_000, art_bytes: 1_240_000_000, art_games: 10_400 }));
                page.sel = at(&page, match mode { "free" => Row::FreeArt, "downloaded" => Row::ShowGames, _ => Row::ArtFor });
                if mode == "free" {
                    page.press(a, a, b);
                }
            }
            "saves" | "savesoff" | "saveswait" | "savesread" => {
                page.sel = at(&page, Row::SyncSaves);
                page.saves = romm_page::Saves {
                    on: mode != "savesoff",
                    waiting: if mode == "saveswait" { 2 } else { 0 },
                    synced_at: now_secs().saturating_sub(600),
                };
            }
            "states" | "statesoff" => {
                page.sel = at(&page, Row::SyncStates);
                page.states_on = mode != "statesoff";
            }
            "justpaired" => {
                page.sel = 1;
                page.just_paired = true;
            }
            "artfirst" | "artfirston" => {
                page.sel = at(&page, Row::ArtFirst);
                if mode == "artfirston" {
                    page.press(a, a, b);
                }
            }
            "bios" | "biosbusy" | "biosdone" | "biosall" | "biosnone" | "biosread" => {
                page.sel = at(&page, Row::Bios);
                let report = |downloaded: usize, already: usize| pocket_ui::romm_bios::Report { downloaded: vec![PathBuf::from("scph5501.bin"); downloaded], already, ..Default::default() };
                match mode {
                    "biosbusy" => {
                        page.press(a, a, b);
                        page.event(Event::BiosWorking(2, 5));
                    }
                    "biosdone" => page.event(Event::Bios(Ok(report(3, 2)))),
                    "biosall" => page.event(Event::Bios(Ok(report(0, 4)))),
                    "biosnone" => page.event(Event::Bios(Ok(report(0, 0)))),
                    "biosread" => page.event(Event::Bios(Err(Failure::NoAccess))),
                    _ => {}
                }
            }
            _ => {}
        }
        let r = self.romm.get_mut();
        r.account = paired.then_some(account);
        r.page = Some(page);
        self.settings_page = Some(SettingsPage::Romm);
        true
    }

    fn romm_qol_snapshot(&mut self, mode: &str) -> bool {
        let make_entry = |id: u64, file: &str, name: &str, size: u64| Entry {
            id,
            system: "gba".into(),
            file: file.into(),
            name: name.into(),
            size,
            parts: Vec::new(),
            launch: None,
            cover: None,
            cover_url: None,
            summary: None,
        };
        let make_item = |id: u64, file: &str, name: &str, size: u64| romm_download::Item {
            entry: make_entry(id, file, name, size),
            path: PathBuf::from(format!("/nonexistent/romm-snap/{file}")),
            files: Vec::new(),
        };
        let items = vec![
            make_item(1, "game1.gba", "Advance Wars", 8_000_000),
            make_item(2, "game2.gba", "Golden Sun", 12_000_000),
            make_item(3, "game3.gba", "Metroid Fusion", 8_000_000),
            make_item(4, "game4.gba", "The Legend of Zelda: The Minish Cap", 8_000_000),
            make_item(5, "game5.gba", "Super Mario World", 6_000_000),
        ];
        match mode {
            "batch-confirm" => {
                let mut plan = romm_download::Plan::build("Game Boy Advance".into(), items, Some(12_400_000_000), false);
                plan.skipped_existing = 2;
                self.romm.get_mut().sheet = Some(BatchSheet::confirm(plan));
                return true;
            }
            "batch-nospace" => {
                let plan = romm_download::Plan::build("Favourites".into(), items, Some(10_000_000), false);
                self.romm.get_mut().sheet = Some(BatchSheet::confirm(plan));
                return true;
            }
            "batch-progress" => {
                // The second of five games downloading ("Golden Sun"): a run of that game, counted as the shelf's five.
                let item = make_item(2, "game2.gba", "Golden Sun", 12_000_000);
                let size = item.entry.size;
                let mut p = BatchProgress::new(&romm_download::Plan {
                    title: "Game Boy Advance".into(),
                    items: vec![item],
                    skipped_existing: 0,
                    total_bytes: 42_000_000,
                    free_bytes: None,
                    missing_bytes: 0,
                    single: false,
                });
                p.total_games = 5;
                p.done_games.store(1, Ordering::Relaxed);
                p.downloaded_games.store(1, Ordering::Relaxed);
                p.overall_done_before.store(19_800_000, Ordering::Relaxed);
                p.current.done.store(4_200_000, Ordering::Relaxed);
                p.current.total.store(size, Ordering::Relaxed);
                let r = self.romm.get_mut();
                r.batch = Some(Arc::new(p));
                r.sheet = Some(BatchSheet::running("Game Boy Advance".into()));
                return true;
            }
            "batch-done" => {
                let report = RunReport {
                    title: "Game Boy Advance".into(),
                    total: 5,
                    downloaded: 5,
                    skipped: 0,
                    failed: 0,
                    stopped: false,
                    error: None,
                    single_name: None,
                    paused: false,
                    left: Vec::new(),
                };
                self.romm.get_mut().sheet = Some(BatchSheet::done(report));
                return true;
            }
            "card-download" | "card-sync" | "card-sync-done" | "card-conflict" | "save-choice" | "save-choice-changed" => {
                // Pick a real GBA game from the library when available so the card has realistic metadata.
                let found = self
                    .systems
                    .iter()
                    .enumerate()
                    .find(|(_, s)| s.name == "gba" && !s.games.is_empty())
                    .or_else(|| self.systems.iter().enumerate().find(|(_, s)| !s.games.is_empty()));
                let (item, sys_id, name, path) = match found {
                    Some((si, sys)) => {
                        let g = &sys.games[0];
                        let p = if mode == "card-download" {
                            PathBuf::from(format!("/nonexistent/romm-snap/{}", g.path.file_name().and_then(|n| n.to_str()).unwrap_or("game2.gba")))
                        } else {
                            g.path.clone()
                        };
                        (super::Item::Game(si, 0), sys.name.clone(), g.name.clone(), p)
                    }
                    None => (super::Item::Game(0, 0), "gba".into(), "Golden Sun".into(), PathBuf::from("/nonexistent/romm-snap/game2.gba")),
                };
                let file = path.file_name().and_then(|n| n.to_str()).unwrap_or("game2.gba").to_string();
                let entry = Entry {
                    id: 42,
                    system: sys_id.clone(),
                    file,
                    name: name.clone(),
                    size: 16_777_216,
                    parts: Vec::new(),
                    launch: None,
                    cover: None,
                    cover_url: None,
                    summary: None,
                };
                // Two different saves: the row on the card, the choice, and the choice asked again.
                let two = matches!(mode, "card-conflict" | "save-choice" | "save-choice-changed");
                let remote = romm_saves::Remote {
                    save_id: 7,
                    md5: String::new(),
                    size: 32_768,
                    updated: 1_796_500_000,
                    played: None,
                    device: Some("d-2".into()),
                    snapshot_id: None,
                    channel_id: None,
                    rom_file_id: None,
                };
                let conflict = romm_saves::Conflict { why: romm_saves::Why::Other, head: remote.clone(), remote, since: 1_796_500_000 };
                let account = Account { server: "http://192.0.2.10:8080".into(), user: "sam".into(), device_id: None, saves: true };
                let cat = Arc::new(Catalog { server: account.server.clone(), fetched: now_secs(), games: vec![entry], ..Catalog::default() });
                {
                    let r = self.romm.get_mut();
                    r.account = Some(account);
                    r.token = Some("snap_token_0123456789abcdef".into());
                    r.catalog = Some(cat);
                    r.book = romm_saves::Book { on: Some(true), ..romm_saves::Book::default() };
                    if two {
                        r.book.games.entry(42).or_default().conflict = Some(Box::new(conflict.clone()));
                    }
                    r.manual_sync = (mode == "card-sync-done").then(|| ManualSyncState::Done {
                        path: path.clone(),
                        line: "Synced: save sent to RomM".into(),
                    });
                }
                let mut open = self.build_card(item, sys_id, name, path);
                open.card.boxed = None;
                open.card.info = None;
                let want = if mode == "card-download" {
                    pocket_ui::game_card::RowKind::RommDownload
                } else {
                    pocket_ui::game_card::RowKind::RommSyncSaves
                };
                if mode != "card-download" && !open.card.data.rows.iter().any(|r| r.kind == want) {
                    // Snapshot fixtures without POCKET_CORE_SAVE_DIR live outside /storage/roms.
                    let (title, line) = match mode {
                        "card-sync-done" => ("Sync saves", "Synced: save sent to RomM"),
                        _ if two => romm_page::TWO_SAVES_ROW,
                        _ => ("Sync saves", "Sync this game's save with RomM"),
                    };
                    open.card.data.rows.insert(0, pocket_ui::game_card::CuratorRow {
                        kind: pocket_ui::game_card::RowKind::RommSyncSaves,
                        title: title.into(),
                        line: line.into(),
                    });
                }
                if two {
                    open.card.show_details();
                    for b in [Button::Right, CONFIRM, Button::Down] {
                        open.card.press(b);
                    }
                    if mode != "card-conflict" {
                        if let Some(job) = self.romm_save_job(&open.system.clone(), &open.path.clone()) {
                            let mut page = SaveChoice::new(open.name.clone());
                            let seen = choice::Seen { conflict, md5: String::new(), size: 32_768, time: 1_796_412_000 };
                            let again = (mode == "save-choice-changed").then(|| "One of the saves changed. Choose again.".to_string());
                            page.show(seen, again);
                            page.from = Some("From RG35XX Plus".into());
                            page.sel = 1;
                            let path = open.path.clone();
                            self.romm.get_mut().choice = Some(ChoiceUi { page, path, job: Arc::new(job), gen: 0, stop: Default::default() });
                        } else {
                            eprintln!("romm:{mode}: the game has no save sync here");
                        }
                    }
                    self.card = Some(open);
                    return true;
                }
                if let Some(idx) = open.card.data.rows.iter().position(|r| r.kind == want) {
                    open.card.focus = Some(idx);
                }
                self.card = Some(open);
                return true;
            }
            _ => false,
        }
    }

    pub(crate) fn paint_romm(&mut self, c: &mut Canvas) {
        let Some(page) = self.romm.get_mut().page.take() else { return };
        c.clear(pal().void);
        match &page.view {
            View::List => self.paint_romm_list(c, &page),
            View::Pairing { code } => self.paint_romm_pairing(c, code.as_ref()),
            View::Keyboard(typing, kb, _) => {
                let (heading, note) = match typing {
                    romm_page::Typing::Server => ("RomM server", "The address you open RomM at in a browser, e.g. 192.0.2.10:8080 or romm.example.com."),
                    romm_page::Typing::Code => ("Pairing code", "In RomM: your profile › Client API Tokens › Pair. The code works once, for 5 minutes."),
                };
                self.text.draw(c, Face::Title, 50, MARGIN, 110, pal().chalk, heading);
                pocket_ui::setup::paint_keyboard_noted(c, &mut self.text, kb, "Done", note);
                pocket_ui::keyboard::register_touch(&mut self.hits, kb, (c.w, c.h), true);
                self.keyboard_hints(c, &[("A", "Type"), ("B", "Delete"), ("X", "Shift"), ("Y", "Symbols"), ("START", "Done")]);
            }
        }
        self.romm.get_mut().page = Some(page);
    }

    fn paint_romm_list(&mut self, c: &mut Canvas, page: &RommPage) {
        let (pad, font) = (NU_PAD, 34u32);
        self.sheet_header(c, SETTINGS_NAME);
        let a = match page.row() {
            Row::Server | Row::ShowGames | Row::ArtFor | Row::ArtFirst => "Change",
            Row::SyncSaves if page.may_sync_saves() => "Change",
            Row::SyncSaves => "Pair",
            Row::SyncStates => "Change",
            Row::Bios if page.bios.refused => "Pair",
            Row::Bios => "Download",
            Row::FreeArt => "Delete",
            _ => "Open",
        };
        let hints = [("B", if page.confirm_free { "Keep" } else { "Back" }), ("A", a)];
        let _ = pocket_ui::kit::footer(c, &mut self.text, &mut self.hits, &hints, &page.footer(), 2, if page.confirm_free { pal().alert } else { pal().text });
        let foot_top = pocket_ui::kit::footer_reserved_top(c.h, 2);
        let (top, right) = (pocket_ui::kit::header_bottom(c.h) + 12, c.w - pad);
        let rows = page.rows();
        // Every row and the status panel stay above the footer: a short page in Large text with every row offered (Delete art,
        // Download BIOS files) and a footer of two lines closes its rows up, down to three quarters, rather than push the
        // panel into the footer's lines.
        // Where even the closed-up rows leave the panel no room above a footer of two lines (Large German at 720 lines, every
        // row offered and Delete art asking), the panel gives way and the lines under it take what room there is.
        let full = pocket_ui::type_scale::row(54, font);
        let (_, _, _, _, panel_h) = self.romm_status_head(c, page);
        let room = |panel: i32| (foot_top - top - panel - 10) / rows.len().max(1) as i32;
        let panel = room(panel_h) >= full * 3 / 4;
        let row = full.min(room(if panel { panel_h } else { 0 })).max(full * 3 / 4);
        for (i, r) in rows.iter().enumerate() {
            let y = top + i as i32 * row;
            self.hits.row(Area::new(pad, y, right - pad, row), i);
            let base = y + row / 2 + pocket_ui::type_scale::mid(font);
            let selected = i == page.sel;
            if selected {
                pocket_ui::kit::selection(c, pad, y, right - pad, row);
            }
            let name = page.label(*r);
            self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD, base, if selected { pal().ink } else { pal().text }, name);
            let name_w = self.text.width(Face::Body, font, name);
            let value = self.text.fit(Face::Body, font, &page.value(*r), (right - pad - 3 * NU_BTN_PAD - name_w - 40).max(80));
            pocket_ui::kit::row_value(c, &mut self.text, font, right - NU_BTN_PAD, base, &value, selected);
        }
        self.hits.list(page.sel, rows.len(), 0.0, row as f32);
        self.paint_romm_status(c, page, top + rows.len() as i32 * row + 14, foot_top, panel);
    }

    /// Under the rows: what the Pocket is paired with and how the list looks, or what went wrong, or what this is.
    /// The status panel's state, its colour, how far its content moves down (`kit::state_panel_shift`), the state's
    /// step under the "Status" label and the panel's height.
    fn romm_status_head(&mut self, c: &Canvas, page: &RommPage) -> (String, u32, i32, i32, i32) {
        let left = NU_PAD + NU_BTN_PAD;
        let width = c.w - NU_PAD - NU_BTN_PAD - left;
        let short = pocket_ui::kit::short_screen(c.h);
        let dots = ".".repeat(1 + (self.started.elapsed().as_millis() / 400 % 3) as usize);
        let (status, colour) = match (&page.error, page.busy, &page.account) {
            (_, Some(b), _) => (format!("{b}{dots}"), pal().dust),
            (Some(_), None, _) => ("Something went wrong".to_string(), pal().alert),
            (None, None, Some(a)) if !a.user.is_empty() => (format!("Paired as {}", a.user), pal().chalk),
            (None, None, Some(_)) => ("Paired".to_string(), pal().chalk),
            (None, None, None) => ("Not paired".to_string(), pal().dust),
        };
        let status = self.text.fit(Face::Title, 44, &status, width);
        // Hanzi, hangul and stacked marks stand taller than capitals, and the label's reach below its line grows with the
        // type: the state goes down by what it needs to stay clear of the "Status" label, the panel with it
        // (`Text::step_under`; 44 for Latin text).
        let shown = self.text.translated(&status).to_string();
        let label = self.text.translated("Status").to_string();
        let step = self.text.step_under((Face::Body, 24, &label), (Face::Title, 44, &shown), 44, 6);
        let rise = self.text.cjk_rise(Face::Title, 44, &shown);
        let lower = step - 44 - rise;
        let under = if short { 22 } else { 30 } + pocket_ui::type_scale::grow(44) - rise;
        let shift = pocket_ui::kit::state_panel_shift(&mut self.text, &label, under);
        let panel_h = (if short { 96 } else { 104 }) + pocket_ui::type_scale::grow(44) + lower;
        (status, colour, shift, step, panel_h)
    }

    /// `panel`: the "Status" panel has room above `limit` (else only the lines, as far as they fit).
    fn paint_romm_status(&mut self, c: &mut Canvas, page: &RommPage, y0: i32, limit: i32, panel: bool) {
        let left = NU_PAD + NU_BTN_PAD;
        let width = c.w - NU_PAD - NU_BTN_PAD - left;
        let short = pocket_ui::kit::short_screen(c.h);
        let mut y = y0 + 20;
        let (status, colour, shift, step, panel_h) = self.romm_status_head(c, page);
        let mut lines: Vec<(String, u32)> = Vec::new();
        if panel {
            pocket_ui::kit::panel(c, NU_PAD, y0 - 10, c.w - 2 * NU_PAD, panel_h);
            self.text.draw(c, Face::Body, 24, left, y0 + 20 + shift, pal().dust, "Status");
            self.text.draw(c, Face::Title, 44, left, y0 + 20 + shift + step, colour, &status);
            y = y0 - 10 + panel_h + if short { 30 } else { 44 };
        } else {
            // No room for the panel: the state is the first line, never left out.
            lines.push((status, colour));
        }
        // While Delete art asks (the question with its size is the footer, `RommPage::footer`): what goes, first.
        if let Some((_, what)) = page.free_question() {
            lines.push((what, pal().chalk));
        }
        if let Some(e) = &page.error {
            lines.push((e.clone(), pal().text));
        }
        for l in page.shelf_lines() {
            lines.push((l, pal().chalk));
        }
        for l in &page.bios.lines {
            lines.push((l.clone(), pal().chalk));
        }
        match (&page.account, &page.summary) {
            (Some(_), Some(s)) => {
                lines.push((format!("{} · {}", romm_page::summary_line(s), romm_page::age_line(s.fetched, now_secs())), pal().dust));
                if s.games == 0 {
                    lines.push(("RomM has no games for the systems this Pocket plays.".into(), pal().dust));
                }
                if s.skipped > 0 {
                    lines.push((format!("{} more are for systems this Pocket doesn't play.", s.skipped), pal().dust));
                }
                if s.cut {
                    lines.push(("Only the first 50000 are on the shelf.".into(), pal().dust));
                }
                // When saves last synced is routine (muted); what waits or was just switched on stands out.
                for l in romm_page::saves_lines(page, now_secs()) {
                    let colour = if l.starts_with("Saves synced") { pal().dust } else { pal().chalk };
                    lines.push((l, colour));
                }
                lines.push(("Games download on first launch, then stay cached on your SD card.".into(), pal().dust));
            }
            (Some(_), None) => lines.push(("The list of games hasn't been read yet.".into(), pal().dust)),
            (None, _) => {
                if pocket_ui::device::no_wifi_chip() {
                    lines.push((pocket_ui::device::NEEDS_NETWORK.into(), pal().dust));
                }
                lines.push(("RomM is a self-hosted game server. Pair once and your RomM games appear right beside local ones.".into(), pal().dust));
            }
        }
        for (text, colour) in lines {
            let px = 24;
            let step = pocket_ui::type_scale::line(px, 8);
            let wrapped = self.text.wrap_prose(Face::Body, px, &text, width);
            if y + (wrapped.len() as i32 - 1) * step + 12 > limit {
                break;
            }
            for l in wrapped {
                self.text.draw(c, Face::Body, px, left, y, colour, &l);
                y += step;
            }
            y += 10;
        }
    }

    /// The pairing screen: RomM's approval page as a QR code, its code large, and what to do.
    fn paint_romm_pairing(&mut self, c: &mut Canvas, code: Option<&romm::Pairing>) {
        let pad = NU_PAD;
        self.sheet_header(c, "Pair with RomM");
        let (left, top) = (pad + NU_BTN_PAD, pocket_ui::kit::header_bottom(c.h) + 30);
        let dots = ".".repeat(1 + (self.started.elapsed().as_millis() / 400 % 3) as usize);
        match code {
            Some(p) => {
                // The words beside the code are measured first: the QR code gets smaller until they all stand above the
                // hint bar, in every text size and language (Large German at 1024x768 ran the last line into the bar).
                let limit = pocket_ui::kit::hint_bar_top(c.h) - 16;
                let page = romm::shown_server(p.url.split('?').next().unwrap_or(&p.url)).to_string();
                let waiting = format!("Waiting for approval{dots}");
                let steps = ["1.  Open the camera on your phone.", "2.  Point it at the code.", "3.  Sign in to RomM and approve this Pocket."];
                let mut qr = (c.h - top - 140).clamp(200, 520);
                let lines = loop {
                    let tx = left + qr + 50;
                    let width = c.w - pad - NU_BTN_PAD - tx;
                    // (face, px, colour, text, baseline)
                    let mut out: Vec<(Face, u32, u32, String, i32)> = Vec::new();
                    let mut y = top + pocket_ui::type_scale::px(30) as i32;
                    for s in steps {
                        for line in self.text.wrap_prose_at_most(Face::Body, 30, s, width, 2) {
                            out.push((Face::Body, 30, pal().text, line, y));
                            y += pocket_ui::type_scale::line(30, 10);
                        }
                        y += 12;
                    }
                    y += 12;
                    for line in self.text.wrap_prose_at_most(Face::Body, 24, "Or open this page and type the code:", width, 2) {
                        out.push((Face::Body, 24, pal().dust, line, y));
                        y += pocket_ui::type_scale::line(24, 10);
                    }
                    // The page's address whole (it is typed from here): a wider QR code cut it at 1024x768 (0.6.1).
                    let whole = self.text.width(Face::Body, 26, &page) <= width;
                    // Cut only where nothing smaller is left to try (a cut measured on the way would be noted as one).
                    let shown = if whole || qr <= 200 { self.text.fit(Face::Body, 26, &page, width) } else { page.clone() };
                    out.push((Face::Body, 26, pal().text, shown, y + 4));
                    y += pocket_ui::type_scale::line(26, 10) + pocket_ui::type_scale::px(50) as i32 - 6;
                    // As RomM's page takes it: the letters alone, no space a player might type along.
                    out.push((Face::Title, 50, pal().chalk, self.text.fit(Face::Title, 50, &p.user_code, width), y));
                    y += pocket_ui::type_scale::line(28, 22);
                    for line in self.text.wrap_prose_at_most(Face::Body, 28, &waiting, width, 2) {
                        out.push((Face::Body, 28, pal().dust, line, y));
                        y += pocket_ui::type_scale::line(28, 10);
                    }
                    // The last baseline's descenders, then the bar.
                    let bottom = y - pocket_ui::type_scale::line(28, 10) + pocket_ui::type_scale::px(28) as i32 / 3;
                    if (bottom <= limit && whole) || qr <= 200 {
                        break (tx, out);
                    }
                    qr -= 20;
                };
                super::app_sync::paint_qr(c, left, top, qr, &p.url);
                pocket_ui::shares::mark("romm-qr", left, top, qr, qr);
                let (tx, out) = lines;
                // For tests/brick_proportions.rs: the page's address stands whole beside the code.
                let page_w = self.text.width(Face::Body, 26, &page);
                if page_w <= c.w - pad - NU_BTN_PAD - tx {
                    pocket_ui::shares::mark("romm-page", tx, top, page_w, 1);
                }
                for (face, px, colour, line, y) in out {
                    self.text.draw(c, face, px, tx, y, colour, &line);
                }
            }
            None => {
                self.text.draw(c, Face::Title, 44, left, top + 80, pal().chalk, &format!("Asking RomM for a code{dots}"));
            }
        }
        self.nu_hints(c, &[("B", "Cancel")]);
    }
}

/// Resolves `(system, lowercase stem, path)` for shown and existing hidden games using pre-loaded `SystemInfo`s.
fn romm_game_names_from(infos: &[pocket_ui::library::SysInfo], shown: &[PathBuf], hidden: &[PathBuf]) -> Vec<(String, String, PathBuf)> {
    let system_of = |p: &Path| -> Option<String> {
        if let Some(s) = infos.iter().find(|s| p.starts_with(&s.path)) {
            return Some(s.id.clone());
        }
        p.ancestors().skip(1).filter_map(|a| a.file_name()?.to_str()).find_map(|n| romm::system_for(n, "", "", infos))
    };
    let mut seen = std::collections::HashSet::new();
    shown
        .iter()
        .cloned()
        .chain(hidden.iter().filter(|p| p.exists()).cloned())
        .filter(|p| seen.insert(p.clone()))
        .filter_map(|p| Some((system_of(&p)?, p.file_stem()?.to_str()?.to_lowercase(), p)))
        .collect()
}

/// Computes the list of ROM paths owned by RomM save sync (run on a worker thread, single `all_systems` lookup). A list
/// without games needs no folders. Else `Err` where a game's folder may be another than the ones found: the player's
/// system list can't be read (the built-in folders may be others) or has a damaged entry (whose it is, its own name may
/// not say), RomM's list was read under such a one, or it has games of a system that is not there.
fn compute_romm_owned_games(cat: &Catalog, es: &Path, shown: &[PathBuf], hidden: &[PathBuf]) -> Result<Vec<PathBuf>, OwnedUnknown> {
    if cat.games.is_empty() && !cat.incomplete {
        return Ok(Vec::new());
    }
    let damaged = |why: String| OwnedUnknown { why, ask_server: false };
    let (dirs, status) = pocket_ui::library::all_systems_status(es).map_err(damaged)?;
    if let Some(why) = status.fallback {
        return Err(damaged(format!("system list: {why:?}")));
    }
    if let Some(i) = status.skipped.first() {
        return Err(damaged(format!("system list: {}, line {}: {}", i.name, i.line, i.reason)));
    }
    // A new list from the server keeps these games (`Catalog::keep_absent`): asking for one again and again tells nothing.
    if let Some(e) = cat.games.iter().find(|e| !dirs.iter().any(|s| s.id == e.system)) {
        return Err(damaged(format!("RomM has games for {}, which is not in the system list", e.system)));
    }
    if cat.incomplete {
        return Err(OwnedUnknown { why: "RomM's list was read with a damaged system list".into(), ask_server: true });
    }
    let mut count: std::collections::HashMap<(String, String), usize> = std::collections::HashMap::new();
    for (sys, stem, _) in romm_game_names_from(&dirs, shown, hidden) {
        *count.entry((sys, stem)).or_insert(0) += 1;
    }
    let has_save_dir = std::env::var_os("POCKET_CORE_SAVE_DIR").is_some_and(|d| !d.is_empty());
    let mut games = Vec::new();
    for e in &cat.games {
        let start = e.launch.as_deref().unwrap_or(&e.file);
        let stem = start.rsplit_once('.').map_or(start, |(s, _)| s).to_lowercase();
        if count.get(&(e.system.clone(), stem)).is_some_and(|n| *n > 1) {
            continue;
        }
        for s in dirs.iter().filter(|s| s.id == e.system) {
            games.push(e.path_in(&s.path));
            if let Some(start) = e.launch.as_ref().filter(|_| has_save_dir) {
                games.push(s.path.join(start));
            }
        }
    }
    Ok(games)
}

/// Collects pending RomM save/state retries and resolves their existing ROM paths off the UI thread.
fn romm_retry_candidates(
    data_dir: &Path,
    es: &Path,
    cat: &Catalog,
    mut waiting: Vec<u64>,
) -> (Vec<(String, PathBuf)>, Vec<pocket_ui::library::SysInfo>) {
    for id in romm_states::Book::load(data_dir).pending() {
        if !waiting.contains(&id) {
            waiting.push(id);
        }
    }
    for id in romm_saves::played_marks(data_dir) {
        if !waiting.contains(&id) {
            waiting.push(id);
        }
    }
    if waiting.is_empty() {
        return (Vec::new(), Vec::new());
    }
    romm_candidates(es, cat, waiting)
}

fn romm_candidates(es: &Path, cat: &Catalog, waiting: Vec<u64>) -> (Vec<(String, PathBuf)>, Vec<pocket_ui::library::SysInfo>) {
    let dirs = pocket_ui::library::all_systems(es).unwrap_or_default();
    let candidates = waiting
        .into_iter()
        .filter_map(|id| {
            let e = cat.games.iter().find(|e| e.id == id)?;
            let path = dirs.iter().filter(|s| s.id == e.system).map(|s| e.path_in(&s.path)).find(|p| p.exists())?;
            Some((e.system.clone(), path))
        })
        .collect();
    (candidates, dirs)
}

/// RomM's files of a game as they lie on the card (start file first), with RomM's size and MD5 of each.
/// The list's games split by the card: how many are on it, the not-downloaded ones (where their download would go) and
/// every file on the card whose pictures stay (the systems' folders walked, shown and hidden games, plus the library's
/// games elsewhere, `games` without the not-downloaded ones). A thread's work: it looks at the card.
fn romm_split(cat: &Catalog, es: &Path, games: Vec<(String, PathBuf)>) -> (usize, Vec<(String, PathBuf)>, Vec<(String, PathBuf)>) {
    let dirs: std::collections::HashMap<String, PathBuf> = pocket_ui::library::all_systems(es).unwrap_or_default().into_iter().map(|s| (s.id, s.path)).collect();
    let mut on_card = 0;
    let mut remote = Vec::new();
    // Each folder is listed once instead of a look per game (a big list on a slow card).
    let mut listed: std::collections::HashMap<PathBuf, std::collections::HashSet<String>> = Default::default();
    let mut there = |p: &Path| {
        let (Some(dir), Some(name)) = (p.parent(), p.file_name()) else { return false };
        listed
            .entry(dir.to_path_buf())
            .or_insert_with(|| std::fs::read_dir(dir).map(|r| r.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_lowercase()).collect()).unwrap_or_default())
            .contains(&name.to_string_lossy().to_lowercase())
    };
    for e in &cat.games {
        let Some(dir) = dirs.get(&e.system) else { continue };
        let path = e.path_in(dir);
        if there(&path) {
            on_card += 1;
        } else {
            remote.push((e.system.clone(), path));
        }
    }
    let far: std::collections::HashSet<&PathBuf> = remote.iter().map(|(_, p)| p).collect();
    let system_dirs: Vec<(String, PathBuf)> = dirs.iter().map(|(s, p)| (s.clone(), p.clone())).collect();
    let mut here = pocket_ui::romm_shelf::files_on_card(&system_dirs);
    here.extend(games.into_iter().filter(|(_, p)| !far.contains(p)));
    (on_card, remote, here)
}

pub(crate) fn rom_file_hint(entry: &Entry, files: &[romm_saves::GameFile]) -> romm_saves::RomFileHint {
    let file_id = match &entry.launch {
        Some(start) => entry.parts.iter().find(|p| p.name == *start && p.id > 0).map(|p| p.id),
        None => None,
    };
    let file_name = Some(entry.launch.as_deref().unwrap_or(&entry.file).to_string());
    let start = files.first();
    romm_saves::RomFileHint {
        file_id,
        file_name,
        size: start.and_then(|f| f.size),
        md5: start.and_then(|f| f.md5.clone()),
    }
}

/// Whether `actual` is at the same RomM location as `expected` inside its system folder, allowing filename (and for
/// multi-file games, folder + start file) letter-case differences on FAT32/exFAT cards while rejecting subfolders.
fn same_rom_path(expected: &Path, actual: &Path, multi_file: bool) -> bool {
    if expected == actual {
        return true;
    }
    let eq_name = |a: &Path, b: &Path| {
        a.file_name()
            .and_then(|n| n.to_str())
            .zip(b.file_name().and_then(|n| n.to_str()))
            .is_some_and(|(x, y)| x.eq_ignore_ascii_case(y))
    };
    if !eq_name(expected, actual) {
        return false;
    }
    let (Some(ep), Some(ap)) = (expected.parent(), actual.parent()) else {
        return false;
    };
    if multi_file {
        eq_name(ep, ap) && ep.parent() == ap.parent()
    } else {
        ep == ap
    }
}

pub(crate) fn game_files(cat: &Catalog, entry: &Entry, path: &Path) -> Vec<romm_saves::GameFile> {
    let md5s = cat.md5s.get(&entry.id).cloned().unwrap_or_default();
    // The exact name first; a name differing only in letter case counts only when one file has it.
    let md5_of = |name: &str| {
        md5s.iter()
            .find(|(n, _)| n == name)
            .or_else(|| {
                let mut ci = md5s.iter().filter(|(n, _)| n.eq_ignore_ascii_case(name));
                let one = ci.next()?;
                ci.next().is_none().then_some(one)
            })
            .map(|(_, h)| h.clone())
            .or_else(|| (entry.launch.is_none() && md5s.len() == 1).then(|| md5s[0].1.clone()))
    };
    let mut files = vec![romm_saves::GameFile { path: path.to_path_buf(), size: None, md5: None }];
    match &entry.launch {
        None => {
            files[0].size = Some(entry.size);
            files[0].md5 = md5_of(&entry.file);
        }
        Some(start) => {
            let folder = path.parent().map(Path::to_path_buf).unwrap_or_default();
            for p in &entry.parts {
                let f = romm_saves::GameFile { path: folder.join(&p.name), size: Some(p.size), md5: md5_of(&p.name) };
                if &p.name == start {
                    files[0] = f;
                } else {
                    files.push(f);
                }
            }
        }
    }
    files
}

/// Wait for the first route only. Keep the retry order and check the last
/// game once even when it also has an upload waiting.
fn wake_saves(
    pass: Arc<romm_saves::Wake>, data: &Path, es: &Path, cat: &Catalog, last: Option<(String, PathBuf)>,
    route: impl Fn() -> bool, sleep: impl Fn(Duration),
) -> Option<RommNews> {
    let mut ids = romm_saves::Book::load(data).to_retry();
    for id in romm_saves::played_marks(data) {
        if !ids.contains(&id) { ids.push(id); }
    }
    let recent = last.and_then(|(system, path)| {
        let own = pocket_ui::region_pairs::own_system(&system, &path);
        let entry = cat.find(own, &path).or_else(|| cat.find(&system, &path))?;
        path.exists().then(|| (entry.id, entry.system.clone(), path))
    });
    if ids.is_empty() && recent.is_none() {
        return None;
    }
    let mut elapsed = Duration::ZERO;
    while !pass.cancelled() && !route() {
        let delay = if elapsed < WAKE_GRACE { Duration::from_millis(100) } else { Duration::from_secs(5) };
        sleep(delay);
        elapsed += delay;
    }
    if pass.cancelled() {
        return None;
    }
    if let Some((id, _, _)) = &recent {
        ids.retain(|i| i != id);
    }
    let (mut candidates, dirs) = romm_candidates(es, cat, ids);
    if let Some((_, system, path)) = recent {
        candidates.push((system, path));
    }
    Some(RommNews::RetryReady { candidates, dirs: Arc::new(dirs), wake: Some(pass) })
}

fn route_now() -> bool {
    #[cfg(target_os = "android")]
    {
        // Android restricts /proc/net. Ask the kernel to select a route
        // without sending a packet. Local networks also work without WAN.
        std::net::UdpSocket::bind("0.0.0.0:0").is_ok_and(|s| s.connect("192.0.2.1:9").is_ok())
            || pocket_ui::wifi::lan_ip(&pocket_ui::wifi::interface_ipv4s()).is_some()
    }
    #[cfg(not(target_os = "android"))]
    {
        pocket_ui::proc::mock() || has_route()
    }
}

#[cfg(target_os = "android")]
fn wifi_at_launch(_: &pocket_ui::net_state::NetState) -> (bool, bool) {
    android_launch_wifi(pocket_ui::platform::android::strings("wifiRadioState", &[]).as_deref().ok())
}

#[cfg(any(test, target_os = "android"))]
fn android_launch_wifi(state: Option<&str>) -> (bool, bool) {
    // Android owns the profiles. No interface or address is required yet.
    let enabled = matches!(state, Some("enabled" | "enabling"));
    (enabled, enabled)
}

#[cfg(not(target_os = "android"))]
fn wifi_at_launch(network: &pocket_ui::net_state::NetState) -> (bool, bool) {
    let state = std::env::var_os("BASEOS_STATE").or_else(|| std::env::var_os("BRICK_STATE")).map(PathBuf::from);
    linux_launch_wifi(&network.snapshot(), &pocket_ui::system_ctl::RealHw::system(), Path::new("/"),
        state.as_deref(), &pocket_ui::wifi::interface_name())
}

#[cfg(not(target_os = "android"))]
fn linux_launch_wifi(
    snap: &pocket_ui::net_state::Snapshot, hw: &dyn pocket_ui::system_ctl::Hw, root: &Path,
    state: Option<&Path>, iface: &str,
) -> (bool, bool) {
    use pocket_ui::net_state::Radio;
    // Read local switch files only. A scan or a synchronous nmcli call
    // would consume the launch budget before B could skip the wait.
    let off = (false, false);
    let wanted = hw.wifi_wanted();
    if snap.switching == Some(false) || snap.radio.is_off() || snap.wanted == Some(false)
        || state.is_some_and(|p| p.join("wifi-off").exists()) || wanted == Some(false)
    {
        return off;
    }
    let radio = hw.wifi();
    if radio == Some(false) { return off; }
    let manager = std::fs::read_to_string(root.join("var/lib/NetworkManager/NetworkManager.state")).unwrap_or_default();
    if manager.lines().any(|line| matches!(line.trim(), "WirelessEnabled=false" | "NetworkingEnabled=false")) {
        return off;
    }
    let flags = std::fs::read_to_string(root.join("sys/class/net").join(iface).join("flags")).unwrap_or_default();
    let up = u32::from_str_radix(flags.trim().trim_start_matches("0x"), 16).is_ok_and(|f| f & libc::IFF_UP as u32 != 0);
    let managed = up || root.join("run/wpa_supplicant").join(iface).exists();
    // A missing rfkill entry alone can look like Absent on a managed interface.
    if snap.radio == Radio::Absent && !managed && radio.is_none() { return off; }
    let enabled = managed || radio == Some(true) || snap.radio.is_on() || snap.switching == Some(true)
        || snap.wanted == Some(true) || wanted == Some(true);
    (enabled, enabled)
}

fn launch_route(
    launch: Launch, elapsed: impl Fn() -> Duration, route: impl Fn() -> bool,
    stop: &AtomicBool, waiting: &AtomicBool, sleep: impl Fn(Duration),
) -> Option<Duration> {
    loop {
        let online = route();
        match launch.step(elapsed(), online, stop.load(Ordering::Acquire)) {
            Step::Sync(left) => return Some(left),
            Step::Local => return None,
            Step::Wait(left) => {
                waiting.store(true, Ordering::Release);
                sleep(ROUTE_POLL.min(left));
            }
        }
    }
}

/// A network way out now (a default route in `/proc/net/route`), read fresh: the status corner's Wi-Fi mark can be a few
/// seconds old (just reconnected, or right after the start).
fn has_route() -> bool {
    std::fs::read_to_string("/proc/net/route").is_ok_and(|t| t.lines().skip(1).any(|l| l.split_whitespace().nth(1) == Some("00000000")))
}

/// After a game, RomM's warnings wait this long, so the game's own words on the way back are said first.
const AFTER_GAME_WORDS: Duration = Duration::from_secs(6);

/// How long a save sync's warning stays before a plain line may take its place.
const WARNING_FOR: Duration = Duration::from_secs(12);

/// A line that only says all went well ("Save sent to RomM · …").
fn plain_line(l: &str) -> bool {
    !l.contains("Continue couldn't sync")
        && (l.starts_with("Save sent to RomM") || l.starts_with("Save from RomM") || l.starts_with("Your saves now sync") || l.starts_with("Save and Continue sent to RomM") || l.starts_with("Continue sent to RomM"))
}

/// A DraStic `.dsv` or an older `.srm` of this DS game beside where its `.sav` goes, in any case of letters (a card can
/// tell `.DSV` from `.dsv`).
#[cfg(not(target_os = "android"))]
fn legacy_ds_save(sav: &Path) -> bool {
    let (Some(dir), Some(stem)) = (sav.parent(), sav.file_stem().and_then(|s| s.to_str())) else { return false };
    std::fs::read_dir(dir).into_iter().flatten().flatten().any(|e| {
        // Any case of letters, the name too: a FAT/exFAT card finds `GAME.DSV` for `Game`.
        e.file_name().to_str().and_then(|n| n.rsplit_once('.')).is_some_and(|(s, x)| s.eq_ignore_ascii_case(stem) && (x.eq_ignore_ascii_case("dsv") || x.eq_ignore_ascii_case("srm")))
    })
}

/// What the page shows of save sync, from the book.
fn saves_of(book: &romm_saves::Book) -> romm_page::Saves {
    romm_page::Saves { on: book.on != Some(false), waiting: book.waiting().len(), synced_at: book.synced_at }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod file_source_tests {
    use super::*;

    /// The address typed before pairing, read back at start (`<data>/romm/server`), through the shared faults: never a
    /// panic, the good one is the server, a broken one is no address (typed again) rather than a wrong one.
    #[test]
    fn file_source_rule_romm_server_file() {
        let d = tempfile::tempdir().unwrap();
        let file = romm::dir(d.path()).join(SERVER_FILE);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        for (label, bytes) in crate::file_faults::faults(b"http://192.0.2.10:8080") {
            let _ = std::fs::remove_file(&file);
            if let Some(bytes) = bytes {
                std::fs::write(&file, bytes).unwrap();
            }
            let ui = RommUi::load(d.path());
            if label == "valid" {
                assert_eq!(ui.server.as_deref(), Some("http://192.0.2.10:8080"));
            }
            if matches!(label.as_str(), "missing" | "empty" | "encoding") {
                assert_eq!(ui.server, None, "{label}");
            }
            assert!(ui.account.is_none());
        }
    }
}


#[cfg(test)]
mod bios_start_tests {
    use super::*;
    use std::io::{Read, Write};

    /// A RomM on 127.0.0.1 answering real HTTP from a table (path with its query → status, body; 404 for the rest).
    fn romm(routes: Vec<(String, u16, Vec<u8>)>) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let server = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut c in listener.incoming().flatten() {
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && c.read(&mut byte).unwrap_or(0) == 1 {
                    head.push(byte[0]);
                }
                let path = String::from_utf8_lossy(&head).split(' ').nth(1).unwrap_or_default().to_string();
                let (status, body) = routes.iter().find(|(p, _, _)| *p == path).map(|(_, s, b)| (*s, b.clone())).unwrap_or((404, b"{}".to_vec()));
                let _ = write!(c, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = c.write_all(&body);
            }
        });
        server
    }

    /// A card with a Game Boy Advance folder, its es_systems.cfg and an empty BIOS folder; RomM's game and the start's
    /// download of it.
    fn start(dir: &Path, firmware: (u16, &str)) -> (PathBuf, PathBuf, Result<(), Failure>) {
        let (roms, bios, data) = (dir.join("roms/gba"), dir.join("roms/bios"), dir.join("data"));
        std::fs::create_dir_all(&roms).unwrap();
        let es = dir.join("es_systems.cfg");
        std::fs::write(&es, format!("<systemList><system><name>gba</name><fullname>Game Boy Advance</fullname><path>{}</path><extension>.gba</extension></system></systemList>", roms.display())).unwrap();
        let server = romm(vec![
            ("/api/roms/20/content/Voxelburg.gba".into(), 200, b"VOXELS".to_vec()),
            ("/api/platforms".into(), 200, br#"[{"id":2,"slug":"gba","fs_slug":"gba","name":"Game Boy Advance"}]"#.to_vec()),
            ("/api/firmware".into(), firmware.0, firmware.1.as_bytes().to_vec()),
            ("/api/firmware/7/content/gba_bios.bin".into(), 200, vec![2; 16]),
        ]);
        let entry = Entry { id: 20, system: "gba".into(), file: "Voxelburg.gba".into(), name: "Voxelburg".into(), size: 6, parts: Vec::new(), launch: None, cover: None, cover_url: None, summary: None };
        let b = bios.clone();
        let fetch = RommFetch {
            progress: Progress::default(),
            started: AtomicBool::new(false),
            entry,
            server,
            token: "example_token_0123456789abcdef".into(),
            saves: None,
            data,
            files: Vec::new(),
            es,
            bios_refused: Arc::new(AtomicBool::new(false)),
            bios_dirs: Arc::new(move || vec![b.clone()]),
            net: || -> Box<dyn romm::Net> { Box::new(pocket_ui::romm_net::Plain::new()) },
        };
        let game = roms.join("Voxelburg.gba");
        let result = fetch.run(&game);
        (game, bios, result)
    }

    const FIRMWARE: &str = r#"[{"id":7,"platform_id":2,"file_name":"gba_bios.bin","file_size_bytes":16,"md5_hash":null,"missing_from_fs":false}]"#;

    /// A RomM game's first start downloads the game and its system's BIOS files from RomM before it starts.
    #[test]
    fn a_first_download_brings_its_systems_bios_before_the_game_starts() {
        let d = tempfile::tempdir().unwrap();
        let (game, bios, result) = start(d.path(), (200, FIRMWARE));
        assert_eq!(result, Ok(()));
        assert_eq!(std::fs::read(game).unwrap(), b"VOXELS");
        assert_eq!(std::fs::read(bios.join("gba_bios.bin")).unwrap(), vec![2; 16]);
    }

    /// RomM refusing its BIOS files, or failing at them, never keeps the game from starting.
    #[test]
    fn a_bios_that_cant_come_never_stops_the_game() {
        for (status, body) in [(403, r#"{"detail":"Forbidden"}"#), (500, "oops"), (200, "not json")] {
            let d = tempfile::tempdir().unwrap();
            let (game, bios, result) = start(d.path(), (status, body));
            assert_eq!(result, Ok(()), "{status}");
            assert_eq!(std::fs::read(game).unwrap(), b"VOXELS", "{status}");
            assert!(!bios.join("gba_bios.bin").exists(), "{status}");
        }
    }

    #[test]
    fn romm_owned_and_retry_helpers_avoid_redundant_es_systems_parses() {
        let d = tempfile::tempdir().unwrap();
        let roms = d.path().join("roms/gba");
        let data = d.path().join("data");
        std::fs::create_dir_all(&roms).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let es = d.path().join("es_systems.cfg");
        std::fs::write(
            &es,
            format!(
                "<systemList><system><name>gba</name><fullname>Game Boy Advance</fullname><path>{}</path><extension>.gba</extension></system></systemList>",
                roms.display()
            ),
        )
        .unwrap();
        let alpha = roms.join("Alpha.gba");
        let twin_a = roms.join("Twin.gba");
        let twin_b = roms.join("sub/Twin.gba");
        std::fs::write(&alpha, b"ROM").unwrap();
        let cat = Catalog {
            server: "http://example.test".into(),
            fetched: 0,
            games: vec![
                Entry { id: 1, system: "gba".into(), file: "Alpha.gba".into(), name: "Alpha".into(), size: 3, parts: Vec::new(), launch: None, cover: None, cover_url: None, summary: None },
                Entry { id: 2, system: "gba".into(), file: "Twin.gba".into(), name: "Twin".into(), size: 3, parts: Vec::new(), launch: None, cover: None, cover_url: None, summary: None },
            ],
            skipped: 0,
            cut: false,
            incomplete: false,
            md5s: Default::default(),
            index: Default::default(),
        };
        let shown = vec![alpha.clone(), twin_a, twin_b];
        let before = pocket_ui::library::all_systems_parses();
        let owned = compute_romm_owned_games(&cat, &es, &shown, &[]).unwrap();
        let after_first = pocket_ui::library::all_systems_parses();
        let owned_again = compute_romm_owned_games(&cat, &es, &shown, &[]).unwrap();
        let (candidates, dirs) = romm_retry_candidates(&data, &es, &cat, vec![1, 2]);
        let after_second = pocket_ui::library::all_systems_parses();
        assert_eq!(owned, vec![alpha.clone()], "unique RomM game is owned while ambiguous twin stays Pocket Sync's");
        assert_eq!(owned_again, owned);
        assert_eq!(candidates, vec![("gba".to_string(), alpha)]);
        assert_eq!(dirs.len(), 1);
        assert_eq!(after_first - before, 1, "first compute parses es_systems.cfg once");
        assert_eq!(after_second, after_first, "repeated owned and retry scans reuse cached es_systems.cfg");
    }

    /// Pairing again with the same account keeps RomM's list, also where the address was typed another way before; one
    /// that can't be read stays "not known" for Pocket Sync, and signing out makes "none" certain again.
    #[test]
    fn pairing_again_keeps_the_list_and_an_unreadable_one_stays_unknown() {
        struct Server;
        impl romm::Net for Server {
            fn call(&self, _: &str, url: &str, _: Option<&str>, _: Option<&str>) -> romm::Answer {
                let body: &[u8] = if url.ends_with("/exchange") { br#"{"raw_token":"example_token_abcdef0123456789"}"# } else { br#"{"username":"Sam"}"# };
                romm::Answer { status: 200, body: body.to_vec() }
            }
            fn fetch(&self, _: &str, _: &str, _: &Path, _: u64, _: &AtomicBool, _: &(dyn Fn(u64) + Sync)) -> romm::Fetched {
                unreachable!("pairing downloads nothing")
            }
        }
        let d = tempfile::tempdir().unwrap();
        let (data, es, gba) = (d.path().join("data"), d.path().join("es_systems.cfg"), d.path().join("roms/gba"));
        std::fs::write(&es, format!("<systemList><system><name>gba</name><fullname>Game Boy Advance</fullname><path>{}</path><extension>.gba</extension></system></systemList>", gba.display())).unwrap();
        let (before, now) = ("https://games.test:443", "https://games.test");
        let account = Account { server: before.into(), user: "Sam".into(), device_id: None, saves: true };
        let entry = Entry { id: 1, system: "gba".into(), file: "Alpha.gba".into(), name: "Alpha".into(), size: 3, parts: Vec::new(), launch: None, cover: None, cover_url: None, summary: None };
        let file = romm::dir(&data).join("catalog.json");
        for damaged in [false, true] {
            romm::save_account(&data, &account, "example_token_0123456789abcdef").unwrap();
            romm::save_catalog(&data, &Catalog { server: before.into(), games: vec![entry.clone()], ..Catalog::default() }).unwrap();
            let good = std::fs::read(&file).unwrap();
            if damaged {
                std::fs::write(&file, &good[..good.len() / 2]).unwrap();
            }
            let mut ui = RommUi::load(&data);
            let slot = Slot::take(&data).unwrap();
            let verified = slot.pair(&Server, now, Some("abcd1234"), &|| false, &|_| {}).and_then(|v| v.save(&data)).unwrap();
            assert!(verified.same_account());
            ui.account_changed(&data, Some(verified));
            // A code pairing only reads; the rest is about one that syncs saves.
            ui.account.as_mut().unwrap().saves = true;
            if damaged {
                assert!(matches!(ui.owned_ask().map(|a| a.run(&data, &es, &[], &[])), Some(Err(_))), "unreadable is not none");
                std::fs::write(&file, &good).unwrap();
                let found = ui.owned_ask().unwrap().run(&data, &es, &[], &[]).unwrap();
                assert!(ui.catalog_came(found.catalog), "read again after all, under the address used now");
            }
            assert_eq!(ui.owned_ask().unwrap().run(&data, &es, &[], &[]).unwrap().games, [gba.join("Alpha.gba")]);
            // The next list still finds this one: a system that is gone meanwhile keeps its games.
            let mut next = Catalog { server: now.into(), ..Catalog::default() };
            next.keep_absent(ui.catalog.as_deref(), &[]);
            assert_eq!(next.games, std::slice::from_ref(&entry));
            assert_eq!(romm::load_catalog(&data).unwrap().server, now);
            ui.account_changed(&data, None);
            assert!(ui.owned_ask().is_none() && ui.catalog.is_none(), "signed out: none, and that is certain");
        }
    }

    /// Which games are RomM's: a list or system folders that can't be read are "not known", never "none"; and "none" is
    /// certain without a pairing, with Sync saves off, and before the first list of a new pairing.
    #[test]
    fn unreadable_is_not_the_same_as_no_games() {
        let d = tempfile::tempdir().unwrap();
        let (data, es) = (d.path().join("data"), d.path().join("es_systems.cfg"));
        let gba = d.path().join("roms/gba");
        let systems = |more: &str| {
            format!("<systemList><system><name>gba</name><fullname>Game Boy Advance</fullname><path>{}</path><extension>.gba</extension></system>{more}</systemList>", gba.display())
        };
        let gb = "<system><name>gb</name><fullname>Game Boy</fullname><path>/x/gb</path><extension>.gb</extension></system>";
        std::fs::write(&es, systems("")).unwrap();
        let ask = |ui: &mut RommUi| ui.owned_ask().map(|a| a.run(&data, &es, &[], &[]).map(|o| (o.games, o.catalog.is_some())));
        assert!(ask(&mut RommUi::load(&data)).is_none(), "not paired: none");
        let account = Account { server: "http://romm.test".into(), user: "sam".into(), device_id: None, saves: true };
        romm::save_account(&data, &account, "example_token_0123456789abcdef").unwrap();
        assert!(ask(&mut RommUi::load(&data)).is_none(), "paired, no list yet: none");
        let entry = Entry { id: 1, system: "gba".into(), file: "Alpha.gba".into(), name: "Alpha".into(), size: 3, parts: Vec::new(), launch: None, cover: None, cover_url: None, summary: None };
        romm::save_catalog(&data, &Catalog { server: account.server.clone(), games: vec![entry], ..Catalog::default() }).unwrap();
        let file = romm::dir(&data).join("catalog.json");
        let good = std::fs::read(&file).unwrap();
        let alpha = vec![gba.join("Alpha.gba")];
        assert_eq!(ask(&mut RommUi::load(&data)), Some(Ok((alpha.clone(), false))));
        // The list: cut short, empty, or not to be read at all. The same `RommUi` reads it again once it is good.
        for how in ["cut", "empty", "folder"] {
            std::fs::remove_file(&file).unwrap();
            match how {
                "cut" => std::fs::write(&file, &good[..good.len() / 2]).unwrap(),
                "empty" => std::fs::write(&file, b"").unwrap(),
                _ => std::fs::create_dir(&file).unwrap(),
            }
            let mut ui = RommUi::load(&data);
            for _ in 0..2 {
                assert!(matches!(ask(&mut ui), Some(Err(_))), "{how}");
            }
            let away = d.path().join("away");
            std::fs::rename(&file, &away).unwrap();
            assert!(matches!(ask(&mut ui), Some(Err(_))), "{how}: gone after that is no proof of an empty one");
            std::fs::rename(&away, &file).unwrap();
            // Sync saves off, and a new pairing: certain again.
            ui.book.on = Some(false);
            assert!(ask(&mut ui).is_none(), "{how}: off");
            ui.book.on = Some(true);
            if how == "folder" {
                std::fs::remove_dir(&file).unwrap();
            }
            std::fs::write(&file, &good).unwrap();
            let found = ui.owned_ask().unwrap().run(&data, &es, &[], &[]).unwrap();
            assert_eq!(found.games, alpha, "{how}: read again");
            assert!(ui.catalog_came(found.catalog) && ui.catalog.is_some() && !ui.catalog_unread, "{how}: and in use");
            assert_eq!(ask(&mut ui), Some(Ok((alpha.clone(), false))), "{how}");
        }
        // The pairing is read once: the list goes by what that said, also where the next read of it would fail.
        let paired = romm::account(&data);
        let (account_file, aside) = (romm::dir(&data).join("account.json"), d.path().join("account-aside"));
        std::fs::rename(&account_file, &aside).unwrap();
        let mut ui = RommUi::load_for(&data, paired.clone());
        assert_eq!(ask(&mut ui), Some(Ok((alpha.clone(), false))), "the pairing can't be read a second time");
        std::fs::write(&file, &good[..good.len() / 2]).unwrap();
        let mut ui = RommUi::load_for(&data, paired);
        assert!(matches!(ask(&mut ui), Some(Err(_))));
        std::fs::write(&file, &good).unwrap();
        assert_eq!(ask(&mut ui), Some(Ok((alpha.clone(), true))), "nor a third time, by the worker");
        std::fs::rename(&aside, &account_file).unwrap();
        // The system folders: the list can't be read, has nothing in it, or an entry of it is damaged (RomM's own one, with
        // or without its name; another one, as whose it was nobody can say for sure), or it ends early.
        let mut ui = RommUi::load(&data);
        let none = Catalog { server: account.server.clone(), ..Catalog::default() };
        for how in ["folder", "nothing", "missing", "entry", "nameless", "other", "ends early", "not there"] {
            let _ = std::fs::remove_file(&es);
            match how {
                "folder" => std::fs::create_dir(&es).unwrap(),
                "nothing" => std::fs::write(&es, "oops").unwrap(),
                "missing" => {}
                "entry" => std::fs::write(&es, systems(gb).replace("Game Boy Advance</fullname>", "Game Boy Advance</wrong>")).unwrap(),
                "nameless" => std::fs::write(&es, systems(gb).replace("<name>gba</name>", "")).unwrap(),
                "other" => std::fs::write(&es, systems("<system><name>broken</name><fullname>Broken</wrong></system>")).unwrap(),
                "ends early" => std::fs::write(&es, format!("<systemList>{gb}")).unwrap(),
                _ => std::fs::write(&es, format!("<systemList>{gb}</systemList>")).unwrap(),
            }
            let Some(Err(unknown)) = ui.owned_ask().map(|a| a.run(&data, &es, &[], &[])) else { panic!("{how}") };
            assert!(!unknown.ask_server, "{how}: no new list from the server mends it: {unknown:?}");
            // A list without a game needs no folders: Pocket Sync has every save, whatever the system list is like.
            assert!(compute_romm_owned_games(&none, &es, &[], &[]).is_ok_and(|g| g.is_empty()), "{how}: RomM has no games");
            if how == "folder" {
                std::fs::remove_dir(&es).unwrap();
            }
            std::fs::write(&es, systems(gb)).unwrap();
            assert_eq!(ask(&mut ui), Some(Ok((alpha.clone(), false))), "{how}: repaired");
        }
        // RomM's list was read under a damaged system list, with none before it: only a new one tells.
        for games in [Vec::new(), ui.catalog.as_ref().unwrap().games.clone()] {
            let cat = Catalog { incomplete: true, games, ..none.clone() };
            assert!(compute_romm_owned_games(&cat, &es, &[], &[]).is_err_and(|e| e.ask_server));
            // With one of its systems gone too, a new one would keep that system's games: it is not asked for in a circle.
            if !cat.games.is_empty() {
                let gone = d.path().join("gone.cfg");
                std::fs::write(&gone, format!("<systemList>{gb}</systemList>")).unwrap();
                assert!(compute_romm_owned_games(&cat, &gone, &[], &[]).is_err_and(|e| !e.ask_server));
            }
        }
    }
}

#[cfg(test)]
mod romm_moment_tests {
    use super::*;
    use pocket_ui::romm_saves::{BackupPlace, Book, Ctx, Gate, Outcome};
    use std::cell::Cell;
    use std::io::{BufRead, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::fs;

    const NEW: &[u8] = b"next level";
    const LOCAL: &[u8] = b"earned offline";

    fn row(id: u64, bytes: &[u8]) -> Vec<u8> {
        serde_json::json!([{"id":id, "file_size_bytes":bytes.len(), "slot":"autosave",
            "content_hash":pocket_ui::md5::hex(bytes), "updated_at":"2025-01-01T10:00:00Z"}]).to_string().into_bytes()
    }

    /// The second game becomes available only once the first upload arrived.
    fn server(listener: TcpListener, needs_upload: bool) {
        let mut uploaded = false;
        for stream in listener.incoming() {
            let mut socket = std::io::BufReader::new(stream.unwrap());
            let mut request = String::new();
            if socket.read_line(&mut request).unwrap() == 0 { break; }
            let mut len = 0;
            loop {
                let mut line = String::new();
                if socket.read_line(&mut line).unwrap() == 0 || line == "\r\n" { break; }
                if let Some(size) = line.to_lowercase().strip_prefix("content-length:") {
                    len = size.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; len];
            socket.read_exact(&mut body).unwrap();
            let url = request.split_whitespace().nth(1).unwrap();
            let reply = match url {
                "/api/saves?rom_id=1" if uploaded => row(11, LOCAL),
                "/api/saves?rom_id=1" => b"[]".to_vec(),
                "/api/roms/1" => br#"{"id":1}"#.to_vec(),
                "/api/roms/2" => br#"{"id":2}"#.to_vec(),
                "/api/saves?rom_id=2" => {
                    assert!(uploaded || !needs_upload);
                    row(22, NEW)
                }
                "/api/saves/22/content" => NEW.to_vec(),
                _ if request.starts_with("POST /api/saves?rom_id=1&") => {
                    assert!(url.contains("&overwrite=false"));
                    assert!(body.windows(LOCAL.len()).any(|w| w == LOCAL));
                    uploaded = true;
                    br#"{"id":11}"#.to_vec()
                }
                _ => panic!("unexpected save request"),
            };
            let stream = socket.get_mut();
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", reply.len()).unwrap();
            stream.write_all(&reply).unwrap();
        }
    }

    fn waits_for_wifi((wifi, configured): (bool, bool)) -> bool {
        let step = |age| Launch::new(age, wifi, configured, false).step(Duration::ZERO, false, false);
        assert_eq!(step(WAKE_GRACE), Step::Local);
        matches!(step(Duration::ZERO), Step::Wait(_))
    }

    #[test]
    fn romm_radio_android_waits_before_wlan_has_an_address() {
        for state in ["enabled", "enabling"] {
            assert!(waits_for_wifi(android_launch_wifi(Some(state))));
        }
        for state in [Some("off"), Some("disabling"), Some("unknown"), None] {
            assert!(!waits_for_wifi(android_launch_wifi(state)));
        }
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn romm_radio_linux_uses_live_switches_without_ssid_or_scan() {
        use pocket_ui::net_state::{Cause, Radio, Snapshot};
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let hw = pocket_ui::system_ctl::RealHw::with_root(root);
        let put = |path: &str, value: &str| {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, value).unwrap();
        };
        let waits = |snap: &Snapshot| waits_for_wifi(linux_launch_wifi(snap, &hw, root, Some(root), "wlan0"));
        let unknown = Snapshot::default();
        assert!(!waits(&unknown));
        assert!(waits(&Snapshot { radio: Radio::On, ..Snapshot::default() }));
        put("sys/class/net/wlan0/flags", "0x1003");
        assert!(waits(&unknown), "association before carrier");
        put("sys/class/net/wlan0/flags", "0x1002");
        assert!(!waits(&unknown));
        put("run/wpa_supplicant/wlan0", "");
        assert!(waits(&unknown), "supplicant without rfkill");
        fs::remove_file(root.join("run/wpa_supplicant/wlan0")).unwrap();
        put("sys/class/rfkill/rfkill0/type", "wlan");
        put("sys/class/rfkill/rfkill0/soft", "0");
        put("sys/class/rfkill/rfkill0/hard", "0");
        assert!(waits(&unknown));
        put("run/wpa_supplicant/wlan0", "");
        for cause in [Cause::Soft, Cause::Hard, Cause::Manager] {
            assert!(!waits(&Snapshot { radio: Radio::Off(cause), ..Snapshot::default() }));
        }
        assert!(!waits(&Snapshot { wanted: Some(false), ..Snapshot::default() }));
        assert!(!waits(&Snapshot { switching: Some(false), ..Snapshot::default() }));
        for block in ["soft", "hard"] {
            let path = format!("sys/class/rfkill/rfkill0/{block}");
            put(&path, "1");
            assert!(!waits(&unknown));
            put(&path, "0");
        }
        let nm = "var/lib/NetworkManager/NetworkManager.state";
        put(nm, "[main]\nWirelessEnabled=false");
        assert!(!waits(&unknown));
        put(nm, "[main]\nWirelessEnabled=true");
        assert!(waits(&unknown));
        let cfg = "storage/.config/system/configs/system.cfg";
        put(cfg, "wifi.enabled=0");
        assert!(!waits(&unknown));
        put(cfg, "wifi.enabled=1");
        assert!(waits(&unknown));
        put("wifi-off", "");
        assert!(!waits(&unknown));
    }

    fn after_three_seconds(wake: bool) {
        let d = tempfile::tempdir().unwrap();
        let data = d.path();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let host = format!("http://{addr}");
        let thread = std::thread::spawn(move || server(listener, wake));
        let es = data.join("es_systems.cfg");
        fs::write(&es, format!("<systemList><system><name>gba</name><fullname>Game Boy Advance</fullname><path>{}</path><extension>.gba</extension></system></systemList>", data.display())).unwrap();
        let mut cat = Catalog::default();
        for id in 1..=2 {
            let file = format!("Game{id}.gba");
            fs::write(data.join(&file), b"rom").unwrap();
            cat.games.push(Entry { id, system: "gba".into(), file, name: format!("Game{id}"), size: 3,
                parts: vec![], launch: None, cover: None, cover_url: None, summary: None });
        }
        let mut ui = RommUi::load(data);
        assert!(ui.on_wake(Instant::now(), true).is_none());
        ui.account = Some(Account { server: host.clone(), saves: true, ..Account::default() });
        ui.token = Some("fixture".into());
        ui.catalog = Some(Arc::new(cat));
        let net = pocket_ui::romm_net::Plain::new();
        let gate = ui.gate.clone();
        let ctx = Ctx { net: &net, server: &host, token: "fixture", device_id: None, data_dir: data,
            emulator: "pocket-ui", wanted: &|| true, gate: &gate };
        // Where the Android player keeps them: the folder's name is the game's lock too.
        let place = |id| {
            let sram_path = data.join(format!("saves/{id:016x}/Game{id}.srm"));
            fs::create_dir_all(sram_path.parent().unwrap()).unwrap();
            BackupPlace { sram_path, backups: data.join("copies"), states: None }
        };
        fs::write(place(1).sram_path, LOCAL).unwrap();
        fs::write(place(2).sram_path, b"old level").unwrap();
        romm_saves::update_book(data, |book| book.games.entry(1).or_default().waiting = true);
        let clock = Cell::new(Duration::ZERO);
        let sleep = |d| clock.set(clock.get() + d);
        let route = || clock.get() >= Duration::from_secs(3);
        if wake {
            let last = Some(("gba".into(), data.join("Game2.gba")));
            let start = Instant::now();
            assert!(ui.on_wake(start, false).is_none());
            let plan = ui.on_wake(start, true);
            assert!(ui.on_wake(start, true).is_none());
            if let Some((pass, cat)) = plan {
                let Some(RommNews::RetryReady { candidates, wake: Some(pass), .. }) =
                    wake_saves(pass, data, &es, &cat, last, route, sleep) else { panic!("no wake sync") };
                for (system, path) in candidates {
                    let id = cat.find(&system, &path).unwrap().id;
                    romm_saves::sync_wake(&ctx, id, None, &place(id), &pass);
                }
            }
        } else {
            let waiting = AtomicBool::new(false);
            let stop = AtomicBool::new(false);
            let launch = Launch::new(Duration::ZERO, true, true, false);
            if let Some(left) = launch_route(launch, || clock.get(), route, &stop, &waiting, sleep) {
                assert!(waiting.load(Ordering::Acquire));
                assert_eq!(left, Duration::from_secs(2));
                assert!(matches!(romm_saves::sync_game(&ctx, 2, &place(2)), Outcome::KeptTheirs { .. }));
            }
        }
        gate.close();
        assert_eq!(fs::read(place(2).sram_path).unwrap(), NEW, "the game must open with the latest save");
        assert_eq!(clock.get(), Duration::from_secs(3));
        if wake { assert!(Book::load(data).waiting().is_empty()); }
        assert_eq!(romm_saves::sync_game(&ctx, 2, &place(2)), Outcome::Late);
        drop(TcpStream::connect(addr).unwrap());
        thread.join().unwrap();
    }

    #[test]
    fn wake_route_after_three_seconds_sends_waiting_then_fetches_recent() {
        after_three_seconds(true);
    }

    #[test]
    fn launch_route_after_three_seconds_fetches_before_play() {
        after_three_seconds(false);
    }

    #[test]
    fn skipping_the_visible_wait_starts_locally_at_half_a_second() {
        let clock = Cell::new(Duration::ZERO);
        let stop = AtomicBool::new(false);
        let waiting = AtomicBool::new(false);
        let left = launch_route(Launch::new(Duration::ZERO, true, true, true), || clock.get(), || false,
            &stop, &waiting, |delay| {
                assert!(waiting.load(Ordering::Acquire));
                clock.set(clock.get() + delay);
                if clock.get() >= Duration::from_millis(500) {
                    stop.store(true, Ordering::Release);
                }
            });
        assert_eq!(left, None);
        assert_eq!(clock.get(), Duration::from_millis(500));
    }

    #[test]
    fn launch_sync_overtakes_a_stalled_wake_and_its_late_reply_cannot_write() {
        use std::sync::{mpsc, Mutex};
        use pocket_ui::romm::{Answer, Fetched, Net};
        struct Slow {
            started: mpsc::Sender<()>,
            release: Mutex<mpsc::Receiver<()>>,
        }
        impl Net for Slow {
            fn call(&self, _: &str, url: &str, _: Option<&str>, _: Option<&str>) -> Answer {
                let body = if url.ends_with("/api/roms/2") { br#"{"id":2}"#.to_vec() } else { row(22, NEW) };
                Answer { status: 200, body }
            }

            fn fetch(&self, _: &str, _: &str, part: &Path, _: u64, _: &AtomicBool, _: &(dyn Fn(u64) + Sync)) -> Fetched {
                self.started.send(()).unwrap();
                self.release.lock().unwrap().recv_timeout(Duration::from_secs(5)).unwrap();
                fs::write(part, NEW).unwrap();
                Fetched::Done
            }
        }
        let d = tempfile::tempdir().unwrap();
        let data = d.path();
        let gate = Gate::default();
        let pass = gate.romm_woke().unwrap();
        let place = BackupPlace { sram_path: data.join("saves/00000000000000aa/game.srm"), backups: data.join("copies"), states: None };
        fs::create_dir_all(place.sram_path.parent().unwrap()).unwrap();
        fs::write(&place.sram_path, b"old save").unwrap();
        let (started, ready) = mpsc::channel();
        let (release, rx) = mpsc::channel();
        let net = Slow { started, release: Mutex::new(rx) };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let host = format!("http://{addr}");
        let thread = std::thread::spawn(move || server(listener, false));
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let ctx = Ctx { net: &net, server: &host, token: "fixture", device_id: None, data_dir: data,
                    emulator: "pocket-ui", wanted: &|| true, gate: &gate };
                romm_saves::sync_wake(&ctx, 2, None, &place, &pass);
            });
            ready.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(gate.romm_woke().is_none());
            let ctx = Ctx { net: &pocket_ui::romm_net::Plain::new(), server: &host, token: "fixture",
                device_id: None, data_dir: data, emulator: "pocket-ui", wanted: &|| true, gate: &gate };
            assert!(matches!(romm_saves::sync_game(&ctx, 2, &place), Outcome::KeptTheirs { .. }));
            assert!(pass.cancelled());
            let next = gate.romm_woke().expect("a stalled HTTP request cannot block the next wake");
            assert!(!next.cancelled());
            assert_eq!(fs::read(&place.sram_path).unwrap(), NEW);
            gate.close();
            fs::write(&place.sram_path, b"played on").unwrap();
            release.send(()).unwrap();
        });
        assert_eq!(fs::read(&place.sram_path).unwrap(), b"played on");
        drop(TcpStream::connect(addr).unwrap());
        thread.join().unwrap();
    }

    #[test]
    fn account_changed_cancels_active_wake_sync() {
        use pocket_ui::romm::{Answer, Fetched, Net};
        use pocket_ui::romm_pairing::Slot;
        struct Server;
        impl Net for Server {
            fn call(&self, _: &str, url: &str, _: Option<&str>, _: Option<&str>) -> Answer {
                let body: &[u8] = if url.ends_with("/exchange") {
                    br#"{"raw_token":"example_token_abcdef0123456789"}"#
                } else {
                    br#"{"username":"Sam"}"#
                };
                Answer { status: 200, body: body.to_vec() }
            }
            fn fetch(&self, _: &str, _: &str, _: &Path, _: u64, _: &AtomicBool, _: &(dyn Fn(u64) + Sync)) -> Fetched {
                unreachable!("pairing downloads nothing")
            }
        }
        let d = tempfile::tempdir().unwrap();
        let data = d.path();
        let mut ui = RommUi::load(data);

        let pass = ui.gate.romm_woke().expect("first wake starts");
        assert!(!pass.cancelled());
        ui.account_changed(data, None);
        assert!(pass.cancelled(), "signing out must cancel an active wake sync");

        let next = ui.gate.romm_woke().expect("a new wake starts after sign-out");
        assert!(!next.cancelled());
        let verified = Slot::take(data)
            .unwrap()
            .pair(&Server, "https://games.test", Some("abcd1234"), &|| false, &|_| {})
            .unwrap();
        ui.account_changed(data, Some(verified));
        assert!(next.cancelled(), "switching accounts must cancel an active wake sync");
    }
}
