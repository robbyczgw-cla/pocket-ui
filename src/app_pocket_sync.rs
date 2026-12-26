//! Part of the pocket-ui binary: the App's side of Pocket-to-Pocket sync (`pocket_ui::pocket_sync`, docs/SYNC-OWN.md).
//! Settings > Connections > Pockets: the switch, pairing with a code, the paired Pockets (A syncs now, X forgets).
//!
//! Threads: the service (`net::serve`) and the answer to "who is there?" (`net::answer_discovery`) run while the switch
//! is on; pairing, a sync and looking for Pockets nearby each run on a short thread of their own and report back
//! with a `UserEvent::PocketSync`. Nothing runs on the UI thread but reading the paired list. While a game runs the
//! service writes nothing (`busy`, set each loop turn from `App::running`).

use std::collections::HashSet;
use std::net::{SocketAddr, TcpListener, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use pocket_ui::gfx::Canvas;
use winit::event_loop::EventLoopProxy;
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::pocket_sync::net::{self, Me, Pairing, Peers, Report, Service, Store, SyncError};
use pocket_ui::pocket_sync::log::Log;
use pocket_ui::pocket_sync::Layout;
use pocket_ui::pocket_sync_page::{self as page, Action, Fault, Known, Mark, Nearby, Outcome, PocketPage, Prefs, Row, Seen, View, Why};
use pocket_ui::text::Face;
use pocket_ui::touch::Area;

use super::{App, SettingsPage, UserEvent, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD};

/// The name in the Settings list, to come back to.
pub(crate) const SETTINGS_NAME: &str = "Pocket Sync";
/// The service starts this long after pocket-ui (the shelf comes first).
const START_AFTER: Duration = Duration::from_secs(3);
/// Android: the service starts again this long after it stopped in the background (its sockets are closed by then).
const RESTART_AFTER: Duration = Duration::from_secs(1);

/// What a thread reports.
#[derive(Debug)]
pub(crate) enum Event {
    Paired(Result<String, SyncError>),
    /// The Pocket's id, what came of it, and whether the list of RomM's games changed under it: then it goes once more.
    Synced(String, Result<Report, SyncError>, bool),
    Nearby(Vec<net::Found>),
    /// Every paired Pocket, after a game or a start: (id, name, result) each, and as for `Synced` whether it goes once more.
    All(Why, Vec<(String, String, Result<Report, SyncError>)>, bool),
    /// The games RomM save sync owns are in the `Store` (`PocketSyncUi::apply_owned`): what waited for them goes now.
    OwnedReady,
    /// Another Pocket sent saves here (its own sync after a game there): `Store::take_received` has them.
    Received,
}

/// A list of RomM's games that could not be made (no thread to be had) is tried again this long after.
const OWNED_AGAIN: Duration = Duration::from_secs(5);
/// One that can't be read is read again after `OWNED_AGAIN`, then after twice as long each time, this often: a damaged file
/// must not keep the Pocket busy.
const OWNED_DOUBLINGS: u32 = 6;

/// The saves listed on a Pocket's page.
const SEEN_MAX: usize = 8;

pub(crate) struct PocketSyncUi {
    dir: PathBuf,
    /// Games whose saves RomM save sync owns (`app_romm`, `romm_saves`): Pocket Sync leaves them alone. None: RomM has
    /// not said yet, or works it out anew. The `Store` moves nothing until the newest list is in it
    /// (`Store::await_owned`), whoever asks.
    owned_games: Option<Arc<Vec<PathBuf>>>,
    /// The next try to put that list into the `Store`; None: nothing to do.
    owned_at: Option<Instant>,
    /// How often in a row RomM's games could not be read.
    owned_misses: u32,
    /// Asked for while the list was awaited: one sync with every Pocket and one with each of these, once it is in.
    all_due: Option<Why>,
    now_due: Vec<String>,
    prefs: Prefs,
    page: Option<PocketPage>,
    store: Option<Arc<Store>>,
    svc: Option<Arc<Service>>,
    stop: Option<Arc<AtomicBool>>,
    busy: Arc<AtomicBool>,
    /// Pockets nearby that show a code, with their addresses (the page gets names only).
    nearby: Vec<net::Found>,
    /// Set while the pairing view is open: the thread looking for Pockets nearby stops when it is cleared.
    looking: Option<Arc<AtomicBool>>,
    /// The Pockets a sync with runs now, by id.
    syncing: HashSet<String>,
    /// What came and went and how each Pocket stands (`pocket_sync::log`), read again after each sync.
    log: Log,
    problem: Option<String>,
    line: Option<String>,
    /// Snapshots and tests: no service, no threads.
    still: bool,
    /// Android: a sync with every Pocket needs no service here (after a game it is not up yet; this Pocket asks).
    asks_alone: bool,
    /// A sync with every paired Pocket is running, until its end was taken in here (`all_done`): the worker being through
    /// is not enough, what it left over is not noted yet. An occasion meanwhile is noted, and one sync takes up all.
    all_running: bool,
    /// The service started since the last sync with every Pocket: one runs when it is up.
    start_due: bool,
    /// Android: the service stopped when the view went to the background (it listens only in front). Its sockets close
    /// within a moment; it starts again a second later.
    stopped_at: Option<Instant>,
    /// The last sync with every Pocket began: the service coming up right after a game's sync needs no second one.
    last_all: Option<Instant>,
}

/// A sync that may begin now, what it is for, and the list of RomM's games it began with (`Store::owned_list`).
struct Go {
    store: Arc<Store>,
    peers: Vec<net::Peer>,
    why: Why,
    list: u64,
}

impl Go {
    /// Whether the list changed under this sync: it ended early (`net::sync_with`), and what it left goes once more.
    /// The other Pocket's "busy" alone says nothing about that.
    fn cut(&self) -> bool {
        self.store.owned_list() != self.list
    }

    /// The sync with every Pocket, on its worker. Its end counts where the event is taken in (`all_done`).
    fn all(self, busy: &AtomicBool) -> Event {
        let mut done = Vec::new();
        for p in &self.peers {
            let r = net::sync_with(&self.store, p, &|| busy.load(Ordering::Relaxed));
            done.push((p.id.clone(), p.name.clone(), r));
        }
        Event::All(self.why, done, self.cut())
    }
}

impl PocketSyncUi {
    pub(crate) fn load(data_dir: &Path) -> PocketSyncUi {
        let dir = data_dir.join("pocket-sync");
        PocketSyncUi {
            prefs: Prefs::load(&dir),
            log: Log::load(&dir),
            dir,
            owned_games: None,
            owned_at: None,
            owned_misses: 0,
            all_due: None,
            now_due: Vec::new(),
            page: None,
            store: None,
            svc: None,
            stop: None,
            busy: Arc::new(AtomicBool::new(false)),
            nearby: Vec::new(),
            looking: None,
            syncing: HashSet::new(),
            problem: None,
            line: None,
            still: still(),
            asks_alone: cfg!(target_os = "android") && !still(),
            all_running: false,
            start_due: false,
            stopped_at: None,
            last_all: None,
        }
    }

    /// This Pocket's side: its id and name, the roms folder, its record.
    fn store(&mut self) -> Option<Arc<Store>> {
        if self.store.is_none() {
            #[cfg(not(target_os = "android"))]
            let name = pocket_ui::device::current().model.map_or("Pocket".to_string(), |m| m.name().to_string());
            // Android: the handheld's own name ("Retroid Pocket Mini V2"); no device tree to read it from.
            #[cfg(target_os = "android")]
            let name = Some(pocket_ui::render_scale::android_property("ro.product.model")).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| "Pocket".into());
            let me = Me::load_or_new(&self.dir, Some(name.as_str())).ok()?;
            // `POCKETUI_POCKET_SYNC_ROMS`: the saves of a demo take's made-up library instead of the card's.
            #[cfg(not(target_os = "android"))]
            let layout = std::env::var_os("POCKETUI_POCKET_SYNC_ROMS").map_or_else(card_layout, |r| Layout::beside(PathBuf::from(r)));
            // Android's handheld view: the games in the ROMs folders, their saves in the player's folder by key.
            #[cfg(target_os = "android")]
            let layout = super::app_android::pocket_sync_layout();
            let store = Arc::new(Store::new(self.dir.clone(), layout, me));
            self.take_store(&store);
            #[cfg(not(target_os = "android"))]
            if !self.still {
                let pending = pocket_ui::save_history::pending_restore_paths(&pocket_ui::save_history::default_root())
                    .map_or(true, |p| p.is_some());
                store.set_restore_blocked(pending);
            }
            self.store = Some(store);
        }
        self.store.clone()
    }

    /// A new `Store` is closed until RomM's games are in it: none at once, others with the next loop turn, unknown
    /// ones when RomM has said which (`pocket_sync_set_owned`).
    fn take_store(&mut self, store: &Store) {
        let list = store.await_owned();
        match &self.owned_games {
            Some(games) if games.is_empty() => {
                store.set_owned_if_newest(list, HashSet::new());
            }
            Some(_) => self.owned_at = Some(Instant::now()),
            None => {}
        }
    }

    /// RomM works out anew which games it owns: nothing moves until that list is in.
    fn owned_unknown(&mut self) {
        self.owned_games = None;
        self.owned_at = None;
        if let Some(store) = &self.store {
            store.await_owned();
        }
    }

    /// A list, or its keys, could not be made: the `Store` stays closed, the next try comes with a later loop turn.
    fn owned_failed(&mut self, now: Instant) {
        self.owned_at = Some(now + OWNED_AGAIN);
    }

    /// RomM's games could not be read, so which they are stays unknown: closed, and read again later. How often in a row now.
    fn owned_unread(&mut self, now: Instant) -> u32 {
        self.owned_games = None;
        self.owned_at = Some(now + OWNED_AGAIN * 2u32.pow(self.owned_misses.min(OWNED_DOUBLINGS)));
        self.owned_misses = self.owned_misses.saturating_add(1);
        self.owned_misses
    }

    /// RomM's games are known: none is an answer too.
    fn owned_known(&mut self, games: Vec<PathBuf>) {
        self.owned_games = Some(Arc::new(games));
        self.owned_misses = 0;
    }

    /// Puts the known list into the `Store`. Its keys are made on a thread (a RomM list can hold 50 000 games); `ready` is
    /// called where they are in and no newer list has begun meanwhile.
    fn apply_owned(&mut self, now: Instant, spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> bool, ready: impl FnOnce() + Send + 'static) {
        self.owned_at = None;
        let (Some(games), Some(store)) = (self.owned_games.clone(), self.store.clone()) else { return };
        let list = store.await_owned();
        if games.is_empty() {
            if store.set_owned_if_newest(list, HashSet::new()) {
                ready();
            }
            return;
        }
        let began = spawn(Box::new(move || {
            pocket_ui::startup::test_hold("owned");
            let keys = net::owned_keys(&store.layout, games.iter().map(PathBuf::as_path));
            if store.set_owned_if_newest(list, keys) {
                ready();
            }
        }));
        if !began {
            self.owned_failed(now);
        }
    }

    /// RomM's games are not in the `Store` yet.
    fn owned_waiting(&self) -> bool {
        self.store.as_ref().is_some_and(|s| s.owned_waiting())
    }

    /// Notes a sync with every Pocket for later; one after a game says more than one after a start.
    fn all_later(&mut self, why: Why) {
        if self.all_due != Some(Why::AfterGame) {
            self.all_due = Some(why);
        }
    }

    /// A sync with every paired Pocket begins: `Some` when it may go now. Not while a game runs, not twice at once; while
    /// RomM's games are awaited it is noted (`take_due`). One that begins takes up what was noted before (`Go::why`):
    /// whoever begins it, no second one follows for that.
    fn begin_all(&mut self, why: Why, game: bool, now: Instant) -> Option<Go> {
        let up = self.running() || self.asks_alone;
        if !self.prefs.enabled || !up || game {
            return None;
        }
        let store = self.store()?;
        if store.owned_waiting() {
            self.all_later(why);
            return None;
        }
        if self.all_running {
            self.all_later(why);
            return None;
        }
        self.last_all = Some(now);
        // No game runs (checked above): the flag says so now, not at the next loop turn (Android calls this from the way
        // back from the player, before a turn ran; the sync would have stopped at once as "busy").
        self.busy.store(false, Ordering::Relaxed);
        store.set_stopped(false);
        let peers = self.peers();
        self.all_later(why);
        let why = self.all_due.take().unwrap_or(why);
        if peers.is_empty() {
            return None;
        }
        self.all_running = true;
        Some(Go { list: store.owned_list(), store, peers, why })
    }

    /// The thread for it could not be had: the next occasion takes it up again.
    fn all_failed(&mut self, why: Why) {
        self.all_running = false;
        self.all_later(why);
    }

    /// A sync with the paired Pocket `id` begins: its line says "Syncing" from here on, also while RomM's games are awaited.
    fn begin_one(&mut self, id: &str) -> Option<Go> {
        let peer = self.peers().into_iter().find(|p| p.id == id)?;
        let store = self.store()?;
        self.syncing.insert(peer.id.clone());
        if store.owned_waiting() {
            self.one_later(id);
            return None;
        }
        Some(Go { list: store.owned_list(), store, peers: vec![peer], why: Why::Start })
    }

    fn one_later(&mut self, id: &str) {
        self.syncing.insert(id.to_string());
        if !self.now_due.iter().any(|d| d == id) {
            self.now_due.push(id.to_string());
        }
    }

    /// A sync with every Pocket is over; `cut` (`Go::cut`): once more when the new list is in, together with what was asked
    /// for meanwhile. The next one may begin from here on, not before.
    fn all_done(&mut self, why: Why, cut: bool) {
        self.all_running = false;
        if cut && self.prefs.enabled {
            self.all_later(why);
        }
    }

    /// The same for the sync with one Pocket.
    fn one_done(&mut self, id: &str, cut: bool) {
        self.syncing.remove(id);
        if cut && self.prefs.enabled {
            self.one_later(id);
        }
    }

    /// What waited for RomM's games, handed out once they are in, no game runs and the view is in front.
    fn take_due(&mut self, game: bool, behind: bool) -> (Vec<String>, Option<Why>) {
        if game || behind || self.owned_waiting() {
            return (Vec::new(), None);
        }
        let all = if self.all_running { None } else { self.all_due.take() };
        (std::mem::take(&mut self.now_due), all)
    }

    /// Pocket Sync was switched off: nothing is owed any more.
    fn forget_due(&mut self) {
        self.all_due = None;
        for id in self.now_due.drain(..) {
            self.syncing.remove(&id);
        }
    }

    fn running(&self) -> bool {
        self.svc.is_some()
    }

    /// The service and the answer to "who is there?", on threads of their own.
    fn start(&mut self, proxy: &EventLoopProxy<UserEvent>) {
        if self.running() || self.still {
            return;
        }
        let Some(store) = self.store() else { return };
        store.set_stopped(false);
        // Re-check pending restore journals on every (re-)start: `stop()` keeps the cached `Store`,
        // and a local restore could have left a pending journal while Pocket Sync was off.
        #[cfg(not(target_os = "android"))]
        {
            let pending = pocket_ui::save_history::pending_restore_paths(&pocket_ui::save_history::default_root())
                .map_or(true, |p| p.is_some());
            store.set_restore_blocked(pending);
        }
        let listener = match TcpListener::bind(("0.0.0.0", port())) {
            Ok(l) => l,
            Err(e) => {
                self.problem = Some(format!("Port {} is taken ({e}).", port()));
                return;
            }
        };
        self.problem = None;
        let proxy = proxy.clone();
        store.on_received(Box::new(move || {
            let _ = proxy.send_event(UserEvent::PocketSync(Event::Received));
        }));
        let busy = self.busy.clone();
        let svc = Arc::new(Service::new(store, Box::new(move || busy.load(Ordering::Relaxed)), port()));
        let stop = Arc::new(AtomicBool::new(false));
        let (s, t) = (svc.clone(), stop.clone());
        let _ = std::thread::Builder::new().name("pocket-sync".into()).spawn(move || net::serve(listener, s, t));
        if let Ok(u) = UdpSocket::bind(("0.0.0.0", net::DISCOVERY_PORT)) {
            let (s, t) = (svc.clone(), stop.clone());
            let _ = std::thread::Builder::new().name("pocket-sync-find".into()).spawn(move || net::answer_discovery(u, s, t));
        }
        self.svc = Some(svc);
        self.stop = Some(stop);
        self.start_due = true;
    }

    fn stop(&mut self) {
        // Only mark the cached Store stopped when Pocket Sync was actually switched off (not when
        // Android pauses its TCP listener in the background before an after-game outgoing sync).
        if !self.prefs.enabled {
            if let Some(store) = &self.store {
                store.set_stopped(true);
            }
            self.forget_due();
        }
        if let Some(s) = self.stop.take() {
            s.store(true, Ordering::Relaxed);
        }
        if let Some(l) = self.looking.take() {
            l.store(false, Ordering::Relaxed);
        }
        self.svc = None;
    }

    fn peers(&self) -> Vec<net::Peer> {
        match &self.svc {
            Some(s) => s.peers.lock().map(|p| p.0.clone()).unwrap_or_default(),
            None => Peers::load(&self.dir).0,
        }
    }
}

/// Snapshots and tests (`POCKETUI_MOCK`) run no service, unless a demo take asks for it.
fn still() -> bool {
    std::env::var_os("POCKETUI_MOCK").is_some() && std::env::var_os("POCKETUI_POCKET_SYNC_LIVE").is_none()
}

/// The port of this Pocket's service: `net::PORT`, in a test its own (`POCKETUI_POCKET_SYNC_PORT`, with `POCKETUI_MOCK`).
fn port() -> u16 {
    std::env::var_os("POCKETUI_MOCK")
        .and_then(|_| std::env::var("POCKETUI_POCKET_SYNC_PORT").ok()?.parse().ok())
        .unwrap_or(net::PORT)
}

/// Starts a named thread; false when the system has none to give.
fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> bool {
    match std::thread::Builder::new().name(name.into()).spawn(f) {
        Ok(_) => true,
        Err(e) => {
            eprintln!("pocket-sync: can't start a thread for {name}: {e}");
            false
        }
    }
}

/// Where this card keeps the games and their saves. ROCKNIX: the saves beside the games. The Brick and dArkOS (`brick`
/// builds, docs/TRIMUI-BRICK.md, docs/DARKOS.md): the games in the view's `/storage/roms/<system>`, read only, and
/// pocket-core's saves in `POCKET_CORE_SAVE_DIR/<system>` (`bin/pocket_core.rs`, `case_knows_read::save_places`).
#[cfg(not(target_os = "android"))]
fn card_layout() -> Layout {
    #[cfg(feature = "brick")]
    if let Some(saves) = std::env::var_os("POCKET_CORE_SAVE_DIR").filter(|s| !s.is_empty()) {
        return Layout::saves_root(PathBuf::from("/storage/roms"), PathBuf::from(saves));
    }
    Layout::rocknix()
}

/// Unix seconds now, and the local zone's offset (for "since 14:05").
fn now_and_offset() -> (u64, i32) {
    let now = pocket_ui::play_time::now_secs();
    (now, pocket_ui::timezone::utc_offset_now(now as i64))
}

/// One Pocket's sync, for the shelf line: the games by name.
fn outcome(name: &str, r: &Result<Report, SyncError>, game: &dyn Fn(&str) -> String) -> Option<Outcome> {
    let fault = match r {
        Err(SyncError::Unpaired) => Some(Fault::Unpaired),
        Err(SyncError::Incompatible) => Some(Fault::Incompatible),
        Err(SyncError::Bad) => Some(Fault::Bad),
        _ => None,
    };
    let rep = match r {
        Ok(rep) => rep,
        Err(_) if fault.is_some() => return Some(Outcome { name: name.into(), fault, ..Outcome::default() }),
        Err(_) => return None,
    };
    let games = rep.fetched.iter().chain(&rep.sent).map(|rel| game(rel)).collect();
    Some(Outcome { name: name.into(), sent: rep.sent.len(), fetched: rep.fetched.len(), asked: rep.asked.len(), games, failed: rep.failed.len(), fault })
}

impl App {
    /// RomM save sync works out anew which games it owns (`app_romm`): until [`App::pocket_sync_set_owned`] names them, no
    /// save goes to or comes from another Pocket.
    pub(crate) fn pocket_sync_owned_unknown(&mut self) {
        self.pocket_sync.owned_unknown();
    }

    /// That could not begin: tried again a few seconds later (`pocket_sync_tick`).
    pub(crate) fn pocket_sync_owned_failed(&mut self) {
        self.pocket_sync.owned_failed(Instant::now());
    }

    /// RomM's list or the system folders can't be read, so its games are unknown: nothing moves, and it is asked again
    /// (`pocket_sync_tick`). How often in a row that was.
    pub(crate) fn pocket_sync_owned_unread(&mut self) -> u32 {
        self.pocket_sync.owned_unread(Instant::now())
    }

    /// RomM save sync owns these games' saves now (`app_romm`): Pocket Sync leaves them out from here on; none gives
    /// every game back to it.
    pub(crate) fn pocket_sync_set_owned(&mut self, games: Vec<PathBuf>) {
        self.pocket_sync.owned_known(games);
        self.pocket_sync_apply_owned(Instant::now());
    }

    fn pocket_sync_apply_owned(&mut self, now: Instant) {
        let proxy = self.proxy.clone();
        self.pocket_sync.apply_owned(now, |keys| spawn("pocket-sync-owned", keys), move || {
            let _ = proxy.send_event(UserEvent::PocketSync(Event::OwnedReady));
        });
    }

    /// The paired Pockets by the first seven letters of their id (the device part of a copy's name), for the page of
    /// two versions: "From TrimUI Brick".
    pub(crate) fn pocket_sync_names(&self) -> Vec<(String, String)> {
        self.pocket_sync.peers().into_iter().map(|p| (p.id.chars().take(7).collect::<String>().to_uppercase(), p.name)).collect()
    }

    /// This Pocket's side of sync, when it is on, for recording a choice made on the page of two versions.
    pub(crate) fn pocket_sync_store(&mut self) -> Option<Arc<Store>> {
        if !self.pocket_sync.prefs.enabled {
            return None;
        }
        self.pocket_sync.store()
    }

    /// Cached `Store` even after Pocket Sync was turned off in this session, so local restores still
    /// serialize under its lock against any lingering background sync worker.
    pub(crate) fn pocket_sync_cached_store(&self) -> Option<Arc<Store>> {
        self.pocket_sync.store.clone()
    }

    /// Android: the player's key of a game (`pocket_sync::Layout::android`), for the "Two versions" page to find a save's game
    /// by its folder. None elsewhere (the saves are beside their games) and with Pockets off.
    pub(crate) fn pocket_sync_key(&mut self) -> Option<pocket_ui::pocket_sync::KeyFn> {
        if !self.pocket_sync_on() {
            return None;
        }
        self.pocket_sync_store()?.layout.keyed().map(|k| k.key.clone())
    }

    /// The switch, for the look for saves with two versions (`app_sync_conflicts`).
    pub(crate) fn pocket_sync_on(&self) -> bool {
        self.pocket_sync.prefs.enabled
    }

    /// A save's game by its name on the shelf (`gba/Golden Sun (USA, Europe).srm` → "Golden Sun"); a save of a game
    /// the library does not list, by its file name.
    pub(crate) fn pocket_sync_game(&self, rel: &str) -> String {
        self.systems
            .iter()
            .flat_map(|s| s.games.iter().map(move |g| (s, g)))
            .find(|(s, g)| pocket_ui::pocket_sync::log::save_of(rel, &s.name, &g.path))
            .map(|(_, g)| g.name.clone())
            .unwrap_or_else(|| {
                let file = rel.rsplit('/').next().unwrap_or(rel);
                file.rsplit_once('.').map_or(file, |(s, _)| s).to_string()
            })
    }

    /// The game card's Pocket Sync line: the last time a save of this game came from or went to a paired Pocket ("With
    /// TrimUI Brick at 14:05"). None with the switch off or before any.
    pub(crate) fn pocket_sync_card_line(&self, system: &str, path: &Path) -> Option<String> {
        let ui = &self.pocket_sync;
        if !ui.prefs.enabled {
            return None;
        }
        let e = ui.log.last_for(system, path)?;
        let name = ui.peers().into_iter().find(|p| p.id == e.peer)?.name;
        let (now, offset) = now_and_offset();
        Some(page::card_line(&name, e.at, now, offset))
    }

    pub(crate) fn pocket_sync_list_value(&self) -> String {
        web_on_off(self.pocket_sync.prefs.enabled)
    }

    pub(crate) fn open_pocket_sync(&mut self) -> Option<SettingsPage> {
        self.pocket_sync.page = Some(PocketPage::new(self.pocket_sync.prefs));
        self.pocket_sync_refresh();
        Some(SettingsPage::Pockets)
    }

    /// The page from the service: paired Pockets and their lines, the code and its time, a pairing that just happened.
    fn pocket_sync_refresh(&mut self) {
        let peers = self.pocket_sync.peers();
        let (now, offset) = now_and_offset();
        // The open Pocket's page: what came and went, by game.
        let open = match self.pocket_sync.page.as_ref().map(|p| (&p.view, &p.pockets)) {
            Some((View::Pocket(i), pockets)) => pockets.get(*i).map(|k| (k.id.clone(), k.name.clone())),
            _ => None,
        };
        let seen: Vec<Seen> = open.map_or_else(Vec::new, |(id, name)| {
            self.pocket_sync
                .log
                .of(&id)
                .take(SEEN_MAX)
                .map(|e| Seen { game: self.pocket_sync_game(&e.rel), line: page::seen_line(e.dir, &name, e.at, now) })
                .collect()
        });
        let ui = &mut self.pocket_sync;
        let (code, paired) = match &ui.svc {
            Some(s) => (
                s.pairing.lock().ok().and_then(|p| p.clone()).filter(|p| !p.expired(Instant::now())),
                s.paired.lock().ok().and_then(|mut p| p.take()),
            ),
            None => (None, None),
        };
        if let Some(name) = paired {
            ui.line = Some(format!("Paired with {name}."));
        }
        let Some(page) = ui.page.as_mut() else { return };
        page.pockets = peers
            .iter()
            .map(|p| {
                let st = ui.log.state(&p.id);
                let (mark, status) = if !p.is_v2() && !ui.syncing.contains(&p.id) && st.last != pocket_ui::pocket_sync::log::Last::Incompatible {
                    (Mark::Bad, page::UNPAIRED.into())
                } else {
                    page::status(&st, ui.syncing.contains(&p.id), now, offset)
                };
                Known { id: p.id.clone(), name: p.name.clone(), status, mark }
            })
            .collect();
        page.seen = seen;
        if let View::Pocket(i) = page.view {
            if i >= page.pockets.len() {
                page.view = View::List;
            }
        }
        page.sel = page.sel.min(page.rows().len() - 1);
        page.nearby = ui.nearby.iter().map(|f| Nearby { id: f.id.clone(), name: f.name.clone(), compatible: f.compatible() }).collect();
        if let View::Pairing { sel } = &mut page.view {
            *sel = (*sel).min(page.nearby.len().saturating_sub(1));
        }
        page.problem = ui.problem.clone().filter(|_| page.prefs.enabled);
        page.line = ui.line.clone();
        match code {
            Some(p) => {
                page.code = Some(p.code.clone());
                page.code_left = p.until.saturating_duration_since(Instant::now()).as_secs();
            }
            None if matches!(page.view, View::Pairing { .. } | View::Code { .. }) && page.code.is_some() => {
                // Used or run out: a new one while the view is open.
                if let Some(s) = &ui.svc {
                    if let Ok(p) = Pairing::new() {
                        page.code = Some(p.code.clone());
                        page.code_left = p.until.saturating_duration_since(Instant::now()).as_secs();
                        *s.pairing.lock().unwrap_or_else(|e| e.into_inner()) = Some(p);
                    }
                }
            }
            None => page.code = None,
        }
    }

    pub(crate) fn pocket_sync_input(&mut self, b: Button) -> Option<SettingsPage> {
        let back = Some(SettingsPage::List(super::settings_row(SETTINGS_NAME)));
        let Some(p) = self.pocket_sync.page.as_mut() else { return back };
        let action = p.press(b, CONFIRM, CANCEL);
        let page_line = p.line.clone();
        match action {
            Action::Nothing => {
                if page_line.as_deref() == Some(page::UPDATE_BOTH) {
                    self.pocket_sync.line = page_line;
                    pocket_ui::ui_sound::refuse();
                } else if self.pocket_sync.line.as_deref() == Some(page::UPDATE_BOTH) && page_line.is_none() {
                    self.pocket_sync.line = None;
                }
            }
            Action::Close => {
                self.pocket_sync_stop_pairing();
                self.pocket_sync.page = None;
                return back;
            }
            Action::SetEnabled(on) => {
                let ui = &mut self.pocket_sync;
                ui.prefs.enabled = on;
                if ui.prefs.save(&ui.dir).is_err() {
                    pocket_ui::ui_sound::refuse();
                }
                if on {
                    ui.start(&self.proxy);
                } else {
                    ui.stop();
                }
            }
            Action::StartPairing => self.pocket_sync_start_pairing(),
            Action::StopPairing => self.pocket_sync_stop_pairing(),
            Action::Pair { id, code } => {
                let found = self.pocket_sync.nearby.iter().find(|f| f.id == id).cloned();
                let (Some(store), Some(svc), Some(found)) = (self.pocket_sync.store(), self.pocket_sync.svc.clone(), found) else {
                    pocket_ui::ui_sound::refuse();
                    return Some(SettingsPage::Pockets);
                };
                if !found.compatible() {
                    self.pocket_sync.line = Some(page::UPDATE_BOTH.into());
                    pocket_ui::ui_sound::refuse();
                    self.pocket_sync_refresh();
                    return Some(SettingsPage::Pockets);
                }
                self.pocket_sync.line = Some(format!("Pairing with {}…", found.name));
                let proxy = self.proxy.clone();
                let _ = std::thread::Builder::new().name("pocket-sync-pair".into()).spawn(move || {
                    let res = {
                        let mut peers = svc.peers.lock().unwrap_or_else(|e| e.into_inner());
                        net::pair(&store, &mut peers, found.addr, &code, port()).map(|p| p.name)
                    };
                    let _ = proxy.send_event(UserEvent::PocketSync(Event::Paired(res)));
                });
            }
            Action::SyncNow(id) => self.pocket_sync_now(&id),
            Action::Forget(id) => {
                let ok = match &self.pocket_sync.svc {
                    Some(s) => s.forget(&id).is_ok(),
                    None => {
                        let mut p = Peers::load(&self.pocket_sync.dir);
                        p.forget(&id);
                        p.save(&self.pocket_sync.dir).is_ok()
                    }
                };
                if !ok {
                    pocket_ui::ui_sound::refuse();
                }
                // The service forgets its log part too; off, the page does it.
                let ui = &mut self.pocket_sync;
                if ui.svc.is_none() {
                    let mut log = Log::load(&ui.dir);
                    log.forget(&id);
                    let _ = log.save(&ui.dir);
                }
                ui.log = Log::load(&ui.dir);
                ui.syncing.remove(&id);
                ui.now_due.retain(|d| *d != id);
            }
            Action::Open(_) => {}
        }
        self.pocket_sync_refresh();
        Some(SettingsPage::Pockets)
    }

    fn pocket_sync_start_pairing(&mut self) {
        let ui = &mut self.pocket_sync;
        let Some(svc) = ui.svc.clone() else { return };
        if let Ok(p) = Pairing::new() {
            *svc.pairing.lock().unwrap_or_else(|e| e.into_inner()) = Some(p);
        }
        ui.nearby.clear();
        ui.line = None;
        let looking = Arc::new(AtomicBool::new(true));
        ui.looking = Some(looking.clone());
        let proxy = self.proxy.clone();
        let me = svc.store.me.id.clone();
        let to = SocketAddr::from(([255, 255, 255, 255], net::DISCOVERY_PORT));
        let _ = std::thread::Builder::new().name("pocket-sync-look".into()).spawn(move || {
            // The tailnet's devices too, asked one by one (no broadcast crosses Tailscale): a Pocket at work finds the one at
            // home. Read again every 10 looks (a device that just came online).
            let mut tailnet: Vec<SocketAddr> = Vec::new();
            let mut round = 0u32;
            while looking.load(Ordering::Relaxed) {
                if round % 10 == 0 {
                    tailnet = tailnet_addrs();
                }
                round += 1;
                let mut targets = vec![to];
                targets.extend(tailnet.iter().copied());
                let found: Vec<net::Found> = net::discover_at(&targets, Duration::from_millis(1500)).into_iter().filter(|f| f.pairing && f.id != me).collect();
                if proxy.send_event(UserEvent::PocketSync(Event::Nearby(found))).is_err() {
                    return;
                }
            }
        });
    }

    fn pocket_sync_stop_pairing(&mut self) {
        let ui = &mut self.pocket_sync;
        if let Some(l) = ui.looking.take() {
            l.store(false, Ordering::Relaxed);
        }
        if let Some(s) = &ui.svc {
            *s.pairing.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
        ui.nearby.clear();
        ui.line = None;
    }

    /// A sync with one paired Pocket, on a thread.
    fn pocket_sync_now(&mut self, id: &str) {
        let Some(go) = self.pocket_sync.begin_one(id) else { return };
        let busy = self.pocket_sync.busy.clone();
        let proxy = self.proxy.clone();
        let began = spawn("pocket-sync-now", move || {
            for p in &go.peers {
                let r = net::sync_with(&go.store, p, &|| busy.load(Ordering::Relaxed));
                let _ = proxy.send_event(UserEvent::PocketSync(Event::Synced(p.id.clone(), r, go.cut())));
            }
        });
        if !began {
            self.pocket_sync_event(Event::Synced(id.to_string(), Err(SyncError::Busy), false));
        }
    }

    pub(crate) fn pocket_sync_event(&mut self, e: Event) {
        match e {
            // The loop turn that brings this takes up what waited (`pocket_sync_tick`).
            Event::OwnedReady => {
                self.card_synced_again();
                return;
            }
            Event::Paired(r) => {
                self.pocket_sync.line = Some(match r {
                    Ok(name) => format!("Paired with {name}."),
                    Err(SyncError::Unpaired) => "Wrong code, or it no longer shows one.".into(),
                    Err(SyncError::Incompatible) => page::UPDATE_BOTH.into(),
                    Err(SyncError::Unreachable) => "That Pocket did not answer.".into(),
                    Err(_) => "Not paired.".into(),
                });
            }
            Event::Synced(id, r, cut) => {
                // A question was put here: the card and the shelf show it as soon as the look finds the copy.
                if r.as_ref().is_ok_and(|rep| !rep.asked.is_empty()) {
                    let prefs = self.sync.get().prefs.clone();
                    self.sync_conflicts_look(&prefs, false);
                }
                if r.as_ref().is_ok_and(|rep| !rep.fetched.is_empty()) {
                    self.curator.touch();
                    self.case_saves_came();
                }
                self.pocket_sync.one_done(&id, cut);
                self.pocket_sync.log = Log::load(&self.pocket_sync.dir);
            }
            Event::All(why, done, cut) => {
                self.pocket_sync.all_done(why, cut);
                self.pocket_sync.log = Log::load(&self.pocket_sync.dir);
                let mut outcomes = Vec::new();
                let mut asked = false;
                for (_, name, r) in &done {
                    asked |= r.as_ref().is_ok_and(|rep| !rep.asked.is_empty());
                    outcomes.extend(outcome(name, r, &|rel| self.pocket_sync_game(rel)));
                }
                if asked {
                    let prefs = self.sync.get().prefs.clone();
                    self.sync_conflicts_look(&prefs, false);
                }
                // The line only on the shelf, and never over a game.
                if let Some(line) = page::shelf_line(why, &outcomes) {
                    if self.running.is_none() {
                        self.notice = Some(pocket_ui::notice::Notice::new(line));
                    }
                }
                if !done.iter().all(|(_, _, r)| r.as_ref().is_ok_and(|rep| rep.fetched.is_empty())) {
                    // What came changes the cases (saves read by "the case knows") and Continue: look again.
                    self.curator.touch();
                    self.case_saves_came();
                }
            }
            Event::Received => {
                let got = self.pocket_sync.store.as_ref().map(|s| s.take_received()).unwrap_or_default();
                self.pocket_sync.log = Log::load(&self.pocket_sync.dir);
                let names = self.pocket_sync.peers();
                let outcomes: Vec<Outcome> = got
                    .iter()
                    .map(|(id, rels)| Outcome {
                        // Only a paired Pocket can send (the service checks its key); one forgotten meanwhile is named by its id.
                        name: names.iter().find(|p| &p.id == id).map_or_else(|| id.chars().take(7).collect(), |p| p.name.clone()),
                        fetched: rels.len(),
                        games: rels.iter().map(|r| self.pocket_sync_game(r)).collect(),
                        ..Outcome::default()
                    })
                    .collect();
                if let Some(line) = page::shelf_line(Why::Start, &outcomes) {
                    if self.running.is_none() {
                        self.notice = Some(pocket_ui::notice::Notice::new(line));
                    }
                }
                if !got.is_empty() {
                    self.curator.touch();
                    self.case_saves_came();
                }
            }
            Event::Nearby(found) => {
                if self.pocket_sync.looking.is_none() {
                    return;
                }
                self.pocket_sync.nearby = found;
            }
        }
        if self.settings_page == Some(SettingsPage::Pockets) {
            self.pocket_sync_refresh();
            self.request_redraw();
        }
    }

    /// Each loop turn: the service follows the switch (a little after the start, and only while the view is in front),
    /// and knows whether a game runs. Once it is up, this Pocket fetches what the others saved meanwhile. When it wants
    /// to be called again.
    pub(crate) fn pocket_sync_tick(&mut self, now: Instant) -> Option<Instant> {
        let game = self.running.is_some();
        let behind = super::app_web::view_behind();
        let ui = &mut self.pocket_sync;
        ui.busy.store(game, Ordering::Relaxed);
        let settled = ui.stopped_at.map_or(true, |t| t.elapsed() >= RESTART_AFTER);
        if ui.prefs.enabled && !ui.running() && ui.problem.is_none() && settled && !behind && self.started.elapsed() >= START_AFTER {
            ui.start(&self.proxy);
        }
        // Switched off, nobody waits for the list: it is asked for once the switch is on again.
        let on = self.pocket_sync.prefs.enabled;
        if on && self.pocket_sync.owned_at.is_some_and(|at| now >= at) {
            if self.pocket_sync.owned_games.is_some() {
                self.pocket_sync_apply_owned(now);
            } else {
                self.pocket_sync.owned_at = None;
                self.romm_saves_owned_update();
            }
        }
        // What waited for RomM's games, before a sync the service's start asks for: one after a game is that one too.
        let (one, all) = self.pocket_sync.take_due(game, behind);
        for id in one {
            self.pocket_sync_now(&id);
        }
        if let Some(why) = all {
            self.pocket_sync_all(why);
        }
        if self.pocket_sync.start_due && !game && !behind {
            self.pocket_sync.start_due = false;
            // Android: back from a game, its sync has just begun; the service coming up after it fetches nothing new.
            if self.pocket_sync.last_all.map_or(true, |t| t.elapsed() >= Duration::from_secs(30)) {
                self.pocket_sync_all(Why::Start);
            }
        }
        self.pocket_sync.owned_at.filter(|_| on)
    }

    /// Android: the view went to the background (Home, a game, the screen off). The service stops: it listens only while
    /// pocket-ui is in front, and no background service keeps the handheld awake. In front again it starts by itself
    /// (`pocket_sync_tick`) and fetches what the others saved meanwhile.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub(crate) fn pocket_sync_background(&mut self) {
        if self.pocket_sync.running() {
            self.pocket_sync.stop();
            self.pocket_sync.stopped_at = Some(Instant::now());
        }
    }

    /// A game ended: what it saved goes to every paired Pocket that answers (`app.rs` calls this where Syncthing is
    /// asked too). Back on the shelf at once; the line comes when the syncs are done.
    pub(crate) fn pocket_sync_after_game(&mut self) {
        self.pocket_sync_all(Why::AfterGame);
    }

    /// The Pocket woke from sleep: the others may have saved meanwhile.
    pub(crate) fn pocket_sync_woke(&mut self) {
        self.pocket_sync_all(Why::Start);
    }

    /// A sync with every paired Pocket, one after the other, on one thread. Not while a game runs, not twice at once.
    fn pocket_sync_all(&mut self, why: Why) {
        let Some(go) = self.pocket_sync.begin_all(why, self.running.is_some(), Instant::now()) else { return };
        let why = go.why;
        let (busy, proxy) = (self.pocket_sync.busy.clone(), self.proxy.clone());
        let began = spawn("pocket-sync-all", move || {
            let _ = proxy.send_event(UserEvent::PocketSync(go.all(&busy)));
        });
        if !began {
            self.pocket_sync.all_failed(why);
        }
    }

    /// The code's countdown and new Pockets nearby: a frame a second while the pairing view shows.
    pub(crate) fn pocket_sync_wake(&mut self, now: Instant) -> Option<Instant> {
        let showing = self.settings_page == Some(SettingsPage::Pockets)
            && self.pocket_sync.page.as_ref().is_some_and(|p| !matches!(p.view, View::List) || p.pockets.iter().any(|k| k.status == page::SYNCING));
        if !showing {
            return None;
        }
        self.pocket_sync_refresh();
        self.request_redraw();
        Some(now + Duration::from_secs(1))
    }

    /// Where the page stands: a change is what the menu sounds answer.
    pub(crate) fn pocket_sync_row(&self) -> Option<(usize, u8, bool)> {
        self.pocket_sync.page.as_ref().map(|p| {
            let kind = match &p.view {
                View::List => p.forget.map_or(0, |i| 1 + i as u8),
                View::Pairing { sel } => 100 + *sel as u8,
                View::Code { at, digits, .. } => 200u8.wrapping_add(*at as u8 * 10).wrapping_add(digits[*at]),
                View::What => 250,
            View::Pocket(i) => 240u8.wrapping_add(*i as u8).wrapping_add(if p.forget.is_some() { 5 } else { 0 }),
            };
            (p.sel, kind, p.prefs.enabled)
        })
    }

    /// `--snapshot pockets[:off|:on|:none|:pair|:nobody|:code|:what|:forget|:taken|:faults|:syncing|:pocket|:pocket-empty][:<row>]`:
    /// the page with made-up Pockets.
    pub(crate) fn pocket_sync_snapshot(&mut self, state: &str) -> bool {
        let Some(rest) = state.strip_prefix("pockets") else { return false };
        let mut parts = rest.trim_start_matches(':').split(':');
        let mode = parts.next().unwrap_or("");
        let row: usize = parts.next().and_then(|r| r.parse().ok()).unwrap_or(0);
        let mut p = PocketPage::new(Prefs { enabled: mode != "off" });
        if mode != "none" {
            // Made-up states, "now" 13:05 UTC (the lines are `page::status`'s).
            use pocket_ui::pocket_sync::log::{Last, State};
            let now = 1_763_557_500;
            let st = |last, ok_at, down_since| page::status(&State { last, ok_at, down_since }, false, now, 0);
            let k = |id: &str, name: &str, (mark, status): (Mark, String)| Known { id: id.into(), name: name.into(), status, mark };
            p.pockets = vec![
                k("A1", "RG35XX Plus", st(Last::Synced, Some(now - 180), None)),
                k("B2", "TrimUI Brick", st(Last::Unreachable, Some(now - 7200), Some(now - 3600))),
                k("C3", "Retroid Pocket Mini V2", st(Last::Busy, Some(now - 86_400), None)),
            ];
            if mode == "faults" {
                p.pockets = vec![
                    k("A1", "RG35XX Plus", st(Last::Failed(2), Some(now - 60), None)),
                    k("B2", "TrimUI Brick", st(Last::Unpaired, None, None)),
                    k("C3", "Retroid Pocket Mini V2", st(Last::Bad, None, None)),
                    k("D4", "RG35XX SP", st(Last::Asked, Some(now - 600), None)),
                    k("E5", "R36S", st(Last::Never, None, None)),
                ];
            }
            if mode == "syncing" {
                p.pockets[0].status = page::SYNCING.into();
                p.pockets[0].mark = Mark::None;
            }
        }
        p.sel = row.min(p.rows().len() - 1);
        let nearby = vec![
            Nearby { id: "N1".into(), name: "TrimUI Brick".into(), compatible: true },
            Nearby { id: "N2".into(), name: "RG35XX Plus".into(), compatible: true },
        ];
        match mode {
            "pair" => {
                p.view = View::Pairing { sel: 0 };
                p.code = Some("854311".into());
                p.code_left = 287;
                p.nearby = nearby;
            }
            "nobody" => {
                p.view = View::Pairing { sel: 0 };
                p.code = Some("854311".into());
                p.code_left = 287;
            }
            "code" => {
                p.view = View::Code { pocket: 0, digits: [8, 5, 4, 3, 0, 0], at: 3 };
                p.code = Some("207114".into());
                p.code_left = 251;
                p.nearby = nearby;
            }
            "what" => p.view = View::What,
            "pocket" | "pocket-empty" => {
                p.view = View::Pocket(0);
                p.sel = 3;
                if mode == "pocket" {
                    use pocket_ui::pocket_sync::log::Dir;
                    let now = 1_763_557_500;
                    let s = |game: &str, dir, ago| Seen { game: game.into(), line: page::seen_line(dir, "RG35XX Plus", now - ago, now) };
                    p.seen = vec![
                        s("Golden Sun", Dir::From, 180),
                        s("Pokémon Gold Version", Dir::To, 3_000),
                        s("The Legend of Zelda: The Minish Cap", Dir::From, 90_000),
                        s("Mother 3", Dir::To, 260_000),
                    ];
                }
            }
            "forget" => {
                p.sel = 4;
                p.forget = Some(1);
            }
            "taken" => p.problem = Some(format!("Port {} is taken ({}).", net::PORT, std::io::Error::from(std::io::ErrorKind::AddrInUse))),
            "on" => p.line = Some(format!("Paired with {}.", "TrimUI Brick")),
            _ => {}
        }
        self.pocket_sync.page = Some(p);
        self.pocket_sync.still = true;
        self.settings_page = Some(SettingsPage::Pockets);
        true
    }

    pub(crate) fn paint_pocket_sync(&mut self, c: &mut Canvas) {
        let Some(p) = self.pocket_sync.page.take() else { return };
        c.clear(pal().void);
        match p.view.clone() {
            View::List => self.paint_pocket_list(c, &p),
            View::Pairing { sel } => self.paint_pocket_pairing(c, &p, sel),
            View::Code { pocket, digits, at } => self.paint_pocket_code(c, &p, pocket, digits, at),
            View::What => self.paint_pocket_what(c, &p),
            View::Pocket(i) => self.paint_pocket_one(c, &p, i),
        }
        self.pocket_sync.page = Some(p);
    }

    fn paint_pocket_list(&mut self, c: &mut Canvas, p: &PocketPage) {
        let (pad, font) = (NU_PAD, 36u32);
        let row = pocket_ui::type_scale::row(66, 36);
        let row = if pocket_ui::kit::short_screen(c.h) { row * 4 / 5 } else { row };
        self.sheet_header(c, SETTINGS_NAME);
        let (top, right) = (pocket_ui::kit::header_bottom(c.h) + 12, c.w - pad);
        let rows = p.rows();
        let (left, width) = (pad + NU_BTN_PAD, c.w - 2 * (pad + NU_BTN_PAD));
        // The paired Pockets under a small label; the list stops above the note.
        let label_gap = 44;
        let visible = ((pocket_ui::kit::hint_bar_top(c.h) - top - label_gap - 150) / row).max(3) as usize;
        let first = super::window_start(p.sel, visible, rows.len());
        let mut y = top;
        for (i, r) in rows.iter().enumerate().skip(first).take(visible) {
            if matches!(r, Row::Pocket(0)) {
                self.text.draw(c, Face::Body, 24, left, y + 30, pal().dust, "Paired");
                y += label_gap;
            }
            self.hits.row(Area::new(pad, y, right - pad, row), i);
            let base = y + row / 2 + pocket_ui::type_scale::mid(font);
            let selected = i == p.sel;
            let dim = !p.prefs.enabled && !matches!(r, Row::Switch);
            let forget = matches!(r, Row::Pocket(k) if p.forget == Some(*k));
            let value = p.value(*r);
            let mark = match r {
                Row::Pocket(k) if p.forget != Some(*k) => p.pockets.get(*k).map_or(Mark::None, |k| k.mark),
                _ => Mark::None,
            };
            let mark_w = if mark == Mark::None { 0 } else { MARK_W };
            let value_w = self.text.width(Face::Body, 30, &value) + mark_w;
            let name = self.text.fit(Face::Body, font, &p.label(*r), right - pad - 2 * NU_BTN_PAD - value_w - 24);
            if selected {
                let color = if forget { pal().alert } else { pal().select };
                pocket_ui::retro::select(c, pad, y + 4, right - pad, row - 8, (row - 8) / 2, color);
                let fg = if forget { pal().on_alert } else { pal().ink };
                self.text.draw(c, Face::Body, font, left, base, fg, &name);
                self.text.draw_right(c, Face::Body, 30, right - NU_BTN_PAD, base, fg, &value);
                paint_mark(c, right - NU_BTN_PAD - value_w + MARK_W / 2 - 6, base - pocket_ui::type_scale::mid(30), mark, fg);
            } else {
                self.text.draw(c, Face::Body, font, left, base, if dim { pal().quiet } else { pal().text }, &name);
                let vcol = if matches!(r, Row::Pocket(_)) { pal().dust } else { pal().text };
                let vcol = if mark == Mark::Bad { pal().alert } else { vcol };
                self.text.draw_right(c, Face::Body, 30, right - NU_BTN_PAD, base, vcol, &value);
                let mcol = if mark == Mark::Good { pal().text } else { vcol };
                paint_mark(c, right - NU_BTN_PAD - value_w + MARK_W / 2 - 6, base - pocket_ui::type_scale::mid(30), mark, mcol);
            }
            y += row;
        }
        self.hits.list(p.sel, rows.len(), 0.0, row as f32);
        y += 30;
        let note: String = match (&p.problem, &p.line, p.prefs.enabled, p.pockets.is_empty()) {
            (Some(why), ..) => format!("Not listening. {why}"),
            (None, Some(line), ..) => line.clone(),
            (None, None, false, _) => "Off. Turn it on for every Pocket you want to sync.".into(),
            (None, None, true, true) => "No Pocket paired yet. Open Pair a Pocket on both devices.".into(),
            (None, None, true, false) => pocket_ui::device::wifi_or("Direct sync over your Wi-Fi or Tailscale. No cloud.", pocket_ui::device::NEEDS_NETWORK).into(),
        };
        let hints = p.hints();
        // In Large up to three lines beside the hints: a French line needed a third on the Brick and was cut. Normal keeps
        // its two.
        let large = pocket_ui::type_scale::get() == pocket_ui::type_scale::TextSize::Large;
        let lines = if large { 3 } else { 2 };
        let _ = pocket_ui::kit::footer(c, &mut self.text, &mut self.hits, &hints, p.describe(p.row()), lines, pal().text);
        let foot = pocket_ui::kit::footer_reserved_top(c.h, lines);
        let color = if p.problem.is_some() { pal().alert } else { pal().quiet };
        // The note a size smaller before it is cut ("Pas …"): over a footer of three lines the Brick's 768 lines in Large
        // German and French left it one line short.
        let bottom = foot - 8;
        let fits = |text: &mut pocket_ui::text::Text, px: u32| {
            let step = pocket_ui::type_scale::line(px, 8);
            let room = if y > bottom { 0 } else { (bottom - y) / step.max(1) + 1 };
            text.wrap_at_most(Face::Body, px, &note, width, usize::MAX).len() as i32 <= room
        };
        let sizes: &[u32] = if large { &[26, 24, 22] } else { &[26] };
        let px = sizes.iter().copied().find(|&px| fits(&mut self.text, px)).unwrap_or(sizes[sizes.len() - 1]);
        self.text.paragraph(c, Face::Body, px, (left, y), width, pocket_ui::type_scale::line(px, 8), bottom, color, &note);
    }

    /// This Pocket's code in large digits, and the Pockets nearby that show one.
    fn paint_pocket_pairing(&mut self, c: &mut Canvas, p: &PocketPage, sel: usize) {
        let pad = NU_PAD;
        self.sheet_header(c, "Pair a Pocket");
        let (left, top, right) = (pad + NU_BTN_PAD, pocket_ui::kit::header_bottom(c.h) + 30, c.w - pad);
        let width = right - NU_BTN_PAD - left;
        let mut y = top + 30;
        self.text.draw(c, Face::Body, 26, left, y, pal().dust, "This Pocket's code");
        y += 110;
        let code = p.code.clone().unwrap_or_else(|| "------".into());
        let spaced = format!("{} {}", &code[..3], &code[3..]);
        self.text.draw(c, Face::Title, 110, left, y, pal().chalk, &spaced);
        y += 50;
        let time_left = format!("{}:{:02}", p.code_left / 60, p.code_left % 60);
        let valid = format!("Valid for {time_left} more, for one Pocket.");
        let valid = self.text.fit(Face::Body, 24, &valid, width);
        self.text.draw(c, Face::Body, 24, left, y, pal().dust, &valid);
        y += 60;
        self.text.draw(c, Face::Body, 26, left, y, pal().dust, "Pockets nearby showing a code");
        y += 20;
        let (row, font) = (pocket_ui::type_scale::row(64, 34), 34u32);
        if p.nearby.is_empty() {
            y += 50;
            let looking = pocket_ui::device::wifi_or("Searching… Open Pair a Pocket on the other Pocket on the same Wi-Fi.", pocket_ui::device::NEEDS_NETWORK);
            for l in self.text.wrap_prose(Face::Body, 28, looking, width) {
                self.text.draw(c, Face::Body, 28, left, y, pal().text, &l);
                y += pocket_ui::type_scale::line(28, 8);
            }
        }
        let visible = ((pocket_ui::kit::hint_bar_top(c.h) - y - 20) / row).max(1) as usize;
        let first = super::window_start(sel, visible, p.nearby.len());
        for (i, n) in p.nearby.iter().enumerate().skip(first).take(visible) {
            let ry = y + (i - first) as i32 * row;
            self.hits.row(Area::new(pad, ry, right - pad, row), i);
            let base = ry + row / 2 + pocket_ui::type_scale::mid(font);
            let tag = if n.compatible { "" } else { page::UPDATE_NEEDED };
            let tag_w = if tag.is_empty() { 0 } else { self.text.width(Face::Body, 28, tag) + 20 };
            let name = self.text.fit(Face::Body, font, &n.name, (width - tag_w).max(60));
            if i == sel {
                pocket_ui::kit::selection(c, pad, ry, right - pad, row);
                self.text.draw(c, Face::Body, font, left, base, pal().ink, &name);
                if !tag.is_empty() {
                    self.text.draw_right(c, Face::Body, 28, right - NU_BTN_PAD, base, pal().ink, tag);
                }
            } else {
                self.text.draw(c, Face::Body, font, left, base, pal().text, &name);
                if !tag.is_empty() {
                    self.text.draw_right(c, Face::Body, 28, right - NU_BTN_PAD, base, pal().alert, tag);
                }
            }
        }
        self.hits.list(sel, p.nearby.len(), 0.0, row as f32);
        let line = p.line.clone().unwrap_or_default();
        let desc = if !line.is_empty() {
            line.as_str()
        } else if p.nearby.get(sel).is_some_and(|n| !n.compatible) {
            page::UPDATE_BOTH
        } else {
            "Pick the other Pocket, enter its code."
        };
        let hints = p.hints();
        self.nu_foot(c, &hints, desc, pal().text);
    }

    /// Six boxes, the one Up/Down changes marked.
    fn paint_pocket_code(&mut self, c: &mut Canvas, p: &PocketPage, pocket: usize, digits: [u8; 6], at: usize) {
        let pad = NU_PAD;
        self.sheet_header(c, "Pair a Pocket");
        let (left, top) = (pad + NU_BTN_PAD, pocket_ui::kit::header_bottom(c.h) + 30);
        let name = p.nearby.get(pocket).map_or(String::new(), |n| n.name.clone());
        let title = format!("The code {name} shows");
        let title = self.text.fit(Face::Body, 30, &title, c.w - 2 * left);
        self.text.draw(c, Face::Body, 30, left, top + 40, pal().text, &title);
        let (bw, bh, gap) = (120, 160, 24);
        let total = 6 * bw + 5 * gap;
        let x0 = (c.w - total) / 2;
        let by = top + 110;
        for (i, d) in digits.iter().enumerate() {
            let x = x0 + i as i32 * (bw + gap);
            let color = if i == at { pal().select } else { pal().band };
            pocket_ui::retro::select(c, x, by, bw, bh, 12, color);
            pocket_ui::retro::select(c, x + 6, by + 6, bw - 12, bh - 12, 8, pal().void);
            let s = d.to_string();
            let w = self.text.width(Face::Title, 96, &s);
            let fg = if i == at { pal().select } else { pal().chalk };
            self.text.draw(c, Face::Title, 96, x + (bw - w) / 2, by + bh / 2 + 34, fg, &s);
            // A finger: another digit's box moves there; the upper half of the box in use counts up, the lower half down.
            match i.cmp(&at) {
                std::cmp::Ordering::Less => self.hits.presses(Area::new(x, by, bw, bh), Button::Left, (at - i) as u8),
                std::cmp::Ordering::Greater => self.hits.presses(Area::new(x, by, bw, bh), Button::Right, (i - at) as u8),
                std::cmp::Ordering::Equal => {
                    self.hits.button(Area::new(x, by, bw, bh / 2), Button::Up);
                    self.hits.button(Area::new(x, by + bh / 2, bw, bh - bh / 2), Button::Down);
                }
            }
        }
        pocket_ui::shares::mark("pocket-code", x0, by, total, bh);
        let mut y = by + bh + 70;
        for l in self.text.wrap_prose(Face::Body, 26, "Up/Down change digits, Left/Right move, A pairs. Five wrong tries expire the code.", c.w - 2 * left) {
            self.text.draw(c, Face::Body, 26, left, y, pal().dust, &l);
            y += pocket_ui::type_scale::line(26, 8);
        }
        let hints = p.hints();
        self.nu_hints(c, &hints);
    }

    /// A paired Pocket's page: its name, how it stands (with the sign), then the last saves that came and went.
    fn paint_pocket_one(&mut self, c: &mut Canvas, p: &PocketPage, i: usize) {
        let pad = NU_PAD;
        let Some(k) = p.pockets.get(i) else { return };
        self.sheet_header(c, SETTINGS_NAME);
        let (left, right) = (pad + NU_BTN_PAD, c.w - pad - NU_BTN_PAD);
        let width = right - left;
        let mut y = pocket_ui::kit::header_bottom(c.h) + 60;
        let name = self.text.fit(Face::Title, 44, &k.name, width);
        self.text.draw(c, Face::Title, 44, left, y, pal().chalk, &name);
        y += 56;
        let forget = p.forget == Some(i);
        let (line, color) = if forget {
            ("X again: forget".to_string(), pal().alert)
        } else {
            (k.status.clone(), if k.mark == Mark::Bad { pal().alert } else { pal().text })
        };
        let mark = if forget { Mark::None } else { k.mark };
        let x = if mark == Mark::None { left } else { left + MARK_W };
        paint_mark(c, left + 10, y - pocket_ui::type_scale::mid(30), mark, if mark == Mark::Good { pal().text } else { color });
        let line = self.text.fit(Face::Body, 30, &line, right - x);
        self.text.draw(c, Face::Body, 30, x, y, color, &line);
        y += 64;
        self.text.draw(c, Face::Body, 24, left, y, pal().dust, "Last saves");
        y += 14;
        let foot = pocket_ui::kit::hint_bar_top(c.h) - 12;
        let row = pocket_ui::type_scale::row(76, 30);
        if p.seen.is_empty() {
            y += 44;
            let none = if p.prefs.enabled { "None yet. A syncs now." } else { "None yet. Switch Pocket Sync on first." };
            self.text.paragraph(c, Face::Body, 28, (left, y), width, pocket_ui::type_scale::line(28, 8), foot, pal().text, none);
        }
        for s in &p.seen {
            if y + row > foot {
                break;
            }
            let game = self.text.fit(Face::Body, 30, &s.game, width);
            self.text.draw(c, Face::Body, 30, left, y + 38, pal().text, &game);
            let line = self.text.fit(Face::Body, 24, &s.line, width);
            self.text.draw(c, Face::Body, 24, left, y + 38 + pocket_ui::type_scale::line(24, 10), pal().dust, &line);
            y += row;
        }
        let hints = p.hints();
        self.nu_hints(c, &hints);
    }

    /// What is synced, what not yet, which Pockets: a heading and a short paragraph each (`page::WHAT`).
    fn paint_pocket_what(&mut self, c: &mut Canvas, p: &PocketPage) {
        let pad = NU_PAD;
        self.sheet_header(c, "What Pocket Sync syncs");
        let (left, width) = (pad + NU_BTN_PAD, c.w - 2 * (pad + NU_BTN_PAD));
        let foot = pocket_ui::kit::hint_bar_top(c.h) - 16;
        let top = pocket_ui::kit::header_bottom(c.h) + 40;
        let what = page::what(pocket_ui::device::no_wifi_chip());
        // The largest size at which all four paragraphs fit above the hint bar (Large text, a long language, 640x480).
        let (px, gap) = [(26u32, 34), (24, 26), (22, 20), (20, 14), (18, 10)]
            .into_iter()
            .find(|&(px, gap)| {
                let step = pocket_ui::type_scale::line(px, 8);
                let lines: i32 = what.iter().flat_map(|(_, ts)| ts.iter()).map(|t| self.text.wrap_prose(Face::Body, px, t, width).len() as i32).sum::<i32>() + what.len() as i32;
                top + lines * step + 3 * gap <= foot + step
            })
            .unwrap_or((18, 10));
        let step = pocket_ui::type_scale::line(px, 8);
        let mut y = top;
        for (head, texts) in &what {
            if y + 30 > foot {
                break;
            }
            self.text.draw(c, Face::Body, px, left, y, pal().amber, head);
            y += step;
            for text in texts {
                y = self.text.paragraph(c, Face::Body, px, (left, y), width, step, foot, pal().text, text);
            }
            y += gap;
        }
        let hints = p.hints();
        self.nu_hints(c, &hints);
    }

    /// pocket-ui ends: the service stops (its sockets close at once).
    pub(crate) fn pocket_sync_exit(&mut self) {
        if let Some(store) = &self.pocket_sync.store {
            store.set_stopped(true);
        }
        self.pocket_sync.stop();
    }
}

/// Every online device of this Pocket's tailnet, at the port that answers "who is there?" (`tailscale status`; none on
/// Android, whose Tailscale app tells apps nothing: there the other Pocket finds this one).
fn tailnet_addrs() -> Vec<SocketAddr> {
    #[cfg(target_os = "android")]
    return Vec::new();
    #[cfg(not(target_os = "android"))]
    pocket_ui::tailscale::online_peers(&pocket_ui::tailscale::Tools::default())
        .into_iter()
        .map(|ip| SocketAddr::from((ip, net::DISCOVERY_PORT)))
        .collect()
}

fn web_on_off(on: bool) -> String {
    pocket_ui::web_page::on_off(on).to_string()
}

/// Room for the sign before a Pocket's line.
const MARK_W: i32 = 34;

/// The sign before a Pocket's line, centred on (cx, cy): a tick, a cross, or nothing (the font has neither).
fn paint_mark(c: &mut Canvas, cx: i32, cy: i32, mark: Mark, color: u32) {
    let stroke = |c: &mut Canvas, pts: &[(i32, i32)]| {
        for seg in pts.windows(2) {
            let ((x0, y0), (x1, y1)) = (seg[0], seg[1]);
            let n = (x1 - x0).abs().max((y1 - y0).abs()).max(1);
            for k in 0..=n {
                c.disc(x0 + (x1 - x0) * k / n, y0 + (y1 - y0) * k / n, 2, color);
            }
        }
    };
    match mark {
        Mark::None => {}
        Mark::Good => stroke(c, &[(cx - 9, cy), (cx - 3, cy + 7), (cx + 9, cy - 8)]),
        Mark::Bad => {
            stroke(c, &[(cx - 7, cy - 7), (cx + 7, cy + 7)]);
            stroke(c, &[(cx - 7, cy + 7), (cx + 7, cy - 7)]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    /// A Pocket that is switched on, its service up (nothing listens in a test) and paired with `B2`, with one game of
    /// each owner in `roms/gba`.
    fn on(dir: &TempDir) -> PocketSyncUi {
        let mut ui = PocketSyncUi::load(&dir.path().join("data"));
        ui.still = false;
        ui.asks_alone = false;
        ui.prefs.enabled = true;
        net::Peers(vec![net::Peer { id: "B2B2B2B2B2B2B2B2".into(), name: "B".into(), addr: "127.0.0.1:9".into(), key: [7; 32], proto: 2 }]).save(&ui.dir).unwrap();
        ui
    }

    /// Switching it on: the `Store` and the service come up.
    fn switch_on(ui: &mut PocketSyncUi, dir: &TempDir) {
        let store = Arc::new(Store::new(ui.dir.clone(), Layout::beside(dir.path().join("roms")), Me { id: "A1A1A1A1A1A1A1A1".into(), name: "A".into() }));
        ui.take_store(&store);
        ui.svc = Some(Arc::new(Service::new(store.clone(), Box::new(|| false), 0)));
        ui.store = Some(store);
    }

    const B: &str = "B2B2B2B2B2B2B2B2";

    /// RomM's list with one game, as `pocket_sync_set_owned` keeps it.
    fn owned(ui: &mut PocketSyncUi, dir: &TempDir) {
        ui.owned_games = Some(Arc::new(vec![dir.path().join("roms/gba/Golden Sun.gba")]));
    }

    type Job = Box<dyn FnOnce() + Send>;

    /// Hands the keys' thread to the test, which runs it when it likes.
    fn apply(ui: &mut PocketSyncUi, now: Instant) -> (Option<Job>, std::sync::mpsc::Receiver<()>) {
        let (tx, ready) = std::sync::mpsc::channel();
        let mut job = None;
        ui.apply_owned(now, |j| { job = Some(j); true }, move || tx.send(()).unwrap());
        (job, ready)
    }

    #[test]
    fn every_way_waits_and_then_runs_once() {
        let dir = tempfile::tempdir().unwrap();
        let now = Instant::now();
        // The ways into a sync, each while RomM has not said which games are its own: nothing begins, all is noted.
        for (android, ways) in [(false, [Why::Start, Why::AfterGame, Why::Start]), (true, [Why::AfterGame, Why::Start, Why::Start])] {
            let mut ui = on(&dir);
            switch_on(&mut ui, &dir);
            if android {
                // Back from a game: the service stopped in the background and is not up yet.
                ui.svc = None;
                ui.asks_alone = true;
            }
            assert!(ui.owned_waiting(), "a new store is closed before RomM has said a word");
            assert!(ui.begin_one(B).is_none(), "Sync now waits");
            assert!(ui.begin_one(B).is_none(), "asked twice");
            assert!(ui.syncing.contains(B), "and its line says Syncing meanwhile");
            for why in ways {
                assert!(ui.begin_all(why, false, now).is_none(), "{why:?} waits");
            }
            assert!(ui.begin_all(Why::Start, true, now).is_none(), "never while a game runs");
            assert!(ui.last_all.is_none() && !ui.all_running, "none of them counts as a sync");
            assert_eq!(ui.take_due(false, false), (vec![], None), "nothing is handed out while the list is awaited");
            owned(&mut ui, &dir);
            let (keys, ready) = apply(&mut ui, now);
            assert!(ui.owned_waiting() && ready.try_recv().is_err(), "its keys are still being made");
            assert_eq!(ui.take_due(false, false), (vec![], None));
            keys.expect("a thread for the keys")();
            assert!(ready.try_recv().is_ok() && !ui.owned_waiting(), "the list is in");
            assert_eq!(ui.take_due(true, false), (vec![], None), "not over a game");
            assert_eq!(ui.take_due(false, true), (vec![], None), "not in the background");
            let (one, all) = ui.take_due(false, false);
            assert_eq!((one, all), (vec![B.to_string()], Some(Why::AfterGame)), "each once, and after a game says more than after a start");
            let go = ui.begin_all(Why::AfterGame, false, now).expect("now it runs");
            assert!(ui.last_all.is_some() && go.peers.len() == 1 && !go.cut());
            assert!(ui.begin_one(B).is_some());
            assert_eq!(ui.take_due(false, false), (vec![], None), "and only once");
        }
    }

    #[test]
    fn a_list_without_games_opens_at_once_and_one_known_before_the_store_comes_with_the_next_turn() {
        let dir = tempfile::tempdir().unwrap();
        let mut ui = on(&dir);
        ui.owned_games = Some(Arc::new(Vec::new()));
        switch_on(&mut ui, &dir);
        assert!(!ui.owned_waiting(), "no game is RomM's: nothing to wait for");
        assert!(ui.begin_all(Why::Start, false, Instant::now()).is_some());
        let mut ui = on(&dir);
        owned(&mut ui, &dir);
        switch_on(&mut ui, &dir);
        assert!(ui.owned_waiting() && ui.owned_at.is_some_and(|at| at <= Instant::now()), "the keys are made next");
        let (keys, _ready) = apply(&mut ui, Instant::now());
        assert!(ui.owned_at.is_none());
        keys.unwrap()();
        assert!(!ui.owned_waiting());
        // RomM works the list out anew, and an older thread ends late.
        let (late, ready) = apply(&mut ui, Instant::now());
        ui.owned_unknown();
        late.unwrap()();
        assert!(ui.owned_waiting() && ready.try_recv().is_err(), "an old list opens nothing");
    }

    #[test]
    fn a_thread_that_could_not_start_is_tried_again_and_blocks_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let now = Instant::now();
        let mut ui = on(&dir);
        switch_on(&mut ui, &dir);
        // The list itself: RomM's thread did not start.
        ui.owned_unknown();
        ui.owned_failed(now);
        assert!(ui.owned_waiting() && ui.owned_at == Some(now + OWNED_AGAIN), "closed, and tried again");
        // Its keys: this thread did not start either.
        owned(&mut ui, &dir);
        ui.apply_owned(now, |_| false, || panic!("nothing is in"));
        assert!(ui.owned_waiting() && ui.owned_at == Some(now + OWNED_AGAIN), "still closed, and tried again");
        assert!(ui.begin_all(Why::Start, false, now).is_none());
        let (keys, _ready) = apply(&mut ui, now + OWNED_AGAIN);
        keys.unwrap()();
        assert_eq!(ui.take_due(false, false).1, Some(Why::Start));
        // The sync's own thread: the next occasion runs, and what was asked for is not lost.
        assert!(ui.begin_all(Why::AfterGame, false, now).is_some());
        assert!(ui.begin_all(Why::Start, false, now).is_none(), "one at a time");
        ui.all_failed(Why::AfterGame);
        assert_eq!(ui.take_due(false, false).1, Some(Why::AfterGame));
        assert!(ui.begin_all(Why::AfterGame, false, now).is_some());
        assert!(ui.begin_one(B).is_some());
        ui.one_done(B, false);
        assert!(!ui.syncing.contains(B));
    }

    /// A new list that begins while a sync runs ends that sync early; it goes once more when the list is in. A sync the
    /// other Pocket refused because it was busy does not.
    #[test]
    fn a_sync_cut_short_by_a_new_list_goes_once_more() {
        let dir = tempfile::tempdir().unwrap();
        let now = Instant::now();
        let mut ui = on(&dir);
        ui.owned_games = Some(Arc::new(Vec::new()));
        switch_on(&mut ui, &dir);
        let (all, one) = (ui.begin_all(Why::AfterGame, false, now).unwrap(), ui.begin_one(B).unwrap());
        assert!(!all.cut() && !one.cut());
        ui.all_done(Why::AfterGame, all.cut());
        ui.one_done(B, one.cut());
        assert_eq!(ui.take_due(false, false), (vec![], None), "ended by itself: nothing more to do");
        let (all, one) = (ui.begin_all(Why::AfterGame, false, now).unwrap(), ui.begin_one(B).unwrap());
        ui.owned_unknown();
        assert!(all.cut() && one.cut());
        ui.all_done(Why::AfterGame, all.cut());
        ui.one_done(B, one.cut());
        assert!(ui.syncing.contains(B), "its line goes on saying Syncing");
        assert_eq!(ui.take_due(false, false), (vec![], None), "not before the new list is in");
        owned(&mut ui, &dir);
        apply(&mut ui, now).0.unwrap()();
        assert_eq!(ui.take_due(false, false), (vec![B.to_string()], Some(Why::AfterGame)));
        assert_eq!(ui.take_due(false, false), (vec![], None), "once");
        // Switched off meanwhile: nothing is owed.
        assert!(ui.begin_one(B).is_some());
        ui.owned_unknown();
        assert!(ui.begin_all(Why::Start, false, now).is_none() && ui.begin_one(B).is_none());
        ui.prefs.enabled = false;
        ui.stop();
        assert!(ui.all_due.is_none() && ui.now_due.is_empty() && ui.syncing.is_empty());
    }

    /// What a loop turn does with what waits (`pocket_sync_tick`): the sync with every Pocket that begins in it, if any.
    fn turn(ui: &mut PocketSyncUi, begun: &mut usize) -> Option<Go> {
        let why = ui.take_due(false, false).1?;
        let go = ui.begin_all(why, false, Instant::now());
        *begun += usize::from(go.is_some());
        go
    }

    /// The worker is through, its end is on the way to the loop, and turns come in between, with another occasion noted
    /// already: one sync makes up for all of it, not one for the occasion and one more for the list that changed.
    #[test]
    fn one_sync_makes_up_for_a_cut_one_and_what_was_asked_meanwhile() {
        // The occasion comes before the worker is through, or after it.
        for early in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let mut ui = on(&dir);
            ui.owned_known(Vec::new());
            switch_on(&mut ui, &dir);
            let mut begun = 0;
            ui.all_later(Why::Start);
            let go = turn(&mut ui, &mut begun).expect("the first one");
            // A new list begins under it.
            ui.owned_unknown();
            if early {
                assert!(ui.begin_all(Why::AfterGame, false, Instant::now()).is_none(), "noted");
            }
            let busy = AtomicBool::new(false);
            let end = std::thread::spawn(move || go.all(&busy)).join().unwrap();
            owned(&mut ui, &dir);
            apply(&mut ui, Instant::now()).0.unwrap()();
            if !early {
                assert!(ui.begin_all(Why::AfterGame, false, Instant::now()).is_none(), "noted: the first one's end was not taken in");
            }
            // The list is in, the end is not: a turn begins nothing yet.
            let between = turn(&mut ui, &mut begun);
            let Event::All(why, _, cut) = end else { panic!("{end:?}") };
            assert!(cut);
            ui.all_done(why, cut);
            let mut last = between.or_else(|| turn(&mut ui, &mut begun));
            // Every later turn too, each sync's end taken in after it.
            for _ in 0..4 {
                if let Some(go) = last.take() {
                    let Event::All(why, _, cut) = go.all(&AtomicBool::new(false)) else { unreachable!() };
                    ui.all_done(why, cut);
                }
                last = turn(&mut ui, &mut begun);
            }
            assert_eq!(begun, 2, "the first one and one more (asked for early: {early})");
        }
    }

    /// A sync that begins without a loop turn (a game ended, the Pocket woke) takes up what waited: one sync, not a second
    /// one in the next turn. After a game says more than after a start, whichever of the two waited.
    #[test]
    fn a_sync_that_begins_directly_takes_up_what_waited() {
        for (waits, direct) in [(Why::Start, Why::AfterGame), (Why::AfterGame, Why::Start), (Why::Start, Why::Start)] {
            let dir = tempfile::tempdir().unwrap();
            let mut ui = on(&dir);
            ui.owned_known(Vec::new());
            switch_on(&mut ui, &dir);
            let mut begun = 0;
            ui.all_later(waits);
            let go = turn(&mut ui, &mut begun).expect("the first one");
            // The list changes under it, and the new one is in before the next turn, while a game plays.
            ui.owned_unknown();
            let Event::All(why, _, cut) = go.all(&AtomicBool::new(false)) else { unreachable!() };
            assert!(cut && why == waits);
            ui.all_done(why, cut);
            ui.owned_known(Vec::new());
            ui.apply_owned(Instant::now(), |_| false, || {});
            assert_eq!(ui.take_due(true, false), (vec![], None), "not over a game");
            // The game ends, or the Pocket wakes.
            let mut next = ui.begin_all(direct, false, Instant::now());
            begun += usize::from(next.is_some());
            let want = if (waits, direct) == (Why::Start, Why::Start) { Why::Start } else { Why::AfterGame };
            assert_eq!(next.as_ref().map(|go| go.why), Some(want), "{waits:?} waited, {direct:?} begins");
            for _ in 0..4 {
                if let Some(go) = next.take() {
                    let Event::All(why, _, cut) = go.all(&AtomicBool::new(false)) else { unreachable!() };
                    ui.all_done(why, cut);
                }
                next = turn(&mut ui, &mut begun);
            }
            assert_eq!(begun, 2, "the first one and one more ({waits:?} waited, {direct:?} begins)");
        }
    }

    /// A list that can't be read is no empty one: closed, read again later and later, and at once in step when it is known.
    #[test]
    fn a_list_that_cant_be_read_keeps_it_closed_and_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let now = Instant::now();
        let mut ui = on(&dir);
        switch_on(&mut ui, &dir);
        let mut waits = Vec::new();
        for n in 1..=9 {
            ui.owned_unknown();
            assert_eq!(ui.owned_unread(now), n);
            assert!(ui.owned_waiting() && ui.owned_games.is_none());
            waits.push(ui.owned_at.unwrap().duration_since(now).as_secs());
        }
        assert_eq!(waits, [5, 10, 20, 40, 80, 160, 320, 320, 320]);
        ui.owned_known(Vec::new());
        ui.owned_unknown();
        assert_eq!(ui.owned_unread(now), 1, "known in between: from the start again");
    }
}
