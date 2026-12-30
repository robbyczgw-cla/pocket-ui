//! Part of the pocket-ui binary: the App's side of `pocket_ui::web` and `pocket_ui::web_page`. Settings > Web
//! companion, starting and stopping the server, and the edits browsers ask for.
//!
//! The server runs on threads of its own (`web::server`). The App only stores what they read (whether a game runs,
//! what is playing, Curator's index) in `web::Shared`, a comparison per loop turn (`web_sync`), and applies the edits
//! that arrive as `UserEvent::Web`, each with the same functions a press on the Pocket uses.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use pocket_ui::gfx::Canvas;
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::startup::Later;
use pocket_ui::text::Face;
use pocket_ui::touch::Area;
use pocket_ui::web::{self, Edit, NowPlaying, Prefs, Shared};
use pocket_ui::web_page::{self, Action, Paired, View, WebPage};

use super::{App, SettingsPage, UserEvent, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD};

/// The name in the Settings list, to come back to.
pub(crate) const SETTINGS_NAME: &str = "Web companion";

/// What the page says while the companion is off: what switching it on gives and where it works (the home Wi-Fi, or
/// Tailscale; since 0.5 it no longer needs Tailscale).
const OFF_NOTE: &str = "Turn on to browse your library in any browser on your Wi-Fi or Tailscale. The URL appears here.";
/// On, but neither the Wi-Fi nor Tailscale is connected.
const WAITING: &str = "Waiting for Wi-Fi";
const WAITING_NOTE: &str = "It listens on your Wi-Fi and on Tailscale. Connect to Wi-Fi (Settings › Connections › Wi-Fi) or switch Tailscale on.";
/// The note under the address, by "Your Tailscale devices".
const NOTE_OPEN: &str = "Wi-Fi browsers need a code; your Tailscale devices skip it. Unencrypted on Wi-Fi (home use only). Pauses while gaming.";
const NOTE_CODE: &str = "Every browser needs a code. Unencrypted on Wi-Fi (home use only). Pauses while gaming.";
/// [`OFF_NOTE`] in the dArkOS port, which has no Tailscale.
const OFF_NOTE_DARKOS: &str = "Turn on to browse your library in any browser on your Wi-Fi. The URL appears here.";
/// [`WAITING_NOTE`] in the dArkOS port: no Tailscale there (`darkos::LEAVES_OUT`); Wi-Fi's row shows dArkOS's connection.
const WAITING_NOTE_DARKOS: &str = "It listens on your Wi-Fi. Set up Wi-Fi in dArkOS; Settings › Connections › Wi-Fi shows the connection.";
/// Android's handheld view: Android joins the network itself, there is no Tailscale to listen on (`web::net::plan_android`)
/// and no row of ours names the Wi-Fi there (`app_settings_groups` "android_pages_name_nothing_only_linux_has").
const OFF_NOTE_ANDROID: &str = "Turn on to browse your library in any browser on your home network. The URL appears here.";
const WAITING_NOTE_ANDROID: &str = "It listens on your home network. Connect to a network in Android's settings.";
const NOTE_ANDROID: &str = "Every browser needs a code. Unencrypted, so use it on your home network only. Pauses while gaming.";
/// The same on a handheld without Wi-Fi (`device::no_wifi_chip`): no Wi-Fi to wait for or to warn about; it needs a
/// network all the same (`device::NEEDS_NETWORK`, for the Off and Waiting notes).
const WAITING_NO_WIFI: &str = "Waiting for a network";
const NOTE_OPEN_NO_WIFI: &str = "Other browsers need a code; your Tailscale devices skip it. Pauses while gaming.";
const NOTE_CODE_NO_WIFI: &str = "Every browser needs a code. Pauses while gaming.";

/// The server starts this long after pocket-ui did, when it is on: never in the way of the first frame.
const START_AFTER: Duration = Duration::from_secs(3);

/// News for the App from the server's threads.
#[derive(Debug)]
pub(crate) enum Event {
    /// A browser asks for a change; the answer goes back on the channel.
    Edit(Edit, web::EditReply),
    /// Something the Settings page shows changed (paired, listening).
    Changed,
    /// Android put the view in front (true) or behind (false: Home, another app, the screen off). In the background
    /// nothing listens; back in front it listens again when it is on (`HandheldActivity.onResume`/`onPause`).
    InFront(bool),
}

/// The shelf a browser means: at `index` with the name `was`, and no other shelf of that name (names written before
/// they had to differ). A shelf that moved, was renamed or shares its name is never the one changed.
pub(crate) fn shelf_named(prefs: &pocket_ui::curator::prefs::Prefs, index: usize, was: &str) -> Result<usize, String> {
    let changed = || "That shelf changed on the Pocket. Reload the page.".to_string();
    let shelf = prefs.shelves.get(index).ok_or_else(changed)?;
    if shelf.name != was {
        return Err(changed());
    }
    if prefs.shelf_name_taken(was, Some(index)) {
        return Err("Two shelves have that name. Rename one on the Pocket first.".into());
    }
    Ok(index)
}

/// Applies one edit a browser asked for, unless the request already gave up on it: the claim comes before any change,
/// so an edit the browser was told failed is never applied afterwards. A new game list from an upload is taken all the
/// same: the upload is done, and no browser waits on that answer. None: the edit was dropped.
pub(crate) fn take_edit(edit: Edit, reply: &web::EditReply, apply: impl FnOnce(Edit) -> Result<(), String>) -> Option<Result<(), String>> {
    if !reply.claim() && !matches!(edit, Edit::LibraryChanged(_) | Edit::MigrationBundleRestored) {
        eprintln!("web: an edit came after its browser gave up; not applied");
        return None;
    }
    let result = apply(edit);
    let _ = reply.send(result.clone());
    Some(result)
}

enum AccountEffect {
    Romm(Option<pocket_ui::romm_pairing::Verified>),
    Achievements,
    Pictures { signed_in: bool },
}

/// Save first. Only the account that changed loses its previous jobs and cached results.
fn apply_account(
    change: web::accounts::Change,
    data: &Path,
    achievements: &mut super::app_achievements::AchievementsUi,
    pictures: &mut super::app_screenscraper::ScreenScraperUi,
    permission: Option<u64>,
) -> Result<AccountEffect, String> {
    use web::accounts::Change;
    if let Change::ScreenScraper(Some((_, _, checked))) = &change {
        if !pictures.row.on || permission != Some(*checked) {
            return Err(web::accounts::SCREENSCRAPER_OFF.into());
        }
    }
    match change.save(data, App::remove_achievements_account)? {
        Change::Romm(edit) => Ok(AccountEffect::Romm(edit.verified)),
        Change::RetroAchievements(account) => {
            achievements.web_account(account);
            Ok(AccountEffect::Achievements)
        }
        Change::ScreenScraper(login) => {
            let (user, today) = login.map_or((None, (0, 0)), |(login, today, _)| (Some(login.user.clone()), today));
            let signed_in = user.is_some();
            pictures.account_changed(user, today);
            Ok(AccountEffect::Pictures { signed_in })
        }
    }
}

/// What the App keeps of the web companion.
pub(crate) struct WebUi {
    prefs: Prefs,
    data_dir: PathBuf,
    es_systems: PathBuf,
    /// Made when the server first starts or the page first opens.
    shared: Option<Arc<Shared>>,
    server: Option<web::server::Server>,
    pub(crate) page: Option<WebPage>,
    /// What `publish` last stored, to store only changes.
    seen_game: Option<PathBuf>,
    seen_private: bool,
    seen_update: Option<web::updates::UpdateSnapshot>,
    /// When a start failed: the next try waits [`RETRY_AFTER`] (never one per frame).
    failed_at: Option<Instant>,
    /// An upload added games: the library as the server read it, taken over at the next quiet moment.
    library_pending: Option<web::Systems>,
    /// The Lens builder's saves and the shelves' numbers.
    desk: web::lens::Desk,
    /// Where uploads go and where it listens: the device's own (tests put temporary folders and 127.0.0.1 here).
    roots: web::files::Roots,
    listen: Option<Vec<web::net::Listen>>,
    /// Android has the view behind another app or the screen off: nothing listens until it is in front again.
    background: bool,
}

/// Android has the view behind another app or the screen off (`App::web_in_front`): the truth every loop turn takes
/// over (`web_sync`), also when the companion's choices were still being read as the view went.
static VIEW_BEHIND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Android: the view is in the background. Nothing may start listening then (this companion, Pocket Sync).
pub(crate) fn view_behind() -> bool {
    VIEW_BEHIND.load(Ordering::SeqCst)
}

// A server runs only in a companion that was read: `turn` and `set_prefs` start it, and what was read stays. So none of
// these three has to wait for the read (`startup::Later`): not there yet means no server and no upload.

/// A browser is sending files now. The device stays awake for it.
fn upload_running(web: &Later<WebUi>) -> bool {
    web.loaded().is_some_and(|w| w.server.is_some() && w.shared.as_ref().is_some_and(|s| s.transfer(Instant::now()).0.is_some_and(|t| !t.finished)))
}

/// Stops the server when there is one; never reads the companion's choices just for that.
fn stop_if_there(web: &mut Later<WebUi>) {
    if web.loaded().is_some() {
        web.get_mut().stop();
    }
}

/// Android moved the view in front or behind.
fn view_moved(web: &mut Later<WebUi>, front: bool) {
    // First, whether the companion was read or not: `WebUi::load` and every loop turn go by it.
    VIEW_BEHIND.store(!front, Ordering::SeqCst);
    if web.loaded().is_none() {
        return;
    }
    let w = web.get_mut();
    if w.background == front {
        println!("web: view {}", if front { "in front, listening again when on" } else { "behind, not listening" });
    }
    w.set_in_front(front);
}

/// A start that failed is tried again this much later.
const RETRY_AFTER: Duration = Duration::from_secs(30);

/// The game on screen, as `WebUi::publish` takes it from the App.
#[derive(Clone, Copy)]
pub(crate) struct Playing<'a> {
    pub system: &'a str,
    pub name: &'a str,
    pub path: &'a Path,
    pub started: Instant,
}

impl WebUi {
    pub fn load(data_dir: &Path, es_systems: &Path) -> WebUi {
        WebUi {
            prefs: Prefs::load(data_dir),
            data_dir: data_dir.to_path_buf(),
            es_systems: es_systems.to_path_buf(),
            shared: None,
            server: None,
            page: None,
            seen_game: None,
            seen_private: false,
            seen_update: None,
            failed_at: None,
            library_pending: None,
            desk: web::lens::Desk::default(),
            roots: web::files::Roots::default(),
            listen: None,
            background: view_behind(),
        }
    }

    fn shared(&mut self) -> Arc<Shared> {
        self.shared.get_or_insert_with(|| Shared::new(self.data_dir.clone(), self.es_systems.clone(), self.prefs)).clone()
    }

    /// Whether the server should be started now: on, not running, the Pocket up for [`START_AFTER`], and no failed
    /// start in the last [`RETRY_AFTER`].
    fn due(&self, since_start: Duration) -> bool {
        self.prefs.enabled && !self.background && self.server.is_none() && since_start >= START_AFTER && self.failed_at.is_none_or(|t| t.elapsed() >= RETRY_AFTER)
    }

    /// Starts the server (once): `install` puts the App's ends into the shared state first. Never calls back into
    /// the App's loop functions (`web_sync` once recursed into this).
    fn start(&mut self, install: impl FnOnce(&Shared)) {
        if self.server.is_some() {
            return;
        }
        let shared = self.shared();
        install(&shared);
        // `publish` stores the game and the screen afresh.
        self.seen_game = None;
        self.seen_private = false;
        self.seen_update = None;
        *shared.problem.lock().unwrap() = None;
        let ctx = web::api::Ctx::new(shared.clone(), self.roots.clone(), Box::new(web::net::LocalApi::default()));
        match web::server::Server::start(ctx, self.listen.clone()) {
            Ok(s) => {
                println!("web: companion on");
                self.server = Some(s);
                self.failed_at = None;
            }
            Err(e) => {
                eprintln!("web: can't start: {e}");
                *shared.problem.lock().unwrap() = Some(format!("It could not start: {e}."));
                self.failed_at = Some(Instant::now());
            }
        }
    }

    fn stop(&mut self) {
        if let Some(s) = self.server.take() {
            s.stop();
            println!("web: companion off");
        }
        if let Some(shared) = &self.shared {
            *shared.pairing.lock().unwrap() = None;
        }
    }

    /// One loop turn of the App (`App::web_sync` calls exactly this): starts the server when it is due, then stores
    /// what changed for it. Starting never comes back here (the old `web_start` called `web_sync`, which
    /// called `web_start` again, until the stack ran out).
    fn turn(&mut self, since_start: Duration, install: impl FnOnce(&Shared), game: Option<Playing>, private: bool) {
        if !self.prefs.enabled || self.background {
            return;
        }
        if self.server.is_none() {
            if !self.due(since_start) {
                return;
            }
            self.start(install);
        }
        self.publish(game, private);
    }

    /// Stores what changed for the server: the game, whether the screen shows something private.
    /// Comparisons only when nothing changed; nothing at all while the server is not running.
    fn publish(&mut self, game: Option<Playing>, private: bool) {
        let Some(shared) = self.shared.clone().filter(|_| self.server.is_some()) else { return };
        if game.map(|g| g.path) != self.seen_game.as_deref() {
            shared.game_running.store(game.is_some(), Ordering::Relaxed);
            if game.is_some() {
                shared.games_started.fetch_add(1, Ordering::Relaxed);
            }
            *shared.now_playing.lock().unwrap() = game.as_ref().map(|r| NowPlaying {
                system: r.system.to_string(),
                name: r.name.to_string(),
                path: r.path.to_path_buf(),
                since: pocket_ui::recents::now_secs().saturating_sub(r.started.elapsed().as_secs()),
            });
            self.seen_game = game.map(|g| g.path.to_path_buf());
        }
        if private != self.seen_private {
            shared.screen_private.store(private, Ordering::Relaxed);
            self.seen_private = private;
        }
    }

    /// Curator's index and the smart shelves for the server (`web::lens`). New games from an upload that wait count as
    /// waiting too.
    fn publish_curator(&mut self, now: web::lens::Now) {
        let waiting = now.waiting || self.library_pending.is_some();
        let shared = self.shared();
        self.desk.publish(&shared, &web::lens::Now { waiting, ..now });
    }

    /// Publishes the current software update snapshot to `Shared::update` only when something changed.
    fn publish_update(&mut self, snap: web::updates::UpdateSnapshot) {
        let Some(shared) = self.shared.clone().filter(|_| self.server.is_some()) else { return };
        if self.seen_update.as_ref() != Some(&snap) {
            *shared.update.lock().unwrap() = snap.clone();
            self.seen_update = Some(snap);
        }
    }

    /// Makes a pairing code. The screen counts as private before the code is there: no screenshot ever shows it
    /// (`publish` says so every loop turn too).
    fn start_pairing(&mut self) {
        let shared = self.shared();
        shared.screen_private.store(true, Ordering::Relaxed);
        self.seen_private = true;
        match web::auth::Pairing::new() {
            Ok(p) => *shared.pairing.lock().unwrap() = Some(p),
            Err(e) => eprintln!("web: no pairing code: {e}"),
        }
    }

    /// Android moved the view in front or behind: behind, the server stops (its sockets close at once, a pairing code
    /// goes); in front again, the next loop turn starts it when it is on, without waiting for a failed start's retry.
    fn set_in_front(&mut self, front: bool) {
        if self.background == !front {
            return;
        }
        self.background = !front;
        if front {
            self.failed_at = None;
        } else {
            self.stop();
        }
    }

    /// New choices from the Settings page: saved, and the server started or stopped as they say.
    fn set_prefs(&mut self, prefs: Prefs, install: impl FnOnce(&Shared)) -> bool {
        let was = self.prefs;
        let saved = prefs.save(&self.data_dir);
        self.prefs = prefs;
        let shared = self.shared();
        *shared.prefs.lock().unwrap() = prefs;
        if prefs.trust_tailnet != was.trust_tailnet {
            // Who was let in by Tailscale is asked again.
            shared.trust_changed();
        }
        if prefs.enabled && !was.enabled {
            self.failed_at = None;
            if !self.background {
                self.start(install);
            }
        } else if !prefs.enabled && was.enabled {
            self.stop();
        }
        saved
    }
}

/// The App's ends of the server: edits and news come back to the event loop as `UserEvent::Web`.
fn install(proxy: &winit::event_loop::EventLoopProxy<UserEvent>, shared: &Shared, screenscraper: bool) {
    shared.set_screenscraper_enabled(screenscraper);
    let (edits, notice) = (proxy.clone(), std::sync::Mutex::new(proxy.clone()));
    *shared.edits.lock().unwrap() = Some(Box::new(move |e, reply| edits.send_event(UserEvent::Web(Event::Edit(e, reply))).is_ok()));
    *shared.notice.lock().unwrap() = Some(Box::new(move || {
        let _ = notice.lock().unwrap().send_event(UserEvent::Web(Event::Changed));
    }));
}

impl App {
    /// Publish at the toggle itself, before writing Settings or starting a download.
    pub(crate) fn web_screenscraper_changed(&self, on: bool) {
        if let Some(shared) = self.web.loaded().and_then(|w| w.shared.as_ref()) {
            shared.set_screenscraper_enabled(on);
        }
    }

    /// A game was hidden, shown again or deleted on the Pocket: the server reads its game list again at the next
    /// request (`Shared::library_changed`), so the companion never lists a hidden game.
    pub(crate) fn web_library_changed(&self) {
        if let Some(shared) = self.web.loaded().and_then(|w| w.shared.as_ref()) {
            shared.library_changed();
        }
    }

    /// Text for the Settings list: "On >" / "Off >".
    pub(crate) fn web_list_value(&self) -> String {
        self.web.shown().map_or_else(|| ">".into(), |w| format!("{} >", web_page::on_off(w.prefs.enabled)))
    }

    /// Builds a read-only update snapshot from `App.updates` for `GET /api/update`.
    fn web_update_snapshot(&self) -> web::updates::UpdateSnapshot {
        use super::{UpdateOutcome, UpdatePhase, UpdateTask};
        use web::updates::{UpdateSnapshot, UpdateState};
        let avail = self.updates.app_available();
        let (state, step, percent) = match &self.updates.phase {
            UpdatePhase::Running(job) => match &job.task {
                UpdateTask::Check | UpdateTask::CheckCard => (UpdateState::Checking, None, None),
                UpdateTask::App { .. } => match self.updates.app_step() {
                    Some((s, frac)) => {
                        let st = match s {
                            pocket_ui::update::Step::Downloading => UpdateState::Downloading,
                            pocket_ui::update::Step::Unpacking => UpdateState::Unpacking,
                            pocket_ui::update::Step::Installing => UpdateState::Installing,
                            pocket_ui::update::Step::Restarting => UpdateState::Restarting,
                        };
                        (st, Some(s.number() as u8), Some((frac * 100.0).round().clamp(0.0, 100.0) as u8))
                    }
                    None => (UpdateState::Downloading, Some(1), Some(0)),
                },
                UpdateTask::System { .. } => (UpdateState::Installing, None, None),
            },
            UpdatePhase::Finished(r) => match r.outcome {
                UpdateOutcome::Installed => (UpdateState::Restarting, Some(4), Some(100)),
                UpdateOutcome::Failed => (UpdateState::Failed, None, None),
                UpdateOutcome::Checked | UpdateOutcome::OsStaged => (UpdateState::Idle, None, None),
            },
            UpdatePhase::Idle | UpdatePhase::Confirming => (UpdateState::Idle, None, None),
        };
        let checked = self.updates.manifest.is_some() || matches!(self.updates.phase, UpdatePhase::Finished(_));
        UpdateSnapshot {
            current: pocket_ui::update::shown_version().to_string(),
            available: avail.map(|r| r.version.clone()),
            notes: avail.and_then(|r| (!r.notes.trim().is_empty()).then(|| r.notes.clone())),
            size: avail.map(|r| r.size),
            release_build: self.updates.release_build(),
            android: super::app_update_hint::ANDROID_APK,
            state,
            step,
            percent,
            message: self.updates.message.clone(),
            low_battery: pocket_ui::update_hint::battery_warning(pocket_ui::status_corner::status().battery),
            checked,
        }
    }

    /// Stores the game, Curator's index and whether the screen is private (any Settings page: the pairing code,
    /// passwords, keys; the first-start steps: Wi-Fi passwords) for the server.
    fn web_publish(&mut self) {
        let game = self.running.as_ref().map(|r| Playing { system: &r.system, name: &r.name, path: &r.path, started: r.started });
        let private = self.settings_page.is_some() || self.setup.is_some();
        self.web.get_mut().publish(game, private);
        self.web_publish_curator();
        let update = self.web_update_snapshot();
        self.web.get_mut().publish_update(update);
    }

    /// Stores Curator's index and the smart shelves for the server when they changed.
    fn web_publish_curator(&mut self) {
        let now = web::lens::Now {
            index: self.curator.index.as_ref(),
            prefs: &self.curator.prefs,
            playing: self.running.is_some() || self.pending_launch.is_some() || self.launch_at.is_some(),
            waiting: self.library_pending().is_some(),
            restoring: self.settings_replaced(),
        };
        self.web.get_mut().publish_curator(now);
    }

    /// The Lens builder's save, or its question about one. A shelf it wrote is shown at once, as after an edit on the Pocket.
    fn web_lens(&mut self, ask: &web::lens::Ask) {
        self.web_publish_curator();
        let before = self.curator.prefs.shelves.clone();
        let web = self.web.get_mut();
        let shared = web.shared();
        let (outcome, written) = web.desk.answer(&ask.question, &shared, &mut self.curator.prefs, &self.data_dir);
        ask.answer(outcome);
        let Some(web::lens::Written { before: at, now }) = written else { return };
        // A shelf with new filters and a new name would be another one to whatever holds it by its place
        // (`curator::prefs::shelves_moved`): they follow in two steps.
        let after = &self.curator.prefs.shelves;
        if let Some(old) = at.map(|i| &before[i]).filter(|old| old.name != after[now].name && old.lens != after[now].lens) {
            let after = after.clone();
            self.curator.prefs.shelves[now].name.clone_from(&old.name);
            let halfway = self.curator.prefs.shelves.clone();
            self.curator_follow_shelves(&before);
            self.curator.prefs.shelves = after;
            self.curator_follow_shelves(&halfway);
        } else {
            self.curator_follow_shelves(&before);
        }
    }

    /// Called every loop turn (`about_to_wait`): starts the server once the Pocket is up, and stores what changed
    /// for it. Comparisons only, when nothing changed.
    pub(crate) fn web_sync(&mut self) {
        // Read on a thread after the first frame (`startup::Later`): nothing to start before it is there.
        if !self.web.loaded().is_some_and(|w| w.prefs.enabled) {
            return;
        }
        let behind = view_behind();
        if self.web.get().background != behind {
            self.web.get_mut().set_in_front(!behind);
        }
        // Before the server starts: its first answer has the shelves.
        self.web_publish_curator();
        let since = self.started.elapsed();
        let game = self.running.as_ref().map(|r| Playing { system: &r.system, name: &r.name, path: &r.path, started: r.started });
        let private = self.settings_page.is_some() || self.setup.is_some();
        let proxy = &self.proxy;
        self.web.get_mut().turn(since, |s| install(proxy, s, self.screenscraper.row.on), game, private);
        if self.web.get().server.is_none() {
            return;
        }
        let update = self.web_update_snapshot();
        self.web.get_mut().publish_update(update);
        // New games from an upload: the list the server read (on its thread) goes in on Home or the Settings list,
        // never in a game; nothing is read from the card here.
        if self.web.get().library_pending.is_some() && self.library_swap_allowed() && (self.screen == super::Screen::Home && self.settings_page.is_none() || matches!(self.settings_page, Some(SettingsPage::List(_) | SettingsPage::Web))) {
            if let Some(web::Systems(systems)) = self.web.get_mut().library_pending.take() {
                println!("web: new games from an upload");
                // The same game stays selected: the new list's numbers may mean another one (as `library_apply_pending`).
                let was = super::app_library::KeepSelection::note(&self.items, self.sel, &self.systems);
                let in_front = self.big_in_front();
                self.library_replace_systems(Arc::unwrap_or_clone(systems));
                // The next start shows them from the cache (`library_cache`), written on a thread.
                pocket_ui::library_cache::store_soon(&self.data_dir, &self.es_systems, self.systems.clone());
                self.covers.clear();
                self.rebuild();
                was.restore(&self.items, &self.systems, &mut self.sel, &mut self.prev_sel);
                self.big_keep_part(in_front);
                self.auto_covers("games uploaded");
            }
        }
    }

    pub(crate) fn web_event(&mut self, e: Event) {
        match e {
            Event::Edit(edit, reply) => {
                // Switched off meanwhile: what was still on its way is not applied.
                let on = self.web.get().server.is_some();
                if take_edit(edit, &reply, |edit| {
                    let done = if on { self.web_apply(edit) } else { Err("The web companion is off.".into()) };
                    // Before the browser hears: what it asks next has the change.
                    self.web_publish_curator();
                    done
                })
                .is_some() {
                    self.request_redraw();
                }
            }
            Event::InFront(front) => self.web_in_front(front),
            Event::Changed => {
                if self.web.get().page.is_some() {
                    self.web_page_refresh();
                    self.request_redraw();
                }
            }
        }
    }

    /// A browser's change, done as the Pocket's own button would do it.
    pub(crate) fn web_apply(&mut self, e: Edit) -> Result<(), String> {
        let io = |r: std::io::Result<()>| r.map_err(|e| format!("The Pocket could not save it: {e}"));
        match e {
            Edit::Favorite { system, name, path, on } => {
                // Saved before it counts: a write the card refuses is the browser's error, and the shelf keeps its star.
                let changed = self.favorites.set_saved(&system, &name, &path, on).map_err(|e| format!("The Pocket could not save it: {e}"))?;
                if changed {
                    self.curator.touch();
                    self.rebuild_after_favorites_change();
                }
                Ok(())
            }
            Edit::Status { path, status } => {
                io(self.library.set_status(&path, status))?;
                self.curator.touch();
                Ok(())
            }
            Edit::Note { path, note } => {
                let res = io(self.library.set_note(&path, &note));
                if res.is_ok() {
                    self.live_guide_invalidate();
                }
                res
            }
            Edit::Rating { path, rating } => {
                io(self.library.set_rating(&path, rating))?;
                self.curator.touch();
                Ok(())
            }
            Edit::Cover { system, rom, png } => {
                use super::app_cover_pick::NotChanged;
                self.set_custom_cover(&system, &rom, png.as_deref()).map_err(|e| match e {
                    NotChanged::Running => "A game is running. Change the cover once it ends.".to_string(),
                    NotChanged::Gone => "That game is not on the Pocket any more.".to_string(),
                    NotChanged::Io(e) => format!("The Pocket could not save it: {e}"),
                })
            }
            Edit::RenameShelf { index, was, name } => {
                let name: String = name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(pocket_ui::curator::prefs::SHELF_NAME_MAX).collect();
                if name.is_empty() {
                    return Err("Give the shelf a name.".into());
                }
                let index = shelf_named(&self.curator.prefs, index, &was)?;
                if self.curator.prefs.shelf_name_taken(&name, Some(index)) {
                    return Err("Another shelf has that name. Pick another one.".into());
                }
                let before = self.curator.prefs.shelves.clone();
                self.curator.prefs.shelves[index].name = name;
                self.curator_prefs_changed(before)
            }
            Edit::DeleteShelf { index, was } => {
                let index = shelf_named(&self.curator.prefs, index, &was)?;
                let before = self.curator.prefs.shelves.clone();
                self.curator.prefs.shelves.remove(index);
                self.curator_prefs_changed(before)
            }
            Edit::Preferred { work, path } => {
                io(self.library.set_preferred(&work, &path))?;
                self.curator.touch();
                Ok(())
            }
            Edit::LibraryChanged(systems) => {
                self.web.get_mut().library_pending = Some(systems);
                Ok(())
            }
            // --- Photo album, screenshots, and updates (web07-album-update) ---
            Edit::DeleteAlbumPhoto { system, rom, file } => {
                if self.running.is_some() || self.pending_launch.is_some() || self.launch_at.is_some() {
                    return Err("A game is running. Quit the game before deleting photos.".into());
                }
                let (dir, deleted) = web::media::apply_delete_photo(&self.data_dir, &system, &rom, &file)?;
                if let Some(open) = self.card.as_mut() {
                    if let Some(data) = open.card.data.album.as_mut().filter(|a| a.dir == dir) {
                        data.photos.retain(|p| p.file != deleted);
                        if let Some(bx) = open.card.boxed.as_mut() {
                            bx.album_pics.remove(&deleted);
                        }
                    }
                }
                Ok(())
            }
            Edit::DeleteScreenshot { system, game, at } => {
                if self.running.is_some() || self.pending_launch.is_some() || self.launch_at.is_some() {
                    return Err("A game is running. Quit the game before deleting screenshots.".into());
                }
                web::media::apply_delete_shot(&self.web.get().roots.screenshots, &system, &game, &at)
            }
            Edit::DeleteGame { system, path, with_saves } => self.delete_game(system, path, with_saves),
            Edit::CheckUpdate => {
                if self.running.is_some() || self.pending_launch.is_some() || self.launch_at.is_some() {
                    return Err("A game is running. Quit the game before checking for updates.".into());
                }
                if self.updates.is_busy() {
                    return Err("An update check or install is already running.".into());
                }
                self.update_action(super::UpdateAction::Check);
                self.web_publish();
                Ok(())
            }
            Edit::InstallUpdate { version } => {
                if self.running.is_some() || self.pending_launch.is_some() || self.launch_at.is_some() {
                    return Err("A game is running. Quit the game before updating.".into());
                }
                if self.updates.is_busy() {
                    return Err("An update is already running.".into());
                }
                if !self.updates.release_build() {
                    return Err(pocket_ui::update::DEVELOPMENT_BUILD.into());
                }
                if !self.updates.app_available().is_some_and(|r| r.version == version) {
                    return Err("That update is not available any more. Check again.".into());
                }
                self.update_action(super::UpdateAction::InstallNow);
                self.web_publish();
                Ok(())
            }
            Edit::ThemeChanged { slug, activate } => {
                if self.running.is_some() || self.pending_launch.is_some() || self.launch_at.is_some() {
                    return Err("A game is running. Try again after quitting.".into());
                }
                self.reload_custom_themes(if activate { slug.as_deref() } else { None });
                Ok(())
            }
            Edit::FramesChanged => {
                if self.running.is_some() || self.pending_launch.is_some() || self.launch_at.is_some() {
                    return Err("A game is running. Try again after quitting.".into());
                }
                Ok(())
            }
            Edit::Account(change) => {
                if self.running.is_some() || self.pending_launch.is_some() || self.launch_at.is_some() {
                    return Err(web::accounts::GAME_RUNNING.into());
                }
                let permission = self.web.get().shared.as_ref().and_then(|s| s.screenscraper_permission());
                match apply_account(*change, &self.data_dir, self.achievements.get_mut(), &mut self.screenscraper, permission)? {
                    AccountEffect::Romm(verified) => self.romm_account_changed(verified),
                    AccountEffect::Achievements => {
                        self.frozen_refresh();
                        self.second_redraw();
                    }
                    AccountEffect::Pictures { signed_in } => {
                        if signed_in {
                            self.auto_screenscraper("signed in");
                        }
                        self.screenscraper_show();
                    }
                }
                Ok(())
            }
            Edit::Lens(ask) => {
                self.web_lens(&ask);
                Ok(())
            }
            Edit::MigrationBundleRestored => self.reload_after_migration_bundle(),
        }
    }

    // --- Settings > Connections > Web companion ------------------------------------------------------------------------------

    pub(crate) fn open_web(&mut self) -> Option<SettingsPage> {
        self.web.get_mut().page = Some(WebPage::new(self.web.get().prefs));
        self.web_page_refresh();
        Some(SettingsPage::Web)
    }

    /// A browser is sending files to the web companion now (bytes moved in the last seconds, `Shared::transfer`).
    pub(crate) fn web_upload_running(&self) -> bool {
        upload_running(&self.web)
    }

    /// The page's lists from the shared state: paired browsers, addresses, the code's time left.
    fn web_page_refresh(&mut self) {
        let shared = self.web.get_mut().shared();
        let browsers: Vec<Paired> = shared
            .sessions
            .lock()
            .unwrap()
            .browsers
            .iter()
            .rev()
            .map(|b| Paired { id: b.id.clone(), name: b.name.clone(), when: web_page::short_date(b.paired) })
            .collect();
        let listening = shared.listening.lock().unwrap().clone();
        let lan = shared.lan.lock().unwrap().clone();
        let lan_name = shared.lan_name.lock().unwrap().clone();
        let name = shared.tailnet_name.lock().unwrap().clone();
        let pairing = shared.pairing.lock().unwrap().clone();
        let running = self.web.get().server.is_some();
        let problem = shared.problem.lock().unwrap().clone();
        let Some(page) = self.web.get_mut().page.as_mut() else { return };
        (page.transfer, page.transfer_wake) = if running { shared.transfer(Instant::now()) } else { (None, None) };
        page.problem = problem.filter(|_| page.prefs.enabled);
        page.browsers = browsers;
        if let View::Browsers { sel, .. } = &mut page.view {
            *sel = (*sel).min(page.browsers.len().saturating_sub(1));
        }
        // The card's userspace Tailscale (the Brick's own card, BaseOS): that socket is on 127.0.0.1, the address to open is the
        // node's (shown once it is known).
        #[cfg(feature = "brick")]
        let userspace = pocket_ui::remote::own_card();
        #[cfg(not(feature = "brick"))]
        let userspace = false;
        page.addresses = if running { page_addresses(&listening, &lan, lan_name.as_deref(), name.as_deref(), userspace) } else { Vec::new() };
        page.address = page.addresses.first().cloned();
        match pairing {
            Some(p) if !p.expired(Instant::now()) => {
                page.code = Some(p.code.clone());
                page.code_left = p.until.saturating_duration_since(Instant::now()).as_secs();
            }
            _ => {
                // Used, run out or five wrong tries: the code goes from the screen.
                if page.view == View::Pairing && page.code.is_some() {
                    page.view = View::List;
                }
                page.code = None;
            }
        }
    }

    pub(crate) fn web_input(&mut self, b: Button) -> Option<SettingsPage> {
        let back = Some(super::settings_back(SETTINGS_NAME));
        let Some(page) = self.web.get_mut().page.as_mut() else { return back };
        let action = page.press(b, CONFIRM, CANCEL);
        match action {
            Action::Nothing => {}
            Action::Close => {
                self.web.get_mut().page = None;
                if let Some(s) = &self.web.get().shared {
                    *s.pairing.lock().unwrap() = None;
                }
                return back;
            }
            Action::Save(prefs) => {
                let proxy = &self.proxy;
                if !self.web.get_mut().set_prefs(prefs, |s| install(proxy, s, self.screenscraper.row.on)) {
                    pocket_ui::ui_sound::refuse();
                }
                self.web_publish();
                self.web_page_refresh();
            }
            Action::StartPairing => {
                self.web.get_mut().start_pairing();
                self.web_page_refresh();
            }
            Action::StopPairing => {
                *self.web.get_mut().shared().pairing.lock().unwrap() = None;
                self.web_page_refresh();
            }
            Action::Revoke(id) => {
                let ok = self.web.get_mut().shared().sessions.lock().unwrap().revoke(&id);
                if !ok {
                    pocket_ui::ui_sound::refuse();
                }
                self.web_page_refresh();
            }
        }
        Some(SettingsPage::Web)
    }

    /// The pairing code counts down on screen: a frame a second while it shows (and the page notices when it ran out).
    pub(crate) fn web_wake(&mut self, now: Instant) -> Option<Instant> {
        if self.settings_page != Some(SettingsPage::Web) || self.web.get().server.is_none() { return None; }
        let page = self.web.get().page.as_ref()?;
        if page.view == View::List {
            let at = page.transfer_wake?;
            if now < at { return Some(at); }
            self.web_page_refresh();
            self.request_redraw();
            return self.web.get().page.as_ref()?.transfer_wake;
        }
        if page.view != View::Pairing {
            return None;
        }
        self.request_redraw();
        Some(now + Duration::from_secs(1))
    }

    /// Where the page stands: a change is what the menu sounds answer.
    pub(crate) fn web_row(&self) -> Option<(usize, u8, Prefs)> {
        self.web.loaded()?.page.as_ref().map(|p| {
            let kind = match p.view {
                View::List => 0,
                View::Pairing => 1,
                View::Browsers { sel, confirm } => 2 + (sel as u8) * 2 + confirm as u8,
            };
            (p.sel, kind, p.prefs)
        })
    }

    /// `--snapshot web[:off|:on|:transfer|:saved|:pair|:browsers|:revoke|:waiting|:busy|:none][:<row>]`: the page with made-up data.
    pub(crate) fn web_snapshot(&mut self, state: &str) -> bool {
        let Some(rest) = state.strip_prefix("web") else { return false };
        let mut parts = rest.trim_start_matches(':').split(':');
        let mode = parts.next().unwrap_or("");
        let row: usize = parts.next().and_then(|r| r.parse().ok()).unwrap_or(0);
        let on = mode != "off";
        let mut page = WebPage::new(Prefs { enabled: on, ..Prefs::default() });
        page.sel = row.min(page.rows.len() - 1);
        page.browsers = vec![
            Paired { id: "a1".into(), name: "Safari on iPhone (alexs-iphone)".into(), when: "21 Oct".into() },
            Paired { id: "b2".into(), name: "Firefox on Windows".into(), when: "23 Oct".into() },
        ];
        if mode == "busy" {
            page.problem = Some(web::server::why_not(&std::io::Error::from(std::io::ErrorKind::AddrInUse)));
        }
        if on && !matches!(mode, "waiting" | "busy") && pocket_ui::device::android_profile() {
            // Android: the Wi-Fi's address at port 8080, no mDNS name and no Tailscale (`web::net::plan_android`).
            let wifi: std::net::SocketAddr = "192.0.2.42:8080".parse().unwrap();
            page.addresses = page_addresses(&[wifi], &[wifi], None, None, false);
            page.address = page.addresses.first().cloned();
        } else if on && !matches!(mode, "waiting" | "busy") {
            page.addresses = page_addresses(
                &["192.0.2.42:80".parse().unwrap(), "198.51.100.34:80".parse().unwrap(), "[2001:db8::4f01:2a3b]:80".parse().unwrap()],
                &["192.0.2.42:80".parse().unwrap()],
                Some("sm8250.local"),
                Some("pocket"),
                false,
            );
            page.address = page.addresses.first().cloned();
        }
        match mode {
            "transfer" | "saved" => {
                let finished = mode == "saved";
                page.transfer = Some(web::transfer::Status {
                    name: "The Legend of Zelda - Phantom Hourglass (Europe) (En,Fr,De,Es,It).nds".into(),
                    system: "NDS".into(), bytes: if finished { 64000000 } else { 24800000 },
                    total: 64000000, per_second: 4200000, saved: if finished { 3 } else { 2 }, finished,
                });
            }
            "pair" => {
                page.view = View::Pairing;
                page.code = Some("042917".into());
                page.code_left = 287;
            }
            "browsers" => page.view = View::Browsers { sel: 1, confirm: false },
            "revoke" => page.view = View::Browsers { sel: 1, confirm: true },
            // First use: on, nobody paired yet.
            "none" => page.browsers.clear(),
            _ => {}
        }
        self.web.get_mut().page = Some(page);
        self.settings_page = Some(SettingsPage::Web);
        true
    }

    pub(crate) fn paint_web(&mut self, c: &mut Canvas) {
        let Some(page) = self.web.get_mut().page.take() else { return };
        // The code's time left, for the countdown.
        let page = if page.view == View::Pairing && self.web.get().server.is_some() {
            self.web.get_mut().page = Some(page);
            self.web_page_refresh();
            self.web.get_mut().page.take().unwrap()
        } else {
            page
        };
        c.clear(pal().void);
        match &page.view {
            View::List => self.paint_web_list(c, &page),
            View::Pairing => self.paint_web_pairing(c, &page),
            View::Browsers { sel, confirm } => self.paint_web_browsers(c, &page, *sel, *confirm),
        }
        self.web.get_mut().page = Some(page);
    }

    fn paint_web_list(&mut self, c: &mut Canvas, page: &WebPage) {
        let (pad, row, font) = (NU_PAD, pocket_ui::type_scale::row(66, 36), 36u32);
        // On a short screen (768 lines) the address, its explanation and the note keep their place above the footer.
        let row = if pocket_ui::kit::short_screen(c.h) { row * 4 / 5 } else { row };
        self.sheet_header(c, SETTINGS_NAME);
        let (top, right) = (pocket_ui::kit::header_bottom(c.h) + 12, c.w - pad);
        for (i, r) in page.rows.iter().enumerate() {
            let y = top + i as i32 * row;
            self.hits.row(Area::new(pad, y, right - pad, row), i);
            let base = y + row / 2 + pocket_ui::type_scale::mid(font);
            let name = page.label(*r);
            let selected = i == page.sel;
            let dim = matches!(r, web_page::Row::Pair) && !page.prefs.enabled;
            if selected {
                pocket_ui::kit::selection(c, pad, y, right - pad, row);
                self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD, base, pal().ink, name);
            } else {
                self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD, base, if dim { pal().quiet } else { pal().text }, name);
            }
            let value = page.value(*r);
            pocket_ui::kit::row_value(c, &mut self.text, font, right - NU_BTN_PAD, base, &value, selected);
        }
        self.hits.list(page.sel, page.rows.len(), 0.0, row as f32);

        // Where to open it, or why it isn't there yet.
        let (left, width) = (pad + NU_BTN_PAD, c.w - 2 * (pad + NU_BTN_PAD));
        let mut y = top + page.rows.len() as i32 * row + 40;
        if let Some(transfer) = &page.transfer {
            if let Some(address) = &page.address {
                let address = self.text.fit_name(Face::Body, 28, address, width);
                self.text.draw_name(c, Face::Body, 28, left, y, pal().dust, &address);
                y += pocket_ui::type_scale::line(34, 20);
            }
            y = web_page::paint_transfer(c, &mut self.text, transfer, left, y, width);
        } else {
            if page.prefs.enabled {
                self.text.draw(c, Face::Body, 24, left, y, pal().dust, "Open on your phone or computer");
            }
            y += 58;
            match (&page.address, page.prefs.enabled) {
                (Some(a), _) => {
                    let a = self.text.fit(Face::Title, 50, a, width);
                    self.text.draw(c, Face::Title, 50, left, y, pal().chalk, &a);
                    y += 48;
                    let also: Vec<&str> = page.addresses.iter().map(String::as_str).filter(|x| Some(*x) != page.address.as_deref()).take(2).collect();
                    if !also.is_empty() {
                        let line = self.text.fit(Face::Body, 26, &format!("or {}", also.join("  ·  ")), width);
                        self.text.draw(c, Face::Body, 26, left, y, pal().dust, &line);
                        y += 40;
                    }
                }
                (None, true) if page.problem.is_some() => {
                    self.text.draw(c, Face::Title, 44, left, y, pal().alert, "Not listening");
                    y += 44;
                    let why = format!("{} It tries again every 30 seconds.", page.problem.as_deref().unwrap_or_default());
                    for l in self.text.wrap_prose(Face::Body, 26, &why, width) {
                        self.text.draw(c, Face::Body, 26, left, y, pal().dust, &l);
                        y += pocket_ui::type_scale::line(26, 8);
                    }
                }
                (None, true) => {
                    let waiting = if pocket_ui::device::android_profile() { WAITING_NO_WIFI } else { pocket_ui::device::wifi_or(WAITING, WAITING_NO_WIFI) };
                    self.text.draw(c, Face::Title, 44, left, y, pal().dust, waiting);
                    y += 44;
                    for l in self.text.wrap_prose(Face::Body, 26, waiting_note(), width) {
                        self.text.draw(c, Face::Body, 26, left, y, pal().dust, &l);
                        y += pocket_ui::type_scale::line(26, 8);
                    }
                }
                (None, false) => {
                    self.text.draw(c, Face::Title, 44, left, y, pal().dust, "Off");
                    y += 44;
                    for l in self.text.wrap_prose(Face::Body, 26, off_note(), width) {
                        self.text.draw(c, Face::Body, 26, left, y, pal().dust, &l);
                        y += pocket_ui::type_scale::line(26, 8);
                    }
                }
            }
        }
        y += 16;
        // Android: every browser pairs with the code (no Tailscale devices row there).
        let note = if pocket_ui::device::android_profile() {
            NOTE_ANDROID
        } else if page.prefs.trust_tailnet {
            pocket_ui::device::wifi_or(NOTE_OPEN, NOTE_OPEN_NO_WIFI)
        } else {
            pocket_ui::device::wifi_or(NOTE_CODE, NOTE_CODE_NO_WIFI)
        };
        // Pair opens only while the companion is on, the browsers' list only with a browser in it: no A where A does nothing
        // (the row's line says why; the navigation explorer, 2026-11-07).
        let hints: &[(&str, &str)] = match page.row() {
            web_page::Row::Pair if !page.prefs.enabled => &[("B", "Back")],
            web_page::Row::Browsers if page.browsers.is_empty() => &[("B", "Back")],
            web_page::Row::Pair | web_page::Row::Browsers => &[("B", "Back"), ("A", "Open")],
            _ => &[("B", "Back"), ("A", "Change")],
        };
        // The foot first: the note stops above it, shortened with "…" (at Large text on 768 lines it ran into the hints, the Brick).
        let _ = pocket_ui::kit::footer(c, &mut self.text, &mut self.hits, hints, page.describe(page.row()), 2, pal().text);
        let foot = pocket_ui::kit::footer_reserved_top(c.h, 2);
        self.text.paragraph(c, Face::Body, 24, (left, y), width, pocket_ui::type_scale::line(24, 8), foot - 8, pal().quiet, note);
    }

    /// The code in large digits beside a QR code of the address with the code in it (the page pairs by itself).
    fn paint_web_pairing(&mut self, c: &mut Canvas, page: &WebPage) {
        let pad = NU_PAD;
        self.sheet_header(c, "Pair a browser");
        let (left, top) = (pad + NU_BTN_PAD, pocket_ui::kit::header_bottom(c.h) + 30);
        let address = page.address.clone().unwrap_or_else(|| "http://pocket".into());
        let Some(code) = page.code.clone() else {
            self.text.draw(c, Face::Title, 44, left, top + 80, pal().dust, "No code: the Pocket gave no random numbers.");
            self.nu_hints(c, &[("B", "Back")]);
            return;
        };
        // 460 px on 960 lines and more; under them (the Brick's 1024x768, painted natively with the same text sizes) the
        // Plus's share of the height: a fixed 460 cut three lines beside it with "…", how long the code holds among them.
        let qr = if c.h < 960 { 460 * c.h / 960 } else { 460 };
        super::app_sync::paint_qr(c, left, top, qr, &format!("{address}/#pair={code}"));
        pocket_ui::shares::mark("web-qr", left, top, qr, qr);
        let tx = left + qr + 50;
        let width = c.w - pad - NU_BTN_PAD - tx;
        let mut y = top + 36;
        for s in ["1.  Scan this with your phone's camera,", "     or open this address in a browser:"] {
            // As it is where it fits (the Plus), else on two lines.
            if self.text.width(Face::Body, 28, s) <= width {
                self.text.draw(c, Face::Body, 28, tx, y, pal().text, s);
            } else {
                for (i, l) in self.text.wrap_prose_at_most(Face::Body, 28, s, width, 2).iter().enumerate() {
                    y += if i > 0 { pocket_ui::type_scale::line(28, 8) } else { 0 };
                    self.text.draw(c, Face::Body, 28, tx, y, pal().text, l);
                }
            }
            y += 44;
        }
        let shown = self.text.fit(Face::Title, 37, &address, width);
        self.text.draw(c, Face::Title, 37, tx, y + 6, pal().chalk, &shown);
        y += 70;
        self.text.draw(c, Face::Body, 28, tx, y, pal().text, "2.  Type this code:");
        y += 120;
        let spaced = format!("{} {}", &code[..3], &code[3..]);
        self.text.draw(c, Face::Title, 120, tx, y, pal().chalk, &spaced);
        y += 64;
        let left_txt = format!("Valid for {}:{:02} more, for one browser.", page.code_left / 60, page.code_left % 60);
        for (i, l) in self.text.wrap_prose_at_most(Face::Body, 24, &left_txt, width, 2).iter().enumerate() {
            y += if i > 0 { pocket_ui::type_scale::line(24, 8) } else { 0 };
            self.text.draw(c, Face::Body, 24, tx, y, pal().dust, l);
        }
        y += 34;
        for l in self.text.wrap_prose(Face::Body, 24, "Five wrong tries expire the code.", width) {
            self.text.draw(c, Face::Body, 24, tx, y, pal().dust, &l);
            y += pocket_ui::type_scale::line(24, 8);
        }
        self.nu_hints(c, &[("B", "Done")]);
    }

    fn paint_web_browsers(&mut self, c: &mut Canvas, page: &WebPage, sel: usize, confirm: bool) {
        let (pad, row, font) = (NU_PAD, pocket_ui::type_scale::row(76, 34), 34u32);
        self.sheet_header(c, "Paired browsers");
        let (top, right) = (pocket_ui::kit::header_bottom(c.h) + 12, c.w - pad);
        let visible = ((pocket_ui::kit::hint_bar_top(c.h) - top - 30) / row).max(1) as usize;
        let first = super::window_start(sel, visible, page.browsers.len());
        for (i, b) in page.browsers.iter().enumerate().skip(first).take(visible) {
            let y = top + (i - first) as i32 * row;
            self.hits.row(Area::new(pad, y, right - pad, row), i);
            let base = y + row / 2 + pocket_ui::type_scale::mid(font);
            let when = format!("paired {}", b.when);
            // The name leaves the date (or "A again: revoke") its room: a long name ("Safari on iPhone (alexs-iphone)")
            // is cut with "…" before it touches it (German's "gekoppelt 21. Okt." is wider than English's).
            let side_w = self.text.width(Face::Body, 28, &when).max(self.text.width(Face::Body, 28, "A again: revoke"));
            let name_room = right - pad - 2 * NU_BTN_PAD - side_w - 24;
            if i == sel {
                pocket_ui::retro::select(c, pad, y + 4, right - pad, row - 8, (row - 8) / 2, if confirm { pal().alert } else { pal().select });
                let name = self.text.fit(Face::Body, font, &b.name, name_room);
                let fg = if confirm { pal().on_alert } else { pal().ink };
                self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD, base, fg, &name);
                let side = if confirm { "A again: revoke" } else { &when };
                self.text.draw_right(c, Face::Body, 28, right - NU_BTN_PAD, base, fg, side);
            } else {
                let name = self.text.fit(Face::Body, font, &b.name, name_room);
                self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD, base, pal().text, &name);
                self.text.draw_right(c, Face::Body, 28, right - NU_BTN_PAD, base, pal().dust, &when);
            }
        }
        self.hits.list(sel, page.browsers.len(), 0.0, row as f32);
        let hints: &[(&str, &str)] = if confirm { &[("B", "Keep"), ("A", "Revoke")] } else { &[("B", "Back"), ("A", "Revoke")] };
        let desc = if confirm { "That browser will need a new code." } else { "A revoked browser needs a new code." };
        self.nu_foot(c, hints, desc, pal().text);
    }

    /// Android moved the view in front or behind (`Event::InFront`, and `android_suspended`): the companion listens only
    /// while the view is in front. Before the companion was read, nothing listens anyway.
    pub(crate) fn web_in_front(&mut self, front: bool) {
        view_moved(&mut self.web, front);
        if self.web.loaded().is_some_and(|w| w.page.is_some()) {
            self.web_page_refresh();
            self.request_redraw();
        }
    }

    /// pocket-ui ends: the server stops first (its sockets close at once).
    pub(crate) fn web_exit(&mut self) {
        stop_if_there(&mut self.web);
    }

    /// Live companion URL for the in-game table (`/table`) when the web companion is listening, else None.
    pub(crate) fn web_table_url(&self) -> Option<String> {
        if let Ok(url) = std::env::var("POCKETUI_SNAPSHOT_TABLE_URL") {
            if !url.is_empty() {
                return Some(url);
            }
        }
        let web = self.web.shown()?;
        if !web.prefs.enabled || web.server.is_none() {
            return None;
        }
        let shared = web.shared.as_ref()?;
        let listening = shared.listening.lock().unwrap().clone();
        if listening.is_empty() {
            return None;
        }
        let lan = shared.lan.lock().unwrap().clone();
        let lan_name = shared.lan_name.lock().unwrap().clone();
        let tailnet_name = shared.tailnet_name.lock().unwrap().clone();
        #[cfg(feature = "brick")]
        let userspace = true;
        #[cfg(not(feature = "brick"))]
        let userspace = false;
        let base = page_addresses(&listening, &lan, lan_name.as_deref(), tailnet_name.as_deref(), userspace).into_iter().next()?;
        Some(format!("{base}/table"))
    }
}

/// What the page says while the companion is off: the Wi-Fi alone where there is no Tailscale (dArkOS, Android).
fn off_note() -> &'static str {
    if pocket_ui::device::android_profile() {
        OFF_NOTE_ANDROID
    } else if pocket_ui::device::darkos_port() && !pocket_ui::device::no_wifi_chip() {
        OFF_NOTE_DARKOS
    } else {
        pocket_ui::device::wifi_or(OFF_NOTE, pocket_ui::device::NEEDS_NETWORK)
    }
}

/// Every text Settings › Connections › Web companion shows in Android's handheld view (its rows, their lines, the notes),
/// for the check that no Android page names what only the Linux handheld has.
pub(crate) fn android_lines() -> Vec<String> {
    let page = WebPage::new_in(Prefs { enabled: true, ..Prefs::default() }, true);
    let mut out: Vec<&'static str> = page.rows.iter().flat_map(|r| [page.label(*r), page.describe(*r)]).collect();
    let off = WebPage::new_in(Prefs::default(), true);
    out.extend(off.rows.iter().map(|r| off.describe(*r)));
    out.extend([OFF_NOTE_ANDROID, WAITING_NOTE_ANDROID, NOTE_ANDROID, WAITING_NO_WIFI, "Open on your phone or computer", "Off", "Not listening"]);
    out.extend(["Pair a browser", "1.  Scan this with your phone's camera,", "     or open this address in a browser:", "2.  Type this code:", "Five wrong tries expire the code."]);
    out.extend(["Paired browsers", "A revoked browser needs a new code.", "That browser will need a new code."]);
    let mut out: Vec<String> = out.into_iter().map(String::from).collect();
    for e in [std::io::ErrorKind::AddrInUse, std::io::ErrorKind::PermissionDenied] {
        out.push(web::server::why_not_in(&std::io::Error::from(e), true));
    }
    out
}

/// What the page says while it waits for a network, by platform.
fn waiting_note() -> &'static str {
    if pocket_ui::device::android_profile() {
        WAITING_NOTE_ANDROID
    } else if pocket_ui::device::darkos_port() && !pocket_ui::device::no_wifi_chip() {
        WAITING_NOTE_DARKOS
    } else {
        pocket_ui::device::wifi_or(WAITING_NOTE, pocket_ui::device::NEEDS_NETWORK)
    }
}

/// Where to open the companion, the first one large on the page and in the QR code: the Wi-Fi's address
/// (`http://192.0.2.42`, which every browser at home can open) and its mDNS name, then the Pocket's tailnet name and
/// addresses. `userspace`: the Brick's userspace Tailscale, whose 127.0.0.1 socket is no address to open (its name is).
fn page_addresses(listening: &[std::net::SocketAddr], lan: &[std::net::SocketAddr], lan_name: Option<&str>, tailnet_name: Option<&str>, userspace: bool) -> Vec<String> {
    let mut out: Vec<String> = lan.iter().map(|a| address(*a)).collect();
    if let Some(n) = lan_name.filter(|_| !lan.is_empty()) {
        out.push(format!("http://{n}"));
    }
    let tailnet: Vec<&std::net::SocketAddr> = listening.iter().filter(|a| !lan.contains(a)).collect();
    let on_tailnet = tailnet.iter().any(|a| pocket_ui::web::net::is_tailnet(a.ip()) || (userspace && a.ip().is_loopback()));
    if let Some(n) = tailnet_name.filter(|n| on_tailnet && !n.is_empty()) {
        out.push(format!("http://{n}"));
    }
    out.extend(tailnet.iter().filter(|a| !(userspace && a.ip().is_loopback())).map(|a| address(**a)));
    out.dedup();
    out
}

/// "http://100.77.12.34", "http://[fd7a::1]" (port 80 left out).
fn address(a: std::net::SocketAddr) -> String {
    let host = match a.ip() {
        std::net::IpAddr::V4(v4) => v4.to_string(),
        std::net::IpAddr::V6(v6) => format!("[{v6}]"),
    };
    if a.port() == 80 {
        format!("http://{host}")
    } else {
        format!("http://{host}:{}", a.port())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    /// 0.5: the companion works on the home Wi-Fi too, so the Off page no longer says it needs Tailscale; it names
    /// the Wi-Fi first, in every language.
    #[test]
    fn the_off_page_names_the_wifi_and_tailscale_in_every_language() {
        assert!(OFF_NOTE.contains("Wi-Fi") && OFF_NOTE.contains("Tailscale") && !OFF_NOTE.contains("Needs Tailscale"));
        for (lang, wifi) in [("de", "WLAN"), ("es", "Wi-Fi"), ("pt", "Wi-Fi"), ("fr", "Wi-Fi"), ("it", "Wi-Fi")] {
            let tsv = std::fs::read_to_string(format!("{}/assets/i18n/{lang}.tsv", env!("CARGO_MANIFEST_DIR"))).unwrap();
            for line in [OFF_NOTE, WAITING, WAITING_NOTE, NOTE_OPEN, NOTE_CODE, WAITING_NO_WIFI, NOTE_OPEN_NO_WIFI, NOTE_CODE_NO_WIFI] {
                let row = tsv.lines().find(|l| l.starts_with(&format!("{line}\t"))).unwrap_or_else(|| panic!("{lang}: no translation of {line}"));
                assert!(row.split('\t').nth(1).is_some_and(|t| !t.is_empty() && t != line), "{lang}: {row}");
            }
            let off = tsv.lines().find(|l| l.starts_with(&format!("{OFF_NOTE}\t"))).unwrap();
            assert!(off.split('\t').nth(1).unwrap().contains(wifi), "{lang}: {off}");
        }
    }

    /// The address to open: the Wi-Fi's first (every browser at home can open it, and the QR code holds it), then its
    /// mDNS name and the tailnet name; without the Wi-Fi the tailnet name as before.
    #[test]
    fn the_wifi_address_comes_first_then_mdns_and_tailscale() {
        let sa = |s: &str| s.parse::<std::net::SocketAddr>().unwrap();
        let both = page_addresses(&[sa("192.0.2.42:80"), sa("100.77.12.34:80")], &[sa("192.0.2.42:80")], Some("sm8250.local"), Some("pocket"), false);
        assert_eq!(both, ["http://192.0.2.42", "http://sm8250.local", "http://pocket", "http://100.77.12.34"]);
        let no_avahi = page_addresses(&[sa("192.0.2.42:80")], &[sa("192.0.2.42:80")], None, Some("pocket"), false);
        assert_eq!(no_avahi, ["http://192.0.2.42"], "no .local without avahi, no tailnet name without Tailscale");
        let tailnet = page_addresses(&[sa("100.77.12.34:80")], &[], Some("sm8250.local"), Some("pocket"), false);
        assert_eq!(tailnet, ["http://pocket", "http://100.77.12.34"], "Tailscale alone: as before 0.5");
        // The Brick's userspace Tailscale: the loopback socket is no address; its name is.
        let brick = page_addresses(&[sa("127.0.0.1:80"), sa("192.168.1.77:80")], &[sa("192.168.1.77:80")], None, Some("brick"), true);
        assert_eq!(brick, ["http://192.168.1.77", "http://brick"]);
        assert!(page_addresses(&[], &[], None, None, false).is_empty());
    }

    /// The view's place (`VIEW_BEHIND`) is one for the whole process: a companion is read, and the view moved, by one
    /// test at a time.
    static ONE_VIEW: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// A test's companion folder, and its turn with the view: in front again when the test ends, however it ends.
    struct Home {
        dir: tempfile::TempDir,
        _turn: std::sync::MutexGuard<'static, ()>,
    }

    impl Home {
        fn path(&self) -> &std::path::Path {
            self.dir.path()
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            VIEW_BEHIND.store(false, Ordering::SeqCst);
        }
    }

    /// A WebUi as `main` makes it, over a temporary data folder, listening on 127.0.0.1 instead of the tailnet.
    fn web_ui(name: &str, enabled: bool) -> (WebUi, Home) {
        let home = home(name, enabled);
        (web_ui_in(home.path()), home)
    }

    fn home(name: &str, enabled: bool) -> Home {
        let turn = ONE_VIEW.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::Builder::new().prefix(&format!("pocketui-app-web-{name}-")).tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("data")).unwrap();
        std::fs::create_dir_all(root.join("roms")).unwrap();
        std::fs::write(root.join("es_systems.cfg"), "<systemList></systemList>").unwrap();
        if enabled {
            assert!(Prefs { enabled: true, ..Prefs::default() }.save(&root.join("data")));
        }
        Home { dir, _turn: turn }
    }

    fn web_ui_in(root: &std::path::Path) -> WebUi {
        let mut ui = WebUi::load(&root.join("data"), &root.join("es_systems.cfg"));
        ui.roots = web::files::Roots::under(&root.join("roms"));
        ui.listen = Some(vec![web::net::Listen { addr: "127.0.0.1:0".parse().unwrap(), iface: "lo".into(), index: 0, lan: false }]);
        ui
    }

    /// Where the running server listens.
    fn address(ui: &WebUi) -> std::net::SocketAddr {
        let shared = ui.shared.clone().unwrap();
        let deadline = Instant::now() + crate::test_clock::timeout(Duration::from_secs(5));
        loop {
            if let Some(a) = shared.listening.lock().unwrap().first().copied() {
                return a;
            }
            assert!(Instant::now() < deadline, "the server never listened");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// One request and its whole answer.
    fn ask(addr: std::net::SocketAddr, what: &str, headers: &str, body: &str) -> String {
        let mut s = std::net::TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(crate::test_clock::timeout(Duration::from_secs(5)))).unwrap();
        write!(s, "{what} HTTP/1.1\r\nHost: {addr}\r\n{headers}Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    }

    /// What the companion promises holds before it was read, without waiting for that: a browser that sends files
    /// keeps the device awake, the end stops the server and frees its port, and a view that went behind while the
    /// reader still ran starts nothing until it is in front again.
    #[test]
    fn an_unread_companion_keeps_its_guarantees() {
        let installs = std::cell::Cell::new(0);
        let home = home("unread", true);
        std::fs::create_dir_all(home.path().join("roms/gba")).unwrap();
        std::fs::write(
            home.path().join("es_systems.cfg"),
            format!("<systemList><system><name>gba</name><fullname>Game Boy Advance</fullname><path>{}</path><extension>.gba</extension></system></systemList>", home.path().join("roms/gba").display()),
        )
        .unwrap();

        // Read: a real browser pairs, then sends a file in pieces.
        let mut web = Later::ready("web", web_ui_in(home.path()));
        loop_turn(web.get_mut(), START_AFTER, &installs);
        assert!(!upload_running(&web), "nothing is being sent yet");
        let addr = address(web.get());
        web.get_mut().start_pairing();
        let code = web.get().shared.as_ref().unwrap().pairing.lock().unwrap().as_ref().unwrap().code.clone();
        let paired = ask(addr, "POST /api/pair", "Content-Type: application/json\r\nSec-Fetch-Site: same-origin\r\n", &format!("{{\"code\":\"{code}\"}}"));
        assert!(paired.starts_with("HTTP/1.1 200"), "{paired}");
        let cookie = paired.lines().find_map(|l| l.split_once(": ").filter(|(n, _)| n.eq_ignore_ascii_case("set-cookie"))).unwrap().1.split(';').next().unwrap().to_string();
        let session = ask(addr, "GET /api/session", &format!("Cookie: {cookie}\r\n"), "");
        let csrf = session.split("\"csrf\":\"").nth(1).unwrap().split('"').next().unwrap();
        let started = ask(addr, "POST /api/upload/start?kind=rom&system=gba&name=Big.gba&size=12", &format!("Cookie: {cookie}\r\nX-CSRF-Token: {csrf}\r\n"), "");
        assert!(started.starts_with("HTTP/1.1 200"), "{started}");
        assert!(upload_running(&web), "a browser is sending a file");
        // pocket-ui ends: the port is free.
        stop_if_there(&mut web);
        assert!(web.get().server.is_none());
        // Another test may just be starting a program: until that runs it holds our sockets too.
        let until = Instant::now() + crate::test_clock::timeout(Duration::from_secs(5));
        while let Err(e) = std::net::TcpListener::bind(addr) {
            assert!(Instant::now() < until, "the end frees the port: {e}");
            std::thread::sleep(Duration::from_millis(10));
        }

        // Not read yet: all three answer at once and read nothing.
        let (read, reads) = (Arc::new(std::sync::atomic::AtomicUsize::new(0)), home.path().to_path_buf());
        let (go, gate) = std::sync::mpsc::channel::<()>();
        let counted = read.clone();
        let mut web = Later::new("web", move || {
            gate.recv().unwrap();
            counted.fetch_add(1, Ordering::SeqCst);
            web_ui_in(&reads)
        });
        assert!(!upload_running(&web));
        stop_if_there(&mut web);
        assert_eq!(read.load(Ordering::SeqCst), 0, "nothing was read for an end or an upload check");
        // Its reader runs, and the view goes behind before it is done.
        let (tx, came) = std::sync::mpsc::channel();
        web.start(move || tx.send(()).unwrap());
        view_moved(&mut web, false);
        go.send(()).unwrap();
        came.recv_timeout(crate::test_clock::timeout(Duration::from_secs(5))).expect("the reader's notice");
        assert!(web.loaded().is_some(), "there with its notice");
        installs.set(0);
        for i in 0..20 {
            loop_turn(web.get_mut(), START_AFTER + Duration::from_secs(i), &installs);
        }
        assert!(web.get().server.is_none(), "behind: nothing listens");
        view_moved(&mut web, true);
        for i in 0..20 {
            loop_turn(web.get_mut(), START_AFTER + Duration::from_secs(60 + i), &installs);
        }
        assert_eq!(installs.get(), 1, "in front again: one server");
        assert!(page_answers(web.get()));
        stop_if_there(&mut web);
    }

    /// The page from the running server, as a browser gets it.
    fn page_answers(ui: &WebUi) -> bool {
        let addr = address(ui);
        let Ok(mut s) = std::net::TcpStream::connect(addr) else { return false };
        s.set_read_timeout(Some(crate::test_clock::timeout(Duration::from_secs(5)))).unwrap();
        write!(s, "GET / HTTP/1.1\r\nHost: {addr}\r\n\r\n").unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out.starts_with("HTTP/1.1 200")
    }

    /// The App's loop turn: `App::web_sync` calls `WebUi::turn` with its game, Curator's index and screen.
    fn loop_turn(ui: &mut WebUi, since_start: Duration, installs: &std::cell::Cell<u32>) {
        ui.turn(since_start, |_| installs.set(installs.get() + 1), None, false);
    }

    /// On in web.json, the companion starts once, START_AFTER after pocket-ui, and the loop turns that
    /// follow only publish (the old code recursed between start and sync until the stack ran out).
    #[test]
    fn on_at_the_start_starts_once_after_three_seconds() {
        let (mut ui, _root_dir) = web_ui("boot", true);
        let installs = std::cell::Cell::new(0);
        loop_turn(&mut ui, Duration::from_millis(500), &installs);
        assert!(ui.server.is_none(), "not before the first frames");
        for i in 0..200 {
            loop_turn(&mut ui, START_AFTER + Duration::from_millis(i), &installs);
        }
        assert!(ui.server.is_some());
        assert_eq!(installs.get(), 1, "started once");
        assert!(page_answers(&ui));
        ui.stop();
        assert!(ui.server.is_none());
    }

    /// Off means nothing listens, on the Wi-Fi too: the Wi-Fi socket closes at once and the page's Wi-Fi address goes.
    #[test]
    fn off_nothing_listens_on_the_wifi() {
        let (mut ui, _root_dir) = web_ui("off-wifi", false);
        ui.listen = Some(vec![web::net::Listen { addr: "127.0.0.1:0".parse().unwrap(), iface: "lo".into(), index: 0, lan: true }]);
        let installs = std::cell::Cell::new(0);
        loop_turn(&mut ui, Duration::from_secs(600), &installs);
        assert!(ui.server.is_none() && ui.shared.is_none(), "off from the start: nothing at all");
        assert!(ui.set_prefs(Prefs { enabled: true, ..Prefs::default() }, |_| installs.set(installs.get() + 1)));
        assert!(page_answers(&ui));
        let shared = ui.shared.clone().unwrap();
        let addr = shared.lan.lock().unwrap().first().copied().expect("the Wi-Fi socket");
        ui.set_prefs(Prefs::default(), |_| unreachable!("switching off starts nothing"));
        assert!(shared.lan.lock().unwrap().is_empty() && shared.listening.lock().unwrap().is_empty());
        assert!(std::net::TcpStream::connect(addr).is_err(), "nothing listens on the Wi-Fi once it is off");
    }

    /// Switched on in Settings long after the start, off, and on again.
    #[test]
    fn switched_on_later_off_and_on_again() {
        let (mut ui, root_dir) = web_ui("toggle", false);
        let installs = std::cell::Cell::new(0);
        loop_turn(&mut ui, Duration::from_secs(600), &installs);
        assert!(ui.server.is_none(), "off: nothing runs");
        assert!(ui.shared.is_none(), "off: not even the shared state");
        assert!(ui.set_prefs(Prefs { enabled: true, ..Prefs::default() }, |_| installs.set(installs.get() + 1)));
        assert!(ui.server.is_some());
        for _ in 0..50 {
            loop_turn(&mut ui, Duration::from_secs(600), &installs);
        }
        assert_eq!(installs.get(), 1);
        assert!(page_answers(&ui));
        assert!(Prefs::load(&root_dir.path().join("data")).enabled, "saved");
        ui.set_prefs(Prefs::default(), |_| unreachable!("switching off starts nothing"));
        assert!(ui.server.is_none());
        assert!(ui.shared.as_ref().unwrap().listening.lock().unwrap().is_empty(), "the sockets are closed");
        ui.set_prefs(Prefs { enabled: true, ..Prefs::default() }, |_| installs.set(installs.get() + 1));
        assert!(page_answers(&ui), "on again");
        ui.stop();
    }

    /// Android's view behind another app or the screen off: nothing listens, a pairing code goes; in front again it
    /// listens at the next loop turn. Red before: the sockets stayed open with the view in the background.
    #[test]
    fn behind_on_android_nothing_listens_and_in_front_it_listens_again() {
        let (mut ui, _root_dir) = web_ui("behind", true);
        let installs = std::cell::Cell::new(0);
        loop_turn(&mut ui, START_AFTER, &installs);
        assert!(page_answers(&ui));
        let shared = ui.shared.clone().unwrap();
        let addr = shared.listening.lock().unwrap().first().copied().unwrap();
        ui.start_pairing();
        ui.set_in_front(false);
        assert!(ui.server.is_none(), "behind: stopped");
        assert!(shared.pairing.lock().unwrap().is_none(), "no code waits in the background");
        assert!(shared.listening.lock().unwrap().is_empty());
        assert!(std::net::TcpStream::connect(addr).is_err(), "nothing listens behind");
        for _ in 0..20 {
            loop_turn(&mut ui, Duration::from_secs(600), &installs);
        }
        assert!(ui.server.is_none(), "the loop turns behind start nothing");
        // Switched on in the background (a browser can't, the page isn't there): still nothing until in front.
        ui.set_prefs(Prefs::default(), |_| unreachable!());
        ui.set_prefs(Prefs { enabled: true, ..Prefs::default() }, |_| unreachable!("behind: nothing starts"));
        assert!(ui.server.is_none());
        ui.set_in_front(true);
        loop_turn(&mut ui, Duration::from_secs(600), &installs);
        assert!(ui.server.is_some(), "in front: listening again");
        assert!(page_answers(&ui));
        ui.stop();
    }

    #[test]
    fn web_discards_a_verified_screenscraper_login_after_switching_off_even_if_reenabled() {
        use web::accounts::Change;
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let shared = Shared::new(data.into(), data.join("none.cfg"), Prefs::default());
        let mut achievements = crate::app_achievements::AchievementsUi::load(data);
        let mut pictures = crate::app_screenscraper::ScreenScraperUi::default();
        shared.set_screenscraper_enabled(true);
        let checked = shared.screenscraper_permission().unwrap();
        let login = pocket_ui::screenscraper::Login { user: "Art".into(), password: "example".into() };
        let change = Change::ScreenScraper(Some((login.clone(), (3, 500), checked)));
        assert!(apply_account(change.clone(), data, &mut achievements, &mut pictures, Some(checked)).is_err());
        shared.set_screenscraper_enabled(false);
        shared.set_screenscraper_enabled(true);
        pictures.row.on = true;
        assert!(apply_account(change, data, &mut achievements, &mut pictures, shared.screenscraper_permission()).is_err());
        assert!(pictures.row.user.is_none() && !data.join("screenscraper/login").exists());
        pocket_ui::screenscraper::save_login(data, &login).unwrap();
        pictures.row.on = false;
        assert!(apply_account(Change::ScreenScraper(None), data, &mut achievements, &mut pictures, None).is_ok());
        assert!(!data.join("screenscraper/login").exists());
    }

    #[test]
    fn web_romm_logout_clears_the_live_login_without_waiting_for_a_sync() {
        use pocket_ui::{romm, romm_saves};
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        romm::save_account(data, &romm::Account { server: "https://games.test".into(), ..Default::default() }, "sample").unwrap();
        romm_saves::update_book(data, |b| b.games.entry(17).or_default().waiting = true);
        let mut live = crate::app_romm::RommUi::load(data);
        assert!(live.account.is_some() && live.token.is_some());
        assert_eq!(live.book.waiting(), [17]);
        let shared = web::Shared::new(data.into(), Default::default(), Default::default());
        let ctx = web::api::Ctx::new(shared, Default::default(), Box::new(web::net::LocalApi::default()));
        let edit = web::accounts::Change::Romm(web::accounts::RommEdit::new(&ctx));
        let mut achievements = crate::app_achievements::AchievementsUi::load(data);
        let mut pictures = crate::app_screenscraper::ScreenScraperUi::default();
        std::thread::scope(|scope| {
            let (ready, held) = std::sync::mpsc::channel();
            let (release, wait) = std::sync::mpsc::channel();
            scope.spawn(move || {
                romm_saves::update_book(data, |_| {
                    ready.send(()).unwrap();
                    let _ = wait.recv_timeout(Duration::from_secs(3));
                });
            });
            held.recv().unwrap();
            let effect = apply_account(edit, data, &mut achievements, &mut pictures, None).unwrap();
            let AccountEffect::Romm(verified) = effect else { panic!("wrong account changed") };
            live.account_changed(data, verified);
            assert!(live.account.is_none() && live.token.is_none() && live.book.waiting().is_empty());
            assert!(romm::token(data).is_none());
            release.send(()).expect("the event loop waited for the sync");
        });
    }

    #[test]
    fn web_account_edits_update_the_live_pages_and_request_pictures_only_on_sign_in() {
        use web::accounts::Change;
        use pocket_ui::achievements::account::Account;
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let mut achievements = crate::app_achievements::AchievementsUi::load(data);
        let mut pictures = crate::app_screenscraper::ScreenScraperUi::default();
        pictures.row.on = true;
        let mut apply = |change| {
            let (reply, wait) = web::EditReply::new();
            let event = Event::Edit(Edit::Account(Box::new(change)), reply);
            let Event::Edit(edit, reply) = event else { unreachable!() };
            let mut effect = None;
            take_edit(edit, &reply, |edit| {
                let Edit::Account(change) = edit else { unreachable!() };
                effect = Some(apply_account(*change, data, &mut achievements, &mut pictures, Some(1))?);
                Ok(())
            }).unwrap().unwrap();
            wait.answer(Duration::ZERO).unwrap();
            (effect.unwrap(), achievements.signed_in(), pictures.row.user.clone(), pictures.row.today)
        };
        let account = Account { username: "Player".into(), token: "sample".into(), ..Account::default() };
        assert!(matches!(apply(Change::RetroAchievements(Some(account))), (AccountEffect::Achievements, true, None, _)));
        let login = pocket_ui::screenscraper::Login { user: "Art".into(), password: "example".into() };
        let (effect, signed_in, user, today) = apply(Change::ScreenScraper(Some((login, (3, 500), 1))));
        assert!(matches!(effect, AccountEffect::Pictures { signed_in: true }));
        assert!(signed_in);
        assert_eq!(user.as_deref(), Some("Art"));
        assert_eq!(today, (3, 500));
        assert!(matches!(apply(Change::RetroAchievements(None)), (AccountEffect::Achievements, false, Some(_), _)));
        assert!(matches!(apply(Change::ScreenScraper(None)), (AccountEffect::Pictures { signed_in: false }, false, None, (0, 0))));
    }

    /// An edit the browser was told failed (its request gave up) is never applied, however late it reaches the App;
    /// one the App took is answered. Red before: the edit stayed in the loop's queue and was applied after the browser
    /// heard "did not answer".
    #[test]
    fn an_edit_whose_request_gave_up_is_never_applied() {
        let shared = Shared::new(std::env::temp_dir(), std::env::temp_dir().join("none.cfg"), Prefs::default());
        let parked: Arc<std::sync::Mutex<Vec<(Edit, web::EditReply)>>> = Arc::default();
        let park = parked.clone();
        *shared.edits.lock().unwrap() = Some(Box::new(move |e, reply| {
            park.lock().unwrap().push((e, reply));
            true
        }));
        let edit = Edit::Note { path: "/r/gba/a.gba".into(), note: "late".into() };
        let answer = shared.edit_within(edit, Duration::from_millis(30));
        assert!(answer.is_err(), "the browser hears it failed");
        let (edit, reply) = parked.lock().unwrap().pop().unwrap();
        let applied = std::cell::Cell::new(false);
        assert!(take_edit(edit, &reply, |_| {
            applied.set(true);
            Ok(())
        })
        .is_none());
        assert!(!applied.get(), "never applied after the browser was told it failed");
        // A new game list from an upload is taken all the same: no browser waits on it.
        let (reply, _wait) = web::EditReply::new();
        assert!(reply.claim(), "taken while waiting");
        assert!(!reply.claim(), "taken once");
        // In time: applied and answered.
        let s2 = shared.clone();
        let parked2 = parked.clone();
        let app = std::thread::spawn(move || loop {
            if let Some((edit, reply)) = parked2.lock().unwrap().pop() {
                return take_edit(edit, &reply, |_| Ok(()));
            }
            std::thread::sleep(Duration::from_millis(1));
        });
        assert_eq!(s2.edit_within(Edit::Note { path: "/r/gba/a.gba".into(), note: "now".into() }, crate::test_clock::timeout(Duration::from_secs(10))), Ok(()));
        assert_eq!(app.join().unwrap(), Some(Ok(())));
    }

    /// A browser names a shelf by its place and name: a shelf that moved, was renamed or shares its name is never the
    /// one changed, and a rename never gives two shelves one name. Red before: renames took any name, and a stale
    /// delete could meet another shelf of the same name at that place.
    #[test]
    fn a_browser_changes_only_the_shelf_it_means_and_names_stay_unique() {
        use pocket_ui::curator::prefs::{Prefs as CuratorPrefs, SmartShelf};
        let mut prefs = CuratorPrefs::default();
        let a = prefs.add_shelf("Racing", Default::default());
        let b = prefs.add_shelf("racing", Default::default());
        assert_eq!(prefs.shelves[b].name, "racing 2", "a new shelf never takes a name in use");
        assert_eq!(shelf_named(&prefs, a, "Racing"), Ok(a));
        assert!(shelf_named(&prefs, b, "Racing").is_err(), "another name at that place");
        assert!(shelf_named(&prefs, 5, "Racing").is_err(), "gone");
        assert!(prefs.shelf_name_taken("RACING 2", Some(a)));
        assert!(!prefs.shelf_name_taken("Racing", Some(a)), "its own name is no clash");
        assert_eq!(prefs.unique_shelf_name("Racing", Some(b)), "Racing 2", "a rename on the Pocket picks the first free name (its own counts as free)");
        assert_eq!(prefs.unique_shelf_name("Racing", None), "Racing 3", "a new shelf beside both");
        // Names written before they had to differ: neither of the two is changed by name.
        let twin = |name: &str| SmartShelf { name: name.into(), ..prefs.shelves[a].clone() };
        prefs.shelves = vec![twin("Mine"), twin("Mine")];
        assert!(shelf_named(&prefs, 0, "Mine").is_err() && shelf_named(&prefs, 1, "Mine").is_err());
    }

    /// A start that failed is not tried again on every frame.
    #[test]
    fn a_failed_start_waits() {
        let (mut ui, _root_dir) = web_ui("failed", true);
        ui.failed_at = Some(Instant::now());
        assert!(!ui.due(Duration::from_secs(600)));
        ui.failed_at = Some(Instant::now() - RETRY_AFTER);
        assert!(ui.due(Duration::from_secs(600)));
    }

    /// What the App publishes reaches the server: the game, and whether the screen is private (F4). Pairing makes
    /// the screen private before the code exists.
    #[test]
    fn publishing_the_game_and_a_private_screen() {
        let (mut ui, _root_dir) = web_ui("publish", true);
        ui.start(|_| {});
        let shared = ui.shared.clone().unwrap();
        let path = PathBuf::from("/storage/roms/gba/Golden Sun.gba");
        ui.publish(Some(Playing { system: "gba", name: "Golden Sun", path: &path, started: Instant::now() }), false);
        assert!(shared.playing());
        assert_eq!(shared.now_playing.lock().unwrap().as_ref().map(|n| n.name.clone()), Some("Golden Sun".into()));
        ui.publish(None, true);
        assert!(!shared.playing());
        assert!(shared.screen_private.load(Ordering::Relaxed));
        ui.publish(None, false);
        ui.start_pairing();
        assert!(shared.screen_private.load(Ordering::Relaxed), "private before the code is shown");
        assert!(shared.pairing.lock().unwrap().is_some());
        ui.stop();
        assert!(shared.pairing.lock().unwrap().is_none(), "switching off ends the code");
    }

    #[test]
    fn publishing_update_snapshot_reaches_shared_state() {
        let (mut ui, _root_dir) = web_ui("update-pub", true);
        ui.start(|_| {});
        let shared = ui.shared.clone().unwrap();
        let snap = web::updates::UpdateSnapshot {
            current: "0.6.0".into(),
            available: Some("0.6.1".into()),
            notes: Some("Fixes".into()),
            size: Some(12 << 20),
            release_build: true,
            android: false,
            state: web::updates::UpdateState::Idle,
            step: None,
            percent: None,
            message: None,
            low_battery: None,
            checked: true,
        };
        ui.publish_update(snap.clone());
        assert_eq!(*shared.update.lock().unwrap(), snap);
        ui.stop();
    }
}
