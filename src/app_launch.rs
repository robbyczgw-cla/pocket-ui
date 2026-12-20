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
        if self.pending_launch.is_some() { return; }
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
        // The route, and a saved choice it had to pass over: said at the start, never kept quiet (`swap_note`).
        let (resolved, dropped) = self.resolve_noting(sys, &path, host);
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
        pocket_ui::ui_sound::stop_for(!hosted);
        // A on the Cabinet's playing TV: the game goes on from there, its picture growing out of the TV, no insertion
        // (`App::showcase_hand_over`); pocket-core holds it still until the picture has grown.
        let grow = hosted && !port && self.showcase_hand_over(&path, &run.core);
        // An Android game (Ports & apps) starts like a game: its case goes into the crate that stands in for a console
        // (`insert_scene::STAND_IN`), and Android opens the app when the scene lets it (`app_android::spawn_android_game`).
        let app_game = system == pocket_ui::android_games::SYSTEM_ID && pocket_ui::device::android_profile();
        let animation = if port { None } else if grow { Some(super::app_cabinet_tv::HAND_HOLD) } else { self.launch_animation_held(&path, hosted, hosted || app_game) };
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
        if !grow {
            self.cabinet.tv.grow = None;
        }
        self.pending_launch = Some(Pending { run, name: name.clone(), asked, animation, painted: false, skipped: false, cancelled: None, rx });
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
            outcome => {
                // The start never began: a RomM save sync that stopped waiting for it may write again.
                self.romm_saves_no_game();
                pocket_ui::covers::set_game_on(self.running.is_some());
                // A start that never began: how far its animation had got, for the way back out (`begin_failed_start`).
                let ran = self.launch_at.map_or(Duration::ZERO, |t| t.elapsed());
                self.launch_at = None;
                self.end_insert();
                pocket_ui::ui_sound::forget_waiting();
                let Run { system, path, .. } = p.run;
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
                        self.begin_failed_start(&path, &system, &p.name, ran);
                    }
                    Outcome::Empty(msg) => {
                        self.notice = Some(pocket_ui::start_failed::lead_on(Notice::new(msg), &p.name, &system, &path));
                        self.big_note_failure(&path, &system, &p.name);
                        self.begin_failed_start(&path, &system, &p.name, ran);
                    }
                    Outcome::Ready { .. } => unreachable!(),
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
    }
}

/// Tests (`POCKETUI_MOCK`, `POCKETUI_TEST_PREPARE_HOLD=1`): the preparation waits (at most 2 s) until the first response
/// to A and four more are painted and `TEST_PREPARE_RELEASED` lets it go, and says when it got past that (`TEST_PREPARED`). So whether A
/// paints before the preparation is done is a fact of the order, not of how fast the computer is (tests/launch_response.rs).
pub(crate) static TEST_PREPARE_RELEASED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub(crate) static TEST_PREPARED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn prepare(name: &str, game: &frozen::Game, data: &std::path::Path, kids: bool, pixel: bool,
    shared: bool, shown: bool, drains: Vec<i32>, java: Option<&pocket_ui::j2me_java::Fetch>, romm: Option<&super::app_romm::RommFetch>,
    swap: (pocket_ui::emu_choice::From, Option<String>), fan: impl FnOnce(bool) -> pocket_ui::perf_fan::FanKeeper) -> (Outcome, pocket_ui::perf_fan::FanKeeper) {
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
    pocket_ui::trace::step("launch files checked");
    #[cfg(target_os = "linux")]
    if !pocket_ui::proc::mock() {
        let runner = pocket_ui::emu_choice::Runner::new(emulator, core);
        if let Some(message) = super::app_emu_choice::rocknix_problem(&runner, system) {
            return (Outcome::Empty(message), fan(false));
        }
    }
    // What plays instead of the chosen or usual emulator, said at the start (`swap_note`): the saved choice the resolver
    // passed over, else the platform's own swap (Saturn's BIOS, PICO-8, H700 gpSP, Mode 7 HD).
    let (from, dropped) = swap;
    #[cfg(all(target_os = "linux", not(target_os = "android")))]
    let note = dropped.or_else(|| platform_note(system, path, emulator, core, from, data));
    #[cfg(not(all(target_os = "linux", not(target_os = "android"))))]
    let note = { let _ = from; dropped };
    // The official PICO-8: an empty aarch64 folder would send start_pico8.sh to a program that isn't there (`hostsys`).
    #[cfg(target_os = "linux")]
    if system == "pico-8" && emulator == "pico-8" && !pocket_ui::proc::mock() {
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
            pocket_ui::fast_switch::wait_ended(pgid, Duration::from_secs(1));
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
        pico8_launcher: std::path::Path::new("/usr/bin/start_pico8.sh").is_file() || std::env::var_os("POCKETUI_TEST_PICO8_LAUNCHER").is_some(),
        mode7_without_core: &mode7,
    };
    pocket_ui::swap_note::platform(system, &pocket_ui::emu_choice::Runner::new(emulator, core), from, &here)
}
