//! The quiet hint that a newer pocket-ui is out: one notice on the shelf, once for each version, with A going straight
//! to Settings → System → Updates. The rules are pure, so the shelf (`app_update_hint.rs`) and the tests share them.
//!
//! - **Where**: the same signed list the Updates page reads (`update::fetch_manifest`), looked at from the shelf some
//!   time after the start and when Wi-Fi is up, again every [`EVERY`] while the Pocket is running. Only `app` counts:
//!   the system image (`os`) is never announced from here, and neither are ports or the Store.
//! - **Once**: `update-hint.json` in the data folder remembers the version that was said ([`State::said`]). A version
//!   that was said is not said again, whether the player opened Updates or pressed B; the next version is a new hint.
//!   "Said" means the player closed the notice (A, B or a tap): one put up and never closed (Android ended the process
//!   behind the player's back, 17.11.2026) is said again at the next start.
//! - **Off**: Settings → System → Updates → "Check automatically" (`{"off": true}` in the same file) stops the look
//!   altogether: no request is made, nothing is announced, whatever was found before is forgotten ([`State::set_auto`]).
//! - **Calm**: a look is at most once a day ([`EVERY`], plus the one after the start), only when the shelf has been
//!   untouched for a moment ([`IDLE_FOR`]), and a failed one is asked again later and later ([`retry_after`]).
//! - **Only release builds** ([`looks`]): a build from main or a branch carries Cargo.toml's version, older than the
//!   released one, and would announce that release over the build being tested (06.11., RG35XX Plus).
//!   in Kids Mode, not over a page or another notice (the shelf asks `shelf_notice_free`).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::update_channel::{newer, Manifest};

/// The memory, in the data folder.
pub const FILE: &str = "update-hint.json";

/// After the start: Wi-Fi and the time server have had their go (the clock check waits 45 s for the same reason).
pub const FIRST_LOOK: Duration = Duration::from_secs(60);
/// After the start in Android's handheld view: Android brings Wi-Fi up itself, and the app is opened to be used now. A
/// minute was too long (17.11.2026, Retroid Pocket Mini V2: opened, waited "about a minute", closed from Recents, twice; the
/// process lived 70 s and 56 s, and no hint came).
pub const ANDROID_FIRST_LOOK: Duration = Duration::from_secs(5);
/// Android's handheld view back in front (Home, the screen on again) when its last look is older than this, by the wall
/// clock: a look then. The process lives for days on a handheld that sleeps, and the timer of [`EVERY`] does not count
/// the time asleep (Rust's `Instant` stops with the device), so it would never come round.
pub const FRONT_AGAIN: Duration = Duration::from_secs(3600);
/// Between two looks while the Pocket keeps running, after one that found nothing new or that said its hint.
pub const EVERY: Duration = Duration::from_secs(24 * 3600);
/// How long to wait for the shelf to be free (a page or a notice is up) before asking again.
pub const AGAIN: Duration = Duration::from_secs(30);
/// How long the buttons must have been left alone before a look starts (it is a thread, but the Pocket is in a hand).
pub const IDLE_FOR: Duration = Duration::from_secs(10);
/// Below this the install asks for the charger first, unless it is plugged in.
pub const LOW_BATTERY: u8 = 20;

/// After `failures` looks in a row that failed (no route, the server not answering): an hour, then two, four, eight,
/// never more than a day; one that works starts over.
pub fn retry_after(failures: u32) -> Duration {
    Duration::from_secs(3600 << failures.saturating_sub(1).min(4)).min(EVERY)
}

/// Whether installing should first suggest the charger: under [`LOW_BATTERY`] and not charging. An unknown battery
/// (for example, on the desktop) never warns.
#[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
pub fn low_battery(battery: Option<crate::status_corner::Battery>) -> bool {
    battery.is_some_and(|b| !b.charging && b.percent < LOW_BATTERY)
}

/// The line under "Install now / Later" when the battery is low and not charging: the charger first. Nothing otherwise.
#[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
pub fn battery_warning(battery: Option<crate::status_corner::Battery>) -> Option<String> {
    battery.filter(|b| low_battery(Some(*b))).map(|b| format!("The battery is at {}%. Plug in the charger first, so it cannot run out during the update.", b.percent))
}

/// What the shelf knows when its clock says a look or a notice is due.
#[derive(Clone, Copy, Debug, Default)]
pub struct Facts {
    /// The switch (`!State::off`).
    pub auto: bool,
    pub game: bool,
    pub kids: bool,
    /// A request is out, or the Updates page is busy with its own download or look.
    pub busy: bool,
    pub wifi: bool,
    /// The buttons have been left alone for [`IDLE_FOR`].
    pub idle: bool,
    /// No page, card or notice is over the shelf (`App::shelf_notice_free`).
    pub shelf_free: bool,
    /// A newer version was found and not said yet.
    pub pending: bool,
    /// The player can see the shelf: in Android's handheld view the view is in front (not behind Home, another app or a
    /// dark screen). A notice put up unseen was lost when Android ended the process (17.11.2026).
    pub on_screen: bool,
}

/// What to do now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Nothing more this run (Off, Kids Mode).
    Stop,
    /// Nothing now and no timer: a game ending, Wi-Fi coming up or the work finishing wakes the loop again.
    Pause,
    /// Ask again in [`AGAIN`].
    Retry,
    /// Put the notice up.
    Say,
    /// Ask the signed list, on a thread.
    Look,
}

/// The wait after the start before the first look.
pub fn first_look(android: bool) -> Duration {
    if android { ANDROID_FIRST_LOOK } else { FIRST_LOOK }
}

/// Whether the view coming to the front looks again: never looked in this process, or the last look is [`FRONT_AGAIN`]
/// old (`since` is the wall-clock time since it; None when the clock went back, which counts as old).
pub fn look_on_front(looked: bool, since: Option<Duration>) -> bool {
    !looked || since.is_none_or(|s| s >= FRONT_AGAIN)
}

/// The one decision, for a look or notice that is due.
pub fn step(f: Facts) -> Step {
    if !f.auto || f.kids {
        return Step::Stop;
    }
    if f.game || f.busy {
        return Step::Pause;
    }
    if f.pending {
        // Unseen: no timer; the view coming back to the front wakes the loop, and this asks again.
        if !f.on_screen {
            return Step::Pause;
        }
        return if f.shelf_free { Step::Say } else { Step::Retry };
    }
    if !f.wifi {
        return Step::Pause;
    }
    if f.idle { Step::Look } else { Step::Retry }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// The version that was last said on the shelf.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub said: Option<String>,
    /// System builds have their own four-field version sequence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_said: Option<String>,
    /// The look is switched off by hand.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub off: bool,
    /// Settings › System › Updates › "Send anonymous device type and version": On by default; true = Off (no usage check).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub usage_off: bool,
    /// Unix seconds when the anonymous usage check last ran (persisted so restarts stay at most once per day).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_at: Option<u64>,
}

impl State {
    pub fn load(data: &Path) -> State {
        crate::fsutil::read_json_or_backup(&data.join(FILE)).unwrap_or_default()
    }

    pub fn save(&self, data: &Path) {
        crate::fsutil::write_json_soon(&data.join(FILE), self);
    }

    /// The switch in Updates: On looks, Off asks nothing and says nothing.
    pub fn set_auto(&mut self, on: bool) {
        self.off = !on;
    }

    /// The anonymous count switch in Updates: On sends device family and version once a day, Off makes no extra request.
    pub fn set_usage(&mut self, on: bool) {
        self.usage_off = !on;
    }

    /// Remembers when the anonymous usage check ran so restarts never send more than one per day.
    pub fn record_usage(&mut self, now_unix: u64) {
        self.usage_at = Some(now_unix);
    }
}

/// Minimum gap between two anonymous usage checks (at most one per day, persisted across restarts).
pub const USAGE_EVERY: Duration = EVERY;
/// Earliest plausible wall-clock timestamp (2026-01-01T00:00:00Z): a dead-battery 1970 clock never fires or stamps `usage_at`.
pub const USAGE_MIN_UNIX: u64 = 1_767_225_600;
/// Where the per-model / Android (SoC class + RAM) usage count files live on GitHub Releases.
pub const USAGE_RELEASE_BASE: &str = "https://github.com/robbyczgw-cla/pocket-ui/releases/download";
/// The one separate, permanent counter release (a prerelease, never Latest) that holds every version's count files as
/// `update-check-<version>-<slug>.json` (since 0.8.2; 0.8.1 builds keep counting on `v0.8.1`). GitHub allows 1000 assets
/// per release, so one counter release holds 12 versions of 83 files; the release kit refuses to publish when the next
/// version does not fit, and the fix is a new tag here (`usage-3`, ...): older builds keep their files on the old tag.
/// Kept in lockstep with `COUNTER_TAG` in `scripts/usage-check-assets.py` (unit test).
pub const USAGE_COUNTER_TAG: &str = "usage-2";
/// Every target slug that each version publishes as `update-check-<version>-<slug>.json`, from assets/data/devices.toml
/// (`crate::devices`, generated by scripts/devices-gen.py together with `scripts/usage-check-assets.py`'s list). Chip and RAM
/// follow from each handheld model; Android devices are bucketed into coarse `(soc_class, ram_bucket)` pairs.
pub use crate::devices::USAGE_TARGETS;
/// The four public release channels, one per platform family.
pub const CHANNEL_STABLE: &str = "https://pocketui.xyz/updates/stable/update.json";
pub const CHANNEL_BRICK: &str = "https://pocketui.xyz/updates/brick/update.json";
pub const CHANNEL_DARKOS: &str = "https://pocketui.xyz/updates/darkos/update.json";
pub const CHANNEL_ANDROID: &str = "https://pocketui.xyz/updates/android/update.json";
pub const CHANNEL_BASEOS: &str = "https://pocketui.xyz/updates/baseos/update.json";

/// The single expected public channel URL for this platform.
pub fn expected_public_channel(android: bool, brick: bool, darkos: bool, baseos: bool) -> &'static str {
    if android { CHANNEL_ANDROID }
    else if darkos { CHANNEL_DARKOS }
    else if baseos { CHANNEL_BASEOS }
    else if brick { CHANNEL_BRICK }
    else { CHANNEL_STABLE }
}

/// The single expected public channel URL for the running build/host.
#[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
pub fn current_expected_public_channel() -> &'static str {
    #[cfg(feature = "brick")]
    let brick = crate::device::brick();
    #[cfg(not(feature = "brick"))]
    let brick = false;
    expected_public_channel(crate::device::android_profile(), brick, crate::device::darkos_port(), crate::device::baseos_host())
}

#[cfg(all(target_os = "android", not(feature = "handheld")))]
pub fn current_expected_public_channel() -> &'static str {
    CHANNEL_ANDROID
}

/// Build timestamp stamped by `build.rs` (0 if unknown); shared across Linux, Brick and both Android views.
pub fn built_unix() -> i64 {
    option_env!("POCKETUI_BUILD_UNIX").and_then(|s| s.parse().ok()).unwrap_or(0)
}

/// Extracts the public release tag's base version (`"0.8.1"` from `"0.8.1"`, `"0.8.1-android.1"`, `"0.8.1-brick.6"` or a
/// device card's `"0.8.1-rg556.1"` / `"0.8.1-rgrotate.2"`). The suffix must be `android` or a counted device slug from
/// `USAGE_TARGETS`, then `.` and digits; hand-test, rollback and development labels (`-test.*`, `-back.*`, `-dev`, `-rc*`)
/// and any other word return None so they never count.
pub fn usage_base_version(version: &str) -> Option<&str> {
    let (base, suffix) = match version.split_once('-') {
        Some((b, s)) => (b, Some(s)),
        None => (version, None),
    };
    let parts: Vec<&str> = base.split('.').collect();
    if parts.len() < 2 || parts.iter().any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    if let Some(rest) = suffix {
        let (label, num) = rest.split_once('.')?;
        if label != "android" && !USAGE_TARGETS.contains(&label) {
            return None;
        }
        if num.is_empty() || !num.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
    }
    Some(base)
}

/// The per-model / Android-bucket count file on the counter release for this release version and target slug.
/// A file that is not (yet) published is a silent 404: the ping ignores every failure.
pub fn usage_url(version: &str, target: &str) -> Option<String> {
    if !USAGE_TARGETS.contains(&target) {
        return None;
    }
    let base = usage_base_version(version)?;
    Some(format!("{USAGE_RELEASE_BASE}/{USAGE_COUNTER_TAG}/update-check-{base}-{target}.json"))
}

/// Whether an anonymous usage check is allowed right now (switch on, clock sane, and at least 24 h since the last one).
/// Any clock rollback (`now_unix < last`) stays blocked so clock changes cannot bypass the 24-hour cap.
pub fn usage_due(state: &State, now_unix: u64, built_unix: i64) -> bool {
    if state.usage_off || now_unix < USAGE_MIN_UNIX {
        return false;
    }
    if built_unix > 0 && now_unix < built_unix as u64 {
        return false;
    }
    !state.usage_at.is_some_and(|last| now_unix < last.saturating_add(USAGE_EVERY.as_secs()))
}

/// Full policy check for whether this update check may fetch the per-family GitHub release asset.
/// Checks release status, mock mode, absence of an explicit `update_url` override, exact platform channel, and daily cap.
#[allow(clippy::too_many_arguments)]
pub fn usage_request(
    channel_url: &str,
    expected_channel: &str,
    has_override: bool,
    release_build: bool,
    mock: bool,
    version: &str,
    family: &str,
    state: &State,
    now_unix: u64,
    built_unix: i64,
) -> Option<String> {
    if expected_channel.is_empty() || mock || has_override || !release_build || channel_url != expected_channel || !usage_due(state, now_unix, built_unix) {
        return None;
    }
    usage_url(version, family)
}

/// Serialises `update-hint.json` mutations across threads in this process AND across processes (Android Mobile and
/// `:handheld` share `update-hint.json`), reloading fresh state under an exclusive advisory lock and writing atomically.
/// Returns `Err` if locking or durable persistence fails so callers fail closed instead of proceeding without a lock/write.
pub fn try_mutate_locked<R>(data: &Path, f: impl FnOnce(&mut State) -> (R, bool)) -> std::io::Result<R> {
    static LOCK: Mutex<()> = Mutex::new(());
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    crate::fsutil::settle();
    std::fs::create_dir_all(data)?;
    #[cfg(unix)]
    let _flock = {
        let file = std::fs::OpenOptions::new().create(true).write(true).open(data.join("update-hint.lock"))?;
        crate::fsutil::FlockGuard::wait(file)?
    };
    let mut state = State::load(data);
    let (out, write) = f(&mut state);
    if write {
        crate::fsutil::write_json(&data.join(FILE), &state)?;
    }
    Ok(out)
}

/// Best-effort wrapper around [`try_mutate_locked`] that always persists the updated state.
pub fn mutate_locked<R>(data: &Path, f: impl FnOnce(&mut State) -> R) -> Option<R> {
    try_mutate_locked(data, |s| (f(s), true)).ok()
}

enum SaveJob {
    Mutate(PathBuf, Box<dyn FnOnce(&mut State) + Send>),
    Flush(mpsc::Sender<()>),
}

fn saver() -> &'static mpsc::Sender<SaveJob> {
    static TX: OnceLock<mpsc::Sender<SaveJob>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<SaveJob>();
        let _ = std::thread::Builder::new().name("update-hint-save".into()).spawn(move || {
            for job in rx {
                match job {
                    SaveJob::Mutate(dir, f) => {
                        if let Err(e) = try_mutate_locked(&dir, |s| { f(s); ((), true) }) {
                            eprintln!("update-hint: could not save {}: {e}", dir.join(FILE).display());
                        }
                    }
                    SaveJob::Flush(done) => { let _ = done.send(()); }
                }
            }
        });
        tx
    })
}

/// Persists a single-field update to `update-hint.json` off the UI thread in strict FIFO order without overwriting other fields.
pub fn save_field_soon(data: &Path, f: impl FnOnce(&mut State) + Send + 'static) {
    let _ = saver().send(SaveJob::Mutate(data.to_path_buf(), Box::new(f)));
}

/// Waits for any queued `save_field_soon` mutations in this process to land on disk.
pub fn flush_saves() {
    let (tx, rx) = mpsc::channel();
    if saver().send(SaveJob::Flush(tx)).is_ok() {
        let _ = rx.recv();
    }
}

/// Atomically rechecks consent (live atomic + latest disk state) and the 24-hour cap under the cross-process lock,
/// samples the timestamp inside the lock, and durably writes `usage_at` on disk BEFORE any network request starts.
/// Fails closed (returns `false`) on any lock or disk-write error.
pub fn try_reserve_usage(data: &Path, allowed: &AtomicBool, now_unix: impl FnOnce() -> u64, built_unix: i64) -> bool {
    if !allowed.load(Ordering::Acquire) {
        return false;
    }
    flush_saves();
    try_mutate_locked(data, |state| {
        let now = now_unix();
        if !allowed.load(Ordering::Acquire) || !usage_due(state, now, built_unix) {
            return (false, false);
        }
        state.record_usage(now);
        (true, true)
    })
    .unwrap_or(false)
}

/// Synchronous core of [`dispatch_usage_ping`]: reserves durably, rechecks live and on-disk consent, then invokes `send`.
pub fn run_usage_ping(
    data: &Path,
    allowed: &AtomicBool,
    ping_url: &str,
    now_unix: impl FnOnce() -> u64,
    built_unix: i64,
    send: impl FnOnce(&str) -> bool,
) -> bool {
    if !try_reserve_usage(data, allowed, now_unix, built_unix) {
        return false;
    }
    if !allowed.load(Ordering::Acquire) || State::load(data).usage_off {
        return false;
    }
    let _ = send(ping_url);
    true
}

/// Runs the anonymous usage ping on a detached background thread after a manifest check succeeded, so neither Linux nor
/// Android ever delays the Updates UI.
pub fn dispatch_usage_ping(
    data: PathBuf,
    allowed: Arc<AtomicBool>,
    ping_url: String,
    built_unix: i64,
    send: impl FnOnce(&str) -> bool + Send + 'static,
) {
    let _ = std::thread::Builder::new().name("usage-ping".into()).spawn(move || {
        let _ = run_usage_ping(&data, &allowed, &ping_url, unix_now, built_unix, send);
    });
}

/// Classifies an Android SoC from system properties (`ro.soc.model`, `ro.soc.manufacturer`, `ro.board.platform`) into
/// one of 6 coarse chip classes matching pocket-ui's existing Snapdragon/T820 classes plus broad vendor buckets.
pub fn android_soc_class(soc_model: &str, manufacturer: &str, platform: &str) -> &'static str {
    let soc = soc_model.trim().to_ascii_uppercase();
    let mfg = manufacturer.trim().to_ascii_lowercase();
    let plat = platform.trim().to_ascii_lowercase();
    if soc.starts_with("SM8250") || (soc.is_empty() && plat == "kona") {
        "sm8250"
    } else if soc.starts_with("SM8550") || (soc.is_empty() && plat == "kalama") {
        "sm8550"
    } else if soc.contains("T820") || soc.contains("UMS9620") || plat.contains("ums9620") {
        "t820"
    } else if soc.starts_with("SM")
        || soc.starts_with("SDM")
        || soc.starts_with("QCM")
        || soc.starts_with("QCS")
        || soc.starts_with("MSM")
        || soc.starts_with("APQ")
        || mfg.contains("qualcomm")
        || mfg == "qti"
    {
        "snapdragon"
    } else if soc.starts_with("MT")
        || soc.contains("DIMENSITY")
        || soc.contains("HELIO")
        || plat.starts_with("mt")
        || mfg.contains("mediatek")
    {
        "mediatek"
    } else {
        "other"
    }
}

/// Buckets total physical RAM into 3 coarse tiers: `4gb` (<=4 GB), `8gb` (6-8 GB), `12gb` (12+ GB).
pub fn android_ram_bucket(total_bytes: Option<u64>) -> Option<&'static str> {
    const GIB: u64 = 1 << 30;
    let bytes = total_bytes.filter(|&b| b > 0)?;
    Some(if bytes < 5 * GIB {
        "4gb"
    } else if bytes < 10 * GIB {
        "8gb"
    } else {
        "12gb"
    })
}

/// Builds the Android usage asset slug (`android-<class>-<ram>`, or `android-other` when RAM is unknown).
pub fn android_usage_target(soc_model: &str, manufacturer: &str, platform: &str, total_bytes: Option<u64>) -> String {
    match android_ram_bucket(total_bytes) {
        Some(ram) => format!("android-{}-{ram}", android_soc_class(soc_model, manufacturer, platform)),
        None => "android-other".to_string(),
    }
}

/// Total physical RAM in bytes from `sysinfo(2)`, None if unavailable.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn total_ram_bytes() -> Option<u64> {
    // SAFETY: plain C struct of integers; zeroed is valid.
    let mut info: libc::sysinfo = unsafe { std::mem::zeroed() };
    // SAFETY: sysinfo(2) fills `info` and writes nowhere else.
    (unsafe { libc::sysinfo(&mut info) } == 0)
        .then(|| (info.totalram as u64).saturating_mul((info.mem_unit as u64).max(1)))
        .filter(|&b| b > 0)
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn total_ram_bytes() -> Option<u64> {
    None
}

#[cfg(target_os = "android")]
fn android_sysprop(name: &str) -> String {
    extern "C" {
        fn __system_property_get(name: *const std::ffi::c_char, value: *mut std::ffi::c_char) -> std::ffi::c_int;
    }
    let Ok(name) = std::ffi::CString::new(name) else { return String::new() };
    let mut value = [0 as std::ffi::c_char; 92];
    // SAFETY: `name` is NUL-terminated and `value` holds PROP_VALUE_MAX (92) bytes.
    let n = unsafe { __system_property_get(name.as_ptr(), value.as_mut_ptr()) };
    if n <= 0 { return String::new(); }
    let bytes: Vec<u8> = value[..(n as usize).min(91)].iter().map(|c| *c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Current Android device's `(soc_class, ram_bucket)` slug (`android-<class>-<ram>` or `android-other`).
fn current_android_usage_target() -> String {
    #[cfg(target_os = "android")]
    {
        let soc = android_sysprop("ro.soc.model");
        let mfg = android_sysprop("ro.soc.manufacturer");
        let plat = android_sysprop("ro.board.platform");
        android_usage_target(&soc, &mfg, &plat, total_ram_bytes())
    }
    #[cfg(not(target_os = "android"))]
    {
        android_usage_target("", "", "", total_ram_bytes())
    }
}

/// Maps the running hardware profile to its published per-model slug (or `<family>-other` fallback; no device ID).
#[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
pub fn usage_target_for(
    model: Option<crate::device::Model>,
    android: bool,
    brick_build: bool,
    darkos: bool,
    android_target: &str,
) -> String {
    if android {
        return if USAGE_TARGETS.contains(&android_target) { android_target } else { "android-other" }.to_string();
    }
    if darkos {
        if let Some(key) = model.map(crate::device::Model::key).filter(|k| k.starts_with("darkos-") && USAGE_TARGETS.contains(k)) {
            return key.to_string();
        }
        return "darkos-other".to_string();
    }
    if let Some(key) = model.map(crate::device::Model::key).filter(|k| USAGE_TARGETS.contains(k)) {
        return key.to_string();
    }
    if brick_build { "brick-other".to_string() } else { "rocknix-other".to_string() }
}

/// The per-model (or Android chip-class + RAM) asset slug of this running pocket-ui instance.
#[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
pub fn current_usage_target() -> String {
    let android = crate::device::android_profile();
    let android_target = if android { current_android_usage_target() } else { String::new() };
    usage_target_for(
        crate::device::current().model,
        android,
        cfg!(feature = "brick"),
        crate::device::darkos_port(),
        &android_target,
    )
}

#[cfg(all(target_os = "android", not(feature = "handheld")))]
pub fn current_usage_target() -> String {
    current_android_usage_target()
}

/// Current wall-clock time as Unix seconds (0 if before epoch).
pub fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Whether the shelf looks for a newer version: a release build with automatic checks enabled.
/// Each host selects its own signed app channel, including the dArkOS test port.
pub fn looks(release_build: bool, state: &State) -> bool {
    release_build && !state.off
}

#[cfg(test)]
pub(crate) fn looks_on_for_tests(release_build: bool, state: &State, _darkos: bool) -> bool {
    looks(release_build, state)
}

/// The version to say: the list's `app` when it is later than the running one and not said yet.
pub fn due(manifest: &Manifest, current: &str, state: &State) -> Option<String> {
    if let Some(app) = manifest.app.as_ref().filter(|a| newer(&a.version, current)) {
        return state.said.as_deref().is_none_or(|v| newer(&app.version,v)).then(|| app.version.clone());
    }
    let system = manifest.system.as_ref().filter(|s| s.verified() && s.selected.is_some())?;
    system_due(&system.version, state)
}

pub fn system_due(version: &str, state: &State) -> Option<String> {
    (!state.off && state.system_said.as_deref().is_none_or(|v| newer(version,v))).then(|| format!("BaseOS {version}"))
}

impl State {
    pub fn remember(&mut self, version: String) {
        if let Some(system) = version.strip_prefix("BaseOS ") { self.system_said = Some(system.into()); }
        else { self.said = Some(version); }
    }
}

/// What the notice says (the first line; the last line is [`ACTIONS`]).
pub fn text(version: &str) -> String {
    if let Some(v) = version.strip_prefix("BaseOS ") {
        return format!("Update system to BaseOS {}", v.rsplit_once('.').map_or(v, |p| p.0));
    }
    format!("pocket-ui {version} is ready. Your games and settings stay.")
}

/// The notice's last line: how it goes away, and the one press to the page.
pub const ACTIONS: &str = "Press A for Settings › System › Updates, B to close.";

/// [`ACTIONS`] in Android's handheld view: the card takes no press from the shelf (walk 03.12.2026: A back from a game
/// installed at once and closed pocket-ui). A and B work on the shelf as always and close it; the install is on Settings ›
/// System › Updates, which hands the APK of Android's own list (`updates/android/update.json`) to Android's installer; Android
/// asks before it installs and closes pocket-ui afterwards (`UpdateInstaller.java`).
pub const ANDROID_ACTIONS: &str = "Install it any time in Settings › System › Updates. pocket-ui closes after the update; open it again.";

/// The notice's last line in this profile.
pub fn actions(android: bool) -> &'static str {
    if android { ANDROID_ACTIONS } else { ACTIONS }
}

/// The last line while Android's installer works: B stops it until Android's own confirmation is up.
pub const ANDROID_CANCEL: &str = "Press B to cancel.";

/// Whether the shelf looks at all, [`looks`] with Android's handheld view: its APK is always a numbered release
/// (`update_channel::android_version_name`, written by build-apk.sh), never a build that carries Cargo.toml's version, so
/// it looks as the Mobile view does (14.11.: the handheld view never said a version was out, `release_build` is false there).
pub fn looks_in(release_build: bool, android_apk: bool, state: &State) -> bool {
    looks(release_build || android_apk, state)
}

/// What the card says while Android's installer works (`UpdateInstaller.status`: phase, bytes, total, message), and whether
/// B still cancels it. None: nothing to say (not started, or done: Android closes the app itself).
pub fn android_progress(phase: &str, bytes: u64, total: u64, message: &str, cancellable: bool) -> Option<(String, bool)> {
    let line = match phase {
        "connecting" => "Connecting to the download server…".to_string(),
        "downloading" => format!("Downloading the update… {}%", (bytes.saturating_mul(100) / total.max(1)).min(100)),
        "checking" => "Checking the download…".to_string(),
        // Android asks to allow installs from pocket-ui, and confirms the install itself: its own words are in `message`.
        "permission" | "installing" | "failed" | "cancelled" if !message.is_empty() => message.to_string(),
        _ => return None,
    };
    Some((line, cancellable))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;
    use crate::update::Release;

    #[cfg(all(target_os = "linux", feature = "brick"))]
    #[test]
    fn update_channel_per_host() {
        use crate::update;
        crate::hosts::check_hosts(|h| {
            let expected = match h {
                "baseos" => update::BASEOS_DEFAULT_URL,
                "darkos" => update::DARKOS_DEFAULT_URL,
                "brick-card" => update::BRICK_DEFAULT_URL,
                _ => update::DEFAULT_URL,
            };
            assert_eq!(update::default_url(), expected);
            assert_eq!(crate::update_hint::current_expected_public_channel(), expected);
        });
    }

    fn list(app: Option<&str>) -> Manifest {
        let release = |v: &str| Release { version: v.into(), url: format!("pocket-ui-{v}-aarch64.tar.gz"), preferred_sources: Vec::new(), mirrors: Vec::new(), sha256: String::new(), size: 1, notes: String::new() };
        Manifest { format: 1, app: app.map(release), os: Some(release("20261201")), ..Default::default() }
    }

    /// The next change gets the file's lock as soon as this one is written.
    #[test]
    #[cfg(target_os = "linux")]
    fn the_hint_files_lock_ends_with_the_change() {
        let d = TestDir::new("hint-lock");
        let lock = d.join("update-hint.lock");
        let inherited = try_mutate_locked(&d, |_| (crate::testutil::inherited_copy(&lock), true)).unwrap();
        assert!(crate::testutil::lock_is_free(&lock));
        drop(inherited);
    }

    /// 06.11.: a main build on the RG35XX Plus showed "pocket-ui 0.2.2 is ready" during a test.
    #[test]
    fn only_a_release_build_looks() {
        let fresh = State::default();
        assert!(!looks(false, &fresh), "a development build never says a release is ready");
        assert!(looks(true, &fresh));
        assert!(!looks(true, &State { off: true, ..State::default() }));
    }

    #[test]
    fn a_later_version_is_said_and_the_running_or_an_older_one_is_not() {
        let fresh = State::default();
        assert_eq!(due(&list(Some("0.3.0")), "0.2.0", &fresh).as_deref(), Some("0.3.0"));
        assert_eq!(due(&list(Some("0.10.0")), "0.9.3", &fresh).as_deref(), Some("0.10.0"), "versions compare by number");
        assert_eq!(due(&list(Some("0.2.0")), "0.2.0", &fresh), None, "nothing new");
        assert_eq!(due(&list(Some("0.1.14")), "0.2.0", &fresh), None, "an old list offers no way back");
        assert_eq!(due(&list(None), "0.2.0", &fresh), None, "a list with only the system in it says nothing here");
    }

    #[test]
    fn system_hint_is_once_per_full_build_and_independent_of_app() {
        let mut state = State::default();
        let notice = system_due("1.7.2.1", &state).unwrap();
        assert_eq!(text(&notice), "Update system to BaseOS 1.7.2");
        state.remember(notice);
        state.remember("1.0.2".into());
        let saved: State = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        assert!(system_due("1.7.2.1", &saved).is_none());
        assert!(system_due("1.7.2.2", &saved).is_some());
        assert_eq!(saved.said.as_deref(),Some("1.0.2"));
    }

    #[test]
    fn each_version_is_said_once() {
        let said = State { said: Some("0.3.0".into()), ..State::default() };
        assert_eq!(due(&list(Some("0.3.0")), "0.2.0", &said), None, "said already, whatever the player did with it");
        assert_eq!(due(&list(Some("0.3.1")), "0.2.0", &said).as_deref(), Some("0.3.1"), "the next version is a new hint");
        assert_eq!(due(&list(Some("0.3.0")), "0.2.0", &State { said: Some("0.4.0".into()), ..State::default() }), None, "a list gone back is quiet");
    }

    #[test]
    fn the_memory_survives_a_restart_and_a_broken_file_is_a_fresh_one() {
        let dir = TestDir::new("update-hint");
        assert_eq!(State::load(&dir), State::default(), "no file: nothing said, not off");
        let state = State { system_said: None, said: Some("0.3.0".into()), off: true, usage_off: true, usage_at: Some(1_796_000_000) };
        state.save(&dir);
        crate::fsutil::settle();
        assert_eq!(State::load(&dir), state);
        // A file torn in the middle: the copy the card writer keeps beside it, or nothing said; never a stop.
        std::fs::write(dir.join(FILE), "{ not json").unwrap();
        let loaded = State::load(&dir);
        assert!(loaded == state || loaded == State::default(), "{loaded:?}");
        let fresh = TestDir::new("update-hint-torn");
        std::fs::write(fresh.join(FILE), "{ not json").unwrap();
        assert_eq!(State::load(&fresh), State::default(), "a torn file with no copy is a fresh start");
    }

    fn facts() -> Facts {
        Facts { auto: true, wifi: true, idle: true, shelf_free: true, on_screen: true, ..Facts::default() }
    }

    #[test]
    fn a_look_needs_wifi_an_idle_shelf_and_no_game() {
        assert_eq!(step(facts()), Step::Look);
        assert_eq!(step(Facts { wifi: false, ..facts() }), Step::Pause, "no Wi-Fi: no look, no timer");
        assert_eq!(step(Facts { game: true, ..facts() }), Step::Pause, "never over a game");
        assert_eq!(step(Facts { busy: true, ..facts() }), Step::Pause, "the Updates page's own work is left alone");
        assert_eq!(step(Facts { idle: false, ..facts() }), Step::Retry, "buttons are being pressed: a little later");
        assert_eq!(step(Facts { kids: true, ..facts() }), Step::Stop);
    }

    #[test]
    fn the_notice_waits_for_a_free_shelf_and_never_for_a_game() {
        let found = Facts { pending: true, ..facts() };
        assert_eq!(step(found), Step::Say);
        assert_eq!(step(Facts { shelf_free: false, ..found }), Step::Retry, "a page or another notice is up");
        assert_eq!(step(Facts { game: true, ..found }), Step::Pause, "not during a game");
        assert_eq!(step(Facts { wifi: false, ..found }), Step::Say, "the news was found already: Wi-Fi is not needed to say it");
    }

    #[test]
    fn off_asks_nothing_and_says_nothing() {
        let off = Facts { auto: false, ..facts() };
        assert_eq!(step(off), Step::Stop);
        assert_eq!(step(Facts { pending: true, ..off }), Step::Stop, "even a version found before the switch was turned");
        assert_eq!(step(Facts { game: true, wifi: false, idle: false, ..off }), Step::Stop);
    }

    /// Three days on a Pocket that stays on, the way the App's timer runs it: one look after the start, then one a day;
    /// switched Off, none at all.
    #[test]
    fn a_look_once_a_day_and_none_when_off() {
        let looks = |auto: bool, days: u64| {
            let (mut now, mut due, mut looks) = (FIRST_LOOK, FIRST_LOOK, 0);
            while now < Duration::from_secs(days * 86400) {
                if now >= due {
                    match step(Facts { auto, ..facts() }) {
                        Step::Look => {
                            looks += 1;
                            due = now + EVERY;
                        }
                        Step::Retry => due = now + AGAIN,
                        Step::Stop | Step::Pause => break,
                        Step::Say => unreachable!(),
                    }
                }
                now += Duration::from_secs(30);
            }
            looks
        };
        assert_eq!(looks(true, 3), 3, "at 60 s after the start, then every 24 hours");
        assert_eq!(looks(false, 3), 0, "Off: not one request in three days");
    }

    #[test]
    fn a_failed_look_waits_longer_each_time_but_never_more_than_a_day() {
        let hours: Vec<u64> = (1..=8).map(|n| retry_after(n).as_secs() / 3600).collect();
        assert_eq!(hours, [1, 2, 4, 8, 16, 16, 16, 16]);
        assert!(retry_after(0) >= Duration::from_secs(3600) && retry_after(u32::MAX) <= EVERY);
    }

    #[test]
    fn under_a_fifth_and_off_the_charger_the_charger_comes_first() {
        use crate::status_corner::Battery;
        let battery = |percent, charging| Some(Battery { percent, charging });
        assert!(low_battery(battery(19, false)) && battery_warning(battery(19, false)).is_some_and(|w| w.contains("19%") && w.contains("charger")));
        assert!(!low_battery(battery(20, false)), "20 % is enough");
        assert!(!low_battery(battery(5, true)) && battery_warning(battery(5, true)).is_none(), "on the charger it goes ahead");
        assert!(!low_battery(None) && battery_warning(None).is_none(), "no battery (for example, on the desktop): no warning");
    }

    #[test]
    fn the_switch_is_remembered_and_turns_the_look_off() {
        let dir = TestDir::new("update-hint-switch");
        let mut state = State { said: Some("0.3.0".into()), ..State::default() };
        assert!(looks(true, &state));
        state.set_auto(false);
        state.save(&dir);
        crate::fsutil::settle();
        let back = State::load(&dir);
        assert!(back.off && back.said.as_deref() == Some("0.3.0"), "Off survives a restart and keeps what was said: {back:?}");
        assert!(!looks(true, &back));
        let mut on = back;
        on.set_auto(true);
        assert!(looks(true, &on) && !on.off);
    }

    /// 14.11.: Android's handheld view never looked (its build has no POCKETUI_VERSION), so a Handheld player never learnt
    /// of an update; the Mobile view did.
    #[test]
    fn the_android_apk_looks_like_a_release_and_off_still_stops_it() {
        let fresh = State::default();
        assert!(looks_in(false, true, &fresh), "the handheld view's APK looks for a newer one");
        assert!(!looks_in(false, true, &State { off: true, ..State::default() }), "Off in the Mobile view's Updates stops it");
        assert!(!looks_in(false, false, &fresh), "a Linux development build still never looks");
        assert_eq!(due(&list(Some("0.4.0-android.10")), "0.4.0-android.9", &fresh).as_deref(), Some("0.4.0-android.10"));
        assert_eq!(due(&list(Some("0.4.0-android.3")), "0.4.0-android.3", &fresh), None);
    }

    /// On Android the notice names Settings › System › Updates and asks for no press (walk 03.12.2026: A is the shelf's).
    #[test]
    fn the_android_notice_names_the_updates_page_and_takes_no_press() {
        assert!(!crate::device::ANDROID_HIDES.contains(&"updates"), "the handheld view has Settings › System › Updates");
        assert!(actions(true).contains("Settings › System › Updates"), "{}", actions(true));
        assert!(!actions(true).contains("A ") && !actions(true).contains("B "), "{}", actions(true));
        assert_eq!(actions(false), ACTIONS);
    }

    /// 17.11.2026, Retroid Pocket Mini V2 with android.6: opened twice for 70 s and 56 s, no hint. The first look was a
    /// minute after the start (and only with no button pressed for 10 s); Android's view looks within seconds.
    #[test]
    fn android_looks_within_seconds_of_the_start() {
        assert!(first_look(true) <= Duration::from_secs(10), "{:?}", first_look(true));
        assert_eq!(first_look(false), FIRST_LOOK, "the Linux handhelds keep their minute (Wi-Fi and the time server)");
        let process_lived = Duration::from_secs(56);
        assert!(first_look(true) + Duration::from_secs(5) < process_lived, "the shorter of Alex's two opens had time for a look");
    }

    /// The view back in front looks again when its last look is an hour old by the wall clock (a sleeping handheld's
    /// `Instant` stands still, so the day's timer alone never comes round), and not at every Home and back.
    #[test]
    fn coming_back_to_the_front_looks_again_after_an_hour() {
        assert!(look_on_front(false, None), "never looked in this process");
        assert!(look_on_front(true, Some(FRONT_AGAIN)), "an hour ago");
        assert!(look_on_front(true, Some(Duration::from_secs(9 * 3600))), "the night asleep");
        assert!(!look_on_front(true, Some(Duration::from_secs(120))), "two minutes ago: not again");
        assert!(look_on_front(true, None), "the clock went back: counts as old");
    }

    /// 17.11.2026 (emulator, android.6): the notice was put up while the view was behind Home and counted as said; the
    /// Retroid's Recents ended the process, and the version was never offered again. A found version waits for the screen.
    #[test]
    fn a_found_version_is_said_only_on_screen() {
        let found = Facts { pending: true, ..facts() };
        assert_eq!(step(Facts { on_screen: false, ..found }), Step::Pause, "behind Home or a dark screen: wait, no timer");
        assert_eq!(step(found), Step::Say);
        assert_eq!(step(Facts { on_screen: false, ..facts() }), Step::Look, "the look itself may run unseen");
    }

    #[test]
    fn the_installer_s_progress_reads_as_words() {
        assert_eq!(android_progress("connecting", 0, 0, "", true), Some(("Connecting to the download server…".into(), true)));
        assert_eq!(android_progress("downloading", 21, 42, "", true), Some(("Downloading the update… 50%".into(), true)));
        assert_eq!(android_progress("downloading", 99, 0, "", true).unwrap().0, "Downloading the update… 100%");
        assert_eq!(android_progress("installing", 1, 1, "Confirm in Android.", false), Some(("Confirm in Android.".into(), false)));
        assert_eq!(android_progress("failed", 0, 0, "Connect to Wi-Fi to download updates. Nothing was installed.", false).unwrap().0,
            "Connect to Wi-Fi to download updates. Nothing was installed.");
        assert_eq!(android_progress("idle", 0, 0, "", false), None);
        assert_eq!(android_progress("done", 0, 0, "", false), None);
    }

    #[test]
    fn the_notice_names_the_version_and_the_way_there() {
        assert!(text("0.3.0").contains("0.3.0"));
        assert!(ACTIONS.contains("A ") && ACTIONS.contains("B ") && ACTIONS.contains("Updates"));
    }

    #[test]
    fn usage_count_is_on_by_default_and_at_most_once_a_day_across_restarts() {
        let dir = TestDir::new("update-usage-day");
        // An older update-hint.json without usage fields keeps usage on by default.
        std::fs::write(dir.join(FILE), r#"{"said":"0.8.0"}"#).unwrap();
        let mut state = State::load(&dir);
        assert!(!state.usage_off && state.usage_at.is_none());
        let day1 = 1_796_040_000u64;
        let built = (day1 - 3600) as i64;
        let url = usage_request(CHANNEL_STABLE, CHANNEL_STABLE, false, true, false, "0.8.1", "rg35xx-plus", &state, day1, built);
        assert_eq!(url, Some(format!("{USAGE_RELEASE_BASE}/{USAGE_COUNTER_TAG}/update-check-0.8.1-rg35xx-plus.json")));
        state.record_usage(day1);
        state.save(&dir);
        crate::fsutil::settle();
        let reloaded = State::load(&dir);
        assert_eq!(usage_request(CHANNEL_STABLE, CHANNEL_STABLE, false, true, false, "0.8.1", "rg35xx-plus", &reloaded, day1 + 60, built), None, "same day after restart: no second request");
        assert_eq!(usage_request(CHANNEL_STABLE, CHANNEL_STABLE, false, true, false, "0.8.1", "rg35xx-plus", &reloaded, day1 + USAGE_EVERY.as_secs() - 1, built), None);
        assert!(usage_request(CHANNEL_STABLE, CHANNEL_STABLE, false, true, false, "0.8.1", "rg35xx-plus", &reloaded, day1 + USAGE_EVERY.as_secs(), built).is_some(), "after 24 h: allowed again");
    }

    /// BaseOS reads its own public list (`updates/baseos/`), so that list is the one the daily count may name. Red before:
    /// BaseOS expected ROCKNIX's list and never matched its own.
    #[test]
    fn baseos_expects_its_own_public_list() {
        #[cfg(feature = "brick")]
        assert_eq!(CHANNEL_BASEOS, crate::update::BASEOS_DEFAULT_URL);
        assert_eq!(expected_public_channel(false, false, false, true), CHANNEL_BASEOS);
        assert_eq!(expected_public_channel(false, true, false, true), CHANNEL_BASEOS, "BaseOS names a card folder like the Brick");
        assert_eq!(expected_public_channel(false, false, false, false), CHANNEL_STABLE);
        assert_eq!(expected_public_channel(false, true, false, false), CHANNEL_BRICK);
        assert_eq!(expected_public_channel(false, false, true, false), CHANNEL_DARKOS);
        let (now, built) = (1_796_040_000u64, 1_796_036_400i64);
        assert!(usage_request(CHANNEL_BASEOS, expected_public_channel(false, false, false, true), false, true, false, "0.12.1", "rg35xx-plus", &State::default(), now, built).is_some());
        const CHILD: &str = "POCKETUI_TEST_BASEOS_CHANNEL";
        if std::env::var_os(CHILD).is_some() {
            assert_eq!(current_expected_public_channel(), CHANNEL_BASEOS);
            return;
        }
        #[cfg(feature = "brick")]
        {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["update_hint::tests::baseos_expects_its_own_public_list", "--exact"])
                .env(CHILD, "1")
                .env("POCKETUI_HOST", "baseos")
                .env("POCKETUI_DEVICE", "rg35xx-plus")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && stdout.contains("1 passed"), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
        }
    }

    #[test]
    fn usage_count_off_or_non_release_or_custom_channel_or_rollback_sends_nothing() {
        let now = 1_796_040_000u64;
        let built = (now - 3600) as i64;
        let mut state = State::default();
        state.set_usage(false);
        assert_eq!(usage_request(CHANNEL_STABLE, CHANNEL_STABLE, false, true, false, "0.8.1", "miniv2", &state, now, built), None, "Off sends nothing");
        let on = State::default();
        assert_eq!(usage_request(CHANNEL_STABLE, CHANNEL_STABLE, false, false, false, "0.8.1", "miniv2", &on, now, built), None, "dev build sends nothing");
        assert_eq!(usage_request(CHANNEL_STABLE, CHANNEL_STABLE, false, true, true, "0.8.1", "miniv2", &on, now, built), None, "mock run sends nothing");
        assert_eq!(usage_request(CHANNEL_STABLE, CHANNEL_STABLE, true, true, false, "0.8.1", "miniv2", &on, now, built), None, "explicit update_url override sends nothing");
        assert_eq!(usage_request(CHANNEL_ANDROID, CHANNEL_STABLE, false, true, false, "0.8.1", "miniv2", &on, now, built), None, "another platform's channel sends nothing");
        assert_eq!(usage_request("file:///tmp/update.json", CHANNEL_STABLE, false, true, false, "0.8.1", "miniv2", &on, now, built), None, "file channel sends nothing");
        assert_eq!(usage_request("https://pocketui.xyz/updates/darkos-test/update.json", CHANNEL_DARKOS, false, true, false, "0.8.1", "darkos-r36s", &on, now, built), None, "beta test channel sends nothing");
        assert_eq!(usage_request("https://beta.example/brick/update.json", CHANNEL_BRICK, false, true, false, "0.8.1", "brick", &on, now, built), None, "custom host channel sends nothing");
        assert_eq!(usage_request(CHANNEL_STABLE, CHANNEL_STABLE, false, true, false, "0.8.1", "miniv2", &on, 1_000_000_000, built), None, "dead-battery clock sends nothing");
        assert_eq!(usage_request(CHANNEL_STABLE, CHANNEL_STABLE, false, true, false, "0.8.1", "miniv2", &on, now - 7200, built), None, "clock before build sends nothing");
        // Any clock rollback (`now < last`) stays blocked under the strict 24 h cap.
        let rolled = State { usage_at: Some(now + 7200), ..State::default() };
        assert!(!usage_due(&rolled, now, built), "clock rollback must not bypass 24 h cap");
        let far_rolled = State { usage_at: Some(now + 10 * USAGE_EVERY.as_secs()), ..State::default() };
        assert!(!usage_due(&far_rolled, now, built), "larger clock rollback also stays blocked");
    }

    #[test]
    fn opt_out_before_send_overlapping_threads_and_io_errors_fail_closed() {
        let dir = TestDir::new("update-usage-race");
        let now = 1_796_040_000u64;
        let built = (now - 3600) as i64;
        let url = "https://github.com/robbyczgw-cla/pocket-ui/releases/download/usage-1/update-check-0.8.1-android-sm8250-8gb.json";

        // 1. User toggles Off while manifest was loading (atomic flipped): zero network call and no timestamp stamped.
        let allowed = Arc::new(AtomicBool::new(false));
        let mut called = 0;
        assert!(!run_usage_ping(&dir, &allowed, url, || now, built, |_| { called += 1; true }));
        assert_eq!(called, 0);
        assert_eq!(State::load(&dir).usage_at, None);

        // 2. Other view (e.g. Android Mobile) turned usage_off on disk while this view's atomic was still true: disk wins.
        assert!(mutate_locked(&dir, |s| { s.said = Some("0.8.0".into()); s.usage_off = true; }).is_some());
        let stale_true = Arc::new(AtomicBool::new(true));
        assert!(!run_usage_ping(&dir, &stale_true, url, || now, built, |_| { called += 1; true }));
        assert_eq!(called, 0);

        // 3. Turn usage back on and auto off via save_field_soon (non-blocking FIFO queue):
        //    preserves `said`, reserves durably BEFORE `send` runs, and 4 overlapping threads send at most once.
        save_field_soon(&dir, |s| s.set_usage(true));
        save_field_soon(&dir, |s| s.set_auto(false));
        let sent_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let persisted_before_send = Arc::new(AtomicBool::new(false));
        let barrier = Arc::new(std::sync::Barrier::new(4));
        let handles: Vec<_> = (0..4).map(|_| {
            let p = dir.to_path_buf();
            let a = Arc::clone(&stale_true);
            let c = Arc::clone(&sent_count);
            let pb = Arc::clone(&persisted_before_send);
            let b = Arc::clone(&barrier);
            std::thread::spawn(move || {
                b.wait();
                run_usage_ping(&p, &a, url, || now, built, |_| {
                    c.fetch_add(1, Ordering::SeqCst);
                    pb.store(State::load(&p).usage_at == Some(now), Ordering::SeqCst);
                    true
                })
            })
        }).collect();
        let winners = handles.into_iter().map(|h| h.join().unwrap()).filter(|ok| *ok).count();
        assert_eq!(winners, 1, "exactly one overlapping thread wins the reservation");
        assert_eq!(sent_count.load(Ordering::SeqCst), 1);
        assert!(persisted_before_send.load(Ordering::SeqCst), "usage_at must be durably persisted before network send");

        // Earlier fields from both views were preserved.
        let final_state = State::load(&dir);
        assert_eq!(final_state.said.as_deref(), Some("0.8.0"));
        assert!(final_state.off && !final_state.usage_off && final_state.usage_at == Some(now));

        // 4. Lock / write failure (path is a regular file, not a directory): fails CLOSED, never calls `send`.
        let blocked = dir.join("not-a-dir");
        std::fs::write(&blocked, b"x").unwrap();
        let mut blocked_called = 0;
        assert!(!run_usage_ping(&blocked, &stale_true, url, || now + USAGE_EVERY.as_secs(), built, |_| {
            blocked_called += 1;
            true
        }));
        assert_eq!(blocked_called, 0, "lock/write failure must fail closed");
    }

    #[test]
    fn usage_base_version_accepts_only_public_release_stamps() {
        assert_eq!(usage_base_version("0.8.1"), Some("0.8.1"));
        assert_eq!(usage_base_version("0.8.1.2"), Some("0.8.1.2"));
        assert_eq!(usage_base_version("0.8.1-android.1"), Some("0.8.1"));
        assert_eq!(usage_base_version("0.8.1-brick.6"), Some("0.8.1"));
        assert_eq!(usage_base_version("0.8.1-test.1"), None);
        assert_eq!(usage_base_version("0.8.1-back.1"), None);
        assert_eq!(usage_base_version("0.8.1-dev"), None);
        assert_eq!(usage_base_version("unknown"), None);
        assert_eq!(usage_base_version("0.8."), None);
        // The counter release tag rotates (usage-1, usage-2, ...); the scheme around it does not.
        // usage-1 is full (0.8.2 to 1.0.0): a build still on it would ask for files that can't be published.
        assert!(USAGE_COUNTER_TAG.strip_prefix("usage-").and_then(|n| n.parse::<u32>().ok()).is_some_and(|n| n >= 2), "{USAGE_COUNTER_TAG}");
        assert_eq!(usage_url("0.8.1-android.1", "android-sm8250-8gb"),
            Some(format!("https://github.com/robbyczgw-cla/pocket-ui/releases/download/{USAGE_COUNTER_TAG}/update-check-0.8.1-android-sm8250-8gb.json")));
        assert_eq!(usage_url("0.8.2-brick.3", "brick"),
            Some(format!("https://github.com/robbyczgw-cla/pocket-ui/releases/download/{USAGE_COUNTER_TAG}/update-check-0.8.2-brick.json")));
        assert_eq!(usage_url("0.8.1", "bogus"), None);
        assert_eq!(usage_url("0.8.2-test.1", "brick"), None, "hand-test builds never count");
    }

    #[test]
    fn usage_base_version_counts_device_card_releases() {
        // Device cards are released as <base>-<slug>.N (RG556 card, RG Rotate alpha card); they count under the base version.
        assert_eq!(usage_base_version("0.8.1-rgrotate.2"), Some("0.8.1"));
        assert_eq!(usage_base_version("0.8.1-rg556.1"), Some("0.8.1"));
        assert_eq!(usage_base_version("0.8.1-rg556.12"), Some("0.8.1"));
        assert_eq!(usage_url("0.8.1-rgrotate.2", "rgrotate"),
            Some(format!("{USAGE_RELEASE_BASE}/{USAGE_COUNTER_TAG}/update-check-0.8.1-rgrotate.json")));
        assert_eq!(usage_url("0.8.1-rg556.1", "rg556"),
            Some(format!("{USAGE_RELEASE_BASE}/{USAGE_COUNTER_TAG}/update-check-0.8.1-rg556.json")));
        // Every counted slug works as a card suffix, and the URL names the plain base version the asset script publishes.
        for slug in USAGE_TARGETS {
            let v = format!("0.8.2-{slug}.3");
            assert_eq!(usage_base_version(&v), Some("0.8.2"), "{v}");
            assert_eq!(usage_url(&v, slug),
                Some(format!("{USAGE_RELEASE_BASE}/{USAGE_COUNTER_TAG}/update-check-0.8.2-{slug}.json")));
        }
        // Hand-test, rollback, development, release-candidate and unknown labels never count.
        for v in ["0.8.1-test.1", "0.8.1-back.2", "0.8.1-dev", "0.8.1-rc1", "0.8.1-rc.1", "0.8.1-rgrotate",
                  "0.8.1-rgrotate.", "0.8.1-rgrotate.x", "0.8.1-rgrotate.2.1", "0.8.1-rgrotate.2-test.1",
                  "0.8.1-nosuchslug.1", "0.8.1-.1", "0.8.1-RG556.1", "0.8.1-rg556.+1"] {
            assert_eq!(usage_base_version(v), None, "{v}");
            assert_eq!(usage_url(v, "rgrotate"), None, "{v}");
        }
    }

    #[test]
    fn android_soc_and_ram_bucketing_always_hits_a_published_asset() {
        const GIB: u64 = 1 << 30;
        let cases = [
            ("SM8250-AB", "Qualcomm", "kona", Some(6 * GIB), "android-sm8250-8gb"),
            ("", "", "kona", Some(4 * GIB), "android-sm8250-4gb"),
            ("SM8550", "Qualcomm", "kalama", Some(12 * GIB), "android-sm8550-12gb"),
            ("SM8650", "Qualcomm", "pineapple", Some(16 * GIB), "android-snapdragon-12gb"),
            ("T820", "UNISOC", "ums9620", Some(8 * GIB), "android-t820-8gb"),
            ("MT6891Z", "MediaTek", "mt6891", Some(8 * GIB), "android-mediatek-8gb"),
            ("Tensor G4", "Google", "zuma", Some(12 * GIB), "android-other-12gb"),
            ("Exynos 2400", "Samsung", "s5e9945", Some(8 * GIB), "android-other-8gb"),
            ("SM8250", "Qualcomm", "kona", None, "android-other"),
        ];
        for (soc, mfg, plat, ram, want) in cases {
            let got = android_usage_target(soc, mfg, plat, ram);
            assert_eq!(got, want, "{soc}/{mfg}/{plat}/{ram:?}");
            assert!(USAGE_TARGETS.contains(&got.as_str()), "{got} missing from USAGE_TARGETS");
        }
    }

    #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
    #[test]
    fn every_model_and_generator_script_match_usage_targets() {
        use crate::device::{Model, H700_BOARDS, RK3326_BOARDS, RK3566_BOARDS};
        let fixed = [
            (Model::MiniV2, "miniv2"),
            (Model::MiniV1, "mini"),
            (Model::Pocket5, "rp5"),
            (Model::PocketClassic, "rp-classic"),
            (Model::Flip2, "flip2"),
            (Model::Pocket6, "rp6"),
            (Model::Nova, "nova"),
            (Model::Odin2, "odin2"),
            (Model::Odin2Mini, "odin2mini"),
            (Model::Odin2Portal, "odin2portal"),
            (Model::RgDsPlus, "rgdsplus"),
            (Model::RgRotate, "rgrotate"),
            (Model::Rg556, "rg556"),
            (Model::RgVitaPro, "rg-vita-pro"),
        ];
        for (m, want) in fixed {
            let got = usage_target_for(Some(m), false, false, false, "");
            assert_eq!(got, want);
            assert!(USAGE_TARGETS.contains(&got.as_str()));
        }
        for b in H700_BOARDS {
            let got = usage_target_for(Some(Model::H700(b)), false, false, false, "");
            assert_eq!(got, b.key);
            assert!(USAGE_TARGETS.contains(&got.as_str()));
        }
        for b in RK3566_BOARDS {
            let got = usage_target_for(Some(Model::Rk3566(b)), false, false, false, "");
            assert_eq!(got, b.key);
            assert!(USAGE_TARGETS.contains(&got.as_str()));
        }
        for b in RK3326_BOARDS {
            let got = usage_target_for(Some(Model::Rk3326(b)), false, false, false, "");
            assert_eq!(got, b.key);
            assert!(USAGE_TARGETS.contains(&got.as_str()));
        }
        #[cfg(feature = "brick")]
        {
            for b in crate::brick_profile::Board::ALL {
                let got = usage_target_for(Some(Model::Brick(b)), false, true, false, "");
                assert_eq!(got, b.key());
                assert!(USAGE_TARGETS.contains(&got.as_str()));
            }
            for b in crate::darkos::BOARDS {
                let got = usage_target_for(Some(Model::H700(b)), false, true, true, "");
                let want = if b.key.starts_with("darkos-generic") { "darkos-other" } else { b.key };
                assert_eq!(got, want);
                assert!(USAGE_TARGETS.contains(&got.as_str()));
            }
        }
        assert_eq!(usage_target_for(None, false, false, false, ""), "rocknix-other");
        assert_eq!(usage_target_for(None, false, true, false, ""), "brick-other");
        assert_eq!(usage_target_for(None, false, true, true, ""), "darkos-other");
        assert_eq!(usage_target_for(Some(Model::MiniV2), true, false, false, "android-sm8250-8gb"), "android-sm8250-8gb");
        assert_eq!(usage_target_for(Some(Model::MiniV2), true, false, false, "bogus"), "android-other");

        // Rust's USAGE_TARGETS and scripts/usage-check-assets.py must stay byte-for-byte in sync.
        let out = std::process::Command::new("python3")
            .args(["-I", "scripts/usage-check-assets.py", "--slugs"])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .expect("run scripts/usage-check-assets.py");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let py_slugs: Vec<String> = String::from_utf8(out.stdout).unwrap().lines().map(String::from).collect();
        let rs_slugs: Vec<String> = USAGE_TARGETS.iter().map(|s| s.to_string()).collect();
        assert_eq!(rs_slugs, py_slugs, "USAGE_TARGETS in src/update_hint.rs must match scripts/usage-check-assets.py");

        // The counter release tag and the file name scheme the kit uploads are the ones devices fetch.
        let out = std::process::Command::new("python3")
            .args(["-I", "scripts/usage-check-assets.py", "--tag"])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .expect("run scripts/usage-check-assets.py --tag");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), USAGE_COUNTER_TAG, "COUNTER_TAG in scripts/usage-check-assets.py");
        let out = std::process::Command::new("python3")
            .args(["-I", "scripts/usage-check-assets.py", "--list", "0.8.2"])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .expect("run scripts/usage-check-assets.py --list");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let py_names: Vec<String> = String::from_utf8(out.stdout).unwrap().lines().map(String::from).collect();
        let rs_names: Vec<String> = USAGE_TARGETS.iter()
            .map(|t| usage_url("0.8.2", t).unwrap().rsplit_once('/').unwrap().1.to_string())
            .collect();
        assert_eq!(rs_names, py_names, "the files the kit publishes must be the ones usage_url fetches");
    }
}
