//! Background RomM downloads without launching a game: one game from its card, or every undownloaded RomM game on a
//! console shelf or on Favourites.
//!
//! * **Plan.** [`Plan::build`] filters out games already on this Pocket, removes duplicate paths, adds up the download
//!   size, and checks available space against [`crate::romm::RESERVE`].
//! * **Sequential run.** [`run_batch`] downloads one game at a time through [`crate::romm::download_installed`] so the
//!   UI stays responsive, partial files resume on the next try, existing files are never overwritten, each finished game
//!   is noted for save sync ([`crate::romm_saves::note_romms_file`]), and the first game of a console triggers its BIOS
//!   auto-download ([`crate::romm_bios::after_first_download`]).
//! * **Sheet.** [`BatchSheet`] is the pure state machine for the shelf download dialog (confirm with count, total size
//!   and free space, live progress with Keep browsing and Stop download, and a calm summary when done).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::pad::Button;
use crate::romm::{self, Entry, Failure, Net, Progress};
use crate::romm_saves::GameFile;

/// One RomM game queued for download.
pub struct Item {
    pub entry: Entry,
    pub path: PathBuf,
    pub files: Vec<GameFile>,
}

/// What a single-game or shelf download will fetch, checked against free space before it starts.
pub struct Plan {
    /// Shelf or game name shown in the heading ("Game Boy Advance", "Favourites", "Golden Sun").
    pub title: String,
    /// Games that are not on this Pocket yet, in shelf order.
    pub items: Vec<Item>,
    /// Games on the same shelf that are already on this Pocket and will be skipped.
    pub skipped_existing: usize,
    /// Total bytes of `items`.
    pub total_bytes: u64,
    /// Free bytes on the target storage when known.
    pub free_bytes: Option<u64>,
    /// Extra bytes needed beyond available free space (including `romm::RESERVE`); 0 when there is enough room.
    pub missing_bytes: u64,
    /// True when triggered for one game from its card.
    pub single: bool,
}

impl Plan {
    /// Builds a download plan from `candidates`, skipping files that already exist and checking `free_bytes`.
    pub fn build(title: String, candidates: Vec<Item>, free_bytes: Option<u64>, single: bool) -> Plan {
        Plan::build_on(title, candidates, &|_: &Path| free_bytes.map(|free| (0, free)), single)
    }

    /// As [`Plan::build`], with the room checked on each storage the games go to: `room(path)` answers the storage of
    /// `path` (an id, the same for two folders on one card) and its free bytes. Favourites on two SD cards need room on
    /// both; the sheet's free line adds up what the cards have, and what is missing adds up per card.
    pub fn build_on(title: String, candidates: Vec<Item>, room: &dyn Fn(&Path) -> Option<(u64, u64)>, single: bool) -> Plan {
        let mut seen = HashSet::new();
        let mut items = Vec::new();
        let mut skipped_existing = 0usize;
        let mut total_bytes = 0u64;
        for item in candidates {
            if !seen.insert(item.path.clone()) {
                continue;
            }
            if item.path.exists() {
                skipped_existing += 1;
                continue;
            }
            total_bytes = total_bytes.saturating_add(item.entry.size);
            items.push(item);
        }
        // Bytes per storage, in the order the games come.
        let mut disks: Vec<(u64, u64, u64)> = Vec::new();
        let mut unknown = false;
        for item in &items {
            match room(&item.path) {
                Some((id, free)) => match disks.iter_mut().find(|d| d.0 == id) {
                    Some(d) => d.2 = d.2.saturating_add(item.entry.size),
                    None => disks.push((id, free, item.entry.size)),
                },
                None => unknown = true,
            }
        }
        let missing_bytes = disks.iter().map(|&(_, free, bytes)| bytes.saturating_add(romm::RESERVE).saturating_sub(free)).sum();
        let free_bytes = (!disks.is_empty() && !unknown).then(|| disks.iter().map(|d| d.1).sum());
        Plan { title, items, skipped_existing, total_bytes, free_bytes, missing_bytes, single }
    }

    pub fn has_room(&self) -> bool {
        self.missing_bytes == 0
    }
}

/// The storage `path` goes to (its first existing folder's device id) and the free bytes there: [`Plan::build_on`]'s room.
pub fn room_for(path: &Path) -> Option<(u64, u64)> {
    let folder = path.ancestors().find(|a| a.exists())?;
    let (free, _) = crate::storage_space::free_space(folder)?;
    #[cfg(unix)]
    let id = std::os::unix::fs::MetadataExt::dev(&std::fs::metadata(folder).ok()?);
    #[cfg(not(unix))]
    let id = 0;
    Some((id, free))
}

/// Live progress of an active background RomM download (single game or shelf batch), read without blocking on the UI
/// thread.
pub struct BatchProgress {
    pub title: String,
    pub single: bool,
    pub total_games: usize,
    pub done_games: AtomicUsize,
    pub downloaded_games: AtomicUsize,
    pub skipped_games: AtomicUsize,
    pub failed_games: AtomicUsize,
    pub overall_total: u64,
    pub overall_done_before: AtomicU64,
    /// Current game's transfer progress. `current.stop` stops the active transfer: the whole run with
    /// [`BatchProgress::request_stop`], or only that game with [`BatchProgress::remove`].
    pub current: Progress,
    current_path: Mutex<Option<PathBuf>>,
    current_name: Mutex<String>,
    queued_paths: HashSet<PathBuf>,
    /// The whole run stops (Stop download, a new pairing, a game start).
    stop_all: AtomicBool,
    /// A game start stopped the run: it goes on once the game has ended ([`RunReport::paused`]).
    paused_for_game: AtomicBool,
    /// Games the player took out of the queue from their card.
    removed: Mutex<HashSet<PathBuf>>,
    /// When the run started, and how long after that its bytes last moved (ms): what keeps the Pocket awake.
    started: Instant,
    moved_ms: AtomicU64,
}

#[cfg(test)]
thread_local! {
    /// Tests: runs inside [`BatchProgress::begin`] at the moment it settles the new game's stop flag, where a stop
    /// from another thread can land.
    static BEGIN_RACE: std::cell::RefCell<Option<Box<dyn FnOnce(&BatchProgress)>>> = const { std::cell::RefCell::new(None) };
}

impl BatchProgress {
    pub fn new(plan: &Plan) -> BatchProgress {
        let first_name = plan.items.first().map(|i| i.entry.name.clone()).unwrap_or_default();
        let queued_paths = plan.items.iter().map(|i| i.path.clone()).collect();
        BatchProgress {
            title: plan.title.clone(),
            single: plan.single,
            total_games: plan.items.len(),
            done_games: AtomicUsize::new(0),
            downloaded_games: AtomicUsize::new(0),
            skipped_games: AtomicUsize::new(0),
            failed_games: AtomicUsize::new(0),
            overall_total: plan.total_bytes,
            overall_done_before: AtomicU64::new(0),
            current: Progress::default(),
            current_path: Mutex::new(plan.items.first().map(|i| i.path.clone())),
            current_name: Mutex::new(first_name),
            queued_paths,
            stop_all: AtomicBool::new(false),
            paused_for_game: AtomicBool::new(false),
            removed: Mutex::new(HashSet::new()),
            started: Instant::now(),
            moved_ms: AtomicU64::new(0),
        }
    }

    /// Stops the whole run after the current piece. Games already downloaded stay, the piece so far stays as `.part`.
    pub fn request_stop(&self) {
        // Both SeqCst, in this order: `begin` relies on it to never clear a stop of the whole run.
        self.stop_all.store(true, Ordering::SeqCst);
        self.current.stop.store(true, Ordering::SeqCst);
    }

    /// A game starts: the run stops for it (one download at a time, the game gets the Wi-Fi and the card) and goes on
    /// with the games left once the game has ended. A run the player already stopped stays stopped.
    pub fn pause_for_game(&self) {
        if !self.is_stopping() {
            self.paused_for_game.store(true, Ordering::Release);
        }
        self.request_stop();
    }

    pub fn is_stopping(&self) -> bool {
        self.stop_all.load(Ordering::Acquire)
    }

    /// Takes `path` out of this run (A on its card): a waiting game is passed over, the one downloading stops and the
    /// run goes on with the next. What it had downloaded stays as `.part` for a later download. False when it isn't in
    /// the run.
    pub fn remove(&self, path: &Path) -> bool {
        if !self.queued_paths.contains(path) {
            return false;
        }
        // The current game can't change while this holds its lock (`begin`), so the stop reaches only `path`.
        let current = self.current_path.lock().unwrap_or_else(|e| e.into_inner());
        self.removed.lock().unwrap_or_else(|e| e.into_inner()).insert(path.to_path_buf());
        if current.as_deref() == Some(path) {
            self.current.stop.store(true, Ordering::Release);
        }
        true
    }

    fn is_removed(&self, path: &Path) -> bool {
        self.removed.lock().unwrap_or_else(|e| e.into_inner()).contains(path)
    }

    /// The bytes moved at `now` (the tick thread looks every 250 ms).
    pub fn note_moved_at(&self, now: Instant) {
        let ms = now.saturating_duration_since(self.started).as_millis();
        self.moved_ms.store(u64::try_from(ms).unwrap_or(u64::MAX), Ordering::Relaxed);
    }

    /// Since when the run counts as busy for auto-sleep (`update::busy_blocks_sleep`): its start, or the last time its
    /// bytes moved. A run that moves keeps the Pocket awake for as long as it takes (auto-sleep turns Wi-Fi off and the
    /// run would end); one stuck for the cap lets it sleep.
    pub fn awake_since(&self) -> Instant {
        self.started + Duration::from_millis(self.moved_ms.load(Ordering::Relaxed))
    }

    /// 1-based index of the game currently being downloaded.
    pub fn index(&self) -> usize {
        (self.done_games.load(Ordering::Relaxed) + 1).min(self.total_games.max(1))
    }

    pub fn overall_done(&self) -> u64 {
        let sum = self.overall_done_before.load(Ordering::Relaxed).saturating_add(self.current.done.load(Ordering::Relaxed));
        if self.overall_total > 0 { sum.min(self.overall_total) } else { sum }
    }

    pub fn overall_fraction(&self) -> f32 {
        if self.overall_total == 0 {
            if self.total_games == 0 {
                return 0.0;
            }
            return (self.done_games.load(Ordering::Relaxed) as f32 / self.total_games as f32).clamp(0.0, 1.0);
        }
        (self.overall_done() as f64 / self.overall_total as f64).clamp(0.0, 1.0) as f32
    }

    pub fn current_fraction(&self) -> f32 {
        self.current.fraction()
    }

    pub fn active_path(&self) -> Option<PathBuf> {
        self.current_path.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn active_name(&self) -> String {
        self.current_name.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// True if `path` is currently downloading or queued in this run (and not taken out of it).
    pub fn includes(&self, path: &Path) -> bool {
        self.queued_paths.contains(path) && !self.is_removed(path)
    }

    /// True if `path` is the game actively transferring right now.
    pub fn is_active(&self, path: &Path) -> bool {
        self.current_path.lock().unwrap_or_else(|e| e.into_inner()).as_deref() == Some(path)
    }

    /// Quiet status text for the shelf's top-right slot while downloading in the background.
    pub fn shelf_note(&self) -> String {
        if self.is_stopping() {
            return "Stopping download".into();
        }
        if self.single || self.total_games <= 1 {
            let pct = (self.current_fraction() * 100.0).round() as u32;
            let total = self.current.total.load(Ordering::Relaxed);
            if total == 0 {
                return "RomM downloading".into();
            }
            return format!("RomM {pct}%");
        }
        format!("RomM {} / {}", self.index(), self.total_games)
    }

    /// Short right-hand value for Quick Settings while a download is running.
    pub fn quick_value(&self) -> String {
        if self.single || self.total_games <= 1 {
            let total = self.current.total.load(Ordering::Relaxed);
            if total == 0 {
                return "Downloading".into();
            }
            let pct = (self.current_fraction() * 100.0).round() as u32;
            return format!("{pct}%");
        }
        format!("{} / {}", self.index(), self.total_games)
    }

    /// Subtitle line on a game card's Download row while this game is active or queued. A on the row stops a single
    /// game's download, and takes one game of a shelf out of the queue ([`BatchProgress::remove`]): the line says which.
    pub fn card_line(&self, path: &Path) -> String {
        if self.is_stopping() {
            return "Stopping download".into();
        }
        let shelf = !self.single && self.total_games > 1;
        if !self.is_active(path) {
            return "Waiting in download queue. Press A to skip this game".into();
        }
        let done = self.current.done.load(Ordering::Relaxed);
        let total = self.current.total.load(Ordering::Relaxed);
        if total == 0 {
            return if shelf { "Asking RomM. Press A to skip this game" } else { "Asking RomM. Press A to stop" }.into();
        }
        let (done, total) = (crate::storage_space::size(done), crate::storage_space::size(total));
        if shelf {
            format!("{done} / {total} · Press A to skip this game")
        } else {
            format!("{done} / {total} · Press A to stop")
        }
    }

    /// Byte transfer line for the current game ("4.2 MB / 12 MB").
    pub fn current_bytes_line(&self) -> String {
        if self.is_stopping() {
            return "Stopping".into();
        }
        let done = self.current.done.load(Ordering::Relaxed);
        let total = self.current.total.load(Ordering::Relaxed);
        if total == 0 {
            return "Asking RomM".into();
        }
        format!("{} / {}", crate::storage_space::size(done), crate::storage_space::size(total))
    }

    /// Makes `item` the current game; false (and nothing changes) when the player took it out of the queue. A stop
    /// left from a game taken out while it downloaded is cleared here, never one of the whole run.
    fn begin(&self, item: &Item) -> bool {
        let mut current = self.current_path.lock().unwrap_or_else(|e| e.into_inner());
        if self.is_removed(&item.path) {
            return false;
        }
        *current = Some(item.path.clone());
        // Clear first, then look at the run's stop: a stop of the whole run (Stop download, a game start) that lands
        // at this very moment is either seen here or sets the game's own stop after the clear, never lost between.
        self.current.stop.store(false, Ordering::SeqCst);
        #[cfg(test)]
        if let Some(hook) = BEGIN_RACE.with(|h| h.borrow_mut().take()) {
            hook(self);
        }
        if self.stop_all.load(Ordering::SeqCst) {
            self.current.stop.store(true, Ordering::SeqCst);
        }
        *self.current_name.lock().unwrap_or_else(|e| e.into_inner()) = item.entry.name.clone();
        self.current.done.store(0, Ordering::Relaxed);
        self.current.total.store(item.entry.size, Ordering::Relaxed);
        true
    }

    fn end(&self) {
        *self.current_path.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.current_name.lock().unwrap_or_else(|e| e.into_inner()).clear();
        self.current.done.store(0, Ordering::Relaxed);
        self.current.total.store(0, Ordering::Relaxed);
    }
}

/// How a single-game or shelf batch download finished.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunReport {
    pub title: String,
    pub total: usize,
    pub downloaded: usize,
    pub skipped: usize,
    pub failed: usize,
    pub stopped: bool,
    pub error: Option<Failure>,
    pub single_name: Option<String>,
    /// A game start stopped the run ([`BatchProgress::pause_for_game`]): it goes on with [`RunReport::left`] after it.
    pub paused: bool,
    /// The games not downloaded yet when the run stopped (system, path), taken-out ones not counted.
    pub left: Vec<(String, PathBuf)>,
}

impl RunReport {
    /// True when the run finished cleanly with no error or failed games.
    pub fn ok(&self) -> bool {
        self.error.is_none() && self.failed == 0 && !self.stopped
    }

    /// Calm one-line summary for notices, toasts, and the finished sheet.
    pub fn summary_line(&self) -> String {
        if let Some(name) = &self.single_name {
            let name = crate::i18n::keep_name(name);
            if self.downloaded > 0 {
                return format!("Downloaded from RomM · {name}");
            }
            if self.skipped > 0 {
                return format!("Already on this Pocket · {name}");
            }
            if self.stopped {
                return format!("Download stopped · {name}");
            }
            if let Some(f) = &self.error {
                return f.words();
            }
            return format!("Couldn't download from RomM · {name}");
        }
        if self.paused {
            return "Download paused for your game. It goes on after the game.".into();
        }
        if self.stopped {
            return match self.downloaded {
                0 => "Download stopped.".into(),
                1 => "Download stopped. 1 game downloaded.".into(),
                n => format!("Download stopped. {n} games downloaded."),
            };
        }
        if let Some(f) = &self.error {
            return match self.downloaded {
                0 => f.words(),
                1 => format!("1 game downloaded. {}", f.words()),
                n => format!("{n} games downloaded. {}", f.words()),
            };
        }
        if self.failed > 0 {
            return format!("Downloaded {} of {} games. {} failed.", self.downloaded, self.total, self.failed);
        }
        match self.downloaded {
            0 if self.skipped > 0 => "All games on this shelf are already on this Pocket.".into(),
            0 => "No games to download.".into(),
            1 => "Downloaded 1 game from RomM.".into(),
            n => format!("Downloaded {n} games from RomM."),
        }
    }
}

/// Runs `plan` sequentially on a worker thread: downloads each game into its console folder without starting an emulator,
/// skips games already on disk, notes each finished download for save sync, and triggers the console's BIOS auto-download
/// on its first game.
#[allow(clippy::too_many_arguments)]
pub fn run_batch(
    net: &dyn Net,
    server: &str,
    token: &str,
    data_dir: &Path,
    systems: &[crate::library::SysInfo],
    bios_dirs: &[PathBuf],
    bios_refused: &AtomicBool,
    plan: &Plan,
    progress: &BatchProgress,
    on_game_done: &dyn Fn(&Item, bool),
) -> RunReport {
    let mut downloaded = 0usize;
    let mut skipped = 0usize;
    let mut failed = 0usize;
    let mut removed = 0usize;
    let mut stopped = false;
    let mut error = None;
    let mut before = 0u64;
    let mut left = Vec::new();
    // A game counts as done (the run's "3 / 12" and its bar move on) however it ended.
    let passed = |item: &Item, before: &mut u64| {
        progress.done_games.fetch_add(1, Ordering::Relaxed);
        *before = before.saturating_add(item.entry.size);
        progress.overall_done_before.store(*before, Ordering::Relaxed);
    };

    for (at, item) in plan.items.iter().enumerate() {
        if progress.is_stopping() {
            stopped = true;
            left = remaining(plan, progress, at);
            break;
        }
        if !progress.begin(item) {
            removed += 1;
            passed(item, &mut before);
            continue;
        }
        if item.path.exists() {
            skipped += 1;
            progress.skipped_games.fetch_add(1, Ordering::Relaxed);
            passed(item, &mut before);
            on_game_done(item, false);
            continue;
        }
        match romm::download_installed(net, server, token, &item.entry, &crate::romm_saves::md5s_by_name(&item.files), &item.path, &progress.current) {
            Ok(true) => {
                crate::romm_saves::note_romms_file(data_dir, item.entry.id, &item.files);
                if !bios_refused.load(Ordering::Acquire) {
                    let bios = crate::romm_bios::after_first_download(
                        net,
                        server,
                        token,
                        data_dir,
                        systems,
                        &item.entry.system,
                        bios_dirs,
                        &progress.current.stop,
                    );
                    if matches!(bios, Some(Err(Failure::NoAccess))) {
                        bios_refused.store(true, Ordering::Release);
                    }
                }
                downloaded += 1;
                progress.downloaded_games.fetch_add(1, Ordering::Relaxed);
                passed(item, &mut before);
                on_game_done(item, true);
            }
            Ok(false) => {
                skipped += 1;
                progress.skipped_games.fetch_add(1, Ordering::Relaxed);
                passed(item, &mut before);
                on_game_done(item, false);
            }
            // Taken out of the queue while it downloaded: only this game stopped, the run goes on.
            Err(Failure::Stopped) if !progress.is_stopping() && progress.is_removed(&item.path) => {
                removed += 1;
                passed(item, &mut before);
            }
            Err(Failure::Stopped) => {
                stopped = true;
                left = remaining(plan, progress, at);
                break;
            }
            // No answer (whatever the reason) or a refusal: the next game would end the same way.
            Err(f) if f.no_answer() || matches!(f, Failure::SignedOut | Failure::NoAccess | Failure::NoRoom(_) | Failure::CantWrite | Failure::NotRomm) => {
                error = Some(f);
                break;
            }
            Err(f) if plan.single => {
                error = Some(f);
                break;
            }
            Err(_) => {
                failed += 1;
                progress.failed_games.fetch_add(1, Ordering::Relaxed);
                passed(item, &mut before);
            }
        }
    }

    progress.end();
    RunReport {
        title: plan.title.clone(),
        total: plan.items.len().saturating_sub(removed),
        downloaded,
        skipped,
        failed,
        stopped,
        error,
        single_name: plan.single.then(|| plan.items.first().map(|i| i.entry.name.clone()).unwrap_or_else(|| plan.title.clone())),
        paused: stopped && progress.paused_for_game.load(Ordering::Acquire),
        left,
    }
}

/// The games from `at` on that the run never got to finish, without the ones taken out of the queue.
fn remaining(plan: &Plan, progress: &BatchProgress, at: usize) -> Vec<(String, PathBuf)> {
    plan.items[at..]
        .iter()
        .filter(|i| !progress.is_removed(&i.path))
        .map(|i| (i.entry.system.clone(), i.path.clone()))
        .collect()
}

// ---- Quick settings' offer ------------------------------------------------------------------------------------------

/// What Quick settings' "Download this shelf" value was counted for. Counting walks the shelf and looks each RomM game
/// up in the server's list: never in a turn of the event loop that doesn't need it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OfferKey {
    /// The shelf: Home's selected tile, a console's shelf or Favourites.
    pub place: (u8, usize),
    /// The server's list (its `Arc`'s address).
    pub catalog: usize,
    /// RomM news since (a download landed, the list was read again, the shelf changed).
    pub news: u64,
    /// The library's reads that published which games are not on the card (`romm_shelf::remote_gen`).
    pub remote: u64,
    /// Favourites starred.
    pub favourites: usize,
}

/// What a turn of the event loop does about the offer ([`OfferCache::work`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OfferWork {
    /// Nothing: the panel is closed, or the count is still right.
    Keep,
    /// A download runs: its progress, from memory (`BatchProgress::quick_value`), every turn while the panel is open.
    Progress,
    /// Count the shelf again.
    Count,
}

/// When the offer is counted: only while Quick settings is open, once per shelf, list and change. On every turn of the
/// event loop, a shelf of 1,500 RomM games against a list of 12,000 took frames while scrolling on slow handhelds, and
/// the emulator's CPU while a game ran.
#[derive(Default)]
pub struct OfferCache {
    counted: Option<OfferKey>,
}

impl OfferCache {
    pub fn work(&mut self, open: bool, running: bool, key: OfferKey) -> OfferWork {
        if !open {
            self.counted = None;
            return OfferWork::Keep;
        }
        if running {
            self.counted = None;
            return OfferWork::Progress;
        }
        if self.counted == Some(key) {
            return OfferWork::Keep;
        }
        self.counted = Some(key);
        OfferWork::Count
    }
}

// ---- shelf download sheet state machine ---------------------------------------------------------------------------

/// Mode of the RomM shelf download sheet.
pub enum SheetMode {
    /// Shows game count, total size, and free space check before starting.
    Confirm(Plan),
    /// Download is running: row 0 = Keep browsing, row 1 = Stop download.
    Running { title: String, sel: usize },
    /// Finished, stopped, or errored while the sheet stayed open.
    Done(RunReport),
}

/// What a button press on [`BatchSheet`] asks the App to do.
pub enum SheetOut {
    None,
    Close,
    Start(Plan),
    Stop,
}

/// Pure controller for the shelf download sheet.
pub struct BatchSheet {
    pub mode: SheetMode,
}

impl BatchSheet {
    pub fn confirm(plan: Plan) -> BatchSheet {
        BatchSheet { mode: SheetMode::Confirm(plan) }
    }

    pub fn running(title: String) -> BatchSheet {
        BatchSheet { mode: SheetMode::Running { title, sel: 0 } }
    }

    pub fn done(report: RunReport) -> BatchSheet {
        BatchSheet { mode: SheetMode::Done(report) }
    }

    pub fn finish(&mut self, report: RunReport) {
        if matches!(self.mode, SheetMode::Running { .. }) {
            self.mode = SheetMode::Done(report);
        }
    }

    pub fn heading(&self) -> String {
        match &self.mode {
            SheetMode::Confirm(p) => format!("Download \u{00b7} {}", p.title),
            SheetMode::Running { title, .. } => format!("Downloading {title}"),
            SheetMode::Done(r) => format!("Download \u{00b7} {}", r.title),
        }
    }

    pub fn hints(&self) -> &'static [(&'static str, &'static str)] {
        match &self.mode {
            SheetMode::Confirm(p) if p.has_room() && !p.items.is_empty() => &[("B", "Cancel"), ("A", "Download")],
            SheetMode::Confirm(_) => &[("B", "Back")],
            SheetMode::Running { sel: 0, .. } => &[("B", "Hide"), ("A", "Keep browsing")],
            SheetMode::Running { .. } => &[("B", "Hide"), ("A", "Stop")],
            SheetMode::Done(_) => &[("B", "Close"), ("A", "Close")],
        }
    }

    pub fn press(&mut self, b: Button, confirm: Button, cancel: Button) -> SheetOut {
        match &mut self.mode {
            SheetMode::Confirm(p) => {
                if b == cancel {
                    return SheetOut::Close;
                }
                if b == confirm && p.has_room() && !p.items.is_empty() {
                    let placeholder = Plan {
                        title: p.title.clone(),
                        items: Vec::new(),
                        skipped_existing: 0,
                        total_bytes: 0,
                        free_bytes: None,
                        missing_bytes: 0,
                        single: p.single,
                    };
                    let title = p.title.clone();
                    let plan = match std::mem::replace(&mut self.mode, SheetMode::Running { title, sel: 0 }) {
                        SheetMode::Confirm(plan) => plan,
                        _ => placeholder,
                    };
                    return SheetOut::Start(plan);
                }
                SheetOut::None
            }
            SheetMode::Running { sel, .. } => {
                if b == Button::Up || b == Button::Down {
                    *sel = 1 - (*sel).min(1);
                    return SheetOut::None;
                }
                if b == cancel {
                    return SheetOut::Close;
                }
                if b == confirm {
                    return if *sel == 0 { SheetOut::Close } else { SheetOut::Stop };
                }
                SheetOut::None
            }
            SheetMode::Done(_) => {
                if b == cancel || b == confirm {
                    return SheetOut::Close;
                }
                SheetOut::None
            }
        }
    }
}

/// Summary line for the confirm sheet: "5 games not on this Pocket · 42 MB".
pub fn plan_count_line(count: usize, bytes: u64) -> String {
    let size = crate::storage::size_localized(bytes);
    if count == 1 {
        format!("1 game not on this Pocket · {size}")
    } else {
        format!("{count} games not on this Pocket · {size}")
    }
}

/// Summary line for games already downloaded on the same shelf.
pub fn skipped_line(skipped: usize) -> String {
    if skipped == 1 {
        "1 game is already here and will be skipped.".into()
    } else {
        format!("{skipped} games are already here and will be skipped.")
    }
}

/// Free space line for the confirm sheet.
pub fn space_line(free_bytes: Option<u64>, missing_bytes: u64) -> Option<(String, bool)> {
    if missing_bytes > 0 {
        return Some((format!("Not enough free space: needs {} more.", crate::storage::size_localized(missing_bytes)), true));
    }
    free_bytes.map(|f| (format!("{} free on this Pocket.", crate::storage::size_localized(f)), false))
}

#[cfg(test)]
#[path = "romm_download_tests.rs"]
mod tests;
