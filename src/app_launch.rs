//! Launch preparation runs beside the insertion animation. The selected route and save policy are captured once;
//! only the matching pending launch may start a process, after at least one response frame was painted.
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use pocket_ui::{control, emu_settings, frozen, standalone};
use super::{App, Notice, Player, Run, UserEvent};

enum Outcome {
    Cancelled(String),
    Missing(String),
    Empty(String),
    /// BaseOS native PICO-8 validation failed during launch preparation for a normal cart:
    /// retry once as a full hosted `pocket-core` (`fake08`) session instead of aborting.
    #[cfg(target_os = "linux")]
    RetryHostedPico8(String),
    /// `note`: the start plays with something else than chosen or usual, and says so (`swap_note`).
    /// `controls`: a standalone emulator's saved controls for another controller were set aside (`stale_controls`).
    Ready { at: frozen::AtLaunch, wait: bool, resumable: bool, preview: bool, env: Vec<(&'static str, String)>, note: Option<String>, controls: Option<String> },
}

pub(crate) struct Pending {
    pub run: Run,
    pub name: String,
    pub asked: f64,
    pub animation: Option<Duration>,
    pub painted: bool,
    pub skipped: bool,
    /// The game begins from its start, its moment left on the card (`app_core_reload`).
    pub from_start: bool,
    pub cancelled: Option<String>,
    rx: Receiver<(Outcome, pocket_ui::perf_fan::FanKeeper)>,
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
        // A game that goes by the clock, with the clock not set: asked first (`app_clock::clock_first`).
        if self.clock_first(&system, &name, &path) { return; }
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
        // The Cabinet's TV stops playing before the game starts (prototype, `pocket_ui::showcase`), unless A just
        // took its game over (`grow`): then the run is ending by itself.
        self.cabinet.tv.showcase_stop();
        self.pocket_tv_ui.showcase_stop();
        if !grow {
            self.cabinet.tv.grow = None;
        }
        self.pending_launch = Some(Pending { run, name: name.clone(), asked, animation, painted: false, skipped: false, from_start: false, cancelled: None, rx });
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
            let prepared = prepare(&name, &game, &data, kids, pixel, shared(), shown, drains, java.as_deref(), romm.as_deref(), swap, fan);
            let _ = tx.send(prepared);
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
        let (outcome, fan) = match p.rx.try_recv() {
            Ok((o, fan)) => (o, Some(fan)),
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => (Outcome::Empty(pocket_ui::fallback::not_started_notice_on(&p.run.system, &p.name, None)), None),
        };
        // B still wins if the worker sent Ready just before the UI polled it.
        let outcome = p.cancelled.take().map(Outcome::Cancelled).unwrap_or(outcome);
        self.perf_fan_launch_ready(fan);
        self.java_fetch = None;
        // What the RomM save sync before the start did (`app_romm::SaveSync`): the start's note when nothing else is.
        let save_note = self.romm.get_mut().fetch.take().and_then(|f| f.saves.as_ref().and_then(|s| s.start_note()));
        let Some(p) = self.pending_launch.take() else { return };
        match outcome {
            // Both said when both are there (an emulator swap and a save that didn't come from RomM).
            Outcome::Ready { at, wait, resumable, preview, env, note, controls } => {
                // Keep the initiating view intact until the start can no longer be cancelled.
                self.card = None;
                self.switcher = None;
                let note = match (note, save_note) {
                    (Some(n), Some(s)) => Some(format!("{s} · {n}")),
                    (n, s) => n.or(s),
                };
                self.launch_prepared(p, at, wait, resumable, preview, env, note, controls)
            }
            #[cfg(target_os = "linux")]
            Outcome::RetryHostedPico8(fallback_msg) => {
                let already_retried = self.pico8_native_retried.as_deref() == Some(p.run.path.as_path());
                let host_available = pocket_ui::proc::mock() || std::path::Path::new(super::host_bin()).exists();
                if can_retry_hosted_pico8_from_prepare(&p.run.path, already_retried, host_available) {
                    let Run { system, path, .. } = p.run;
                    println!("pico-8: native check failed during preparation, retrying {} in hosted fake08", path.display());
                    self.pico8_force_hosted = Some(path.clone());
                    self.queue_launch(system.clone(), p.name.clone(), path.clone());
                    self.pico8_force_hosted = None;
                    if self.pending_launch.is_some() {
                        self.pico8_native_retried = Some(path);
                        return;
                    }
                    self.finish_failed_launch(p.name, system, path, Outcome::Empty(fallback_msg));
                } else {
                    let Run { system, path, .. } = p.run;
                    self.finish_failed_launch(p.name, system, path, Outcome::Empty(fallback_msg));
                }
            }
            outcome => {
                let Run { system, path, .. } = p.run;
                self.finish_failed_launch(p.name, system, path, outcome);
            }
        }
    }

    fn finish_failed_launch(&mut self, name: String, system: String, path: PathBuf, outcome: Outcome) {
        // The start never began: a RomM save sync that stopped waiting for it may write again.
        self.romm_saves_no_game();
        pocket_ui::covers::set_game_on(self.running.is_some());
        // A start that never began: how far its animation had got, for the way back out (`begin_failed_start`).
        let ran = self.launch_at.map_or(Duration::ZERO, |t| t.elapsed());
        self.launch_at = None;
        self.end_insert();
        pocket_ui::ui_sound::forget_waiting();
        self.pico8_native_retried = None;
        match outcome {
            Outcome::Cancelled(msg) => {
                self.loading = Default::default();
                self.toast = Some((msg, Instant::now()));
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
            Outcome::Ready { .. } => unreachable!(),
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

fn prepare(name: &str, game: &frozen::Game, data: &std::path::Path, kids: bool, pixel: bool,
    shared: bool, shown: bool, drains: Vec<i32>, java: Option<&pocket_ui::j2me_java::Fetch>, romm: Option<&super::app_romm::RommFetch>,
    swap: (pocket_ui::emu_choice::From, Option<String>), fan: impl FnOnce(bool) -> pocket_ui::perf_fan::FanKeeper) -> (Outcome, pocket_ui::perf_fan::FanKeeper) {
    prepare_with_external_check(
        name,
        game,
        data,
        kids,
        pixel,
        shared,
        shown,
        drains,
        java,
        romm,
        swap,
        fan,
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
    kids: bool,
    pixel: bool,
    shared: bool,
    shown: bool,
    drains: Vec<i32>,
    java: Option<&pocket_ui::j2me_java::Fetch>,
    romm: Option<&super::app_romm::RommFetch>,
    swap: (pocket_ui::emu_choice::From, Option<String>),
    fan: impl FnOnce(bool) -> pocket_ui::perf_fan::FanKeeper,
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
    for pgid in drains {
        if !pocket_ui::fast_switch::wait_ended(pgid, pocket_ui::quit::WINDOW_GRACE) {
            control::terminate_game(pgid, true);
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
    if hosted {
        pocket_ui::softpatch::migrate_legacy_for_game(data, system, path, core, game.mark.as_ref());
    }
    let at = if !frozen::available() { frozen::AtLaunch::Normal } else if shared {
        if hosted && frozen::resume_files(game).iter().any(|f| f.exists()) {
            frozen::AtLaunch::Fresh(frozen::SHARED)
        } else { frozen::AtLaunch::Note(frozen::SHARED) }
    } else { frozen::at_launch(game, shown) };
    let wait = shown && !hosted && standalone::auto_states(system, emulator, core, path).is_some();
    let resumable = frozen::is_frozen(game, &frozen::resume_files(game));
    // The core's own moments (armGBA, DSperate), as the picture is painted from them (`launch_picture::prepare_for_core`).
    let preview = hosted && pocket_ui::launch_picture::source_for_core(data, system, path, core).is_some();
    pocket_ui::trace::step("launch frozen checked");
    if matches!(at, frozen::AtLaunch::Fresh(_)) && !hosted { standalone::skip_next_resume(); }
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
    pocket_ui::on_start::note_started(data, path);
    (Outcome::Ready { at, wait, resumable, preview, env, note, controls }, keeper)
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
        let outcome = prepare_with_external_check("Game", &run, data, false, false, false, false, Vec::new(), None, None, (resolved.from, None),
            |_| pocket_ui::perf_fan::FanKeeper::system(), |_, _| None, false).0;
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
                false,
                false,
                Vec::new(),
                None,
                None,
                (From::Default, None),
                |_| pocket_ui::perf_fan::FanKeeper::system(),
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

        struct Exits(Vec<(Option<i32>, bool)>);
        impl winit::application::ApplicationHandler<UserEvent> for Exits {
            fn resumed(&mut self, _: &ActiveEventLoop) {}
            fn window_event(&mut self, _: &ActiveEventLoop, _: winit::window::WindowId, _: winit::event::WindowEvent) {}
            fn user_event(&mut self, _: &ActiveEventLoop, event: UserEvent) {
                if let UserEvent::GameExited { pgid, ok, .. } = event {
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
        let pid = crate::spawn_game(events.create_proxy(), &run, &[]).unwrap();
        crate::test_clock::wait_for(|| run.path.exists(), Duration::from_secs(5), "game running");
        assert!(!wait_ended(pid, Duration::from_millis(100)));
        events.pump_app_events(Some(Duration::ZERO), &mut exits);
        assert!(exits.0.is_empty(), "GameExited while the game was running");
        std::fs::remove_file(&run.path).unwrap();
        assert!(wait_ended(pid, crate::test_clock::timeout(Duration::from_secs(5))), "the next launch is still blocked");
        crate::test_clock::wait_for(|| {
            events.pump_app_events(Some(Duration::from_millis(10)), &mut exits);
            !exits.0.is_empty()
        }, Duration::from_secs(5), "GameExited");
        assert_eq!(exits.0, [(Some(pid), false)], "the kernel supplied no exit status");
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
        let launch = || prepare("Test", &game, dir.path(), false, false, false, false, vec![pgid],
            None, None, (pocket_ui::emu_choice::From::Default, None), |_| pocket_ui::perf_fan::FanKeeper::system()).0;
        let first = launch();
        assert_eq!(old.wait().unwrap().signal(), Some(libc::SIGKILL));
        assert!(matches!(first, Outcome::Cancelled(_)), "SIGKILL alone must never release the saves");
        pocket_ui::fast_switch::note_ended(pgid);
        assert!(matches!(launch(), Outcome::Ready { .. }), "the reaped process no longer blocks the game");
    }
}
