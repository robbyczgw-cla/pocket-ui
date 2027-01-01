//! The web companion: open `http://<pocket>` on a phone or computer on the same Wi-Fi or in the same tailnet to browse the library, edit
//! what the player says about a game, upload games, BIOS files and PortMaster data, and see play time and the battery
//! (docs/user/web-companion.md; protocol, endpoints and threat model: docs/WEB-COMPANION.md).
//!
//! pocket-ui runs as root, so this is built to be small and closed by default:
//!
//! - **Off** until the player switches it on (Settings → Connections → Web companion); then a supervisor thread and three workers
//!   run, all at the lowest CPU and I/O priority. Nothing of it runs on the UI thread: edits reach the App as one
//!   `UserEvent` each and are applied there like a button press (`app_web.rs`).
//! - **Where it listens** ([`net`]): on the Tailscale interface's own addresses (100.64.0.0/10 and
//!   fd7a:115c:a1e0::/48 on an interface called `tailscale…`) and on the Wi-Fi's private IPv4 address (since 0.5), each
//!   with `SO_BINDTODEVICE`, never on `0.0.0.0`; every connection is checked again by address.
//! - **Who gets in** ([`auth`]): the device owner's own tailnet devices, recognised by tailscaled's LocalAPI `whois`
//!   (only on the Tailscale socket), or a browser paired with a six-digit code shown on the Pocket (then an HttpOnly, SameSite=Strict cookie). Every
//!   write needs a CSRF token in a header; requests whose Host is not one of the Pocket's names are refused (DNS
//!   rebinding).
//! - **What it touches** ([`files`]): uploads only into a system's ROM folder, `roms/bios` and the PortMaster drop
//!   folders, with sanitised names, a size limit, a check of free space, a temporary file and a rename that never
//!   replaces an existing file unless the player said so. The App installs and backs up custom covers by game ID.
//!   The diagnostics ZIP carries only recognised event names from the log. No shell; `grim` takes the screenshot.
//! - **What it costs**: no work while no browser is connected (the supervisor wakes every 30 s to see whether the
//!   Tailscale address changed, one `getifaddrs`); while a game runs, everything except the status, the session and
//!   the screenshot (rate-limited) answers "playing", and an upload under way waits until the game ends.

pub mod accounts;
pub mod api;
pub mod assets;
pub mod auth;
mod cover_edit;
pub mod customize;
mod diagnostics;
pub mod files;
pub mod http;
pub mod lens;
pub mod media;
pub mod migration_bundle;
pub mod net;
pub mod patches;
pub mod pockets;
pub mod saves;
pub mod server;
pub mod table;
pub mod texts;
pub mod transfer;
pub mod updates;
pub mod zip;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize};

/// The port it listens on: 80 on a handheld's own system (`http://192.168.1.42`, no port to type). Android lets an app
/// open no port below 1024, so there it is 8080 (`http://192.168.1.42:8080`, the address the page and its QR code show).
pub const PORT: u16 = port_for(cfg!(target_os = "android"));

/// [`PORT`] for a platform: 8080 on Android, 80 elsewhere (the Settings page's words in Android's profile on a computer).
pub const fn port_for(android: bool) -> u16 {
    if android {
        8080
    } else {
        80
    }
}

/// The player's choices, in `web.json` in the data directory. Paired browsers are kept apart, in `web/` (`auth`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// The web companion runs (off by default).
    pub enabled: bool,
    /// The owner's own tailnet devices get in without pairing (Tailscale's `whois`).
    pub trust_tailnet: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs { enabled: false, trust_tailnet: true }
    }
}

const PREFS_FILE: &str = "web.json";

impl Prefs {
    pub fn load(data_dir: &Path) -> Prefs {
        crate::fsutil::read_json_or_backup(&data_dir.join(PREFS_FILE)).unwrap_or_default()
    }

    /// False when the card refused the write.
    pub fn save(&self, data_dir: &Path) -> bool {
        match crate::fsutil::write_json(&data_dir.join(PREFS_FILE), self) {
            Ok(()) => true,
            Err(e) => {
                eprintln!("web: can't save {PREFS_FILE}: {e}");
                false
            }
        }
    }
}

/// The game on screen, for "Now playing".
#[derive(Clone, Debug, PartialEq)]
pub struct NowPlaying {
    pub system: String,
    pub name: String,
    pub path: PathBuf,
    /// Unix seconds.
    pub since: u64,
}

/// A change the browser asks for. The App applies it on its own thread, with the same functions a button press uses
/// (`app_web.rs`), so the shelf and the files never disagree.
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    Favorite { system: String, name: String, path: PathBuf, on: bool },
    Status { path: PathBuf, status: crate::library_meta::Status },
    Note { path: PathBuf, note: String },
    /// The player's rating, 1 to 5; 0 takes it away.
    Rating { path: PathBuf, rating: u8 },
    /// Replace a game's box art, or reset it to automatic when png is None.
    Cover { system: String, rom: PathBuf, png: Option<Vec<u8>> },
    /// Smart shelves are addressed by their place and their name, so a shelf that moved meanwhile is not the one changed.
    RenameShelf { index: usize, was: String, name: String },
    DeleteShelf { index: usize, was: String },
    /// Curator's Versions: `path` is the version of `work` that lists show and start.
    Preferred { work: String, path: PathBuf },
    /// Games were uploaded: the library as the server just read it (on its own thread), for the App to take over at
    /// a quiet moment.
    LibraryChanged(Systems),
    // --- Photo album, screenshots, and updates (web07-album-update) ---
    /// Delete one album photo (verified against the game's album.tsv on the App thread).
    DeleteAlbumPhoto { system: String, rom: PathBuf, file: String },
    /// Delete one game or shelf screenshot (verified with `screenshot::find` on the App thread).
    DeleteScreenshot { system: String, game: String, at: String },
    /// "Delete from the card" from the game's page: the game's files, its pictures and gamelist entry, and with
    /// `with_saves` its saves and states (`game_files`, as the card does it; never while a game runs, never in Kids mode).
    DeleteGame { system: String, path: PathBuf, with_saves: bool },
    /// Check the signed update channel (never while a game runs).
    CheckUpdate,
    /// Install the offered signed release `version` (never while a game runs).
    InstallUpdate { version: String },
    /// A custom theme was uploaded or deleted in `<data>/themes/` (`web::customize`).
    ThemeChanged { slug: Option<String>, activate: bool },
    /// A community bezel was uploaded or deleted in `<data>/frames/` (`web::customize`).
    FramesChanged,
    /// An account verified by a worker, committed only when the App takes the edit.
    Account(Box<accounts::Change>),
    /// The Lens builder saves a smart shelf, or asks what became of a save (`web::lens`).
    Lens(lens::Ask),
    /// A migration bundle finished restoring saves and allowlisted data files: reload live state.
    MigrationBundleRestored,
}

/// The game list as `library::load` reads it, passed along whole.
#[derive(Clone)]
pub struct Systems(pub Arc<Vec<crate::library::System>>);

impl std::fmt::Debug for Systems {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Systems({} systems)", self.0.len())
    }
}

impl PartialEq for Systems {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// Where edits go: the App installs a function that sends them to its event loop, with the way back for the answer.
pub type EditSink = Box<dyn Fn(Edit, EditReply) -> bool + Send + Sync>;

/// How long a browser's request waits for the App to take its edit (a game starting can keep the loop busy).
pub const EDIT_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

const EDIT_WAITING: u8 = 0;
const EDIT_TAKEN: u8 = 1;
const EDIT_EXPIRED: u8 = 2;

/// The answer's way back for one edit, and who got to it first: the App taking it ([`EditReply::claim`], right
/// before it changes anything) or the request giving up after [`EDIT_WAIT`]. Exactly one of them wins, so an edit
/// the browser was told failed is never applied afterwards, and an edit the App began is always answered.
pub struct EditReply {
    tx: std::sync::mpsc::Sender<Result<(), String>>,
    state: Arc<std::sync::atomic::AtomicU8>,
}

impl std::fmt::Debug for EditReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "EditReply({})", self.state.load(Ordering::Acquire))
    }
}

impl EditReply {
    /// A way back and the end the waiting request keeps.
    pub fn new() -> (EditReply, EditWait) {
        let (tx, rx) = std::sync::mpsc::channel();
        let state = Arc::new(std::sync::atomic::AtomicU8::new(EDIT_WAITING));
        (EditReply { tx, state: state.clone() }, EditWait { rx, state })
    }

    /// The App takes the edit before it changes anything: false when the request already gave up (the browser was
    /// told it failed), and then nothing may be changed.
    pub fn claim(&self) -> bool {
        self.state.compare_exchange(EDIT_WAITING, EDIT_TAKEN, Ordering::AcqRel, Ordering::Acquire).is_ok()
    }

    /// The answer; an error when nobody waits for it any more.
    pub fn send(&self, result: Result<(), String>) -> Result<(), std::sync::mpsc::SendError<Result<(), String>>> {
        self.tx.send(result)
    }
}

/// The waiting request's end of an [`EditReply`].
pub struct EditWait {
    rx: std::sync::mpsc::Receiver<Result<(), String>>,
    state: Arc<std::sync::atomic::AtomicU8>,
}

impl EditWait {
    /// The App's answer, waiting at most `limit` for the App to take the edit. Gives up only while the edit is still
    /// waiting; once the App took it, the answer always comes (the edit is applied, so the browser hears so).
    pub fn answer(self, limit: std::time::Duration) -> Result<(), String> {
        let busy = || Err("The Pocket did not answer. Try again in a moment.".to_string());
        match self.rx.recv_timeout(limit) {
            Ok(r) => r,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => busy(),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if self.state.compare_exchange(EDIT_WAITING, EDIT_EXPIRED, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                    return busy();
                }
                // Taken by the App while the time ran out: it is being applied, its answer is the truth.
                self.rx.recv().unwrap_or_else(|_| busy())
            }
        }
    }
}

/// News for Settings → Connections → Web companion (a browser paired, the server stopped).
pub type NoticeSink = Box<dyn Fn() + Send + Sync>;

/// What the App and the server share. Everything is behind a lock or an atomic; the App only stores into it.
pub struct Shared {
    transfers: Mutex<transfer::Session>,
    pub data_dir: PathBuf,
    pub es_systems: PathBuf,
    /// A game is running: the server pauses everything but the smallest requests.
    pub game_running: AtomicBool,
    /// Counts the games started while the server runs: a save sent in pieces that saw one start between two of its
    /// pieces is not put in place (`saves::end_pieces`), as a game that starts during a whole upload ends it.
    pub games_started: AtomicU64,
    pub now_playing: Mutex<Option<NowPlaying>>,
    pub prefs: Mutex<Prefs>,
    /// The code shown on the Pocket while "Pair a browser" is open.
    pub pairing: Mutex<Option<auth::Pairing>>,
    pub sessions: Mutex<auth::Sessions>,
    pub edits: Mutex<Option<EditSink>>,
    pub notice: Mutex<Option<NoticeSink>>,
    /// Curator's index and the smart shelves, as the App last had them. Only the UI thread writes it (`lens::Desk`).
    pub curator: Mutex<lens::CuratorShare>,
    pub(crate) lens_turns: lens::Turns,
    /// The addresses the server listens on now ("100.101.102.103"), for the Settings page.
    pub listening: Mutex<Vec<std::net::SocketAddr>>,
    /// Of `listening`, the Wi-Fi's addresses ("192.168.1.42"): shown first on the Settings page and in the QR code.
    pub lan: Mutex<Vec<std::net::SocketAddr>>,
    /// The Pocket's mDNS name on the Wi-Fi ("sm8250.local") while it listens there and avahi-daemon runs.
    pub lan_name: Mutex<Option<String>>,
    /// Why it does not listen although Tailscale is up (port 80 taken), for the Settings page; None when it listens.
    pub problem: Mutex<Option<String>>,
    /// The Pocket's name in the tailnet ("pocket"), once tailscaled said it.
    pub tailnet_name: Mutex<Option<String>>,
    /// Requests answered, for the page's "last used".
    pub requests: AtomicU64,
    /// The Pocket shows something private (any Settings page, the first-start steps): no screenshot is taken.
    pub screen_private: AtomicBool,
    /// Odd while enabled. Each toggle invalidates checks already in flight, even across a quick Off and On.
    screenscraper_epoch: AtomicU64,
    /// At most one service sign-in can occupy a worker. Sign-out never waits for it.
    account_check: Mutex<()>,
    /// Counts changes of "Your Tailscale devices": the server forgets what tailscaled said about each peer.
    pub trust_epoch: AtomicU64,
    /// Counts games hidden, shown again or deleted on the Pocket: the server reads its game list again at the next request.
    pub library_epoch: AtomicU64,
    /// Software update state published by the App (`updates::UpdateSnapshot`).
    pub update: Mutex<updates::UpdateSnapshot>,
    /// Serializes `POST /api/migration/bundle` so at most one migration restore runs at a time.
    pub(crate) migration_restore_lock: Mutex<()>,
}

impl Shared {
    pub fn new(data_dir: PathBuf, es_systems: PathBuf, prefs: Prefs) -> Arc<Shared> {
        let sessions = auth::Sessions::load(&data_dir);
        Arc::new(Shared {
            transfers: Mutex::default(),
            data_dir,
            es_systems,
            game_running: AtomicBool::new(false),
            games_started: AtomicU64::new(0),
            now_playing: Mutex::new(None),
            prefs: Mutex::new(prefs),
            pairing: Mutex::new(None),
            sessions: Mutex::new(sessions),
            edits: Mutex::new(None),
            notice: Mutex::new(None),
            curator: Mutex::default(),
            lens_turns: lens::Turns::default(),
            listening: Mutex::new(Vec::new()),
            lan: Mutex::new(Vec::new()),
            lan_name: Mutex::new(None),
            problem: Mutex::new(None),
            tailnet_name: Mutex::new(None),
            requests: AtomicU64::new(0),
            screen_private: AtomicBool::new(false),
            screenscraper_epoch: AtomicU64::new(0),
            account_check: Mutex::new(()),
            trust_epoch: AtomicU64::new(0),
            library_epoch: AtomicU64::new(0),
            update: Mutex::new(updates::UpdateSnapshot::initial()),
            migration_restore_lock: Mutex::new(()),
        })
    }

    pub fn prefs(&self) -> Prefs {
        *self.prefs.lock().unwrap()
    }

    /// Only the App changes this, at server start and when it applies Settings.
    pub fn set_screenscraper_enabled(&self, on: bool) {
        if self.screenscraper_permission().is_some() != on {
            self.screenscraper_epoch.fetch_add(1, Ordering::SeqCst);
        }
    }

    pub fn screenscraper_permission(&self) -> Option<u64> {
        let epoch = self.screenscraper_epoch.load(Ordering::SeqCst);
        (epoch % 2 == 1).then_some(epoch)
    }

    pub fn playing(&self) -> bool {
        self.game_running.load(Ordering::Relaxed)
    }

    /// Hands an edit to the App and waits for its answer ([`EDIT_WAIT`]: a game starting can keep it busy). An edit
    /// the App had not taken by then is never applied later ([`EditReply`]).
    pub fn edit(&self, e: Edit) -> Result<(), String> {
        self.edit_within(e, EDIT_WAIT)
    }

    /// [`Shared::edit`] with the wait given (tests).
    pub fn edit_within(&self, e: Edit, limit: std::time::Duration) -> Result<(), String> {
        let (reply, wait) = EditReply::new();
        let sent = match self.edits.lock().unwrap().as_ref() {
            Some(sink) => sink(e, reply),
            None => false,
        };
        if !sent {
            return Err("The Pocket is busy. Try again in a moment.".into());
        }
        wait.answer(limit)
    }

    /// "Your Tailscale devices" changed: who was let in by Tailscale is asked again at the next request.
    pub fn trust_changed(&self) {
        self.trust_epoch.fetch_add(1, Ordering::Relaxed);
    }

    /// A game was hidden, shown again or deleted on the Pocket: the game list is read again at the next request.
    pub fn library_changed(&self) {
        self.library_epoch.fetch_add(1, Ordering::Relaxed);
    }

    /// Tells the Settings page that something changed.
    pub fn notify(&self) {
        if let Some(n) = self.notice.lock().unwrap().as_ref() {
            n();
        }
    }
}

/// What another feature can show on the Stats page: play history and insights (feat/play-history). It registers a
/// function at start; the companion calls it for `GET /api/stats` and puts what it returns under `"history"`. Without
/// it, the page shows the totals of `library.json`.
pub type HistorySource = fn(data_dir: &Path) -> Option<serde_json::Value>;

static HISTORY: OnceLock<HistorySource> = OnceLock::new();

/// Registers the play history's read function (once; later calls are ignored).
pub fn set_history_source(f: HistorySource) {
    let _ = HISTORY.set(f);
}

pub(crate) fn history_source() -> Option<HistorySource> {
    HISTORY.get().copied()
}

/// Lowers the calling thread to the lowest CPU priority and the idle I/O class: the companion only gets what games and
/// menus leave over.
pub fn lower_priority() {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    // SAFETY: setpriority and ioprio_set on this thread's own id only change its scheduling.
    unsafe {
        let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS, tid, 19);
        // IOPRIO_WHO_PROCESS = 1, IOPRIO_CLASS_IDLE = 3 (shifted by IOPRIO_CLASS_SHIFT 13).
        libc::syscall(libc::SYS_ioprio_set, 1, tid as libc::c_long, (3 << 13) as libc::c_long);
    }
}

/// `n` random bytes from the kernel.
pub(crate) fn random_bytes<const N: usize>() -> std::io::Result<[u8; N]> {
    use std::io::Read;
    let mut b = [0u8; N];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(b)
}

/// Lower-case hex.
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod saves_tests;
#[cfg(test)]
mod pieces_tests;
