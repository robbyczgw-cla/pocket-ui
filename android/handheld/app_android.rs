//! Android's handheld view (prototype, android/handheld/Cargo.toml): the App's side on Android, compiled only with the
//! `handheld` feature for Android. `android_main` sets the App's folders and runs the same `main` as on Linux. The
//! library is the Linux one, read from real folders (an es_systems.cfg made here, pointing at /storage/emulated/0/ROMs;
//! the view needs "All files access"). A game starts in the APK's own player (PlayerActivity, `launchPath`), and its end
//! is the Activity coming back (`android_resumed`): the shelf again, and the way back with the last picture the player left.
use super::{App, Run, UserEvent, CANCEL};
use pocket_ui::pad::{Button, PadEvent};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, KeyEvent, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoopBuilder, EventLoopProxy};
use winit::keyboard::{KeyCode, NativeKeyCode, PhysicalKey};
use winit::platform::android::activity::AndroidApp;
use winit::platform::android::EventLoopBuilderExtAndroid;

/// QA only: the RetroAchievements server answered from the device (the player's own, the sign-in page here asks it too).
#[cfg(feature = "ra-replay")]
#[path = "../player/src/ra_replay.rs"]
mod ra_replay;

/// A large game picked through Android's folder picker, checked before the player opens it.
#[path = "direct_document.rs"]
mod direct_document;
/// A pad that reports its D-pad as keys and as hat axes makes one step a press.
#[path = "pad_once.rs"]
mod pad_once;
/// A start's number, and its one end.
#[path = "launch_attempt.rs"]
mod launch_attempt;
/// The card writer, waited for while Android's main thread waits for us.
#[path = "brief_settle.rs"]
mod brief_settle;
/// Pocket Media: Android's own player behind the shared contract, in a process of its own.
#[path = "media.rs"]
mod media;
/// That player's page without Android: its keys, its touch and what it paints.
#[path = "media_page.rs"]
mod media_page;
/// A film's pictures, their look and the page over them, on that process's screen.
#[path = "media_gl.rs"]
mod media_gl;
static PAD_ONCE: Mutex<pad_once::PadOnce> = Mutex::new(pad_once::PadOnce::new());

static ANDROID_MAIN_GUARD: pocket_ui::android_handheld::MainEntryGuard = pocket_ui::android_handheld::MainEntryGuard::new();
static ANDROID: Mutex<Option<AndroidApp>> = Mutex::new(None);
static PROXY: Mutex<Option<EventLoopProxy<UserEvent>>> = Mutex::new(None);
/// The start under way, by its number (Java gets it with every call and names it in every answer), and the game the player
/// has: when it started, its file and system (`launch_attempt`). Starts begin, and the game is taken back, on the loop only.
static LAUNCHES: launch_attempt::Attempts<(Instant, PathBuf, String)> = launch_attempt::Attempts::new();
static SETTLE: brief_settle::BriefSettle = brief_settle::BriefSettle::new();
/// The emulator app of the game out in another app (`spawn_app_game`): a quick way back from Azahar asks for its setup.
static APP_PACKAGE: Mutex<Option<String>> = Mutex::new(None);
/// Why the emulator app wasn't opened (`android_start_refused`), a word of `android_handheld::app_start_failed`, for `game_exited`'s notice.
static APP_START_FAILED: Mutex<Option<String>> = Mutex::new(None);
/// The start (`LAUNCHES`) the Activity handed to another emulator app: this window back in focus is the way back, also
/// when the app closed before this window went (Azahar before its setup, night QA 27.11.2026: no `resumed` came). 0: none.
static APP_HANDED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// This window lost the focus (or went) since the last start in another emulator app (`back_from_app`): its next focus can be
/// the way back. Not yet on a cold start from the Continue widget, whose first focus comes after the hand-over.
static APP_LEFT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The launch refusal, including a localized BIOS message from a path or a picked folder.
static LAUNCH_ERROR: Mutex<Option<String>> = Mutex::new(None);
/// The start (`LAUNCHES`) whose route `HandheldActivity.startGame` confirmed, and which hand-over to Android it was
/// (`HandheldActivity.HAND_OFFS`): only a view in front said after it is that start's way back (`way_back_in_front`).
/// A failed route leaves it unset, so that start's end is never taken for a way back.
static ROUTED: Mutex<Option<(u64, u64)>> = Mutex::new(None);
/// Tracks the active secondary-display game session (`Play on: Lower screen`) by its concrete `launch_id` reported by
/// `HandheldActivity.startGame`: keeps the top display dark only while a confirmed secondary launch is running, and
/// rejects duplicate, stale, or foreign `PlayerEnded` notifications.
static SECONDARY_SESSION: pocket_ui::android_handheld::SecondaryLaunchTracker = pocket_ui::android_handheld::SecondaryLaunchTracker::new();

pub(crate) fn secondary_game_dark() -> bool {
    SECONDARY_SESSION.is_secondary_active() && LAUNCHES.released()
}
/// True once `android_main` restored saves/settings from an existing visible `pocket-ui/` mirror on a fresh install.
static STARTUP_MIRROR_RESTORED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// How an import of saves ended that `android_main` went on with, until it is said.
static STARTUP_IMPORT: std::sync::Mutex<Option<&'static str>> = std::sync::Mutex::new(None);

fn bridge(name: &str, args: &[&str]) -> String {
    pocket_ui::platform::android::strings(name, args).unwrap_or_default()
}

#[no_mangle]
fn android_main(app: AndroidApp) {
    android_logger::init_once(android_logger::Config::default().with_tag("PocketHandheld").with_max_level(log::LevelFilter::Info));
    if !ANDROID_MAIN_GUARD.try_enter() {
        log::warn!("android_main: duplicate entry in running :handheld process; returning without starting a second EventLoop");
        return;
    }
    stdio_to_log();
    // SAFETY: both pointers come from the live NativeActivity that is calling us.
    if let Err(e) = unsafe { pocket_ui::platform::android::initialize(app.vm_as_ptr().cast(), app.activity_as_ptr().cast()) } {
        log::error!("activity bridge: {e}");
    }
    // The first start speaks the device's language, as the Mobile view and the permission dialog do: `i18n::system_default`
    // reads `LANG` while settings.json has no language yet (a German Odin opened on "Welcome to your Pocket" in English, 13.11.).
    // A choice made in Settings is in settings.json and wins.
    if std::env::var_os("LANG").is_none_or(|l| l.is_empty()) {
        let lang = bridge("language", &[]);
        if !lang.is_empty() {
            std::env::set_var("LANG", lang);
        }
    }
    // Android TV or Google TV: TV mode for the whole view (`pocket_ui::tv_mode`: safe area, larger small type, the remote).
    let tv = bridge("isTelevision", &[]) == "true";
    pocket_ui::tv_mode::set(tv);
    if tv {
        log::info!("tv: Android says television: safe area {} %, remote keys, held OK's sheet", pocket_ui::tv_mode::safe_percent());
    }
    let files = PathBuf::from(bridge("dataPath", &[]));
    // An import of saves a kill interrupted goes on before a game can start (`save_import`). How it ended is said once.
    if let Some(ended) = pocket_ui::save_import::recover_import(&files) {
        log::info!("saves import: at the start: {ended:?}");
        *STARTUP_IMPORT.lock().unwrap_or_else(|e| e.into_inner()) = Some(super::app_save_backup::ended_sentence(&ended));
    }
    let data = files.join("handheld");
    let _ = std::fs::create_dir_all(&data);
    // Settings › System › Artwork storage: the artwork on a microSD card when it was put there (`media_place`), before
    // anything looks for a cover. A card that is out shows placeholders until it is back.
    let artwork = pocket_ui::media_place::activate(&data, Path::new("/storage"));
    if let Some(card) = artwork.card {
        log::info!("artwork: on the card {card} ({:?})", pocket_ui::media_place::state(&data));
    }
    // The folders picked with Android's folder picker (`picked`): upgrade any document-backed ROMs roots that now have
    // All files access before App loads favorites, recents and library metadata, then scan any new folders.
    pocket_ui::android_handheld::picked::set_data(&data);
    let (_, upgrade_trees) = refresh_picked(&data, Scan::New);
    if !upgrade_trees.is_empty() && pocket_ui::android_handheld::picked::upgrade_folders(&data, &upgrade_trees) {
        log::info!("picked folders: upgraded {} folder(s) to direct paths at startup", upgrade_trees.len());
    }
    let cache = app.internal_data_path().unwrap_or_else(|| files.clone()).join("handheld-tmp");
    let _ = std::fs::create_dir_all(&cache);
    let es = data.join("es_systems.cfg");
    // A core downloaded before it came into the APK: the APK's copy is used, the download goes (as in the Mobile view).
    let retired = pocket_ui::android_cores::retire_bundled(&files, |core| bridge("coreBundled", &[core]) == "true", !offers().is_empty());
    if !retired.is_empty() {
        eprintln!("downloaded cores now in the APK, download removed: {retired:?}");
    }
    // The phone's apps and cores and the choices in launcher.json, before the library: which systems are listed depends on them.
    let generation = phone_generation();
    if read_phone() {
        FRONT_READS.started(generation);
    }
    let (roots, systems) = system_list(&data);
    // Written only when it changes: the library's cache is kept while es_systems.cfg is the same (`library_cache`).
    if let Err(e) = pocket_ui::android_handheld::files::keep_system_list(&es, &systems) {
        log::error!("es_systems.cfg: {e}");
    }
    // Fresh install or new handheld with an existing visible `pocket-ui/` mirror: restore saves, states and central
    // settings safely before recents and Settings load, never overwriting newer data.
    if bridge("filesAccess", &[]) == "true" && pocket_ui::android_save_mirror::is_fresh_install(&files, &data) {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let known = pocket_ui::android_save_mirror::known_from_es_systems(&es, &launcher_json());
        if let Some(restored) = pocket_ui::android_save_mirror::startup_restore_if_fresh(&files, &data, Path::new("/storage"), &known, now) {
            log::info!(
                "save mirror: fresh-install restore from {} (games={}, settings={}, copied={})",
                restored.target.mirror_dir.display(),
                restored.report.restored_games,
                restored.report.settings_files,
                restored.report.copied_files
            );
            if restored.report.copied_files > 0 {
                STARTUP_MIRROR_RESTORED.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }
    // What the Mobile view kept (its choices, favourites, case stickers), once, onto the same games here (`mobile`).
    let carried = pocket_ui::android_handheld::mobile::carry(&data, &files, &systems);
    if carried != Default::default() {
        log::info!("handheld: from the Mobile view: {carried:?}");
    }
    // Start folder discovery on the first foreground transition with the current permission.
    // The folders read through Android are listed again once the view is in front (`android_read_folders_again`).
    // What was played in the Mobile view: its last start and play time on this view's shelf (Continue, the recent games,
    // "Last played …" instead of "Not played yet").
    // The game this view's last process ended in comes first (`startup_recents`): on this shelf's Continue, saved.
    let (recents, taken) = pocket_ui::android_handheld::files::startup_recents(&data, &launcher_json(), &systems);
    pocket_ui::android_handheld::files::keep_for_app(recents);
    if taken > 0 {
        log::info!("handheld: play history of {taken} games taken from the Mobile view");
    }
    log::info!("handheld: data {} games in {roots:?}", data.display());
    // The tallies and the sign-in of RetroAchievements are the app's (the player and the Mobile view keep them there).
    if let Err(e) = pocket_ui::android_handheld::share_account(&data, &files) {
        log::error!("achievements folder: {e}");
    }
    // The sign-in is one file in the app's folder too (the player reads it there).
    pocket_ui::achievements::account::share_in(&files);
    // The shelf's moments are the player's: `states/<key>/<stem>` (the open case, Continue, the card's slots).
    pocket_ui::slots::set_resolver(state_base);
    #[cfg(feature = "ra-replay")]
    pocket_ui::achievements::http::set_qa_transport(|_| Box::new(ra_replay::Replay::new(0)));
    // "The host is there": every system the player plays starts as pocket-core's do on Linux (the start's scene waits for
    // the game). The player is the APK's; this file only says it is there.
    let host = data.join("pocket-core-is-the-apk-player");
    if !host.exists() {
        let _ = std::fs::write(&host, b"");
    }
    std::env::set_var("POCKETUI_HOST_BIN", &host);
    // Before any thread starts: the App reads these once (`main`).
    std::env::set_var("POCKETUI_DATA", &data);
    // The player's screenshots (Options › Screenshot, `screenshot_name`) are this view's: Settings › Screen & sound › Screenshots and the
    // game card's row read the app's folder, not the card's (Linux's `/storage/roms/screenshots`).
    std::env::set_var("POCKETUI_SCREENSHOTS", files.join("screenshots"));
    std::env::set_var("POCKETUI_ES_SYSTEMS", &es);
    std::env::set_var("TMPDIR", &cache);
    std::env::set_var("HOME", &data);
    // The BIOS checks (Console page, Add games, Game check) look in the `bios` folder of each games folder this view reads, as
    // the player takes them (`bios_for`), not in Linux's `/storage/roms/bios`.
    // Last, the player's own copies (`BiosFiles.java`, `<files>/bios`): a BIOS it took in before still plays.
    let _ = PRIVATE_FILES.set(files.clone());
    pocket_ui::hostsys::set_games_roots(bios_roots);
    *ANDROID.lock().unwrap_or_else(|p| p.into_inner()) = Some(app);
    super::main();
}

/// A game handed to another emulator app (`Launch::handed`) and this window has the focus again: the app is gone, also
/// when Android brought no `resumed` (it closed before this window went).
fn app_back_in_focus() -> bool {
    use std::sync::atomic::Ordering;
    pocket_ui::android_handheld::back_from_app(APP_HANDED.load(Ordering::SeqCst), LAUNCHES.current(), LAUNCHES.playing(), APP_LEFT.load(Ordering::SeqCst))
}

/// A game is out in the player and the player left a start error (`save_trouble::report_start_failed`): it is over.
fn start_error_waiting() -> bool {
    LAUNCHES.playing() && pocket_ui::platform::android::data_dir().join("player-start-error").is_file()
}

/// The first start's look at the device (`android_first_start::look`), on a thread: at start, and again when the view comes
/// back with the right to read the files it hadn't before (All files access given in Android's settings meanwhile).
fn look_for_games() {
    let job = || {
        static SCAN: Mutex<()> = Mutex::new(());
        let _scan = SCAN.lock().unwrap_or_else(|p| p.into_inner());
        let can_read = bridge("filesAccess", &[]) == "true";
        if pocket_ui::android_first_start::facts().is_some_and(|f| f.folders.is_some() && f.can_read == can_read) {
            return;
        }
        let facts = pocket_ui::android_first_start::look(Path::new("/storage"), can_read);
        log::info!("first start: {} games folders found (files readable: {can_read})", facts.folders.map_or(0, |f| f.len()));
    };
    if std::thread::Builder::new().name("first-start-look".into()).spawn(job).is_err() {
        job();
    }
}

/// The folders this view reads and its system list: the ROMs folders of internal storage and of every card, with their real
/// names (`android_handheld`), then the games folders taken on the first start (`android_first_start::kept_folders`).
fn system_list(data: &Path) -> (Vec<PathBuf>, String) {
    // Once a process: what each /storage entry is and why it is or isn't read, for a tester's report.
    static LOGGED: std::sync::Once = std::sync::Once::new();
    LOGGED.call_once(|| {
        for line in pocket_ui::android_handheld::storage_report(Path::new("/storage")) {
            log::info!("storage: {line}");
        }
    });
    let mut roots = all_roots(data, true);
    // No ROMs folder yet: the systems are listed under internal storage's, read again when the view comes back.
    if roots.is_empty() {
        roots.push(PathBuf::from("/storage/emulated/0/ROMs"));
    }
    // The Android games (Ports & apps) are a system of their own, in this view's folder (`app_android_games`).
    let systems = pocket_ui::android_games::with_es_entry(&pocket_ui::play_route_cfg::es_systems(&roots), &data.join(pocket_ui::android_games::FOLDER));
    (roots, systems)
}

/// The system list written again when the folders changed (a card put in or taken out while the view was away): a few
/// directory listings of /storage and one small file compared, written only when it differs (`keep_system_list`).
fn refresh_system_list() {
    let Some(data) = std::env::var_os("POCKETUI_DATA").map(PathBuf::from) else { return };
    let (roots, systems) = system_list(&data);
    let es = std::env::var_os("POCKETUI_ES_SYSTEMS").map(PathBuf::from).unwrap_or_else(|| data.join("es_systems.cfg"));
    match pocket_ui::android_handheld::files::keep_system_list(&es, &systems) {
        Ok(true) => {
            log::info!("folders changed, reading {roots:?}");
            // What each /storage entry is now (a card put in since the start's line).
            for line in pocket_ui::android_handheld::storage_report(Path::new("/storage")) {
                log::info!("storage: {line}");
            }
        }
        Ok(false) => {}
        Err(e) => log::error!("es_systems.cfg: {e}"),
    }
}

/// Refreshes `es_systems.cfg` and drops cached state keys after a picked-folder upgrade on the UI thread.
pub(crate) fn refresh_system_list_now() {
    refresh_system_list();
    forget_keys();
}

/// A games folder taken on the first start: kept, and the system list written again with it (the App reads it again).
pub(crate) fn add_games_folder(folder: &Path) {
    let Some(data) = std::env::var_os("POCKETUI_DATA").map(PathBuf::from) else { return };
    pocket_ui::android_first_start::keep_folder(&data, folder);
    let (roots, systems) = system_list(&data);
    let es = std::env::var_os("POCKETUI_ES_SYSTEMS").map(PathBuf::from).unwrap_or_else(|| data.join("es_systems.cfg"));
    match pocket_ui::android_handheld::files::keep_system_list(&es, &systems) {
        Ok(_) => log::info!("first start: games folder {} added, reading {roots:?}", folder.display()),
        Err(e) => log::error!("es_systems.cfg: {e}"),
    }
}

/// The App's event loop on this Activity (`main` builds it). The volume keys are the App's, as on Linux (`quick.rs`):
/// Vol± steps the media volume with pocket-ui's own level bar, START + Vol the brightness, and Android's volume panel
/// stays away (winit leaves them to Android unless told).
pub(crate) fn attach(builder: &mut EventLoopBuilder<UserEvent>) {
    media::register();
    if let Some(app) = ANDROID.lock().unwrap_or_else(|p| p.into_inner()).take() {
        let builder = builder.with_android_app(app);
        // A TV's volume is the TV's or the sound bar's (HDMI-CEC): Android TV sets it with its own panel (`tv_mode`).
        if !pocket_ui::tv_mode::on() {
            builder.handle_volume_keys();
        }
    }
}

/// The App's println and eprintln in logcat, routed through the shared fault-tolerant bounded pipe reader.
fn stdio_to_log() {
    let _ = pocket_ui::stdio_log::install(|line| log::info!("{line}"));
}

/// The APK's own core for a system (android/cores.lock.json, as the Mobile view's `bundled_core`).
fn bundled_core(system: &str) -> Option<&'static str> {
    pocket_ui::play_route::bundled_core(system)
}

// ---- what the phone has (`play_route`) ---------------------------------------------------------------------------------

/// The core packages the download channel offers, from the APK's asset (`coreOffers`): what the Download row fetches.
fn offers() -> &'static [pocket_ui::android_cores::CorePackage] {
    static OFFERS: std::sync::OnceLock<Vec<pocket_ui::android_cores::CorePackage>> = std::sync::OnceLock::new();
    OFFERS.get_or_init(|| {
        let mut offers = pocket_ui::android_cores::packages(bridge("coreOffers", &[]).as_bytes()).unwrap_or_default();
        // A core the APK carries is never a download.
        offers.retain(|p| bridge("coreBundled", &[&p.core]) != "true");
        offers
    })
}

/// launcher.json, the Mobile view's file: its choices, the Game Boy core and the channel's address come from it.
fn launcher_json() -> String {
    pocket_ui::android_handheld::files::launcher_json(&pocket_ui::platform::android::data_dir())
}

/// The download channel: the address the APK was built with, else the one saved in launcher.json (empty: not open yet).
fn channel_url(json: &str) -> String {
    let built_in = bridge("coreCatalogUrl", &[]);
    pocket_ui::android_handheld::files::channel_url(json, &built_in)
}

/// Bundled libraries are immutable during this process. Downloaded ones can
/// appear or disappear between the startup scan and the first visible frame.
fn phone_generation() -> Option<String> {
    let packages = bridge("packageGeneration", &[]);
    if packages.is_empty() { return None; }
    let files = pocket_ui::platform::android::data_dir();
    let mut installed = Vec::new();
    let cores = files.join("android-cores");
    if cores.try_exists().ok()? {
        for entry in std::fs::read_dir(cores).ok()? {
            let entry = entry.ok()?;
            let id = entry.file_name().into_string().ok()?;
            if entry.path().join(format!("lib{id}_libretro.so")).try_exists().ok()? {
                installed.push(id);
            }
        }
        installed.sort();
    }
    serde_json::to_string(&(packages, installed, launcher_json())).ok()
}

/// Reads the phone again: its emulator apps, the cores on it and the choices in launcher.json. At start, and whenever the
/// view is back in front (an app may have been installed, a core downloaded).
pub(crate) fn refresh_phone() {
    if !read_phone() {
        log::warn!("phone scan incomplete");
    }
}

fn read_phone() -> bool {
    use pocket_ui::play_route;
    static READ: Mutex<()> = Mutex::new(());
    let _read = READ.lock().unwrap_or_else(|p| p.into_inner());
    let json = launcher_json();
    let mut phone = play_route::Phone { channel_open: !channel_url(&json).is_empty(), gambatte: play_route::gambatte_from_json(&json), ..Default::default() };
    let apps = bridge("installedApps", &[&play_route::all_profiles()]);
    if !serde_json::from_str::<serde_json::Value>(&apps).is_ok_and(|v| v.is_object()) { return false; }
    phone.set_installed_apps(&apps);
    static CORE_IDS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    let core_ids = CORE_IDS.get_or_init(|| {
        let lock: serde_json::Value = serde_json::from_str(include_str!("../cores.lock.json")).unwrap_or_default();
        lock["cores"].as_array().into_iter().flatten().filter_map(|c| c["id"].as_str().map(str::to_string)).collect()
    });
    for core in core_ids {
        let Ok(path) = pocket_ui::platform::android::strings("corePath", &[core.as_str()]) else { return false };
        if !path.is_empty() {
            phone.cores.insert(core.clone());
        }
    }
    phone.offers = offers().iter().map(|p| play_route::CoreOffer { core: p.core.clone(), name: p.package.name.clone(), size: p.package.size }).collect();
    let changed = play_route::phone().is_some_and(|old| old.gambatte != phone.gambatte);
    state_lookup().set_core(phone.gambatte);
    play_route::set_phone(phone);
    if changed { forget_keys(); }
    play_route::set_prefs(play_route::prefs_from_json(&json));
    true
}

/// How a core download stands (`core_download_poll`).
pub(crate) enum CoreDownload {
    Running(String),
    Done,
    Failed(String),
}

static CORE_RUN: Mutex<Option<pocket_ui::android_core_run::Run>> = Mutex::new(None);

/// The Download row's A: fetch this core on unmetered Wi-Fi. Err: why not, in a sentence. A thread wakes the App every
/// 400 ms to read the progress (`UserEvent::LaunchPrepared` is its poll event).
pub(crate) fn start_core_download(core: &str, proxy: EventLoopProxy<UserEvent>) -> Result<(), String> {
    let mut slot = CORE_RUN.lock().unwrap_or_else(|p| p.into_inner());
    if slot.is_some() {
        return Err("Downloading".into());
    }
    let Some(offer) = offers().iter().find(|p| p.core == core).cloned() else { return Err("This system is not in the download channel.".into()) };
    let url = channel_url(&launcher_json());
    if url.is_empty() {
        return Err("This version of pocket-ui can't download this system.".into());
    }
    if bridge("unmeteredWifi", &[]) != "true" {
        return Err("Downloads wait for unmetered Wi-Fi.".into());
    }
    bridge("coreBegin", &[]);
    *slot = Some(pocket_ui::android_core_run::Run::start(offer, url));
    std::thread::spawn(move || {
        while CORE_RUN.lock().unwrap_or_else(|p| p.into_inner()).is_some() {
            std::thread::sleep(Duration::from_millis(400));
            if proxy.send_event(UserEvent::LaunchPrepared).is_err() {
                break;
            }
        }
    });
    Ok(())
}

/// The running download's state, None when there is none. A finished one is taken (and the phone read again, so the core
/// is there for the next launch).
pub(crate) fn core_download_poll() -> Option<CoreDownload> {
    let mut slot = CORE_RUN.lock().unwrap_or_else(|p| p.into_inner());
    let run = slot.as_ref()?;
    match run.poll() {
        None => {
            let bytes: u64 = bridge("coreProgress", &[]).parse().unwrap_or(0);
            let total = offers().iter().find(|p| p.core == run.core).map_or(0, |p| p.package.size);
            let size = |b: u64| format!("{:.1} MB", b as f64 / 1_000_000.0);
            Some(CoreDownload::Running(format!("{} · {} / {}", pocket_ui::i18n::tr("Downloading"), size(bytes), size(total))))
        }
        Some(result) => {
            *slot = None;
            drop(slot);
            refresh_phone();
            Some(match result {
                Ok(()) => CoreDownload::Done,
                Err(why) => {
                    log::warn!("core download: {why}");
                    CoreDownload::Failed(why.0)
                }
            })
        }
    }
}

/// The games folders this view reads: the ROMs folders of internal storage and of every card, then the folders taken on the
/// first start (`android_first_start::kept_folders`).
fn games_roots() -> Vec<PathBuf> {
    let data = std::env::var_os("POCKETUI_DATA").map(PathBuf::from).unwrap_or_default();
    all_roots(&data, true)
}

/// Every games folder the view reads, in order: the ROMs folders of internal storage and the cards (`roms_roots`), the first
/// start's folders (`kept_folders`), then the picked ones (`picked::roots`). A ROMs folder inside a picked folder read
/// through Android is left out (its games stand there already, `picked::covered`). `placeholders`: with the placeholder
/// folders of those read through Android (not for Pocket Sync, whose files must be the games themselves).
fn all_roots(data: &Path, placeholders: bool) -> Vec<PathBuf> {
    use pocket_ui::android_handheld::picked;
    let index = picked::Index::load(data);
    let mut roots = pocket_ui::android_handheld::roms_roots(Path::new("/storage"));
    roots.extend(pocket_ui::android_first_start::kept_folders(data));
    let mut roots = picked::without_covered(roots, &picked::covered(&index));
    for root in picked::roots(data, &index) {
        if placeholders || !root.starts_with(data.join(picked::DIR)) {
            roots.push(root);
        }
    }
    let mut seen = std::collections::HashSet::new();
    roots.retain(|r| seen.insert(r.clone()));
    roots
}

/// Which folders read through Android `refresh_picked` lists again.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scan {
    /// Only those without placeholders yet (a folder just picked, or the first start after the Mobile view).
    New,
    All,
}

/// Whether a kept listing still has a film or a song among its games, by the rule `sync` goes by.
fn lists_media(folder: &pocket_ui::android_handheld::picked::Folder) -> bool {
    let above = folder.id.split_once(':').map_or("", |(_, path)| path);
    folder.files.values().any(|doc| pocket_ui::document_library::is_media_document(above, &doc.relative))
}

/// A picked folder gave no games: the player is told why (`app_android_files::folder_unread`).
fn unread(index: &pocket_ui::android_handheld::picked::Index, tree: &str, word: &str, scan: Scan) {
    super::app_android_files::folder_unread(tree, index.folder(tree).is_some(), word, scan == Scan::New);
}

/// The folders picked with Android's folder picker (Android keeps the list, `PocketBase.roots`): each read by path where the
/// view can read it, else through Android, its placeholders made to match its listing (`picked::sync`; a provider's
/// listing of a few thousand files takes a moment: never on the UI thread). Folders Android no longer lists are forgotten.
/// Returns whether the folders or a placeholder changed, plus document-backed tree URIs ready to upgrade to direct paths
/// once All files access is granted.
fn refresh_picked(data: &Path, scan: Scan) -> (bool, Vec<String>) {
    use pocket_ui::android_handheld::picked;
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|p| p.into_inner());
    // Android's list as it is; a call that fails changes nothing (an empty answer would forget every folder).
    let trees: Vec<String> = match pocket_ui::platform::android::strings("selectedRoots", &[]).map(|j| serde_json::from_str(&j)) {
        Ok(Ok(trees)) => trees,
        Ok(Err(e)) => {
            log::warn!("picked folders: Android's list not read: {e}");
            return (false, Vec::new());
        }
        Err(e) => {
            log::warn!("picked folders: Android's list not read: {e}");
            return (false, Vec::new());
        }
    };
    let mut index = picked::Index::load(data);
    let before = index.clone();
    let mut changed = picked::forget_others(data, &mut index, &trees);
    let mut upgrade_trees = Vec::new();
    let can_read = bridge("filesAccess", &[]) == "true";
    for tree in &trees {
        match picked::mode(data, &index, tree, |p| can_read && picked::games_root(p)) {
            Ok(picked::Mode::Path(path)) => {
                if index.folder(tree).is_none() {
                    log::info!("picked folder: {} read where it is", path.display());
                    changed = true;
                }
                picked::keep_by_path(data, &mut index, tree);
            }
            Ok(picked::Mode::Documents(_))
                if index.folder(tree).is_some_and(|f| picked::is_folder_upgradeable(f, can_read, picked::games_root)) =>
            {
                upgrade_trees.push(tree.clone());
            }
            // A listing kept from before films and music had shelves of their own is read once more: `sync` leaves them out.
            Ok(picked::Mode::Documents(_)) if scan == Scan::New && index.folder(tree).is_some_and(|f| !lists_media(f)) => {}
            Ok(picked::Mode::Documents(at)) => match pocket_ui::platform::android::strings("scanLibrary", &[tree]) {
                Ok(json) => match serde_json::from_str::<Vec<pocket_ui::document_library::Document>>(&json) {
                    Ok(docs) => match picked::sync(data, &mut index, tree, &docs) {
                        Ok(c) => {
                            log::info!("picked folder: {} files read through Android ({})", docs.len(), at.display());
                            changed |= c;
                        }
                        Err(e) => {
                            log::warn!("picked folder: placeholders not made: {e}");
                            unread(&index, tree, "", scan);
                        }
                    },
                    Err(e) => {
                        log::warn!("picked folder: listing not read: {e}");
                        unread(&index, tree, "", scan);
                    }
                },
                // Android took the grant back, the card is out: the placeholders of the last listing stay.
                Err(e) => {
                    log::warn!("picked folder: not listed: {e}");
                    unread(&index, tree, &bridge("listingTrouble", &[]), scan);
                }
            },
            Err(why) => {
                log::warn!("picked folder: can't be read ({why:?})");
                unread(&index, tree, "", scan);
            }
        }
    }
    if index != before {
        if let Err(e) = index.save(data) {
            log::warn!("picked folders: {e}");
        }
    }
    (changed, upgrade_trees)
}

/// Settings › Games › Pick a folder… (and "Your games", the "Read your games" sheet): Android's folder picker. The view
/// reads the folder once it is back in front (`android_read_folders_again`).
pub(crate) fn pick_folder() {
    bridge("chooseFolderAt", &[""]);
    watch_picker();
}

/// Android's folder picker was asked for. Where there is none the view stays in front and nothing calls back: it looks for a
/// moment whether the picker came up, and says so when it didn't.
pub(crate) fn watch_picker() {
    super::app_android_files::folder_asked();
    let Some(proxy) = PROXY.lock().unwrap_or_else(|p| p.into_inner()).clone() else { return };
    let watch = move || {
        for _ in 0..30 {
            std::thread::sleep(std::time::Duration::from_millis(100));
            if super::app_android_files::picker_said(&bridge("folderTrouble", &[])) {
                let _ = proxy.send_event(UserEvent::FoldersRead(Vec::new()));
                return;
            }
        }
    };
    if let Err(e) = std::thread::Builder::new().name("folder-picker".into()).spawn(watch) {
        log::warn!("folder picker: not watched: {e}");
    }
}

/// The app's files folder, whose `bios` holds the player's own BIOS copies (`BiosFiles.java`).
static PRIVATE_FILES: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Where the BIOS checks look (`hostsys::set_games_roots`): the `bios` folder of each games folder, then the player's own copies.
fn bios_roots() -> Vec<PathBuf> {
    games_roots().into_iter().chain(PRIVATE_FILES.get().cloned()).collect()
}

/// The BIOS files of `system` in the ROMs folders' `bios` (any case; Dreamcast's in `bios/dc` too), as the Mobile view hands
/// them over (`android_handheld::bios_files`): `[{"uri", "name"}]` for the player's own BIOS folder.
fn bios_for(system: &str) -> String {
    let data = std::env::var_os("POCKETUI_DATA").map(PathBuf::from).unwrap_or_default();
    let picked = pocket_ui::android_handheld::picked::Index::load(&data);
    let list: Vec<_> = pocket_ui::android_handheld::bios_files(system, &games_roots())
        .into_iter()
        .map(|(file, name)| {
            // A BIOS of a folder read through Android: its document, not the placeholder.
            let uri = pocket_ui::android_handheld::picked::document(&data, &picked, &file).map_or_else(|| format!("file://{}", file.display()), |(uri, ..)| uri);
            serde_json::json!({"uri": uri, "name": name})
        })
        .collect();
    serde_json::Value::from(list).to_string()
}

/// Keep name-based lookups and Sync on the same core selection. A completed
/// phone scan publishes it immediately, even during the first five seconds.
fn state_lookup() -> std::sync::MutexGuard<'static, pocket_ui::android_handheld::StateBaseLookup> {
    use pocket_ui::android_handheld::StateBaseLookup;
    static LOOKUP: Mutex<StateBaseLookup> = Mutex::new(StateBaseLookup::new());
    LOOKUP.lock().unwrap_or_else(|p| p.into_inner())
}

fn read_gambatte() -> bool {
    pocket_ui::play_route::gambatte_from_json(&launcher_json())
}

/// Pocket-to-Pocket sync's view of this device (`pocket_sync::Layout::android`): the games in the ROMs folders this view reads,
/// their saves where the player keeps them (`saves/<key>/<stem>.<ext>`, the key as [`game_key`] makes it), replaced saves in
/// the app's own `sync-backups`. Game Boy keys use the current phone settings.
pub(crate) fn pocket_sync_layout() -> pocket_ui::pocket_sync::Layout {
    let files = pocket_ui::platform::android::data_dir();
    let data = std::env::var_os("POCKETUI_DATA").map(PathBuf::from).unwrap_or_default();
    // The games themselves only: a folder read through Android has placeholders, no files to send or compare.
    let roots = all_roots(&data, false);
    let key = std::sync::Arc::new(|path: &Path, system: &str| {
        let gambatte = state_lookup().core(read_gambatte);
        pocket_ui::android_handheld::game_key(path, system, gambatte)
    });
    pocket_ui::pocket_sync::Layout::android(roots, files.join("saves"), files.join("sync-backups"), key)
}

fn refresh_keys(gambatte: bool) -> pocket_ui::android_handheld::StateKeys {
    let es = std::env::var_os("POCKETUI_ES_SYSTEMS").map(PathBuf::from).unwrap_or_default();
    let games: Vec<(String, PathBuf)> = pocket_ui::library::load(&es)
        .unwrap_or_default()
        .into_iter()
        .flat_map(|s| s.games.into_iter().map(move |g| (s.name.clone(), g.path)))
        .collect();
    pocket_ui::android_handheld::StateKeys::of(&games, gambatte)
}

/// `slots::base` for the handheld view: where the player keeps this game's states. With the ROM it is the player's own
/// key of that file; by name only, the list of the shelf's games (`StateKeys`).
fn state_base(system: &str, stem: &str, rom: Option<&Path>) -> Option<PathBuf> {
    let files = pocket_ui::platform::android::data_dir();
    state_lookup().resolve(&files, system, stem, rom, read_gambatte, refresh_keys)
}

/// Whether a return to the front reads the phone's facts again (`android_resumed`).
static FRONT_READS: pocket_ui::android_handheld::FrontReads = pocket_ui::android_handheld::FrontReads::new();

pub(crate) fn forget_keys() {
    FRONT_READS.started(None);
    state_lookup().forget_keys();
}

/// The game the player has, on the card (`LAUNCHES` is gone with this process).
fn playing_note() -> PathBuf {
    PathBuf::from(std::env::var_os("POCKETUI_DATA").unwrap_or_default()).join("android-playing.json")
}

/// One start of a game (`launch_attempt::Shelf`): what the view does as it goes on, and the calls to Java under its number.
struct Launch {
    proxy: EventLoopProxy<UserEvent>,
    attempt: u64,
    path: PathBuf,
    system: String,
    /// The other app's package (an emulator, an Android game); None: our own player.
    app: Option<String>,
}

impl Launch {
    /// A new start of `run`. What an earlier one left to say or was handed over as is over.
    fn begin(proxy: &EventLoopProxy<UserEvent>, run: &Run, app: Option<&str>) -> Self {
        let attempt = LAUNCHES.begin(app.is_some());
        *PROXY.lock().unwrap_or_else(|p| p.into_inner()) = Some(proxy.clone());
        *LAUNCH_ERROR.lock().unwrap_or_else(|p| p.into_inner()) = None;
        *APP_START_FAILED.lock().unwrap_or_else(|p| p.into_inner()) = None;
        // Only a game in another emulator app names its app: a quick way back from our own player is no Azahar's.
        *APP_PACKAGE.lock().unwrap_or_else(|p| p.into_inner()) = None;
        APP_HANDED.store(0, std::sync::atomic::Ordering::SeqCst);
        // Not away yet: another app takes the focus from this window first (`back_from_app`); with a start's scene, from its end on.
        APP_LEFT.store(false, std::sync::atomic::Ordering::SeqCst);
        Self { proxy: proxy.clone(), attempt, path: run.path.clone(), system: run.system.clone(), app: app.map(str::to_owned) }
    }

    /// The start under way, for the view's own look at it (Home, back in front).
    fn current(proxy: &EventLoopProxy<UserEvent>) -> Self {
        Self { proxy: proxy.clone(), attempt: LAUNCHES.current(), path: PathBuf::new(), system: String::new(), app: None }
    }

    fn refuse(&self, why: &str) {
        launch_attempt::refuse(self, self.attempt, launch_attempt::Refusal::Said(why.to_owned()));
    }

    /// Hands the game to Java, held back for the start's scene until `hold` (`startup::HOLD_UNTIL`), and stays with the
    /// start until its end.
    fn go(self, hold: Option<f64>, hold_call: &str, name: &str, args: &[&str]) {
        if !launch_attempt::ask(&self, self.attempt, hold.map(|_| hold_call), name, args) {
            return;
        }
        // Another app is given up when it isn't ready in time. Our own player may copy a big game first (its bar has Cancel).
        let limit = self.app.is_some().then_some(launch_attempt::READY_WITHIN);
        std::thread::spawn(move || {
            let skip = pocket_ui::startup::skip_path();
            let playing = move || hold.is_some_and(|until| pocket_ui::startup::clock_ms() < until) && !skip.exists();
            launch_attempt::follow(&self, self.attempt, hold.is_some().then_some(&playing as &dyn Fn() -> bool), limit);
        });
    }
}

impl launch_attempt::Shelf for Launch {
    type Game = (Instant, PathBuf, String);
    fn attempts(&self) -> &launch_attempt::Attempts<Self::Game> {
        &LAUNCHES
    }
    fn call(&self, name: &str, args: &[&str]) -> Result<String, String> {
        pocket_ui::platform::android::launch_call(name, self.attempt, args)
    }
    fn game_out(&self) {
        if LAUNCHES.out(self.attempt, (Instant::now(), self.path.clone(), self.system.clone())) {
            *APP_PACKAGE.lock().unwrap_or_else(|p| p.into_inner()) = self.app.clone().filter(|_| self.system != pocket_ui::android_games::SYSTEM_ID);
        }
    }
    fn scene_over(&self) {
        // Released before the app takes the screen: the suspend that brings is the hand-over, no cancel. And away only from
        // now: the shade pulled down during the scene is no leaving for the app.
        LAUNCHES.let_go(self.attempt, || APP_LEFT.store(false, std::sync::atomic::Ordering::SeqCst));
    }
    fn refused(&self) {
        // Said on the loop, where starts begin: what this thread did to the shelf could meet the next start
        // (`android_start_refused`).
        let _ = self.proxy.send_event(UserEvent::LaunchRoute { secondary: false, launch_id: 0, hand_off: 0, failed: true, error: String::new() });
    }
    fn handed(&self) {
        use std::sync::atomic::Ordering;
        if self.app.is_none() {
            return;
        }
        if !LAUNCHES.while_open(self.attempt, || APP_HANDED.store(self.attempt, Ordering::SeqCst)) {
            return;
        }
        // An app that closed at once may have given the focus back before this: that focus was no way back then
        // (`app_back_in_focus` wanted the hand-over), so it is looked at again, a moment later: an app still opening
        // (after the shade was pulled down meanwhile) has the focus by then, and is no way back.
        if APP_LEFT.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(1500));
            if LAUNCHES.is(self.attempt) && APP_HANDED.load(Ordering::SeqCst) == self.attempt {
                let _ = self.proxy.send_event(UserEvent::AppHanded);
            }
        }
    }
    fn now(&self) -> Instant {
        Instant::now()
    }
    fn pause(&self) {
        // The scene's end is met to a few milliseconds; after it a look costs a call to Java.
        let wait = if LAUNCHES.released() { 25 } else { 5 };
        std::thread::sleep(Duration::from_millis(wait));
    }
}

/// A game in the APK's player. The start's scene runs first (`HOLD_UNTIL` in `env`, the same hold pocket-core gets):
/// the player is made ready at once and comes when the scene is over or skipped.
pub(crate) fn spawn_game(proxy: EventLoopProxy<UserEvent>, run: &Run, env: &[(&str, String)]) -> Option<i32> {
    // Keep an unsaved previous recovery safe. The next note is only written
    // after core initialization or a successful handoff to an external app.
    pocket_ui::android_handheld::files::park_unrecovered_note(&playing_note());
    // An Android game: its app, started as a home screen starts it (`app_android_games`).
    if run.system == pocket_ui::android_games::SYSTEM_ID {
        return spawn_android_game(proxy, run, env);
    }
    // Another app (`play_route::Way::App`): the route's emulator is its package. Our own player is pocket-core's route (hosted).
    if let super::Player::Other(package) = &run.player {
        return spawn_app_game(proxy, run, package, env);
    }
    let launch = Launch::begin(&proxy, run, None);
    let failed = |launch: Launch, why: &str| {
        launch.refuse(why);
        None
    };
    let core = player_core(&run.system, &run.core);
    // A game of a folder read through Android goes to the player as its document (`picked`), copied first when the player
    // needs a file (`PocketBase.launchInternal`, as the Mobile view started it); the start's end is watched. Its key comes
    // from the document read with its URI (one `picked.json`), never from another read of it.
    let document = picked_document(&run.path);
    // A placeholder whose document isn't known yet (its folder's listing is being saved): no empty file to the player.
    if document.is_none() && pocket_ui::android_handheld::picked::is_placeholder(&run.path) {
        return failed(launch, pocket_ui::save_trouble::START_FAILED);
    }
    let launcher = launcher_json();
    let key = key_for(&run.path, document.as_ref().map(|(.., id)| id.as_str()), &run.system, core, &launcher);
    let (true, Some(key)) = (!core.is_empty(), key) else {
        return failed(launch, pocket_ui::save_trouble::START_FAILED);
    };
    let stem = run.path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
    let title = pocket_ui::android_handheld::player_title(&run.name, &run.path);
    // The player's settings: the Mobile view's file (Gambatte, sounds ...) with this view's own choices over it: its language
    // and look, the game's picture rows, its cheats, whether the shelf showed its case open.
    forget_keys();
    let files = pocket_ui::platform::android::data_dir();
    let data = PathBuf::from(std::env::var_os("POCKETUI_DATA").unwrap_or_default());
    let mut view = serde_json::to_value(pocket_ui::settings::Settings::load(&data)).unwrap_or_default();
    view["animations"] = pocket_ui::settings::Settings::load(&data).animations_or_default().name().into();
    // Settings › Controls › Game rumble, as this view has it (`launch_settings`).
    view["games_rumble"] = pocket_ui::rumble::games_rumble().into();
    // Dual-screen Android handheld: tells `:player` whether `Options › Picture › Play on` should be offered.
    view["play_on_available"] = pocket_ui::second_display::play_on_available().into();
    // Auto-Dock mode: promote connected external BT/USB controller to Player 1 in `:player` (Zero-Lockout fallback).
    let dock_p1 = pocket_ui::dock_mode::dock_active() && pocket_ui::settings::Settings::load(&data).dock.external_controller_p1;
    view["dock_external_p1"] = dock_p1.into();
    // Kids Mode locks manual save-state actions in the player as well.
    view["kids_mode"] = pocket_ui::kids::Config::load(&data).on.into();
    // The game's settings: the player's pause menu reads and writes this view's files (`game_settings`), as pocket-core's does.
    let picture = pocket_ui::android_handheld::GamePicture::load(&data, &run.system, &run.path);
    let fresh = env.iter().any(|(k, _)| *k == pocket_ui::frozen::SKIP_RESUME_ENV || *k == pocket_ui::frozen::WITHOUT_CONTINUE_ENV);
    // The chosen core's own moments (DSperate's and armGBA's are apart, `frozen_phone::namespace`): another core's Continue
    // is no moment this start shows.
    let moment = !fresh && pocket_ui::slots::auto_candidates(&pocket_ui::slots::auto_path(&pocket_ui::frozen_phone::namespace(&files.join("states").join(&key).join(stem), core)), false).iter().any(|f| f.exists());
    // The game's cheats: the player's own file first, then the downloaded database's; none in Hardcore.
    let hardcore = pocket_ui::achievements::hardcore::at_start(&data, &run.system, &run.path);
    let cheats = pocket_ui::android_handheld::launch_cheats(&data, &run.system, &run.path, hardcore);
    let mut settings = pocket_ui::android_handheld::launch_settings(&launcher, &view, Some(picture), &cheats, moment);
    // The start's note (a swap, a save that didn't come from RomM, …) goes to the player, which says it over the game's
    // first seconds as pocket-core does on Linux.
    if let Some((_, note)) = env.iter().find(|(k, _)| *k == pocket_ui::swap_note::ENV) {
        if let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&settings) {
            v["start_note"] = note.clone().into();
            settings = v.to_string();
        }
    }
    // The player chose to start without the Continue that can't be protected now (`app_launch::Outcome::Unprotected`).
    if env.iter().any(|(k, _)| *k == pocket_ui::frozen::WITHOUT_CONTINUE_ENV) {
        if let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&settings) {
            v["without_continue"] = true.into();
            settings = v.to_string();
        }
    }
    // Mystery Box gentle 5-minute discovery trial reminder (never stops gameplay).
    if let Some((_, secs)) = env.iter().find(|(k, _)| *k == pocket_ui::mystery_box::TRIAL_SECS_ENV) {
        if let (Ok(n), Ok(mut v)) = (secs.parse::<u32>(), serde_json::from_str::<serde_json::Value>(&settings)) {
            v["mystery_trial_secs"] = n.into();
            settings = v.to_string();
        }
    }
    let hold = env.iter().find(|(k, _)| *k == pocket_ui::startup::HOLD_UNTIL).and_then(|(_, v)| v.parse::<f64>().ok());
    let path = run.path.to_string_lossy().into_owned();
    log::info!("launch: start {} {} {path} core {core} key {key} hold {hold:?}", launch.attempt, run.system);
    let bios = bios_for(&run.system);
    match &document {
        Some((uri, name, parts, _)) => {
            let parts: Vec<_> = parts.iter().map(|(uri, name)| serde_json::json!({"uri": uri, "name": name})).collect();
            let parts = serde_json::Value::from(parts).to_string();
            launch.go(hold, "holdLaunch", "launchInternal", &[uri, name, core, &key, &title, &run.system, &settings, &parts, &bios]);
        }
        None => launch.go(hold, "holdLaunch", "launchPath", &[&path, core, &key, &title, &run.system, &settings, &bios]),
    }
    None
}

/// The core our player gets for a game of `system`: the route's, else the usual one.
fn player_core<'a>(system: &str, core: &'a str) -> &'a str {
    if core.is_empty() { bundled_core(system).or_else(|| pocket_ui::play_route::optional_core(system)).unwrap_or_default() } else { core }
}

/// The key the player keeps the game's saves under: its document's (`id`) in a folder read through Android.
fn key_for(path: &Path, id: Option<&str>, system: &str, core: &str, launcher: &str) -> Option<String> {
    let gambatte = pocket_ui::android_handheld::gambatte_key(core, pocket_ui::play_route::gambatte_from_json(launcher));
    match id {
        Some(id) => Some(pocket_ui::android_handheld::document_key(id, system, gambatte)),
        None => pocket_ui::android_handheld::game_key(path, system, gambatte),
    }
}

/// [`key_for`] of a game before its start.
pub(super) fn player_key(path: &Path, system: &str, core: &str) -> Option<String> {
    let document = picked_document(path);
    key_for(path, document.as_ref().map(|(.., id)| id.as_str()), system, player_core(system, core), &launcher_json())
}

/// The document of a game of a folder read through Android: (URI, its path under the folder, a disc sheet's parts, its
/// document id). None for a game read where it is.
fn picked_document(path: &Path) -> Option<(String, String, Vec<(String, String)>, String)> {
    use pocket_ui::android_handheld::picked;
    if !picked::is_placeholder(path) {
        return None;
    }
    let data = std::env::var_os("POCKETUI_DATA").map(PathBuf::from)?;
    picked::document(&data, &picked::Index::load(&data), path)
}

/// A game in another emulator app (PPSSPP, Dolphin, Azahar, ARMSX2, RetroArch ...): the start's scene runs first as for our own
/// player, then the Activity starts the app on the game's file; the way back is this Activity coming to the front again
/// (`android_resumed`), with the play time counted from here.
fn spawn_app_game(proxy: EventLoopProxy<UserEvent>, run: &Run, package: &str, env: &[(&str, String)]) -> Option<i32> {
    let launch = Launch::begin(&proxy, run, Some(package));
    let profile = pocket_ui::play_route::profile_of(&run.system).unwrap_or_default();
    let hold = env.iter().find(|(k, _)| *k == pocket_ui::startup::HOLD_UNTIL).and_then(|(_, v)| v.parse::<f64>().ok());
    let path = run.path.to_string_lossy().into_owned();
    // Android extras: the pause menu over the app (PadWatch) speaks the language of now; written on a thread.
    let texts = pocket_ui::android_extras::texts_tsv(pocket_ui::i18n::tr);
    std::thread::spawn(move || extras_action("texts", &texts));
    log::info!("launch: start {} {} {path} in {package} hold {hold:?}", launch.attempt, run.system);
    // A game of a folder read through Android: the app gets its document and its path under the folder, as the Mobile view
    // handed it (`launchGame`).
    match picked_document(&run.path) {
        Some((uri, relative, ..)) => launch.go(hold, "holdLaunch", "launchGame", &[&uri, &relative, profile, package]),
        None if pocket_ui::android_handheld::picked::is_placeholder(&run.path) => launch.refuse("This game's folder is still being read. Try again in a moment."),
        None => launch.go(hold, "holdLaunch", "launchApp", &[&path, package, profile]),
    }
    None
}

/// Why our player could not start a path or a picked document, once.
pub(crate) fn take_launch_error() -> Option<String> {
    LAUNCH_ERROR.lock().unwrap_or_else(|p| p.into_inner()).take()
}

/// `game_exited`'s notice for a start in another app that ended without its game (`android_start_refused`), once.
pub(crate) fn take_app_start_error(name: &str) -> Option<String> {
    // Both slots taken at once, so neither is left for a later start.
    let why = APP_START_FAILED.lock().unwrap_or_else(|p| p.into_inner()).take();
    if let Some(line) = LAUNCH_ERROR.lock().unwrap_or_else(|p| p.into_inner()).take() {
        return Some(line);
    }
    Some(pocket_ui::android_handheld::app_start_failed(name, Some(&why?)))
}

/// An Android game of the shelf (`android_games`, Ports & apps): the start's scene runs first (its case into the crate), then
/// the Activity opens the app as a home screen does (`launchGameApp`); the way back is this Activity coming to the front again
/// (`android_resumed`), the play time counted from here. An app that went, or that Android refuses, ends the start
/// (`android_start_refused`): the shelf says so and loses it.
fn spawn_android_game(proxy: EventLoopProxy<UserEvent>, run: &Run, env: &[(&str, String)]) -> Option<i32> {
    let package = pocket_ui::android_games::package_of(&run.path).unwrap_or_default();
    let launch = Launch::begin(&proxy, run, Some(&package));
    let hold = env.iter().find(|(k, _)| *k == pocket_ui::startup::HOLD_UNTIL).and_then(|(_, v)| v.parse::<f64>().ok());
    log::info!("launch: start {} android app {package} hold {hold:?}", launch.attempt);
    if package.is_empty() {
        launch.refuse("missing");
    } else {
        // Held without our player's warm-up (`holdLaunch` starts it): no game of ours comes.
        launch.go(hold, "holdAppLaunch", "launchGameApp", &[&package]);
    }
    None
}

/// Android's apps with a start icon (`AppDrawer.list`, a JSON list), for the Android games (`app_android_games`).
pub(crate) fn launcher_apps() -> String {
    bridge("launcherApps", &[])
}

/// All apps' A (`app_android_apps`): Android opens the app as a home screen opens it (`AppDrawer.launch`); "" or why not.
pub(crate) fn launch_app(package: &str) -> String {
    match pocket_ui::platform::android::strings("launchApp", &[package]) {
        Ok(said) => said,
        Err(e) => e,
    }
}

/// An Android game's cover at `path` (`AppDrawer.cover`: its banner or icon), drawn again only after the app was updated.
pub(crate) fn app_cover(package: &str, path: &Path) {
    let said = bridge("appCover", &[package, &path.to_string_lossy()]);
    if !said.is_empty() {
        log::info!("android games: no cover for {package}: {said}");
    }
}

/// Settings → System → Android extras (`app_android_extras`): what Android gives now, as `Extras.status`'s JSON.
pub(crate) fn extras_status() -> String {
    bridge("extrasStatus", &[])
}

/// A press of the extras' page carried out by `Extras.action`: "" or why not.
pub(crate) fn extras_action(what: &str, arg: &str) -> String {
    bridge("extrasAction", &[what, arg])
}

/// Apps (PC streaming, tools) are Linux's; here they end at once.
pub(crate) fn spawn_app(proxy: EventLoopProxy<UserEvent>, _cmd: std::process::Command) -> Option<i32> {
    let _ = proxy.send_event(UserEvent::GameExited { secs: 0, ok: false, pgid: None, start: pocket_ui::fallback::StartOutcome::Rejected, moments: false });
    None
}

/// Settings → View → Mobile: the Mobile view opens and this one ends (`PocketBase.setView`).
/// Android's signed update list (`UpdateInstaller.channel`: pocketui.xyz's `updates/android/update.json`; a QA package's
/// own address), the same the Mobile view's Updates page reads (`app_update_hint`).
pub(crate) fn update_channel() -> String {
    bridge("updateChannel", &[])
}

/// The offered APK to Android's installer (`UpdateInstaller.start`, a JSON request of urls, version, sha256, size).
pub(crate) fn update_start(request: &str) {
    let _ = bridge("updateStart", &[request]);
}

/// The installer's state: phase, bytes, total, message, whether it can still be cancelled.
pub(crate) fn update_status() -> (String, u64, u64, String, bool) {
    let v: serde_json::Value = serde_json::from_str(&bridge("updateStatus", &[])).unwrap_or_default();
    let text = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    (text("phase"), v["bytes"].as_u64().unwrap_or(0), v["total"].as_u64().unwrap_or(0), text("message"), v["cancellable"].as_bool().unwrap_or(false))
}

pub(crate) fn update_cancel() {
    let _ = bridge("updateCancel", &[]);
}

/// Unmetered Wi-Fi is up: the only network the update reader uses.
pub(crate) fn unmetered_wifi() -> bool {
    bridge("unmeteredWifi", &[]) == "true"
}

/// pocket-ui is Android's Home app (Settings → System → Home app), as last read (`refresh_home_app`).
static HOME_APP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub(crate) fn home_app_held() -> bool {
    HOME_APP.load(std::sync::atomic::Ordering::Relaxed)
}
/// Asks Android whether pocket-ui is its Home app, off the UI thread (a call into Android's role service).
fn refresh_home_app() {
    std::thread::spawn(|| {
        let held = bridge("homeAppHeld", &[]) == "true";
        if HOME_APP.swap(held, std::sync::atomic::Ordering::Relaxed) != held {
            log::info!("home app: pocket-ui {}", if held { "is Android's Home app" } else { "is not the Home app" });
        }
    });
}
/// Settings → System → Home app: Android's question "pocket-ui as your Home app?" (Android 10 and newer), or its own page of
/// Home apps where it has no such question or pocket-ui already is the one (to choose another). Answered when this view is
/// in front again (`android_resumed`).
pub(crate) fn ask_home_app() {
    let said = bridge("askHomeApp", &[]);
    if !said.is_empty() {
        log::warn!("home app: {said}");
    }
}

/// pocket-ui is off Android's battery optimisation (Settings → System → Run in background), as last read
/// (`refresh_battery_exempt`). Android then keeps its network and jobs for it with the screen off (Doze); stock Android
/// still ends a background game under memory pressure either way (emulator, 26.11.2026: `am kill` ended the player with
/// and without), so progress never hangs on it: the player saves at every leave (`nativeSuspend`).
static BATTERY_EXEMPT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub(crate) fn battery_exempt() -> bool {
    BATTERY_EXEMPT.load(std::sync::atomic::Ordering::Relaxed)
}
/// Reads Android's answer again (a quick call into its power service); true when it changed, so the row repaints.
fn read_battery_exempt() -> bool {
    let exempt = bridge("batteryExempt", &[]) == "true";
    let changed = BATTERY_EXEMPT.swap(exempt, std::sync::atomic::Ordering::Relaxed) != exempt;
    if changed {
        log::info!("battery optimisation: pocket-ui {}", if exempt { "runs in the background" } else { "is optimised by Android" });
    }
    changed
}
/// Off the UI thread, as the view comes to the front (Android's settings may have changed it meanwhile).
fn refresh_battery_exempt() {
    std::thread::spawn(read_battery_exempt);
}
/// Settings → System → Run in background: Android's own question, or pocket-ui's App info when it already is off the
/// optimisation (to set it back). Android's dialog takes the focus; the row reads the answer when the
/// focus is back (`WindowEvent::Focused`).
pub(crate) fn ask_battery_exempt() {
    let said = bridge("askBatteryExempt", &[]);
    if !said.is_empty() {
        log::warn!("battery optimisation: {said}");
    }
}

/// Painting time per frame, in logcat every 5 s (`paint:`): frames, the frame as the wall clock saw it (from the start of
/// the draw to the picture handed over), what the surface call took of it and how much of that was waiting for the window's
/// buffer, what was painted, and the thread's own CPU time over the surface call. Waiting is not work: the CPU column is.
pub(crate) fn paint_took(took: Duration, st: pocket_ui::frame::Stages, painter: &str) {
    #[derive(Default, Clone, Copy)]
    struct Col {
        sum: Duration,
        max: Duration,
        over: u32,
    }
    impl Col {
        fn add(&mut self, d: Duration) {
            self.sum += d;
            self.max = self.max.max(d);
            self.over += (d > Duration::from_micros(16_667)) as u32;
        }
        fn show(&self, n: u32) -> String {
            format!("{:.1}/{:.1}", self.sum.as_secs_f64() * 1000.0 / f64::from(n), self.max.as_secs_f64() * 1000.0)
        }
    }
    #[derive(Default)]
    struct Stats {
        since: Option<Instant>,
        n: u32,
        frame: Col,
        call: Col,
        waited: Col,
        painted: Col,
        cpu: Col,
    }
    static STATS: Mutex<Option<Stats>> = Mutex::new(None);
    // The parts of the frame (`frame::timed`), and a frame that cost more than a refresh in CPU time says which page it was.
    let parts = pocket_ui::frame::take_sections();
    // Slow in CPU time (work) or in the wall clock without waiting for the buffer (the thread was held up: counters say how).
    let held_up = st.total.saturating_sub(st.waited) > Duration::from_millis(16);
    if st.cpu > Duration::from_millis(12) || held_up {
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        log::info!(
            "slow frame: {} cpu {:.1} (wall {:.1}, before the surface call {:.1}; waited {} preempted {} faults {}/{}); {}",
            painter,
            ms(st.cpu),
            ms(took),
            ms(took.saturating_sub(st.total)),
            st.waits,
            st.preempted,
            st.faults,
            st.disk_faults,
            pocket_ui::frame::SECTIONS.iter().zip(parts).map(|(n, d)| format!("{n} {:.1}", ms(d))).collect::<Vec<_>>().join(", ")
        );
    }
    let mut stats = STATS.lock().unwrap_or_else(|p| p.into_inner());
    let s = stats.get_or_insert_with(|| Stats { since: Some(Instant::now()), ..Default::default() });
    s.n += 1;
    s.frame.add(took);
    s.call.add(st.total);
    s.waited.add(st.waited);
    s.painted.add(st.paint);
    s.cpu.add(st.cpu);
    if s.since.is_some_and(|t| t.elapsed() >= Duration::from_secs(5)) {
        log::info!(
            "paint: {} frames, ms mean/max: frame {} (over 16.7: {}), surface call {} of which waiting {}, painted {}, cpu {} (over 16.7: {})",
            s.n,
            s.frame.show(s.n),
            s.frame.over,
            s.call.show(s.n),
            s.waited.show(s.n),
            s.painted.show(s.n),
            s.cpu.show(s.n),
            s.cpu.over
        );
        *stats = None;
    }
}

/// From the Activity's Back (a gesture or a Back key): Back closes overlays, menus and sub-shelves like B,
/// and opens Quick settings when already on the top-level Home shelf (`App::resolve_android_back`).
fn back() -> bool {
    let Some(proxy) = PROXY.lock().unwrap_or_else(|p| p.into_inner()).clone() else { return false };
    let ok = proxy.send_event(UserEvent::Pad(PadEvent::Button { source: 0, button: Button::Back, pressed: true })).is_ok();
    ok && proxy.send_event(UserEvent::Pad(PadEvent::Button { source: 0, button: Button::Back, pressed: false })).is_ok()
}

#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_HandheldActivity_nativeBack(_: *mut jni::sys::JNIEnv, _: jni::sys::jobject) -> jni::sys::jboolean {
    back()
}

/// The view ends and its process with it (`HandheldActivity.onDestroy`): the lists handed to the card writer and the play
/// log's last lines are written first, as at the end of `main`.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_HandheldActivity_nativeEnding(_: *mut jni::sys::JNIEnv, _: jni::sys::jobject) {
    log::info!("ending: the view closes, its process ends");
    pocket_ui::update_hint::flush_saves();
    pocket_ui::fsutil::settle();
    pocket_ui::play_log::settle();
}

/// The window's insets, density or font scale changed (`PocketBase`'s insets listener): the view may be on another display
/// now (the AYN Thor's lower screen, an external one) or the maker's density changed. The type's millimetres are read again
/// (`type_scale::set_android_display`); the next frame's `scaled_layout::set_step` sizes it.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_HandheldActivity_nativeConfigurationChanged(_: *mut jni::sys::JNIEnv, _: jni::sys::jobject) {
    if pocket_ui::type_scale::refresh_android_display(|| bridge("displayDensity", &[])) {
        log::info!("type: Android display changed: {:?} px an inch", pocket_ui::type_scale::android_ppi());
        // A display of the same size and another density brings no resize: the next frame is asked for here.
        if let Some(proxy) = PROXY.lock().unwrap_or_else(|p| p.into_inner()).clone() {
            let _ = proxy.send_event(UserEvent::DisplayChanged);
        }
    }
}

/// Android's photo picker answered "Choose cover…" (`app_cover_pick`), from the UI thread or the copy's thread.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_HandheldActivity_nativeCoverPicked<'local>(
    mut env: jni::EnvUnowned<'local>, _: jni::objects::JObject<'local>, outcome: jni::objects::JString<'local>,
) {
    let outcome: String = env
        .with_env(|env| Ok::<_, jni::errors::Error>(outcome.try_to_string(env).unwrap_or_else(|_| "failed".into())))
        .resolve::<jni::errors::LogErrorAndDefault>();
    if let Some(proxy) = PROXY.lock().unwrap_or_else(|p| p.into_inner()).clone() {
        let _ = proxy.send_event(UserEvent::CoverPicked(outcome));
    } else {
        log::warn!("cover: the picker answered {outcome}, but the app isn't listening");
    }
}

/// `PlayerActivity` running on a secondary display (`Play on: Lower screen`) finished core teardown and acknowledged
/// `launch_id` over the app-internal channel.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_HandheldActivity_nativePlayerEnded(_: *mut jni::sys::JNIEnv, _: jni::sys::jobject, launch_id: jni::sys::jlong) {
    let id = u64::try_from(launch_id).unwrap_or(0);
    if let Some(proxy) = PROXY.lock().unwrap_or_else(|p| p.into_inner()).clone() {
        let _ = proxy.send_event(UserEvent::PlayerEnded(id));
    }
}

/// Android put the view in front again (`HandheldActivity.onResume`/`onNewIntent`): the loop looks whether a game still out
/// never took the view over (`App::android_view_in_front`).
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_HandheldActivity_nativeViewInFront(_: *mut jni::sys::JNIEnv, _: jni::sys::jobject, hand_offs: jni::sys::jlong) {
    let hand_offs = u64::try_from(hand_offs).unwrap_or(0);
    if let Some(proxy) = PROXY.lock().unwrap_or_else(|p| p.into_inner()).clone() {
        let _ = proxy.send_event(UserEvent::ViewInFront(hand_offs));
    }
}

/// Android's answer to the storage question (`HandheldActivity.onRequestPermissionsResult`, before Android 11).
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_HandheldActivity_nativeFilesAnswered(_: *mut jni::sys::JNIEnv, _: jni::sys::jobject, granted: jni::sys::jboolean) {
    if let Some(proxy) = PROXY.lock().unwrap_or_else(|p| p.into_inner()).clone() {
        let _ = proxy.send_event(UserEvent::FilesAnswered(granted));
    }
}

/// The view in front (`HandheldActivity.onResume`) or behind (`onPause`: Home, another app, the screen off): the web
/// companion listens only while it is in front (`App::web_in_front`). Without the loop yet (the view starting), the
/// loop's first turn reads it (`app_web::VIEW_BEHIND` through `web_in_front` at `resumed`).
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_HandheldActivity_nativeWebInFront(_: *mut jni::sys::JNIEnv, _: jni::sys::jobject, front: jni::sys::jboolean) {
    if let Some(proxy) = PROXY.lock().unwrap_or_else(|p| p.into_inner()).clone() {
        let _ = proxy.send_event(UserEvent::Web(super::app_web::Event::InFront(front)));
    }
}

/// Actual display/task launch result reported by `HandheldActivity.startGame` (including pre-check fallbacks,
/// runtime `startActivity` fallbacks to display 0, and double-failure start errors).
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_HandheldActivity_nativeLaunchRoute<'local>(
    mut env: jni::EnvUnowned<'local>,
    _: jni::objects::JObject<'local>,
    attempt: jni::sys::jlong,
    secondary: jni::sys::jboolean,
    launch_id: jni::sys::jlong,
    hand_off: jni::sys::jlong,
    failed: jni::sys::jboolean,
    error: jni::objects::JString<'local>,
) {
    let id = u64::try_from(launch_id).unwrap_or(0);
    let err: String = env
        .with_env(|env| Ok::<_, jni::errors::Error>(error.try_to_string(env).unwrap_or_default()))
        .resolve::<jni::errors::LogErrorAndDefault>();
    let attempt = u64::try_from(attempt).unwrap_or(0);
    if !LAUNCHES.while_open(attempt, || SECONDARY_SESSION.record_route(secondary, id, failed)) {
        log::info!("launch route of start {attempt}, which is over: not taken");
        return;
    }
    // Told apart by its number, not by when the loop gets to it: a later start may be under way by then.
    *ROUTED.lock().unwrap_or_else(|p| p.into_inner()) = u64::try_from(hand_off).ok().filter(|n| !failed && *n != 0).map(|n| (attempt, n));
    if let Some(proxy) = PROXY.lock().unwrap_or_else(|p| p.into_inner()).clone() {
        let hand_off = u64::try_from(hand_off).unwrap_or(0);
        let _ = proxy.send_event(UserEvent::LaunchRoute { secondary, launch_id: id, hand_off, failed, error: err });
    }
}

/// Whether the start `attempt` is still wanted (`PocketBase.launchCurrent`); `taking`: Android is given it now, and from here
/// on it can't be given up (`Attempts::take`). Asked by Java itself, so a start the shelf closed stays closed also when the
/// call that says so to Java failed. A look at the table only: Android's UI thread asks too.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_HandheldActivity_nativeLaunchWanted(
    _: *mut jni::sys::JNIEnv,
    _: jni::sys::jobject,
    attempt: jni::sys::jlong,
    taking: jni::sys::jboolean,
) -> jni::sys::jboolean {
    let attempt = u64::try_from(attempt).unwrap_or(0);
    if taking { LAUNCHES.take(attempt) } else { LAUNCHES.wanted(attempt) }
}

/// How the `startActivity` of a start `nativeLaunchWanted` let through ended (`PocketBase.handOver`): `why` when Android
/// refused it.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_HandheldActivity_nativeLaunchTaken<'local>(
    mut env: jni::EnvUnowned<'local>,
    _: jni::objects::JObject<'local>,
    attempt: jni::sys::jlong,
    handed: jni::sys::jboolean,
    why: jni::objects::JString<'local>,
) {
    let why: String = env
        .with_env(|env| Ok::<_, jni::errors::Error>(why.try_to_string(env).unwrap_or_default()))
        .resolve::<jni::errors::LogErrorAndDefault>();
    LAUNCHES.taken(u64::try_from(attempt).unwrap_or(0), if handed { Ok(()) } else { Err(why) });
}

/// A controller went away (`PocketBase`'s listener): a direction it held is let go, or the shelf would scroll on. winit's
/// device ids can't be read, so what another pad holds lets go too; its next press counts as ever.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_HandheldActivity_nativePadGone(_: *mut jni::sys::JNIEnv, _: jni::sys::jobject) {
    let held = PAD_ONCE.lock().unwrap_or_else(|p| p.into_inner()).let_go();
    if let Some(proxy) = PROXY.lock().unwrap_or_else(|p| p.into_inner()).clone() {
        for (source, button) in held {
            let _ = proxy.send_event(UserEvent::Pad(PadEvent::Button { source, button, pressed: false }));
        }
    }
}

/// A game over 64 MiB that plays from its document (`PocketBase.prepareDirectDocument`, on the content worker): "" when it
/// may start, else why not (`direct_document::prepare`).
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_HandheldActivity_nativePrepareDocument<'local>(
    mut env: jni::EnvUnowned<'local>, _: jni::objects::JObject<'local>, fd: jni::sys::jint,
    key: jni::objects::JString<'local>, name: jni::objects::JString<'local>,
) -> jni::objects::JString<'local> {
    env.with_env(|env| {
        let words = || Ok((key.try_to_string(env).map_err(|e| e.to_string())?, name.try_to_string(env).map_err(|e| e.to_string())?));
        let said = direct_document::prepare(fd, words, pocket_ui::platform::android::data_dir);
        env.new_string(said)
    })
    .resolve::<jni::errors::LogErrorAndDefault>()
}

/// The Android key code of a key TV mode reads (`tv_mode`): winit names a few of them (Enter, the media keys) and hands
/// the rest on as Android's own numbers.
fn android_code(key: &PhysicalKey) -> Option<i32> {
    Some(match key {
        PhysicalKey::Unidentified(NativeKeyCode::Android(k)) => *k as i32,
        PhysicalKey::Code(KeyCode::Enter) => 66,
        PhysicalKey::Code(KeyCode::MediaPlayPause) => 85,
        PhysicalKey::Code(KeyCode::MediaTrackNext) => 87,
        PhysicalKey::Code(KeyCode::MediaTrackPrevious) => 88,
        _ => return None,
    })
}

/// A remote's OK, short or held (`tv_mode::Hold`).
static TV_OK: Mutex<pocket_ui::tv_mode::Hold> = Mutex::new(pocket_ui::tv_mode::Hold::new());

impl App {
    /// A remote's OK went down or up (`repeat`: Android's repeat of the held key). A short press is A, pressed and released
    /// as it comes up, whatever Settings → Buttons → Button layout makes of a pad's A: OK always confirms, as Back always
    /// goes back. Held, it opens the sheet of the buttons the remote lacks (`app_tv`).
    fn tv_ok(&mut self, el: &ActiveEventLoop, pressed: bool, repeat: bool) {
        use pocket_ui::tv_mode::Ok;
        let now = Instant::now();
        let out = {
            let mut hold = TV_OK.lock().unwrap_or_else(|p| p.into_inner());
            if pressed { hold.press(repeat, now) } else { hold.release(now) }
        };
        match out {
            Ok::Wait | Ok::Nothing => {}
            Ok::Press => {
                for pressed in [true, false] {
                    self.user_event(el, UserEvent::Pad(PadEvent::Button { source: 0, button: super::CONFIRM, pressed }));
                }
            }
            Ok::Sheet if self.tv_sheet.is_none() => self.open_tv_sheet(),
            Ok::Sheet => {}
        }
    }

    /// A pad key, a keyboard key or a finger; true when it was ours to take (the Linux arms after it don't see it).
    pub(crate) fn android_window_event(&mut self, el: &ActiveEventLoop, event: &WindowEvent) -> bool {
        match event {
            WindowEvent::KeyboardInput { device_id, event: KeyEvent { physical_key, state, repeat, .. }, .. } => {
                // TV mode (`pocket_ui::tv_mode`): which kind of controller is in use, and a remote's OK, short (A) or held
                // (the sheet of the buttons a remote lacks). Its repeats tell the hold, so they come before the rule below.
                let code = android_code(physical_key);
                if let Some(k) = code {
                    pocket_ui::tv_mode::note_key(k);
                }
                let tv = pocket_ui::tv_mode::on();
                if tv && code.is_some_and(pocket_ui::tv_mode::is_remote_ok) {
                    *PROXY.lock().unwrap_or_else(|p| p.into_inner()) = Some(self.proxy.clone());
                    self.tv_ok(el, *state == ElementState::Pressed, *repeat);
                    return true;
                }
                // The App repeats held buttons itself (`repeat_after`). An F-key the pause menu meant for another emulator
                // does nothing here (`emulator_f_key`).
                if *repeat || emulator_f_key(physical_key) {
                    return true;
                }
                let button = match physical_key {
                    // A TV remote's Menu, Info, Play/Pause, channel and Guide keys (`tv_mode::remote_button`).
                    _ if tv && code.and_then(pocket_ui::tv_mode::remote_button).is_some() => code.and_then(pocket_ui::tv_mode::remote_button),
                    PhysicalKey::Code(KeyCode::ArrowUp) => Some(Button::Up),
                    PhysicalKey::Code(KeyCode::ArrowDown) => Some(Button::Down),
                    PhysicalKey::Code(KeyCode::ArrowLeft) => Some(Button::Left),
                    PhysicalKey::Code(KeyCode::ArrowRight) => Some(Button::Right),
                    PhysicalKey::Code(KeyCode::Enter | KeyCode::Space) => Some(super::CONFIRM),
                    PhysicalKey::Code(KeyCode::Escape | KeyCode::Backspace) => Some(CANCEL),
                    // The device's volume keys (`attach`): the quick settings' volume and brightness steps.
                    PhysicalKey::Code(KeyCode::AudioVolumeUp) => Some(Button::VolUp),
                    PhysicalKey::Code(KeyCode::AudioVolumeDown) => Some(Button::VolDown),
                    // The pad's menu button (KEYCODE_BUTTON_MODE): HOME on a Linux handheld, the quick settings.
                    PhysicalKey::Unidentified(NativeKeyCode::Android(110)) => Some(Button::Mode),
                    // Dedicated hardware centre key on handhelds with one (Retroid Pocket Classic, RG Rotate).
                    PhysicalKey::Code(KeyCode::ContextMenu) if pocket_ui::handheld_profile::current().centre_pause_key => Some(Button::Mode),
                    PhysicalKey::Unidentified(NativeKeyCode::Android(key))
                        if pocket_ui::handheld_profile::current().centre_pause_key && matches!(*key, 82 | 119 | 219) =>
                    {
                        Some(Button::Mode)
                    }
                    // The pad's own keys, L2/R2/L3/R3 included (`pad::android`, the Mobile view's and the player's).
                    PhysicalKey::Unidentified(NativeKeyCode::Android(key)) => pocket_ui::pad::android::button(*key as i32),
                    _ => None,
                };
                if let Some(button) = button {
                    *PROXY.lock().unwrap_or_else(|p| p.into_inner()) = Some(self.proxy.clone());
                    // As on Linux, each button enters as the role Settings → Buttons → Button layout gives it.
                    static REMAP: Mutex<Option<pocket_ui::button_layout::Remap>> = Mutex::new(None);
                    // Each device under a number of its own, as on Linux: what one pad lets go another may still hold.
                    static SOURCES: Mutex<Option<pocket_ui::android_pads::Sources<winit::event::DeviceId>>> = Mutex::new(None);
                    let source = SOURCES.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(Default::default).of(*device_id);
                    if !PAD_ONCE.lock().unwrap_or_else(|p| p.into_inner()).hears(source, button, *state == ElementState::Pressed, Instant::now()) {
                        return true;
                    }
                    let e = PadEvent::Button { source, button, pressed: *state == ElementState::Pressed };
                    let e = REMAP.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(Default::default).event(e);
                    self.user_event(el, UserEvent::Pad(e));
                }
                true
            }
            // Back in focus. A game that couldn't start: the player goes back at once, often before this window was taken
            // away, so no `resumed` follows (emulator, 26.11.: the shelf stayed dark): the player's start error left is the
            // same way back (`android_resumed`). And back from an Android dialog over this view (the Home app question): no
            // suspend and resume came, so the row reads Android's answer here. Not consumed: the App sees it too.
            // The shade pulled down over the view (its Continue tile shows the list) or a dialog over it: the list of now,
            // so a change made here a moment ago (Kids Mode turned on) is what the tile shows. Painted once.
            WindowEvent::Focused(false) => {
                APP_LEFT.store(true, std::sync::atomic::Ordering::SeqCst);
                self.held = None;
                pad_once::clear_held(&mut PAD_ONCE.lock().unwrap_or_else(|p| p.into_inner()), &mut self.pad);
                self.box_key.disarm();
                self.curator.clear_key.disarm();
                self.select_key.disarm();
                self.start_tap.disarm();
                self.touch_pointer.reset();
                self.touch_rec.reset();
                self.continue_feed_write();
                false
            }
            WindowEvent::Focused(true) => {
                if start_error_waiting() {
                    log::info!("back in focus after a start that failed");
                    self.android_resumed();
                } else if app_back_in_focus() {
                    log::info!("back in focus from the emulator app");
                    self.android_resumed();
                }
                // Files access given while the view kept its window (the other half of a split screen): no `resumed`
                // comes. Also after Later, when no sheet is up to ask again.
                if !self.android_files_access && bridge("filesAccess", &[]) == "true" {
                    self.android_files_answered(true);
                }
                // The Quick Settings tile tapped over this view: no `resumed` comes, the shade only took the focus. After the
                // way back above, which takes a tap itself (taken first, it was refused while the game still ran).
                if let Some(path) = take_continue() {
                    let _ = self.continue_from_home_screen(&path);
                }
                let held = bridge("homeAppHeld", &[]) == "true";
                if HOME_APP.swap(held, std::sync::atomic::Ordering::Relaxed) != held {
                    log::info!("home app: pocket-ui {}", if held { "is Android's Home app" } else { "is not the Home app" });
                    self.request_redraw();
                }
                // Android's settings beside this view may have taken a media folder back without a suspend.
                self.media_front();
                // And Run in background's answer (Android's battery question over this view).
                if read_battery_exempt() {
                    self.request_redraw();
                }
                false
            }
            WindowEvent::Touch(t) => {
                use pocket_ui::touch::{Phase, TouchEvent};
                let Some(size) = self.window.as_ref().map(|w| w.inner_size()) else { return true };
                let phase = match t.phase {
                    winit::event::TouchPhase::Started => Phase::Down,
                    winit::event::TouchPhase::Moved => Phase::Move,
                    _ => Phase::Up,
                };
                // Follow only the first pressed finger so a second touch never offsets a drag or cancels it on lift.
                let Some(phase) = self.touch_pointer.filter(t.id, phase) else { return true };
                // A TV's page stands in its safe area's middle (`tv_mode::safe_size`): a touch is read in the page.
                let (pw, ph) = pocket_ui::tv_mode::safe_size(size.width, size.height);
                let (ox, oy) = ((size.width - pw) as f64 / 2.0, (size.height - ph) as f64 / 2.0);
                let (x, y) = (((t.location.x - ox) as f32 / pw.max(1) as f32).clamp(0.0, 1.0), ((t.location.y - oy) as f32 / ph.max(1) as f32).clamp(0.0, 1.0));
                self.user_event(el, UserEvent::Touch(TouchEvent { phase, x, y }));
                true
            }
            _ => false,
        }
    }

    /// The Activity went to the background (Home, the player, the screen off): its window is gone, and with it the
    /// surface. Made anew in `resumed`.
    pub(crate) fn android_suspended(&mut self) {
        // Android's main thread waits until this is through (the window goes with it), so all of it has one short budget.
        let until = Instant::now() + brief_settle::BUDGET;
        // The picture goes with the window: one the start has not followed up yet doesn't count (`startup::StartWork`).
        self.start_work.view_left();
        pocket_ui::tape_label::prewarm_stop();
        forget_keys();
        log::info!("suspended");
        APP_LEFT.store(true, std::sync::atomic::Ordering::SeqCst);
        // The home screen is what comes next (or a game): its Continue widget and shortcuts show the games of now.
        self.continue_feed_write();
        // Pocket Sync listens only while this view is in front (`app_pocket_sync`), and so does the web companion.
        self.pocket_sync_background();
        self.web_in_front(false);
        self.surface = pocket_ui::frame::Presenter::empty();
        self.window = None;
        // A button held as the view went (a start, Home): its repeat ends, the next press is a press, and the shared
        // pad state forgets what was held (a release may never come, and a pad that reconnects has another number).
        self.held = None;
        pad_once::clear_held(&mut PAD_ONCE.lock().unwrap_or_else(|p| p.into_inner()), &mut self.pad);
        self.back_as_mode = false;
        self.box_key.disarm();
        self.curator.clear_key.disarm();
        self.select_key.disarm();
        self.start_tap.disarm();
        self.touch_pointer.reset();
        self.touch_rec.reset();
        // Home or the screen off during the start's scene: no game comes up behind the player's back, and no play time
        // counts while away. The shelf is there again on the way back.
        // Also a start the scene let go that the Activity hasn't handed to Android yet (its runnable still queued): it would
        // open the game after the player went Home.
        let launch = Launch::current(&self.proxy);
        if LAUNCHES.playing() && launch_attempt::leave(&launch, launch.attempt) {
            SECONDARY_SESSION.clear();
            let _ = std::fs::remove_file(playing_note());
            log::info!("launch: start {} cancelled, the view went before the game came", launch.attempt);
            self.game_exited(0, false, pocket_ui::fallback::StartOutcome::Rejected, false);
        }
        // In the background Android may end the process at any time: recents, play time and settings handed to the card
        // writer (`fsutil::write_json_soon`) are on the disk first, unless the card is slow: then they follow.
        if !SETTLE.until(until, pocket_ui::fsutil::settle) {
            log::warn!("suspended: the card is still writing after {} ms, it goes on behind the view", brief_settle::BUDGET.as_millis());
        }
    }

    /// The folders of now (a card put in, a ROMs folder moved onto it, All files access given): the system list made again
    /// on a thread (listing every system's folder takes a moment on a card), then the rescan (`UserEvent::FoldersRead`).
    /// Back in front and on opening Game check (Discord #testers 05.12.2026: a ROMs folder moved onto the card while the view
    /// was open was never read).
    pub(crate) fn android_read_folders_again(&mut self) {
        let proxy = self.proxy.clone();
        let data = self.data_dir.clone();
        std::thread::spawn(move || {
            // A folder just picked (Android's picker was in front), or files added to one read through Android.
            // What the picker itself came to is taken first: a folder that can't be read says more.
            super::app_android_files::picker_said(&bridge("folderTrouble", &[]));
            let (_, upgrade_trees) = refresh_picked(&data, Scan::All);
            refresh_system_list();
            forget_keys();
            let _ = proxy.send_event(UserEvent::FoldersRead(upgrade_trees));
        });
    }

    /// The answer to Android's storage question, or access found when the view has the focus again: no `resumed` follows
    /// either, so look now as after one.
    pub(crate) fn android_files_answered(&mut self, granted: bool) {
        if granted {
            look_for_games();
            self.android_read_folders_again();
        } else {
            super::app_android_files::picker_said("denied");
        }
        self.android_files_check();
    }

    /// Back in front. After a game: its end, as pocket-core's on Linux, and the way back from the picture the player
    /// left (`eject::LastPicture`). Called after the window is made.
    pub(crate) fn android_resumed(&mut self) {
        // A game handed to another app is back now: a later focus is no second way back (`app_back_in_focus`).
        APP_HANDED.store(0, std::sync::atomic::Ordering::SeqCst);
        let read_again = FRONT_READS.read_again(phone_generation());
        // Opened by the home screen's Continue (widget, shortcut, tile): which game, taken once.
        let asked = take_continue();
        let save_error = pocket_ui::save_trouble::take_moment(&pocket_ui::platform::android::data_dir().join("player-save-error"));
        if let Some(line) = &save_error {
            self.notice = Some(pocket_ui::notice::Notice::new(line.clone()));
            self.request_redraw();
        }
        *PROXY.lock().unwrap_or_else(|p| p.into_inner()) = Some(self.proxy.clone());
        // In front: the web companion listens again when it is on (it stopped in `android_suspended`).
        self.web_in_front(true);
        // The second display's notes reach the loop, and the list Java sent as the Activity started is read now.
        self.android_second_listen();
        // Back from Home or a dark screen: a look soon when the last is an hour old, and a version found meanwhile is said
        // now that it can be seen (`app_update_hint`).
        self.update_hint_front(std::time::Instant::now());
        // Opened again after an update from the shelf's card (or the Mobile view's page): once, which version it is now.
        let installed = pocket_ui::platform::android::strings("updateNotice", &[]).unwrap_or_else(|e| {
            log::warn!("update notice: {e}");
            String::new()
        });
        if !installed.is_empty() {
            self.toast = Some((format!("Updated to {installed}"), std::time::Instant::now()));
            log::info!("update notice: {installed}");
        } else if STARTUP_MIRROR_RESTORED.swap(false, std::sync::atomic::Ordering::Relaxed) {
            self.toast = Some((pocket_ui::i18n::tr(super::app_save_backup::STARTUP_RESTORED), std::time::Instant::now()));
        } else if let Some(line) = STARTUP_IMPORT.lock().unwrap_or_else(|e| e.into_inner()).take() {
            self.toast = Some((pocket_ui::i18n::tr(line), std::time::Instant::now()));
        }
        // Android's Home app may have changed (Settings → System → Home app, or Android's own settings).
        refresh_home_app();
        // A game's volume keys (or Android's) may have moved the media volume: the shelf's next Vol± reads it again.
        self.sys.volume_changed_elsewhere();
        // And START or HOME + Vol in the game, the brightness (PocketBase.adoptGameBrightness has taken the game's level).
        self.sys.brightness_changed_elsewhere();
        // Run in background may have changed in Android's own settings meanwhile.
        refresh_battery_exempt();
        // An app may have been installed or a core downloaded while this view was behind another one.
        if read_again && !read_phone() {
            let _ = std::thread::Builder::new().name("phone-retry".into()).spawn(refresh_phone);
        }
        look_for_games();
        // All files access given (or taken) in Android's settings meanwhile: the "Read your games" sheet follows.
        self.android_files_check();
        // And an Android game installed, renamed or removed, or marked in the Mobile view (`app_android_games`).
        self.android_games_refresh("back in front");
        // Back from Shizuku's question or Android's accessibility page: the extras' page reads them again (`app_android_extras`).
        self.android_extras_front();
        // And from the page where Android takes a folder's right back (`app_media`).
        self.media_front();
        // The player may have written moments and slots: they are read from the player's folders next.
        if read_again {
            forget_keys();
        }
        // And achievement tallies (this view's player, or the Mobile view's while this process was kept): the cards read
        // them again at their next look, the cups at the next frame (the old count stayed until a restart).
        if let Some(a) = self.achievements.loaded() {
            a.reread();
        }
        self.room_look_again();
        // A start that ended just now is said first: it is no game to come back from.
        self.android_start_refused();
        // While our own player owns an active secondary-display session (`Play on: Lower screen`), a resume on display 0
        // (for example waking from sleep or a focus bounce) must keep the top display dark and preserve the game out and
        // the playing note until confirmed teardown or process death arrives via `nativePlayerEnded`.
        if SECONDARY_SESSION.should_stay_dark_on_resume(
            APP_PACKAGE.lock().unwrap_or_else(|p| p.into_inner()).is_none(),
            LAUNCHES.playing(),
        ) {
            log::info!(
                "resumed on top display while lower-screen player session {} is active; staying dark",
                SECONDARY_SESSION.active_launch_id(),
            );
            self.request_redraw();
            return;
        }
        // The game's start is over with it: what is still said about it is for nobody, and nothing of it comes up any more.
        let back = LAUNCHES.back();
        SECONDARY_SESSION.clear();
        // An early resume on the other display must leave the player's failure for the actual return.
        let start_error = pocket_ui::save_trouble::take_start_failed(&pocket_ui::platform::android::data_dir().join("player-start-error"));
        let Some((attempt, (started, path, system))) = back else {
            if let Some(line) = start_error {
                self.notice = Some(pocket_ui::notice::Notice::new(line));
                self.request_redraw();
            }
            // No game out from this process. One a process before this one ended in was taken at the cold start, before the
            // shelf (`startup_recents`); a note left because its save failed waits for the next start.
            // The zone libc uses here (Android's own, `system_ctl::mock_owns_clock`): Two versions, Pocket Sync's times.
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
            log::info!("resumed (local time {:+} s from UTC)", pocket_ui::timezone::utc_offset_now(now));
            // A card put in meanwhile (or taken out): the system list names the folders of now before the rescan reads it.
            // It was the start's, so a card's ROMs/ps2 stayed unread until the view started again.
            // Games copied meanwhile, a card put in, All files access given: the folders are read again (on a thread).
            self.android_read_folders_again();
            if let Some(path) = asked {
                let _ = self.continue_from_home_screen(&path);
            }
            return;
        };
        // Java lets go of what it still has of it.
        let _ = pocket_ui::platform::android::launch_call("cancelLaunch", attempt, &[]);
        let result = pocket_ui::android_handheld::files::finish_playing(&playing_note(), &path, start_error);
        let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        let note = pocket_ui::eject::LastPicture::take(&pocket_ui::platform::android::data_dir(), now_ms);
        log::info!("back from {} after {:?}: last picture {:?}", path.display(), started.elapsed(), note.as_ref().map(|n| (n.saved, n.picture.is_some())));
        // The end before the way back: the shelf after Quit first (`game_exited`), then its scene (`begin_eject`).
        if let Err(line) = result {
            log::info!("back from {}: it couldn't start ({line})", path.display());
            *LAUNCH_ERROR.lock().unwrap_or_else(|p| p.into_inner()) = Some(line);
            self.game_exited(0, false, pocket_ui::fallback::StartOutcome::Rejected, false);
            self.request_redraw();
            if let Some(asked) = asked {
                let _ = self.continue_from_home_screen(&asked);
            }
            return;
        }
        self.game_exited(started.elapsed().as_secs(), true, Default::default(), false);
        // Mirror updated saves, states, central settings and standalone emulator saves in the background.
        self.android_save_mirror_background();
        // Back from Azahar at once: most likely it isn't set up yet and closed (night QA 27.11.2026); say what to do.
        let package = APP_PACKAGE.lock().unwrap_or_else(|p| p.into_inner()).take().unwrap_or_default();
        if let Some(line) = pocket_ui::android_handheld::quick_return_hint(&package, started.elapsed()) {
            log::info!("back from {package} after {:?}: asks for its setup", started.elapsed());
            self.notice = Some(pocket_ui::notice::Notice::new(line));
        }
        if let Some(line) = save_error { self.notice = Some(pocket_ui::notice::Notice::new(line)); }
        // Left for the home screen and back by its Continue: the game it names starts now (the same game again too: the
        // player or the app takes it up), with no way back's scene in between.
        // A game that can't start now (gone, hidden): the way back's scene as without the tap.
        if asked.is_some_and(|asked| self.continue_from_home_screen(&asked)) {
            return;
        }
        let size = self.window.as_ref().map(|w| super::page_size(w));
        let frame = note.as_ref().and_then(|n| pocket_ui::android_handheld::files::return_frame(n, size)).map(std::sync::Arc::new);
        // The whole screen as the player left it is the way back's first picture (`begin_eject`, as the pause menu's grab).
        // An Android game (Ports & apps) comes back out of its crate as any game out of its console.
        self.begin_eject(&path, &system, frame);
        self.request_redraw();
    }
}

impl App {
    /// `UserEvent::AppHanded`: the start was seen handed over while this window may already have had the focus back (an
    /// app that closed at once): if it has, that is the way back.
    pub(crate) fn android_app_handed(&mut self) {
        if app_back_in_focus() && bridge("windowFocused", &[]) == "true" {
            log::info!("back in focus from the app (the focus came before the hand-over was seen)");
            self.android_resumed();
        }
    }

    /// `UserEvent::PlayerEnded(launch_id)`: our own `PlayerActivity` running on a secondary display (`Play on: Lower
    /// screen`) finished core teardown and acknowledged `launch_id` over the app-internal channel. Duplicates, stale,
    /// or foreign launch ids are ignored without disturbing any active session.
    pub(crate) fn android_player_ended(&mut self, launch_id: u64) {
        if !SECONDARY_SESSION.accept_ended(launch_id) {
            log::info!("ignoring stale or duplicate lower-screen player end (launch_id={launch_id}, active={})", SECONDARY_SESSION.active_launch_id());
            return;
        }
        if LAUNCHES.playing() {
            log::info!("lower-screen player ended (launch_id={launch_id}); returning to the shelf");
            self.android_resumed();
        }
    }

    /// `UserEvent::ViewInFront`: Android put the view in front again. The usual way back runs with the new window
    /// (`resumed`); when the window was never taken (Home pressed while our player was still opening, a player that ended
    /// before its first frame), no `resumed` comes, and the shelf would keep the game out and give every button and touch
    /// to it. The view in front is the way back then (`android_handheld::way_back_in_front`).
    pub(crate) fn android_view_in_front(&mut self, hand_offs: u64) {
        let routed = *ROUTED.lock().unwrap_or_else(|p| p.into_inner());
        let state = pocket_ui::android_handheld::InFront {
            window_kept: self.window.is_some(),
            playing: LAUNCHES.playing(),
            released: LAUNCHES.released(),
            on_its_way: LAUNCHES.on_its_way(),
            other_app: APP_PACKAGE.lock().unwrap_or_else(|p| p.into_inner()).is_some(),
            lower_screen: SECONDARY_SESSION.is_secondary_active(),
            // This start's confirmed hand-over (an earlier start's, or a failed route's, counts as none).
            routed: routed.filter(|(attempt, _)| LAUNCHES.is(*attempt)).map(|(_, hand_off)| hand_off),
            said_after: hand_offs,
        };
        if pocket_ui::android_handheld::way_back_in_front(state) {
            log::info!("in front again with the window kept: the player never took the view over, back to the shelf");
            self.android_resumed();
        }
    }

    /// The last start ended without its game (`Attempts::refuse`): the shelf has its keys again and says why, once. Here on the
    /// loop, where the next start would begin: a call that comes late finds nothing to say, never the next start's game.
    fn android_start_refused(&mut self) {
        use launch_attempt::Refusal;
        let Some(refused) = LAUNCHES.take_refused() else { return };
        log::warn!("launch: start {} ended without its game: {:?}", refused.attempt, refused.why);
        // Out already: the note is this start's (one before it was parked, `spawn_game`).
        if refused.was_out {
            let _ = std::fs::remove_file(playing_note());
        }
        *APP_PACKAGE.lock().unwrap_or_else(|p| p.into_inner()) = None;
        SECONDARY_SESSION.clear();
        if refused.in_app {
            *APP_START_FAILED.lock().unwrap_or_else(|p| p.into_inner()) = Some(launch_attempt::app_word(&refused.why).to_owned());
        } else {
            // Java's own sentence, in the player's language; without one the shelf has its own (`START_FAILED`).
            *LAUNCH_ERROR.lock().unwrap_or_else(|p| p.into_inner()) = match refused.why {
                Refusal::Said(said) if !said.is_empty() => Some(said),
                _ => None,
            };
        }
        // Not a start that failed in the player: no retry in another emulator, the reason is the notice.
        self.game_exited(0, false, pocket_ui::fallback::StartOutcome::Rejected, false);
    }

    /// `UserEvent::LaunchRoute`: actual display/task launch outcome reported by `HandheldActivity.startGame`, or a start that
    /// ended without its game (`Launch::refused`). Keeps top-display dark state in sync on fallback.
    pub(crate) fn android_launch_route(&mut self, secondary: bool, launch_id: u64, hand_off: u64, failed: bool, error: String) {
        if failed {
            // A start Android refused ends as every start does, with its own answer (`launch_attempt::follow`).
            if hand_off != 0 {
                log::warn!("launch route failed (hand-over {hand_off}): {error}");
            }
            self.android_start_refused();
            return;
        }
        let routed = *ROUTED.lock().unwrap_or_else(|p| p.into_inner());
        if !routed.is_some_and(|(attempt, n)| LAUNCHES.is(attempt) && n == hand_off) {
            log::info!("launch route of hand-over {hand_off}, whose start is over: not taken");
            return;
        }
        if let Some(run) = self.running.as_ref().filter(|r| !r.hosted() && !r.is_app() && hand_off != 0) {
            pocket_ui::launch_start::record_playing(&self.data_dir, &run.system, &run.path, Some(&run.name));
        }
        if secondary {
            log::info!("launch route confirmed on secondary display (launch_id={launch_id})");
        }
        self.request_redraw();
    }

    /// The home screen's Continue (`android_handheld::continue_feed`, docs/ANDROID-CONTINUE-WIDGET.md): the games Continue
    /// would start now, each in its case as the shelf paints it, for the widget, the app shortcuts and the Quick Settings
    /// tile. Run as the view goes behind (Home, a game): the screen is gone, so the cases painted here cost no frame. A case
    /// painted before (same game, cover and title) is not painted again.
    fn continue_feed_write(&mut self) {
        use pocket_ui::android_handheld::continue_feed::{self as feed, Action, Wanted};
        let t0 = Instant::now();
        // A game still in the launch scene or waiting for the player must not replace Continue.
        let released = LAUNCHES.released() && playing_note().is_file();
        let playing = LAUNCHES.game().filter(|_| released).map(|(_, path, system)| (path, system));
        let front = playing.map(|(path, system)| {
            let name = self.recents.list.iter().find(|r| r.path == path).map(|r| r.name.clone()).or_else(|| {
                self.systems.iter().flat_map(|s| &s.games).find(|g| g.path == path).map(|g| g.name.clone())
            });
            let name = name.unwrap_or_else(|| pocket_ui::android_handheld::player_title("", &path));
            pocket_ui::recents::Recent { system, name, path, last_played: 0, play_secs: 0, frozen: None }
        });
        let kids = self.kids.cfg.on.then(|| self.kids.cfg.games.clone());
        let games: Vec<pocket_ui::recents::Recent> =
            feed::games(&self.recents.list, front.as_ref(), |r| self.recent_visible(r), kids.as_deref()).into_iter().cloned().collect();
        // What the cases need, read here (cheap: names, the covers' places, the moments known); the painting and the files on
        // a thread (`feed::publish`): leaving the view waits for nothing (a slow card held up Home).
        let wanted: Vec<Wanted> = games
            .into_iter()
            .map(|r| {
                // The game out in our own player now: a tap brings it back where it is (`ContinueStart`), so it continues,
                // though its moment is written only as it ends. One in another emulator app: we can't tell.
                let in_our_player = front.as_ref().is_some_and(|f| f.path == r.path) && APP_PACKAGE.lock().unwrap_or_else(|p| p.into_inner()).is_none();
                let action = if r.system == pocket_ui::android_games::SYSTEM_ID {
                    Action::Open
                } else if in_our_player || self.is_frozen_path(&r.path) {
                    Action::Continue
                } else {
                    Action::Play
                };
                Wanted {
                    system_name: super::system_short(&self.systems, &r.system),
                    // An Android game's banner or icon is its gamelist's picture (`android_games`), found the same way.
                    cover: self.continue_cover(&r.system, &r.path),
                    action,
                    stripe: super::stripe(&r.system),
                    game: r,
                }
            })
            .collect();
        feed::publish(self.data_dir.join(feed::DIR), kids.is_some(), wanted, move |games, painted| {
            let said = bridge("continueChanged", &[]);
            log::info!("continue: home screen shows {games} games ({painted} cases painted, {:?} since asked) {said}", t0.elapsed());
        });
    }

    /// The box art the switcher shows for a game: its own cover, else the EmulationStation gamelist's picture.
    fn continue_cover(&self, system: &str, path: &Path) -> Option<PathBuf> {
        let own = pocket_ui::covers::active_cover_path(&self.data_dir, system, path);
        if own.exists() { Some(own) } else { self.gamelist_cover(system, path) }
    }

    /// A tap on the home screen's Continue: the game starts as Continue on the shelf starts it (`launch`: its route, our
    /// player or the emulator app, the start's scene), if it is still one the shelf would offer (`continue_feed::pick`).
    fn continue_from_home_screen(&mut self, asked: &Path) -> bool {
        use pocket_ui::android_handheld::continue_feed::{self as feed, Pick};
        let kids = self.kids.cfg.on.then(|| self.kids.cfg.games.clone());
        let time_up = kids.is_some() && self.kids_time_up();
        let offered = feed::games(&self.recents.list, None, |r| self.recent_visible(r), kids.as_deref());
        let start = match feed::pick(asked, &offered, time_up) {
            Pick::Start(r) => Ok(r.clone()),
            Pick::Shelf(why) => Err(why),
        };
        self.request_redraw();
        match start {
            Ok(r) if self.running.is_none() && self.pending_launch.is_none() => {
                log::info!("continue: from the home screen, {}", r.path.display());
                self.launch(r.system, r.name, r.path);
                true
            }
            Ok(r) => {
                log::info!("continue: {} asked while a start is on, not started", r.path.display());
                false
            }
            Err(why) => {
                log::info!("continue: {} not started: {why}", asked.display());
                if let Some(line) = feed::shelf_note(&feed::read(&self.data_dir.join(feed::DIR)), asked) {
                    self.notice = Some(pocket_ui::notice::Notice::new(line));
                }
                false
            }
        }
    }
}

/// The game the home screen's Continue asked for (`HandheldActivity.takeContinue`), once; None when it asked for none.
fn take_continue() -> Option<PathBuf> {
    let asked = bridge("takeContinue", &[]);
    (!asked.is_empty()).then(|| PathBuf::from(asked))
}

/// An F-key (F1 to F12) as the pause menu presses it for another emulator (Android extras, `TargetKey.java`): on Android 13
/// such a press can land in pocket-ui's own window instead (docs/ANDROID-EXTRAS.md), and here it must do nothing at all
/// (`android_extras` tests).
fn emulator_f_key(key: &PhysicalKey) -> bool {
    matches!(
        key,
        PhysicalKey::Code(
            KeyCode::F1 | KeyCode::F2 | KeyCode::F3 | KeyCode::F4 | KeyCode::F5 | KeyCode::F6 | KeyCode::F7 | KeyCode::F8
                | KeyCode::F9 | KeyCode::F10 | KeyCode::F11 | KeyCode::F12
        ) | PhysicalKey::Unidentified(NativeKeyCode::Android(131..=142))
    )
}
