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

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use pocket_ui::gfx::Canvas;
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::romm::{self, Account, Catalog, Entry, Failure, Poll, Progress};
use pocket_ui::romm_saves;
use pocket_ui::romm_page::{self, Action, Event, Row, RommPage, Summary, View};
use pocket_ui::text::Face;
use pocket_ui::touch::Area;

use super::{App, SettingsPage, UserEvent, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD};

/// The name in Settings (a product's name: the same in every language).
pub(crate) const SETTINGS_NAME: &str = "RomM";
/// The typed address before it is paired, in `<data>/romm/`.
const SERVER_FILE: &str = "server";
/// After a start, the list is read again this long after the first frame (when paired and online, no game running).
const REFRESH_AFTER_START: Duration = Duration::from_secs(40);
/// The longest a game's start waits for its save from RomM; later, the game plays with its save here.
const SAVES_BEFORE_START: Duration = Duration::from_secs(5);

/// News from the threads.
#[derive(Debug)]
pub(crate) enum RommNews {
    Page(Event),
    /// Paired: the account and its token (already kept on the card by the thread).
    Paired(Box<Result<(Account, String), Failure>>),
    /// The list was read (and kept), or why not.
    Listed(Result<Arc<Catalog>, Failure>),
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
    server: String,
    token: String,
    device_id: Option<String>,
    data: PathBuf,
    /// What the sync before the start did, for the start's note.
    before: std::sync::Mutex<Option<romm_saves::Outcome>>,
}

impl SaveSync {
    fn run(&self) -> romm_saves::Outcome {
        if !romm_saves::is_romms_file(&self.data, self.rom_id, &self.files) {
            println!("romm: no save sync for {}: it isn't RomM's file", self.path.display());
            return romm_saves::Outcome::Same;
        }
        let Some(place) = save_place(&self.system, &self.game, &self.path) else {
            println!("romm: no save sync for {}: its emulator keeps its saves its own way", self.path.display());
            return romm_saves::Outcome::Same;
        };
        let net = pocket_ui::romm_net::system();
        // Still wanted when it runs: the same pairing, allowed to keep saves, the switch on (asked under the sync's lock).
        let wanted = || {
            self.on.load(Ordering::Acquire)
                && romm::account(&self.data).is_some_and(|a| a.server == self.server && a.saves)
                && romm::token(&self.data).as_deref() == Some(self.token.as_str())
                && romm_saves::Book::load(&self.data).on != Some(false)
        };
        let ctx = romm_saves::Ctx {
            net: &*net,
            server: &self.server,
            token: &self.token,
            device_id: self.device_id.as_deref(),
            data_dir: &self.data,
            emulator: "pocket-ui",
            wanted: &wanted,
            gate: &self.gate,
        };
        let o = romm_saves::sync_game(&ctx, self.rom_id, &*place);
        println!("romm: save of {} (game {}): {o:?}", place.name(), self.rom_id);
        o
    }

    /// Right before the game starts (the launch's preparation): at most [`SAVES_BEFORE_START`], then the game starts
    /// with its save here and a save that comes later waits for the next sync ([`romm_saves::Gate`]).
    fn before_start(self: &Arc<Self>) {
        // A game restarting to apply its options (the gate stays closed between): nothing to ask, nothing to say.
        if self.gate.ticket().is_none() {
            return;
        }
        // Wi-Fi off: nothing to ask (the save goes up after the game, or waits). A handheld without a Wi-Fi chip of its
        // own (a USB adapter, cable) may still reach RomM: it asks.
        // A mock's network is its test's stand-in.
        let online = pocket_ui::device::android_profile() || pocket_ui::proc::mock() || has_route();
        if !online {
            // Said all the same: RomM may have a newer save this start can't see.
            println!("romm: no network: the save of {} isn't asked for before the start", self.path.display());
            *self.before.lock().unwrap_or_else(|e| e.into_inner()) = Some(romm_saves::Outcome::Waiting(Failure::Unreachable));
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let me = self.clone();
        spawn("romm-save-start", move || {
            let _ = tx.send(me.run());
        });
        let o = rx.recv_timeout(SAVES_BEFORE_START).unwrap_or_else(|_| {
            // The game starts now: nothing of this sync (or any other) is written until it ends. A write that was under
            // way finished before `close` returned: its outcome follows within moments, and is the one to tell.
            self.gate.close();
            rx.recv_timeout(Duration::from_secs(3)).unwrap_or(romm_saves::Outcome::Late)
        });
        *self.before.lock().unwrap_or_else(|e| e.into_inner()) = Some(o);
    }

    /// The start's note: what the sync before it did, when that is worth a word.
    pub(crate) fn start_note(&self) -> Option<String> {
        let o = self.before.lock().unwrap_or_else(|e| e.into_inner()).clone()?;
        let book = romm_saves::Book::load(&self.data);
        let waits = book.games.get(&self.rom_id).is_some_and(|b| b.waiting);
        romm_page::start_note_in(pocket_ui::i18n::current(), &o, &self.game, waits, HISTORY)
    }

    /// After the game (or a waiting save's turn): the sync, then the book and the line for the shelf.
    fn after(&self) -> RommNews {
        let o = self.run();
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
        let line = romm_page::saves_line(&o, &self.game, romm_page::When::AfterGame, first, waits, HISTORY);
        let came = matches!(o, romm_saves::Outcome::Fetched { .. } | romm_saves::Outcome::KeptTheirs { .. });
        RommNews::Saves { line, came }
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
        Some(Box::new(romm_saves::BackupPlace { sram_path, backups: k.backups.clone(), states }))
    }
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
        let net = pocket_ui::romm_net::system();
        let result = romm::download(&*net, &self.server, &self.token, &self.entry, path, &self.progress);
        match &result {
            Ok(()) => println!("romm: {} downloaded", self.entry.file),
            Err(f) => println!("romm: {} not downloaded: {f:?}", self.entry.file),
        }
        if result.is_ok() {
            // Noted on a thread: it never waits for another game's sync to let this one start.
            let (data, id, files) = (self.data.clone(), self.entry.id, self.files.iter().map(|f| romm_saves::GameFile { path: f.path.clone(), size: f.size, md5: f.md5.clone() }).collect::<Vec<_>>());
            spawn("romm-note", move || romm_saves::note_romms_file(&data, id, &files));
        }
        // A first start: the save another Pocket left on RomM comes with the game.
        if let (Ok(()), Some(s)) = (&result, &self.saves) {
            s.before_start();
            romm_saves::mark_played(&self.data, self.entry.id);
        }
        result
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
    pub(crate) account: Option<Account>,
    token: Option<String>,
    pub(crate) catalog: Option<Arc<Catalog>>,
    /// The address typed before pairing.
    server: Option<String>,
    page: Option<RommPage>,
    refreshing: bool,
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
}

impl RommUi {
    pub(crate) fn load(data_dir: &Path) -> RommUi {
        let account = romm::account(data_dir);
        let server = std::fs::read_to_string(romm::dir(data_dir).join(SERVER_FILE)).ok().and_then(|s| romm::normalize_server(&s).ok());
        RommUi {
            token: account.as_ref().and_then(|_| romm::token(data_dir)),
            catalog: account.as_ref().and_then(|_| romm::load_catalog(data_dir)).map(Arc::new),
            account,
            server,
            page: None,
            refreshing: false,
            book: romm_saves::Book::load(data_dir),
            gate: Arc::new(romm_saves::Gate::default()),
            line_later: None,
            warned_at: None,
            warnings: Default::default(),
            on: Arc::new(AtomicBool::new(romm_saves::Book::load(data_dir).on != Some(false))),
            fetch: None,
        }
    }
}

/// The name RomM shows for this Pocket in its devices.
fn device_name() -> String {
    match pocket_ui::device::current().model {
        Some(m) => format!("pocket-ui ({})", m.name()),
        None => "pocket-ui".into(),
    }
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) {
    if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(f) {
        eprintln!("romm: can't start a thread for {name}: {e}");
    }
}

impl App {
    fn send_romm(proxy: &winit::event_loop::EventLoopProxy<UserEvent>, n: RommNews) {
        let _ = proxy.send_event(UserEvent::Romm(n));
    }

    /// "12 games >", "Not paired >" for the Settings list, from memory.
    pub(crate) fn romm_list_value(&self) -> String {
        let r = self.romm.get();
        match (&r.account, &r.catalog) {
            (Some(_), Some(c)) => format!("{} >", romm_page::games_line(c.games.len())),
            (Some(_), None) => "Paired >".into(),
            (None, _) => "Not paired >".into(),
        }
    }

    pub(crate) fn open_romm(&mut self) -> Option<SettingsPage> {
        let r = self.romm.get_mut();
        let summary = r.catalog.as_deref().map(Summary::of);
        let mut page = RommPage::new(r.account.clone(), r.server.clone(), summary);
        page.saves = saves_of(&r.book);
        if r.refreshing {
            page.busy = Some("Reading the list of games");
        }
        r.page = Some(page);
        Some(SettingsPage::Romm)
    }

    pub(crate) fn romm_input(&mut self, b: Button) -> Option<SettingsPage> {
        let Some(page) = self.romm.get_mut().page.as_mut() else {
            return Some(super::settings_back(SETTINGS_NAME));
        };
        let action = page.press(b, CONFIRM, CANCEL);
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
            Action::StartPairing { server } => {
                self.romm.get_mut().server = Some(server.clone());
                spawn("romm-pair", move || {
                    let net = pocket_ui::romm_net::system();
                    let _ = std::fs::create_dir_all(romm::dir(&data));
                    let _ = pocket_ui::fsutil::write_atomic(&romm::dir(&data).join(SERVER_FILE), server.as_bytes());
                    let result = pair_by_qr(&*net, &data, &server, &cancel, &|e| Self::send_romm(&proxy, RommNews::Page(e)));
                    Self::send_romm(&proxy, RommNews::Paired(Box::new(result)));
                });
            }
            Action::ExchangeCode { server, code } => {
                spawn("romm-code", move || {
                    let net = pocket_ui::romm_net::system();
                    let result = romm::exchange_code(&*net, &server, &code).and_then(|(token, device_id)| finish_pairing(&*net, &data, &server, token, device_id, false));
                    Self::send_romm(&proxy, RommNews::Paired(Box::new(result)));
                });
            }
            Action::Refresh => self.romm_refresh(true),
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
            Action::Unpair => {
                let r = self.romm.get_mut();
                println!("romm: unpaired from {}", r.account.as_ref().map_or("", |a| a.server.as_str()));
                r.account = None;
                r.token = None;
                r.catalog = None;
                r.on.store(false, Ordering::Release);
                let dirs: Vec<PathBuf> = pocket_ui::library::all_systems(&self.es_systems).unwrap_or_default().into_iter().map(|s| s.path).collect();
                let proxy = self.proxy.clone();
                // The shelf is read again only once the files are gone (a scan before would still find the list).
                spawn("romm-unpair", move || {
                    romm::forget(&data);
                    romm::forget_parts(&dirs);
                    Self::send_romm(&proxy, RommNews::Forgotten);
                });
            }
        }
        Some(SettingsPage::Romm)
    }

    /// Reads the server's list on a thread (once at a time). `asked`: from the page (said there), else quietly.
    pub(crate) fn romm_refresh(&mut self, asked: bool) {
        let r = self.romm.get_mut();
        let (Some(account), Some(token)) = (r.account.clone(), r.token.clone()) else { return };
        if r.refreshing {
            return;
        }
        r.refreshing = true;
        if asked {
            if let Some(p) = r.page.as_mut() {
                p.busy = Some("Reading the list of games");
            }
        }
        let (proxy, data, es) = (self.proxy.clone(), self.data_dir.clone(), self.es_systems.clone());
        spawn("romm-list", move || {
            let net = pocket_ui::romm_net::system();
            let systems = pocket_ui::library::all_systems(&es).unwrap_or_default();
            let result = romm::fetch_catalog(&*net, &account.server, &token, &systems, &AtomicBool::new(false)).and_then(|cat| {
                romm::save_catalog(&data, &cat).map_err(|_| Failure::CantWrite)?;
                Ok(Arc::new(cat))
            });
            match &result {
                Ok(c) => println!("romm: list read, {} games ({} not for this Pocket)", c.games.len(), c.skipped),
                Err(f) => println!("romm: list not read: {f:?}"),
            }
            let cat = result.as_ref().ok().cloned();
            Self::send_romm(&proxy, RommNews::Listed(result));
            // Then RomM's covers for the games that have none yet, quietly, never while a game runs.
            let Some(cat) = cat else { return };
            let dirs: std::collections::HashMap<String, PathBuf> = systems.into_iter().map(|s| (s.id, s.path)).collect();
            let mut got = 0;
            for e in &cat.games {
                if pocket_ui::covers::game_on() {
                    break;
                }
                let Some(dir) = dirs.get(&e.system) else { continue };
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
        match n {
            RommNews::Page(e) => {
                if let Some(p) = self.romm.get_mut().page.as_mut() {
                    p.event(e);
                }
            }
            RommNews::Paired(result) => {
                let r = self.romm.get_mut();
                match *result {
                    Ok((account, token)) => {
                        println!("romm: paired with {} (saves: {})", account.server, account.saves);
                        r.account = Some(account.clone());
                        r.token = Some(token);
                        r.catalog = None;
                        // The pairing started a new book (`finish_pairing`).
                        r.book = romm_saves::Book::default();
                        r.on.store(true, Ordering::Release);
                        // The old server's games are Pocket Sync's again until the new list is read.
                        self.pocket_sync_set_owned(Vec::new());
                        let r = self.romm.get_mut();
                        if let Some(p) = r.page.as_mut() {
                            p.event(Event::Paired(Ok(account)));
                        }
                        self.romm_refresh(false);
                    }
                    Err(f) => {
                        if let Some(p) = r.page.as_mut() {
                            p.event(Event::Paired(Err(f)));
                        }
                    }
                }
            }
            RommNews::Listed(result) => {
                let r = self.romm.get_mut();
                r.refreshing = false;
                // A list of a server this Pocket is no longer paired with (a read that began before a new pairing) is none.
                let result = result.and_then(|c| if r.account.as_ref().is_some_and(|a| a.server == c.server) { Ok(c) } else { Err(Failure::Stopped) });
                let summary = result.as_ref().map(|c| Summary::of(c)).map_err(Clone::clone);
                if let Ok(cat) = &result {
                    r.catalog = Some(cat.clone());
                }
                if let Some(p) = r.page.as_mut() {
                    p.event(Event::Listed(summary));
                }
                if result.is_ok() {
                    self.library_rescan("RomM list read");
                    self.romm_saves_owned_update();
                    self.romm_saves_retry();
                }
            }
            RommNews::Covers => {
                self.covers.clear();
                self.pictures_changed();
                self.cabinet.covers_changed();
                self.look_previews = None;
            }
            RommNews::Forgotten => {
                self.romm.get_mut().book = romm_saves::Book::default();
                self.romm_saves_owned_update();
                self.library_rescan("RomM unpaired");
            }
            RommNews::Saves { line, came } => {
                let r = self.romm.get_mut();
                // The book as it is on the card now (news of syncs can arrive out of order); the switch is the page's.
                let mut book = romm_saves::Book::load(&self.data_dir);
                book.on = r.book.on;
                if let Some(p) = r.page.as_mut() {
                    p.saves = saves_of(&book);
                }
                r.book = book;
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
            RommNews::StartRefresh => {
                if self.romm.loaded().is_none_or(|r| r.account.is_none()) {
                    return;
                }
                let online = pocket_ui::status_corner::status().wifi || pocket_ui::device::android_profile();
                if self.running.is_none() && self.pending_launch.is_none() && online {
                    self.romm_refresh(false);
                }
            }
        }
        self.request_redraw();
    }

    /// After the first frame: the list is read once again a while later, when paired.
    pub(crate) fn romm_after_start(&mut self) {
        // Pocket Sync's service comes up a few seconds later: RomM's games are left to RomM from its first sync on.
        self.romm_saves_owned_update();
        // Whether it is paired is asked when the time comes (`StartRefresh`): nothing of `<data>/romm/` is read here.
        let proxy = self.proxy.clone();
        spawn("romm-later", move || {
            std::thread::sleep(REFRESH_AFTER_START);
            Self::send_romm(&proxy, RommNews::StartRefresh);
        });
    }

    /// A start of `path`: its download when it is a RomM game (the preparation fetches it unless it is on the card).
    pub(crate) fn romm_fetch_for(&mut self, system: &str, path: &Path) -> Option<Arc<RommFetch>> {
        // `get`: a start right after the first frame waits the few milliseconds the read of `<data>/romm/` may still take.
        let r = self.romm.get();
        let (Some(account), Some(token), Some(cat)) = (&r.account, &r.token, &r.catalog) else { return None };
        let entry = cat.find(system, path)?.clone();
        let (server, token) = (account.server.clone(), token.clone());
        let files = game_files(cat, &entry, path);
        let saves = self.romm_save_sync(system, path);
        Some(Arc::new(RommFetch { progress: Progress::default(), started: AtomicBool::new(false), entry, server, token, saves, data: self.data_dir.clone(), files }))
    }

    /// A RomM game's save sync, when saves sync and the game's save is one pocket-core writes in a place of its own. A
    /// game that shares its file name with another of its system (`frozen::SHARED`: they share a save and states) is
    /// left out: whose save would it be.
    pub(crate) fn romm_save_sync(&mut self, system: &str, path: &Path) -> Option<Arc<SaveSync>> {
        let r = self.romm.get();
        let (Some(account), Some(token), Some(cat)) = (&r.account, &r.token, &r.catalog) else { return None };
        if !romm_saves::enabled(account, &r.book) {
            return None;
        }
        let entry = cat.find(system, path)?;
        let (rom_id, game, server, token, device_id, gate, on) = (entry.id, entry.name.clone(), account.server.clone(), token.clone(), account.device_id.clone(), r.gate.clone(), r.on.clone());
        let files = game_files(cat, entry, path);
        // Only RomM's game itself, where its download goes: another game of the card with the same file name elsewhere
        // (a subfolder, another build) is not RomM's and keeps its own save.
        let dirs = pocket_ui::library::all_systems(&self.es_systems).unwrap_or_default();
        if !dirs.iter().filter(|s| s.id == system).any(|s| entry.path_in(&s.path) == path) {
            return None;
        }
        if self.romm_save_ambiguous(system, path) {
            println!("romm: no save sync for {}: another game of its system has the same name", path.display());
            return None;
        }
        Some(Arc::new(SaveSync {
            rom_id,
            game,
            system: system.to_string(),
            path: path.to_path_buf(),
            gate,
            on,
            files,
            server,
            token,
            device_id,
            data: self.data_dir.clone(),
            before: Default::default(),
        }))
    }

    /// The (system, name) of every game on the card as the RomM save sync tells games apart: the system's own folders
    /// and any folder the library takes for it by name, the file's name without its ending, small letters. Shown and
    /// hidden games, while their file is there.
    fn romm_game_names(&self) -> Vec<(String, String, PathBuf)> {
        let infos = pocket_ui::library::all_systems(&self.es_systems).unwrap_or_default();
        let system_of = |p: &Path| -> Option<String> {
            if let Some(s) = infos.iter().find(|s| p.starts_with(&s.path)) {
                return Some(s.id.clone());
            }
            p.ancestors().skip(1).filter_map(|a| a.file_name()?.to_str()).find_map(|n| romm::system_for(n, "", "", &infos))
        };
        // Shown games are on the card (or RomM's own, where their download will go); hidden ones only while their file is.
        let shown = self.systems.iter().flat_map(|s| s.games.iter().map(|g| g.path.clone()));
        let hidden = self.library.hidden_games().filter(|p| p.exists()).map(Path::to_path_buf);
        let mut seen = std::collections::HashSet::new();
        shown
            .chain(hidden)
            .filter(|p| seen.insert(p.clone()))
            .filter_map(|p| Some((system_of(&p)?, p.file_stem()?.to_str()?.to_lowercase(), p)))
            .collect()
    }

    /// A RomM game the save sync can't tell apart for sure: another game of its system has the same name (in any case
    /// of letters, in any folder, shown or hidden: twins, a translation beside it, several "Disc 1.cue"). Such a game
    /// doesn't sync; its card says so (`romm_card_line`).
    fn romm_save_ambiguous(&self, system: &str, path: &Path) -> bool {
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()).map(str::to_lowercase) else { return true };
        self.romm_game_names().iter().any(|(sys, st, p)| sys == system && *st == stem && p != path)
    }

    /// The game card's quiet RomM line: a RomM game whose saves would sync but can't, for its name.
    pub(crate) fn romm_card_line(&self, system: &str, path: &Path) -> Option<String> {
        let r = self.romm.loaded()?;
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
        }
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
    fn romm_notice(&mut self, line: String) {
        let r = self.romm.get_mut();
        let busy = r.warned_at.is_some_and(|t| t.elapsed() < WARNING_FOR);
        if plain_line(&line) {
            if busy || !r.warnings.is_empty() {
                return;
            }
            self.notice = Some(pocket_ui::notice::Notice::new(line));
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
        self.notice = Some(pocket_ui::notice::Notice::new(line));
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
    pub(crate) fn romm_saves_after_game(&mut self, system: &str, path: &Path) {
        self.romm_saves_no_game();
        if !path.exists() {
            return;
        }
        if let Some(job) = self.romm_save_sync(system, path) {
            let proxy = self.proxy.clone();
            spawn("romm-save-after", move || Self::send_romm(&proxy, job.after()));
        }
        // And every save that waits, of any game: RomM may answer again (they run one after the other).
        self.romm_saves_retry();
    }

    /// Saves that couldn't go up yet go now, one after the other (after the list was read: RomM answers).
    fn romm_saves_retry(&mut self) {
        let mut waiting = self.romm.get().book.to_retry();
        // Games that started and never had their sync after (powered off from the game, Cartridge mode's Quit).
        for id in romm_saves::played_marks(&self.data_dir) {
            if !waiting.contains(&id) {
                waiting.push(id);
            }
        }
        if waiting.is_empty() || self.running.is_some() {
            return;
        }
        let dirs = pocket_ui::library::all_systems(&self.es_systems).unwrap_or_default();
        let jobs: Vec<Arc<SaveSync>> = waiting
            .into_iter()
            .filter_map(|id| {
                let cat = self.romm.get().catalog.clone()?;
                let e = cat.games.iter().find(|e| e.id == id)?;
                // Any of the system's folders (Android: internal storage and the cards).
                let path = dirs.iter().filter(|s| s.id == e.system).map(|s| e.path_in(&s.path)).find(|p| p.exists())?;
                self.romm_save_sync(&e.system, &path)
            })
            .collect();
        if jobs.is_empty() {
            return;
        }
        let proxy = self.proxy.clone();
        spawn("romm-save-retry", move || {
            for job in jobs {
                Self::send_romm(&proxy, job.after());
            }
        });
    }

    /// Tells Pocket Sync which games RomM save sync owns now: every RomM game while it is on, none while it is off.
    pub(crate) fn romm_saves_owned_update(&mut self) {
        let r = self.romm.get();
        let on = r.account.as_ref().is_some_and(|a| romm_saves::enabled(a, &r.book));
        let games: Vec<PathBuf> = match (&r.catalog, on) {
            (Some(cat), true) => {
                let cat = cat.clone();
                let dirs = pocket_ui::library::all_systems(&self.es_systems).unwrap_or_default();
                // A game in a folder: its saves may be beside its start file or, where saves have a folder of their own
                // (the Brick, dArkOS), at `<system>/<start file's name>`: both are RomM's.
                let mut count: std::collections::HashMap<(String, String), usize> = std::collections::HashMap::new();
                for (sys, stem, _) in self.romm_game_names() {
                    *count.entry((sys, stem)).or_insert(0) += 1;
                }
                let mut games = Vec::new();
                for e in &cat.games {
                    // A game RomM save sync leaves alone for its name (another game of its system has it too) stays
                    // Pocket Sync's. The game itself is one of them.
                    let start = e.launch.as_deref().unwrap_or(&e.file);
                    let stem = start.rsplit_once('.').map_or(start, |(s, _)| s).to_lowercase();
                    if count.get(&(e.system.clone(), stem)).is_some_and(|n| *n > 1) {
                        continue;
                    }
                    for s in dirs.iter().filter(|s| s.id == e.system) {
                        games.push(e.path_in(&s.path));
                        // Only where saves have a folder of their own: beside the games, `<system>/<name>` is another game.
                        if let Some(start) = e.launch.as_ref().filter(|_| std::env::var_os("POCKET_CORE_SAVE_DIR").is_some_and(|d| !d.is_empty())) {
                            games.push(s.path.join(start));
                        }
                    }
                }
                games
            }
            _ => Vec::new(),
        };
        self.pocket_sync_set_owned(games);
    }

    /// The Sync saves switch for syncs under way (set at once on a press; the book on the card follows on a thread).
    fn romm_saves_switch(&mut self, on: bool) {
        self.romm.get_mut().on.store(on, Ordering::Release);
    }

    /// The start's download is under way (its bar shows instead of "Loading the game…").
    pub(crate) fn romm_downloading(&self) -> bool {
        self.romm.loaded().and_then(|r| r.fetch.as_ref()).is_some_and(|f| f.started.load(Ordering::Relaxed))
    }

    /// B while it downloads: it stops at the next piece; the start ends with the note, and the part stays for the next one.
    pub(crate) fn romm_press(&mut self, b: Button) -> bool {
        let Some(f) = self.romm.loaded().and_then(|r| r.fetch.as_ref()).filter(|f| b == CANCEL && f.started.load(Ordering::Relaxed)) else { return false };
        println!("romm: download stopped with B");
        f.progress.stop.store(true, Ordering::Relaxed);
        self.request_redraw();
        true
    }

    /// "Getting the game from RomM", the game's name, a bar and how far; B to stop. In the dark plate of Java's load.
    pub(crate) fn paint_romm_fetch(&mut self, c: &mut Canvas, fetch: &RommFetch) {
        const TITLE: &str = "Getting the game from RomM, once";
        let line = fetch.line();
        let tw = self.text.width(Face::Body, 28, TITLE);
        let lw = self.text.width(Face::Body, 24, &line);
        let w = tw.max(lw).max(360).min(c.w - 2 * pocket_ui::kit::PAD);
        let (px, small) = (pocket_ui::type_scale::px(28) as i32, pocket_ui::type_scale::px(24) as i32);
        let h = px + 22 + 12 + 20 + small + 20;
        let x = (c.w - w) / 2;
        let y = pocket_ui::kit::hint_bar_top(c.h) - 24 - h;
        let fraction = fetch.progress.fraction();
        pocket_ui::palette::scoped(0, || {
            c.round_rect(x - 24, y, w + 48, h + 16, 12, 0x161616);
            let mut at = y + 12 + px * 4 / 5;
            self.text.draw(c, Face::Body, 28, x, at, pal().chalk, TITLE);
            at += 22;
            c.round_rect(x, at, w, 12, 6, 0x3a3a3a);
            let filled = (w as f32 * fraction) as i32;
            if filled > 0 {
                c.round_rect(x, at, filled.max(12), 12, 6, pal().chalk);
            }
            at += 12 + 20 + small * 4 / 5;
            let line = self.text.fit(Face::Body, 24, &line, w);
            self.text.draw(c, Face::Body, 24, x, at, pal().dust, &line);
        });
        self.paint_hint_row(c, &[("B", "Stop")]);
    }

    /// Something moves on the page: a thread works, or the pairing waits for its code or the approval.
    pub(crate) fn romm_animating(&self) -> bool {
        self.romm.loaded().and_then(|r| r.page.as_ref()).is_some_and(|p| p.busy.is_some() || matches!(p.view, View::Pairing { .. }))
    }

    /// Where the page's selection stands: a change is what the menu sounds answer.
    pub(crate) fn romm_row(&self) -> Option<(usize, bool, u8)> {
        self.romm.loaded().and_then(|r| r.page.as_ref()).map(|p| (p.sel, p.paired(), match p.view {
            View::List => 0,
            View::Pairing { .. } => 1,
            View::Keyboard(..) => 2,
        }))
    }

    /// `--snapshot romm[:paired|:pairing|:code|:typing|:error|:old|:signedout|:busy|:unpair|:nolist|:empty]` draws the page with
    /// made-up data.
    pub(crate) fn romm_snapshot(&mut self, state: &str) -> bool {
        let Some(rest) = state.strip_prefix("romm") else { return false };
        let mode = rest.trim_start_matches(':');
        // Save sync (`romm_saves`): `saves` its row with the last sync, `savesoff` switched off, `saveswait` two saves that
        // wait, `savesread` a pairing that may only read ("Pair again"), `justpaired` the line right after pairing.
        let account = Account { server: "http://192.0.2.10:8080".into(), user: "sam".into(), device_id: None, saves: mode != "savesread" };
        let summary = Summary { games: 214, systems: 9, skipped: 12, fetched: now_secs().saturating_sub(300), cut: false };
        let paired = matches!(mode, "paired" | "busy" | "unpair" | "signedout" | "nolist" | "empty" | "saves" | "savesoff" | "saveswait" | "savesread" | "justpaired");
        let server = (!mode.is_empty() && mode != "typing").then(|| account.server.clone());
        let summary = match mode {
            "nolist" => None,
            "empty" => Some(Summary { games: 0, systems: 0, skipped: 7, ..summary }),
            _ => paired.then_some(summary),
        };
        let mut page = RommPage::new(paired.then(|| account.clone()), server, summary);
        let (a, b) = (Button::East, Button::South);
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
            "old" => {
                page.sel = 1;
                page.press(a, a, b);
                page.event(Event::Code(Err(Failure::OldServer)));
            }
            "signedout" => page.error = Some(Failure::SignedOut.words()),
            "busy" => page.busy = Some("Reading the list of games"),
            "unpair" => {
                page.sel = 3;
                page.press(a, a, b);
            }
            "saves" | "savesoff" | "saveswait" | "savesread" => {
                page.sel = 2;
                page.saves = romm_page::Saves {
                    on: mode != "savesoff",
                    waiting: if mode == "saveswait" { 2 } else { 0 },
                    synced_at: now_secs().saturating_sub(600),
                };
            }
            "justpaired" => {
                page.sel = 1;
                page.just_paired = true;
            }
            _ => {}
        }
        let r = self.romm.get_mut();
        r.account = paired.then_some(account);
        r.page = Some(page);
        self.settings_page = Some(SettingsPage::Romm);
        true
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
                pocket_ui::setup::hints(c, &mut self.text, &[("A", "Type"), ("B", "Delete"), ("X", "Shift"), ("Y", "Symbols"), ("START", "Done")]);
            }
        }
        self.romm.get_mut().page = Some(page);
    }

    fn paint_romm_list(&mut self, c: &mut Canvas, page: &RommPage) {
        let (pad, font) = (NU_PAD, 34u32);
        self.sheet_header(c, SETTINGS_NAME);
        let a = match page.row() {
            Row::Server => "Change",
            Row::SyncSaves if page.may_sync_saves() => "Change",
            Row::SyncSaves => "Pair",
            _ => "Open",
        };
        let hints = [("B", "Back"), ("A", a)];
        let foot_top = pocket_ui::kit::footer(c, &mut self.text, &mut self.hits, &hints, page.describe(page.row()), 2, pal().text);
        let (top, right) = (pocket_ui::kit::header_bottom(c.h) + 12, c.w - pad);
        let rows = page.rows();
        let row = pocket_ui::type_scale::row(54, font);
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
        self.paint_romm_status(c, page, top + rows.len() as i32 * row + 14, foot_top);
    }

    /// Under the rows: what the Pocket is paired with and how the list looks, or what went wrong, or what this is.
    fn paint_romm_status(&mut self, c: &mut Canvas, page: &RommPage, y0: i32, limit: i32) {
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
        let lower = step - 44 - self.text.cjk_rise(Face::Title, 44, &shown);
        let panel_h = (if short { 96 } else { 104 }) + pocket_ui::type_scale::grow(44) + lower;
        pocket_ui::kit::panel(c, NU_PAD, y0 - 10, c.w - 2 * NU_PAD, panel_h);
        self.text.draw(c, Face::Body, 24, left, y0 + 20, pal().dust, "Status");
        self.text.draw(c, Face::Title, 44, left, y0 + 20 + step, colour, &status);
        let mut y = y0 - 10 + panel_h + if short { 30 } else { 44 };
        let mut lines: Vec<(String, u32)> = Vec::new();
        if let Some(e) = &page.error {
            lines.push((e.clone(), pal().text));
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

/// RomM's files of a game as they lie on the card (start file first), with RomM's size and MD5 of each.
fn game_files(cat: &Catalog, entry: &Entry, path: &Path) -> Vec<romm_saves::GameFile> {
    let md5s = cat.md5s.get(&entry.id).cloned().unwrap_or_default();
    let md5_of = |name: &str| md5s.iter().find(|(n, _)| n == name).map(|(_, h)| h.clone()).or_else(|| (entry.launch.is_none() && md5s.len() == 1).then(|| md5s[0].1.clone()));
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
    l.starts_with("Save sent to RomM") || l.starts_with("Save from RomM") || l.starts_with("Your saves now sync")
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

/// RomM's device flow to its end: the code for the screen, then a question every few seconds until the player approved it
/// on the phone, declined it, the code ran out or B ended it. Blocks: the pairing thread's.
fn pair_by_qr(net: &dyn romm::Net, data: &Path, server: &str, cancel: &AtomicBool, say: &dyn Fn(Event)) -> Result<(Account, String), Failure> {
    let ident = romm::device_identifier(data);
    let p = match romm::device_init(net, server, &ident, &device_name()) {
        Ok(p) => p,
        Err(f) => {
            say(Event::Code(Err(f.clone())));
            return Err(Failure::Stopped);
        }
    };
    say(Event::Code(Ok(p.clone())));
    let until = std::time::Instant::now() + Duration::from_secs(p.expires_in);
    let mut interval = Duration::from_secs(p.interval);
    loop {
        let next = std::time::Instant::now() + interval;
        while std::time::Instant::now() < next {
            if cancel.load(Ordering::Relaxed) {
                return Err(Failure::Stopped);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if std::time::Instant::now() > until {
            return Err(Failure::Expired);
        }
        match romm::device_poll(net, server, &p.device_code) {
            Poll::Waiting => {}
            Poll::SlowDown => interval += Duration::from_secs(5),
            Poll::Approved { token, device_id, saves } => return finish_pairing(net, data, server, token, device_id, saves),
            Poll::Failed(f) => return Err(f),
        }
    }
}

/// A token came: who it is for, then kept on the card (the token readable by its owner only).
/// `saves`: RomM allowed this Pocket to keep its saves there (a QR pairing that got [`romm::SAVE_SCOPES`]).
fn finish_pairing(net: &dyn romm::Net, data: &Path, server: &str, token: String, device_id: Option<String>, saves: bool) -> Result<(Account, String), Failure> {
    // `me.read` may be left out of what was approved: the name is a nicety, not a condition.
    let user = match romm::whoami(net, server, &token) {
        Ok(u) => u,
        Err(Failure::SignedOut) => return Err(Failure::SignedOut),
        Err(_) => String::new(),
    };
    let account = Account { server: server.to_string(), user, device_id, saves };
    // A new pairing starts a new book of saves (the old one's versions may be another server's); saves sync by default.
    pocket_ui::romm_saves::forget(data);
    romm::save_account(data, &account, &token).map_err(|_| Failure::CantWrite)?;
    let _ = std::fs::remove_file(romm::dir(data).join(SERVER_FILE));
    Ok((account, token))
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

