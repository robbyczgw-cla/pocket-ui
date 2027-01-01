//! Launch preparation runs beside the insertion animation. The selected route and save policy are captured once;
//! only the matching pending launch may start a process, after at least one response frame was painted.
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use pocket_ui::{control, emu_settings, frozen, softpatch, standalone};
use super::{App, Notice, Player, Run, UserEvent};

enum Outcome {
    Cancelled(String),
    Missing(String),
    Empty(String),
    /// The Continue can't be protected now, so no core may have it: asked, with nothing started (`frozen::unprotected`).
    Unprotected(pocket_ui::moments::Blocked),
    /// BaseOS native PICO-8 validation failed during launch preparation for a normal cart:
    /// retry once as a full hosted `pocket-core` (`fake08`) session instead of aborting.
    #[cfg(target_os = "linux")]
    RetryHostedPico8(String),
    /// An older save's way back was cut off and can't be finished (`PendingRestores`): its files are nobody's to read.
    RestoreOpen(String),
    /// It asked for its process and got none, in the words for the shelf.
    Refused(String),
    /// Old files that the game and the patch beside it (by its name) both wrote into: only the player knows whose they are.
    Whose(Vec<softpatch::Group>, String, softpatch::Asked),
    /// They can't be sorted now.
    Unsorted(String),
    NoEdition(softpatch::NoEdition),
    /// Everything looked at, nothing taken hold of yet.
    Ready(Ready),
}

/// What the preparation found out. The start can still be taken back or refused, and then nothing of it is left.
pub(crate) struct Ready {
    pub at: frozen::AtLaunch,
    pub wait: bool,
    pub resumable: bool,
    pub preview: bool,
    /// The start plays with something else than chosen or usual, and says so (`swap_note`).
    pub note: Option<String>,
    unprotected: Option<pocket_ui::moments::Blocked>,
    /// A cut-off restore was finished first.
    recovered: bool,
    /// Which patches it plays with, for a game in pocket-core.
    pub edition: Option<softpatch::Edition>,
}

/// A start that waits for an answer, and what is said already (`App::start_answered`).
pub(crate) struct StartQuestion {
    system: String,
    name: String,
    path: PathBuf,
    ask: Vec<softpatch::Group>,
    patch: String,
    answers: softpatch::Answers,
}

/// What a start took hold of once nothing could stop it any more ([`bind`]).
pub(crate) struct Bound {
    pub env: Vec<(&'static str, String)>,
    /// A standalone emulator's saved controls for another controller were set aside (`stale_controls`).
    pub controls: Option<String>,
    held: Held,
}

/// To be given back when the start gets no process after all: the emulator's session and the note for Settings > On start.
struct Held {
    data: PathBuf,
    note: Option<pocket_ui::on_start::StartNote>,
}

impl Held {
    fn give_back(self) {
        standalone::exited();
        if let Some(Err(e)) = self.note.map(|n| n.take_back(&self.data)) {
            eprintln!("launch: the note of the last game couldn't be put back: {e}");
        }
    }
}

enum News {
    Prepared(Outcome, pocket_ui::perf_fan::FanKeeper),
    Bound(Bound),
}

/// One start, from A to its process's end. Everything that comes back late (a worker's answer, a picture, a process's end)
/// names the start it belongs to, so it does nothing to the next one.
pub(crate) struct Attempt {
    pub id: u64,
    /// It stands in for a start that failed, so nothing stands in for it, and what the shelf said about that.
    stands_in: Option<String>,
    held: Option<Held>,
}

impl Attempt {
    /// Whether another emulator may still be tried for this start.
    pub(crate) fn may_fall_back(&self) -> bool {
        self.stands_in.is_none()
    }
}

/// The newest start. The one that is binding holds it, so an older worker neither binds nor undoes anything of its successor.
static NEWEST: std::sync::Mutex<u64> = std::sync::Mutex::new(0);

pub(crate) struct Pending {
    pub id: u64,
    pub run: Run,
    pub name: String,
    pub asked: f64,
    pub animation: Option<Duration>,
    pub painted: bool,
    pub skipped: bool,
    /// The game begins from its start, its moment left on the card (`app_core_reload`).
    pub from_start: Option<pocket_ui::exit_receipt::Again>,
    /// The player chose to start without the Continue that can't be protected (`Outcome::Unprotected`).
    pub without_continue: bool,
    pub cancelled: Option<String>,
    rx: Receiver<News>,
    /// The last question is answered: the worker binds the start. Dropped with the rest, it doesn't.
    go: Option<mpsc::SyncSender<()>>,
    ready: Option<Ready>,
}

/// Try again, start without it, or back: before a start, and after a player that found out only itself (`frozen::ask`).
pub(crate) fn unprotected_question(system: &str, name: &str, path: &std::path::Path, why: &pocket_ui::moments::Blocked) -> Notice {
    let go = pocket_ui::notice::Go::Unprotected { system: system.into(), name: name.into(), path: path.into() };
    Notice::new(pocket_ui::frozen::unprotected(name, why)).go(go).more(pocket_ui::notice::more::UNPROTECTED)
}

impl App {
    /// Ordinary starts leave the overlay immediately for the insertion scene.
    /// Keep a download's origin available until the worker has accepted the launch.
    pub(crate) fn launch_from_overlay(&mut self, system: String, name: String, path: PathBuf) {
        let (card, switcher) = (self.card.take(), self.switcher.take());
        self.launch(system, name, path);
        if self.java_fetch.is_some() || self.romm.loaded().is_some_and(|r| r.fetch.is_some()) {
            self.card = card;
            self.switcher = switcher;
        }
    }

    /// The start's next open question over the shelf; with none left, the start again with the answers.
    fn ask_before_start(&mut self, mut q: StartQuestion) {
        use pocket_ui::rescue::{Dialog, DialogKind};
        let Some(group) = q.ask.first().copied() else {
            self.start_answers = q.answers;
            self.launch(std::mem::take(&mut q.system), std::mem::take(&mut q.name), std::mem::take(&mut q.path));
            self.start_answers = Default::default();
            return;
        };
        self.leave = Some(Dialog { patch: Some(q.patch.clone()), ..Dialog::new(DialogKind::OldFiles(group)) });
        self.start_question = Some(q);
        self.request_redraw();
    }

    /// An answer to a question before a start (`rescue::DialogKind::OldFiles`, `PatchGone`).
    pub(crate) fn start_answered(&mut self, kind: pocket_ui::rescue::DialogKind, choice: pocket_ui::rescue::Choice) {
        use pocket_ui::rescue::{Choice, DialogKind};
        let Some(mut q) = self.start_question.take() else { return };
        match (kind, choice) {
            (DialogKind::OldFiles(group), Choice::OfOriginal | Choice::OfPatch) => {
                q.answers.say(group, if choice == Choice::OfPatch { softpatch::Owner::Edition } else { softpatch::Owner::Original });
                q.ask.retain(|g| *g != group);
                self.ask_before_start(q);
            }
            (DialogKind::PatchGone, Choice::PlayOriginal) => {
                if softpatch::set_selected_choice(&self.data_dir, &q.path, Some(softpatch::CHOICE_NONE)) {
                    self.cabinet.patch_changed(&q.path);
                    self.big_patch_changed();
                    self.launch(q.system, q.name, q.path);
                } else {
                    self.warn("Could not save the patch choice.");
                }
            }
            _ => {}
        }
    }

    /// The answer "start without it" to a Continue that can't be protected: it stays where it is, unread.
    pub(crate) fn launch_without_continue(&mut self, system: String, name: String, path: PathBuf) {
        self.queue_launch(system, name, path);
        if let Some(p) = self.pending_launch.as_mut() { p.without_continue = true; }
    }

    /// The game starts once more with something else, because its start failed. `said`: what the shelf says about it.
    pub(crate) fn launch_instead(&mut self, system: String, name: String, path: PathBuf, said: String) {
        self.stands_in = Some(said);
        self.launch(system, name, path);
        self.stands_in = None;
    }

    pub(crate) fn queue_launch(&mut self, system: String, name: String, path: PathBuf) {
        self.box_key.disarm();
        #[cfg(all(feature = "brick", target_os = "linux"))]
        if pocket_ui::paperplane::host() && std::env::var("POCKETUI_PAPERPLANE_NO_GAMES").as_deref() == Ok("1") {
            self.toast = Some((pocket_ui::i18n::tr("Games can't start in this preview."), std::time::Instant::now()));
            return;
        }
        if self.pending_launch.is_some() { return; }
        // Before anything is prepared for it: a port left in Recent games, or in a list of the player's own.
        if system == "ports" && !pocket_ui::ports::can_start() {
            println!("launch refused: no ports on this system, not starting {}", path.display());
            self.notice = Some(Notice::new(pocket_ui::ports::CANT_START));
            return;
        }
        // Android: while a save import is on its way (read, asked, put in place), no game starts from anywhere (the shelf, the home screen's
        // Continue, a shortcut): what it saved meanwhile would be taken for a folder the import replaces (`app_save_backup`).
        if self.save_backup.importing() {
            println!("launch refused: a save import is on its way, not starting {}", path.display());
            self.toast = Some((pocket_ui::i18n::tr(super::app_save_backup::FINISH_IMPORT), std::time::Instant::now()));
            return;
        }
        // One game at a time, whatever plays it: a start while a game runs is refused, as one while a start is being
        // prepared is just above. RG556 01.12.2026: a second ARMSX2 started beside the first, and the new game's resume
        // talked to the old process over the same PINE socket. Switching games ends the running one first, through the
        // pause menu's saving Quit (the switcher, `switch_to`); every `launch` after a game ended comes after `running` was
        // taken (retry, options restart, the switcher's next game).
        if let Some(run) = &self.running {
            println!("launch refused: {} still runs ({}), not starting {}", run.path.display(), run.emulator, path.display());
            pocket_ui::ui_sound::refuse();
            return;
        }
        // The start's last thread for the shelf, if A was that quick (`tape_font_soon`).
        pocket_ui::tape_label::prewarm_stop();
        // A game that goes by the clock, with the clock not set: asked first (`app_clock::clock_first`).
        if self.clock_first(&system, &name, &path) { return; }
        // A game whose save another system keeps elsewhere on its card: asked, not started as new (`app_games_card`).
        if self.foreign_save_first(&system, &name, &path) { return; }
        // A film or album that plays ends here, its place saved (a game started from the web page or a shortcut).
        self.media_leave();
        let asked = pocket_ui::startup::clock_ms();
        if pocket_ui::startup::is_r36s_n64(&system) {
            println!("n64 launch: requested at uptime_ms={asked:.0}");
        }
        // PortMaster's missing-files page uses its own cached installation state and no insertion scene.
        if matches!(system.as_str(), "ports") && !pocket_ui::device::darkos_port() && self.port_needs_files(&path) { return; }
        // A stored id ("genesis" in Recent) finds the shelf it is on now; the game starts as its folder's system
        // (`region_pairs`: `genesis/` on the merged Mega Drive shelf is `-P genesis`, its saves and states its own).
        // A RomM game Search found off the shelf (Show games: Downloaded) starts as its system's games would.
        let off_shelf = self.off_shelf_system(&system, &path);
        let Some(sys) = off_shelf.as_ref().or_else(|| self.systems.iter().find(|s| pocket_ui::region_pairs::same_shelf(&s.name, &system))) else { return };
        let system = sys.own_id(&path).to_string();
        // Android (a phone, `play_route`): our player is always there, it is the APK's.
        let host = std::path::Path::new(super::host_bin()).exists() || pocket_ui::play_route::phone().is_some();
        // A UI-only card has no external launcher to fall back to.
        #[cfg(all(feature = "brick", target_os = "linux"))]
        if pocket_ui::paperplane::host() && !host {
            self.notice = Some(Notice::new(format!("{} (not installed)", pocket_ui::emu_choice::POCKET_CORE)));
            return;
        }
        // The route, and a saved choice it had to pass over: said at the start, never kept quiet (`swap_note`).
        // A one-shot BaseOS native PICO-8 failure retry for a normal cart resolves directly to full hosted FAKE-08.
        let (resolved, dropped) = if let Some(forced) =
            super::baseos_pico8_forced_hosted_runner(&system, &path, self.pico8_force_hosted.as_deref())
        {
            (forced, None)
        } else {
            self.resolve_noting(sys, &path, host)
        };
        let swap = (resolved.from, dropped.map(|d| pocket_ui::swap_note::dropped(&d, &resolved.runner)));
        let (emulator, core) = (resolved.runner.emulator, resolved.runner.core);
        // Android's handheld view: a core to download first, or no app for the system, is told here instead of started.
        if self.phone_prelaunch(&system, &name, &path) { return; }
        // Android: a game that an import of saves isn't finished with (`save_import`).
        if Player::of(&system, &emulator, &core) == Player::Hosted && self.import_first(&system, &name, &path, &core) { return; }
        // Our own player on Android stays pocket-core's route (hosted), as on Linux (the ritual first): the
        // start's scene runs in full and holds the game, and the moments and open cases are pocket-core's (`frozen`). Another app's game is that app's (`play_route::Way::App`) and starts at once.
        if self.kids_route_closed(&system, &emulator, &core, &path) {
            println!("kids mode: stopped, {} would start on {emulator}", path.display());
            return self.kids_stuck();
        }
        pocket_ui::covers::set_game_on(true);
        self.cover_prefetch_stop();
        let player = Player::of(&system, &emulator, &core);
        let hosted = player == Player::Hosted;
        let port = system == "ports";
        let patches = pocket_ui::softpatch::active_patches(&self.data_dir, &path);
        let game = frozen::Game { system: system.clone(), path: path.clone(), emulator: emulator.clone(), core: core.clone(),
            mark: self.recents.list.iter().find(|r| r.path == path).and_then(|r| r.frozen.clone()), patches };
        // Capture names in memory; hidden twins may need directory/config reads, which belong on the worker too.
        let same_stem = |p: &std::path::Path| p != path && frozen::stem_matches(p, &path, true);
        // Twins share a states folder: on a merged shelf only the games of the same folder's system are.
        let own: &str = &system;
        let shown_games: Vec<_> = self.systems.iter().filter(|s| pocket_ui::region_pairs::same_shelf(&s.name, own))
            .flat_map(|s| s.games.iter().filter(move |g| s.own_id(&g.path) == own))
            .filter(|g| same_stem(&g.path)).map(|g| g.path.clone()).collect();
        let hidden_games: Vec<_> = self.library.hidden_games().filter(|p| same_stem(p)).map(std::path::Path::to_path_buf).collect();
        let recent = self.recents.list.clone();
        let es_systems = self.es_systems.clone();
        let (twin_path, twin_system, twin_emulator) = (path.clone(), system.clone(), emulator.clone());
        let shared = move || {
            if !matches!(twin_emulator.as_str(), "pocket-core" | "retroarch") { return false; }
            if shown_games.is_empty() && hidden_games.is_empty() { return false; }
            let system_dirs: Vec<PathBuf> = pocket_ui::library::read_sources(&es_systems)
                .into_iter()
                .filter(|(id, _)| id == &twin_system)
                .map(|(_, dir)| dir)
                .collect();
            let in_system = |p: &std::path::Path| system_dirs.is_empty() || system_dirs.iter().any(|d| p.starts_with(d));
            let states_ci = pocket_ui::save_history::path_may_be_case_insensitive(&pocket_ui::slots::states_dir());
            let twins = frozen::twins_matching(&twin_path, shown_games.iter().map(PathBuf::as_path), hidden_games.iter().map(PathBuf::as_path), in_system, states_ci);
            if twins.is_empty() { return false; }
            let entry = |p: &std::path::Path| recent.iter().find(|r| r.path == p);
            !frozen::shared_moment_is_own(entry(&twin_path).map(|r| (r.last_played, r.frozen.is_some())), twins.iter().map(|p| entry(p).map(|r| r.last_played)))
        };
        let shown = self.is_frozen_path(&path);
        let drains = self.launch_drains(&system, &path, &emulator, &core);
        let (data, kids, pixel, proxy) = (self.data_dir.clone(), self.kids_live(), self.pixel_path, self.proxy.clone());
        // A phone game's first start on ROCKNIX: Java is loaded first, its progress over the start (`j2me_java`).
        let java = (!hosted && pocket_ui::j2me_java::needed(&pocket_ui::j2me_java::Places::here(), &core))
            .then(|| std::sync::Arc::new(pocket_ui::j2me_java::Fetch::default()));
        self.java_fetch = java.clone();
        // A RomM game not on the card yet: downloaded first, its bar over the start (`app_romm`).
        let romm = self.romm_fetch_for(&game);
        self.romm.get_mut().fetch = romm.clone();
        let run = Run { name: name.clone(), player, system: system.clone(), core, path: path.clone() };
        pocket_ui::motion::set_cozy(self.cozy());
        let baseos_native_pico8 = system == "pico-8" && !hosted && pocket_ui::device::baseos_host();
        // BaseOS has no ALSA dmix: pocket-ui's stream is closed before any game (pocket-core, a port, PICO-8) wants the chip,
        // and again right before the spawn (`launch_prepared`) for what the start's own sounds opened meanwhile.
        if !pocket_ui::ui_sound::release_chip_for_game() {
            pocket_ui::ui_sound::stop_for(!hosted);
        }
        // A on Pocket TV or the Cabinet's playing TV: the game goes on from there, no insertion
        // (`App::pocket_tv_hand_over` / `App::showcase_hand_over`); pocket-core holds it still until ready.
        let grow = hosted && !port && (self.pocket_tv_hand_over(&path, &run.core) || self.showcase_hand_over(&path, &run.core));
        // An Android game (Ports & apps) starts like a game: its case goes into the crate that stands in for a console
        // (`insert_scene::STAND_IN`), and Android opens the app when the scene lets it (`app_android::spawn_android_game`).
        let app_game = system == pocket_ui::android_games::SYSTEM_ID && pocket_ui::device::android_profile();
        let animation = if port || baseos_native_pico8 { None } else if grow { Some(super::app_cabinet_tv::HAND_HOLD) } else { self.launch_animation_held(&path, hosted, hosted || app_game) };
        // Android with a second display: the display a one-screen game opens on (`app_android_second`).
        // Any 17 MiB `PUILOW04` deck file is handed to the launch-prep worker thread below so the UI thread never blocks on flash I/O.
        #[cfg(all(target_os = "android", feature = "handheld"))]
        let second_deck_write = self.android_second_game(&system, &run.core, &path, &run.name, hosted);
        #[cfg(not(all(target_os = "android", feature = "handheld")))]
        let second_deck_write: Option<(PathBuf, Vec<u8>)> = None;
        // A sealed game is unwrapped for good now, in every look (the Cozy launch tore its film off already).
        self.unseal(&path);
        self.launch_at = Some(Instant::now());
        self.warm_launch_cover(&system, &path);
        self.launch_picture = None;
        // The player's start view of this game, its cover read now while the insert plays (`launch_start::Bridge`).
        #[cfg(all(target_os = "android", feature = "handheld"))]
        {
            self.launch_start.clear();
            self.launch_start.prepare(&self.data_dir, &system, &path);
        }
        self.loading_start();
        self.held = None;
        self.start_tap.disarm();
        // Prepare the skip file before accepting another button; a worker must never erase an early skip.
        pocket_ui::startup::prepare_skip();
        let (tx, rx) = mpsc::channel();
        let (go, may_go) = mpsc::sync_channel(1);
        let answers = std::mem::take(&mut self.start_answers);
        self.start_question = None;
        let id = {
            let mut newest = NEWEST.lock().unwrap_or_else(|e| e.into_inner());
            *newest += 1;
            *newest
        };
        self.attempt = Some(Attempt { id, stands_in: self.stands_in.take(), held: None });
        let restores = self.pending_restores();
        // The Cabinet's TV stops playing before the game starts (prototype, `pocket_ui::showcase`), unless A just
        // took its game over (`grow`): then the run is ending by itself.
        self.cabinet.tv.showcase_stop();
        self.pocket_tv_ui.showcase_stop();
        if !grow {
            self.forget_hand_over();
        }
        self.pending_launch = Some(Pending { id, run, name: name.clone(), asked, animation, painted: false, skipped: false, from_start: None, without_continue: false, cancelled: None, rx, go: Some(go), ready: None });
        pocket_ui::trace::step("launch preparation queued");
        let fan = self.perf_fan_prepare_launch();
        let discard = self.large_game_library_on_small_memory().then(|| {
            self.infos_warm = (0, 0);
            self.gamedb.clear_loaded();
            (std::mem::take(&mut self.game_infos), self.curator.release_for_game(self.screen, &self.items))
        });
        let trim_heap = discard.is_some()
            || (animation.is_none() && pocket_ui::device::small_memory() && self.cabinet.release_cold_for_game() > 0);
        std::thread::spawn(move || {
            if let Some((file, bytes)) = second_deck_write {
                if let Err(e) = pocket_ui::fsutil::replace_file(&file, &bytes) {
                    std::fs::remove_file(&file).ok();
                    eprintln!("second display: the paused deck for the player wasn't written: {e}");
                }
            }
            if let Some(discard) = discard {
                drop(discard);
            }
            if trim_heap {
                pocket_ui::heap_trim::trim_now();
            }
            let (outcome, keeper) = prepare(&name, &game, &data, shared(), shown, drains, java.as_deref(), romm.as_deref(), swap, fan, restores, answers);
            let skip_resume = matches!(&outcome, Outcome::Ready(r) if matches!(r.at, frozen::AtLaunch::Fresh(_)));
            let _ = tx.send(News::Prepared(outcome, keeper));
            let _ = proxy.send_event(UserEvent::LaunchPrepared);
            if may_go.recv().is_err() { return; }
            let newest = NEWEST.lock().unwrap_or_else(|e| e.into_inner());
            if *newest != id { return; }
            if let Err(mpsc::SendError(News::Bound(b))) = tx.send(News::Bound(bind(&game, &data, kids, pixel, skip_resume))) { b.held.give_back(); }
            drop(newest);
            let _ = proxy.send_event(UserEvent::LaunchPrepared);
        });
        self.request_redraw();
        // The headless driver has no window to deliver RedrawRequested; paint the same response through its presenter.
        #[cfg(target_os = "linux")]
        if super::test_driver_dir().is_some() { let _ = self.proxy.send_event(UserEvent::TestPresent); }
    }

    /// Called only after presentation (also by the headless driver's real paint path).
    pub(crate) fn launch_response_painted(&mut self) {
        if let Some(p) = self.pending_launch.as_mut() {
            if !p.painted { pocket_ui::trace::step("launch first response painted"); }
            p.painted = true;
        }
    }

    pub(crate) fn launch_poll(&mut self) {
        // Android's handheld view: a core download's progress (`app_runs_on_android`).
        self.phone_poll();
        let Some(p) = self.pending_launch.as_mut().filter(|p| p.painted) else { return };
        let news = match p.rx.try_recv() {
            Ok(news) => Some(news),
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => None,
        };
        let (outcome, fan) = match news {
            Some(News::Prepared(outcome, fan)) => (outcome, Some(fan)),
            Some(News::Bound(bound)) => {
                if let Some((p, ready)) = self.pending_launch.take().and_then(|mut p| p.ready.take().map(|r| (p, r))) {
                    if let Some(a) = self.attempt.as_mut() { a.held = Some(bound.held); }
                    // Keep the initiating view intact until the start can no longer be cancelled.
                    self.card = None;
                    self.switcher = None;
                    self.launch_prepared(p, ready, bound.env, bound.controls);
                }
                return;
            }
            None => (Outcome::Empty(pocket_ui::fallback::not_started_notice_on(&p.run.system, &p.name, None)), None),
        };
        // B still wins if the worker sent Ready just before the UI polled it.
        let outcome = p.cancelled.take().map(Outcome::Cancelled).unwrap_or(outcome);
        self.perf_fan_launch_ready(fan);
        self.java_fetch = None;
        // What the RomM save sync before the start did (`app_romm::SaveSync`): the start's note when nothing else is.
        let save_note = self.romm.get_mut().fetch.take().and_then(|f| f.saves.as_ref().and_then(|s| s.start_note()));
        let Some(p) = self.pending_launch.as_mut() else { return };
        // A start that leaves the moment alone needs no protection for it.
        let outcome = match outcome {
            Outcome::Ready(Ready { unprotected: Some(why), .. }) if p.from_start.is_none() && !p.without_continue => Outcome::Unprotected(why),
            o => o,
        };
        if let Outcome::Ready(mut ready) = outcome {
            // Both said when both are there (an emulator swap and a save that didn't come from RomM).
            ready.note = match (ready.note, save_note) {
                (Some(n), Some(s)) => Some(format!("{s} · {n}")),
                (n, s) => n.or(s),
            };
            let recovered = ready.recovered;
            p.ready = Some(ready);
            if let Some(go) = p.go.take() { let _ = go.send(()); }
            if recovered {
                println!("save_history: recovered interrupted restore before launch");
                self.pocket_sync_after_game();
            }
            return;
        }
        let Some(p) = self.pending_launch.take() else { return };
        #[cfg(target_os = "linux")]
        let outcome = match outcome {
            Outcome::RetryHostedPico8(words) => {
                println!("pico-8: native check failed during preparation of {}", p.run.path.display());
                if self.hosted_pico8_instead(&p.run) { return; }
                Outcome::Empty(words)
            }
            o => o,
        };
        self.finish_failed_launch(p.name, p.run.system, p.run.path, outcome);
    }

    /// BaseOS without a working PICO-8 of its own: a cart starts once more as a whole pocket-core start (FAKE-08). False: it
    /// can't, or this start already stands in for another.
    #[cfg(target_os = "linux")]
    pub(crate) fn hosted_pico8_instead(&mut self, run: &Run) -> bool {
        let host = pocket_ui::proc::mock() || std::path::Path::new(super::host_bin()).exists();
        let used = self.attempt.as_ref().is_some_and(|a| !a.may_fall_back());
        if !can_retry_hosted_pico8_from_prepare(&run.path, used, host) { return false; }
        println!("pico-8: trying {} once more in pocket-core (fake08)", run.path.display());
        self.attempt_over();
        self.pico8_force_hosted = Some(run.path.clone());
        self.launch_instead(run.system.clone(), run.name.clone(), run.path.clone(), String::new());
        self.pico8_force_hosted = None;
        self.pending_launch.is_some()
    }

    /// The start under way has its process: what it took hold of is the game's until that ends.
    pub(crate) fn attempt_accepted(&mut self) {
        if let Some(a) = self.attempt.as_mut() { a.held = None; }
    }

    /// The start under way comes to nothing: what only it had goes back. Once, whatever the way out.
    fn attempt_over(&mut self) -> Option<Attempt> {
        let mut attempt = self.attempt.take()?;
        if let Some(held) = attempt.held.take() { held.give_back(); }
        Some(attempt)
    }

    /// The start asked for its process and got none (`spawn_game`): said once on the shelf, everything else as before A.
    #[cfg(target_os = "linux")]
    pub(crate) fn start_refused(&mut self, run: Run, start: pocket_ui::fallback::StartOutcome) {
        println!("launch: {} got no process", run.path.display());
        // Taken hold of for a running game: the display, the sound, a port's performance, the folders Syncthing waits for.
        self.port_perf_ended();
        pocket_ui::mako_osd::show_shelf();
        pocket_ui::ui_sound::game_ended();
        self.sync_after_game(&run.path);
        if start == pocket_ui::fallback::StartOutcome::NativeBinaryInvalid && self.hosted_pico8_instead(&run) { return; }
        let hosted = run.player == Player::Hosted;
        let words = if run.system == "ports" {
            pocket_ui::fallback::port_not_started_notice(&run.name)
        } else if hosted {
            pocket_ui::save_trouble::START_FAILED.to_string()
        } else {
            let bios = pocket_ui::hostsys::find(&run.system).and_then(|s| s.missing_bios_for_in(&pocket_ui::hostsys::bios_dirs(), &run.path));
            pocket_ui::fallback::not_started_notice_on(&run.system, &run.name, bios.as_deref())
        };
        let kids = hosted && self.kids_live();
        self.finish_failed_launch(run.name, run.system, run.path, Outcome::Refused(words));
        if kids { self.kids_stuck(); }
    }

    /// The one way out for a start that gets no game: nothing of it is left but its words. The shelf takes keys and touches
    /// again at once.
    fn finish_failed_launch(&mut self, name: String, system: String, path: PathBuf, outcome: Outcome) {
        // The start never began: a RomM save sync that stopped waiting for it may write again.
        self.romm_saves_no_game();
        // A game that ended to start again with its new options held Syncthing for this start.
        if self.running.is_none() {
            pocket_ui::sync::game_ended();
        }
        pocket_ui::covers::set_game_on(self.running.is_some());
        // A start that never began: how far its animation had got, for the way back out (`begin_failed_start`).
        let ran = self.launch_at.map_or(Duration::ZERO, |t| t.elapsed());
        self.launch_at = None;
        self.launch_picture = None;
        self.where_was_i = None;
        self.frozen_wait = None;
        self.loading = Default::default();
        self.held = None;
        self.start_tap.disarm();
        self.forget_hand_over();
        self.end_insert();
        pocket_ui::ui_sound::forget_waiting();
        let attempt = self.attempt_over();
        softpatch::release(&path);
        if let Err(e) = pocket_ui::on_start::start_refused(&self.data_dir) {
            eprintln!("launch: the note of the last game couldn't be put back: {e}");
        }
        // What the shelf said about this very start (what it plays with instead) is over with it.
        let own = |n: &Notice| self.swap_told.contains(n.text()) || attempt.as_ref().is_some_and(|a| a.stands_in.as_deref() == Some(n.text()));
        if self.notice.as_ref().is_some_and(own) { self.notice = None; }
        match outcome {
            Outcome::Cancelled(msg) => {
                self.toast = Some((msg, Instant::now()));
            }
            // The restore's own mark stays, and with it the lock on its files.
            Outcome::RestoreOpen(why) => {
                eprintln!("save_history: pre-launch recovery failed, aborting launch: {why}");
                use pocket_ui::backup_saves::psp::NOTE_DAMAGED;
                self.warn(if why == NOTE_DAMAGED { NOTE_DAMAGED } else { "Could not finish restoring an older save. Check the SD card before starting." });
            }
            Outcome::Whose(..) | Outcome::NoEdition(softpatch::NoEdition::Gone(_)) if self.kids_live() => self.kids_stuck(),
            Outcome::Whose(ask, patch, about) => {
                self.begin_failed_start(&path, &system, &name, ran);
                let answers = softpatch::Answers { about: Some(about), ..Default::default() };
                self.ask_before_start(StartQuestion { system, name, path, ask, patch, answers });
            }
            Outcome::Unsorted(why) => {
                eprintln!("launch: the old files of {} aren't sorted: {why}", path.display());
                self.warn(softpatch::UNSORTED_NOW);
            }
            Outcome::NoEdition(softpatch::NoEdition::Gone(patch)) => {
                use pocket_ui::rescue::{Dialog, DialogKind};
                self.begin_failed_start(&path, &system, &name, ran);
                self.leave = Some(Dialog { patch: Some(patch.clone()), ..Dialog::new(DialogKind::PatchGone) });
                self.start_question = Some(StartQuestion { system, name, path, ask: Vec::new(), patch, answers: Default::default() });
            }
            Outcome::NoEdition(why) => {
                self.notice = Some(Notice::new(why.words()));
                self.big_note_failure(&path, &system, &name);
                self.begin_failed_start(&path, &system, &name, ran);
            }
            Outcome::Refused(msg) => {
                self.toast = None;
                // Anything else on the shelf waits its turn.
                if let Some(other) = self.notice.take() { self.notice_later.insert(0, other.text().to_string()); }
                self.notice = Some(pocket_ui::start_failed::lead_on(Notice::new(msg), &name, &system, &path));
                self.big_note_failure(&path, &system, &name);
                self.begin_failed_start(&path, &system, &name, ran);
            }
            Outcome::Missing(msg) => {
                self.notice = Some(Notice::new(msg).more(pocket_ui::notice::more::START_FAILED));
                self.library_rescan("a game's file was missing");
                #[cfg(feature = "brick")]
                self.rebuild();
                self.begin_failed_start(&path, &system, &name, ran);
            }
            Outcome::Empty(msg) => {
                if self.notice.is_none() && self.toast.is_none() {
                    self.notice = Some(pocket_ui::start_failed::lead_on(Notice::new(msg), &name, &system, &path));
                }
                self.big_note_failure(&path, &system, &name);
                self.begin_failed_start(&path, &system, &name, ran);
            }
            Outcome::Unprotected(why) => {
                println!("launch: {} not started, its Continue can't be protected: {why}", path.display());
                self.notice = Some(unprotected_question(&system, &name, &path, &why));
                self.begin_failed_start(&path, &system, &name, ran);
            }
            Outcome::Ready(_) => unreachable!(),
            #[cfg(target_os = "linux")]
            Outcome::RetryHostedPico8(_) => unreachable!(),
        }
        if self.identify.due() || self.cover_run.resume_due() {
            self.auto_covers("after a cancelled start");
        }
        if self.text_run.resume_due() {
            self.auto_texts("after a cancelled start");
        }
        self.request_redraw();
    }
}

/// Tests (`POCKETUI_MOCK`, `POCKETUI_TEST_PREPARE_HOLD=1`): the preparation waits (at most 2 s) until the first response
/// to A and four more are painted and `TEST_PREPARE_RELEASED` lets it go, and says when it got past that (`TEST_PREPARED`). So whether A
/// paints before the preparation is done is a fact of the order, not of how fast the computer is (tests/launch_response.rs).
pub(crate) static TEST_PREPARE_RELEASED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub(crate) static TEST_PREPARED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(target_os = "linux")]
fn prepare_problem_outcome(
    system: &str,
    emulator: &str,
    path: &std::path::Path,
    baseos_host: bool,
    message: String,
) -> Outcome {
    if baseos_host && system == "pico-8" && emulator == "pico-8" && !pocket_ui::hostsys::is_splore(path) {
        Outcome::RetryHostedPico8(message)
    } else {
        Outcome::Empty(message)
    }
}

#[cfg(target_os = "linux")]
fn can_retry_hosted_pico8_from_prepare(
    path: &std::path::Path,
    already_retried: bool,
    host_available: bool,
) -> bool {
    !already_retried && host_available && !pocket_ui::hostsys::is_splore(path)
}

fn prepare(name: &str, game: &frozen::Game, data: &std::path::Path,
    shared: bool, shown: bool, drains: Vec<(pocket_ui::fast_switch::PocketCoreGroup, pocket_ui::exit_receipt::ReceiptFor)>, java: Option<&pocket_ui::j2me_java::Fetch>, romm: Option<&super::app_romm::RommFetch>,
    swap: (pocket_ui::emu_choice::From, Option<String>), fan: impl FnOnce(bool) -> pocket_ui::perf_fan::FanKeeper,
    restores: super::app_save_history::PendingRestores, answers: softpatch::Answers) -> (Outcome, pocket_ui::perf_fan::FanKeeper) {
    prepare_with_external_check(
        name,
        game,
        data,
        shared,
        shown,
        drains,
        java,
        romm,
        swap,
        fan,
        || restores.finish(Some(&game.system)),
        answers,
        #[cfg(target_os = "linux")]
        |runner, system| (!pocket_ui::proc::mock()).then(|| super::app_emu_choice::rocknix_problem(runner, system)).flatten(),
        #[cfg(target_os = "linux")]
        pocket_ui::device::baseos_host(),
    )
}

fn prepare_with_external_check(
    name: &str,
    game: &frozen::Game,
    data: &std::path::Path,
    shared: bool,
    shown: bool,
    drains: Vec<(pocket_ui::fast_switch::PocketCoreGroup, pocket_ui::exit_receipt::ReceiptFor)>,
    java: Option<&pocket_ui::j2me_java::Fetch>,
    romm: Option<&super::app_romm::RommFetch>,
    swap: (pocket_ui::emu_choice::From, Option<String>),
    fan: impl FnOnce(bool) -> pocket_ui::perf_fan::FanKeeper,
    finish_restores: impl FnOnce() -> Result<bool, String>,
    answers: softpatch::Answers,
    #[cfg(target_os = "linux")] external_problem: impl FnOnce(&pocket_ui::emu_choice::Runner, &str) -> Option<String>,
    #[cfg(target_os = "linux")] baseos_host: bool,
) -> (Outcome, pocket_ui::perf_fan::FanKeeper) {
    pocket_ui::trace::step("launch preparation begin");
    if pocket_ui::proc::mock() {
        if let Some(ms) = std::env::var("POCKETUI_TEST_PREPARE_MS").ok().and_then(|s| s.parse::<u64>().ok()) {
            std::thread::sleep(Duration::from_millis(ms.min(2000)));
        }
        if std::env::var_os("POCKETUI_TEST_PREPARE_HOLD").is_some() {
            use std::sync::atomic::Ordering;
            let held = std::time::Instant::now();
            while !TEST_PREPARE_RELEASED.load(Ordering::SeqCst) && held.elapsed() < Duration::from_secs(2) {
                std::thread::sleep(Duration::from_millis(2));
            }
            TEST_PREPARED.store(true, Ordering::SeqCst);
        }
    }
    let hosted = Player::of(&game.system, &game.emulator, &game.core) == Player::Hosted;
    let (system, path, emulator, core) = (&game.system, &game.path, &game.emulator, &game.core);
    // A RomM game's first start: its download, unless it is on the card (`app_romm`). What went wrong is the start's note.
    if let Some(r) = romm {
        if let Err(f) = r.run(path) { return (Outcome::Empty(f.words()), fan(false)); }
    }
    if let Some(msg) = pocket_ui::library_cache::missing_game(name, path) { return (Outcome::Missing(msg), fan(false)); }
    if let Some(msg) = pocket_ui::library_cache::empty_game(name, path) { return (Outcome::Empty(msg), fan(false)); }
    #[cfg(all(feature = "brick", target_os = "linux"))]
    if hosted && pocket_ui::paperplane::host() && !pocket_ui::store::core_path(core).is_file() {
        return (Outcome::Empty(pocket_ui::fallback::core_missing_here(name, core)), fan(false));
    }
    pocket_ui::trace::step("launch files checked");
    #[cfg(target_os = "linux")]
    {
        let runner = pocket_ui::emu_choice::Runner::new(emulator, core);
        if let Some(message) = external_problem(&runner, system) {
            return (prepare_problem_outcome(system, emulator, path, baseos_host, message), fan(false));
        }
    }
    // What plays instead of the chosen or usual emulator, said at the start (`swap_note`): the saved choice the resolver
    // passed over, else the platform's own swap (Saturn's BIOS, PICO-8, H700 gpSP, Mode 7 HD).
    let (from, dropped) = swap;
    #[cfg(all(target_os = "linux", not(target_os = "android")))]
    let note = dropped.or_else(|| platform_note(system, path, emulator, core, from, data));
    #[cfg(not(all(target_os = "linux", not(target_os = "android"))))]
    let note = { let _ = from; dropped };
    // The official PICO-8 on ROCKNIX: an empty aarch64 folder would send start_pico8.sh to a program that isn't there (`hostsys`).
    #[cfg(target_os = "linux")]
    if system == "pico-8" && emulator == "pico-8" && !pocket_ui::proc::mock() && !pocket_ui::device::baseos_host() {
        if let Some(roms) = pocket_ui::hostsys::bios_dir().parent() { pocket_ui::hostsys::pico8_tidy(roms); }
    }
    if let Some(fetch) = java {
        // Keep B with the RomM bar through preparation until Java takes over.
        if let Some(r) = romm { r.started.store(false, std::sync::atomic::Ordering::Relaxed); }
        println!("j2me: loading Java before {}", path.display());
        if let Err(e) = pocket_ui::j2me_java::load(&pocket_ui::j2me_java::Places::here(), fetch) {
            println!("j2me: Java not loaded: {e:?}");
            return (Outcome::Empty(e.message()), fan(false));
        }
    }
    for (group, proof) in drains {
        let pgid = group.pgid();
        if !pocket_ui::fast_switch::wait_ended(pgid, pocket_ui::quit::WINDOW_GRACE) {
            control::terminate_game(&group, &control::Consent::Saved(proof), pocket_ui::quit::Signal::Kill);
            // SIGKILL can still be pending in the kernel. Only the waiter releases these saves.
            if !pocket_ui::fast_switch::wait_ended(pgid, Duration::from_secs(1)) {
                return (Outcome::Cancelled(pocket_ui::i18n::tr("Closing the game…")), fan(false));
            }
        }
    }
    pocket_ui::trace::step("launch drain ready");
    #[cfg(target_os = "linux")]
    control::rules_in_place();
    pocket_ui::trace::step("launch window rules ready");
    let keeper = fan(true);
    pocket_ui::trace::step("launch fan ready");
    #[cfg(target_os = "linux")]
    emu_settings::apply_start_defaults_once();
    pocket_ui::trace::step("launch defaults ready");
    // The game before has ended: an older save on its way back goes in or out whole before anything of this game is moved.
    let recovered = match finish_restores() {
        Ok(recovered) => recovered,
        Err(why) => return (Outcome::RestoreOpen(why), keeper),
    };
    // What it plays, once and for the whole game; and nobody else's files in its places.
    let edition = match hosted.then(|| softpatch::Edition::chosen(data, path)).transpose() {
        Ok(edition) => edition,
        Err(why) => return (Outcome::NoEdition(why), keeper),
    };
    let game = &frozen::Game { patches: edition.as_ref().map_or_else(|| game.patches.clone(), |e| e.files.clone()), ..game.clone() };
    if let Some(e) = &edition { e.hold(false); }
    if hosted {
        #[cfg(target_os = "android")]
        softpatch::migrate_legacy_for_game(data, system, path, core, game.mark.as_ref());
        #[cfg(not(target_os = "android"))]
        match softpatch::with_shared(data, system, path, core, |s| match s.look() {
            // An answer that came meanwhile may be about a patch that is gone: `settle` looks.
            softpatch::Ownership::Clear if answers.about.is_none() => (softpatch::Ownership::Clear, None),
            _ => (s.settle(answers, game.mark.as_ref(), None), s.stack.first().map(|p| (softpatch::name(p), s.asked()))),
        }) {
            (softpatch::Ownership::Clear, _) => {}
            (softpatch::Ownership::Unclear(groups), Some((patch, about))) => return (Outcome::Whose(groups, patch, about), keeper),
            (softpatch::Ownership::Unclear(_), None) => return (Outcome::Unsorted(pocket_ui::fsutil::log_line("no patch beside the game").into()), keeper),
            (softpatch::Ownership::InProgress, _) => return (Outcome::Unsorted(pocket_ui::fsutil::log_line("another program has them").into()), keeper),
            (softpatch::Ownership::Failed(why), _) => return (Outcome::Unsorted(why), keeper),
        }
    }
    #[cfg(target_os = "android")]
    let _ = answers;
    let at = if !frozen::available() { frozen::AtLaunch::Normal } else if shared {
        if hosted && frozen::resume_files(game).iter().any(|f| f.exists()) {
            frozen::AtLaunch::Fresh(frozen::SHARED)
        } else { frozen::AtLaunch::Note(frozen::SHARED) }
    } else { frozen::at_launch(game, shown) };
    let wait = shown && !hosted && standalone::auto_states(system, emulator, core, path).is_some();
    let resumable = frozen::is_frozen(game, &frozen::resume_files(game));
    // A Continue gets its mark before a core sees it. Where that can't be done the player is asked here, before the game.
    let unprotected = (hosted && resumable && !matches!(at, frozen::AtLaunch::Fresh(_)))
        .then(|| pocket_ui::slots::base_for_core_patched(system, path, core, &game.patches))
        .and_then(|base| pocket_ui::moments::outside::ready_to_continue(data, &base).err());
    // The core's own moments (armGBA, DSperate), as the picture is painted from them (`launch_picture::prepare_for_core`).
    let preview = hosted && pocket_ui::launch_picture::source_for_core(data, system, path, core).is_some();
    pocket_ui::trace::step("launch frozen checked");
    (Outcome::Ready(Ready { at, wait, resumable, preview, note, unprotected, recovered, edition }), keeper)
}

/// Nothing can stop the start any more but a process that doesn't come: its emulator is set up for this game, and the note for
/// Settings > On start says that it plays. The caller gives both back when it doesn't.
fn bind(game: &frozen::Game, data: &std::path::Path, kids: bool, pixel: bool, skip_resume: bool) -> Bound {
    let hosted = Player::of(&game.system, &game.emulator, &game.core) == Player::Hosted;
    let (system, path, emulator, core) = (&game.system, &game.path, &game.emulator, &game.core);
    if skip_resume && !hosted { standalone::skip_next_resume(); }
    // Phone games: Runs on › D-pad as RetroArch's remap for this game (`j2me_keys`).
    pocket_ui::j2me_keys::before_start(system, core, path);
    // N64, PSP, Dreamcast on ROCKNIX's emulators (H700): Runs on › D-pad, the left stick from the D-pad (`dpad_stick_rocknix`).
    // Not for pocket-core: it has its own D-pad as left stick (Options › Controls), and its PPSSPP shares RetroArch's
    // core name, so a hosted PSP start would write RetroArch's remap.
    if !hosted { pocket_ui::dpad_stick_rocknix::before_start(system, core, path); }
    // Phone games at their own screen size, filling the screen (`j2me_size`).
    pocket_ui::j2me_size::before_start(system, core, path);
    // Saved controls of YabaSanshiro or Azahar for a controller this game won't get: ROCKNIX writes fresh ones (`stale_controls`).
    #[cfg(all(target_os = "linux", not(target_os = "android")))]
    let controls = (!pocket_ui::proc::mock() && !pocket_ui::device::darkos_port()).then(|| pocket_ui::stale_controls::before_start(system, emulator)).flatten();
    #[cfg(not(all(target_os = "linux", not(target_os = "android"))))]
    let controls = None;
    standalone::set_kids(kids);
    standalone::launch(system, emulator, core, path, data);
    pocket_ui::trace::step("launch standalone prepared");
    // With PPSSPP on its own, which has Options but no session (`emu_settings::launch_emu`).
    emu_settings::launch(emu_settings::launch_emu(standalone::session().map(|s| s.emu), system, emulator, core), system, path);
    if pixel { pocket_ui::pixel_standalone::prefetch(); }
    let mut env = emu_settings::launch_env(system, path);
    // Non-destructive fill_only per-game profiles for standalone ARMSX2 (PS2) on Linux handhelds (`standalone_profiles`).
    if !hosted { pocket_ui::standalone_profiles::before_start(data, system, standalone::session().map(|s| s.emu), path); }
    // The RG556's ARMSX2/Dolphin defaults, each switchable in <data>/rg556-tuning (`rg556_tuning`); nothing elsewhere.
    if !hosted { env.extend(pocket_ui::rg556_tuning::before_start(data, system, standalone::session().map(|s| s.emu), path)); }
    pocket_ui::trace::step("launch environment ready");
    let note = pocket_ui::on_start::note_started(data, path).inspect_err(|e| eprintln!("launch: not noted as the last game: {e}")).ok();
    Bound { env, controls, held: Held { data: data.to_path_buf(), note } }
}

/// The platform's swap for this start (`swap_note::platform`), read on the preparation's thread (a stat or two; the
/// game's settings file only for a Super Nintendo game on a handheld with Mode 7 HD).
#[cfg(all(target_os = "linux", not(target_os = "android")))]
fn platform_note(system: &str, path: &std::path::Path, emulator: &str, core: &str, from: pocket_ui::emu_choice::From, data: &std::path::Path) -> Option<String> {
    let bios = pocket_ui::hostsys::bios_dir();
    let h700 = pocket_ui::device::current().model.is_some_and(|m| m.h700_class());
    let mode7 = || pocket_ui::mode7_hd::chosen_without_core(data, system, path);
    let here = pocket_ui::swap_note::Here {
        bios_dir: &bios,
        h700,
        gpsp_bundled: h700 && pocket_ui::h700_gba::bundled_path().is_file(),
        pico8_launcher: std::path::Path::new("/usr/bin/start_pico8.sh").is_file()
            || (pocket_ui::device::baseos_host() && pocket_ui::pico8_splore::baseos_launcher_path().is_file())
            || std::env::var_os("POCKETUI_TEST_PICO8_LAUNCHER").is_some(),
        mode7_without_core: &mode7,
    };
    pocket_ui::swap_note::platform(system, &pocket_ui::emu_choice::Runner::new(emulator, core), from, &here)
}

#[cfg(all(test, target_os = "linux", feature = "brick"))]
mod paperplane_bundle_tests {
    use super::*;
    use super::super::app_emu_choice::{inputs_for, installed_here, other_starts, resolve_noting_with};
    use pocket_ui::emu_choice::{self, Cfg, Runner, POCKET_CORE};
    use pocket_ui::emu_choice_page::{Action, EmuChoicePage, Row, Subject};
    use pocket_ui::pad::Button;
    use pocket_ui::library::System;
    use std::path::{Path, PathBuf};

    const BUNDLE: &str = "PAPERPLANE_TEST_BUNDLE";
    const DIR: &str = "PAPERPLANE_TEST_DIR";
    /// The first core of a console with two in the card's own list, and the other one.
    const PAIRS: [(&str, &str, &str); 6] = [("nes", "nestopia", "fceumm"), ("dreamcast", "flycast", "nodosumi"), ("gba", "gpsp", "mgba"),
        ("n64", "mupen64plus_next", "parallel_n64"), ("megadrive", "genesis_plus_gx", "picodrive"), ("saturn", "yabasanshiro", "yabause")];

    fn page(sys: &System, game: &Path, cfg: &Path) -> EmuChoicePage {
        page_among(sys, Some(game), &[], cfg)
    }

    /// The page of `game`, or the console's own, with `games` on the shelf.
    fn page_among(sys: &System, game: Option<&Path>, games: &[&Path], cfg: &Path) -> EmuChoicePage {
        let i = inputs_for(sys, game, true, false);
        let subject = Subject {
            system: sys.name.clone(), system_name: sys.fullname.clone(),
            game: game.map(|p| ("Game".into(), p.file_name().unwrap().to_str().unwrap().into())),
            emulators: sys.emulators.clone(), phone: None, pocket_core: i.pocket_core.map(str::to_string), pocket_cores: i.pocket_cores,
            default_override: i.default_override.map(|(e, c)| (e.to_string(), c.to_string())), others: other_starts(sys, || games.iter().map(|p| p.to_path_buf()).collect(), true, |_| false), file_ok: i.file_ok, fell_back: i.fell_back,
        };
        EmuChoicePage::new(subject, Cfg::read(cfg), Cfg::default(), |r| installed_here(r, &sys.name))
    }

    /// Every core Right reaches from the default.
    fn offered(mut page: EmuChoicePage) -> Vec<String> {
        let mut seen: Vec<String> = Vec::new();
        for _ in 0..12 {
            page.press(Button::Right, super::super::CONFIRM, super::super::CANCEL);
            if page.runner.is_pocket_core() && !seen.contains(&page.runner.core) { seen.push(page.runner.core.clone()); }
        }
        seen
    }

    /// The save choice at `at` (0 console, 1 game, 2 defaults), pressed on the open page.
    fn save_at(open: &mut EmuChoicePage, at: usize) -> Action {
        while open.row() != Row::Save { open.press(Button::Down, super::super::CONFIRM, super::super::CANCEL); }
        open.press(super::super::CONFIRM, super::super::CONFIRM, super::super::CANCEL);
        for _ in 0..at { open.press(Button::Down, super::super::CONFIRM, super::super::CANCEL); }
        open.press(super::super::CONFIRM, super::super::CONFIRM, super::super::CANCEL)
    }

    /// What the next start plays with `cfg` on the card, and why it doesn't start, if it doesn't.
    fn start(sys: &System, game: &Path, cfg: &Path, data: &Path) -> (String, Option<String>) {
        emu_choice::set_cached(Cfg::choices_only(&std::fs::read_to_string(cfg).unwrap_or_default()));
        start_cached(sys, game, data)
    }

    /// [`start`] with the choices the running pocket-ui has in memory.
    fn start_cached(sys: &System, game: &Path, data: &Path) -> (String, Option<String>) {
        let (resolved, _) = resolve_noting_with(sys, Some(game), inputs_for(sys, Some(game), true, false));
        assert_eq!(resolved.runner.emulator, POCKET_CORE);
        let core = resolved.runner.core;
        let run = frozen::Game { system: sys.name.clone(), path: game.into(), emulator: POCKET_CORE.into(), core: core.clone(), mark: None, patches: Vec::new() };
        let outcome = prepare_with_external_check("Game", &run, data, false, false, Vec::new(), None, None, (resolved.from, None),
            |_| pocket_ui::perf_fan::FanKeeper::system(), || Ok(false), Default::default(), |_, _| None, false).0;
        match outcome {
            Outcome::Ready { .. } => (core, None),
            Outcome::Empty(why) => (core, Some(why)),
            _ => panic!("{} on {core}: neither started nor said why", sys.name),
        }
    }

    /// The card's own list of systems with a full, a one-sided and an empty core package, from Runs on through system.cfg to
    /// the start: only cores that are there are offered, what was saved plays, and a saved core that went is named instead
    /// of swapped (its moments belong to it).
    #[test]
    fn runs_on_offers_only_the_cores_in_the_package() {
        let dir = pocket_ui_test_dir();
        let list = include_str!("../deploy/paperplane/frontend/overlay/frontend/pocket-ui/app/es_systems.cfg");
        for (bundle, first, other) in [("full", true, true), ("first", true, false), ("other", false, true), ("empty", false, false)] {
            let at = dir.path().join(bundle);
            let cores = at.join("cores");
            std::fs::create_dir_all(&cores).unwrap();
            for (system, a, b) in PAIRS {
                for core in [first.then_some(a), other.then_some(b)].into_iter().flatten() {
                    std::fs::write(cores.join(format!("{core}_libretro.so")), b"core").unwrap();
                }
                std::fs::create_dir_all(at.join("roms").join(system)).unwrap();
                std::fs::write(at.join("roms").join(system).join(game_name(system)), vec![1; 32768]).unwrap();
            }
            std::fs::create_dir_all(at.join("states/gba")).unwrap();
            std::fs::write(at.join("roms/gba/Played.gba"), vec![1; 32768]).unwrap();
            // mGBA's moment: no gpSP header.
            std::fs::write(at.join("states/gba/Played.pstate.auto"), vec![7u8; 397_888]).unwrap();
            std::fs::write(at.join("es_systems.cfg"), list.replace("/storage/roms", at.join("roms").to_str().unwrap())).unwrap();
            crate::hosts::check_hosts_with(|cmd, _| {
                cmd.env(BUNDLE, bundle).env(DIR, &at).env("POCKETUI_CORES", &cores).env("POCKETUI_STATES", at.join("states"));
            }, |host| if host == "paperplane" { check() });
        }
    }

    fn pocket_ui_test_dir() -> tempfile::TempDir {
        tempfile::Builder::new().prefix("pocketui-bundles-").tempdir().unwrap()
    }

    fn game_name(system: &str) -> &'static str {
        match system { "nes" => "Game.nes", "dreamcast" | "saturn" => "Game.chd", "gba" => "Game.gba", "n64" => "Game.z64", _ => "Game.md" }
    }

    fn check() {
        let (bundle, at) = (std::env::var(BUNDLE).unwrap(), PathBuf::from(std::env::var_os(DIR).unwrap()));
        let systems = pocket_ui::library::load(&at.join("es_systems.cfg")).unwrap();
        let (first, other) = (matches!(&*bundle, "full" | "first"), matches!(&*bundle, "full" | "other"));
        let data = at.join("data");
        std::fs::create_dir_all(&data).unwrap();
        for (system, a, b) in PAIRS {
            let sys = systems.iter().find(|s| s.name == system).unwrap();
            let game = at.join("roms").join(system).join(game_name(system));
            let file = game.file_name().unwrap().to_str().unwrap();
            let cfg = at.join(format!("{system}.cfg"));
            let what = format!("{system} with the {bundle} package");
            let here: Vec<&str> = [first.then_some(a), other.then_some(b)].into_iter().flatten().collect();

            // Without a choice: the usual core, or the one that plays the same games.
            let (usual, refused) = start(sys, &game, &cfg, &data);
            assert_eq!(refused.is_none(), here.contains(&usual.as_str()), "{what}: {usual}, {refused:?}");
            if let Some(why) = &refused { assert!(why.contains(&usual), "{what}: {why}"); }

            // Runs on: every core that is there and no other; the default stands first either way.
            let mut found = offered(page(sys, &game, &cfg));
            found.retain(|core| *core != usual);
            assert_eq!(found, here.iter().copied().filter(|core| *core != usual).collect::<Vec<_>>(), "{what}");

            // Each of them saved for the game, read back from the file as after a restart, and started.
            for core in &found {
                let mut open = page(sys, &game, &cfg);
                while open.runner.core != *core { open.press(Button::Right, super::super::CONFIRM, super::super::CANCEL); }
                while open.row() != Row::Save { open.press(Button::Down, super::super::CONFIRM, super::super::CANCEL); }
                open.press(super::super::CONFIRM, super::super::CONFIRM, super::super::CANCEL);
                open.press(Button::Down, super::super::CONFIRM, super::super::CANCEL);
                let Action::Save { edits, .. } = open.press(super::super::CONFIRM, super::super::CONFIRM, super::super::CANCEL) else { panic!("{what}: not saved") };
                assert!(edits.iter().all(|(k, _)| k.contains(file)), "{what}, for this game: {edits:?}");
                emu_choice::write_here(&edits, &cfg).unwrap();
                assert_eq!(start(sys, &game, &cfg, &data), (core.clone(), None), "{what}, saved");
                std::fs::remove_file(&cfg).unwrap();
            }

            // The default isn't in the package, the game plays with the other core: the default is named as missing, and no
            // save of it takes the working core away.
            if let (Some(_), Some(core)) = (&refused, found.first()) {
                let text = format!("{system}[\"{file}\"].emulator=pocket-core\n{system}[\"{file}\"].core={core}\n");
                std::fs::write(&cfg, &text).unwrap();
                for at in 0..3 {
                    let mut open = page(sys, &game, &cfg);
                    for _ in 0..12 { open.press(Button::Left, super::super::CONFIRM, super::super::CANCEL); }
                    assert_eq!(open.value(Row::RunsOn), format!("Default ({} (not installed))", emu_choice::core_label(&usual)), "{what}");
                    assert_eq!(save_at(&mut open, at), Action::Refused, "{what}, save choice {at}");
                    assert_eq!(std::fs::read_to_string(&cfg).unwrap(), text, "{what}");
                    assert_eq!(start(sys, &game, &cfg, &data), (core.clone(), None), "{what}, still plays");
                }
                std::fs::remove_file(&cfg).unwrap();
            }

            // Saved while it was there, gone now: the page says so, and the start names it instead of taking another.
            for core in [a, b].into_iter().filter(|core| !here.contains(core) && *core != usual) {
                std::fs::write(&cfg, format!("{system}.emulator=pocket-core\n{system}.core={core}\n")).unwrap();
                let open = page(sys, &game, &cfg);
                assert_eq!(open.runner, Runner::new(POCKET_CORE, core), "{what}");
                // The console's choice is what a game without its own starts with: the default of the game's page.
                assert!(open.describe(Row::RunsOn)[1].starts_with("Not installed on this Pocket"), "{what}: {:?}", open.describe(Row::RunsOn));
                std::fs::write(&cfg, format!("{system}[\"{file}\"].emulator=pocket-core\n{system}[\"{file}\"].core={core}\n")).unwrap();
                let open = page(sys, &game, &cfg);
                assert_eq!(open.value(Row::RunsOn), format!("pocket-core · {} (not installed)", emu_choice::core_label(core)), "{what}");
                let (played, why) = start(sys, &game, &cfg, &data);
                assert_eq!(played, core, "{what}");
                assert!(why.as_ref().is_some_and(|w| w.contains(core)), "{what}: {why:?}");
                // It stays this game's: not handed on to the console's other games, which start as before.
                let (before, second) = (std::fs::read(&cfg).unwrap(), game.with_file_name(format!("Second {file}")));
                std::fs::write(&second, vec![1; 32768]).unwrap();
                let others = start(sys, &second, &cfg, &data);
                let mut open = page(sys, &game, &cfg);
                assert_eq!(save_at(&mut open, 0), Action::Refused, "{what}");
                assert!(open.note.as_ref().is_some_and(|n| n.contains(&emu_choice::core_label(core))), "{what}: {:?}", open.note);
                assert_eq!(std::fs::read(&cfg).unwrap(), before, "{what}");
                assert_eq!(start(sys, &second, &cfg, &data), others, "{what}: the second game");
                std::fs::remove_file(&second).unwrap();
                std::fs::remove_file(&cfg).unwrap();
            }
        }
        // Game Boy Advance on this chip: a new game takes gpSP where it is, one with mGBA's moment stays with mGBA, and
        // without mGBA it says so rather than hand the moment to gpSP.
        let gba = systems.iter().find(|s| s.name == "gba").unwrap();
        let none = at.join("none.cfg");
        let (fresh, _) = start(gba, &at.join("roms/gba/Game.gba"), &none, &data);
        assert_eq!(fresh, if first { "gpsp" } else { "mgba" }, "{bundle}");
        let (played, why) = start(gba, &at.join("roms/gba/Played.gba"), &none, &data);
        assert_eq!((played.as_str(), why.is_none()), ("mgba", other), "{bundle}: {why:?}");
        saves_for_the_console_leave_every_game_its_core(gba, &at, &data, &bundle);
        assert_eq!(std::fs::read(at.join("states/gba/Played.pstate.auto")).unwrap(), vec![7u8; 397_888], "{bundle}: the moment stays");
    }

    /// gpSP chosen for the console, one game that starts with gpSP anyway and one whose mGBA moment asks for mGBA. Saving
    /// gpSP for the console again, or going back to the defaults, on any of the pages: where mGBA isn't in the package the
    /// second game plays only because of the console's choice, so that stays.
    fn saves_for_the_console_leave_every_game_its_core(gba: &System, at: &Path, data: &Path, bundle: &str) {
        let (game, played) = (at.join("roms/gba/Game.gba"), at.join("roms/gba/Played.gba"));
        let (cfg, moment) = (at.join("console.cfg"), at.join("states/gba/Played.pstate.auto"));
        let moment_before = std::fs::read(&moment).unwrap();
        let chosen = "gba.emulator=pocket-core\ngba.core=gpsp\n";
        let gpsp = || ("gpsp".to_string(), None);
        let both = [game.as_path(), played.as_path()];
        if bundle != "first" && bundle != "full" { return; }
        for (on, defaults) in [(Some(&*game), 2), (Some(&*played), 2), (None, 1)] {
            for (action, at) in [("saved for the console", 0), ("back to the defaults", defaults)] {
                let what = format!("{bundle}: {action} on {on:?}");
                std::fs::write(&cfg, chosen).unwrap();
                assert_eq!((start(gba, &game, &cfg, data), start(gba, &played, &cfg, data)), (gpsp(), gpsp()), "{what}: before");
                let mut open = page_among(gba, on, &both, &cfg);
                assert_eq!(open.runner, Runner::new(POCKET_CORE, "gpsp"), "{what}");
                let kept = match save_at(&mut open, at) {
                    Action::Save { edits, .. } => {
                        emu_choice::apply_to_cache(&edits);
                        // What the App does next: the cache first, then the file.
                        let cached = (start_cached(gba, &game, data), start_cached(gba, &played, data));
                        emu_choice::write_here(&edits, &cfg).unwrap();
                        assert_eq!((start(gba, &game, &cfg, data), start(gba, &played, &cfg, data)), cached, "{what}: read again");
                        assert!(cached.0.1.is_none() && cached.1.1.is_none(), "{what}: {cached:?}");
                        at == 0
                    }
                    Action::Refused => {
                        assert!(open.note.as_ref().is_some_and(|n| n.contains("mGBA")), "{what}: {:?}", open.note);
                        false
                    }
                    other => panic!("{what}: {other:?}"),
                };
                if bundle == "first" {
                    assert_eq!(kept, at == 0, "{what}: the defaults are refused, the save isn't");
                    assert_eq!(std::fs::read_to_string(&cfg).unwrap(), chosen, "{what}");
                    assert_eq!((start_cached(gba, &game, data), start_cached(gba, &played, data)), (gpsp(), gpsp()), "{what}: from memory");
                    assert_eq!((start(gba, &game, &cfg, data), start(gba, &played, &cfg, data)), (gpsp(), gpsp()), "{what}: after a restart");
                } else if on != Some(&*played) || at != 0 {
                    // Both cores are here: the lines go, and the moment's core plays it.
                    assert_eq!(std::fs::read_to_string(&cfg).unwrap(), "", "{what}");
                    assert_eq!(start(gba, &played, &cfg, data), ("mgba".into(), None), "{what}");
                }
                assert_eq!(std::fs::read(&moment).unwrap(), moment_before, "{what}: the moment stays");
            }
        }
        if bundle == "first" {
            // Nobody needs the line: no such game on the shelf, or it has its own.
            let own = "gba[\"Played.gba\"].emulator=pocket-core\ngba[\"Played.gba\"].core=gpsp\n";
            for (games, text) in [(&both[..1], chosen.to_string()), (&both[..], format!("{chosen}{own}"))] {
                for at in [0, 2] {
                    std::fs::write(&cfg, &text).unwrap();
                    let Action::Save { edits, .. } = save_at(&mut page_among(gba, Some(&game), games, &cfg), at) else { panic!("refused: {text}") };
                    assert_eq!(edits, [("gba.emulator".to_string(), None), ("gba.core".to_string(), None)], "{text}");
                }
            }
            // Without a choice before, saving the default makes none: the moment is not handed to gpSP, its game says what is missing.
            std::fs::write(&cfg, "").unwrap();
            assert_eq!(save_at(&mut page_among(gba, Some(&game), &both, &cfg), 0), Action::Save { edits: Vec::new(), clear_fallback: false });
            let (core, why) = start(gba, &played, &cfg, data);
            assert!(core == "mgba" && why.is_some_and(|w| w.contains("mgba")), "still mGBA's");
        }
        std::fs::remove_file(&cfg).unwrap();
    }

    /// The game that needs the console's gpSP is hidden from the shelf, with the library read as the App reads it. Saving
    /// gpSP for the console again keeps the lines, going back to the defaults is refused, and shown again it starts. Each
    /// in a process of its own, with the choices not read from system.cfg yet (`cold`) and read again before the save, and with
    /// the game shown again while the list on the shelf is still the one without it (`waiting`). A game gone from the card
    /// holds nothing, hidden (`gone`) or still on the shelf's old list (`deleted`).
    #[test]
    fn a_hidden_game_keeps_the_consoles_choice_it_needs() {
        const CASE: &str = "PAPERPLANE_TEST_HIDDEN";
        // Once in each process: a second case there would find the choices read.
        let check = |host: &str| if host == "paperplane" {
            let case = std::env::var(CASE).unwrap();
            let (action, cache) = case.split_once(' ').unwrap();
            hidden_game(&PathBuf::from(std::env::var_os(DIR).unwrap()), action == "save", cache);
        };
        if std::env::var_os(CASE).is_some() {
            return crate::hosts::check_hosts_with(|_, _| {}, check);
        }
        let dir = pocket_ui_test_dir();
        let list = include_str!("../deploy/paperplane/frontend/overlay/frontend/pocket-ui/app/es_systems.cfg");
        for case in ["save cold", "save read", "save waiting", "defaults cold", "defaults read", "defaults waiting", "save gone", "defaults gone", "save deleted", "defaults deleted"] {
            let at = dir.path().join(case.replace(' ', "-"));
            for folder in ["cores", "roms/gba", "states/gba", "data"] { std::fs::create_dir_all(at.join(folder)).unwrap(); }
            std::fs::write(at.join("cores/gpsp_libretro.so"), b"core").unwrap();
            for game in ["Game.gba", "Played.gba"] { std::fs::write(at.join("roms/gba").join(game), vec![1; 32768]).unwrap(); }
            std::fs::write(at.join("states/gba/Played.pstate.auto"), vec![7u8; 397_888]).unwrap();
            std::fs::write(at.join("es_systems.cfg"), list.replace("/storage/roms", at.join("roms").to_str().unwrap())).unwrap();
            std::fs::write(at.join("system.cfg"), "nes.emulator=pocket-core\nnes.core=fceumm\ngba.emulator=pocket-core\ngba.core=gpsp\n").unwrap();
            crate::hosts::check_hosts_with(|cmd, _| {
                cmd.env(CASE, case).env(DIR, &at).env("POCKETUI_CORES", at.join("cores")).env("POCKETUI_STATES", at.join("states"))
                    .env("POCKETUI_SYSTEM_CFG", at.join("system.cfg"));
            }, check);
        }
    }

    fn hidden_game(at: &Path, save: bool, cache: &str) {
        let (es, data, cfg) = (at.join("es_systems.cfg"), at.join("data"), at.join("system.cfg"));
        let (game, played, moment) = (at.join("roms/gba/Game.gba"), at.join("roms/gba/Played.gba"), at.join("states/gba/Played.pstate.auto"));
        let shelf = || pocket_ui::library::load_shown(&es, &data).unwrap().into_iter().find(|s| s.name == "gba").unwrap();
        let on_shelf = |sys: &System| sys.games.iter().map(|g| g.path.clone()).collect::<Vec<_>>();
        let (before, moment_before) = (std::fs::read_to_string(&cfg).unwrap(), std::fs::read(&moment).unwrap());
        let gpsp = || ("gpsp".to_string(), None);
        let all = shelf();
        assert_eq!(on_shelf(&all), [game.clone(), played.clone()]);

        let mut meta = pocket_ui::library_meta::LibraryMeta::load(&data);
        meta.set_hidden(&played, true).unwrap();
        let hidden = shelf();
        assert_eq!(on_shelf(&hidden), [game.clone()], "hidden");
        // The list the App has: the new one isn't swapped in while a card or a page is open.
        let gba = if cache == "deleted" { all } else { hidden };
        if matches!(cache, "waiting" | "deleted") { meta.set_hidden(&played, false).unwrap(); }
        let gone = matches!(cache, "gone" | "deleted");
        if gone { std::fs::remove_file(&played).unwrap(); }
        if cache == "read" { emu_choice::reload_cache(); }

        // The other games as `App::emu_others` finds them for the save.
        let installed = pocket_ui::library::installed_games(&es, None, "gba", &gba);
        let installed: Vec<&Path> = installed.iter().map(PathBuf::as_path).collect();
        let mut open = page_among(&gba, Some(&game), &installed, &cfg);
        match save_at(&mut open, if save { 0 } else { 2 }) {
            Action::Save { edits, .. } => {
                assert!(save || gone, "the defaults were not refused: {edits:?}");
                emu_choice::apply_to_cache(&edits);
                emu_choice::write_here(&edits, &cfg).unwrap();
            }
            Action::Refused => {
                assert!(!save && !gone, "refused: {:?}", open.note);
                assert!(open.note.as_ref().is_some_and(|n| n.contains("mGBA")), "{:?}", open.note);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(emu_choice::cached().get("nes.core"), Some("fceumm"), "another console's choice stays in memory");
        if gone {
            assert_eq!(std::fs::read_to_string(&cfg).unwrap(), "nes.emulator=pocket-core\nnes.core=fceumm\n", "nobody needs the lines");
            return;
        }
        assert_eq!(std::fs::read_to_string(&cfg).unwrap(), before);

        // Shown again: it starts, from memory and with system.cfg read again, on its own moment.
        meta.set_hidden(&played, false).unwrap();
        let gba = shelf();
        assert_eq!(on_shelf(&gba), [game.clone(), played.clone()], "shown again");
        for from in ["memory", "system.cfg"] {
            if from == "system.cfg" { emu_choice::reload_cache(); }
            assert_eq!((start_cached(&gba, &game, &data), start_cached(&gba, &played, &data)), (gpsp(), gpsp()), "from {from}");
        }
        assert_eq!(std::fs::read(&moment).unwrap(), moment_before, "the moment stays");
    }
}

#[cfg(all(test, target_os = "linux"))]
mod baseos_pico8_prepare_fallback_tests {
    use super::*;
    use pocket_ui::emu_choice::{From, Runner};

    #[test]
    fn baseos_native_pico8_prepare_problem_retries_normal_cart_as_hosted_fake08_and_keeps_splore_native() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let roms = dir.path().join("roms/pico-8");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&roms).unwrap();

        let cart = roms.join("Celeste.p8.png");
        let splore_png = roms.join("Splore.png");
        let splore_p8 = roms.join("Splore.p8");
        let splore_zzz = roms.join("zzzsplore.p8");
        std::fs::write(&cart, b"\x89PNG\r\n\x1a\ncartdata").unwrap();
        std::fs::write(&splore_png, b"\x89PNG\r\n\x1a\nsplore").unwrap();
        // ROCKNIX/BaseOS .p8 Splore triggers are 0-byte files (`hostsys::is_splore`).
        std::fs::write(&splore_p8, b"").unwrap();
        std::fs::write(&splore_zzz, b"").unwrap();

        let missing_msg = "PICO-8 is missing. Update your system or choose another emulator under Runs on.";
        let run_prepare = |path: &std::path::Path, emulator: &str, core: &str, baseos: bool, problem: Option<&str>| {
            let game = frozen::Game {
                system: "pico-8".into(),
                path: path.to_path_buf(),
                emulator: emulator.into(),
                core: core.into(),
                mark: None,
                patches: Vec::new(),
            };
            prepare_with_external_check(
                "Celeste",
                &game,
                &data,
                false,
                false,
                Vec::new(),
                None,
                None,
                (From::Default, None),
                |_| pocket_ui::perf_fan::FanKeeper::system(),
                || Ok(false),
                softpatch::Answers::default(),
                |_, _| problem.map(str::to_string),
                baseos,
            )
            .0
        };

        // 1. BaseOS native PICO-8 validation failure for a normal cart yields RetryHostedPico8, never Empty.
        let cart_out = run_prepare(&cart, "pico-8", "", true, Some(missing_msg));
        assert!(
            matches!(&cart_out, Outcome::RetryHostedPico8(m) if m == missing_msg),
            "normal BaseOS PICO-8 cart must transition to hosted fake08 retry on prepare failure"
        );

        // 2. Splore triggers MUST stay strictly native and report an honest Empty error (both in prepare() and directly).
        for splore in [&splore_png, &splore_p8, &splore_zzz] {
            let splore_out = run_prepare(splore, "pico-8", "", true, Some(missing_msg));
            assert!(
                matches!(&splore_out, Outcome::Empty(_)),
                "Splore ({}) must never fall back to hosted fake08 in prepare()",
                splore.display()
            );
            let direct = prepare_problem_outcome("pico-8", "pico-8", splore, true, missing_msg.into());
            assert!(
                matches!(&direct, Outcome::Empty(m) if m == missing_msg),
                "prepare_problem_outcome must keep Splore ({}) as Outcome::Empty",
                splore.display()
            );
            assert!(!can_retry_hosted_pico8_from_prepare(splore, false, true));
        }

        // 3. Non-BaseOS hosts keep the existing Empty error behavior.
        let non_baseos_out = run_prepare(&cart, "pico-8", "", false, Some(missing_msg));
        assert!(matches!(non_baseos_out, Outcome::Empty(_)));

        // 4. Retry guard permits one hosted retry when pocket-core is present, never loops, and resolves to Hosted fake08.
        assert!(can_retry_hosted_pico8_from_prepare(&cart, false, true));
        assert!(!can_retry_hosted_pico8_from_prepare(&cart, true, true));
        assert!(!can_retry_hosted_pico8_from_prepare(&cart, false, false));

        let forced = crate::baseos_pico8_forced_hosted_runner("pico-8", &cart, Some(&cart))
            .expect("retry must resolve to hosted fake08");
        assert_eq!(forced.runner, Runner::new("pocket-core", "fake08"));
        assert_eq!(forced.from, From::Fallback);
        assert_eq!(Player::of("pico-8", &forced.runner.emulator, &forced.runner.core), Player::Hosted);

        // 5. The subsequent hosted fake08 preparation succeeds cleanly with Outcome::Ready.
        let hosted_out = run_prepare(&cart, &forced.runner.emulator, &forced.runner.core, true, None);
        assert!(
            matches!(hosted_out, Outcome::Ready { .. }),
            "hosted fake08 retry preparation must succeed with Outcome::Ready"
        );
    }
}

#[cfg(all(test, target_os = "linux"))]
mod drain_tests {
    use super::*;
    use std::os::unix::process::{CommandExt, ExitStatusExt};

    #[test]
    fn ignored_sigchld_releases_the_next_launch_only_after_the_game_exits() {
        use pocket_ui::fast_switch::wait_ended;
        use std::process::Command;
        use winit::event_loop::{ActiveEventLoop, EventLoop};
        use winit::platform::{pump_events::EventLoopExtPumpEvents, wayland::EventLoopBuilderExtWayland};

        // Signal disposition is process-wide. Give this test its own process and event loop.
        const CHILD: &str = "POCKETUI_TEST_AUTO_REAP";
        let Some(dir) = std::env::var_os(CHILD).map(PathBuf::from) else {
            let tmp = tempfile::tempdir().unwrap();
            let out = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", std::thread::current().name().unwrap(), "--nocapture"])
                .env(CHILD, tmp.path()).env("WAYLAND_DISPLAY", tmp.path().join("wl"))
                .env("POCKETUI_MOCK", "1").env("POCKETUI_STATES", tmp.path())
                .env("POCKETUI_HOST_BIN", "python3").env("POCKETUI_CORES", tmp.path())
                .output().unwrap();
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && stdout.contains("1 passed"), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
            return;
        };

        struct Exits(Vec<(i32, bool)>);
        impl winit::application::ApplicationHandler<UserEvent> for Exits {
            fn resumed(&mut self, _: &ActiveEventLoop) {}
            fn window_event(&mut self, _: &ActiveEventLoop, _: winit::window::WindowId, _: winit::event::WindowEvent) {}
            fn user_event(&mut self, _: &ActiveEventLoop, event: UserEvent) {
                if let UserEvent::StartEnded { id: 7, pgid, ok, .. } = event {
                    self.0.push((pgid, ok));
                }
            }
        }

        let socket = dir.join("wl");
        let mut stub = Command::new("python3");
        stub.args(["-I", "scripts/wayland-stub.py"]).arg(&socket);
        let _display = control::die_with_parent(&mut stub).spawn().unwrap();
        crate::test_clock::wait_for(|| socket.exists(), Duration::from_secs(5), "Wayland stub");
        let mut events = EventLoop::with_user_event().with_any_thread(true).build().unwrap();
        let mut exits = Exits(Vec::new());
        let run = Run {
            name: "Test".into(), system: "gb".into(), player: Player::Hosted,
            path: dir.join("Test.gb"), core: "wait_test".into(),
        };
        std::fs::write(dir.join("wait_test_libretro.so"), r#"import pathlib, sys, time
game = pathlib.Path(sys.argv[1])
game.touch()
while game.exists(): time.sleep(0.01)
"#).unwrap();
        // SAFETY: this process runs only this test. The kernel will reap the game on exit.
        assert_ne!(unsafe { libc::signal(libc::SIGCHLD, libc::SIG_IGN) }, libc::SIG_ERR);
        let pid = crate::spawn_game(events.create_proxy(), 7, &run, &[]).unwrap();
        crate::test_clock::wait_for(|| run.path.exists(), Duration::from_secs(5), "game running");
        assert!(!wait_ended(pid, Duration::from_millis(100)));
        events.pump_app_events(Some(Duration::ZERO), &mut exits);
        assert!(exits.0.is_empty(), "said to have ended while the game was running");
        std::fs::remove_file(&run.path).unwrap();
        assert!(wait_ended(pid, crate::test_clock::timeout(Duration::from_secs(5))), "the next launch is still blocked");
        crate::test_clock::wait_for(|| {
            events.pump_app_events(Some(Duration::from_millis(10)), &mut exits);
            !exits.0.is_empty()
        }, Duration::from_secs(5), "the end");
        assert_eq!(exits.0, [(pid, false)], "the kernel supplied no exit status");
    }

    #[test]
    fn a_game_starts_only_once_the_settings_changed_before_it_are_on_the_card() {
        use std::process::Command;
        use winit::event_loop::EventLoop;
        use winit::platform::wayland::EventLoopBuilderExtWayland;

        // The player program and the display come from the environment: a process of its own.
        const CHILD: &str = "POCKETUI_TEST_SETTLED_START";
        let Some(dir) = std::env::var_os(CHILD).map(PathBuf::from) else {
            let tmp = tempfile::tempdir().unwrap();
            let out = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", std::thread::current().name().unwrap(), "--nocapture"])
                .env(CHILD, tmp.path()).env("WAYLAND_DISPLAY", tmp.path().join("wl"))
                .env("POCKETUI_MOCK", "1").env("POCKETUI_STATES", tmp.path())
                .env("POCKETUI_HOST_BIN", "python3").env("POCKETUI_CORES", tmp.path())
                .output().unwrap();
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && stdout.contains("1 passed"), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
            return;
        };
        let socket = dir.join("wl");
        let mut stub = Command::new("python3");
        stub.args(["-I", "scripts/wayland-stub.py"]).arg(&socket);
        let _display = control::die_with_parent(&mut stub).spawn().unwrap();
        crate::test_clock::wait_for(|| socket.exists(), Duration::from_secs(5), "Wayland stub");
        let events = EventLoop::with_user_event().with_any_thread(true).build().unwrap();
        // The stand-in player writes down the settings it finds at its start.
        let (settings, seen) = (dir.join("settings.json"), dir.join("Test.seen"));
        std::fs::write(&settings, "\"old\"").unwrap();
        std::fs::write(dir.join("seen_test_libretro.so"), r#"import os, pathlib, sys
game = pathlib.Path(sys.argv[1])
tmp = game.with_suffix(".tmp")
tmp.write_text(game.with_name("settings.json").read_text())
os.rename(tmp, game.with_suffix(".seen"))
"#).unwrap();
        let run = Run {
            name: "Test".into(), system: "gb".into(), player: Player::Hosted,
            path: dir.join("Test.gb"), core: "seen_test".into(),
        };
        // The card is still busy with an earlier write when the choice is saved and A is pressed.
        pocket_ui::fsutil::write_json_checked_soon(&dir.join("busy.json"), &1, |_| std::thread::sleep(Duration::from_millis(1500))).unwrap();
        pocket_ui::fsutil::write_json_soon(&settings, "phosphor");
        crate::spawn_game(events.create_proxy(), 7, &run, &[]).unwrap();
        crate::test_clock::wait_for(|| seen.exists(), Duration::from_secs(10), "the player's start");
        assert_eq!(std::fs::read_to_string(&seen).unwrap(), "\"phosphor\"");
    }

    #[test]
    fn a_kill_without_an_exit_confirmation_cancels_the_launch() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Test.gb");
        std::fs::write(&path, [1; 32]).unwrap();
        let game = frozen::Game {
            system: "gb".into(), path, emulator: "pocket-core".into(), core: "gambatte".into(),
            mark: None, patches: Vec::new(),
        };
        // A real process group, but no waiter publishes its exit until preparation returns.
        let mut old = std::process::Command::new("sleep").arg("20").process_group(0).spawn().unwrap();
        let pgid = old.id() as i32;
        // The game said that it saved: that allows ending it, not going on before it is gone.
        let group = pocket_ui::fast_switch::PocketCoreGroup::of(pgid).unwrap();
        let (receipt, token) = (dir.path().join("exit"), std::num::NonZeroU64::new(7).unwrap());
        std::fs::write(&receipt, format!("{pgid} saved - ended {token}\n")).unwrap();
        let proof = || pocket_ui::exit_receipt::ReceiptFor::read(&receipt, &group, token).unwrap();
        let launch = || prepare_with_external_check("Test", &game, dir.path(), false, false, vec![(group.clone(), proof())],
            None, None, (pocket_ui::emu_choice::From::Default, None), |_| pocket_ui::perf_fan::FanKeeper::system(),
            || Ok(false), softpatch::Answers::default(), |_, _| None, false).0;
        let first = launch();
        assert_eq!(old.wait().unwrap().signal(), Some(libc::SIGKILL));
        assert!(matches!(first, Outcome::Cancelled(_)), "SIGKILL alone must never release the saves");
        pocket_ui::fast_switch::note_ended(pgid);
        assert!(matches!(launch(), Outcome::Ready { .. }), "the reaped process no longer blocks the game");
    }
}
