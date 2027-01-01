//! pocket-core's RetroAchievements session for the running game: one rc_client and two threads.
//!
//! - The **game thread** (pocket-core's loop) calls [`Session::frame`] after every emulated frame (rcheevos reads the
//!   game's memory and checks the achievements there, well under a millisecond), [`Session::idle`] while paused or
//!   rewinding, [`Session::reset`] after a state was loaded, and takes the [`Notice`]s (unlocks for the HUD). It never
//!   waits for anything here: no network, no file, no hashing.
//! - **"achievements"** starts the session: hashes the ROM, signs in with the saved token and loads the game's set
//!   (rc_client's asynchronous calls), sends unlocks earlier sessions left (`offline::Pending`), fetches badges and
//!   writes the files pocket-ui reads (`snapshot`), at most once a second.
//! - **"achievements-net"** carries rc_client's requests one at a time through `offline::exchange` (curl with timeouts;
//!   the kept copy when offline) and hands the answers back to rc_client on that thread (rc_client locks itself).
//!
//! Without network nothing waits: the game runs from the first frame, achievements join when rc_client is ready.

use std::ffi::{c_char, c_int, c_void, CString};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::account::Account;
use super::ffi::{self, RawAchievement, RcClient, ServerCallback};
use super::http::{Request, Transport};
use super::offline::{self, Pending, Saved};
use super::snapshot::{Entry, Snapshot, State, Summary};
use crate::image::Image;
use crate::libretro::AchievementMemory;
use crate::save_trouble::Trouble;

/// What the session needs to know about the game.
pub struct Config {
    pub data_dir: PathBuf,
    pub account: Account,
    pub system: String,
    /// The ROM as pocket-ui passed it (a zip stays a zip).
    pub rom: PathBuf,
    pub console: u32,
    /// The core's `library_name`, for rcheevos' list of cores that can't be trusted with a console.
    pub core_name: String,
    /// Where the pause menu's list goes (`snapshot::SNAPSHOT_FILE`).
    pub snapshot: PathBuf,
    /// rc_client's log at verbose level (POCKET_CORE_TRACE).
    pub verbose: bool,
    /// Android: the game's identity. When every achievement of the game is unlocked, a mark for the launcher is left
    /// (`mastery`), which turns it into the golden sticker. None on Linux.
    pub mastery_key: Option<String>,
    /// Hardcore from the start (`super::hardcore`): rc_client sends the unlocks as hardcore, and the host keeps to its
    /// rules while [`Session::hardcore`] says so. [`Session::set_hardcore`] changes it during the game.
    pub hardcore: bool,
}

/// News for the game thread.
pub enum Notice {
    /// An achievement was just earned.
    Unlocked { id: u32, title: String, points: u32, badge: String },
    /// A badge for an unlock: its picture, or None when it couldn't be had.
    Badge { name: String, image: Option<Image> },
    /// The game's set is loaded (`unlocked` of `total`).
    Ready { unlocked: u32, total: u32 },
    /// Every achievement of the game is unlocked.
    Completed { title: String },
    /// The saved token was refused: the account needs a new sign-in.
    SignInAgain,
    /// An unlock that waits for the server couldn't be written to the card, and why. The session tries again until the game
    /// ends; until one of those tries works, or the server has the unlock, it would be lost with the game.
    Unsaved(Trouble),
}

impl std::fmt::Debug for Notice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Notice::Unlocked { id, title, points, badge } => write!(f, "Unlocked({id}, {title:?}, {points}, {badge:?})"),
            Notice::Badge { name, image } => write!(f, "Badge({name:?}, {})", image.as_ref().map_or("none".into(), |i| format!("{}x{}", i.w, i.h))),
            Notice::Ready { unlocked, total } => write!(f, "Ready({unlocked} of {total})"),
            Notice::Completed { title } => write!(f, "Completed({title:?})"),
            Notice::SignInAgain => f.write_str("SignInAgain"),
            Notice::Unsaved(why) => write!(f, "Unsaved({why:?})"),
        }
    }
}

/// One request of rc_client on its way.
struct Job {
    req: Request,
    callback: ServerCallback,
    data: usize,
}

enum Work {
    /// Something changed: the files are written within a second.
    Dirty,
    /// The pause menu opened: write the files now.
    Flush,
    /// The game's memory can be read: the set may be loaded (rc_client checks every address once at load).
    MemoryReady,
    /// Signed in: unlocks of earlier sessions can go.
    SendPending,
    /// The unlocks to send are not on the card as they should be: written again in a while ([`KEEP_AGAIN`]).
    KeepAgain,
    Badge {
        name: String,
        url: String,
    },
    Stop,
}

/// The snapshot's message when the game's file couldn't be read to identify it (`achievements_page::menu_rows`).
pub const UNREADABLE: &str = "Couldn't read the game to identify it";
/// The same for a CHD disc, which pocket-ui has no reader for.
pub const CHD_UNREADABLE: &str = "A CHD disc can't be identified. A CUE/BIN, ISO or M3U copy of it can";

/// How long after a refused write of the unlocks to send the next try comes. Not on the game's thread, so it costs no frame.
const KEEP_AGAIN: Duration = if cfg!(test) { Duration::from_millis(100) } else { Duration::from_secs(10) };

/// How far the session got, for the snapshot.
struct Status {
    state: State,
    message: String,
    hash: String,
}

/// Everything the threads and rc_client's callbacks share. rc_client's userdata points at it.
struct Shared {
    config: Config,
    transport: Box<dyn Transport>,
    client: AtomicPtr<RcClient>,
    notices: Mutex<Vec<Notice>>,
    jobs: Mutex<Option<Sender<Job>>>,
    work: Mutex<Option<Sender<Work>>>,
    /// Requests handed to the network thread and not answered yet.
    outstanding: AtomicUsize,
    pending: Mutex<Pending>,
    /// The unlocks earlier sessions left: this session sends them once signed in (rc_client sends only its own).
    earlier: Vec<offline::Unlock>,
    /// The last write of `pending` left something to do ([`Shared::keep`]).
    keep_again: AtomicBool,
    status: Mutex<Status>,
    closing: AtomicBool,
}

impl Shared {
    fn client(&self) -> *mut RcClient {
        self.client.load(Ordering::Acquire)
    }

    fn send(&self, w: Work) {
        if let Some(tx) = self.work.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let _ = tx.send(w);
        }
    }

    fn notice(&self, n: Notice) {
        self.notices.lock().unwrap_or_else(|e| e.into_inner()).push(n);
    }

    fn set_state(&self, state: State, message: &str) {
        let mut s = self.status.lock().unwrap_or_else(|e| e.into_inner());
        s.state = state;
        s.message = message.to_string();
    }

    /// Writes the unlocks to send as `change` leaves them. What the card refuses is tried again by the worker and at the end of
    /// the session. The player hears of an unlock that isn't on the card once: when `change` says it is a new one, not each time
    /// rc_client sends it again.
    fn keep(&self, change: impl FnOnce(&mut Pending) -> bool) {
        let mut p = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let new = change(&mut p);
        let saved = p.save_joined(&self.config.data_dir);
        self.keep_again.store(saved != Saved::Done, Ordering::Release);
        drop(p);
        match saved {
            Saved::Done => return,
            Saved::Unsaved(why) if new => self.notice(Notice::Unsaved(why)),
            _ => {}
        }
        self.send(Work::KeepAgain);
    }

    /// The last try at the end of the session, if there is something left to do.
    fn keep_at_the_end(&self) {
        if self.keep_again.swap(false, Ordering::AcqRel) {
            let saved = self.pending.lock().unwrap_or_else(|e| e.into_inner()).save_joined(&self.config.data_dir);
            if let Saved::Unsaved(why) = saved {
                eprintln!("achievements: unlocks the server doesn't have could not be kept ({why:?})");
            }
        }
    }

    fn state(&self) -> State {
        self.status.lock().unwrap_or_else(|e| e.into_inner()).state
    }
}

/// A raw pointer that may cross threads: rc_client is built for that (it locks its own state).
#[derive(Clone, Copy)]
struct Ptr(*mut RcClient);
unsafe impl Send for Ptr {}

unsafe extern "C" fn on_server_call(
    userdata: *mut c_void,
    url: *const c_char,
    post: *const c_char,
    ctype: *const c_char,
    callback: ServerCallback,
    data: *mut c_void,
) {
    let shared = &*(userdata as *const Shared);
    let req = Request {
        url: ffi::text(url),
        post_data: (!post.is_null()).then(|| ffi::text(post)),
        content_type: (!ctype.is_null()).then(|| ffi::text(ctype)),
    };
    let jobs = shared.jobs.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(tx) = jobs.as_ref() {
        shared.outstanding.fetch_add(1, Ordering::AcqRel);
        if tx
            .send(Job {
                req,
                callback,
                data: data as usize,
            })
            .is_err()
        {
            shared.outstanding.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

fn copy(a: &RawAchievement) -> Entry {
    Entry {
        id: a.id,
        title: ffi::text(a.title),
        description: ffi::text(a.description),
        points: a.points,
        unlocked: a.unlocked != 0,
        progress: ffi::text(a.measured_progress),
        percent: a.measured_percent,
        unsupported: a.bucket == ffi::BUCKET_UNSUPPORTED,
    }
}

unsafe extern "C" fn on_event(userdata: *mut c_void, kind: u32, result: c_int, a: *const RawAchievement, message: *const c_char) {
    let shared = &*(userdata as *const Shared);
    let message = ffi::text(message);
    match kind {
        ffi::LOGIN_DONE => {
            if result == ffi::RC_OK {
                shared.send(Work::SendPending);
            } else {
                eprintln!("achievements: sign-in failed ({result}): {message}");
                if matches!(result, ffi::RC_INVALID_CREDENTIALS | ffi::RC_EXPIRED_TOKEN | ffi::RC_ACCESS_DENIED) {
                    shared.set_state(State::SignedOut, &message);
                    shared.notice(Notice::SignInAgain);
                } else {
                    shared.set_state(State::Offline, &message);
                }
                shared.send(Work::Dirty);
            }
        }
        ffi::LOAD_DONE => {
            if result == ffi::RC_OK {
                shared.set_state(State::Ready, "");
                let mut s = [0u32; 5];
                ffi::pocket_rc_summary(shared.client(), s.as_mut_ptr());
                println!("achievements: {} of {} unlocked ({} of {} points)", s[1], s[0], s[3], s[2]);
                shared.notice(Notice::Ready { unlocked: s[1], total: s[0] });
            } else if matches!(shared.state(), State::SignedOut | State::Offline) {
                // The sign-in said why already.
            } else if result == ffi::RC_NO_GAME_LOADED {
                println!("achievements: {message}");
                shared.set_state(State::NoSet, &message);
            } else if result == ffi::RC_NO_RESPONSE {
                shared.set_state(State::Offline, &message);
            } else {
                eprintln!("achievements: the game's set didn't load ({result}): {message}");
                shared.set_state(State::Failed, &message);
            }
            shared.send(Work::Dirty);
        }
        // The server's note to the player (`ffi::WARNING_ID`): no card, no sound, no badge.
        ffi::EVENT_ACHIEVEMENT_TRIGGERED if !a.is_null() && (*a).id >= ffi::WARNING_ID => {
            println!("achievements: the server says: {}", ffi::text((*a).title));
        }
        ffi::EVENT_ACHIEVEMENT_TRIGGERED if !a.is_null() => {
            let a = &*a;
            let e = copy(a);
            println!("achievements: unlocked {} \"{}\" ({} points)", e.id, e.title, e.points);
            let badge = ffi::text(a.badge_name);
            shared.notice(Notice::Unlocked {
                id: e.id,
                title: e.title,
                points: e.points,
                badge: badge.clone(),
            });
            shared.send(Work::Badge {
                name: badge,
                url: ffi::text(a.badge_url),
            });
            shared.send(Work::Dirty);
        }
        ffi::EVENT_PROGRESS_SHOW | ffi::EVENT_PROGRESS_UPDATE => shared.send(Work::Dirty),
        ffi::EVENT_GAME_COMPLETED => {
            let (mut title, mut hash, mut badge) = (std::ptr::null(), std::ptr::null(), std::ptr::null());
            ffi::pocket_rc_game(shared.client(), &mut title, &mut hash, &mut badge);
            shared.notice(Notice::Completed { title: ffi::text(title) });
        }
        ffi::EVENT_SERVER_ERROR => eprintln!("achievements: the server refused something ({result}): {message}"),
        ffi::EVENT_DISCONNECTED => println!("achievements: offline, unlocks wait for the network"),
        ffi::EVENT_RECONNECTED => println!("achievements: online again, unlocks sent"),
        _ => {}
    }
}

unsafe extern "C" fn on_log(_userdata: *mut c_void, message: *const c_char) {
    eprintln!("[rcheevos] {}", ffi::text(message));
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The network thread: one request after the other, answers back to rc_client.
fn net_loop(shared: Arc<Shared>, jobs: Receiver<Job>) {
    for job in jobs {
        let post = job.req.post_data.clone().unwrap_or_default();
        let award = (offline::param(&post, "r") == Some("awardachievement"))
            .then(|| offline::param(&post, "a").and_then(|a| a.parse::<u32>().ok()))
            .flatten();
        let hash = offline::param(&post, "m").unwrap_or_default().to_string();
        let hardcore = offline::param(&post, "h") == Some("1");
        // An unlock is written down before it is sent: a crash or the end of the game can't lose it, unless the card refuses
        // it (`Notice::Unsaved`).
        if let Some(id) = award {
            shared.keep(|p| p.add(id, &hash, now_secs(), hardcore));
        }
        let pending = shared.pending.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let resp = offline::exchange(shared.transport.as_ref(), &shared.config.data_dir, &shared.config.account, &pending, &job.req);
        // Any other answer leaves it waiting: rc_client may give it up, a later session sends it again.
        if let Some(id) = award.filter(|&id| super::api::confirms(&resp, id)) {
            shared.keep(|p| {
                p.answered(id, hardcore);
                false
            });
            shared.send(Work::Dirty);
        }
        unsafe {
            ffi::pocket_rc_respond(
                job.callback,
                job.data as *mut c_void,
                resp.body.as_ptr() as *const c_char,
                resp.body.len(),
                resp.status,
            );
        }
        shared.outstanding.fetch_sub(1, Ordering::AcqRel);
    }
}

unsafe extern "C" fn collect(ud: *mut c_void, a: *const RawAchievement) {
    // The server's warning entry is no achievement (`ffi::WARNING_ID`): not in the pause menu's list.
    if (*a).id < ffi::WARNING_ID {
        (*(ud as *mut Vec<Entry>)).push(copy(&*a));
    }
}

/// The running game as rc_client sees it now.
fn snapshot_of(shared: &Shared) -> Snapshot {
    let client = shared.client();
    let status = shared.status.lock().unwrap_or_else(|e| e.into_inner());
    let mut snap = Snapshot {
        rom: shared.config.rom.to_string_lossy().into_owned(),
        state: status.state,
        message: status.message.clone(),
        user: shared.config.account.shown_name().to_string(),
        hardcore: hardcore_applies(client, status.state),
        waiting: shared.pending.lock().unwrap_or_else(|e| e.into_inner()).ids_for(&status.hash).len() as u32,
        ..Default::default()
    };
    drop(status);
    if snap.state == State::Ready {
        unsafe {
            let (mut title, mut hash, mut badge) = (std::ptr::null(), std::ptr::null(), std::ptr::null());
            snap.game_id = ffi::pocket_rc_game(client, &mut title, &mut hash, &mut badge);
            snap.game = ffi::text(title);
            let name = ffi::text(ffi::pocket_rc_display_name(client));
            if !name.is_empty() {
                snap.user = name;
            }
            let mut s = [0u32; 5];
            ffi::pocket_rc_summary(client, s.as_mut_ptr());
            (snap.total, snap.unlocked, snap.points, snap.points_unlocked) = (s[0], s[1], s[2], s[3]);
            ffi::pocket_rc_list(client, collect, &mut snap.achievements as *mut Vec<Entry> as *mut c_void);
        }
    }
    snap
}

/// Whether Hardcore's rules hold now: rc_client is in Hardcore and the game's achievements are loading or running. A
/// game RetroAchievements doesn't know, or one whose achievements couldn't load (offline the first time, the sign-in
/// refused, a CHD), has none to protect: the player gets states, rewind and cheats back, as in RetroArch.
fn hardcore_applies(client: *mut RcClient, state: State) -> bool {
    !client.is_null() && matches!(state, State::Loading | State::Ready) && unsafe { ffi::rc_client_get_hardcore_enabled(client) } != 0
}

/// Writes the pause menu's snapshot and the game's tally.
fn write_files(shared: &Shared) {
    let snap = snapshot_of(shared);
    snap.write(&shared.config.snapshot);
    let hash = shared.status.lock().unwrap_or_else(|e| e.into_inner()).hash.clone();
    let tally = match snap.state {
        State::Ready => Some(Summary {
            game_id: snap.game_id,
            title: snap.game.clone(),
            hash,
            total: snap.total,
            unlocked: snap.unlocked,
            updated: now_secs(),
        }),
        State::NoSet => Some(Summary {
            game_id: 0,
            hash,
            updated: now_secs(),
            ..Default::default()
        }),
        _ => None,
    };
    if let Some(t) = tally {
        if let (Some(key), true) = (&shared.config.mastery_key, t.total > 0 && t.unlocked >= t.total) {
            super::mastery::mark(&shared.config.data_dir, key, &t.title);
        }
        t.save(&shared.config.data_dir, &shared.config.system, &shared.config.rom);
    }
}

/// A badge from the cache, else from the server into the cache; as a 64x64 picture.
fn badge(shared: &Shared, name: &str, url: &str) -> Option<Image> {
    let safe: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    if safe.is_empty() {
        return None;
    }
    let path = super::dir(&shared.config.data_dir).join("badges").join(format!("{safe}.png"));
    if !path.exists() && (url.is_empty() || !shared.transport.download(url, &path)) {
        return None;
    }
    let img = crate::image::load_png(&path)?;
    Some(if (img.w, img.h) == (64, 64) { img } else { img.resized(64, 64) })
}

/// Sends unlocks earlier sessions couldn't (with the time they happened). This session's own are rc_client's to
/// send; it retries them itself.
fn send_pending(shared: &Shared) {
    for u in &shared.earlier {
        if shared.closing.load(Ordering::Acquire) {
            return;
        }
        if !shared.pending.lock().unwrap_or_else(|e| e.into_inner()).unlocks.contains(u) {
            continue;
        }
        let ago = now_secs().saturating_sub(u.when).min(u32::MAX as u64) as u32;
        match super::api::award(shared.transport.as_ref(), &shared.config.account, u.id, &u.hash, ago, u.hardcore) {
            super::api::Award::Later => break,
            // Kept, and no reason to hold the others back.
            super::api::Award::Refused(why) => eprintln!("achievements: unlock {} refused: {why}", u.id),
            super::api::Award::Done => {
                println!("achievements: sent unlock {} from an earlier session", u.id);
                shared.keep(|p| {
                    p.answered(u.id, u.hardcore);
                    false
                });
            }
        }
    }
}

/// The "achievements" thread: start-up, then files, badges and late unlocks.
fn work_loop(shared: Arc<Shared>, client: Ptr, rx: Receiver<Work>) {
    let cfg = &shared.config;
    let started = Instant::now();
    let patches = crate::softpatch::active_patches_for_launch(&cfg.data_dir, &cfg.rom);
    let hash = super::hash_rom_with_patches(cfg.console, &cfg.rom, &patches);
    match &hash {
        Some(h) => {
            println!("achievements: {} hashed in {} ms: {h}", cfg.rom.display(), started.elapsed().as_millis());
            shared.status.lock().unwrap_or_else(|e| e.into_inner()).hash = h.clone();
        }
        None => {
            eprintln!("achievements: couldn't hash {}", cfg.rom.display());
            if super::is_chd(&cfg.rom) {
                // No CHD reader in pocket-ui (rcheevos has none of its own): said as it is, the game plays on.
                shared.set_state(State::Failed, CHD_UNREADABLE);
            } else {
                shared.set_state(State::Failed, UNREADABLE);
            }
        }
    }
    write_files(&shared);
    if hash.is_some() && !shared.closing.load(Ordering::Acquire) {
        let (u, t) = (
            CString::new(cfg.account.username.as_str()).unwrap_or_default(),
            CString::new(cfg.account.token.as_str()).unwrap_or_default(),
        );
        unsafe { ffi::pocket_rc_begin_login_with_token(client.0, u.as_ptr(), t.as_ptr()) };
    }
    let mut load_pending = hash.clone();
    let mut memory_ready = false;
    let mut due: Option<Instant> = None;
    let mut keep_due: Option<Instant> = None;
    loop {
        // Before the wait: badges and other work coming in all the time don't hold the next try up.
        if keep_due.is_some_and(|d| d <= Instant::now()) {
            keep_due = None;
            if shared.keep_again.load(Ordering::Acquire) {
                shared.keep(|_| false);
            }
        }
        let next = due.into_iter().chain(keep_due).min();
        let wait = next.map_or(Duration::from_secs(3600), |d| d.saturating_duration_since(Instant::now()));
        match rx.recv_timeout(wait) {
            Ok(Work::Dirty) => {
                due.get_or_insert(Instant::now() + Duration::from_secs(1));
            }
            Ok(Work::Flush) => {
                write_files(&shared);
                due = None;
            }
            Ok(Work::MemoryReady) => memory_ready = true,
            Ok(Work::SendPending) => send_pending(&shared),
            Ok(Work::KeepAgain) => {
                keep_due.get_or_insert(Instant::now() + KEEP_AGAIN);
            }
            Ok(Work::Badge { name, url }) => {
                let image = badge(&shared, &name, &url);
                shared.notice(Notice::Badge { name, image });
            }
            Ok(Work::Stop) | Err(RecvTimeoutError::Disconnected) => {
                shared.keep_at_the_end();
                write_files(&shared);
                return;
            }
            Err(RecvTimeoutError::Timeout) => {
                if due.is_some_and(|d| d <= Instant::now()) {
                    write_files(&shared);
                    due = None;
                }
            }
        }
        // rc_client reads every address of the set once while loading it: only once the core's memory is there.
        if memory_ready && !shared.closing.load(Ordering::Acquire) {
            if let Some(h) = load_pending.take() {
                let h = CString::new(h).unwrap_or_default();
                unsafe { ffi::pocket_rc_begin_load_game(client.0, h.as_ptr()) };
            }
        }
    }
}

/// Sessions whose end took longer than `Session::close` waited: their requests finish on their own thread, then the
/// session is taken apart there (`finish`). Android's player runs game after game in one process, so none may stay.
static LATE: AtomicUsize = AtomicUsize::new(0);

/// How many ended sessions are still finishing requests on their way (the log, tests).
pub fn late_sessions() -> usize {
    LATE.load(Ordering::Acquire)
}

/// What a session's end takes apart: rc_client, its threads and what they share.
struct Parts {
    shared: Arc<Shared>,
    client: Ptr,
    net: Option<JoinHandle<()>>,
    worker: Option<JoinHandle<()>>,
}

/// Takes a session apart once nothing can call rc_client any more: the worker has stopped, no new request reaches the
/// network thread, and the network thread has answered the last one. Waits for them as long as they take.
fn finish(mut parts: Parts) {
    parts.shared.closing.store(true, Ordering::Release);
    parts.shared.send(Work::Stop);
    if let Some(w) = parts.worker.take() {
        let _ = w.join();
    }
    parts.shared.work.lock().unwrap_or_else(|e| e.into_inner()).take();
    parts.shared.jobs.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(n) = parts.net.take() {
        let _ = n.join();
    }
    // An unlock whose write was refused after the worker had stopped.
    parts.shared.keep_at_the_end();
    if !parts.client.0.is_null() {
        unsafe { ffi::pocket_rc_destroy(parts.client.0) };
    }
    parts.shared.client.store(std::ptr::null_mut(), Ordering::Release);
}

#[cfg(test)]
thread_local! {
    /// Tests: a session thread that this thread fails to start, as the system can refuse one.
    static REFUSE_THREAD: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
    /// Tests: what the last session started on this thread shares, to see that its end really let go of it.
    static LAST_SHARED: std::cell::RefCell<std::sync::Weak<Shared>> = std::cell::RefCell::new(std::sync::Weak::new());
}

fn spawn(name: &'static str, f: impl FnOnce() + Send + 'static) -> Option<JoinHandle<()>> {
    #[cfg(test)]
    if REFUSE_THREAD.with(|r| r.get()) == Some(name) {
        return None;
    }
    match std::thread::Builder::new().name(name.into()).spawn(f) {
        Ok(h) => Some(h),
        Err(e) => {
            eprintln!("achievements: thread {name} didn't start: {e}");
            None
        }
    }
}

pub struct Session {
    shared: Arc<Shared>,
    client: *mut RcClient,
    memory: AchievementMemory,
    memory_ok: bool,
    frames: u64,
    net: Option<JoinHandle<()>>,
    worker: Option<JoinHandle<()>>,
}

impl Session {
    /// Starts achievements for the game when it has a console on RetroAchievements and the core may be used for it.
    /// Returns at once: everything slow happens on the session's threads.
    pub fn start(config: Config, memory: AchievementMemory, transport: Box<dyn Transport>) -> Option<Session> {
        let core = CString::new(config.core_name.as_str()).unwrap_or_default();
        if unsafe { ffi::pocket_rc_is_core_allowed(core.as_ptr(), config.console) } == 0 {
            println!(
                "achievements: RetroAchievements doesn't allow {} for console {}",
                config.core_name, config.console
            );
            return None;
        }
        let pending = Pending::load(&config.data_dir, &config.account.username);
        let earlier = pending.unlocks.clone();
        let verbose = config.verbose;
        let (job_tx, job_rx) = mpsc::channel();
        let (work_tx, work_rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            config,
            transport,
            client: AtomicPtr::new(std::ptr::null_mut()),
            notices: Mutex::new(Vec::new()),
            jobs: Mutex::new(Some(job_tx)),
            work: Mutex::new(Some(work_tx)),
            outstanding: AtomicUsize::new(0),
            pending: Mutex::new(pending),
            earlier,
            keep_again: AtomicBool::new(false),
            status: Mutex::new(Status {
                state: State::Loading,
                message: String::new(),
                hash: String::new(),
            }),
            closing: AtomicBool::new(false),
        });
        let hooks = ffi::Hooks {
            userdata: Arc::as_ptr(&shared) as *mut c_void,
            server_call: on_server_call,
            event: on_event,
            log: on_log,
        };
        let hardcore = shared.config.hardcore;
        let client = unsafe { ffi::pocket_rc_create(&hooks, verbose as c_int, hardcore as c_int) };
        if client.is_null() {
            return None;
        }
        shared.client.store(client, Ordering::Release);
        let mut s = Session {
            shared: shared.clone(),
            client,
            memory,
            memory_ok: false,
            frames: 0,
            net: None,
            worker: None,
        };
        #[cfg(test)]
        LAST_SHARED.with(|l| *l.borrow_mut() = Arc::downgrade(&shared));
        s.init_memory();
        let net_shared = shared.clone();
        s.net = spawn("achievements-net", move || net_loop(net_shared, job_rx));
        if s.net.is_some() {
            let ptr = Ptr(client);
            s.worker = spawn("achievements", move || work_loop(shared, ptr, work_rx));
        }
        if s.net.is_none() || s.worker.is_none() {
            // Without both threads nothing would sign in or send an unlock: no session, nothing left behind.
            eprintln!("achievements: the session's threads didn't start; the game plays without achievements");
            finish(s.into_parts());
            return None;
        }
        Some(s)
    }

    fn into_parts(mut self) -> Parts {
        let parts = Parts { shared: self.shared.clone(), client: Ptr(self.client), net: self.net.take(), worker: self.worker.take() };
        self.client = std::ptr::null_mut();
        parts
    }

    /// Points rc_client at the core's memory; once it works, the worker may load the set.
    fn init_memory(&mut self) {
        let m = &self.memory;
        let bytes = unsafe {
            ffi::pocket_rc_init_memory(
                self.client,
                m.descriptors.as_ptr() as *const c_void,
                m.descriptors.len() as u32,
                m.data,
                m.size,
                self.shared.config.console,
            )
        };
        if bytes > 0 {
            self.memory_ok = true;
            println!("achievements: {} KB of the game's memory, {} descriptors", bytes / 1024, m.descriptors.len());
            self.shared.send(Work::MemoryReady);
        }
    }

    /// After every emulated frame (fast-forward: after each of them).
    pub fn frame(&mut self) {
        self.frames += 1;
        if !self.memory_ok {
            // Some cores have their memory only once the game runs (PPSSPP after its boot): try once a second.
            if self.frames.is_multiple_of(60) {
                self.init_memory();
            }
            if !self.memory_ok {
                unsafe { ffi::rc_client_idle(self.client) };
                return;
            }
        }
        unsafe { ffi::rc_client_do_frame(self.client) };
    }

    /// While no frame runs (pause, sleep, rewinding): rc_client's timers (retries, the ping) go on.
    pub fn idle(&mut self) {
        unsafe { ffi::rc_client_idle(self.client) };
    }

    /// A state was loaded (or the game rewound): achievements start again from waiting, so the loaded moment itself
    /// can't unlock anything.
    pub fn reset(&mut self) {
        unsafe { ffi::rc_client_reset(self.client) };
    }

    /// Whether Hardcore's rules hold for the game now ([`hardcore_applies`]): no state loads, rewind, fast-forward or
    /// cheats. A few calls a second at most (commands, a held shortcut), never per frame.
    pub fn hardcore(&self) -> bool {
        hardcore_applies(self.client, self.shared.state())
    }

    /// Hardcore switched during the game. On: rc_client stops checking until the game has started again, which the
    /// host does at once (its Load → From the start, then [`Session::reset`]): a moment brought in by a state, rewind
    /// or a cheat can't count. Off: at once, nothing restarts (RetroAchievements allows leaving Hardcore any time).
    pub fn set_hardcore(&mut self, on: bool) {
        unsafe { ffi::rc_client_set_hardcore_enabled(self.client, on as c_int) };
        self.shared.send(Work::Dirty);
    }

    /// Hardcore allows no pause straight after the last one (rc_client counts the frames in between, longer each time
    /// it is asked too soon): Err with the frames still to play. Ok always outside Hardcore. Asked only when the
    /// player pauses.
    pub fn can_pause(&mut self) -> Result<(), u32> {
        let mut frames = 0u32;
        if unsafe { ffi::rc_client_can_pause(self.client, &mut frames) } != 0 {
            Ok(())
        } else {
            Err(frames.max(1))
        }
    }

    pub fn take_notices(&self) -> Vec<Notice> {
        std::mem::take(&mut *self.shared.notices.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// The pause menu opened: its list gets written now.
    pub fn menu_opened(&self) {
        self.shared.send(Work::Flush);
    }

    /// What the menu would show now (tests and the log).
    pub fn snapshot(&self) -> Snapshot {
        snapshot_of(&self.shared)
    }

    /// Ends the session. Waits up to `wait` for requests on their way (an unlock being sent) and the worker; whatever
    /// isn't done by then is left to the end of the process (unlocks are in `pending.json` already, where the card took them).
    pub fn close(mut self, wait: Duration) {
        self.shared.closing.store(true, Ordering::Release);
        self.shared.send(Work::Stop);
        let until = Instant::now() + wait;
        while (self.worker.as_ref().is_some_and(|w| !w.is_finished()) || self.shared.outstanding.load(Ordering::Acquire) > 0) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        let worker_done = self.worker.as_ref().is_none_or(|w| w.is_finished());
        let parts = self.into_parts();
        if worker_done && parts.shared.outstanding.load(Ordering::Acquire) == 0 {
            finish(parts);
            return;
        }
        // rc_client may still be called back: the session is taken apart on a thread of its own once the requests on
        // their way are answered (an unlock is in `pending.json` already). The game's end doesn't wait for it.
        eprintln!("achievements: {} requests still on their way at the end", parts.shared.outstanding.load(Ordering::Acquire));
        LATE.fetch_add(1, Ordering::AcqRel);
        let held = Arc::new(Mutex::new(Some(parts)));
        let mine = held.clone();
        let started = spawn("achievements-end", move || {
            if let Some(parts) = mine.lock().unwrap_or_else(|e| e.into_inner()).take() {
                finish(parts);
            }
            LATE.fetch_sub(1, Ordering::AcqRel);
        });
        if started.is_none() {
            // No thread for it: the end waits here instead of leaving rc_client behind.
            if let Some(parts) = held.lock().unwrap_or_else(|e| e.into_inner()).take() {
                finish(parts);
            }
            LATE.fetch_sub(1, Ordering::AcqRel);
        }
    }

    /// Waits until the network thread has nothing to do and the worker has handled what it got (tests).
    #[cfg(test)]
    fn settle(&self) {
        let until = Instant::now() + crate::testutil::timeout(Duration::from_secs(10));
        loop {
            std::thread::sleep(Duration::from_millis(20));
            if self.shared.outstanding.load(Ordering::Acquire) == 0 { break; }
            assert!(Instant::now() < until, "achievement requests did not settle");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::achievements::api::tests::Mock;
    use crate::achievements::http::Response;
    use crate::testutil::TestDir;
    use std::ffi::c_uint;

    /// The stub core's work RAM: an NES's 2 KB, which RetroAchievements addresses from 0.
    static RAM: Mutex<[u8; 0x800]> = Mutex::new([0; 0x800]);
    static mut RAM_COPY: [u8; 0x800] = [0; 0x800];

    unsafe extern "C" fn memory_data(id: c_uint) -> *mut c_void {
        if id == 2 {
            std::ptr::addr_of_mut!(RAM_COPY) as *mut c_void
        } else {
            std::ptr::null_mut()
        }
    }

    unsafe extern "C" fn memory_size(id: c_uint) -> usize {
        if id == 2 {
            0x800
        } else {
            0
        }
    }

    /// One "frame" of the stub core: its RAM as the test set it.
    fn run_frame(s: &mut Session) {
        unsafe { std::ptr::addr_of_mut!(RAM_COPY).write(*RAM.lock().unwrap()) };
        s.frame();
    }

    fn poke(at: usize, v: u8) {
        RAM.lock().unwrap()[at] = v;
    }

    const SETS: &str = r#"{"Success":true,"GameId":1234,"Title":"Sample Game","ConsoleId":7,"ImageIconUrl":"http://server/Images/112233.png","RichPresenceGameId":1234,"RichPresencePatch":"","Sets":[{"AchievementSetId":1111,"GameId":1234,"Title":null,"Type":"core","ImageIconUrl":"http://server/Images/112233.png","Achievements":[{"ID":5501,"Title":"Ach1","Description":"Desc1","Flags":3,"Points":5,"MemAddr":"0xH0001=3_0xH0002=7","Author":"User1","BadgeName":"00234","Created":1367266583,"Modified":1376929305},{"ID":5502,"Title":"Ach2","Description":"Desc2","Flags":3,"Points":2,"MemAddr":"0xH0001=2_0x0002=9","Author":"User1","BadgeName":"00235","Created":1376970283,"Modified":1376970283}],"Leaderboards":[]}]}"#;

    fn scratch(name: &str) -> crate::testutil::TestDir {
        TestDir::new(&format!("ra-session-{name}"))
    }

    fn server(sets: &str, session: &str) -> Mock {
        Mock::new(vec![
            (
                "login2",
                Response::ok(r#"{"Success":true,"User":"Alex","Token":"ApiToken","Score":12345,"SoftcoreScore":123,"Messages":0}"#),
            ),
            ("achievementsets", Response::ok(sets.to_string())),
            ("startsession", Response::ok(session.to_string())),
            (
                "awardachievement",
                Response::ok(r#"{"Success":true,"Score":5432,"SoftcoreScore":777,"AchievementID":5501,"AchievementsRemaining":1}"#),
            ),
            ("ping", Response::ok(r#"{"Success":true}"#)),
        ])
    }

    /// The mock server, shared between the session (which owns its transport) and the test.
    struct Shared2(Arc<Mock>);
    impl Transport for Shared2 {
        fn call(&self, req: &Request) -> Response {
            for_this_one(self.0.call(req), req)
        }
    }

    /// The server's answer to an unlock names the one that was sent, as the real one does.
    fn for_this_one(mut resp: Response, req: &Request) -> Response {
        let post = req.post_data.as_deref().unwrap_or_default();
        if let (Some("awardachievement"), Ok(mut v)) = (offline::param(post, "r"), serde_json::from_slice::<serde_json::Value>(&resp.body)) {
            if v["Success"] == true {
                v["AchievementID"] = offline::param(post, "a").unwrap().parse::<u32>().unwrap().into();
                resp.body = v.to_string().into_bytes();
            }
        }
        resp
    }

    fn start(dir: &std::path::Path, mock: Arc<Mock>) -> Session {
        start_keyed(dir, mock, None)
    }

    fn start_keyed(dir: &std::path::Path, mock: Arc<Mock>, mastery_key: Option<&str>) -> Session {
        start_with(dir, Box::new(Shared2(mock)), mastery_key)
    }

    fn start_with(dir: &std::path::Path, transport: Box<dyn Transport>, mastery_key: Option<&str>) -> Session {
        let rom = dir.join("Game.nes");
        std::fs::write(&rom, vec![0x42u8; 0x8000]).unwrap();
        let config = Config {
            data_dir: dir.to_path_buf(),
            account: Account {
                username: "Alex".into(),
                token: "ApiToken".into(),
                display_name: String::new(),
                hardcore: false,
            },
            system: "nes".into(),
            rom,
            console: 7,
            core_name: "Nestopia".into(),
            snapshot: dir.join("snapshot.json"),
            verbose: false,
            mastery_key: mastery_key.map(str::to_string),
            hardcore: false,
        };
        let memory = AchievementMemory {
            descriptors: Vec::new(),
            data: Some(memory_data),
            size: Some(memory_size),
        };
        Session::start(config, memory, transport).expect("session")
    }

    /// Waits up to 10 s for what the worker writes (`menu_opened`): the pause menu's list and the summary the shelf
    /// shows come from its thread, and how long that takes is the machine's business, not a test's sleep.
    fn until<T>(mut f: impl FnMut() -> Option<T>) -> Option<T> {
        let until = Instant::now() + crate::testutil::timeout(Duration::from_secs(10));
        loop {
            if let Some(v) = f() {
                return Some(v);
            }
            if Instant::now() > until {
                return None;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Runs frames until rc_client has loaded the set (its activation happens in a frame: memory is read only there).
    /// The bounds are generous (10 s): these loops end as soon as the condition holds, and inside a full gate next to
    /// compiles the mock server and rc_client's threads took longer than 2 s (2026-10-25).
    fn until_ready(s: &mut Session) -> Vec<Notice> {
        let mut notices = Vec::new();
        crate::testutil::clock::wait_for(|| {
            run_frame(s);
            notices.extend(s.take_notices());
            s.shared.state() != State::Loading && unsafe { ffi::rc_client_is_game_loaded(s.client) } != 0
        }, Duration::from_secs(10), "achievement set activated in a frame");
        notices
    }

    /// Test teardown must finish before another session reuses the same files or
    /// emulated RAM. Production close may intentionally leave work for process
    /// exit; a test must fail rather than silently take that escape path.
    fn close_cleanly(s: Session) {
        let shared = s.shared.clone();
        shared.closing.store(true, Ordering::Release);
        shared.send(Work::Stop);
        crate::testutil::clock::wait_for(|| {
            s.worker.as_ref().is_none_or(|w| w.is_finished()) && shared.outstanding.load(Ordering::Acquire) == 0
        }, Duration::from_secs(5), "achievement session drained before reuse");
        s.close(Duration::ZERO);
        assert!(shared.client.load(Ordering::Acquire).is_null(), "test session was destroyed, not abandoned");
    }

    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    #[test]
    fn a_game_signs_in_loads_its_set_and_unlocks_by_its_memory() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        *RAM.lock().unwrap() = [0; 0x800];
        let dir = scratch("unlock");
        let mock = Arc::new(server(
            SETS,
            r#"{"Success":true,"Unlocks":[{"ID":5502,"When":1234567899}],"HardcoreUnlocks":[]}"#,
        ));
        let mut s = start(&dir, mock.clone());
        let notices = until_ready(&mut s);
        assert!(notices.iter().any(|n| matches!(n, Notice::Ready { unlocked: 1, total: 2 })), "{notices:?}");
        let snap = s.snapshot();
        assert_eq!((snap.state, snap.game.as_str(), snap.unlocked, snap.total), (State::Ready, "Sample Game", 1, 2));
        assert_eq!(
            snap.achievements.iter().map(|a| (a.id, a.unlocked)).collect::<Vec<_>>(),
            vec![(5501, false), (5502, true)],
            "locked first"
        );

        // Nothing unlocks while the condition is false; then it turns true and holds for a frame.
        for _ in 0..3 {
            run_frame(&mut s);
        }
        // Badges arrive from their download thread whenever it finishes: they are no part of what a frame unlocks.
        let no_badges = |n: Vec<Notice>| n.into_iter().filter(|n| !matches!(n, Notice::Badge { .. })).collect::<Vec<_>>();
        assert!(no_badges(s.take_notices()).is_empty());
        poke(1, 3);
        poke(2, 7);
        run_frame(&mut s);
        let n = no_badges(s.take_notices());
        assert!(matches!(n.as_slice(), [Notice::Unlocked { id: 5501, points: 5, .. }]), "{n:?}");
        s.settle();
        let asked: Vec<String> = mock.asked.lock().unwrap().iter().filter_map(|r| r.post_data.clone()).collect();
        assert!(asked[0].starts_with("r=login2&u=Alex&t=ApiToken"), "{asked:?}");
        assert!(
            asked.iter().any(|p| p.starts_with("r=awardachievement&u=Alex&t=ApiToken&a=5501&h=0")),
            "{asked:?}"
        );
        assert!(!offline::Pending::path(&dir).exists(), "the server confirmed it: nothing waits");
        s.menu_opened();
        // The worker writes the menu's list and the shelf's summary: wait for them with what the session unlocked
        // (200 ms of sleep was a guess about the machine; in a gate the write took longer and the test read nothing).
        let read = || Snapshot::read(&dir.join("snapshot.json"), &dir.join("Game.nes"));
        let menu = until(|| read().filter(|s| (s.unlocked, s.total) == (2, 2))).expect("the menu's list");
        assert_eq!((menu.unlocked, menu.total, menu.points_unlocked, menu.points), (2, 2, 7, 7));
        assert_eq!(until(|| Summary::load(&dir, "nes", &dir.join("Game.nes"))).expect("the summary").text().as_deref(), Some("2 of 2 achievements"));
        close_cleanly(s);
    }

    /// Hardcore switched on mid-game: rc_client checks nothing until the host has started the game again (its reset),
    /// what was earned in softcore doesn't count, the next unlock goes to the site as hardcore (h=1), and a pause
    /// straight after a pause waits. Off again: softcore at once.
    #[test]
    fn hardcore_mid_game_waits_for_the_restart_and_unlocks_as_hardcore() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        *RAM.lock().unwrap() = [0; 0x800];
        let dir = scratch("hardcore");
        let mock = Arc::new(server(SETS, r#"{"Success":true,"Unlocks":[{"ID":5502,"When":1234567899}],"HardcoreUnlocks":[]}"#));
        let mut s = start(&dir, mock.clone());
        until_ready(&mut s);
        assert!(!s.hardcore() && !s.snapshot().hardcore, "softcore until switched");
        assert_eq!(s.can_pause(), Ok(()), "softcore pauses whenever");
        s.set_hardcore(true);
        assert!(s.hardcore() && s.snapshot().hardcore, "the pause menu reads it from the snapshot");
        assert_eq!(s.snapshot().unlocked, 0, "a softcore unlock is no hardcore one");
        // The condition holds, but nothing counts before the game started again.
        poke(1, 3);
        poke(2, 7);
        for _ in 0..3 {
            run_frame(&mut s);
        }
        let unlocked = |n: Vec<Notice>| n.into_iter().any(|n| matches!(n, Notice::Unlocked { .. }));
        assert!(!unlocked(s.take_notices()), "no unlock before the restart");
        // The host's restart: the game from its power-on, then the condition again.
        s.reset();
        poke(1, 0);
        run_frame(&mut s);
        poke(1, 3);
        let mut got = false;
        for _ in 0..3 {
            run_frame(&mut s);
            got |= unlocked(s.take_notices());
        }
        assert!(got, "unlocks after the restart");
        s.settle();
        let asked: Vec<String> = mock.asked.lock().unwrap().iter().filter_map(|r| r.post_data.clone()).collect();
        assert!(asked.iter().any(|p| p.starts_with("r=awardachievement&u=Alex&t=ApiToken&a=5501&h=1")), "{asked:?}");
        // A pause one frame after the last one: Hardcore makes it wait (no frame stepping through the pause menu);
        // asked again within the same pause it is the same pause.
        for _ in 0..30 {
            run_frame(&mut s);
        }
        assert_eq!(s.can_pause(), Ok(()));
        assert_eq!(s.can_pause(), Ok(()), "the same pause, asked twice");
        run_frame(&mut s);
        assert!(matches!(s.can_pause(), Err(n) if n > 1 && n < 60), "{:?}", s.can_pause());
        for _ in 0..20 {
            run_frame(&mut s);
        }
        assert_eq!(s.can_pause(), Ok(()), "after a moment of play it pauses");
        s.set_hardcore(false);
        assert!(!s.hardcore() && !s.snapshot().hardcore);
        assert_eq!(s.can_pause(), Ok(()));
        close_cleanly(s);
    }

    /// The server adds a warning "achievement" to every set for an emulator it hasn't approved (ID 101000001, "Warning:
    /// Unknown Emulator", true after 300 frames). It is a note to the player, not an achievement: it never shows as an
    /// unlock card, in the pause menu's list or in the totals (it popped up as an unlock in every recognised game).
    #[test]
    fn the_servers_unknown_emulator_warning_is_no_achievement() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        *RAM.lock().unwrap() = [0; 0x800];
        let dir = scratch("warning");
        let warning = r#"{"ID":101000001,"Title":"Warning: Unknown Emulator","Description":"Hardcore unlocks cannot be earned using this emulator.","Flags":3,"Points":0,"MemAddr":"1=1.300.","Author":"","BadgeName":"00000","Created":1,"Modified":1},"#;
        let sets = SETS.replacen(r#""Achievements":["#, &format!(r#""Achievements":[{warning}"#), 1);
        assert!(sets.contains("101000001"));
        let mut s = start(&dir, Arc::new(server(&sets, r#"{"Success":true,"Unlocks":[],"HardcoreUnlocks":[]}"#)));
        let mut notices = until_ready(&mut s);
        for _ in 0..330 {
            run_frame(&mut s);
            notices.extend(s.take_notices());
        }
        assert!(!notices.iter().any(|n| matches!(n, Notice::Unlocked { .. })), "no unlock card: {notices:?}");
        assert!(notices.iter().any(|n| matches!(n, Notice::Ready { unlocked: 0, total: 2 })), "{notices:?}");
        let snap = s.snapshot();
        assert_eq!(snap.achievements.iter().map(|a| a.id).collect::<Vec<_>>(), vec![5501, 5502], "not in the list");
        assert_eq!((snap.unlocked, snap.total), (0, 2));
        close_cleanly(s);
    }

    #[test]
    fn unlocking_the_last_achievement_leaves_the_launcher_a_mark_once() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        *RAM.lock().unwrap() = [0; 0x800];
        let dir = scratch("mastery");
        const KEY: &str = "00112233445566ff";
        let mock = Arc::new(server(SETS, r#"{"Success":true,"Unlocks":[{"ID":5502,"When":1234567899}],"HardcoreUnlocks":[]}"#));
        let mut s = start_keyed(&dir, mock, Some(KEY));
        until_ready(&mut s);
        s.menu_opened();
        std::thread::sleep(Duration::from_millis(200));
        assert!(super::super::mastery::pending(&dir).is_empty(), "1 of 2 is not mastered");
        for _ in 0..3 {
            run_frame(&mut s);
        }
        poke(1, 3);
        poke(2, 7);
        run_frame(&mut s);
        s.settle();
        s.menu_opened();
        let marked = until(|| Some(super::super::mastery::pending(&dir)).filter(|p| !p.is_empty())).expect("a mark for the launcher");
        assert_eq!(marked, vec![(KEY.to_string(), "Sample Game".to_string())]);
        // The launcher puts the sticker on and uses the mark; the game being open again changes nothing.
        super::super::mastery::done(&dir, KEY);
        s.menu_opened();
        std::thread::sleep(Duration::from_millis(300));
        assert!(super::super::mastery::pending(&dir).is_empty(), "a used mark never comes back");
        close_cleanly(s);
    }

    /// The QA replay set (android/player/src/ra_replay.rs) rests on this: conditions with a hit count (the same one
    /// true for N frames) unlock by themselves after N frames, no game memory needed, and the last unlock masters the game.
    #[test]
    fn a_set_of_hit_counts_unlocks_by_itself_after_a_few_frames_and_masters_the_game() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        *RAM.lock().unwrap() = [0; 0x800];
        let dir = scratch("always");
        const KEY: &str = "00112233445566aa";
        let sets = SETS.replace("0xH0001=3_0xH0002=7", "1=1.5.").replace("0xH0001=2_0x0002=9", "1=1.12.");
        let mock = Arc::new(server(&sets, r#"{"Success":true,"Unlocks":[],"HardcoreUnlocks":[]}"#));
        let mut s = start_keyed(&dir, mock, Some(KEY));
        let mut unlocked = Vec::new();
        crate::testutil::clock::wait_for(
            || {
                run_frame(&mut s);
                unlocked.extend(s.take_notices().into_iter().filter_map(|n| if let Notice::Unlocked { id, .. } = n { Some(id) } else { None }));
                unlocked.len() >= 2
            },
            Duration::from_secs(10),
            "both achievements unlock by themselves",
        );
        unlocked.sort();
        assert_eq!(unlocked, vec![5501, 5502]);
        s.settle();
        s.menu_opened();
        assert!(until(|| Some(super::super::mastery::pending(&dir)).filter(|p| !p.is_empty())).is_some(), "mastered: the mark is there");
        close_cleanly(s);
    }

    /// A network that takes its time (hotel Wi-Fi, a dead route) never holds the game thread: starting the session and
    /// every frame stay far under a frame's time, and the end of the game waits only the short moment it is given.
    struct Hanging(Duration);
    impl Transport for Hanging {
        fn call(&self, _req: &Request) -> Response {
            std::thread::sleep(self.0);
            Response::unreachable()
        }
    }

    #[test]
    fn a_network_that_never_answers_never_holds_the_game_thread() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        *RAM.lock().unwrap() = [0; 0x800];
        let dir = scratch("hang");
        let began = Instant::now();
        let mut s = start_with(&dir, Box::new(Hanging(Duration::from_millis(1200))), None);
        let started = began.elapsed();
        let mut worst = Duration::ZERO;
        for _ in 0..180 {
            let t = Instant::now();
            run_frame(&mut s);
            worst = worst.max(t.elapsed());
        }
        let closing = Instant::now();
        s.close(Duration::from_millis(300));
        let closed = closing.elapsed();
        eprintln!("hanging network: start {started:?}, worst frame {worst:?}, close {closed:?}");
        assert!(started < crate::testutil::timeout(Duration::from_millis(250)), "starting took {started:?}");
        assert!(worst < crate::testutil::timeout(Duration::from_millis(60)), "a frame took {worst:?}");
        assert!(closed < crate::testutil::timeout(Duration::from_millis(1000)), "closing took {closed:?}");
    }

    /// 0.11: an end that waited too long left the whole session behind (`mem::forget`), and Android's
    /// player runs game after game in one process. 20 quick ends with requests still on their way: each session is taken
    /// apart once its last answer is in, and nothing of them stays.
    #[test]
    fn quick_ends_with_requests_on_their_way_leave_no_session_behind() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        *RAM.lock().unwrap() = [0; 0x800];
        let mut gone = Vec::new();
        for i in 0..20 {
            let dir = scratch(&format!("quick-end-{i}"));
            let s = start_with(&dir, Box::new(Hanging(Duration::from_millis(150))), None);
            let shared = LAST_SHARED.with(|l| l.borrow().clone());
            // The sign-in is on its way: the end can't wait for it.
            crate::testutil::clock::wait_for(|| shared.upgrade().is_some_and(|s| s.outstanding.load(Ordering::Acquire) > 0), Duration::from_secs(5), "a request on its way");
            let ended = Instant::now();
            s.close(Duration::ZERO);
            assert!(ended.elapsed() < crate::testutil::timeout(Duration::from_millis(100)), "the end didn't wait");
            gone.push((shared, dir));
        }
        crate::testutil::clock::wait_for(|| gone.iter().all(|(w, _)| w.upgrade().is_none()), Duration::from_secs(20), "every ended session taken apart");
        crate::testutil::clock::wait_for(|| late_sessions() == 0, Duration::from_secs(5), "no late session counted");
    }

    /// 0.11: a session thread that doesn't start (the system refuses one) took the session down without its other thread
    /// or rc_client: they stayed for good. Now the start gives up cleanly and leaves nothing.
    #[test]
    fn a_thread_that_does_not_start_leaves_no_half_session() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        *RAM.lock().unwrap() = [0; 0x800];
        for refused in ["achievements", "achievements-net"] {
            let dir = scratch(&format!("refused-{refused}"));
            let rom = dir.join("Game.nes");
            std::fs::write(&rom, vec![0x42u8; 0x8000]).unwrap();
            let config = Config {
                data_dir: dir.to_path_buf(),
                account: Account { username: "Alex".into(), token: "ApiToken".into(), display_name: String::new(), hardcore: false },
                system: "nes".into(),
                rom,
                console: 7,
                core_name: "Nestopia".into(),
                snapshot: dir.join("snapshot.json"),
                verbose: false,
                mastery_key: None,
                hardcore: false,
            };
            let memory = AchievementMemory { descriptors: Vec::new(), data: Some(memory_data), size: Some(memory_size) };
            REFUSE_THREAD.with(|r| r.set(Some(refused)));
            let started = Session::start(config, memory, Box::new(Hanging(Duration::from_millis(50))));
            REFUSE_THREAD.with(|r| r.set(None));
            assert!(started.is_none(), "{refused}: no half session");
            let shared = LAST_SHARED.with(|l| l.borrow().clone());
            assert!(shared.upgrade().is_none(), "{refused}: the other thread and rc_client are gone at once");
        }
    }

    /// A server that also has badges: it writes a small PNG for every download and counts them.
    struct WithBadges(Arc<Mock>, AtomicUsize);
    impl Transport for WithBadges {
        fn call(&self, req: &Request) -> Response {
            self.0.call(req)
        }
        fn download(&self, url: &str, dest: &std::path::Path) -> bool {
            assert!(url.ends_with("/Badge/00234.png"), "{url}");
            self.1.fetch_add(1, Ordering::SeqCst);
            std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
            let mut enc = png::Encoder::new(std::fs::File::create(dest).unwrap(), 2, 2);
            enc.set_color(png::ColorType::Rgb);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header()
                .unwrap()
                .write_image_data(&[255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255])
                .unwrap();
            true
        }
    }

    #[test]
    fn an_unlock_brings_its_badge_once_and_keeps_it() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        *RAM.lock().unwrap() = [0; 0x800];
        let dir = scratch("badge");
        let mock = Arc::new(server(SETS, r#"{"Success":true,"Unlocks":[],"HardcoreUnlocks":[]}"#));
        let rom = dir.join("Game.nes");
        std::fs::write(&rom, vec![0x42u8; 0x8000]).unwrap();
        let config = Config {
            data_dir: dir.to_path_buf(),
            account: Account {
                username: "Alex".into(),
                token: "ApiToken".into(),
                display_name: String::new(),
                hardcore: false,
            },
            system: "nes".into(),
            rom,
            console: 7,
            core_name: "Nestopia".into(),
            snapshot: dir.join("snapshot.json"),
            verbose: false,
            mastery_key: None,
            hardcore: false,
        };
        let memory = AchievementMemory {
            descriptors: Vec::new(),
            data: Some(memory_data),
            size: Some(memory_size),
        };
        let transport = WithBadges(mock, AtomicUsize::new(0));
        let mut s = Session::start(config, memory, Box::new(transport)).unwrap();
        until_ready(&mut s);
        run_frame(&mut s);
        poke(1, 3);
        poke(2, 7);
        run_frame(&mut s);
        let badge = until(|| s.take_notices().into_iter().find_map(|n| {
            if let Notice::Badge { name, image } = n {
                Some((name, image.map(|i| (i.w, i.h, i.px[0]))))
            } else { None }
        }));
        assert_eq!(badge, Some(("00234".to_string(), Some((64, 64, 0xff0000)))), "scaled to the card's size");
        assert!(dir.join("achievements/badges/00234.png").exists(), "kept for the next time");
        close_cleanly(s);
    }

    #[test]
    fn a_loaded_state_cannot_unlock_by_itself() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        *RAM.lock().unwrap() = [0; 0x800];
        let dir = scratch("reset");
        let mut s = start(&dir, Arc::new(server(SETS, r#"{"Success":true,"Unlocks":[],"HardcoreUnlocks":[]}"#)));
        until_ready(&mut s);
        run_frame(&mut s);
        // A state where the condition already holds is loaded: reset, and the first frames don't count.
        poke(1, 3);
        poke(2, 7);
        s.reset();
        for _ in 0..5 {
            run_frame(&mut s);
        }
        assert!(
            s.take_notices().iter().all(|n| !matches!(n, Notice::Unlocked { .. })),
            "not from loading a state"
        );
        // It has to become true in play.
        poke(1, 0);
        run_frame(&mut s);
        poke(1, 3);
        run_frame(&mut s);
        assert!(s.take_notices().iter().any(|n| matches!(n, Notice::Unlocked { id: 5501, .. })));
        close_cleanly(s);
    }

    #[test]
    fn offline_the_kept_set_plays_and_the_unlock_waits_for_the_network() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        *RAM.lock().unwrap() = [0; 0x800];
        let dir = scratch("offline");
        // First online, so the set is kept.
        let mut s = start(&dir, Arc::new(server(SETS, r#"{"Success":true,"Unlocks":[],"HardcoreUnlocks":[]}"#)));
        until_ready(&mut s);
        close_cleanly(s);
        // Then without network: the game still loads its achievements.
        let mut s = start(&dir, Arc::new(Mock::new(vec![])));
        let notices = until_ready(&mut s);
        assert!(notices.iter().any(|n| matches!(n, Notice::Ready { unlocked: 0, total: 2 })), "{notices:?}");
        let earned = now_secs();
        run_frame(&mut s);
        poke(1, 3);
        poke(2, 7);
        run_frame(&mut s);
        assert!(
            s.take_notices().iter().any(|n| matches!(n, Notice::Unlocked { id: 5501, .. })),
            "unlocks offline too"
        );
        s.settle();
        let waiting = Pending::load(&dir, "Alex");
        assert_eq!(waiting.unlocks.iter().map(|u| u.id).collect::<Vec<_>>(), vec![5501], "kept for later");
        assert_eq!(s.snapshot().waiting, 1);
        close_cleanly(s);
        // The next start online sends it once, with the time it happened (rc_client doesn't send it again: until the
        // server has it, the session's unlock list counts it, see `offline::exchange`).
        *RAM.lock().unwrap() = [0; 0x800];
        let mut aged = Pending::load(&dir, "Alex");
        aged.unlocks[0].when -= 3600;
        aged.save(&dir);
        let mock = Arc::new(server(SETS, r#"{"Success":true,"Unlocks":[],"HardcoreUnlocks":[]}"#));
        let mut s = start(&dir, mock.clone());
        until_ready(&mut s);
        until(|| {
            run_frame(&mut s);
            (!Pending::path(&dir).exists()).then_some(())
        }).expect("pending unlock sent");
        assert!(!Pending::path(&dir).exists(), "sent");
        let took = now_secs().saturating_sub(earned);
        let awards: Vec<String> = mock
            .asked
            .lock()
            .unwrap()
            .iter()
            .filter_map(|r| r.post_data.clone())
            .filter(|p| p.starts_with("r=awardachievement"))
            .collect();
        assert_eq!(awards.len(), 1, "{awards:?}");
        assert!(awards[0].contains("a=5501"), "{awards:?}");
        // The hour the file was aged by, and no more than this test has taken since the unlock.
        let ago: u64 = offline::param(&awards[0], "o").and_then(|o| o.parse().ok()).expect("how long ago");
        assert!((3600..=3600 + took).contains(&ago), "an hour ago: {ago} s, {took} s since the unlock: {awards:?}");
        close_cleanly(s);
    }

    #[test]
    fn an_unknown_game_and_a_refused_token_say_so() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let dir = scratch("unknown");
        // What retroachievements.org answers for a hash it doesn't know.
        let not_found = Response {
            status: 404,
            body: br#"{"Success":false,"Error":"Unknown game","Code":"not_found","Status":404}"#.to_vec(),
        };
        let mut s = start(
            &dir,
            Arc::new(Mock::new(vec![
                ("login2", Response::ok(r#"{"Success":true,"User":"Alex","Token":"ApiToken"}"#)),
                ("achievementsets", not_found),
            ])),
        );
        until(|| {
            run_frame(&mut s);
            (s.shared.state() != State::Loading).then_some(())
        }).expect("unknown game answer");
        assert_eq!(s.shared.state(), State::NoSet);
        close_cleanly(s);
        assert_eq!(
            Summary::load(&dir, "nes", &dir.join("Game.nes")).map(|t| t.game_id),
            Some(0),
            "known to have no set: the SD card won't ask again"
        );

        let refused = Mock::new(vec![(
            "login2",
            Response {
                status: 401,
                body: br#"{"Success":false,"Error":"Invalid token","Code":"invalid_credentials"}"#.to_vec(),
            },
        )]);
        let mut s = start(&dir, Arc::new(refused));
        until(|| {
            run_frame(&mut s);
            s.take_notices().iter().any(|n| matches!(n, Notice::SignInAgain)).then_some(())
        }).expect("sign-in refusal notice");
        assert_eq!(s.shared.state(), State::SignedOut);
        close_cleanly(s);
    }

    /// The game's memory from its power-on, then as achievement `id` of `SETS` wants it.
    fn earn(s: &mut Session, id: u32) -> Vec<Notice> {
        for v in [[0, 0], if id == 5501 { [3, 7] } else { [2, 9] }] {
            poke(1, v[0]);
            poke(2, v[1]);
            run_frame(s);
        }
        let mut notices = Vec::new();
        until(|| {
            notices.extend(s.take_notices());
            notices.iter().any(|n| matches!(n, Notice::Unlocked { id: i, .. } if *i == id)).then_some(())
        })
        .expect("earned");
        s.settle();
        notices.extend(s.take_notices());
        notices
    }

    fn off() -> Arc<Mock> {
        Arc::new(Mock::new(vec![]))
    }

    fn on() -> Arc<Mock> {
        Arc::new(server(SETS, r#"{"Success":true,"Unlocks":[],"HardcoreUnlocks":[]}"#))
    }

    /// Which achievements were sent to this server, in order.
    fn sent(mock: &Mock) -> Vec<String> {
        let mut ids: Vec<String> = mock.asked.lock().unwrap().iter().filter_map(|r| r.post_data.clone()).filter(|p| p.starts_with("r=awardachievement"))
            .map(|p| offline::param(&p, "a").unwrap().to_string()).collect();
        ids.sort();
        ids
    }

    fn waiting(dir: &std::path::Path) -> Vec<u32> {
        let mut ids: Vec<u32> = Pending::load(dir, "Alex").unlocks.iter().map(|u| u.id).collect();
        ids.sort();
        ids
    }

    /// A handheld whose set was loaded online once, then `first` earned without network, and another account's unlocks.
    fn earned_offline(name: &str, first: u32) -> (crate::testutil::TestDir, PathBuf, Vec<u8>) {
        *RAM.lock().unwrap() = [0; 0x800];
        let dir = scratch(name);
        let mut theirs = Pending::load(&dir, "Bravo");
        theirs.add(7001, "ffff", 5, true);
        assert_eq!(theirs.save(&dir), Saved::Done);
        let other = Pending::path_for(&dir, "Bravo");
        let bytes = std::fs::read(&other).unwrap();
        let mut s = start(&dir, on());
        until_ready(&mut s);
        close_cleanly(s);
        let mut s = start(&dir, off());
        until_ready(&mut s);
        earn(&mut s, first);
        close_cleanly(s);
        assert_eq!(waiting(&dir), [first]);
        (dir, other, bytes)
    }

    /// One unlock waits for the network. The next session can't read that, and another one is earned: both reach the server
    /// once it can be reached, each once, and the start after that sends nothing. Another account's are not touched.
    #[test]
    fn an_unlock_earned_after_an_unread_start_joins_the_one_from_before() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        for looks in [false, true] {
            let (dir, other, theirs) = earned_offline("unread", 5501);
            let file = Pending::path_for(&dir, "Alex");
            let was = std::fs::read(&file).unwrap();
            *RAM.lock().unwrap() = [0; 0x800];
            {
                let only = [file.clone()];
                let _fault = if looks { crate::fsutil::no_answer::reads_and_looks(&only) } else { crate::fsutil::no_answer::reads(&only) };
                let mut s = start(&dir, off());
                until_ready(&mut s);
                let notices = earn(&mut s, 5502);
                assert!(!notices.iter().any(|n| matches!(n, Notice::Unsaved(_))), "it is on the card: {notices:?}");
                close_cleanly(s);
                assert_eq!(std::fs::read(&file).unwrap(), was, "the first one's file");
            }
            assert_eq!(waiting(&dir), [5501, 5502]);
            *RAM.lock().unwrap() = [0; 0x800];
            let mock = on();
            let mut s = start(&dir, mock.clone());
            until_ready(&mut s);
            until(|| waiting(&dir).is_empty().then_some(())).expect("both sent");
            close_cleanly(s);
            assert_eq!(sent(&mock), ["5501", "5502"], "each once");
            let mock = on();
            let mut s = start(&dir, mock.clone());
            until_ready(&mut s);
            s.settle();
            close_cleanly(s);
            assert_eq!(sent(&mock), Vec::<String>::new(), "nothing is left to send");
            assert_eq!(std::fs::read(&other).unwrap(), theirs, "the other account's");
        }
    }

    /// The card is full when an unlock is earned without network: the player hears that it isn't saved, once, and it gets there
    /// by itself when there is room again, during the game or with the last try at its end. What waited before stays.
    #[test]
    fn an_unlock_a_full_card_refused_is_told_and_kept_once_there_is_room() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        for at_the_end in [false, true] {
            let (dir, other, theirs) = earned_offline("full", 5502);
            *RAM.lock().unwrap() = [0; 0x800];
            let folder = Pending::path_for(&dir, "Alex").parent().unwrap().to_path_buf();
            let off = off();
            let awards = |mock: &Mock| sent(mock).len();
            let mut s = start(&dir, off.clone());
            until_ready(&mut s);
            crate::fsutil::card_refuses(&folder, libc::ENOSPC);
            let mut notices = earn(&mut s, 5501);
            // Some more tries, all refused, and rc_client sends it again meanwhile.
            let asked = Instant::now();
            until(|| {
                s.idle();
                (awards(&off) > 1 && asked.elapsed() > KEEP_AGAIN * 4).then_some(())
            })
            .expect("sent again");
            s.settle();
            notices.extend(s.take_notices());
            assert_eq!(notices.iter().filter(|n| matches!(n, Notice::Unsaved(Trouble::Full))).count(), 1, "{notices:?}");
            assert_eq!(waiting(&dir), [5502], "not on the card, and the one from before is");
            crate::fsutil::card_works_again(&folder);
            if !at_the_end {
                until(|| (waiting(&dir) == [5501, 5502]).then_some(())).expect("kept while the game goes on");
            }
            close_cleanly(s);
            assert_eq!(waiting(&dir), [5501, 5502], "at the end: {at_the_end}");
            *RAM.lock().unwrap() = [0; 0x800];
            let mock = on();
            let mut s = start(&dir, mock.clone());
            until_ready(&mut s);
            until(|| waiting(&dir).is_empty().then_some(())).expect("both sent");
            close_cleanly(s);
            assert_eq!(sent(&mock), ["5501", "5502"]);
            assert_eq!(std::fs::read(&other).unwrap(), theirs, "the other account's");
        }
    }

    /// The server answers an unlock without confirming it: as an error with HTTP 200, by turning too many requests away, or
    /// about another achievement. Earned just now or in an earlier session, it goes on waiting until a server says yes.
    #[test]
    fn an_unlock_waits_until_the_server_really_has_it() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        struct Says(Arc<Mock>, i32, &'static str);
        impl Transport for Says {
            fn call(&self, req: &Request) -> Response {
                let answer = self.0.call(req);
                let award = offline::param(req.post_data.as_deref().unwrap_or_default(), "r") == Some("awardachievement");
                if award { Response { status: self.1, body: self.2.into() } } else { answer }
            }
        }
        for (status, body) in [
            (200, r#"{"Success":false,"Error":"Something went wrong"}"#),
            (429, r#"{"Success":false,"Error":"Too many requests"}"#),
            (200, r#"{"Success":true,"AchievementID":5502}"#),
        ] {
            *RAM.lock().unwrap() = [0; 0x800];
            let dir = scratch("unconfirmed");
            let mock = on();
            let mut s = start_with(&dir, Box::new(Says(mock.clone(), status, body)), None);
            until_ready(&mut s);
            earn(&mut s, 5501);
            until(|| (!sent(&mock).is_empty()).then_some(())).expect("sent");
            close_cleanly(s);
            assert_eq!(waiting(&dir), [5501], "{status} {body}: earned in this session");
            *RAM.lock().unwrap() = [0; 0x800];
            let mock = on();
            let mut s = start_with(&dir, Box::new(Says(mock.clone(), status, body)), None);
            until_ready(&mut s);
            until(|| (!sent(&mock).is_empty()).then_some(())).expect("sent again");
            close_cleanly(s);
            assert_eq!(waiting(&dir), [5501], "{status} {body}: from an earlier session");
            let mock = on();
            let mut s = start(&dir, mock.clone());
            until_ready(&mut s);
            until(|| waiting(&dir).is_empty().then_some(())).expect("confirmed");
            close_cleanly(s);
            assert_eq!(sent(&mock), ["5501"], "{status} {body}");
        }
    }
}
