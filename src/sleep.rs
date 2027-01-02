//! Game-aware sleep, in two stages like NextUI's (docs/SLEEP.md):
//!
//! - **Light sleep** after a while without input (Settings → System → Sleep & power, "Screen off after": Never, 30 s,
//!   1, 2 or 5 min; 2 by default, `sleep_settings`):
//!   the screen goes dark and the game pauses (pocket-core `sleep`, every other emulator SIGSTOP). Any
//!   button wakes it at once and the game goes on where it was. Input of any kind, a game being played
//!   included, keeps it from starting.
//! - **Deep sleep** "Sleep after" into light sleep (Never, 1, 2, 5, 15 min; 2 by default), or at once with the power button or the quick
//!   settings' Sleep (`Sleep::sleep_now`): the game writes the state the next start resumes from
//!   (pocket-core `autosave`, ARMSX2/Dolphin through `standalone`), then the system suspends through
//!   ROCKNIX's normal path (`systemctl suspend`), so its sleep hooks and quirks still run. RetroArch keeps
//!   its game in memory (it has no network command for an auto state without touching a slot).
//! - **Waking** from deep sleep ("instant on", docs/SLEEP.md#waking-timeline-instant-on-2026-10-24): as soon as the system is back
//!   (`DeepSteps::resumed`, noticed on CLOCK_BOOTTIME and `/sys/power/suspend_stats`, not by a nap that sleeps on)
//!   the game continues and the screen comes on, on a thread of its own (`System::screen_on_soon`), as NextUI does.
//!   ROCKNIX's wake hooks run meanwhile; only what has to come after them waits for them: the volume (see below,
//!   set once at once and again after the hooks), pocket-core lowering PipeWire's quantum again (the hook resets
//!   it to 1024), and the backlight once more should a hook have turned it off. A game that was behind the open
//!   pause menu stays paused behind it.
//!
//! **Volume after wake.** ROCKNIX's wake hook (`/usr/lib/systemd/system-sleep/sleep post`) logs
//! "Restoring volume to <audio.volume>%" and runs `amixer -c 0 -M set "$DEVICE_AUDIO_MIXER" <n>%`.
//! The SM8250 quirks never set DEVICE_AUDIO_MIXER, so that amixer call gets an empty control name and
//! does nothing; the real volume lives in PipeWire's sink, which only ROCKNIX's `volume` script (the Vol
//! keys) writes, together with `audio.volume` in system.cfg. After the suspend the sink came back silent
//! until Vol+ ran `volume up`, which writes the sink again. So pocket-ui reads the sink's volume itself
//! before it suspends, writes it to `audio.volume` (through `volume <n>`, so the hook logs the real value),
//! and after the wake writes the sink again (one step off and back, so PipeWire pushes it to the codec
//! even when it thinks nothing changed). Suspends pocket-ui didn't start (logind handling the key when
//! the inhibitor below isn't held) are noticed from the clock and get the same repair with the volume
//! read last (every 15 s while awake).
//!
//! **Power key.** logind suspends on the key by itself (`HandlePowerKey=suspend`), which would skip the
//! save. pocket-ui holds a `handle-power-key` inhibitor (`systemd-inhibit … cat`, released when pocket-ui
//! ends because the pipe closes) and handles the key only while that is held; otherwise logind keeps it.
//! A short press sleeps when the key goes up; held for `powerkey::LONG_PRESS` it asks for the power menu
//! (`take_menu_request`, see `powerkey.rs` for the rules) and the release after that does nothing. Sleep & power can
//! make the short press turn only the screen off with the game going on (`screen_off_now`, docs/SLEEP.md "Screen off
//! with the game running") and the hold sleep at its release.
//!
//! **Switch off after sleeping** (L3, `auto_off`): after the time set in Settings → System → Sleep & power in deep sleep on battery,
//! the RTC alarm wakes the system with the screen dark and the Power off path below runs (`Why::Slept`); on the
//! charger it suspends again. A wake before that time costs one clock read on its way to the screen.
//!
//! **Power off** (`Sleep::power_off`, for the quick settings): the game saves and quits, a resume note is
//! left in the data dir, and the system powers off. The next start of pocket-ui opens that game again
//! (`take_resume`). Note: this Mini V2 boots ROCKNIX from RAM (`fastboot boot` from a computer), so after
//! power off and on it starts Android; the game resumes the next time ROCKNIX is booted.
//!
//! Testing without the real hardware: `POCKETUI_SUSPEND_CMD` / `POCKETUI_POWEROFF_CMD` replace the
//! systemctl calls (a command that blocks for a few seconds counts as a suspend), `POCKETUI_BACKLIGHT`
//! points at a backlight directory, `POCKETUI_POWER_KEY=1` handles the key without the inhibitor,
//! `POCKETUI_SLEEP_MINUTE_SECS` shortens a "minute", and `POCKETUI_NO_AUTOSUSPEND=1` or a file
//! `<data>/no-autosuspend` keeps idle from ever going past light sleep (the power key still suspends; the
//! low-battery guard, `low_battery`, still saves and powers off at 2 % on battery, 5 % on the RG Rotate). `POCKETUI_BATTERY` points the
//! guard at a battery directory too.
//! `POCKETUI_SLEEP_DPMS=1` also switches the panel off through sway (to be tried on the ch13726a).
//! `POCKETUI_RTC_ALARM` replaces the RTC's `wakealarm` (`rtc::for_alarm`: `rtc0`, or `rtc1` on the H700; switch off after sleeping, and the disarm before
//! every power off and restart: `auto_off::disarm_before_power_off`, logged in `shutdown.log`).

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::control::{self, Emergency};
use crate::pad::{Axis, Button, PadEvent};
use crate::powerkey::{Gate, PowerKey, Step};
use crate::sleep_settings::{Hold, ShortPress, Swivel};
use crate::system_ctl::PowerAction;

/// Presses this soon after waking are the wake press itself (or its bounce), not a new request.
const WAKE_GUARD: Duration = Duration::from_millis(500);
/// After the screen wakes, buttons do nothing for this long: the press that woke it is swallowed already, and a
/// second one right after (a pocket, a bag, a double tap) must not start the game Home has selected. On the Mini V2
/// a wake and the start of F-Zero fell into the same second with nobody playing (2026-10-23).
///
/// Reconsidered for instant on (2026-10-24), kept at 600 ms: it counts from the moment the screen is told to come
/// on (`wake_light`), so it never delays the picture, and it only swallows pocket-ui's own buttons (shelf, pause
/// menu). A running game reads the pad itself and gets every press at once (pocket-core only hides the button that
/// woke it until it is let go). A press meant as an answer to what the screen shows comes after a visual choice
/// reaction (about 400-500 ms) plus the thumb's travel; what comes sooner was pressed blind, which is the case this
/// guards against. Shorter would let the pocket press of 2026-10-23 through again.
const WAKE_QUIET: Duration = Duration::from_millis(600);
/// A suspend that hasn't happened this long after asking for it failed.
const SUSPEND_TIMEOUT: Duration = Duration::from_secs(30);
/// A suspend command that blocks this long stands for a suspend (`POCKETUI_SUSPEND_CMD` in tests and the virtual
/// device); `systemctl suspend` returns at once.
const BLOCKING_SUSPEND: Duration = Duration::from_secs(3);
/// How often the deep sleep's worker looks whether the system has slept. The nap is on CLOCK_BOOTTIME, so a suspend
/// ends it the moment the system is back; this only bounds a suspend that `suspend_stats` sees late.
const RESUME_POLL: Duration = Duration::from_millis(50);
/// How often the wait for ROCKNIX's wake hooks looks for `systemd-sleep` (only the volume and the quantum wait for it).
const HOOKS_POLL: Duration = Duration::from_millis(50);
/// How long a power-off waits for a store package being installed or removed (`store::changing`; seconds normally).
const STORE_WAIT: Duration = Duration::from_secs(30);
/// The first wait before a failed suspend is tried again when Sleep after is Never.
const RETRY_FIRST: Duration = Duration::from_secs(120);
/// The longest wait before a failed suspend is tried again (the waits double from Sleep after's minutes).
const RETRY_AT_MOST: Duration = Duration::from_secs(30 * 60);
const CONFIG_FILE: &str = "sleep.json";
/// The RG Rotate's swivel must stay closed this long before it sleeps (Settings › System › Sleep & power › Swivel closed):
/// the hall sensor can flicker while the magnet passes, and a screen swung over and straight back is no wish to sleep.
const SWIVEL_SETTLE: Duration = Duration::from_millis(1000);
/// A swivel sleep held back by something that must not be interrupted (`Sleep::swivel_held`) looks again this often.
const SWIVEL_RETRY: Duration = Duration::from_secs(1);
/// A lid's sleep held back by something that must not be interrupted (`Sleep::lid_held`) looks again this often.
const LID_RETRY: Duration = Duration::from_secs(1);
/// Where the kernel lists the USB device controllers: a test card's USB network to a computer (`usbgadget`) is up while one
/// says `configured`.
const UDC_DIR: &str = "/sys/class/udc";
/// A game this new may still be loading (its pocket-core not yet reading commands): a swivel sleep waits.
const SWIVEL_LAUNCH_HOLD: Duration = Duration::from_secs(10);

impl Config {
    pub fn load(data_dir: &Path) -> Self {
        let saved: Option<Config> = crate::fsutil::read_json_or_backup(&data_dir.join(CONFIG_FILE));
        let mut config = saved.unwrap_or_default();
        if saved.is_none() && crate::device::current().screen_off_only() {
            config.off_after = None;
            // A fresh Brick card: its own default for the power button, as an older file gets (`Stored::short_press_for`).
            #[cfg(feature = "brick")]
            if crate::sleep_settings::brick_choice() {
                config.short_press = crate::sleep_settings::BRICK_POWER_DEFAULT;
            }
        }
        config.for_device(crate::device::current().screen_off_only())
    }

    pub fn save(&self, data_dir: &Path) {
        let _ = crate::fsutil::write_json(&data_dir.join(CONFIG_FILE), self);
    }
}
/// The brightness to come back to, kept outside the process: a pocket-ui that ends while the screen is
/// dark (crash, update, deploy) leaves it here, and the next one turns the screen back on.
const DARK_FILE: &str = "/tmp/pocket-ui.brightness";
const RESUME_FILE: &str = "resume.json";

/// The command for a power action, as the shell runs it: `systemctl` with `PowerAction::argv`.
fn default_command(action: PowerAction) -> String {
    format!("systemctl {}", action.argv().join(" "))
}

/// Who asked for a suspend. The power key and a clamshell's lid closing are a person's own act: they sleep however a
/// logind sleep inhibitor says, as logind itself does for the lid (`LidSwitchIgnoreInhibited=yes`, its default). A lid
/// closed into a bag that stayed in light sleep behind an inhibitor ran the battery down with the screen dark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SuspendOrigin {
    PowerKey,
    Lid,
    /// Sleep after ran out on a dark screen: nobody is there, so a suspend that fails never lights the screen.
    Idle,
    Other,
}

/// Tells `baseos-suspend` that a closed lid asked for this sleep: one that is open again by then ends it, whenever it opened.
const LID_SLEEP: &str = "POCKETUI_LID_SLEEP";

fn suspend_command(command: &str, origin: SuspendOrigin) -> String {
    if matches!(origin, SuspendOrigin::Idle | SuspendOrigin::Other) && command == default_command(PowerAction::Sleep) {
        // systemctl's default `auto` skips inhibitor checks without a TTY, including our root system service.
        format!("{command} --check-inhibitors=yes")
    } else {
        command.into()
    }
}

/// A late logind request can enter suspend even after our worker timed out.
/// The UI owns this guard for its entire run, including time outside our own suspends.
pub struct SuspendSession(Arc<Mutex<Option<H700Suspend>>>);

impl SuspendSession {
    pub fn start() -> Option<Self> {
        if !cfg!(target_os = "linux") || crate::device::android_profile() || std::env::var_os("POCKETUI_MOCK").is_some() {
            return None;
        }
        Self::for_model_on(
            crate::device::current().model, Path::new("/sys/power"),
            std::env::var("POCKETUI_H700_SUSPEND_MODE").ok().as_deref(),
            crate::device::baseos_host(),
        )
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn for_model(model: Option<crate::device::Model>, power: &Path, mode: Option<&str>) -> Option<Self> {
        Self::for_model_on(model, power, mode, false)
    }

    fn for_model_on(model: Option<crate::device::Model>, power: &Path, mode: Option<&str>, baseos: bool) -> Option<Self> {
        // Some Rockchip ports reuse the H700 variant but have their own board table.
        let crate::device::Model::H700(board) = model? else { return None };
        if !crate::device::H700_BOARDS.contains(board) {
            return None;
        }
        let mode = match mode {
            Some("inherit") => "inherit",
            Some("deep") => "deep",
            Some("s2idle") => "s2idle",
            // BaseOS keeps stock 4.9.170 ARISC mem deep sleep (~0.3%/h); never force ROCKNIX's s2idle fallback.
            _ if baseos => "inherit",
            _ => "s2idle",
        };
        let mut settings = H700Suspend {
            mode,
            mem: SuspendControl::new(power.join("mem_sleep")),
            pm: SuspendControl::new(power.join("pm_async")),
        };
        let mut line = format!("sleep: H700 session mode={mode}");
        settings.apply(&mut line);
        println!("{line}");
        Some(Self(Arc::new(Mutex::new(Some(settings)))))
    }

    pub fn attach(&self, sleep: &mut Sleep) {
        sleep.sys.h700_suspend = Some(self.0.clone());
    }
}

impl Drop for SuspendSession {
    fn drop(&mut self) {
        // process::exit skips destructors. The UI drops the owner explicitly on
        // a clean exit, even if a worker still holds a copy of the handle.
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(settings) = state.take() {
            settings.pm.restore();
            settings.mem.restore();
        }
    }
}

#[derive(Debug)]
struct H700Suspend {
    mode: &'static str,
    mem: SuspendControl,
    pm: SuspendControl,
}

impl H700Suspend {
    fn apply(&mut self, handoff: &mut String) {
        self.select_mem_sleep(handoff);
        match std::fs::read_to_string(&self.pm.path) {
            Ok(value) if matches!(value.trim(), "0" | "1") => {
                let active = value.trim();
                handoff.push_str(&format!(" pm_async={active}"));
                if self.mode != "inherit" {
                    self.pm.select(active, "0", handoff);
                }
            }
            Ok(_) => handoff.push_str(" pm_async=unknown"),
            Err(e) => handoff.push_str(&format!(" pm_async=unavailable ({e})")),
        }
    }

    fn select_mem_sleep(&mut self, handoff: &mut String) {
        let modes = match std::fs::read_to_string(&self.mem.path) {
            Ok(modes) => modes,
            Err(e) => {
                handoff.push_str(&format!(" mem_sleep=unavailable ({e})"));
                return;
            }
        };
        let mut selected = modes.split_whitespace()
            .filter_map(|s| s.strip_prefix('[')?.strip_suffix(']'));
        let (Some(active @ ("s2idle" | "shallow" | "deep")), None) = (selected.next(), selected.next()) else {
            handoff.push_str(" mem_sleep=unknown");
            return;
        };
        handoff.push_str(&format!(" mem_sleep={active}"));
        if self.mode == "inherit" {
            return;
        }
        if active == self.mode || modes.split_whitespace().any(|s| s == self.mode) {
            self.mem.select(active, self.mode, handoff);
        } else {
            handoff.push_str(&format!(" ({} unavailable)", self.mode));
        }
    }
}

#[derive(Debug)]
struct SuspendControl {
    path: PathBuf,
    original: Option<String>,
    changed: bool,
}

impl SuspendControl {
    fn new(path: PathBuf) -> Self {
        Self { path, original: None, changed: false }
    }

    fn select(&mut self, active: &str, target: &str, handoff: &mut String) {
        // Preserve the initial selection even if a later hook changes it.
        self.original.get_or_insert_with(|| active.to_owned());
        if active == target {
            return;
        }
        match std::fs::write(&self.path, target) {
            Ok(()) => {
                self.changed = true;
                handoff.push_str(&format!("->{target}"));
            }
            Err(e) => handoff.push_str(&format!(" (cannot set {target}: {e})")),
        }
    }

    fn restore(self) {
        if let Some(original) = self.original.filter(|_| self.changed) {
            if let Err(e) = std::fs::write(&self.path, &original) {
                eprintln!("sleep: cannot restore {} to {original}: {e}", self.path.display());
            }
        }
    }
}

/// How long the suspend command may run before it counts as hung. `systemctl suspend` returns at once and a test
/// command blocks for seconds; the time the device sleeps doesn't count (a monotonic clock). A logind stuck behind
/// a hung bus would otherwise hold the deep-sleep worker, and with it every later sleep, for good.
const SUSPEND_CMD_LIMIT: Duration = Duration::from_secs(60);
/// How long the recovery after a suspend command that failed may take (`System::recover_cmd`): the screen comes first, then it
/// waits up to 3 s for the suspend before to be gone, the rest is the lights and the sound.
const RECOVER_LIMIT: Duration = Duration::from_secs(10);
/// How long the screen bridge gets to finish its frame before a suspend (`BridgeQuiet`): longer than any frame or shader compile,
/// as a bridge that doesn't answer costs the sleep.
const BRIDGE_LIMIT: Duration = Duration::from_secs(3);
/// How long it gets to answer after the suspend: the wake waits for it.
const BRIDGE_BACK_LIMIT: Duration = Duration::from_secs(1);
/// `baseos-suspend`'s exit code for "the lid opened on the way down": nothing slept, and it switched everything on again itself.
const LID_REOPENED: i32 = 90;
/// How long a line of the way into sleep may take to reach the card (`DeepSteps::trail`) before the sleep goes on.
const TRAIL_LIMIT: Duration = Duration::from_secs(3);

/// How the suspend command ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ran {
    Ok,
    /// Our own suspend script (the one with a recovery): the lid opened before the system slept ([`LID_REOPENED`]).
    LidReopened,
    Failed,
    /// Stopped (SIGKILL, with everything it started) after its time limit, wherever it was.
    Stopped,
}

/// Runs the suspend command. One that ended without success may have switched the screen, the lights and the radios off already and
/// never got to switch them on again, stopped by us or by anyone else (the kernel out of memory): `recover` brings them back, or
/// does nothing where nothing is missing. Until then nothing here writes to a log: on BaseOS ours is on the card, and a card that
/// hangs is one reason a suspend fails.
fn run_suspend(command: &str, lid: bool, limit: Duration, recover: Option<&str>) -> Ran {
    let (mut ran, mut said) = run_suspend_within(command, lid, limit);
    match recover {
        None if ran == Ran::LidReopened => ran = Ran::Failed,
        Some(recover) if matches!(ran, Ran::Failed | Ran::Stopped) => {
            let ended = crate::proc::run_with_timeout(Command::new("sh").arg("-c").arg(recover).env("LC_ALL", "C"), RECOVER_LIMIT);
            match ended {
                Ok(o) if o.status.success() => said.push("sleep: the screen, lights and radios of the suspend that failed are on".into()),
                Ok(o) => said.push(format!("sleep: the recovery after the suspend that failed ended with {}: {}", o.status, String::from_utf8_lossy(&o.stderr).trim())),
                Err(e) => said.push(format!("sleep: the recovery after the suspend that failed: {e}")),
            }
        }
        _ => {}
    }
    if ran == Ran::Ok {
        said.iter().for_each(|l| println!("{l}"));
    } else {
        say_beside(said);
    }
    ran
}

/// Log lines about a suspend that failed, on a thread of their own: the wake doesn't wait for them.
fn say_beside(lines: Vec<String>) {
    let _ = std::thread::Builder::new().name("sleep-log".into()).spawn(move || lines.iter().for_each(|l| eprintln!("{l}")));
}

/// How it ended, and what there is to say about it.
fn run_suspend_within(command: &str, lid: bool, limit: Duration) -> (Ran, Vec<String>) {
    let mut sh = Command::new("sh");
    sh.arg("-c").arg(command).env("LC_ALL", "C").env_remove(LID_SLEEP);
    if lid {
        sh.env(LID_SLEEP, "1");
    }
    match crate::proc::run_with_timeout(&mut sh, limit) {
        Ok(output) => {
            let error = String::from_utf8_lossy(&output.stderr);
            let mut said: Vec<String> = String::from_utf8_lossy(&output.stdout).lines().chain(error.lines()).map(String::from).collect();
            if !output.status.success() && error.to_ascii_lowercase().contains("inhibit") {
                said.push("sleep: suspend blocked by a logind sleep inhibitor".into());
            }
            let ran = match output.status.code() {
                Some(0) => Ran::Ok,
                Some(LID_REOPENED) => Ran::LidReopened,
                _ => Ran::Failed,
            };
            (ran, said)
        }
        Err(error) if error.kind() == std::io::ErrorKind::TimedOut => {
            (Ran::Stopped, vec![format!("sleep: suspend command gave no answer in {limit:?}; stopped it, staying awake")])
        }
        Err(error) => (Ran::Failed, vec![format!("sleep: couldn't run suspend: {error}")]),
    }
}

/// How long a `no-autosuspend` marker counts after it was last touched. Agents' tools `touch` it at the start of every
/// session; one that was forgotten (06.12.2026: the RG35XX Plus since 10.11., the Mini V2 for 8 days, each in light sleep
/// at 260 to 420 mA until empty) stops holding idle deep sleep off a day later.
pub const MARKER_FRESH: Duration = Duration::from_secs(24 * 3600);
/// While light sleep goes no further only because such a marker counts, how often the timers look again, so a marker that
/// stops counting while the screen is already dark leads on to the suspend without anyone pressing a button.
pub const MARKER_RECHECK: Duration = Duration::from_secs(15 * 60);
/// While a dark screen goes no further only because something is under way (`Ctx::busy`) or, on the TrimUI card, because it is
/// on the charger or downloading (`card_hold`), how often the timers look again: the end of it need not send an event.
const HOLD_RECHECK: Duration = Duration::from_secs(60);

/// Whether a marker last touched at `modified` still counts at `now`. An age that can't be known counts: a clock that
/// isn't set yet (before `play_log::CLOCK_SET`, no battery-backed clock), a marker dated before that (made while the clock
/// wasn't set: it keeps counting until it is touched again or removed), or one dated in the future (until the clock
/// passes it). A file system without modification times keeps the old rule: there means on.
fn marker_fresh(modified: std::time::SystemTime, now: std::time::SystemTime) -> bool {
    let secs = |t: std::time::SystemTime| t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    if secs(now) < crate::play_log::CLOCK_SET || secs(modified) < crate::play_log::CLOCK_SET {
        return true;
    }
    now.duration_since(modified).map_or(true, |age| age <= MARKER_FRESH)
}

/// The marker file at `path`, if it is there and still counts (`marker_fresh`). A stale one is said once per run.
fn marker_counts(path: &Path, now: std::time::SystemTime) -> bool {
    let Ok(meta) = std::fs::metadata(path) else { return false };
    let Ok(modified) = meta.modified() else { return true };
    if marker_fresh(modified, now) {
        return true;
    }
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Ordering::Relaxed) {
        let hours = now.duration_since(modified).map_or(0, |d| d.as_secs() / 3600);
        println!("sleep: {} was last touched {hours} h ago (more than 24 h): it no longer holds idle sleep off", path.display());
    }
    false
}

/// The sooner of two optional deadlines.
fn earliest(a: Option<Instant>, b: Option<Instant>) -> Option<Instant> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

fn no_autosuspend(data_dir: &Path, default_dir: &Path) -> bool {
    no_autosuspend_at(data_dir, default_dir, std::time::SystemTime::now())
}

fn no_autosuspend_at(data_dir: &Path, default_dir: &Path, now: std::time::SystemTime) -> bool {
    marker_counts(&data_dir.join("no-autosuspend"), now) || marker_counts(&default_dir.join("no-autosuspend"), now)
}

/// Whether a persistent `no-autosuspend` marker file disables idle deep sleep on a handheld that would otherwise
/// suspend (`!screen_only && !nextui_owned`; `screen_only`: `Sleep::never_suspends`, so not the TrimUI card, which sleeps
/// from idle). Screen-off-only handhelds and env-only test runs (`POCKETUI_NO_AUTOSUSPEND`) stay quiet. Only a marker
/// touched in the last day counts (`MARKER_FRESH`).
fn autosuspend_marker_at(screen_only: bool, nextui_owned: bool, data_dir: &Path, default_dir: &Path) -> bool {
    !screen_only && !nextui_owned && no_autosuspend(data_dir, default_dir)
}

/// What the screen says while the device shuts down for `action` (after the game was saved).
fn shutdown_text(action: PowerAction) -> &'static str {
    match action {
        PowerAction::Reboot => "Restarting\u{2026}",
        PowerAction::RebootBootloader => "Restarting to the boot menu\u{2026}",
        PowerAction::RestartUi => "Restarting pocket-ui\u{2026}",
        PowerAction::PowerOff | PowerAction::Sleep => "Switching off\u{2026}",
    }
}

fn minute() -> Duration {
    Duration::from_secs(std::env::var("POCKETUI_SLEEP_MINUTE_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(60))
}

/// Settings → System → Sleep & power (`sleep_settings`), kept in `<data>/sleep.json`.
pub use crate::sleep_settings::Config;

/// A time of the settings as the timers count it: `POCKETUI_SLEEP_MINUTE_SECS` shortens every minute alike.
fn scaled_secs(secs: u32) -> Duration {
    minute() * secs / 60
}

/// The running game, as far as sleeping and powering off need to know it.
#[derive(Clone, Debug)]
pub struct Game {
    pub system: String,
    pub name: String,
    pub path: PathBuf,
    pub kind: GameKind,
    /// Process group of the game (pocket-ui starts each game in its own).
    pub pgid: Option<i32>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum GameKind {
    /// pocket-core, with the auto-resume state it writes on `autosave` (its receipt confirms it, `exit_receipt`; the path
    /// names the game's moment in the log and the tests).
    PocketCore {
        #[cfg_attr(not(test), allow(dead_code))]
        auto_state: PathBuf,
    },
    RetroArch,
    /// ARMSX2, Dolphin or Azahar with Save/Load support (`standalone`).
    Standalone,
    Other,
}

impl Game {
    pub fn new(system: &str, name: &str, path: &Path, emulator: &str, pgid: Option<i32>) -> Game {
        Self::with_core(system,name,path,emulator,"",pgid)
    }

    pub fn with_core(system: &str, name: &str, path: &Path, emulator: &str, core: &str, pgid: Option<i32>) -> Game {
        let kind = match emulator {
            "pocket-core" => {
                // The file's own moments (`slots::base_at`); a name that is no text keeps the old "game".
                let base = match path.file_stem().and_then(|s| s.to_str()) {
                    Some(_) => crate::slots::base_for_core_at(system, path, core),
                    None => crate::slots::base_for_core(system, "game", core),
                };
                GameKind::PocketCore {
                    auto_state: crate::slots::auto_path(&base),
                }
            }
            "retroarch" => GameKind::RetroArch,
            _ if crate::standalone::active() => GameKind::Standalone,
            _ => GameKind::Other,
        };
        Game {
            system: system.into(),
            name: name.into(),
            path: path.into(),
            kind,
            pgid,
        }
    }

    /// Stops the game where it is (light sleep).
    fn pause(&self) {
        match self.kind {
            GameKind::PocketCore { .. } => {
                #[cfg(feature = "brick")]
                pause_core_for_screen_off(self.pgid, || control::pocket_core("sleep"));
                #[cfg(not(feature = "brick"))]
                control::pocket_core("sleep");
            }
            _ => {
                if let Some(g) = self.pgid {
                    control::pause_game(g);
                }
            }
        }
    }

    /// Lets it go on. `stopped`: the processes were stopped by us (not by the open pause menu).
    fn resume(&self, stopped: bool) {
        match self.kind {
            GameKind::PocketCore { .. } => {
                control::pocket_core("wake");
            }
            _ => {
                if let (true, Some(g)) = (stopped, self.pgid) {
                    control::resume_game(g);
                }
            }
        }
    }

    /// Writes the state the next start resumes from, before a suspend. Blocks for up to ~12 s. `receipt`: where pocket-core
    /// confirms it (`exit_receipt::autosave_file`).
    fn save_for_sleep(&self, stopped: bool, receipt: &Path) -> bool {
        match &self.kind {
            GameKind::PocketCore { .. } => {
                let Some(g) = self.pgid else { return false };
                // Only this save's receipt confirms it, not one of before, nor a late answer to a request before (its token).
                crate::exit_receipt::clear(receipt);
                let token = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64 | 1);
                if !control::pocket_core(&format!("autosave {token}")) {
                    return false;
                }
                // Slot saves still on their way go first (`state_writer::PENDING_MARK`): a 10 s PSP
                // save on a slow card must not use up the 10 s for the Auto state. Bounded: at most a minute for them.
                let end = std::time::Instant::now() + Duration::from_secs(60);
                while crate::state_writer::any_pending() && std::time::Instant::now() < end {
                    std::thread::sleep(Duration::from_millis(150));
                }
                // pocket-core's receipt (`exit_receipt`): the moment written and read back from the card, its folder synced.
                // A new file time alone confirmed a moment whose folder sync had failed.
                autosave_confirmed(receipt, g, token, Duration::from_secs(10))
            }
            GameKind::Standalone => {
                // The emulator answers PINE and its hotkeys only while running; it is stopped again after.
                let Some(g) = self.pgid else { return false };
                control::resume_game(g);
                let ok = crate::standalone::save_resume_state();
                if stopped {
                    control::pause_game(g);
                }
                ok
            }
            // RetroArch has no network command for its auto state that leaves the save slots alone.
            GameKind::RetroArch | GameKind::Other => false,
        }
    }

    /// Saves and ends the game before power off; waits until its processes are gone (up to `wait`, ~25 s, longer while
    /// it writes, `quit::power_off_waits`), or until pocket-core says it kept the game because its save failed. How it
    /// ended (`QuitEnd`): a pocket-core game counts as saved only with its receipt (`exit_receipt`); the other emulators
    /// have none, ending is all they say.
    ///
    /// `force`: why it can't be left to the game (`Emergency`). Without one pocket-core is asked, twice at most, and gets no
    /// signal unless its save is proven. With one it gets one try at the save and, when nobody hears the order, SIGTERM.
    /// `saved` (for `low_battery::EmptyNote`) only when the save of the moment is confirmed: pocket-core's receipt, a
    /// standalone emulator's resume state; RetroArch and other programs give no word.
    fn quit_for_power_off(&self, wait: Duration, force: Option<Emergency>, sys: &System) -> PowerOffQuit {
        let Some(g) = self.pgid else { return PowerOffQuit { end: QuitEnd::Saved, saved: false } };
        if matches!(self.kind, GameKind::PocketCore { .. }) {
            return quit_core_for_power_off(g, wait, force, sys);
        }
        control::resume_game(g);
        let mut saved = false;
        match self.kind {
            GameKind::Standalone => {
                saved = crate::standalone::save_resume_state();
                control::terminate_emulator(g, false);
            }
            GameKind::RetroArch => {
                control::quit_retroarch();
            }
            GameKind::PocketCore { .. } | GameKind::Other => {
                control::terminate_emulator(g, false);
            }
        }
        let since = Instant::now();
        while crate::quit::power_off_waits_for(wait, since.elapsed(), group_there(g), crate::fast_switch::saving_now(g)) {
            std::thread::sleep(Duration::from_millis(200));
        }
        if !group_there(g) {
            return PowerOffQuit { end: QuitEnd::Saved, saved };
        }
        if force != Some(Emergency::OffAnyway) {
            return PowerOffQuit { end: QuitEnd::Running, saved };
        }
        eprintln!("sleep: the game is still there after Quit; stopped, as the player chose");
        control::terminate_emulator(g, true);
        wait_gone(g);
        PowerOffQuit { end: QuitEnd::Ended(None), saved }
    }
}

fn group_there(g: i32) -> bool {
    // SAFETY: kill(2) with signal 0 only checks that the process group exists.
    unsafe { libc::kill(-g, 0) == 0 }
}

/// After a SIGKILL.
fn wait_gone(g: i32) {
    let end = Instant::now() + crate::quit::KILL_AFTER;
    while group_there(g) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// [`Game::quit_for_power_off`] for a pocket-core game.
fn quit_core_for_power_off(g: i32, wait: Duration, force: Option<Emergency>, sys: &System) -> PowerOffQuit {
    use crate::control::{Consent, ForcedEnd};
    use crate::exit_receipt::{read_exit, ReceiptFor, Verdict};
    use crate::quit::Signal;
    let end = |end: QuitEnd| PowerOffQuit { end, saved: end == QuitEnd::Saved };
    // Gone already, and nothing it said was an answer to this power off.
    let Some(group) = crate::fast_switch::PocketCoreGroup::of(g) else { return end(QuitEnd::Ended(None)) };
    let token = crate::exit_receipt::new_token();
    let kind = if force.is_some() { crate::core_command::Quit::Forced } else { crate::core_command::Quit::Confirm };
    let ask = || control::pocket_core_at(&sys.core_pipe, &crate::core_command::Order::line(kind, token));
    crate::exit_receipt::clear(&sys.receipt);
    control::resume_game(g);
    let mut heard = ask();
    let forced = force.map(|why| Consent::Forced(ForcedEnd::because(&group, why)));
    if let (false, Some(forced)) = (heard, &forced) {
        // The same single try at the save as the order's (`on_sigterm`).
        eprintln!("sleep: pocket-core's command FIFO took no quit; sending SIGTERM");
        heard = control::terminate_game(&group, forced, Signal::Term);
    }
    let mut since = Instant::now();
    let mut limit = if heard { wait } else { Duration::ZERO };
    let mut asked_again = force.is_some();
    loop {
        while crate::quit::power_off_waits_for(limit, since.elapsed(), group_there(g), crate::fast_switch::saving_now(g)) {
            // It keeps the game, its save isn't on the card: no use waiting for it to end.
            if let Some(r) = read_exit(&sys.receipt, g, token).filter(|r| r.alive && force.is_none()) {
                return end(QuitEnd::Kept { trouble: r.trouble(), frozen: r.verdict == Verdict::Frozen });
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        // No answer: the same question once more. A game that has its answer ready gives it again.
        if !group_there(g) || std::mem::replace(&mut asked_again, true) || ReceiptFor::read(&sys.receipt, &group, token).is_some() {
            break;
        }
        ask();
        (since, limit) = (Instant::now(), crate::quit::ANSWER_WAIT);
    }
    let answer = read_exit(&sys.receipt, g, token);
    if group_there(g) {
        // All of it is on the card and only the teardown hangs: that needs no question.
        if let Some(proof) = ReceiptFor::read(&sys.receipt, &group, token) {
            control::terminate_game(&group, &Consent::Saved(proof), Signal::Kill);
            wait_gone(g);
            return end(QuitEnd::Saved);
        }
        let Some(forced) = forced.filter(|_| force == Some(Emergency::OffAnyway)) else { return end(QuitEnd::Running) };
        eprintln!("sleep: the game is still there after Quit; stopped, as the player chose");
        control::terminate_game(&group, &forced, Signal::Kill);
        wait_gone(g);
    }
    match answer {
        Some(r) if r.saved() => end(QuitEnd::Saved),
        // Nothing had been played: nothing to lose, and no moment that was saved either.
        Some(r) if r.verdict == Verdict::Unplayed => PowerOffQuit { end: QuitEnd::Saved, saved: false },
        Some(r) => end(QuitEnd::Ended(r.trouble())),
        // Killed or crashed in the middle of its save: nothing confirms it.
        None => end(QuitEnd::Ended(None)),
    }
}

/// Waits up to `limit` for pocket-core's receipt of its sleep save (`exit_receipt::autosave_file`): true when it says the
/// moment is on the card; false when it says it isn't, or none comes.
fn autosave_confirmed(receipt: &Path, pgid: i32, token: u64, limit: Duration) -> bool {
    let end = Instant::now() + limit;
    loop {
        if let Some(r) = crate::exit_receipt::read_answer(receipt, pgid, token) {
            return r.saved();
        }
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

/// How a game ended when a power off asked it to quit (`Game::quit_for_power_off`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QuitEnd {
    /// Gone, its exit save confirmed (pocket-core's receipt), or gone (an emulator without receipts).
    Saved,
    /// Gone without a confirmed save: its receipt says the save failed (why, if the player can act on it), or there is
    /// none (killed or crashed mid-save).
    Ended(Option<crate::save_trouble::Trouble>),
    /// Still there, paused: pocket-core kept the game after `quit confirm` because its save isn't on the card (`frozen`:
    /// the game looked frozen and its moment wasn't written, `freeze_guard`).
    Kept { trouble: Option<crate::save_trouble::Trouble>, frozen: bool },
    /// Still there after the wait: it didn't quit.
    Running,
}

/// A power off the player asked for that didn't happen because the game's progress isn't confirmed on the card
/// (`Sleep::take_power_refusal`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Refusal {
    /// The game is still there (kept by pocket-core after its save failed, or it didn't quit): the pause menu asks, Keep
    /// playing or go on anyway (`Sleep::shut_down_anyway`). `hung`: it didn't answer; `trouble`: why the save failed;
    /// `frozen`: the game looked frozen, so its moment wasn't written (`freeze_guard`).
    Ask { action: PowerAction, hung: bool, trouble: Option<crate::save_trouble::Trouble>, frozen: bool },
    /// The game ended without a confirmed save: the shelf says so, and the next power off goes on.
    Ended { action: PowerAction },
}

/// The pause menu's question after a refused power off (`Refusal::Ask`): its heading, and its rows with what each means.
pub const SAVE_FAILED_OFF: &str = "Couldn't save. Switch off?";
pub const SAVE_FAILED_RESTART: &str = "Couldn't save. Restart?";
pub const NOT_QUIT_OFF: &str = "Game didn't quit. Switch off?";
pub const NOT_QUIT_RESTART: &str = "Game didn't quit. Restart?";
pub const SWITCH_OFF_ANYWAY: &str = "Switch off anyway";
pub const RESTART_ANYWAY: &str = "Restart anyway";
use crate::save_trouble::KEEP_PLAYING_NOTE;
/// What the answer that goes on risks, in its own action's words ("Couldn't save. Switch off?"
/// said "Quitting now…", the Quit question's line, and the hung and frozen cases "Going on now…", which read like Keep
/// playing): switching off, then restarting.
pub const UNCONFIRMED_RISK_OFF: &str = "The save couldn't be confirmed on the SD card. Switching off now can lose progress since your last good save (that save stays safe).";
pub const UNCONFIRMED_RISK_RESTART: &str = "The save couldn't be confirmed on the SD card. Restarting now can lose progress since your last good save (that save stays safe).";
pub const NOT_QUIT_RISK_OFF: &str = "The game doesn't answer. Switching off now ends it and can lose progress since your last good save.";
pub const NOT_QUIT_RISK_RESTART: &str = "The game doesn't answer. Restarting now ends it and can lose progress since your last good save.";
pub const FROZEN_RISK_OFF: &str = "The game looked frozen, so this moment wasn't saved. Switching off now keeps your last good save.";
pub const FROZEN_RISK_RESTART: &str = "The game looked frozen, so this moment wasn't saved. Restarting now keeps your last good save.";
pub const FULL_RISK_OFF: &str = "SD card is full. Switching off now loses progress since your last good save (that save stays safe). Free some space first if you can.";
pub const FULL_RISK_RESTART: &str = "SD card is full. Restarting now loses progress since your last good save (that save stays safe). Free some space first if you can.";
pub const UNWRITABLE_RISK_OFF: &str = "SD card can't be written to. Switching off now loses progress since your last good save (that save stays safe).";
pub const UNWRITABLE_RISK_RESTART: &str = "SD card can't be written to. Restarting now loses progress since your last good save (that save stays safe).";
/// The shelf's notice when the game ended without a confirmed save (`Refusal::Ended`).
pub const STAYED_ON: &str = "Stayed on: the game closed without a confirmed save. Switch off again to go on.";
pub const DID_NOT_RESTART: &str = "Didn't restart: the game closed without a confirmed save. Restart again to go on.";

impl Refusal {
    pub fn action(self) -> PowerAction {
        match self {
            Refusal::Ask { action, .. } | Refusal::Ended { action } => action,
        }
    }

    fn switches_off(self) -> bool {
        self.action() == PowerAction::PowerOff
    }

    /// The question's heading (`Ask`).
    pub fn heading(self) -> &'static str {
        match (self, self.switches_off()) {
            (Refusal::Ask { hung: true, .. }, true) => NOT_QUIT_OFF,
            (Refusal::Ask { hung: true, .. }, false) => NOT_QUIT_RESTART,
            (_, true) => SAVE_FAILED_OFF,
            (_, false) => SAVE_FAILED_RESTART,
        }
    }

    /// The question's rows, Keep playing first (B and A on it leave everything as it is), each with what it means.
    pub fn rows(self) -> [(&'static str, &'static str); 2] {
        use crate::save_trouble::Trouble;
        let off = self.switches_off();
        let pick = |when_off, when_restart| if off { when_off } else { when_restart };
        let risk = match self {
            Refusal::Ask { hung: true, .. } => pick(NOT_QUIT_RISK_OFF, NOT_QUIT_RISK_RESTART),
            Refusal::Ask { frozen: true, .. } => pick(FROZEN_RISK_OFF, FROZEN_RISK_RESTART),
            Refusal::Ask { trouble: Some(Trouble::Full), .. } => pick(FULL_RISK_OFF, FULL_RISK_RESTART),
            Refusal::Ask { trouble: Some(Trouble::Unwritable), .. } => pick(UNWRITABLE_RISK_OFF, UNWRITABLE_RISK_RESTART),
            // An unreadable save says what it is whatever the action (it names no action).
            Refusal::Ask { trouble: Some(t), .. } => t.risk(),
            _ => pick(UNCONFIRMED_RISK_OFF, UNCONFIRMED_RISK_RESTART),
        };
        let anyway = if off { SWITCH_OFF_ANYWAY } else { RESTART_ANYWAY };
        [(crate::save_trouble::KEEP_PLAYING, KEEP_PLAYING_NOTE), (anyway, risk)]
    }

    /// The shelf's notice (`Ended`).
    pub fn notice(self) -> &'static str {
        if self.switches_off() { STAYED_ON } else { DID_NOT_RESTART }
    }
}

/// What a requested power off does about how its game ended: None to go on.
fn refusal_for(end: QuitEnd, why: Why, action: PowerAction, anyway: bool) -> Option<Refusal> {
    if anyway || !keeps_game_on_failed_quit(why) {
        return None;
    }
    match end {
        QuitEnd::Saved => None,
        QuitEnd::Ended(_) => Some(Refusal::Ended { action }),
        QuitEnd::Kept { trouble, frozen } => Some(Refusal::Ask { action, hung: false, trouble, frozen }),
        QuitEnd::Running => Some(Refusal::Ask { action, hung: true, trouble: None, frozen: false }),
    }
}

/// What [`Game::quit_for_power_off`] saw: how the game ended, and whether its save of the moment is confirmed.
struct PowerOffQuit {
    end: QuitEnd,
    saved: bool,
}

#[cfg(feature = "brick")]
const SCREEN_OFF_PAUSE_WAIT: Duration = Duration::from_millis(150);

#[cfg(feature = "brick")]
fn pause_core_for_screen_off(pgid: Option<i32>, send: impl FnOnce() -> bool) {
    let before = pgid.map(|g| (g, crate::fast_switch::pauses(g)));
    if send() {
        if let Some((g, n)) = before {
            if !crate::fast_switch::wait_paused(g, n, SCREEN_OFF_PAUSE_WAIT) {
                eprintln!("sleep: PCM close acknowledgement timed out; screen still turns off");
            }
        }
    }
}

#[cfg(feature = "brick")]
fn pause_and_blank(pause: impl FnOnce(), blank: impl FnOnce() -> Option<u32>) -> Option<u32> {
    pause();
    blank()
}

/// Written before deep sleep and power off: the game the next start of pocket-ui opens again, in case
/// the battery runs out while asleep or the device was switched off from the quick settings.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
pub struct Resume {
    pub system: String,
    pub name: String,
    pub path: PathBuf,
}

fn write_resume(data_dir: &Path, game: &Game) {
    let r = Resume {
        system: game.system.clone(),
        name: game.name.clone(),
        path: game.path.clone(),
    };
    if let Ok(json) = serde_json::to_vec_pretty(&r) {
        let _ = crate::fsutil::write_atomic(&data_dir.join(RESUME_FILE), &json);
    }
}

fn clear_resume(data_dir: &Path) {
    let _ = std::fs::remove_file(data_dir.join(RESUME_FILE));
}

/// The game to open right away at start, if pocket-ui was last ended by power off or by an empty battery
/// while asleep. Read once: the note is removed.
pub fn take_resume(data_dir: &Path) -> Option<Resume> {
    let path = data_dir.join(RESUME_FILE);
    let r: Resume = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    let _ = std::fs::remove_file(&path);
    r.path.exists().then_some(r)
}

/// Where sleep stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    Awake,
    /// Screen off, game paused.
    Light,
    /// Saving, suspended, or coming back (a worker thread is on it).
    Deep,
    PoweringOff,
}

/// What the app is doing, as far as sleep cares.
#[derive(Clone, Copy, Default)]
pub struct Ctx {
    /// The pause menu is open: the game is paused already and stays so after waking.
    pub menu_open: bool,
    /// Something must not be interrupted (a game quitting, an update installing): no idle sleep.
    pub busy: bool,
    /// The power menu is open: a power press steps through it (`powerkey::MenuKey`) instead of sleeping or opening it.
    pub power_menu: bool,
    /// The first-start setup (or its Add games steps) is open: the RG Rotate's swivel doesn't put it to sleep.
    pub setup: bool,
    /// The pause menu stopped the game's processes (SIGSTOP: not pocket-core, which pauses itself, nor RetroArch, which
    /// pauses when it loses the focus): a refused power off stops them again.
    pub menu_froze: bool,
    /// Pocket TV screensaver is active and within its capped wake budget (`pocket_tv::PocketTv::active_and_within_budget`).
    /// Holds off only the idle screen-off timer (`Due::Light`) without resetting `last_input` and without ever blocking
    /// the power key, clamshell lid, swivel, or low/critical battery alerts.
    pub screensaver_hold: bool,
    /// A film of Pocket Media plays, or buffers for a moment: no idle sleep, and the time without input begins anew after it.
    pub media_hold: bool,
    /// Music of Pocket Media is there, and whether it plays: with the time without input up, only the screen goes off.
    pub music: Option<bool>,
    /// A film or music of Pocket Media is there, playing or paused.
    pub media: bool,
}

#[cfg(test)]
thread_local! {
    /// Why [`media_quiet`] was called on this thread.
    static HUSHED: std::cell::RefCell<Vec<&'static str>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Pocket Media is silent at once. Its place gets to the card meanwhile ([`media_saved`]).
fn media_quiet(why: &'static str) {
    #[cfg(test)]
    HUSHED.with(|hushed| hushed.borrow_mut().push(why));
    #[cfg(target_os = "linux")]
    crate::pocket_media_host::quiet::now(why);
    #[cfg(not(target_os = "linux"))]
    let _ = why;
}

/// Waits a moment at most until the place in a film or in music is on the card.
fn media_saved() {
    #[cfg(target_os = "linux")]
    if !crate::pocket_media_host::quiet::saved() {
        eprintln!("sleep: the place in Pocket Media isn't confirmed");
    }
}

/// Results from the worker threads.
#[cfg(not(feature = "brick"))]
enum Msg {
    /// The system is back from the suspend of deep sleep number `seq` (`at_us`: when the worker saw it, trace clock);
    /// ROCKNIX's wake hooks may still be running. Screen and game come on now.
    Resumed { seq: u64, at_us: u64 },
    /// The attempt is over. A restored screen can also mean cancellation or an inconclusive request.
    Woke { seq: u64, restored: bool, hooks_us: Option<u64>, volume_us: Option<u64> },
    /// `systemctl poweroff` failed; the message was shown, the device stays on.
    PowerOffFailed,
    /// A requested power off stays on: the game's save isn't confirmed (`Refusal`).
    PowerOffRefused(Refusal),
    /// A suspend pocket-ui didn't start has ended, and its repairs are done.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    ExternalWake,
    /// The battery crossed the warning or the critical level (`low_battery`).
    Battery(crate::low_battery::Alert),
    /// Deep sleep number `seq` lasted the `minutes` chosen, on battery (`auto_off`): save, quit and power off, dark.
    /// `watch`: the sleep's own, carried on so someone who comes during the switch-off is still seen.
    SwitchOff { seq: u64, minutes: u32, watch: Watch },
    /// The power-off after sleeping failed: the Pocket stays dark in light sleep.
    SwitchOffFailed,
    /// Someone came while the power-off after sleeping went on (the power key, a clamshell opened): it never powers off
    /// in their hands; awake as from light sleep. `game_quit`: the game had already saved and quit.
    SwitchOffWoken { game_quit: bool },
    /// Restart pocket-ui: the game is saved and quit, the resume note written; the app may end now.
    Restart,
}

#[cfg(feature = "brick")]
enum Msg {
    /// The system is back from the suspend of deep sleep number `seq` (`at_us`: when the worker saw it, trace clock);
    /// ROCKNIX's wake hooks may still be running. Screen and game come on now.
    Resumed { seq: u64, at_us: u64 },
    /// The attempt is over. A restored screen can also mean cancellation or an inconclusive request.
    Woke { seq: u64, restored: bool, hooks_us: Option<u64>, volume_us: Option<u64> },
    /// `systemctl poweroff` failed; the message was shown, the device stays on.
    PowerOffFailed,
    /// A requested power off stays on: the game's save isn't confirmed (`Refusal`).
    PowerOffRefused(Refusal),
    /// A suspend pocket-ui didn't start has ended, and its repairs are done.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    ExternalWake,
    /// The battery crossed the warning or the critical level (`low_battery`).
    Battery(crate::low_battery::Alert),
    /// The CPU stayed at or over the heat guard's limit (the TrimUI Brick, `heat`): save, quit and power off.
    #[cfg(feature = "brick")]
    Hot(u32),
    /// Deep sleep number `seq` lasted the `minutes` chosen, on battery (`auto_off`): save, quit and power off, dark.
    /// `watch`: the sleep's own, carried on so someone who comes during the switch-off is still seen.
    SwitchOff { seq: u64, minutes: u32, watch: Watch },
    /// The power-off after sleeping failed: the Pocket stays dark in light sleep.
    SwitchOffFailed,
    /// Someone came while the power-off after sleeping went on (the power key, a clamshell opened): it never powers off
    /// in their hands; awake as from light sleep. `game_quit`: the game had already saved and quit.
    SwitchOffWoken { game_quit: bool },
    /// Restart pocket-ui: the game is saved and quit, the resume note written; the app may end now.
    Restart,
}

/// Why the session ends (`Sleep::shut_down_for`).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Why {
    /// The power menu or the quick settings.
    Asked,
    /// The low-battery guard: the screen says so.
    BatteryEmpty,
    /// Switch off after sleeping (`auto_off`) after this many minutes: the screen stays dark, and the next start says why.
    Slept(u32),
    /// The heat guard (`heat`): the CPU at this many °C.
    #[cfg(feature = "brick")]
    Hot(u32),
}

/// A requested power off stays on (`refusal_for`): the log says why, the resume note it wrote goes (no power off happened),
/// and alarms may be set again.
fn refuse_power_off(data_dir: &Path, action: PowerAction, why: Why, end: QuitEnd, rtc: &crate::auto_off::Rtc) {
    let what = match end {
        QuitEnd::Running => "the game didn't quit".to_string(),
        QuitEnd::Kept { trouble, frozen } => format!("the game's save failed ({trouble:?}, frozen {frozen}), the game kept"),
        QuitEnd::Ended(t) => format!("the game ended without a confirmed save ({t:?})"),
        QuitEnd::Saved => "saved".to_string(),
    };
    eprintln!("sleep: {action:?}: {what}; staying on");
    crate::shutdown_log::event(data_dir, &format!("{action:?} ({why:?}): {what}; not switched off"));
    clear_resume(data_dir);
    rtc.reopen();
}

/// The power-off overlay's text (`Sleep::overlay`) as lines that fit `w` at `px` in the body face: "Saving…" stays one
/// line, a long one wraps instead of running off the Brick's 1024.
pub fn overlay_lines(text: &mut crate::text::Text, px: u32, msg: &str, w: i32) -> Vec<String> {
    text.wrap_prose(crate::text::Face::Body, px, msg, w)
}

/// Whether a power off whose game is still running after Quit and the wait stays on: one the player asked
/// for keeps the game, nothing proves its progress was written. An empty battery, the heat guard and a switch-off after
/// sleeping (its state was confirmed saved before) go on, bounded: the power is going anyway.
fn keeps_game_on_failed_quit(why: Why) -> bool {
    why == Why::Asked
}

/// What allows a power off to end a pocket-core game that doesn't confirm its save. A switch-off after sleeping isn't one: it
/// goes on because the moment was confirmed before, and the game is only asked.
fn emergency(why: Why, anyway: bool) -> Option<Emergency> {
    match why {
        _ if anyway => Some(Emergency::OffAnyway),
        Why::BatteryEmpty => Some(Emergency::EmptyBattery),
        #[cfg(feature = "brick")]
        Why::Hot(_) => Some(Emergency::Heat),
        Why::Asked | Why::Slept(_) => None,
    }
}

/// Whether a power off turns the output on before the game saves and quits (the backlight stays as it is). pocket-core
/// takes no command while its output is off: a game playing behind the dark screen (`screen_off_now`), or one in dark
/// light sleep that is switched off after sleeping (`dpms`: the SM8550, `POCKETUI_SLEEP_DPMS`).
fn output_on_first(dpms: bool, dark_game: bool, from_light: bool) -> bool {
    dpms && (dark_game || from_light)
}

// Fake power backends never flush every filesystem of the shared build host (`fsutil::flush_all`). The real backend
// still flushes immediately before suspend/shutdown.
/// How long a power off or a suspend waits for sync(2): a card that stopped answering keeps it in writeback for good, and
/// nothing more reaches that card anyway; it goes on, said in the log (review of the bounded settle).
const SYNC_LIMIT: Duration = Duration::from_secs(45);

/// Someone came while the switch-off after sleeping went on (`Sleep::shut_down_for`): no power off. Its note for the next
/// start goes, no alarm stays armed for a Pocket in someone's hands, and the gate opens again for the next sleep's.
fn switch_off_woken(data_dir: &Path, rtc: &crate::auto_off::Rtc, who: &str) {
    println!("sleep: {who} during the switch-off after sleeping; awake, not switched off");
    crate::shutdown_log::event(data_dir, &format!("PowerOff (Slept): {who} during the switch-off; not switched off"));
    crate::auto_off::clear_note(data_dir);
    rtc.set(None);
    rtc.reopen();
}

fn sync_filesystems(sys: &System) -> bool {
    let (tx, rx) = std::sync::mpsc::channel();
    #[cfg(test)]
    let hangs = sys.sync_hangs;
    // All of it on a thread of its own, bounded together: the battery ledger's write, the card writer's queue (library
    // and options changes, recent games, play time: sync(2) writes only what has reached the page cache), then sync(2).
    // Each of them waits for a card that may have stopped answering.
    std::thread::spawn(move || {
        #[cfg(test)]
        if hangs {
            std::thread::sleep(Duration::from_secs(3600));
        }
        crate::battery_history::flush();
        crate::fsutil::settle();
        crate::fsutil::flush_all();
        let _ = tx.send(());
    });
    let done = rx.recv_timeout(sys.sync_limit).is_ok();
    if !done {
        eprintln!("sleep: the card didn't finish syncing within {} s; going on", sys.sync_limit.as_secs());
    }
    done
}

/// The backlight, the suspend and power-off commands, and the panel; paths and commands can be replaced
/// for tests (see the top of this file).
#[derive(Clone, Debug)]
struct System {
    backlight: Option<PathBuf>,
    dark_file: PathBuf,
    suspend_cmd: String,
    suspend_timeout: Duration,
    /// How long the suspend command may run (`SUSPEND_CMD_LIMIT`; tests shorten it).
    suspend_limit: Duration,
    /// What undoes a suspend command that ended halfway (`run_suspend`): BaseOS, whose suspend script switches the
    /// screen, the lights and the radios off itself. None where the command only asks the system to sleep.
    recover_cmd: Option<String>,
    /// The socket of our own screen bridge where the suspend command switches the panel off under it (BaseOS): it is asked to
    /// leave the screen alone first (`BridgeQuiet`).
    bridge: Option<PathBuf>,
    h700_suspend: Option<Arc<Mutex<Option<H700Suspend>>>>,
    /// An opening or Power down consumed by the UI during the current deep transition.
    deep_input: Arc<AtomicBool>,
    poweroff_cmd: String,
    reboot_cmd: String,
    bootloader_cmd: String,
    /// How long a power off waits for the game to end after Quit (`quit::POWER_OFF_WAIT`; tests shorten it).
    power_off_wait: Duration,
    /// The game (process group) whose requested power off was refused, and when that Quit's wait ended (`quit_wait`).
    refused_quit: Arc<Mutex<Option<(i32, Instant)>>>,
    /// Set by `Sleep::forced_shut_down` for the one power off it starts: its alert came while a power off was under way.
    carry_refused_wait: bool,
    /// Tests: every wait `quit_wait` handed out, in turn (shared by the clones the power-off workers get).
    #[cfg(test)]
    quit_waits: Arc<Mutex<Vec<Duration>>>,
    /// Set by `Sleep::shut_down_anyway` for the one power off it starts: the player answered "Switch off anyway" to the
    /// pause menu's question (`Refusal::Ask`); nothing is refused again, a game that doesn't end is stopped.
    anyway: bool,
    /// Where pocket-core leaves its exit save's receipt (`exit_receipt::file`; tests: their own folder).
    receipt: PathBuf,
    /// Where pocket-core takes orders (`control::core_pipe`; tests: their own folder).
    core_pipe: PathBuf,
    /// [`System::receipt`] for its sleep save (`exit_receipt::autosave_file`).
    autosave_receipt: PathBuf,
    /// How long sync(2) may take before a power off or suspend goes on (`SYNC_LIMIT`; tests shorten it).
    sync_limit: Duration,
    /// Tests: sync(2) never returns, as on a card that stopped answering.
    #[cfg(test)]
    sync_hangs: bool,
    /// Tests: what the switch-off's thread reads for the power key and the lid (`SysSigns`).
    #[cfg(test)]
    signs: Arc<Mutex<TestSigns>>,
    dpms: bool,
    /// Bumped by every screen-off: a screen-on thread that finds another number leaves the screen dark (it went to
    /// sleep again before the thread got to it).
    screen_gen: Arc<AtomicU64>,
    /// One backlight change at a time (the screen-on thread and a screen-off right after it).
    screen_lock: Arc<Mutex<()>>,
    /// When the last screen-on was done (`trace::now_us`), for the wake's log line.
    screen_on_us: Arc<AtomicU64>,
}

impl System {
    /// How long this power off waits for `pgid` to end after Quit. A forced one (empty battery, heat; `why` not kept on a
    /// failed quit) that was latched while a requested power off of the same game was under way and refused
    /// (`carry_refused_wait`) gets only what is left of that wait: one wait in all, not a second 25 s after the refusal.
    /// Every other one gets the whole wait: a critical battery hours after a refusal, with the game played
    /// on since, must not find the old deadline long gone and switch off before the game even starts its save.
    fn quit_wait(&self, pgid: Option<i32>, why: Why) -> Duration {
        let refused = self.refused_quit.lock().map(|r| *r).unwrap_or(None);
        let wait = match (refused, pgid) {
            (Some((g, until)), Some(p)) if g == p && self.carry_refused_wait && !keeps_game_on_failed_quit(why) => {
                until.saturating_duration_since(Instant::now())
            }
            _ => self.power_off_wait,
        };
        #[cfg(test)]
        self.quit_waits.lock().unwrap().push(wait);
        wait
    }

    fn new(backlight: Option<PathBuf>, suspend_cmd: String, dpms: bool) -> System {
        System {
            backlight,
            dark_file: PathBuf::from(DARK_FILE),
            suspend_cmd,
            suspend_timeout: SUSPEND_TIMEOUT,
            suspend_limit: SUSPEND_CMD_LIMIT,
            recover_cmd: None,
            bridge: None,
            h700_suspend: None,
            deep_input: Default::default(),
            poweroff_cmd: default_command(PowerAction::PowerOff),
            reboot_cmd: default_command(PowerAction::Reboot),
            bootloader_cmd: default_command(PowerAction::RebootBootloader),
            power_off_wait: crate::quit::POWER_OFF_WAIT,
            refused_quit: Arc::new(Mutex::new(None)),
            carry_refused_wait: false,
            #[cfg(test)]
            quit_waits: Arc::new(Mutex::new(Vec::new())),
            anyway: false,
            receipt: crate::exit_receipt::file(),
            core_pipe: control::core_pipe(),
            autosave_receipt: crate::exit_receipt::autosave_file(),
            sync_limit: SYNC_LIMIT,
            #[cfg(test)]
            sync_hangs: false,
            #[cfg(test)]
            signs: Arc::new(Mutex::new(TestSigns::default())),
            dpms,
            screen_gen: Arc::new(AtomicU64::new(0)),
            screen_lock: Arc::new(Mutex::new(())),
            screen_on_us: Arc::new(AtomicU64::new(0)),
        }
    }

    fn from_env() -> System {
        // Two panels (RG DS Plus): the upper one's; the lower one follows it (`second_screen::follow_light`).
        let upper = crate::second_screen::Panels::current().and_then(|p| crate::second_screen::light_dir(Path::new("/"), &p.top_light));
        if upper.is_some() { crate::second_screen::note_restore(); }
        let backlight = std::env::var("POCKETUI_BACKLIGHT").ok().map(PathBuf::from).or(upper).or_else(|| {
            std::fs::read_dir("/sys/class/backlight")
                .ok()?
                .flatten()
                .map(|e| e.path())
                .find(|p| p.join("brightness").exists())
        });
        let mut sys = System::new(
            backlight,
            std::env::var("POCKETUI_SUSPEND_CMD").unwrap_or_else(|_| default_command(PowerAction::Sleep)),
            crate::device::current().screen_off_only() || std::env::var_os("POCKETUI_SLEEP_DPMS").is_some(),
        );
        if crate::device::baseos_host() {
            sys.recover_cmd = Some("baseos-suspend --recover".into());
            sys.bridge = control::ipc::socket();
        }
        #[cfg(feature = "brick")]
        if crate::paperplane::host() {
            sys.recover_cmd = Some(concat!("paperplane-suspend", " --recover").into());
            sys.bridge = control::ipc::socket();
        }
        if let Some(file) = std::env::var_os("POCKETUI_DARK_FILE") {
            sys.dark_file = PathBuf::from(file);
        }
        if let Ok(c) = std::env::var("POCKETUI_POWEROFF_CMD") {
            sys.poweroff_cmd = c;
        }
        if let Ok(c) = std::env::var("POCKETUI_REBOOT_CMD") {
            sys.reboot_cmd = c;
        }
        if let Ok(c) = std::env::var("POCKETUI_BOOTLOADER_CMD") {
            sys.bootloader_cmd = c;
        }
        sys
    }

    /// The command that ends the session for `action` (not Sleep, which is `suspend_cmd`).
    fn shutdown_cmd(&self, action: PowerAction) -> &str {
        match action {
            PowerAction::Reboot => &self.reboot_cmd,
            PowerAction::RebootBootloader => &self.bootloader_cmd,
            // Never asked for (`shut_down_for` ends the app instead); the harmless one if it were.
            PowerAction::RestartUi => "true",
            PowerAction::PowerOff | PowerAction::Sleep => &self.poweroff_cmd,
        }
    }

    /// Dark screen; returns the brightness to put back (0 when it was dark already, or a screen-on not yet done).
    fn screen_off(&self) -> Option<u32> {
        // A screen-on thread that hasn't written yet now leaves the screen dark.
        self.screen_gen.fetch_add(1, Ordering::SeqCst);
        let _turn = self.screen_lock.lock().unwrap_or_else(|e| e.into_inner());
        let saved = self.backlight.as_ref().and_then(|d| {
            let file = d.join("brightness");
            let saved = std::fs::read_to_string(&file).ok()?.trim().parse::<u32>().ok()?;
            if saved > 0 {
                let _ = std::fs::write(&self.dark_file, saved.to_string());
            }
            let _ = std::fs::write(&file, "0");
            crate::second_screen::follow_light(Path::new("/"), 0, 1);
            Some(saved)
        });
        if self.dpms {
            // sway's IPC socket, not a `swaymsg` process (`control::sway_command`).
            crate::control::sway_command("output * power off");
        }
        saved
    }

    /// The screen on again, on a thread of its own: the backlight is a DSI command on the Mini V2 (and with
    /// `POCKETUI_SLEEP_DPMS` sway switches the panel on first, a modeset), and neither should hold the UI thread or
    /// the game's wake behind it. A screen-off after this call wins (`screen_gen`). Returns the thread (tests wait).
    fn screen_on_soon(&self, saved: Option<u32>) -> Option<std::thread::JoinHandle<()>> {
        let gen = self.screen_gen.load(Ordering::SeqCst);
        let sys = self.clone();
        let job = move || {
            let t0 = Instant::now();
            let _turn = sys.screen_lock.lock().unwrap_or_else(|e| e.into_inner());
            if sys.screen_gen.load(Ordering::SeqCst) != gen {
                println!("sleep: dark again before the screen came on; it stays off");
                return;
            }
            sys.screen_on_now(saved);
            sys.screen_on_us.store(crate::trace::now_us(), Ordering::SeqCst);
            crate::trace::step("sleep: screen on");
            println!("sleep: screen on in {:.1} ms", t0.elapsed().as_secs_f64() * 1000.0);
        };
        match std::thread::Builder::new().name("screen-on".into()).spawn(job) {
            Ok(h) => Some(h),
            Err(_) => {
                self.screen_on_now(saved);
                None
            }
        }
    }

    /// The screen on, on the caller's thread.
    fn screen_on_now(&self, saved: Option<u32>) {
        if self.dpms {
            if let Some(p) = crate::second_screen::Panels::current() {
                // The second-screen worker restores the lower panel according to the game/setting.
                crate::control::sway_command(&format!("output {} power on", p.top));
            } else {
                crate::control::sway_command("output * power on");
            }
        }
        let max = self.backlight.as_ref().and_then(|dir| {
            std::fs::read_to_string(dir.join("max_brightness")).ok()?.trim().parse::<u32>().ok().filter(|v| *v > 0)
        });
        let saved = saved
            .filter(|l| *l > 0)
            .or_else(|| std::fs::read_to_string(&self.dark_file).ok()?.trim().parse::<u32>().ok().filter(|v| *v > 0))
            .or_else(|| {
                let dir = self.backlight.as_ref()?;
                std::fs::read_to_string(dir.join("brightness")).ok()?.trim().parse::<u32>().ok().filter(|v| *v > 0)
            })
            // A dark panel can outlive its process and its note (for example a
            // probe used to consume the owner's note). Wake must show a picture.
            .or_else(|| self.backlight.as_ref().map(|_| (max.unwrap_or(10) / 10).max(1)));
        if let (Some(dir), Some(level)) = (self.backlight.as_ref(), saved) {
            let level = level.min(max.unwrap_or(u32::MAX));
            match std::fs::write(dir.join("brightness"), level.to_string()) {
                Ok(()) => { let _ = std::fs::remove_file(&self.dark_file); }
                Err(error) => eprintln!("sleep: could not restore the backlight: {error}"),
            }
            // Two panels (RG DS Plus): the lower one follows the upper one's level (`second_screen::follow_light`).
            crate::second_screen::follow_light(Path::new("/"), level, max.unwrap_or(255));
        }
    }

    /// Whether the backlight is at 0 (the screen is dark), as far as it can be read.
    fn screen_dark(&self) -> bool {
        self.backlight
            .as_ref()
            .and_then(|d| std::fs::read_to_string(d.join("brightness")).ok())
            .is_some_and(|b| b.trim() == "0")
    }

    /// At start: a screen left dark by a pocket-ui that ended asleep comes back on.
    fn recover(&self) {
        if self.screen_dark() {
            println!("sleep: the screen was left dark, turning it on");
            self.screen_on_now(None);
        }
    }

}

/// The screen alone, dark and lit again, for the charge screen (`charge_screen`, the binary's `app_charge`): the same
/// backlight, brightness note and panel switch (sway's `output * power`, the RG556) as light sleep, with the same
/// environment overrides.
pub struct Screen(System);

impl Screen {
    pub fn from_env() -> Screen {
        Screen(System::from_env())
    }

    /// Dark: the brightness is noted, so a pocket-ui that starts while it is dark lights it again (`System::recover`).
    pub fn off(&self) {
        self.0.screen_off();
    }

    /// Lit again at the noted brightness, on the caller's thread.
    pub fn on(&self) {
        self.0.screen_on_now(None);
    }
}

/// logind's `handle-power-key` inhibitor for a screen of its own (the charge screen): while the value lives, logind
/// leaves the power key alone. None when it can't be taken (no logind).
pub struct PowerKeyHold(#[allow(dead_code)] Inhibitor);

/// Like the App's (`take_soon`), it also switches ROCKNIX's fake standby off once the key is ours: otherwise
/// `input_sense` grabs every input device on a Power press and the screen gets no key again (RG556 29.11.2026).
pub fn hold_power_key() -> Option<PowerKeyHold> {
    let mut i = Inhibitor::take()?;
    if !i.held() {
        return None;
    }
    crate::fn_keys::fake_suspend_off();
    Some(PowerKeyHold(i))
}

/// Sleep counted by CLOCK_BOOTTIME but not CLOCK_MONOTONIC since boot.
/// On some kernels both clocks advance during s2idle, so this difference stays flat.
pub fn suspended_secs() -> f64 {
    #[cfg(target_os = "linux")]
    {
        let read = |clock| {
            let mut ts: libc::timespec = unsafe { std::mem::zeroed() };
            // SAFETY: clock_gettime only writes into the provided struct.
            unsafe { libc::clock_gettime(clock, &mut ts) };
            ts.tv_sec as f64 + ts.tv_nsec as f64 / 1e9
        };
        read(libc::CLOCK_BOOTTIME) - read(libc::CLOCK_MONOTONIC)
    }
    #[cfg(not(target_os = "linux"))]
    0.0
}

/// Sleeps `d` on CLOCK_BOOTTIME, which runs on while the system is suspended: a nap a suspend fell into ends the moment
/// the system is back, where `std::thread::sleep` (CLOCK_MONOTONIC, stopped in suspend) would sleep out the rest of it
/// after the wake (up to 200 ms before the screen came on, up to 2 s before the watcher saw a suspend of logind's).
pub fn boottime_nap(d: Duration) {
    #[cfg(target_os = "linux")]
    {
        let ts = libc::timespec { tv_sec: d.as_secs() as libc::time_t, tv_nsec: d.subsec_nanos() as libc::c_long };
        // SAFETY: clock_nanosleep only reads `ts`; no remainder is asked for (an interrupted nap just ends early).
        unsafe { libc::clock_nanosleep(libc::CLOCK_BOOTTIME, 0, &ts, std::ptr::null_mut()) };
    }
    #[cfg(not(target_os = "linux"))]
    std::thread::sleep(d);
}

/// What tells whether the system has slept since a suspend was asked for: the kernel's counters of suspends that
/// worked and that failed (`/sys/power/suspend_stats`; None where there are none, as in the virtual device) and the
/// sleep recorded by the difference between the two kernel clocks.
#[derive(Clone, Copy, Debug, PartialEq)]
struct SuspendProbe {
    stats: Option<(u64, u64)>,
    asleep: f64,
}

impl SuspendProbe {
    fn now() -> SuspendProbe {
        Self::at(Path::new("/sys/power/suspend_stats"), Path::new("/sys/kernel/debug/suspend_stats"))
    }

    fn at(power_dir: &Path, debug_file: &Path) -> SuspendProbe {
        let read = |name: &str| {
            std::fs::read_to_string(power_dir.join(name))
                .ok()?
                .trim()
                .parse::<u64>()
                .ok()
        };
        let stats = read("success").zip(read("fail")).or_else(|| {
            let text = std::fs::read_to_string(debug_file).ok()?;
            parse_debug_suspend_stats(&text)
        });
        SuspendProbe {
            stats,
            asleep: suspended_secs(),
        }
    }
}

#[cfg(feature = "brick")]
impl SuspendProbe {
    /// The TrimUI card's helper (`brick-suspend`) tries a "mem" the kernel refused as busy again by itself, so one request can
    /// count failures and then the sleep. Those refused tries are part of this request, not a failure of it: with them left in,
    /// `suspend_outcome` calls the sleep failed and the switch-off alarm's wake goes unnoticed. `self`: before the request.
    fn past_refused_tries(self, after: SuspendProbe) -> SuspendProbe {
        match (self.stats, after.stats) {
            (Some((ok0, fail0)), Some((ok1, fail1))) if ok1 > ok0 && fail1 > fail0 => SuspendProbe { stats: Some((ok0, fail1)), ..self },
            _ => self,
        }
    }
}

/// Parses `/sys/kernel/debug/suspend_stats` (`success: N` / `fail: M`) on kernels without `/sys/power/suspend_stats`.
fn parse_debug_suspend_stats(text: &str) -> Option<(u64, u64)> {
    let mut ok = None;
    let mut fail = None;
    for line in text.lines() {
        let Some((k, v)) = line.split_once(':') else { continue };
        match k.trim() {
            "success" => ok = v.trim().parse::<u64>().ok(),
            "fail" => fail = v.trim().parse::<u64>().ok(),
            _ => {}
        }
    }
    ok.zip(fail)
}

/// Advances the clock watcher's baseline and returns the suspended duration only when a suspend occurred outside our own worker.
fn watcher_external_wake(base: &mut f64, now: f64, own: bool, own_asleep: f64) -> Option<f64> {
    if own {
        *base = now;
        return None;
    }
    if own_asleep > *base {
        *base = own_asleep;
    }
    if now - *base > 2.0 {
        let delta = now - *base;
        *base = now;
        Some(delta)
    } else {
        None
    }
}

/// Whether the sleep watcher keeps the volume for a suspend pocket-ui didn't start. Only PipeWire's sink can be set back
/// from it (`set_volume`): without PipeWire (`audio_route::native_alsa_host`) the stand-in `pactl` sets nothing and the
/// host's own helper restores the level, so asking every 15 s would only start shell scripts on the shelf.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn watcher_keeps_volume() -> bool {
    #[cfg(feature = "brick")]
    return !crate::audio_route::native_alsa_host();
    #[cfg(not(feature = "brick"))]
    true
}

/// Runs one cycle of the background sleep watcher: notices external suspends and, where `keeps_volume`
/// (`watcher_keeps_volume`), caches PipeWire's volume while awake.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
fn watcher_tick(
    base: &mut f64,
    now: f64,
    own: bool,
    own_asleep: f64,
    keeps_volume: bool,
    checked: &mut Instant,
    tick_now: Instant,
    last_volume: &AtomicU32,
    mut on_external_wake: impl FnMut(f64, Option<(u32, bool)>),
    mut read_volume: impl FnMut() -> Option<(u32, bool)>,
) {
    if let Some(delta) = watcher_external_wake(base, now, own, own_asleep) {
        let saved = keeps_volume
            .then(|| last_volume.load(Ordering::SeqCst))
            .filter(|&v| v != u32::MAX)
            .map(|v| (v & 0xffff, v >> 16 != 0));
        on_external_wake(delta, saved);
        return;
    }
    if keeps_volume && !own && tick_now.saturating_duration_since(*checked) >= Duration::from_secs(15) {
        *checked = tick_now;
        if let Some((v, muted)) = read_volume() {
            last_volume.store(v.min(0xffff) | (muted as u32) << 16, Ordering::SeqCst);
        }
    }
}

/// Even an override can end in systemctl (for example after arming a test alarm).
/// Only a custom command's own runtime can stand in for sleep, never time spent polling.
fn custom_block(command: &str, runtime: Duration) -> Option<Duration> {
    let systemctl = command.split(|c: char| !c.is_alphanumeric() && !matches!(c, '-' | '_'))
        .any(|word| word == "systemctl");
    (!systemctl).then_some(runtime)
}

/// None while an asynchronous request is still pending.
fn suspend_outcome(before: SuspendProbe, now: SuspendProbe, blocked: Option<Duration>) -> Option<bool> {
    if let (Some((ok0, fail0)), Some((ok1, fail1))) = (before.stats, now.stats) {
        if fail1 != fail0 || ok1 < ok0 {
            return Some(false);
        }
        if ok1 > ok0 {
            return Some(true);
        }
    }
    (now.asleep - before.asleep > 1.0 || blocked.is_some_and(|d| d >= BLOCKING_SUSPEND)).then_some(true)
}

#[derive(Debug, PartialEq)]
enum SuspendResult {
    Failed,
    /// Cancelled or inconclusive. Restore the screen without acting on the plan.
    Wake,
    Slept,
    /// The kernel clocks alone cannot show sleep. The alarm confirms it.
    RtcAlarm { missing: f64 },
}

struct SuspendSample {
    probe: SuspendProbe,
    boot: f64,
    rtc: crate::rtc::Reading,
}

impl SuspendSample {
    fn read(rtc: &crate::auto_off::Rtc, probe: SuspendProbe) -> Self {
        Self { probe, boot: crate::auto_off::clock(), rtc: rtc.reading() }
    }

    fn describe(&self) -> String {
        let (success, fail) = self.probe.stats.unzip();
        format!("boottime={:.3} monotonic={:.3} success={success:?} fail={fail:?} rtc={} since_epoch={:?} wakealarm={}",
            self.boot, self.boot - self.probe.asleep, self.rtc.name, self.rtc.since_epoch, self.rtc.wakealarm)
    }

    /// When both clocks stop or advance together, require one successful suspend and the same RTC.
    /// A positive correction counts only time missing from BOOTTIME. Zero means BOOTTIME already
    /// counted the interval, as on H700 in s2idle. Allow for whole RTC seconds and sampling skew.
    fn rtc_correction(&self, before: &Self) -> Option<f64> {
        let (ok, fail) = before.probe.stats?;
        let boot = self.boot - before.boot;
        let delta = self.rtc.delta(&before.rtc)?;
        if self.probe.stats != Some((ok.checked_add(1)?, fail))
            || (self.probe.asleep - before.probe.asleep).abs() >= 0.25
            || boot < 0.0 || delta > 24 * 3600
        {
            return None;
        }
        let gap = delta as f64 - boot;
        if gap > 2.0 {
            return Some(gap);
        }
        // A short return or an RTC that fell behind cannot establish sleep.
        (boot > 2.0 && delta > 2 && gap.abs() <= 2.0).then_some(0.0)
    }

    fn result(&self, before: &Self, target: Option<u64>, ran: bool, blocked: Option<Duration>) -> SuspendResult {
        match (ran, suspend_outcome(before.probe, self.probe, blocked)) {
            (true, Some(true)) => self.resume(before, target),
            (true, Some(false)) | (false, None) if blocked.is_some() => SuspendResult::Failed,
            // A timeout or rejected request is not permission to retry against logind or run auto-off.
            _ => SuspendResult::Wake,
        }
    }

    fn resume(&self, before: &Self, target: Option<u64>) -> SuspendResult {
        if self.probe.asleep - before.probe.asleep >= 0.25 {
            return SuspendResult::Slept;
        }
        // A slow command or an incremented counter alone cannot authorise a timer action.
        if target.is_some_and(|t| self.rtc.expired(&before.rtc, t)) {
            if let Some(missing) = self.rtc_correction(before) {
                return SuspendResult::RtcAlarm { missing };
            }
        }
        SuspendResult::Wake
    }
}

/// When the kernel saw the power key go down last (`trace::now_us`, 0: never), from the event's own time stamp; set by
/// the pad thread (`note_power_key`). A wake by the key: how long the kernel's resume took before pocket-ui noticed.
static POWER_KEY_US: AtomicU64 = AtomicU64::new(0);
/// Power key presses the pad thread has read: the alarm of `auto_off` asks whether one came during the suspend.
static POWER_KEY_PRESSES: AtomicU64 = AtomicU64::new(0);

#[cfg(feature = "brick")]
fn owns_power_key(brick: bool) -> bool {
    brick || crate::darkos::host() || crate::card_host::here()
}

#[cfg(all(test, target_os = "linux", feature = "brick"))]
#[test]
fn paperplane_sleep() {
    crate::paperplane::check_hosts(|h| {
        let sys = System::from_env();
        assert_eq!(owns_power_key(false), matches!(h, "paperplane" | "baseos" | "darkos"));
        assert_eq!(sys.bridge, matches!(h, "baseos" | "paperplane").then(|| "/nonexistent/paperplane-test.sock".into()));
        assert_eq!(sys.recover_cmd.as_deref(), match h {
            "paperplane" => Some("paperplane-suspend --recover"),
            "baseos" => Some("baseos-suspend --recover"),
            _ => None,
        });
    });
}

/// A clamshell's lid opened (`SW_LID` 0), as the pad thread read it: the alarm of `auto_off` asks whether one came
/// during the suspend, as for the power key (`Watch`).
static LID_OPENS: AtomicU64 = AtomicU64::new(0);

/// The pad thread read the lid switch go open. Counted on every device; only a real clamshell's count is asked for
/// (`DeepWorker::lid_opens`), never the RG Rotate's swivel.
pub fn note_lid_open() {
    #[cfg(feature = "brick")]
    if crate::paperplane::host() {
        let _ = std::fs::write("/run/pocket-ui/lid-opened", b"1");
    }
    LID_OPENS.fetch_add(1, Ordering::SeqCst);
}

/// The pad thread read a power key press that the kernel stamped `age` ago.
pub fn note_power_key(age: Duration) {
    let at = crate::trace::now_us().saturating_sub(age.as_micros() as u64);
    POWER_KEY_US.store(at, Ordering::SeqCst);
    POWER_KEY_PRESSES.fetch_add(1, Ordering::SeqCst);
    crate::mark!("power-key", "{at}");
}

/// The wake's log line: each step in ms after the worker saw the system back (`resumed`). The power key counts only if
/// the kernel stamped it within the 30 s before (an older press is not what woke it).
fn wake_timeline(resumed: u64, key: u64, screen: u64, game: Option<u64>, hooks: Option<u64>, volume: Option<u64>) -> String {
    let ms = |t: u64| (t as f64 - resumed as f64) / 1000.0;
    let mut parts = Vec::new();
    if key > 0 && key <= resumed + 5_000_000 && key + 30_000_000 >= resumed {
        parts.push(format!("power key seen by the kernel {:+.0} ms", ms(key)));
    }
    if screen >= resumed {
        parts.push(format!("screen on {:+.0} ms", ms(screen)));
    }
    if let Some(t) = game {
        parts.push(format!("game on {:+.0} ms", ms(t)));
    }
    if let Some(t) = hooks {
        parts.push(format!("ROCKNIX's wake hooks done {:+.0} ms", ms(t)));
    }
    if let Some(t) = volume {
        parts.push(format!("volume set {:+.0} ms", ms(t)));
    }
    if parts.is_empty() {
        parts.push("nothing recorded".into());
    }
    format!("sleep: wake timeline, ms after the system was back: {}", parts.join(", "))
}

/// PaperPlaneOS: its suspend writes the level of the output that is there after the wake (`paperplane-suspend`). The level
/// from before the sleep may be the Bluetooth headphones', and they come back later: the speaker must not get it.
#[cfg(feature = "brick")]
fn writes_its_own_volume() -> bool {
    crate::paperplane::host()
}

/// The default sink's volume in percent and whether it is muted, from `pactl`.
pub fn sink_volume() -> Option<(u32, bool)> {
    // BaseOS and the Brick: their own state files, not their `pactl` stand-ins (shell scripts, twice per menu sound).
    #[cfg(feature = "brick")]
    if let Some(sink) = crate::system_ctl::state_file_sink() {
        return Some(sink);
    }
    let vol = crate::proc::run_with_timeout(Command::new("pactl").args(["get-sink-volume", "@DEFAULT_SINK@"]), crate::proc::HELPER).ok()?;
    let mute = crate::proc::run_with_timeout(Command::new("pactl").args(["get-sink-mute", "@DEFAULT_SINK@"]), crate::proc::HELPER).ok()?;
    Some((
        parse_volume(&String::from_utf8_lossy(&vol.stdout))?,
        String::from_utf8_lossy(&mute.stdout).contains("yes"),
    ))
}

/// First percentage in `pactl get-sink-volume` output ("Volume: front-left: 39321 /  60% / …").
fn parse_volume(out: &str) -> Option<u32> {
    let at = out.find('%')?;
    out[..at].rsplit(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

/// Sets the sink volume the way ROCKNIX's Vol keys do (`/usr/bin/volume`, which also stores
/// `audio.volume`), plus the mute state. `kick`: step it one point off first, so PipeWire writes the
/// codec again even when its own idea of the volume didn't change (after a wake).
pub fn set_volume(percent: u32, muted: bool, kick: bool) {
    let pactl = |args: &[&str]| crate::proc::status_with_timeout(Command::new("pactl").args(args), crate::proc::HELPER).is_ok_and(|s| s.success());
    if let Some(off) = kick_to(percent, kick, crate::h700_volume::guards_zero()) {
        pactl(&["set-sink-volume", "@DEFAULT_SINK@", &format!("{off}%")]);
    }
    let rocknix = Path::new("/usr/bin/volume");
    if rocknix.exists() {
        let _ = crate::proc::status_with_timeout(Command::new(rocknix).arg(percent.to_string()), crate::proc::HELPER);
    } else {
        pactl(&["set-sink-volume", "@DEFAULT_SINK@", &format!("{percent}%")]);
    }
    pactl(&["set-sink-mute", "@DEFAULT_SINK@", if muted { "1" } else { "0" }]);
    crate::h700_volume::repair();
}

/// The volume a wake's kick steps to first (`set_volume`), if any: one point off. At 0 % that is 1 %, a short positive
/// wish; where the H700 worker holds zero silent itself (`h700_volume::guards_zero`) it would only read as a wish for
/// sound and power the speaker route, so there is no kick at 0 % there. Elsewhere the kick stays: a codec that lost its
/// level in the suspend must be written again, also at 0 %.
fn kick_to(percent: u32, kick: bool, zero_guarded: bool) -> Option<u32> {
    match (kick, percent) {
        (false, _) => None,
        (true, 0) if zero_guarded => None,
        (true, 0) => Some(1),
        (true, p) => Some(p - 1),
    }
}

/// Mutes the default sink; Some(whether it was muted before), None when `pactl` couldn't say.
fn mute_sink() -> Option<bool> {
    let out = crate::proc::run_with_timeout(Command::new("pactl").args(["get-sink-mute", "@DEFAULT_SINK@"]), crate::proc::HELPER).ok()?;
    let was = String::from_utf8_lossy(&out.stdout).contains("yes");
    set_mute(true);
    Some(was)
}

fn set_mute(muted: bool) {
    let _ = crate::proc::status_with_timeout(
        Command::new("pactl").args(["set-sink-mute", "@DEFAULT_SINK@", if muted { "1" } else { "0" }]),
        crate::proc::HELPER,
    );
    crate::h700_volume::repair();
}

/// Waits until ROCKNIX's sleep hooks (run by `systemd-sleep` after the kernel resumed, while our
/// processes already run again) are done, so what we set afterwards isn't overwritten by them.
fn wait_for_wake_hooks() {
    let end = Instant::now() + Duration::from_secs(15);
    while Instant::now() < end && process_running("systemd-sleep") {
        std::thread::sleep(HOOKS_POLL);
    }
}

fn process_running(name: &str) -> bool {
    std::fs::read_dir("/proc").into_iter().flatten().flatten().any(|e| {
        e.file_name().to_str().is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
            && std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| c.trim() == name)
    })
}

/// What the inhibitor holds: the power key, and on a device with a lid (the Flip 2) the lid switch too, so that logind
/// doesn't suspend on its own when the lid closes (`Sleep::on_lid` does what the power key would).
fn inhibit_what(lid: bool) -> &'static str {
    if lid {
        "--what=handle-power-key:handle-lid-switch"
    } else {
        "--what=handle-power-key"
    }
}

/// A logind `handle-power-key` inhibitor: while it is held, logind leaves the power key to us.
struct Inhibitor {
    child: Child,
}

impl Inhibitor {
    fn take() -> Option<Inhibitor> {
        let device = crate::device::current();
        println!("{}", device.log_line());
        let mut command = Command::new("systemd-inhibit");
        command
            .args([
                inhibit_what(device.has_lid()),
                "--who=pocket-ui",
                "--why=Saves the game before sleeping",
                "--mode=block",
                "cat",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(target_os = "linux")]
        let child = sleep_child::pipe_inhibitor(&mut command).ok()?;
        #[cfg(not(target_os = "linux"))]
        let child = command.spawn().ok()?;
        Some(Inhibitor { child })
    }

    /// systemd-inhibit exits at once when it can't take the lock (no logind, as on the virtual device).
    fn held(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for Inhibitor {
    fn drop(&mut self) {
        // Closing the pipe ends `cat`, and with it the lock.
        drop(self.child.stdin.take());
        let _ = self.child.wait();
    }
}

/// The inhibitor, taken on a thread at start: starting `systemd-inhibit` waits until its program is read, which with
/// a cold page cache (every power-on) held pocket-ui's first frame for 5-30 ms on the Mini V2. The power key is
/// logind's until then, as it is when the inhibitor can't be had.
enum InhibitorSlot {
    Taking(std::thread::JoinHandle<Option<Inhibitor>>),
    Have(Option<Inhibitor>),
}

impl InhibitorSlot {
    #[cfg(feature = "brick")]
    fn take_soon_unless(nextui_owned: bool) -> InhibitorSlot {
        if nextui_owned { return InhibitorSlot::Have(None); }
        InhibitorSlot::take_soon()
    }

    fn take_soon() -> InhibitorSlot {
        if !cfg!(target_os = "linux") {
            return InhibitorSlot::Have(None);
        }
        // Holding the power key, pocket-ui switches ROCKNIX's fake standby off: it would grab every input device at each
        // press where `system.suspendmode=off` (`fn_keys::fake_suspend_off`; RG556 freeze 29.11.2026).
        let take = || {
            let inhibitor = Inhibitor::take();
            if inhibitor.is_some() {
                crate::fn_keys::fake_suspend_off();
            }
            inhibitor
        };
        match std::thread::Builder::new().name("inhibit".into()).spawn(take) {
            Ok(h) => InhibitorSlot::Taking(h),
            Err(_) => InhibitorSlot::Have(Inhibitor::take()),
        }
    }

    /// The inhibitor, once its thread is done (waited for if not yet: a press of the power key in the first moments).
    fn get(&mut self) -> Option<&mut Inhibitor> {
        if let InhibitorSlot::Taking(_) = self {
            let InhibitorSlot::Taking(h) = std::mem::replace(self, InhibitorSlot::Have(None)) else { unreachable!() };
            *self = InhibitorSlot::Have(h.join().ok().flatten());
        }
        match self {
            InhibitorSlot::Have(i) => i.as_mut(),
            InhibitorSlot::Taking(_) => None,
        }
    }
}

/// The idle timers, apart from everything with side effects (unit-tested).
#[derive(Clone, Debug)]
struct Timers {
    light_after: Option<Duration>,
    /// Sleep after: None never suspends by itself (the screen stays dark until a button).
    deep_after: Option<Duration>,
    last_input: Instant,
    light_since: Option<Instant>,
    /// Suspends that didn't happen since the screen went dark: each one doubles the wait before the next try.
    failures: u32,
}

#[derive(Debug, PartialEq)]
enum Due {
    Light,
    Deep,
}

impl Timers {
    /// How long light sleep lasts before the (next) suspend: `deep_after`, doubled for each failed one, at most
    /// `RETRY_AT_MOST`. It used to give up after two failures and stay dark for good. None:
    /// Sleep after is Never; a sleep asked for (the power button) that failed is tried again all the same, from
    /// `RETRY_FIRST`.
    fn deep_wait(&self) -> Option<Duration> {
        let after = match (self.deep_after, self.failures) {
            (Some(after), _) => after,
            (None, 0) => return None,
            (None, _) => RETRY_FIRST,
        };
        let doubled = after.saturating_mul(1u32 << self.failures.min(16));
        Some(doubled.min(RETRY_AT_MOST.max(after)))
    }

    /// What is due now, and when to look again.
    fn due(&self, state: State, now: Instant, auto_suspend: bool) -> (Option<Due>, Option<Instant>) {
        match (state, self.light_since) {
            (State::Awake, _) => match self.light_after {
                Some(after) if now >= self.last_input + after => (Some(Due::Light), None),
                Some(after) => (None, Some(self.last_input + after)),
                None => (None, None),
            },
            (State::Light, Some(since)) if auto_suspend => {
                let Some(wait) = self.deep_wait() else { return (None, None) };
                if now >= since + wait {
                    (Some(Due::Deep), None)
                } else {
                    (None, Some(since + wait))
                }
            }
            _ => (None, None),
        }
    }
}

/// Whether the shelf runs its own low-battery guard on a build without the Brick's card rules: not in Android's Handheld
/// view (26.11.2026). An app can't switch the handheld off (the guard's 2 % would try), its words say "the Pocket switches
/// off", and Android 15 denies apps `/sys/class/power_supply/battery` anyway (emulator, read as the app: Permission
/// denied), while a vendor's build may allow it. Android's own warning covers the shelf; a game in the player has the
/// player's guard (`android/player/src/player_battery.rs`: 5 % warns, 2 % saves and closes).
#[cfg_attr(feature = "brick", allow(dead_code))]
fn shelf_battery_guard_runs(android_handheld: bool) -> bool {
    !android_handheld
}

/// Whether pocket-ui runs its own low-battery guard (`spawn_battery_guard`): everywhere but on the Brick under NextUI,
/// whose card owns the battery (`brick`: any Brick, `crate::device::brick`; `standalone`: the Brick's own card). The own card is
/// pocket-ui's alone: without the guard a Brick left on ran past 2 % and 0 % until the cell gave out, the game unsaved
/// (a Brick, 23.11.2026: 2 % at 07:30, out at 3.0 V at 08:59; the same on 04.11.).
#[cfg(feature = "brick")]
fn battery_guard_runs(brick: bool, standalone: bool) -> bool {
    !brick || standalone
}

/// Whether a pad event counts as someone using the device.
/// A button press (not power or volume) within `WAKE_QUIET` of waking: swallowed.
fn quiet_after_wake(woke_at: Option<Instant>, now: Instant, e: &PadEvent) -> bool {
    let recent = woke_at.is_some_and(|t| now < t + WAKE_QUIET);
    recent
        && matches!(
            e,
            PadEvent::Button { pressed: true, button, .. } if !matches!(button, Button::Power | Button::VolUp | Button::VolDown)
        )
}

/// What woke the screen, for the log ("A", "a stick (LeftX 0.62, source 5)"): with the value and the device, so a
/// wake nobody asked for can be traced to its controller.
fn wake_reason(e: &PadEvent) -> String {
    match e {
        PadEvent::Button { button, .. } => format!("{button:?}"),
        PadEvent::Axis { source, axis, value } => format!("a stick ({axis:?} {value:.2}, source {source})"),
        _ => "a stick".into(),
    }
}

/// `pad::counts_as_input`: the one rule, shared with the UI's own quiet spells.
/// A USB device controller in `udc_dir` is `configured`: the card's USB gadget (the test card's USB network) is talking to
/// a computer. A public card has no gadget, so this is false there however the cable goes.
fn usb_host_session(udc_dir: &Path) -> bool {
    std::fs::read_dir(udc_dir).into_iter().flatten().flatten().any(|e| {
        std::fs::read_to_string(e.path().join("state")).is_ok_and(|s| s.trim() == "configured")
    })
}

fn is_input(e: &PadEvent) -> bool {
    crate::pad::counts_as_input(e)
}

/// The steps of a deep sleep, as its worker thread runs them (`deep_sequence`); the tests run them on a fake and
/// check the order.
trait DeepSteps {
    /// The game writes the state the next start resumes from; the resume note.
    fn save(&mut self) -> Saved;
    /// A step of the way into sleep is done: a line in `shutdown.log`, on the card when this returns. A Pocket that freezes or
    /// loses its power on the way down leaves the last step it reached.
    fn trail(&mut self, _line: &str) {}
    /// What was going on when the sleep was asked for, for its first line.
    fn scene(&self) -> String { String::new() }
    /// The sink's volume and mute now.
    fn volume(&mut self) -> Option<(u32, bool)>;
    /// `set_volume`; `kick`: one step off and back, so PipeWire writes the codec again.
    fn set_volume(&mut self, volume: (u32, bool), kick: bool);
    /// Closes any open UI sound stream before the kernel enters suspend.
    fn close_ui_audio(&mut self) {}
    /// Flushes filesystems before suspending (may take up to 45 s; a wake during this cancels the suspend).
    /// False when the card didn't finish in time.
    fn sync_fs(&mut self) -> bool { true }
    fn suspend(&mut self, origin: SuspendOrigin, watch: Watch) -> SuspendResult;
    fn deep_input(&self) -> bool { false }
    /// The system is back: the UI turns the screen on and the game continues, now.
    fn resumed(&mut self);
    /// Waits until ROCKNIX's wake hooks are done.
    fn wait_for_hooks(&mut self);
    /// The end: the UI hears whether the worker requested a normal wake.
    fn done(&mut self, restored: bool);
    /// Seconds on CLOCK_BOOTTIME (`auto_off::clock`).
    fn clock(&mut self) -> f64;
    /// The RTC alarm this many seconds from now, or none (`auto_off::Rtc`).
    fn alarm(&mut self, secs: Option<u64>);
    /// Power key presses read so far.
    fn power_presses(&mut self) -> u64;
    /// A real clamshell's lid openings read so far (`note_lid_open`); 0 on every other device.
    fn lid_opens(&mut self) -> u64;
    /// A real clamshell's lid now (`SW_LID`, read on its own fd): Some(true) closed, Some(false) open; None on every
    /// other device (the RG Rotate's swivel included) or when it can't be read.
    fn lid_closed(&mut self) -> Option<bool>;
    /// The alarm's wake, the screen still dark: ROCKNIX's wake hooks done, and a moment for a key pressed then to arrive.
    fn settle(&mut self);
    /// The battery now.
    fn power(&mut self) -> Option<crate::low_battery::Level>;
    /// `auto_off::wall_offset`: the wall clock against CLOCK_BOOTTIME; it moves when the clock is set or stepped.
    fn wall_offset(&mut self) -> f64;
    /// A power off or restart has begun: no new suspend, no alarm (`Rtc::close`).
    fn shutting_down(&mut self) -> bool;
    /// Waits (the screen stays dark): between the readings that confirm a switch-off.
    fn pause(&mut self, d: Duration);
    /// The time is up on battery: the UI saves, quits the game and powers off, the screen dark. The end of this sleep.
    /// `watch`: this sleep's, so someone who comes while the switch-off goes on still wakes it (`Sleep::shut_down_for`).
    fn switch_off(&mut self, plan: crate::auto_off::Plan, watch: Watch);
}

/// How the save before a deep sleep ended (`DeepSteps::save`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Saved {
    /// A new version of the state, confirmed on the card.
    Ok,
    NoGame,
    /// RetroArch and other programs have no save that could be asked for: the game only stays in memory.
    Unsupported,
    /// The game can save for a sleep, and this time it didn't, or didn't confirm it.
    Failed,
}

impl Saved {
    /// Whether the spot survives a power off.
    fn safe(self) -> bool {
        matches!(self, Saved::Ok | Saved::NoGame)
    }

    fn words(self) -> &'static str {
        match self {
            Saved::Ok => "ok",
            Saved::NoGame => "none (no game)",
            Saved::Unsupported => "none (this emulator has no save for sleep)",
            Saved::Failed => "failed (the game stays in memory; a power loss falls back to its last save)",
        }
    }
}

/// `DeepSteps::save` and its line in the trail.
fn save_noted(s: &mut impl DeepSteps) -> Saved {
    let saved = s.save();
    s.trail(&format!("sleep: saved {}", saved.words()));
    saved
}

/// What says a person is there, from before a suspend to its wake (`deep_sequence`): the power key pressed, or on a
/// real clamshell the lid opened. A clamshell put away closed and opened later wakes from the lid's own wakeup
/// interrupt; past the switch-off time that wake must never power off in the player's hands. The lid is looked at two
/// ways, as an event can be lost across the suspend: an opening read by the pad thread, and the lid's level now, which
/// counts only when it was closed at the suspend (a Pocket put to sleep open, by the power key or the timers, and
/// woken by its alarm with the lid still open is nobody there).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Watch {
    presses: u64,
    lid_opens: u64,
    lid_was_closed: bool,
}

/// What `Watch` reads: the deep sleep's steps, and the switch-off's own thread after it (`SysSigns`).
trait Signs {
    fn ui_input(&self) -> bool;
    fn presses(&mut self) -> u64;
    fn openings(&mut self) -> u64;
    fn lid_now(&mut self) -> Option<bool>;
}

impl<T: DeepSteps> Signs for T {
    fn ui_input(&self) -> bool { self.deep_input() }
    fn presses(&mut self) -> u64 {
        self.power_presses()
    }
    fn openings(&mut self) -> u64 {
        self.lid_opens()
    }
    fn lid_now(&mut self) -> Option<bool> {
        self.lid_closed()
    }
}

/// The pad thread's power key presses so far.
#[cfg(not(test))]
fn live_power_presses() -> u64 {
    POWER_KEY_PRESSES.load(Ordering::SeqCst)
}

/// The pad thread's lid openings so far, on a real clamshell only (`on_clamshell`); 0 elsewhere.
#[cfg(not(test))]
fn live_lid_opens() -> u64 {
    on_clamshell(crate::device::current(), || LID_OPENS.load(Ordering::SeqCst)).unwrap_or(0)
}

/// A real clamshell's lid now (`DeepSteps::lid_closed`). One sysfs search and one open of the lid's event node: on a
/// worker thread, never the UI's.
#[cfg(not(test))]
fn live_lid_closed() -> Option<bool> {
    #[cfg(all(target_os = "linux", feature = "brick"))]
    if crate::baseos::clamshell_host() {
        return crate::baseos::hallkey_closed_now();
    }
    #[cfg(target_os = "linux")]
    return on_clamshell(crate::device::current(), crate::pad::linux::lid_level_now).flatten();
    #[cfg(not(target_os = "linux"))]
    None
}

/// Shared input readings across the UI, suspend and switch-off threads.
struct SysSigns<'a>(&'a System);

impl Signs for SysSigns<'_> {
    fn ui_input(&self) -> bool { self.0.deep_input.load(Ordering::SeqCst) }
    fn presses(&mut self) -> u64 {
        #[cfg(test)]
        let n = self.0.signs.lock().map(|s| s.presses).unwrap_or(0);
        #[cfg(not(test))]
        let n = live_power_presses();
        n
    }
    fn openings(&mut self) -> u64 {
        #[cfg(test)]
        let n = self.0.signs.lock().map(|s| s.lid_opens).unwrap_or(0);
        #[cfg(not(test))]
        let n = live_lid_opens();
        n
    }
    fn lid_now(&mut self) -> Option<bool> {
        #[cfg(test)]
        let lid = self.0.signs.lock().map(|s| s.lid).unwrap_or(None);
        #[cfg(not(test))]
        let lid = live_lid_closed();
        lid
    }
}

/// Tests: what `SysSigns` reads instead of the pad thread's counts and the lid.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default)]
struct TestSigns {
    presses: u64,
    lid_opens: u64,
    lid: Option<bool>,
}

impl Watch {
    /// Capture counters on the UI thread. The worker samples the device node before saving.
    fn at_transition(sys: &System, origin: SuspendOrigin, lid_closed: bool) -> Watch {
        let mut signs = SysSigns(sys);
        Watch { presses: signs.presses(), lid_opens: signs.openings(), lid_was_closed: origin == SuspendOrigin::Lid || lid_closed }
    }

    fn start(s: &mut impl Signs) -> Watch {
        Watch { presses: s.presses(), lid_opens: s.openings(), lid_was_closed: s.lid_now() == Some(true) }
    }

    /// Asleep again in the same deep sleep (a charger, a clock set, a save that failed), nobody there so far: the counts
    /// stay those of the first suspend, and a lid closed at any suspend of it stays closed for the look after the wake,
    /// so a lid opened between two suspends is never taken as the open lid of a Pocket put to sleep open.
    fn again(self, s: &mut impl Signs) -> Watch {
        Watch { lid_was_closed: self.lid_was_closed || s.lid_now() == Some(true), ..self }
    }

    /// Someone is there since `start`, and what says so; None: nobody.
    fn someone(&self, s: &mut impl Signs) -> Option<&'static str> {
        if s.ui_input() {
            Some("input during the transition")
        } else if s.presses() != self.presses {
            Some("the power key")
        } else if s.openings() != self.lid_opens {
            Some("the lid opened")
        } else if self.lid_was_closed && s.lid_now() == Some(false) {
            Some("the lid is open")
        } else {
            None
        }
    }
}

/// A lid reading for `Watch`, only on a real clamshell (`Device::clamshell_lid`): never the RG Rotate's swivel, which is
/// played turned and says nothing about someone being there.
fn on_clamshell<T>(device: &crate::device::Device, read: impl FnOnce() -> T) -> Option<T> {
    device.clamshell_lid().then(read)
}

/// Readings that must all say battery, after the first one, before a switch-off after sleeping (`deep_sequence`).
const SWITCH_OFF_CONFIRMS: u32 = 2;
const SWITCH_OFF_GAP: Duration = Duration::from_secs(2);

/// Deep sleep, in order. What a player sees and hears first comes first after the wake: screen and game do not wait
/// for ROCKNIX's wake hooks (they took seconds of the wake before 2026-10-24), the volume is set right after them
/// (the codec may come back silent, docs/SLEEP.md) and once more when the hooks are done, in case one of them changed
/// it again.
///
/// `plan`: switch off after sleeping (`auto_off`). The RTC alarm goes off when its time is up; a wake before that costs
/// a clock check on its way to the screen. The alarm is cleared after the normal wake starts.
fn deep_sequence(s: &mut impl DeepSteps, mut plan: Option<crate::auto_off::Plan>, mut origin: SuspendOrigin, watch: Watch) {
    use crate::auto_off::Verdict;
    // Watched from before the first save: that save takes its moment, and a lid opened or the power key pressed
    // meanwhile is someone there, never suspended on in their hands.
    let mut watch = watch.again(s);
    // The screen is dark already (`Sleep::light`) and this is the worker's thread: a slow card delays neither.
    let scene = s.scene();
    s.trail(format!("sleep: requested origin={origin:?} {scene}").trim_end());
    save_noted(s);
    // The volume PipeWire has now, also as ROCKNIX's `audio.volume`, which its wake hook reads.
    let volume = s.volume();
    if let Some(v) = volume {
        s.set_volume(v, false);
    }
    let mut first = true;
    // The suspend's end, noted once the screen is on: the card's write must not hold up the wake.
    let mut returned: Option<String> = None;
    let wake = loop {
        // A power off began while this sequence went round again (asleep again on the charger, a clock set): it ends
        // here, without arming or suspending. No `done`: the state is the power off's now.
        if s.shutting_down() {
            println!("sleep: a power off is under way; this deep sleep ends without a suspend");
            return;
        }
        // Someone who came meanwhile (the power key, the lid opened while the game saved, the charger was read or the
        // switch-off's save ran) is woken for, never suspended on in their hands.
        if let Some(who) = watch.someone(s) {
            println!("sleep: {who} {}; awake as always", if first { "while the game saved" } else { "before asleep again" });
            break true;
        }
        first = false;
        watch = watch.again(s);
        let offset = s.wall_offset();
        if let Some(p) = plan {
            let now = s.clock();
            s.alarm(Some(p.secs_left(now)));
        }
        s.close_ui_audio();
        let synced = s.sync_fs();
        s.trail(if synced { "sleep: synced" } else { "sleep: synced (the card didn't finish in time)" });
        if let Some(who) = watch.someone(s) {
            println!("sleep: {who} during sync; awake as always");
            break true;
        }
        let before = s.clock();
        let result = s.suspend(origin, watch);
        let line = format!("sleep: returned result={result:?} after {:.1} s", s.clock() - before);
        if s.shutting_down() {
            s.trail(&line);
            return;
        }
        returned = Some(line);
        let correction = match result {
            SuspendResult::Failed => break watch.someone(s).is_some(),
            SuspendResult::Wake => break true,
            SuspendResult::Slept => None,
            SuspendResult::RtcAlarm { missing } => Some(missing),
        };
        // The press authorises this first suspend only, never an unattended RTC/clock-step re-suspend.
        origin = SuspendOrigin::Other;
        let Some(p) = plan else { break true };
        let now = s.clock();
        if let Some(missing) = correction {
            // Validate the deadline and wall clock even when BOOTTIME needs no correction.
            if watch.someone(s).is_some() || !p.due_with_gap(now, missing, s.wall_offset() - offset) {
                break true;
            }
        } else if !p.due(now) {
            // The wall clock was set or stepped (by hand, NTP) since the alarm was armed: the RTC alarm, a time on that
            // clock, may have gone off early. That is no wake of a player and no new start of the count: a look
            // for a key press, and asleep again for what is left (the plan is unchanged), the screen never on.
            if (s.wall_offset() - offset).abs() > crate::auto_off::CLOCK_STEP_SECS {
                returned.take().iter().for_each(|l| s.trail(l));
                s.settle();
                if watch.someone(s).is_none() {
                    println!("sleep: the clock was set during the suspend; not a wake, asleep again for what is left");
                    continue;
                }
            }
            break true;
        }
        // The alarm (or a wake right at its time): nothing comes on until it is clear that someone is there.
        returned.take().iter().for_each(|l| s.trail(l));
        s.settle();
        let mut someone = watch.someone(s);
        let mut verdict = crate::auto_off::decide(someone.is_some(), s.power());
        // A switch-off cannot be taken back: the reading that says battery is made twice more, a moment apart. The
        // wake hooks can outlast their cap, and a charger's state arrives seconds after the wake.
        for _ in 0..SWITCH_OFF_CONFIRMS {
            if verdict != Verdict::SwitchOff {
                break;
            }
            s.pause(SWITCH_OFF_GAP);
            someone = watch.someone(s);
            verdict = crate::auto_off::decide(someone.is_some(), s.power());
        }
        match verdict {
            Verdict::Wake => {
                println!("sleep: {} at the switch-off time; awake as always", someone.unwrap_or("someone"));
                break true;
            }
            Verdict::SleepOn => {
                println!("sleep: switch-off time, but on the charger (or the battery unread); asleep again");
                let now = s.clock();
                plan = Some(p.again(now));
            }
            // Powered off only with the game's spot saved just now (the game has stood still since the suspend): a
            // save that fails, or an emulator that can't confirm one, must not lose the game. Asleep again without an
            // alarm, as with switch-off Off, until someone wakes it (or the battery runs out, the state from before
            // the suspend still there).
            Verdict::SwitchOff if !save_noted(s).safe() => {
                println!("sleep: switch-off time, but the game's state couldn't be saved; asleep again, no switch-off");
                s.alarm(None);
                plan = None;
            }
            // The save takes its moment: a lid opened or the power key pressed meanwhile is someone there, and the
            // Pocket wakes as always instead of powering off in their hands.
            Verdict::SwitchOff => {
                if let Some(who) = watch.someone(s) {
                    println!("sleep: {who} while the game saved for the switch-off; awake as always");
                    break true;
                }
                s.alarm(None);
                s.switch_off(p, watch);
                return;
            }
        }
    };
    if wake {
        s.resumed();
    }
    returned.take().iter().for_each(|l| s.trail(l));
    // After the screen and the game: an alarm left set must not switch off a Pocket that is awake or dark in light sleep.
    if plan.is_some() {
        s.alarm(None);
    }
    if wake {
        if let Some(v) = volume {
            s.set_volume(v, true);
        }
        s.wait_for_hooks();
        if let Some(v) = volume {
            s.set_volume(v, true);
        }
    }
    s.done(wake);
}

/// The switch-off plan for a deep sleep that starts `now`: the dark spell's own when it has one (kept across failed
/// suspends), a full period on when its time passed while nothing could act, a new one at the spell's first suspend.
fn plan_for_deep(minutes: Option<u32>, before: Option<crate::auto_off::Plan>, now: f64, minute_secs: f64) -> Option<crate::auto_off::Plan> {
    match (minutes, before) {
        (None, _) => None,
        (Some(h), Some(plan)) if plan.minutes == h && plan.at > now => Some(plan),
        (Some(h), Some(plan)) if plan.minutes == h => Some(plan.again(now)),
        (Some(h), _) => Some(crate::auto_off::Plan::new(now, h, minute_secs)),
    }
}

/// Our screen bridge leaves the screen alone from `ask` until this is dropped. One that didn't confirm it gets the `off` all the
/// same, as it may have heard the request late.
struct BridgeQuiet {
    socket: PathBuf,
    said: control::Bridge,
}

impl BridgeQuiet {
    fn ask(socket: Option<&Path>) -> Option<BridgeQuiet> {
        let socket = socket?.to_path_buf();
        let said = control::bridge_quiet(&socket, true, BRIDGE_LIMIT);
        Some(BridgeQuiet { socket, said })
    }
}

impl Drop for BridgeQuiet {
    fn drop(&mut self) {
        control::bridge_quiet(&self.socket, false, BRIDGE_BACK_LIMIT);
    }
}

/// The real steps, on the deep sleep's worker thread.
struct DeepWorker {
    seq: u64,
    attempt: u32,
    inhibitor: &'static str,
    alarm_target: Option<u64>,
    /// The Brick's own card: no PipeWire sink to read or kick (its mixer comes back with the codec).
    #[cfg(feature = "brick")]
    brick_card: bool,
    game: Option<Game>,
    /// The game was stopped by us or by the open pause menu: stopped again after saving.
    stopped: bool,
    /// The pause menu was open.
    menu_open: bool,
    sys: System,
    data_dir: PathBuf,
    tx: Sender<Msg>,
    notify: Arc<dyn Fn() + Send + Sync>,
    own: Arc<AtomicBool>,
    own_asleep: Arc<AtomicU64>,
    t0: Instant,
    hooks_us: Option<u64>,
    volume_us: Option<u64>,
    rtc: crate::auto_off::Rtc,
}

impl DeepSteps for DeepWorker {
    fn save(&mut self) -> Saved {
        media_saved();
        let Some(game) = &self.game else { return Saved::NoGame };
        let saved = match game.kind {
            _ if game.save_for_sleep(self.stopped, &self.sys.autosave_receipt) => Saved::Ok,
            GameKind::PocketCore { .. } | GameKind::Standalone => Saved::Failed,
            GameKind::RetroArch | GameKind::Other => Saved::Unsupported,
        };
        let line = format!("sleep: {} for {} after {:?}", if saved == Saved::Ok { "state saved" } else { "no state saved" }, game.name, self.t0.elapsed());
        if saved == Saved::Failed {
            eprintln!("{line}: the game was asked to and didn't confirm it");
        } else {
            println!("{line}");
        }
        write_resume(&self.data_dir, game);
        saved
    }

    fn trail(&mut self, line: &str) {
        if let Err(e) = crate::shutdown_log::event_within(&self.data_dir, line, TRAIL_LIMIT) {
            eprintln!("sleep: no line in shutdown.log ({e}): {line}");
        }
    }

    fn scene(&self) -> String {
        // The game's system and kind of player, never its name: this log goes into reports.
        let running = self.game.as_ref().map_or("none".to_string(), |g| {
            let player = match g.kind {
                GameKind::PocketCore { .. } => "pocket-core",
                GameKind::RetroArch => "retroarch",
                GameKind::Standalone => "standalone",
                GameKind::Other => "other",
            };
            format!("{}/{player}", g.system)
        });
        format!("seq={} menu_open={} running={running}", self.seq, self.menu_open)
    }

    fn volume(&mut self) -> Option<(u32, bool)> {
        #[cfg(feature = "brick")]
        if self.brick_card || writes_its_own_volume() {
            return None;
        }
        sink_volume()
    }

    fn set_volume(&mut self, (v, muted): (u32, bool), kick: bool) {
        set_volume(v, muted, kick);
        if kick {
            // The first one after the wake is when the sound can be heard again (the log line).
            self.volume_us.get_or_insert_with(crate::trace::now_us);
            crate::trace::step("sleep: volume set");
        }
    }

    fn close_ui_audio(&mut self) {
        crate::ui_sound::close_for_sleep();
    }

    fn sync_fs(&mut self) -> bool {
        sync_filesystems(&self.sys)
    }

    fn deep_input(&self) -> bool {
        self.sys.deep_input.load(Ordering::SeqCst)
    }

    fn suspend(&mut self, origin: SuspendOrigin, watch: Watch) -> SuspendResult {
        self.attempt += 1;
        #[cfg(feature = "brick")]
        let origin_lid = crate::paperplane::host() && origin == SuspendOrigin::Lid;
        #[cfg(feature = "brick")]
        if origin_lid {
            // Clear before the final live switch check. A later opening cancels the radio handoff.
            let _ = std::fs::remove_file("/run/pocket-ui/lid-opened");
        }
        let command = suspend_command(&self.sys.suspend_cmd, origin);
        #[cfg(feature = "brick")]
        let command = if origin_lid { format!("POCKETUI_LID_SLEEP=1 {command}") } else { command };
        let id = format!("seq={}.{} origin={origin:?}", self.seq, self.attempt);
        let before = SuspendSample::read(&self.rtc, SuspendProbe::now());
        let mut handoff = format!("sleep: suspending {id} lid_closed={:?} inhibitor={} {}",
            self.lid_closed(), self.inhibitor, before.describe());
        if let Some(session) = &self.sys.h700_suspend {
            if let Some(settings) = session.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                settings.apply(&mut handoff);
            }
        }
        // Until this returns, the bridge draws nothing: the command switches the panel off under it.
        // Keep synchronous stdout (`println!`) outside the quiet window so a stalled card cannot let the
        // bridge's quiet timer expire before the suspend command runs.
        let bridge = BridgeQuiet::ask(self.sys.bridge.as_deref());
        let quiet_at = Instant::now();
        if let Some(b) = &bridge {
            handoff.push_str(match b.said {
                control::Bridge::Done => " bridge=quiet",
                control::Bridge::Gone => " bridge=none",
                control::Bridge::Silent => " bridge=no-answer",
            });
        }
        crate::trace::step("sleep: suspending");
        // The normal log collector may freeze before its next flush; bounded by shutdown_log's 3 s cap.
        self.trail(&handoff);
        if self.rtc.shut() || watch.someone(self).is_some() {
            self.trail(&format!("sleep: cancelled {id} before command"));
            drop(bridge);
            println!("{handoff}");
            return SuspendResult::Wake;
        }
        // A bridge that may still draw: the panel and the GPU must not go off under it, that freezes the whole Pocket.
        if bridge.as_ref().is_some_and(|b| b.said == control::Bridge::Silent) {
            self.trail(&format!("sleep: not suspended, the screen bridge didn't confirm that it stopped drawing; {id}"));
            drop(bridge);
            println!("{handoff}");
            return SuspendResult::Failed;
        }
        // Re-check freshness of the bridge's quiet confirmation (pocket-fb releases quiet after 90 s awake).
        if bridge.as_ref().is_some_and(|b| b.said == control::Bridge::Done) && quiet_at.elapsed() >= Duration::from_secs(30) {
            self.trail(&format!("sleep: not suspended, bridge quiet expired before command; {id}"));
            drop(bridge);
            println!("{handoff}");
            return SuspendResult::Failed;
        }
        let asked = Instant::now();
        let ended = run_suspend(&command, origin == SuspendOrigin::Lid, self.sys.suspend_limit, self.sys.recover_cmd.as_deref());
        // The panel is on again, by the command itself or by the recovery: the bridge draws before the screen is lit.
        drop(bridge);
        println!("{handoff}");
        if ended == Ran::Stopped {
            // Handed over only: the wake doesn't wait for the card.
            let line = format!("sleep: stopped the suspend command after {:?}; {id}", self.sys.suspend_limit);
            let _ = crate::shutdown_log::event_within(&self.data_dir, &line, Duration::ZERO);
        }
        if ended == Ran::LidReopened {
            // Final: no suspend is still on its way that the kernel's counters could show later.
            self.own_asleep.store(suspended_secs().to_bits(), Ordering::SeqCst);
            return SuspendResult::Wake;
        }
        let ran = ended == Ran::Ok;
        let blocked = custom_block(&command, asked.elapsed());
        let mut probe = SuspendProbe::now();
        #[cfg(feature = "brick")]
        let before = if self.brick_card && ran { SuspendSample { probe: before.probe.past_refused_tries(probe), ..before } } else { before };
        let mut outcome = suspend_outcome(before.probe, probe, blocked);
        while ran && outcome.is_none() && asked.elapsed() < self.sys.suspend_timeout {
            boottime_nap(RESUME_POLL);
            probe = SuspendProbe::now();
            outcome = suspend_outcome(before.probe, probe, blocked);
        }
        let after = SuspendSample::read(&self.rtc, probe);
        self.own_asleep.store(probe.asleep.to_bits(), Ordering::SeqCst);
        let result = after.result(&before, self.alarm_target, ran, blocked);
        // `brick-suspend` answers when it is over, so its "failed" is final: unlike a request to logind, nothing can still
        // suspend later.
        #[cfg(feature = "brick")]
        let result = if self.brick_card && !ran && outcome != Some(true) { SuspendResult::Failed } else { result };
        let line = format!("sleep: returned {id} ran={ran} outcome={outcome:?} lid_closed={:?} {} boottime_delta={:.3} rtc_delta={:?} result={result:?}",
            self.lid_closed(), after.describe(), after.boot - before.boot, after.rtc.delta(&before.rtc));
        if ran {
            println!("{line}");
        } else {
            say_beside(vec![line]);
        }
        if ran && outcome == Some(true) {
            match after.rtc_correction(&before) {
                Some(0.0) => println!("sleep: woke after {:.0} s including hooks; {id}", after.boot - before.boot),
                missing => {
                    let asleep = (probe.asleep - before.probe.asleep).max(0.0) + missing.unwrap_or_default();
                    println!("sleep: woke after {asleep:.0} s asleep; {id}");
                }
            }
        }
        result
    }

    fn resumed(&mut self) {
        let at_us = crate::trace::now_us();
        crate::trace::step("sleep: resumed");
        crate::wifi::resumed();
        let _ = self.tx.send(Msg::Resumed { seq: self.seq, at_us });
        (self.notify)();
        // Off the UI thread (a file on the card): awake, nothing to resume from at the next start.
        clear_resume(&self.data_dir);
    }

    fn wait_for_hooks(&mut self) {
        wait_for_wake_hooks();
        self.hooks_us = Some(crate::trace::now_us());
        crate::trace::step("sleep: wake hooks done");
    }

    fn done(&mut self, restored: bool) {
        #[cfg(feature = "brick")]
        if !restored && self.brick_card && self.game.is_some() {
            clear_resume(&self.data_dir);
        }
        self.own_asleep.store(suspended_secs().to_bits(), Ordering::SeqCst);
        self.own.store(false, Ordering::SeqCst);
        let _ = self.tx.send(Msg::Woke {
            seq: self.seq,
            restored,
            hooks_us: self.hooks_us,
            volume_us: self.volume_us,
        });
        (self.notify)();
    }

    fn clock(&mut self) -> f64 {
        crate::auto_off::clock()
    }

    fn alarm(&mut self, secs: Option<u64>) {
        // Once per run: the virtual device has no RTC.
        static SAID: AtomicBool = AtomicBool::new(false);
        self.alarm_target = None;
        if !self.rtc.set(secs) {
            if secs.is_some() && self.rtc.shut() {
                println!("sleep: a power off is under way; no RTC alarm set");
            } else if secs.is_none() && self.rtc.present() {
                // A clear that fails on a device with an RTC leaves an alarm to go off later: said every time.
                eprintln!("sleep: couldn't clear the RTC alarm; it may go off later");
            } else if !SAID.swap(true, Ordering::SeqCst) {
                eprintln!(
                    "sleep: couldn't set the RTC alarm ({secs:?}) at {}; switching off after sleeping needs it ({})",
                    self.rtc.path().display(),
                    self.rtc.readback()
                );
            }
        } else if let Some(s) = secs {
            self.alarm_target = self.rtc.reading().armed_for(s);
            // Read back at once: which RTC, the alarm it holds, its clock and whether it may wake the system. A Pocket
            // that slept on past its time shows here whether the alarm was ever there.
            println!("sleep: RTC alarm in {s} s (switch off after sleeping; {})", self.rtc.readback());
        }
    }

    fn power_presses(&mut self) -> u64 {
        SysSigns(&self.sys).presses()
    }

    fn lid_opens(&mut self) -> u64 {
        SysSigns(&self.sys).openings()
    }

    fn lid_closed(&mut self) -> Option<bool> {
        SysSigns(&self.sys).lid_now()
    }

    fn settle(&mut self) {
        println!("sleep: the switch-off time is up; the screen stays dark while it decides");
        wait_for_wake_hooks();
        // The pad thread reads a key pressed at the wake within milliseconds of the thaw; this is ample.
        std::thread::sleep(Duration::from_millis(300));
    }

    fn power(&mut self) -> Option<crate::low_battery::Level> {
        crate::low_battery::read(&crate::battery::dir())
    }

    fn wall_offset(&mut self) -> f64 {
        crate::auto_off::wall_offset()
    }

    fn shutting_down(&mut self) -> bool {
        self.rtc.shut()
    }

    fn pause(&mut self, d: Duration) {
        std::thread::sleep(d);
    }

    fn switch_off(&mut self, plan: crate::auto_off::Plan, watch: Watch) {
        self.own.store(false, Ordering::SeqCst);
        let _ = self.tx.send(Msg::SwitchOff { seq: self.seq, minutes: plan.minutes, watch });
        (self.notify)();
    }
}

const RETROARCH_LOAD_WINDOW: Duration = Duration::from_secs(120);

pub struct Sleep {
    pub config: Config,
    screen_only: bool,
    nextui_owned: bool,
    dock_min_screen_off_secs: Option<u32>,
    data_dir: PathBuf,
    sys: System,
    state: State,
    timers: Timers,
    game: Option<Game>,
    /// The RK3326's RetroArch route has no reliable first game frame signal.
    rk3326: bool,
    /// The lid switch turns the screen, it is not a lid (the RG Rotate's swivel, `Model::lid_turns_screen`): `on_lid` sleeps
    /// or only lets the picture turn, as `Config::swivel` says.
    lid_turns: bool,
    /// The swivel's level as its events last said (None until the first, which is the reader's start level, never a close).
    swivel_closed: Option<bool>,
    /// The swivel was closed while awake: it sleeps at this moment if still closed (`SWIVEL_SETTLE`, or later while held).
    swivel_due: Option<Instant>,
    /// Dark because the swivel closed, and it still is: only Power or opening it wakes (a pocket presses the shoulder keys).
    swivel_slept: bool,
    /// `UDC_DIR`, a folder of the tests' own in tests.
    udc_dir: PathBuf,
    /// The pad reader whose swivel level `swivel_closed` is: a new reader's first event is its start level, never a close.
    swivel_source: Option<usize>,
    /// The waiting swivel sleep's hold was logged already (once per hold).
    swivel_hold_said: bool,
    /// A clamshell's lid closed while something must not be interrupted (`Ctx::busy`: an update, install, download or
    /// backup, a game starting or quitting): dark in light sleep, and the lid's suspend comes once that is over and the
    /// Pocket is still dark (`lid_tick`). Never an idle timer's suspend meanwhile.
    lid_held: bool,
    /// Last clamshell level delivered to the UI (also when a screen-off timer later requests deep sleep).
    lid_closed: bool,
    /// When the current game was started (`SWIVEL_LAUNCH_HOLD`).
    game_since: Option<Instant>,
    retroarch_load_until: Option<Instant>,
    /// We stopped the game's processes (not the pause menu).
    stopped_game: bool,
    /// The pause menu was open when sleep began.
    menu_open: bool,
    brightness: Option<u32>,
    woke_at: Option<Instant>,
    /// The battery reached this handheld's warning level (`low_battery::limits`): the app shows it (`take_battery_warning`).
    battery_warning: Option<u8>,
    /// The battery is empty: the game is saved and the device switched off as soon as nothing else is under way.
    battery_empty: bool,
    /// Set when a charger kept the Pocket on at the guard's switch-off: the guard thread starts over at its next reading,
    /// so it asks again should the charger be gone before it ever saw it.
    battery_rearm: Arc<std::sync::atomic::AtomicBool>,
    /// The heat guard said so (°C): saved and switched off as `battery_empty` is.
    #[cfg(feature = "brick")]
    too_hot: Option<u32>,
    /// The critical battery or heat alert came while a power off was under way (`forced_shut_down`).
    forced_while_powering_off: bool,
    /// A requested power off that stayed on because the game's save isn't confirmed, for the app (`take_power_refusal`).
    refusal: Option<Refusal>,
    /// The pause menu has stopped the game's processes now (the last `tick`'s `Ctx::menu_froze`).
    menu_froze: bool,
    /// The game whose requested power off was refused (`Refusal::Ask`) and that hasn't played since (its pause menu still
    /// open), with that power action: the same one asked again goes on (`shut_down`).
    refused_game: Option<(i32, PowerAction)>,
    /// The TrimUI Brick's own card: a dark screen pauses the game (it never plays on unseen), and only the power key wakes it (a
    /// Brick in a bag woke itself on every button and ran its menu until the battery was empty, hot, 03.11.).
    #[cfg(feature = "brick")]
    brick_card: bool,
    /// Back from the Brick's real sleep with the game paused: the app opens the pause menu (`take_menu_after_wake`).
    #[cfg(feature = "brick")]
    menu_after_wake: bool,
    #[cfg(feature = "brick")]
    suspend_failed: bool,
    /// What held the last due idle suspend back (`card_hold`), for one log line per hold.
    #[cfg(feature = "brick")]
    held_by: Option<&'static str>,
    inhibitor: InhibitorSlot,
    force_power_key: bool,
    /// The power button: short press sleeps, long press asks for the power menu (`take_menu_request`).
    power_key: PowerKey,
    menu_requested: bool,
    /// What the power key last did in the open power menu, for the app to take (`take_menu_key`).
    menu_key: Option<crate::powerkey::MenuKey>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    notify: Arc<dyn Fn() + Send + Sync>,
    /// Our own suspend is under way: the clock watcher leaves it to the worker.
    own_suspend: Arc<AtomicBool>,
    /// `suspended_secs().to_bits()` recorded when our own suspend finished, so the watcher never treats it as external.
    own_asleep_base: Arc<AtomicU64>,
    /// Sink volume and mute, read every 15 s while awake (`u32::MAX`: unknown).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    last_volume: Arc<AtomicU32>,
    overlay: Arc<std::sync::Mutex<Option<String>>>,
    /// The number of the last deep sleep: news of an earlier one (its wake hooks still running when the power key
    /// put the device to sleep again) is not this one's.
    deep_seq: u64,
    /// The `Watch` of the deep sleep whose switch-off is about to start (`Msg::SwitchOff`), for `shut_down_for`.
    slept_watch: Option<Watch>,
    /// Held by a deep sleep's worker for its whole run: a second one (asleep again while the first one's wake hooks
    /// still run) waits for it, so two suspends never overlap.
    suspend_turn: Arc<Mutex<()>>,
    /// Awake again since the app last asked (`take_woke`): it draws a new frame (the clock and the battery).
    woke_news: bool,
    /// When the last deep sleep's system was back and the game was told to go on (`trace::now_us`), for the log line.
    resumed_us: u64,
    game_on_us: Option<u64>,
    /// The last screen-on thread (the tests wait for it).
    #[cfg_attr(not(test), allow(dead_code))]
    screen_job: Option<std::thread::JoinHandle<()>>,
    /// When this dark spell switches off (`auto_off`): set at its first suspend, gone when the Pocket wakes.
    auto_off: Option<crate::auto_off::Plan>,
    /// Who asked for the last deep sleep (`SuspendOrigin`: whether a sleep inhibitor may hold it in light sleep).
    deep_origin: Option<SuspendOrigin>,
    rtc: crate::auto_off::Rtc,
    /// Where the battery is read (`battery::dir`): by the light-sleep switch-off, fresh at the moment of deciding.
    battery_dir: PathBuf,
    /// What the last switch-off after sleeping left for this start (`take_switched_off`).
    switched_off: Option<crate::auto_off::Note>,
    /// What the last switch-off at an empty battery left for this start (`take_switched_off`, `low_battery::EmptyNote`).
    battery_empty_note: Option<crate::low_battery::EmptyNote>,
    /// Dark with the game going on (`screen_off_now`): no pause to undo, no sleep by the timers.
    dark_game: bool,
    /// Dark with music of Pocket Media there (`music_dark`): it goes on, and some keys are its own (`on_music_key`).
    dark_music: bool,
    /// A film or music holds the timers off (`media_timers`).
    media_held: bool,
    /// The key for the music that came while it was dark (`take_music_key`).
    music_key: Option<Button>,
    /// The key that woke the screen from there: its release is part of that.
    woke_with: Option<Button>,
    /// The power menu's Restart pocket-ui is through (game saved and quit): the app ends with exit code 0 and the
    /// launcher starts it again (`take_restart`).
    restart: bool,
}

impl Sleep {
    /// `notify` wakes the app's event loop when a worker has news (then call `tick`).
    #[cfg(not(feature = "brick"))]
    pub fn new(data_dir: PathBuf, notify: Arc<dyn Fn() + Send + Sync>) -> Sleep {
        let mut sleep = Sleep::build(data_dir, System::from_env(), notify, InhibitorSlot::take_soon());
        sleep.sys.recover();
        // Switched off after sleeping: the backlight was 0 then. One small file, and only that start finds one.
        sleep.switched_off = crate::auto_off::take_note(&sleep.data_dir);
        sleep.battery_empty_note = crate::low_battery::take_empty_note(&sleep.data_dir);
        if let Some(level) = sleep.switched_off.as_ref().and_then(|n| n.brightness).filter(|_| sleep.sys.screen_dark()) {
            println!("sleep: switched off dark after sleeping; the screen on again");
            sleep.sys.screen_on_now(Some(level));
        }
        #[cfg(target_os = "linux")]
        sleep.spawn_watcher();
        if shelf_battery_guard_runs(cfg!(all(target_os = "android", feature = "handheld"))) {
            sleep.spawn_battery_guard();
        }
        sleep.spawn_rtc_check();
        sleep
    }

    #[cfg(feature = "brick")]
    pub fn new(data_dir: PathBuf, notify: Arc<dyn Fn() + Send + Sync>) -> Sleep {
        let nextui_owned = { #[cfg(feature = "brick")] { crate::device::brick() } #[cfg(not(feature = "brick"))] { false } };
        // dArkOS uses an exclusive evdev power-key grab instead of a logind inhibitor (docs/DARKOS.md). BaseOS has no logind
        // either (pocket-ui reads the key itself, `POCKETUI_POWER_KEY`): no `systemd-inhibit` that can only fail.
        let host_power_key = owns_power_key(nextui_owned);
        let mut sleep = Sleep::build(data_dir, System::from_env(), notify, InhibitorSlot::take_soon_unless(host_power_key));
        sleep.sys.recover();
        // Switched off after sleeping: the backlight was 0 then. One small file, and only that start finds one.
        sleep.switched_off = crate::auto_off::take_note(&sleep.data_dir);
        sleep.battery_empty_note = crate::low_battery::take_empty_note(&sleep.data_dir);
        if let Some(level) = sleep.switched_off.as_ref().and_then(|n| n.brightness).filter(|_| sleep.sys.screen_dark()) {
            println!("sleep: switched off dark after sleeping; the screen on again");
            sleep.sys.screen_on_now(Some(level));
        }
        #[cfg(target_os = "linux")]
        sleep.spawn_watcher();
        if battery_guard_runs(nextui_owned, crate::brick_profile::standalone()) {
            sleep.spawn_battery_guard();
        }
        // The heat guard stays off on every Brick for now (`nextui_owned` is any Brick here): it has never run on the
        // device, and its limits (80 °C in play) wait for a measurement of the CPU's real temperature in PS1 and N64 games
        // on the Brick (decision 24.11.2026, feature-1124/BATTERY-PLAN.md), so it can't switch a game off by surprise.
        if !nextui_owned {
            #[cfg(feature = "brick")]
            if sleep.brick_card {
                sleep.spawn_heat_guard();
            }
        }
        sleep.spawn_rtc_check();
        sleep
    }

    /// A `--snapshot`'s or a bench's sleep: the timers and settings alone, nothing of the device. No backlight or panel
    /// (a dark screen stays dark, its note stays), no suspend or power command, no logind inhibitor, the switched-off
    /// note not taken, no watcher, battery guard or RTC check: a picture of a page beside a running pocket-ui must not
    /// wake, suspend or switch off the device it runs on (a bench on the RG35XX Plus lit its sleeping screen, 14.11.2026).
    pub fn offline(data_dir: PathBuf, notify: Arc<dyn Fn() + Send + Sync>) -> Sleep {
        let mut sys = System::new(None, "true".into(), false);
        sys.poweroff_cmd = "true".into();
        sys.reboot_cmd = "true".into();
        sys.bootloader_cmd = "true".into();
        sys.dark_file = data_dir.join("offline-dark-note");
        Sleep::build(data_dir, sys, notify, InhibitorSlot::Have(None))
    }

    /// An alarm a run before this one left armed is cleared (and the RTC's state logged) on a thread of its own: a start
    /// does not wait for the RTC (`auto_off::check_at_start`).
    fn spawn_rtc_check(&self) {
        let (rtc, data_dir) = (self.rtc.clone(), self.data_dir.clone());
        let _ = std::thread::Builder::new().name("rtc-check".into()).spawn(move || {
            crate::auto_off::check_at_start(&rtc, &data_dir);
        });
    }

    /// Screen off / Sleep after as timers (with optional Auto-Dock minimum screen-off floor in seconds).
    fn times(nextui_owned: bool, config: &Config, dock_min_secs: Option<u32>) -> (Option<Duration>, Option<Duration>) {
        if nextui_owned {
            return (None, None);
        }
        let screen_off = config.screen_off.map(|secs| {
            let eff = match dock_min_secs {
                Some(min_s) if secs > 0 => secs.max(min_s),
                _ => secs,
            };
            scaled_secs(eff)
        });
        (screen_off, config.sleep_after.map(|m| minute() * m))
    }

    /// The state alone: no threads, no inhibitor, nothing read but the settings (`new` adds those; the tests don't).
    #[cfg(not(feature = "brick"))]
    fn build(data_dir: PathBuf, sys: System, notify: Arc<dyn Fn() + Send + Sync>, inhibitor: InhibitorSlot) -> Sleep {
        // Android's handheld view (android/handheld): Android owns the screen and sleep, as NextUI does on the Brick. Without
        // this the idle timers went "dark" behind a lit screen and the next press only woke it (Odin, 12.11.2026).
        Sleep::build_on(cfg!(all(target_os = "android", feature = "handheld")), data_dir, sys, notify, inhibitor)
    }

    #[cfg(feature = "brick")]
    fn build(data_dir: PathBuf, sys: System, notify: Arc<dyn Fn() + Send + Sync>, inhibitor: InhibitorSlot) -> Sleep {
        // The Brick with NextUI's card: NextUI owns sleep. Its own card is ours: the idle timers run (they did not, and a Brick woken in a
        // bag stayed on until the battery was empty, 03.11.).
        Sleep::build_on({ #[cfg(feature = "brick")] { crate::device::brick() && !crate::brick_profile::standalone() } #[cfg(not(feature = "brick"))] { false } }, data_dir, sys, notify, inhibitor)
    }

    /// NextUI owns the idle timers on its card; standalone cards use ours.
    fn build_on(nextui_owned: bool, data_dir: PathBuf, sys: System, notify: Arc<dyn Fn() + Send + Sync>, inhibitor: InhibitorSlot) -> Sleep {
        let config = Config::load(&data_dir);
        #[cfg(feature = "brick")]
        crate::sleep_settings::note_power_button(&config);
        let (tx, rx) = channel();
        let (light_after, deep_after) = Sleep::times(nextui_owned, &config, None);
        Sleep {
            screen_only: crate::device::current().screen_off_only(),
            nextui_owned,
            dock_min_screen_off_secs: None,
            timers: Timers {
                light_after,
                deep_after,
                last_input: Instant::now(),
                light_since: None,
                failures: 0,
            },
            config,
            data_dir,
            sys,
            state: State::Awake,
            game: None,
            rk3326: crate::device::current().model.is_some_and(|m| m.is_rk3326()),
            lid_turns: crate::device::current().lid_turns_screen(),
            swivel_closed: None,
            swivel_due: None,
            swivel_slept: false,
            udc_dir: PathBuf::from(UDC_DIR),
            swivel_source: None,
            swivel_hold_said: false,
            lid_held: false,
            lid_closed: false,
            game_since: None,
            retroarch_load_until: None,
            stopped_game: false,
            menu_open: false,
            brightness: None,
            woke_at: None,
            battery_warning: None,
            battery_empty: false,
            battery_rearm: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            #[cfg(feature = "brick")]
            too_hot: None,
            forced_while_powering_off: false,
            refusal: None,
            menu_froze: false,
            refused_game: None,
            #[cfg(feature = "brick")]
            brick_card: crate::device::brick() && crate::brick_profile::standalone(),
            #[cfg(feature = "brick")]
            menu_after_wake: false,
            #[cfg(feature = "brick")]
            suspend_failed: false,
            #[cfg(feature = "brick")]
            held_by: None,
            inhibitor,
            force_power_key: std::env::var_os("POCKETUI_POWER_KEY").is_some(),
            power_key: PowerKey::default(),
            menu_requested: false,
            menu_key: None,
            tx,
            rx,
            notify,
            own_suspend: Arc::new(AtomicBool::new(false)),
            own_asleep_base: Arc::new(AtomicU64::new(suspended_secs().to_bits())),
            last_volume: Arc::new(AtomicU32::new(u32::MAX)),
            overlay: Arc::new(std::sync::Mutex::new(None)),
            deep_seq: 0,
            slept_watch: None,
            suspend_turn: Arc::new(Mutex::new(())),
            woke_news: false,
            resumed_us: 0,
            game_on_us: None,
            screen_job: None,
            auto_off: None,
            deep_origin: None,
            rtc: crate::auto_off::Rtc::from_env(),
            battery_dir: crate::battery::dir(),
            switched_off: None,
            battery_empty_note: None,
            dark_game: false,
            dark_music: false,
            media_held: false,
            music_key: None,
            woke_with: None,
            restart: false,
        }
    }

    /// The heat guard (`heat`): the CPU's temperature every `heat::EVERY` on a thread of its own; enough readings in a row at or over the
    /// limit (dark or in play, `heat::limits`) say "too hot".
    #[cfg(feature = "brick")]
    fn spawn_heat_guard(&self) {
        let (tx, notify) = (self.tx.clone(), self.notify.clone());
        let _ = std::thread::Builder::new().name("heat-guard".into()).spawn(move || {
            let Some(zone) = crate::heat::cpu_zone(std::path::Path::new("/")) else { return };
            let (dark_c, play_c) = crate::heat::limits(&zone);
            println!("heat: guard on {} (switch-off dark at {dark_c} °C, in play at {play_c} °C)", zone.display());
            let mut over = 0;
            loop {
                let dark = crate::heat::dark();
                let (limit, need) = if dark { (dark_c, crate::heat::CONFIRM_DARK) } else { (play_c, crate::heat::CONFIRM_PLAY) };
                match crate::heat::read_c(&zone) {
                    Some(c) if c >= limit => over += 1,
                    _ => over = 0,
                }
                if over >= need {
                    let c = crate::heat::read_c(&zone).unwrap_or(limit);
                    eprintln!("heat: the CPU at {c} °C, {over} readings at or over {limit} °C ({})", if dark { "dark" } else { "in play" });
                    if tx.send(Msg::Hot(c)).is_err() {
                        return;
                    }
                    notify();
                    return;
                }
                std::thread::sleep(crate::heat::EVERY);
            }
        });
    }

    /// Reads the battery every `low_battery::EVERY` on a thread of its own and reports a crossing of the warning or
    /// the critical level (`low_battery`). Nothing without a battery (the virtual device without its mock).
    fn spawn_battery_guard(&self) {
        let (tx, notify, rearm) = (self.tx.clone(), self.notify.clone(), self.battery_rearm.clone());
        // Even the first reading is the thread's: nothing of this on the UI thread at start.
        let _ = std::thread::Builder::new().name("battery-guard".into()).spawn(move || {
            let dir = crate::battery::dir();
            if !dir.is_dir() {
                return;
            }
            let model = crate::device::current().model;
            // This handheld's levels: 10 % / 5 % on the RG Rotate, 5 % / 2 % elsewhere (`low_battery::limits_for`).
            let limits = crate::low_battery::limits_for(model);
            let mut guard = crate::low_battery::Guard::new(limits);
            loop {
                if rearm.swap(false, std::sync::atomic::Ordering::SeqCst) {
                    guard = crate::low_battery::Guard::new(limits);
                }
                let level = crate::low_battery::read_for_guard(&dir, model);
                if let Some(alert) = guard.observe_reading(level) {
                    if tx.send(Msg::Battery(alert)).is_err() {
                        return;
                    }
                    notify();
                }
                std::thread::sleep(crate::low_battery::EVERY);
            }
        });
    }

    /// The last start was a switch-off after sleeping: what to say once ("Switched off after 3 h asleep to save the
    /// battery.").
    pub fn take_switched_off(&mut self) -> Option<String> {
        let empty = self.battery_empty_note.take();
        self.switched_off.take().map(|n| n.text()).or_else(|| empty.map(|n| n.text()))
    }

    /// The battery fell to the warning level: true once per crossing, with the percentage.
    pub fn take_battery_warning(&mut self) -> Option<u8> {
        self.battery_warning.take()
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// A clamshell's lid is closed, as far as its events said. The app can still be awake then: while logind handles the
    /// lid, and until the event that opens it has arrived.
    pub fn lid_is_closed(&self) -> bool {
        self.lid_closed
    }

    /// Until when a button press is still swallowed because the screen has just come on (`quiet_after_wake`); None when
    /// presses count. The status file says `sleep=waking` until then (`app_where`).
    pub fn quiet_until(&self, now: Instant) -> Option<Instant> {
        self.woke_at.map(|t| t + WAKE_QUIET).filter(|&t| t > now)
    }

    /// Wakes the screen from light sleep without a button (the command FIFO's `wake`, for test helpers that must never
    /// press a key a page could take). True when it was dark; false, and nothing done, when awake, in deep sleep or
    /// powering off. An already-awake process also repairs an unexpectedly dark panel.
    pub fn wake_from_light(&mut self, by: &str) -> bool {
        if self.state == State::Awake && self.sys.screen_dark() {
            self.screen_job = self.sys.screen_on_soon(self.brightness);
            return true;
        }
        if self.state != State::Light {
            return false;
        }
        self.wake_light(by);
        true
    }

    /// Text to show full screen while powering off ("Saving…").
    pub fn overlay(&self) -> Option<String> {
        self.overlay.lock().ok()?.clone()
    }

    /// Nobody can see what the UI paints: the screen is dark (light or deep sleep, a switch-off after sleeping) and no
    /// "Saving…" lights it ([`Sleep::overlay`]). The backlight alone is off then; a compositor or our own bridge takes every
    /// frame all the same, so the UI has to stop by itself. On the web the page never goes dark.
    pub fn unseen(&self) -> bool {
        !cfg!(target_os = "emscripten") && self.state != State::Awake && self.overlay().is_none()
    }

    /// Settings → System → Sleep & power changed: kept, and the timers count with the new times from now.
    pub fn set_config(&mut self, config: Config) {
        let config = config.for_card(self.screen_only, self.own_card());
        self.config = config;
        #[cfg(feature = "brick")]
        crate::sleep_settings::note_power_button(&config);
        self.config.save(&self.data_dir);
        (self.timers.light_after, self.timers.deep_after) = Sleep::times(self.nextui_owned, &config, self.dock_min_screen_off_secs);
        self.timers.last_input = Instant::now();
    }

    /// Non-destructive Auto-Dock idle screen-off floor: stretches short handheld timeouts while docked
    /// without mutating `sleep.json` on disk. Passing `None` restores the exact handheld timer.
    pub fn set_dock_screen_off_min(&mut self, min_secs: Option<u32>) {
        if self.dock_min_screen_off_secs == min_secs {
            return;
        }
        self.dock_min_screen_off_secs = min_secs;
        (self.timers.light_after, self.timers.deep_after) = Sleep::times(self.nextui_owned, &self.config, min_secs);
        self.timers.last_input = Instant::now();
    }

    pub fn game_started(&mut self, game: Game) {
        let now = Instant::now();
        self.retroarch_load_until = (self.rk3326 && game.kind == GameKind::RetroArch).then_some(now + RETROARCH_LOAD_WINDOW);
        self.game = Some(game);
        self.game_since = Some(now);
        self.timers.last_input = now;
    }

    pub fn game_ended(&mut self) {
        if self.retroarch_load_until.take().is_some() {
            self.timers.last_input = Instant::now();
        }
        self.game = None;
        self.stopped_game = false;
        // A game that ended by itself behind the dark screen: from now on it is light sleep, Sleep after counting.
        if std::mem::take(&mut self.dark_game) && self.state == State::Light {
            self.timers.light_since = Some(Instant::now());
        }
    }

    /// The RK3326 route has no reliable signal for the first frame. Allow loading time,
    /// then count idle time from the end of that window or the last pad input, whichever is later.
    fn retroarch_loading(&mut self, ctx: Ctx, now: Instant) -> Option<Instant> {
        if self.state != State::Awake || ctx.menu_open { return None; }
        let until = self.retroarch_load_until?;
        if now < until { return Some(until); }
        self.retroarch_load_until = None;
        self.timers.last_input = self.timers.last_input.max(until);
        None
    }

    /// Whether idle goes on from light sleep to a suspend. Failed suspends no longer stop it (they are retried with
    /// longer waits, `Timers::deep_wait`); the low-battery guard covers a device that stays dark anyway.
    #[cfg(test)]
    fn auto_suspend(&self) -> bool {
        self.suspends_from_idle() && !self.marker_holds()
    }

    /// The TrimUI handhelds' own card (`brick_card`); false everywhere else.
    fn own_card(&self) -> bool {
        #[cfg(feature = "brick")]
        return self.brick_card;
        #[cfg(not(feature = "brick"))]
        false
    }

    /// No suspend of any kind here, only the screen off (`Device::screen_off_only`). The TrimUI card is screen-only as a
    /// device, but it has a real sleep of its own (`brick-suspend`).
    fn never_suspends(&self) -> bool {
        self.screen_only && !self.own_card()
    }

    /// Whether this handheld goes on from light sleep to a suspend at all, testing markers aside: not screen-off-only, not
    /// where the host's card or Android owns sleep, not an env-only test run.
    fn suspends_from_idle(&self) -> bool {
        !self.never_suspends() && !self.nextui_owned && std::env::var_os("POCKETUI_NO_AUTOSUSPEND").is_none()
    }

    /// Whether a counting `no-autosuspend` marker holds idle deep sleep off here (one read of the marker files).
    fn marker_holds(&self) -> bool {
        self.suspends_from_idle() && no_autosuspend(&self.data_dir, Path::new("/storage/.config/pocket-ui"))
    }

    /// When to look again while light sleep is held only by a counting marker (`MARKER_RECHECK`, `held` from the same
    /// read that held the suspend off): it stops counting a day after its last touch, and nothing else would wake the
    /// timers on a dark screen. None with Sleep after set to Never (no suspend to come back to, unless one asked for failed).
    fn marker_recheck_for(&self, held: bool, now: Instant) -> Option<Instant> {
        (held && self.state == State::Light && !self.dark_game && self.timers.deep_wait().is_some()).then(|| now + MARKER_RECHECK)
    }

    /// When to look again while something under way (`Ctx::busy`) holds a dark screen back from its suspend.
    fn busy_recheck(&self, ctx: Ctx, now: Instant) -> Option<Instant> {
        (ctx.busy && self.state == State::Light && !self.dark_game && self.suspends_from_idle() && self.timers.deep_wait().is_some())
            .then(|| now + HOLD_RECHECK)
    }

    /// Why the TrimUI card's dark screen does not sleep yet although Sleep after is over: on the charger there is no battery to
    /// save, and its Wi-Fi goes off in the suspend, which would cut a download off half way. None: nothing holds it.
    #[cfg(feature = "brick")]
    fn card_hold(&self) -> Option<&'static str> {
        if !self.brick_card {
            None
        } else if crate::low_battery::read(&self.battery_dir).is_some_and(|level| level.external_power) {
            Some("on the charger")
        } else if crate::optional_data::running() {
            Some("a download is under way")
        } else {
            None
        }
    }

    #[cfg(test)]
    fn marker_recheck(&self, now: Instant) -> Option<Instant> {
        self.marker_recheck_for(self.marker_holds(), now)
    }

    /// Whether a persistent `no-autosuspend` marker file holds idle deep sleep off on a handheld that would otherwise
    /// suspend. Screen-off-only handhelds and env-only test runs (`POCKETUI_NO_AUTOSUSPEND`) stay quiet.
    pub fn autosuspend_marker(&self) -> bool {
        autosuspend_marker_at(self.never_suspends(), self.nextui_owned, &self.data_dir, Path::new("/storage/.config/pocket-ui"))
    }

    /// pocket-ui handles the power key: logind's handling is inhibited (or forced for tests).
    pub fn power_key_ours(&mut self) -> bool {
        self.force_power_key || { #[cfg(feature = "brick")] { crate::darkos::host() } #[cfg(not(feature = "brick"))] { false } } || self.inhibitor.get().is_some_and(Inhibitor::held)
    }

    /// Every pad event goes through here first. Returns true when it was sleep's (it woke the device,
    /// started sleep, or arrived while asleep) and must not reach the UI or the menu.
    pub fn on_pad(&mut self, e: &PadEvent, ctx: Ctx) -> bool {
        if self.state == State::Deep && (matches!(e, PadEvent::Button { button: Button::Power, pressed: true, .. })
            || (!self.lid_turns && matches!(e, PadEvent::Lid { closed: false, .. }))) {
            self.sys.deep_input.store(true, Ordering::SeqCst);
        }
        if let PadEvent::Lid { closed, source } = *e {
            // The RG Rotate: a reader's first event (a new source) is the level it read at its start (`pad::lid_at_start`),
            // also after a restart with the swivel closed in the gap: no closing edge.
            if self.lid_turns && self.swivel_source.replace(source) != Some(source) {
                self.swivel_closed = None;
            }
            return self.on_lid(closed, ctx);
        }
        let now = Instant::now();
        let guarded = self.woke_at.is_some_and(|t| now < t + WAKE_GUARD);
        match self.state {
            State::Deep | State::PoweringOff => true,
            State::Light if self.dark_music && !self.swivel_slept => self.on_music_key(e),
            // Dark because the RG Rotate's swivel closed, still closed: only the power key wakes it (the D-pad and face
            // buttons are under the screen; a shoulder key pressed in a pocket must not light it up).
            State::Light if self.swivel_slept && !matches!(e, PadEvent::Button { button: Button::Power, pressed: true, .. }) => true,
            // The Brick's own card: dark, only the power key wakes it (as a phone does); every other press is swallowed.
            #[cfg(feature = "brick")]
            State::Light if self.brick_card && !matches!(e, PadEvent::Button { button: Button::Power, pressed: true, .. }) => true,
            // The volume keys stay ROCKNIX's; they don't wake the screen.
            State::Light
                if is_input(e)
                    && !matches!(
                        e,
                        PadEvent::Button {
                            button: Button::VolUp | Button::VolDown,
                            ..
                        }
                    ) =>
            {
                self.wake_light(&wake_reason(e));
                true
            }
            // Releases and small stick drift while dark.
            State::Light => true,
            State::Awake if matches!(e, PadEvent::Button { button, pressed: false, .. } if self.woke_with == Some(*button)) => {
                self.woke_with = None;
                true
            }
            State::Awake if quiet_after_wake(self.woke_at, now, e) => {
                println!("sleep: ignored {} right after waking", wake_reason(e));
                true
            }
            State::Awake => {
                if is_input(e) {
                    self.timers.last_input = now;
                    // A press with the swivel closed: someone plays it turned; a swivel sleep still waiting is off.
                    if self.swivel_due.take().is_some() {
                        println!("sleep: a press with the swivel closed, no swivel sleep");
                    }
                }
                let step = match e {
                    PadEvent::Button {
                        button: Button::Power,
                        pressed: true,
                        source,
                    } => {
                        let gate = Gate {
                            ours: self.power_key_ours(),
                            guarded,
                            menu_open: ctx.power_menu,
                        };
                        // For the hand test (R36S 20.11.2026 #16, held power key slept): which device, and whose key it is.
                        println!("sleep: power key down (input {source}, {})", if gate.ours { "ours" } else { "left to logind" });
                        self.power_key.press(*source, now, gate)
                    }
                    PadEvent::Button {
                        button: Button::Power,
                        pressed: false,
                        source,
                    } => {
                        let held = self.power_key.held_for(now);
                        let step = self.power_key.release(*source, now);
                        if let Some(held) = held {
                            println!("sleep: power key up (input {source}) after {} ms: {step:?}", held.as_millis());
                        }
                        return self.power_step(step, true, ctx);
                    }
                    _ => Step::Pass,
                };
                self.power_step(step, false, ctx)
            }
        }
    }

    /// A key while music plays behind the dark screen: the shoulders are the music's, A and the power key bring the screen back, the
    /// volume keys do what they always do, and every other one does nothing in a pocket. False: it goes on to the rest of the app.
    fn on_music_key(&mut self, e: &PadEvent) -> bool {
        let PadEvent::Button { button, pressed, .. } = *e else { return true };
        match button {
            Button::VolUp | Button::VolDown => return false,
            // It turned the screen off, and who counts it as held has to hear that it went up.
            Button::Select if !pressed => return false,
            _ if !pressed => {}
            Button::L1 | Button::R1 | Button::L2 | Button::R2 => self.music_key = Some(button),
            Button::East | Button::Power => {
                self.woke_with = Some(button);
                self.wake_light(&wake_reason(e));
            }
            _ => {}
        }
        true
    }

    /// L1 or R1: another track. L2 or R2: play or pause.
    pub fn take_music_key(&mut self) -> Option<Button> {
        self.music_key.take()
    }

    /// The Flip 2's lid (docs/SLEEP.md "Lid"): closing it does what the power button's short press does (Settings ›
    /// System › Sleep & power: Sleep by default, or Screen off), opening it wakes a dark screen; from deep sleep the
    /// lid's own wake (the hall sensor is a wakeup source) brings it back the usual way. Only while pocket-ui holds
    /// logind's inhibitor, which on a device with a lid covers `handle-lid-switch` too (`Inhibitor::take`); without
    /// it logind suspends on the lid by itself (ROCKNIX's `HandleLidSwitch=suspend`) and pocket-ui stays out of its
    /// way. Never reaches the UI.
    ///
    /// The RG Rotate's swivel (`Model::lid_turns_screen`) is no lid in the Flip 2's way: the panel's turn is the system's
    /// either way (the T618 card's `lid-rotate` service runs `swaymsg output DSI-1 transform 90/0`), and what closing it
    /// does is Settings › System › Sleep & power › Swivel closed (`on_swivel`).
    fn on_lid(&mut self, closed: bool, ctx: Ctx) -> bool {
        if self.lid_turns {
            return self.on_swivel(closed);
        }
        self.lid_closed = closed;
        if !self.power_key_ours() {
            println!("sleep: lid {}, left to logind", if closed { "closed" } else { "opened" });
            return true;
        }
        match (self.state, closed) {
            (State::Awake, true) => {
                println!("sleep: lid closed");
                self.power_key.cancel();
                match self.config.short_press {
                    // Pocket Media is silent with the lid closed, so there is nothing to stay awake for.
                    ShortPress::ScreenOff if !ctx.media => self.screen_off_now(ctx),
                    ShortPress::Sleep | ShortPress::ScreenOff => self.lid_sleep(ctx),
                }
            }
            (State::Awake, false) => self.timers.last_input = Instant::now(),
            // Dark already (a while without input, or Screen off with the game on): Sleep goes on into deep sleep.
            (State::Light, true) if self.config.short_press == ShortPress::Sleep || ctx.media => {
                println!("sleep: lid closed");
                self.lid_sleep(ctx);
            }
            (State::Light, true) => {}
            (State::Light, false) => self.wake_light("the lid"),
            (State::Deep | State::PoweringOff, _) => {}
        }
        true
    }

    /// A clamshell closed with Short press: Sleep. Deep sleep at once (`SuspendOrigin::Lid`, no logind inhibitor holds
    /// it), unless something must not be interrupted (`Ctx::busy`): then dark in light sleep now, and the suspend once
    /// that is over (`lid_tick`).
    fn lid_sleep(&mut self, ctx: Ctx) {
        let suspends = !self.screen_only || self.power_sleeps();
        if ctx.busy && suspends {
            println!("sleep: lid closed while something must not be interrupted; dark now, the suspend waits for it");
            if self.state == State::Awake {
                self.light(ctx);
            }
            self.lid_held = self.state == State::Light;
            return;
        }
        self.lid_held = false;
        self.sleep_for(ctx, SuspendOrigin::Lid);
    }

    /// A lid's sleep held back by `Ctx::busy` (`lid_held`): the suspend once nothing is busy and it is still dark (a
    /// button or the lid opened woke it, which ends the hold). When to look again.
    fn lid_tick(&mut self, ctx: Ctx) -> Option<Instant> {
        if !self.lid_held {
            return None;
        }
        if self.state != State::Light {
            self.lid_held = false;
            return None;
        }
        if ctx.busy {
            return Some(Instant::now() + LID_RETRY);
        }
        println!("sleep: nothing busy any more with the lid closed; asleep");
        self.lid_held = false;
        self.sleep_for(ctx, SuspendOrigin::Lid);
        None
    }

    /// The RG Rotate's swivel. Swivel closed: Rotate picture (the behaviour before the setting): it neither sleeps nor
    /// darkens nor wakes; pocket-ui only logs it. Sleep (the default, 02.12.2026 "open = wake, close = sleep"):
    /// closed for `SWIVEL_SETTLE` while awake, the screen goes off and the game pauses, the light sleep of a while without
    /// input (`swivel_sleep`); opening it wakes the screen from any light sleep, the game back where it was. Only the
    /// closing edge sleeps: the level a reader reads at its start (`pad::lid_at_start`) and a close after Power woke it
    /// with the swivel still closed leave it awake. Only while pocket-ui holds logind's inhibitor (as for the Flip 2's lid).
    fn on_swivel(&mut self, closed: bool) -> bool {
        let was = self.swivel_closed.replace(closed);
        let sleeps = self.config.swivel == Swivel::Sleep && self.power_key_ours();
        if !closed {
            self.swivel_due = None;
            self.swivel_slept = false;
            self.swivel_hold_said = false;
        }
        if was == Some(closed) {
            return true;
        }
        if !sleeps {
            println!("sleep: swivel {}, the screen turns, no sleep", if closed { "closed" } else { "opened" });
            if self.state == State::Awake {
                self.timers.last_input = Instant::now();
            }
            return true;
        }
        match (self.state, closed, was) {
            (_, true, None) => println!("sleep: swivel closed at start, left awake"),
            (State::Awake, true, Some(false)) => {
                println!("sleep: swivel closed, asleep in {} ms if it stays so", SWIVEL_SETTLE.as_millis());
                self.swivel_due = Some(Instant::now() + SWIVEL_SETTLE);
            }
            (State::Awake, false, _) => self.timers.last_input = Instant::now(),
            // Dark already (a while without input, or Power's Screen off with the game on): the game pauses, and only Power
            // or opening it wakes it now.
            (State::Light, true, _) => {
                println!("sleep: swivel closed while dark");
                self.pause_dark_game();
                self.swivel_slept = true;
            }
            (State::Light, false, _) => self.wake_light("the swivel"),
            _ => {}
        }
        true
    }

    /// Why a swivel sleep waits (Settings › System › Sleep & power › Swivel closed): a game starting or quitting, an update,
    /// install, download or backup (`Ctx::busy`), the first-start setup, a slot save being written, or a test card's USB
    /// network to a computer. None: nothing holds it.
    fn swivel_held(&self, ctx: Ctx) -> Option<&'static str> {
        if ctx.busy {
            Some("something must not be interrupted")
        } else if self.game_since.is_some_and(|t| t.elapsed() < SWIVEL_LAUNCH_HOLD) {
            Some("a game is starting")
        } else if ctx.setup {
            Some("the setup is open")
        } else if ctx.power_menu {
            Some("the power menu is open")
        } else if crate::state_writer::any_pending() {
            Some("a save is being written")
        } else if usb_host_session(&self.udc_dir) {
            Some("a computer is connected over USB")
        } else {
            None
        }
    }

    /// The swivel's sleep when it is due (`on_swivel`): when to look again.
    fn swivel_tick(&mut self, ctx: Ctx) -> Option<Instant> {
        let due = self.swivel_due?;
        let now = Instant::now();
        if self.swivel_closed != Some(true) {
            self.swivel_due = None;
            return None;
        }
        if self.state != State::Awake {
            // Dark by the idle timer while the close settled: it stays a closed swivel's sleep (Power or opening wakes it).
            self.swivel_due = None;
            self.swivel_slept = self.state == State::Light;
            return None;
        }
        if now < due {
            return Some(due);
        }
        if let Some(why) = self.swivel_held(ctx) {
            if !std::mem::replace(&mut self.swivel_hold_said, true) {
                println!("sleep: swivel closed, no sleep yet: {why}");
            }
            // Looked at again in a second, not on every frame of a busy screen.
            self.swivel_due = Some(now + SWIVEL_RETRY);
            return self.swivel_due;
        }
        self.swivel_due = None;
        self.swivel_hold_said = false;
        self.swivel_sleep(ctx);
        None
    }

    /// Dark with the game paused, as after a while without input (`light`, on the RG Rotate a screen-off sleep only), and
    /// pocket-core writes its Auto state in the background, as deep sleep's first step does (`DeepWorker::save`), so a
    /// flat battery or a crash in the dark still continues from here.
    fn swivel_sleep(&mut self, ctx: Ctx) {
        println!("sleep: swivel closed, asleep");
        // `autosave` goes into pocket-core's FIFO before the screen goes dark and before `sleep`, from this thread (a
        // non-blocking write): a core waiting on a swap of the dark output could miss it, and a send from a thread
        // could reach the next game. Only the wait for the new file is on a thread.
        let auto_state = match self.game.as_ref().map(|g| &g.kind) {
            Some(GameKind::PocketCore { auto_state }) => Some(auto_state.clone()),
            _ => None,
        };
        let before = auto_state.as_deref().map(crate::fsutil::stamp);
        let sent = auto_state.is_some() && control::pocket_core("autosave");
        self.light(ctx);
        self.swivel_slept = true;
        if let (true, Some(path), Some(before)) = (sent, auto_state, before) {
            let _ = std::thread::Builder::new().name("swivel-save".into()).spawn(move || {
                let saved = crate::fsutil::wait_new_version(&path, before, Duration::from_secs(10), Duration::from_millis(150), None);
                println!("sleep: swivel: the game's Auto state {}", if saved { "saved" } else { "not confirmed" });
            });
        }
    }

    /// Acts on what the power button just did (see `powerkey`), as Settings → System → Sleep & power says
    /// (`Config::short_press`, `Config::hold`). `released`: the step is the key's release. True when the event is
    /// consumed.
    fn power_step(&mut self, step: Step, released: bool, ctx: Ctx) -> bool {
        match (step, self.config.short_press, self.config.hold) {
            (Step::Pass, ..) => false,
            (Step::Swallow, ..) => true,
            // The open power menu's own steps, whatever the settings say (the pad may be gone: `powerkey`).
            (Step::MenuNext | Step::MenuHeld | Step::MenuRun | Step::MenuRunLate, ..) => {
                let key = match step {
                    Step::MenuNext => crate::powerkey::MenuKey::Next,
                    Step::MenuHeld => crate::powerkey::MenuKey::Held,
                    Step::MenuRunLate => crate::powerkey::MenuKey::RunLate,
                    _ => crate::powerkey::MenuKey::Run,
                };
                println!("sleep: power key in the power menu: {key:?}");
                self.menu_key = Some(key);
                true
            }
            (Step::Short, ShortPress::Sleep, _) => {
                println!("sleep: power key");
                self.sleep_for(ctx, SuspendOrigin::PowerKey);
                true
            }
            (Step::Short, ShortPress::ScreenOff, _) => {
                println!("sleep: power key, screen off");
                self.screen_off_now(ctx);
                true
            }
            (Step::Long, _, Hold::Menu) => {
                println!("sleep: power key held, power menu");
                self.menu_requested = true;
                true
            }
            (Step::LongEnd, _, Hold::Menu) => true,
            // Held to sleep: when the key goes up, so that no release arrives while the system suspends.
            (Step::Long, _, Hold::Sleep) if !released => true,
            (Step::Long | Step::LongEnd, _, Hold::Sleep) => {
                println!("sleep: power key held");
                self.sleep_for(ctx, SuspendOrigin::PowerKey);
                true
            }
        }
    }

    /// The power button was held (or the menu was asked for): true once, then the app opens the power menu.
    pub fn take_menu_request(&mut self) -> bool {
        std::mem::take(&mut self.menu_requested)
    }

    /// The power menu is closed: a power press that began in it is dropped (`PowerKey::forget_menu_press`).
    pub fn power_menu_closed(&mut self) {
        self.power_key.forget_menu_press();
        if matches!(self.menu_key, Some(crate::powerkey::MenuKey::Held | crate::powerkey::MenuKey::Run | crate::powerkey::MenuKey::RunLate)) {
            self.menu_key = None;
        }
    }

    /// The input device that held the power key went away (`app_players` sees the release `pad::Mux` makes up for it):
    /// the press is forgotten, never ended as one (it confirmed a held power menu entry, or slept).
    pub fn power_key_lost(&mut self) {
        println!("sleep: the device holding the power key went away; press forgotten");
        self.power_key.cancel();
        self.menu_key = None;
    }

    /// Whether the power key is ours, without waiting: false while the logind inhibitor is still being taken (the
    /// first moments). For the power menu's hint, asked from the event loop (`power_key_ours` may join a thread).
    pub fn power_key_ours_now(&mut self) -> bool {
        // A taking thread that is done is harvested here (no wait), so the hint shows once the inhibitor is held.
        if matches!(&self.inhibitor, InhibitorSlot::Taking(h) if h.is_finished()) {
            let _ = self.inhibitor.get();
        }
        self.force_power_key
            || { #[cfg(feature = "brick")] { crate::darkos::host() } #[cfg(not(feature = "brick"))] { false } }
            || match &mut self.inhibitor {
                InhibitorSlot::Have(Some(i)) => i.held(),
                _ => false,
            }
    }

    /// What the power key did in the open power menu since the last look (`powerkey::MenuKey`), once.
    pub fn take_menu_key(&mut self) -> Option<crate::powerkey::MenuKey> {
        self.menu_key.take()
    }

    /// A finger on the touch screen. It counts as activity while awake, but never wakes the screen (a touch in
    /// a pocket is no reason to). True when awake.
    pub fn touched(&mut self) -> bool {
        let awake = self.state == State::Awake;
        if awake {
            self.timers.last_input = Instant::now();
        }
        awake
    }

    /// How long no button was pressed and no finger touched the screen, while awake; zero when the screen is off or the
    /// screen goes off exactly when it would have without the show.
    pub fn quiet_for(&self) -> Duration {
        if self.state == State::Awake {
            self.timers.last_input.elapsed()
        } else {
            Duration::ZERO
        }
    }

    /// Call from the event loop's idle hook. Returns when to call again.
    pub fn tick(&mut self, ctx: Ctx) -> Option<Instant> {
        self.menu_froze = ctx.menu_froze;
        // Back in the game (its pause menu closed): a next power off asks again.
        if !ctx.menu_open {
            self.refused_game = None;
        }
        if self.state == State::Awake {
            let step = self.power_key.poll(Instant::now());
            self.power_step(step, false, ctx);
        }
        let swivel = self.swivel_tick(ctx);
        let lid = self.lid_tick(ctx);
        let timers = self.tick_timers(ctx);
        [timers, self.power_key.deadline(), swivel, lid].into_iter().flatten().min()
    }

    #[cfg(not(feature = "brick"))]
    fn tick_timers(&mut self, ctx: Ctx) -> Option<Instant> {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Resumed { seq, at_us } if seq == self.deep_seq && self.state == State::Deep => self.resumed(at_us),
                Msg::Woke { seq, restored, hooks_us, volume_us } if seq == self.deep_seq => self.woke(restored, hooks_us, volume_us),
                // A deep sleep that a newer one overtook (asleep again while its wake hooks still ran): nothing of it is
                // current, and a `wake` for pocket-core now would wake the game of the newer one.
                Msg::Resumed { .. } | Msg::Woke { .. } => {}
                Msg::PowerOffFailed => self.power_off_over(None),
                Msg::PowerOffRefused(r) => self.power_off_over(Some(r)),
                Msg::ExternalWake => {
                    println!("sleep: the system was suspended without us; volume and quantum set again");
                    // No game's battery stretch reaches across that suspend (`battery_history`).
                    crate::battery_history::sleep_boundary();
                    if let Some(Game {
                        kind: GameKind::PocketCore { .. },
                        ..
                    }) = &self.game
                    {
                        control::pocket_core("wake");
                    }
                    self.woke_at = Some(Instant::now());
                    self.timers.last_input = Instant::now();
                }
                Msg::Battery(crate::low_battery::Alert::Low(percent)) => {
                    println!("sleep: battery at {percent} %");
                    // Nobody sees a warning on a dark screen; the critical level still acts.
                    if self.state == State::Awake {
                        self.battery_warning = Some(percent);
                    }
                }
                Msg::Battery(crate::low_battery::Alert::Critical(percent)) => {
                    println!("sleep: battery at {percent} %, saving the game and switching off");
                    self.battery_empty = true;
                    self.forced_while_powering_off |= self.state == State::PoweringOff;
                }
                Msg::SwitchOff { seq, minutes, watch } if seq == self.deep_seq && self.state == State::Deep => {
                    println!("sleep: {minutes} min asleep on battery; saving the game and switching off, the screen dark");
                    self.slept_watch = Some(watch);
                    self.shut_down_for(PowerAction::PowerOff, Why::Slept(minutes));
                }
                Msg::SwitchOff { .. } => {}
                Msg::Restart => self.restart = true,
                Msg::SwitchOffFailed => {
                    // Dark and paused as before, without another try in this dark spell; the low-battery guard still acts.
                    eprintln!("sleep: couldn't switch off after sleeping; staying in light sleep");
                    // The output the switch-off turned on for the game (`output_on_first`) goes off again.
                    if self.sys.dpms {
                        self.brightness = self.sys.screen_off().filter(|l| *l > 0).or(self.brightness);
                    }
                    self.state = State::Light;
                    self.timers.light_since = Some(Instant::now());
                    self.auto_off = None;
                }
                Msg::SwitchOffWoken { game_quit } if self.state == State::PoweringOff => {
                    if game_quit {
                        self.game_ended();
                    }
                    self.wake_light("someone came during the switch-off after sleeping");
                }
                Msg::SwitchOffWoken { .. } => {}
            }
        }
        // Not in the middle of a suspend (it comes back to Light, then this runs) or a power-off already under way.
        if self.battery_empty && matches!(self.state, State::Awake | State::Light) {
            self.battery_empty = false;
            // Read now: the critical reading may be from before a suspend, and a charger plugged in since keeps the
            // Pocket on.
            let during = std::mem::take(&mut self.forced_while_powering_off);
            if crate::low_battery::still_switch_off(crate::low_battery::read(&self.battery_dir)) {
                self.forced_shut_down(Why::BatteryEmpty, during);
                return None;
            }
            println!("sleep: a charger came after the critical battery reading; not switching off");
            self.battery_rearm.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        // Dark in light sleep, suspends failing, on battery, and the time is up: switched off as from deep sleep.
        let light_off = match (self.state, self.auto_off) {
            (State::Light, Some(plan)) => {
                let now = crate::auto_off::clock();
                // Read now, not the battery guard's reading of up to 30 s ago: a charger plugged in just before the
                // deadline must keep the Pocket on (the deep verdict reads fresh too, `DeepWorker::power`).
                if plan.due(now) && crate::auto_off::decide(false, crate::low_battery::read(&self.battery_dir)) == crate::auto_off::Verdict::SwitchOff {
                    println!("sleep: {} min dark on battery (suspends failed); saving the game and switching off", plan.minutes);
                    self.shut_down_for(PowerAction::PowerOff, Why::Slept(plan.minutes));
                    return None;
                }
                // Looked at again then (or a minute on, on the charger, should it be unplugged).
                Some(Instant::now() + Duration::from_secs_f64((plan.at - now).max(60.0)))
            }
            _ => None,
        };
        if let Some(until) = self.retroarch_loading(ctx, Instant::now()) {
            return Some(until);
        }
        if ctx.busy && self.state == State::Awake {
            self.timers.last_input = Instant::now();
        }
        self.media_timers(ctx);
        // A game left running behind the dark screen (`screen_off_now`) is never put to sleep by the timers.
        // One read of the marker for both the suspend decision and the look again (it may stop counting in between).
        let held = self.marker_holds();
        // A lid held back by something busy suspends by `lid_tick` alone, never by the idle timer meanwhile;
        // `ctx.busy` also holds off idle auto-suspend when ScreenOff darkened the screen with no game running.
        let auto_suspend = self.suspends_from_idle() && !held && !self.dark_game && !(self.dark_music && self.media_held) && !self.lid_held && !ctx.busy;
        let (due, next) = self.timers.due(self.state, Instant::now(), auto_suspend);
        // Pocket TV holds only the idle light-sleep transition while within its capped budget;
        // `last_input` is never reset here, so when `screensaver_hold` clears the overdue light sleep fires at once.
        let due = if ctx.screensaver_hold && matches!(due, Some(Due::Light)) {
            None
        } else {
            due
        };
        match due {
            Some(Due::Light) => {
                println!("sleep: light after {:?} without input", self.timers.light_after.unwrap_or_default());
                if ctx.music == Some(true) {
                    self.music_dark();
                    return self.tick(ctx);
                }
                self.light(ctx);
                if held {
                    println!("sleep: auto-suspend is off for testing (no-autosuspend)");
                }
                if self.screen_only {
                    self.tick(ctx) // schedule the screen-off power-off deadline; there is no suspend timer
                } else {
                    let now = Instant::now();
                    earliest(self.timers.due(self.state, now, self.suspends_from_idle() && !held).1, self.marker_recheck_for(held, now))
                }
            }
            Some(Due::Deep) => {
                self.deep(ctx, SuspendOrigin::Idle);
                None
            }
            None => {
                let now = Instant::now();
                earliest(earliest(next, light_off), earliest(self.marker_recheck_for(held, now), self.busy_recheck(ctx, now)))
            }
        }
    }

    #[cfg(feature = "brick")]
    fn tick_timers(&mut self, ctx: Ctx) -> Option<Instant> {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Resumed { seq, at_us } if seq == self.deep_seq && self.state == State::Deep => self.resumed(at_us),
                Msg::Woke { seq, restored, hooks_us, volume_us } if seq == self.deep_seq => self.woke(restored, hooks_us, volume_us),
                // A deep sleep that a newer one overtook (asleep again while its wake hooks still ran): nothing of it is
                // current, and a `wake` for pocket-core now would wake the game of the newer one.
                Msg::Resumed { .. } | Msg::Woke { .. } => {}
                Msg::PowerOffFailed => self.power_off_over(None),
                Msg::PowerOffRefused(r) => self.power_off_over(Some(r)),
                Msg::ExternalWake => {
                    println!("sleep: the system was suspended without us; volume and quantum set again");
                    // No game's battery stretch reaches across that suspend (`battery_history`).
                    crate::battery_history::sleep_boundary();
                    if let Some(Game {
                        kind: GameKind::PocketCore { .. },
                        ..
                    }) = &self.game
                    {
                        control::pocket_core("wake");
                    }
                    self.woke_at = Some(Instant::now());
                    self.timers.last_input = Instant::now();
                }
                Msg::Battery(crate::low_battery::Alert::Low(percent)) => {
                    println!("sleep: battery at {percent} %");
                    // Nobody sees a warning on a dark screen; the critical level still acts.
                    if self.state == State::Awake {
                        self.battery_warning = Some(percent);
                    }
                }
                #[cfg(feature = "brick")]
                Msg::Hot(c) => {
                    self.too_hot = Some(c);
                    self.forced_while_powering_off |= self.state == State::PoweringOff;
                }
                Msg::Battery(crate::low_battery::Alert::Critical(percent)) => {
                    println!("sleep: battery at {percent} %, saving the game and switching off");
                    self.battery_empty = true;
                    self.forced_while_powering_off |= self.state == State::PoweringOff;
                }
                Msg::SwitchOff { seq, minutes, watch } if seq == self.deep_seq && self.state == State::Deep => {
                    println!("sleep: {minutes} min asleep on battery; saving the game and switching off, the screen dark");
                    self.slept_watch = Some(watch);
                    self.shut_down_for(PowerAction::PowerOff, Why::Slept(minutes));
                }
                Msg::SwitchOff { .. } => {}
                Msg::Restart => self.restart = true,
                Msg::SwitchOffFailed => {
                    // Dark and paused as before, without another try in this dark spell; the low-battery guard still acts.
                    eprintln!("sleep: couldn't switch off after sleeping; staying in light sleep");
                    // The output the switch-off turned on for the game (`output_on_first`) goes off again.
                    if self.sys.dpms {
                        self.brightness = self.sys.screen_off().filter(|l| *l > 0).or(self.brightness);
                    }
                    self.state = State::Light;
                    self.timers.light_since = Some(Instant::now());
                    self.auto_off = None;
                }
                Msg::SwitchOffWoken { game_quit } if self.state == State::PoweringOff => {
                    if game_quit {
                        self.game_ended();
                    }
                    self.wake_light("someone came during the switch-off after sleeping");
                }
                Msg::SwitchOffWoken { .. } => {}
            }
        }
        // Not in the middle of a suspend (it comes back to Light, then this runs) or a power-off already under way.
        if self.battery_empty && matches!(self.state, State::Awake | State::Light) {
            self.battery_empty = false;
            // Read now: the critical reading may be from before a suspend, and a charger plugged in since keeps the
            // Pocket on.
            let during = std::mem::take(&mut self.forced_while_powering_off);
            if crate::low_battery::still_switch_off(crate::low_battery::read(&self.battery_dir)) {
                self.forced_shut_down(Why::BatteryEmpty, during);
                return None;
            }
            println!("sleep: a charger came after the critical battery reading; not switching off");
            self.battery_rearm.store(true, std::sync::atomic::Ordering::SeqCst);
            // The heat alert of the same refused power off, waiting just below: it keeps what is left of that one wait
            // instead of a second whole one (before: heat + empty battery + charger waited 25 s more).
            #[cfg(feature = "brick")]
            if self.too_hot.is_some() {
                self.forced_while_powering_off = during;
            }
        }
        #[cfg(feature = "brick")]
        crate::heat::set_dark(self.state != State::Awake);
        #[cfg(feature = "brick")]
        if let Some(c) = self.too_hot.filter(|_| matches!(self.state, State::Awake | State::Light)) {
            self.too_hot = None;
            println!("sleep: the CPU at {c} °C; saving the game and switching off");
            let during = std::mem::take(&mut self.forced_while_powering_off);
            self.forced_shut_down(Why::Hot(c), during);
            return None;
        }
        // Dark in light sleep, suspends failing, on battery, and the time is up: switched off as from deep sleep.
        let light_off = match (self.state, self.auto_off) {
            (State::Light, Some(plan)) => {
                let now = crate::auto_off::clock();
                // Read now, not the battery guard's reading of up to 30 s ago: a charger plugged in just before the
                // deadline must keep the Pocket on (the deep verdict reads fresh too, `DeepWorker::power`).
                if plan.due(now) && crate::auto_off::decide(false, crate::low_battery::read(&self.battery_dir)) == crate::auto_off::Verdict::SwitchOff {
                    println!("sleep: {} min dark on battery (suspends failed); saving the game and switching off", plan.minutes);
                    self.shut_down_for(PowerAction::PowerOff, Why::Slept(plan.minutes));
                    return None;
                }
                // Looked at again then (or a minute on, on the charger, should it be unplugged).
                Some(Instant::now() + Duration::from_secs_f64((plan.at - now).max(60.0)))
            }
            _ => None,
        };
        if let Some(until) = self.retroarch_loading(ctx, Instant::now()) {
            return Some(until);
        }
        if ctx.busy && self.state == State::Awake {
            self.timers.last_input = Instant::now();
        }
        self.media_timers(ctx);
        // A game left running behind the dark screen (`screen_off_now`) is never put to sleep by the timers.
        // One read of the marker for both the suspend decision and the look again (it may stop counting in between).
        let held = self.marker_holds();
        // A lid held back by something busy suspends by `lid_tick` alone, never by the idle timer meanwhile;
        // `ctx.busy` also holds off idle auto-suspend when ScreenOff darkened the screen with no game running.
        let auto_suspend = self.suspends_from_idle() && !held && !self.dark_game && !(self.dark_music && self.media_held) && !self.lid_held && !ctx.busy;
        let (mut due, mut next) = self.timers.due(self.state, Instant::now(), auto_suspend);
        // Read only when the suspend is due (two small files), said once per hold.
        if matches!(due, Some(Due::Deep)) {
            let hold = self.card_hold();
            if let Some(why) = hold {
                if self.held_by != hold {
                    println!("sleep: {why}; dark, no deep sleep yet");
                }
                (due, next) = (None, Some(Instant::now() + HOLD_RECHECK));
            }
            self.held_by = hold;
        }
        // Pocket TV holds only the idle light-sleep transition while within its capped budget;
        // `last_input` is never reset here, so when `screensaver_hold` clears the overdue light sleep fires at once.
        let due = if ctx.screensaver_hold && matches!(due, Some(Due::Light)) {
            None
        } else {
            due
        };
        match due {
            Some(Due::Light) => {
                println!("sleep: light after {:?} without input", self.timers.light_after.unwrap_or_default());
                if ctx.music == Some(true) {
                    self.music_dark();
                    return self.tick(ctx);
                }
                self.light(ctx);
                if held {
                    println!("sleep: auto-suspend is off for testing (no-autosuspend)");
                }
                if self.screen_only {
                    self.tick(ctx) // schedule the screen-off power-off deadline; there is no suspend timer
                } else {
                    let now = Instant::now();
                    earliest(self.timers.due(self.state, now, self.suspends_from_idle() && !held).1, self.marker_recheck_for(held, now))
                }
            }
            Some(Due::Deep) => {
                self.deep(ctx, SuspendOrigin::Idle);
                None
            }
            None => {
                let now = Instant::now();
                earliest(earliest(next, light_off), earliest(self.marker_recheck_for(held, now), self.busy_recheck(ctx, now)))
            }
        }
    }

    /// Awake again since the last call (a light sleep or a deep one): true once. The app draws a frame then, so the
    /// clock and the battery in the corner are those of now, not of when it went dark.
    /// A power off is over and the handheld stays on: it failed, or it was refused (`Refusal`, for the app to ask or say).
    fn power_off_over(&mut self, refusal: Option<Refusal>) {
        if let Ok(mut o) = self.overlay.lock() {
            *o = None;
        }
        self.state = State::Awake;
        crate::battery_history::set_asleep(false);
        self.timers.last_input = Instant::now();
        self.refused_game = match refusal {
            Some(Refusal::Ask { action, .. }) => self.game.as_ref().and_then(|g| g.pgid).map(|g| (g, action)),
            _ => None,
        };
        self.refusal = refusal;
    }

    /// A requested power off that stayed on because the game's progress isn't confirmed on the card: once. The app asks
    /// in the pause menu (`Refusal::Ask`) or says it on the shelf (`Refusal::Ended`).
    pub fn take_power_refusal(&mut self) -> Option<Refusal> {
        self.refusal.take()
    }

    /// The pause menu's "Switch off anyway" (or "Restart anyway") after a `Refusal::Ask`: the same power off, but it goes
    /// on whatever the game's save comes to, and a game that doesn't end is stopped.
    pub fn shut_down_anyway(&mut self, action: PowerAction) {
        self.sys.anyway = true;
        self.shut_down_for(action, Why::Asked);
        self.sys.anyway = false;
    }

    pub fn take_woke(&mut self) -> bool {
        std::mem::take(&mut self.woke_news)
    }

    /// While a film plays, or music in the dark, no timer runs. They begin anew when it ends, is paused or fails.
    fn media_timers(&mut self, ctx: Ctx) {
        self.dark_music &= self.state == State::Light && ctx.music.is_some();
        let holds = match self.state {
            State::Awake => ctx.media_hold,
            State::Light => self.dark_music && ctx.music == Some(true),
            State::Deep | State::PoweringOff => false,
        };
        let over = std::mem::replace(&mut self.media_held, holds) && !holds;
        if holds || over {
            let now = Instant::now();
            match self.state {
                State::Awake => self.timers.last_input = now,
                State::Light => self.timers.light_since = Some(now),
                State::Deep | State::PoweringOff => {}
            }
        }
        if over && self.state == State::Light && self.screen_only {
            self.auto_off = plan_for_deep(self.config.off_after, None, crate::auto_off::clock(), minute().as_secs_f64());
        }
    }

    /// The screen goes off and the music goes on.
    fn music_dark(&mut self) {
        crate::phone_upload::sleeping();
        crate::report_share::sleeping();
        self.power_key.cancel();
        crate::trace::step("sleep: screen off, the music on");
        self.brightness = self.sys.screen_off().filter(|l| *l > 0).or(self.brightness);
        (self.menu_open, self.stopped_game) = (false, false);
        (self.dark_music, self.media_held, self.music_key) = (true, true, None);
        self.state = State::Light;
        self.timers.light_since = Some(Instant::now());
        self.timers.failures = 0;
        self.auto_off = None;
        crate::battery_history::set_asleep(true);
        crate::battery_history::flush_soon();
    }

    /// Screen off, game paused.
    #[cfg(not(feature = "brick"))]
    fn light(&mut self, ctx: Ctx) {
        media_quiet("the device sleeps");
        // Send from your phone closes before the screen goes dark.
        crate::phone_upload::sleeping();
        crate::report_share::sleeping();
        crate::ui_sound::close_for_sleep();
        crate::tape_label::prewarm_stop();
        self.power_key.cancel();
        crate::trace::step("sleep: light");
        // 0 when a screen-on is still under way (asleep again at once): the level from before stays.
        self.brightness = self.sys.screen_off().filter(|l| *l > 0).or(self.brightness);
        self.menu_open = ctx.menu_open;
        if let Some(game) = &self.game {
            if !ctx.menu_open || matches!(game.kind, GameKind::PocketCore { .. }) {
                game.pause();
                self.stopped_game = !ctx.menu_open && !matches!(game.kind, GameKind::PocketCore { .. });
            }
        }
        self.state = State::Light;
        self.timers.light_since = Some(Instant::now());
        self.timers.failures = 0;
        if self.screen_only {
            self.auto_off = plan_for_deep(self.config.off_after, self.auto_off, crate::auto_off::clock(), minute().as_secs_f64());
        }

        // The battery per game doesn't count minutes with the game paused in the dark (`battery_games`).
        crate::battery_history::set_asleep(true);
        crate::battery_history::flush_soon();
        // Nor does Play history: the running game's stretch ends here (`play_log`, a channel send).
        crate::play_log::paused();
    }

    #[cfg(feature = "brick")]
    fn light(&mut self, ctx: Ctx) {
        media_quiet("the device sleeps");
        // Send from your phone closes before the screen goes dark.
        crate::phone_upload::sleeping();
        crate::report_share::sleeping();
        crate::ui_sound::close_for_sleep();
        crate::tape_label::prewarm_stop();
        self.power_key.cancel();
        crate::trace::step("sleep: light");
        let sys = &self.sys;
        let game = &self.game;
        let stopped_game = &mut self.stopped_game;
        self.brightness = pause_and_blank(|| {
            if let Some(game) = game {
                if !ctx.menu_open || matches!(game.kind, GameKind::PocketCore { .. }) {
                    game.pause();
                    *stopped_game = !ctx.menu_open && !matches!(game.kind, GameKind::PocketCore { .. });
                }
            }
        }, || sys.screen_off()).filter(|l| *l > 0).or(self.brightness);
        self.menu_open = ctx.menu_open;
        self.state = State::Light;
        self.timers.light_since = Some(Instant::now());
        self.timers.failures = 0;
        if self.screen_only {
            self.auto_off = plan_for_deep(self.config.off_after, self.auto_off, crate::auto_off::clock(), minute().as_secs_f64());
        }

        // The battery per game doesn't count minutes with the game paused in the dark (`battery_games`).
        crate::battery_history::set_asleep(true);
        crate::battery_history::flush_soon();
        // Nor does Play history: the running game's stretch ends here (`play_log`, a channel send).
        crate::play_log::paused();
    }

    fn wake_light(&mut self, by: &str) {
        println!("sleep: awake ({by})");
        self.power_key.cancel();
        (self.dark_music, self.media_held, self.music_key) = (false, false, None);
        self.swivel_slept = false;
        // The game first (a line into pocket-core's FIFO, or SIGCONT): its next frame is under way while the screen
        // comes on, on a thread of its own, so neither waits for the other or holds this thread.
        if let Some(game) = &self.game {
            game.resume(self.stopped_game);
            self.game_on_us = Some(crate::trace::now_us());
            crate::trace::step("sleep: game on");
        }
        self.screen_job = self.sys.screen_on_soon(self.brightness);
        self.woke_news = true;
        self.sys.deep_input.store(false, Ordering::SeqCst);
        self.stopped_game = false;
        self.state = State::Awake;
        crate::battery_history::set_asleep(false);
        // Play history: the game's next stretch begins (after a suspend, on the day it is now). A game that ran on
        // behind the dark screen never paused its stretch.
        if !std::mem::take(&mut self.dark_game) {
            crate::play_log::resumed();
        }
        self.timers.light_since = None;
        self.timers.last_input = Instant::now();
        self.woke_at = Some(Instant::now());
        // Awake: the next dark spell counts from its own first suspend (`auto_off`).
        self.auto_off = None;
    }

    /// The Brick's own card with Power button: Sleep (Settings › System › Sleep & power): the short press and the quick
    /// settings' Sleep suspend for real (`brick-suspend`), at once. Idle has its own row (Sleep after) and does not ask
    /// this. Everywhere else: never on a screen-only device.
    fn power_sleeps(&self) -> bool {
        #[cfg(feature = "brick")]
        if self.brick_card {
            return self.config.short_press == ShortPress::Sleep;
        }
        false
    }

    /// Back from the Brick's real sleep with the game still paused: true once, then the app opens the pause menu.
    #[cfg(feature = "brick")]
    pub fn take_menu_after_wake(&mut self) -> bool {
        std::mem::take(&mut self.menu_after_wake)
    }

    /// The Brick's suspend failed and the screen came back on: true once for the on-screen message.
    #[cfg(feature = "brick")]
    pub fn take_suspend_failed(&mut self) -> bool {
        std::mem::take(&mut self.suspend_failed)
    }

    /// Deep sleep right away (power key, the quick settings' Sleep).
    pub fn sleep_now(&mut self, ctx: Ctx) {
        self.sleep_for(ctx, SuspendOrigin::Other);
    }

    fn sleep_for(&mut self, ctx: Ctx, origin: SuspendOrigin) {
        if self.screen_only && !self.power_sleeps() {
            self.screen_off_now(ctx);
            return;
        }
        match self.state {
            State::Awake => {
                self.light(ctx);
                self.deep(ctx, origin);
            }
            State::Light => {
                self.pause_dark_game();
                self.deep(ctx, origin);
            }
            State::Deep | State::PoweringOff => {}
        }
    }
    /// The power button's short press set to Screen off (Settings → System → Sleep & power): dark at once. A game
    /// being played (no pause menu open) goes on, its sound too, and the timers never put the Pocket to sleep from
    /// here (`dark_game`); pocket-core stops drawing and keeps the buttons from the game until the screen is back
    /// ("screen off"; its "wake" ends that and hides the button that woke it until it is let go). Other emulators
    /// keep drawing to the dark screen and get every press. Anywhere else (the shelf, the pause menu) it is the
    /// light sleep of a while without input, Sleep after included. Any button but Vol± turns the screen back on.
    #[cfg(not(feature = "brick"))]
    pub fn screen_off_now(&mut self, ctx: Ctx) {
        if self.state != State::Awake {
            return;
        }
        if ctx.music == Some(true) {
            return self.music_dark();
        }
        if self.game.is_none() || ctx.menu_open {

            self.light(ctx);
            return;
        }
        crate::phone_upload::sleeping();
        crate::report_share::sleeping();
        self.power_key.cancel();
        crate::trace::step("sleep: screen off, the game on");
        self.brightness = self.sys.screen_off().filter(|l| *l > 0).or(self.brightness);
        if let Some(Game {
            kind: GameKind::PocketCore { .. },
            ..
        }) = &self.game
        {


            control::pocket_core("screen off");
        }
        self.menu_open = false;
        self.stopped_game = false;
        self.dark_game = true;
        self.state = State::Light;
        self.timers.light_since = Some(Instant::now());
        self.timers.failures = 0;
        if self.screen_only {
            self.auto_off = plan_for_deep(self.config.off_after, self.auto_off, crate::auto_off::clock(), minute().as_secs_f64());
        }

        // The battery per game doesn't count dark minutes: the screen is most of what a game costs. Play history goes
        // on, the game being played.
        crate::battery_history::set_asleep(true);
        crate::battery_history::flush_soon();
    }

    #[cfg(feature = "brick")]
    pub fn screen_off_now(&mut self, ctx: Ctx) {
        if self.state != State::Awake {
            return;
        }
        if ctx.music == Some(true) {
            return self.music_dark();
        }
        // The Brick's own card: dark means the game waits (paused, pocket-core at its lowest clock), never plays on unseen.
        #[cfg(feature = "brick")]
        if self.brick_card {
            println!("sleep: screen off, the game paused");
            self.light(ctx);
            return;
        }
        if self.game.is_none() || ctx.menu_open {

            self.light(ctx);
            return;
        }
        crate::phone_upload::sleeping();
        crate::report_share::sleeping();
        self.power_key.cancel();
        crate::trace::step("sleep: screen off, the game on");
        self.brightness = self.sys.screen_off().filter(|l| *l > 0).or(self.brightness);
        if let Some(Game {
            kind: GameKind::PocketCore { .. },
            ..
        }) = &self.game
        {


            control::pocket_core("screen off");
        }
        self.menu_open = false;
        self.stopped_game = false;
        self.dark_game = true;
        self.state = State::Light;
        self.timers.light_since = Some(Instant::now());
        self.timers.failures = 0;
        if self.screen_only {
            self.auto_off = plan_for_deep(self.config.off_after, self.auto_off, crate::auto_off::clock(), minute().as_secs_f64());
        }

        // The battery per game doesn't count dark minutes: the screen is most of what a game costs. Play history goes
        // on, the game being played.
        crate::battery_history::set_asleep(true);
        crate::battery_history::flush_soon();
    }
    /// A game playing behind the dark screen (`screen_off_now`), as the fan and the quick settings need to know.
    pub fn dark_game(&self) -> bool {
        self.dark_game
    }
    /// A game left running in the dark is paused as light sleep pauses it, before something else (a suspend) starts. Music too.
    fn pause_dark_game(&mut self) {
        if std::mem::take(&mut self.dark_music) {
            media_quiet("the device sleeps");
        }
        if !std::mem::take(&mut self.dark_game) {
            return;
        }
        if let Some(game) = &self.game {
            game.pause();
            self.stopped_game = !matches!(game.kind, GameKind::PocketCore { .. });
        }
        crate::play_log::paused();
    }
    /// Saves, then suspends, in a worker thread; `tick` sees it come back.
    fn deep(&mut self, _ctx: Ctx, origin: SuspendOrigin) {
        // Closed in `light` already; again here in case a path ever reaches the suspend without it.
        crate::phone_upload::sleeping();
        crate::report_share::sleeping();
        // Final barrier: no worker, suspend command or RTC alarm on this platform, unless it is the Brick's card and either
        // Sleep after (its own row) or a power button set to Sleep asks.
        if self.screen_only && !self.power_sleeps() && !(self.own_card() && origin == SuspendOrigin::Idle) {
            return;
        }
        self.pause_dark_game();
        self.sys.deep_input.store(false, Ordering::SeqCst);
        let watch = Watch::at_transition(&self.sys, origin, self.lid_closed);
        self.state = State::Deep;
        self.deep_seq += 1;
        self.deep_origin = Some(origin);
        // Switch off after sleeping: counted from the dark spell's first suspend; a time that passed while nothing
        // could act (on the charger in light sleep) starts over.
        self.auto_off = plan_for_deep(self.config.off_after, self.auto_off, crate::auto_off::clock(), minute().as_secs_f64());
        let plan = self.auto_off;
        let worker = DeepWorker {
            seq: self.deep_seq,
            attempt: 0,
            alarm_target: None,
            inhibitor: match &mut self.inhibitor {
                InhibitorSlot::Taking(_) => "pending",
                InhibitorSlot::Have(Some(i)) => if i.held() { "held" } else { "lost" },
                InhibitorSlot::Have(None) => "none",
            },
            #[cfg(feature = "brick")]
            brick_card: self.brick_card,
            game: self.game.clone(),
            // Stopped by us or by the open pause menu: stopped again after saving.
            stopped: self.stopped_game || self.menu_open,
            menu_open: self.menu_open,
            sys: self.sys.clone(),
            data_dir: self.data_dir.clone(),
            tx: self.tx.clone(),
            notify: self.notify.clone(),
            own: self.own_suspend.clone(),
            own_asleep: self.own_asleep_base.clone(),
            t0: Instant::now(),
            hooks_us: None,
            volume_us: None,
            rtc: self.rtc.clone(),
        };
        let turn = self.suspend_turn.clone();
        self.own_suspend.store(true, Ordering::SeqCst);
        let run = move || {
            let mut worker = worker;
            // An earlier deep sleep still waiting for its wake hooks finishes first.
            let _turn = turn.lock().unwrap_or_else(|e| e.into_inner());
            // A power off disarmed the alarm while this one waited its turn: no suspend on the way down.
            if worker.rtc.shut() {
                println!("sleep: a power off is under way; this deep sleep does not start");
                worker.own.store(false, Ordering::SeqCst);
                return;
            }
            worker.own.store(true, Ordering::SeqCst);
            worker.t0 = Instant::now();
            deep_sequence(&mut worker, plan, origin, watch);
            // Ended by a power off without `done`: the next sleep is not "ours" any more.
            worker.own.store(false, Ordering::SeqCst);
        };
        if let Err(e) = std::thread::Builder::new().name("deep-sleep".into()).spawn(run) {
            eprintln!("sleep: no thread for the suspend ({e}); staying awake");
            self.own_suspend.store(false, Ordering::SeqCst);
            self.wake_light("no deep sleep");
        }
    }

    /// The system is back from deep sleep (its wake hooks may still be running): game and screen on now.
    fn resumed(&mut self, at_us: u64) {
        self.timers.failures = 0;

        self.resumed_us = at_us;
        self.game_on_us = None;
        // On its own thread (three reads 100 ms apart and a file write): the screen comes on without waiting for it.
        // Asked before `wake_light`, so it is taken in the sleep's generation and counts for no game.
        crate::battery::sample_soon(&self.data_dir);
        self.wake_after_suspend("back from deep sleep");
    }

    fn wake_after_suspend(&mut self, by: &str) {
        // The Brick: the game stays paused and its pause menu comes up, so nobody is dropped into the middle of play by a
        // press in a bag. pocket-core hears "pause" before "wake": it never runs a frame in between ("awake (still paused)").
        #[cfg(feature = "brick")]
        if self.brick_card && !self.menu_open {
            if let Some(game) = &self.game {
                if matches!(game.kind, GameKind::PocketCore { .. }) {
                    control::pocket_core("pause");
                }
                self.menu_after_wake = true;
            }
        }
        self.wake_light(by);
    }

    /// The deep sleep's worker is done: after a suspend, ROCKNIX's wake hooks are over and the volume is set again.
    fn woke(&mut self, restored: bool, hooks_us: Option<u64>, volume_us: Option<u64>) {
        if !restored {
            // An event may have reached the UI after the worker's last check but before this message.
            if self.state == State::Deep && self.sys.deep_input.load(Ordering::SeqCst) {
                self.wake_after_suspend("input during failed suspend");
                return;
            }
            // Someone pressed Power: the screen comes back and says so. A failed suspend after a while in the dark stays
            // dark and is tried again as on every handheld: lit for nobody it would only cost battery.
            #[cfg(feature = "brick")]
            if self.brick_card && self.deep_origin != Some(SuspendOrigin::Idle) {
                if self.state == State::Deep {
                    self.suspend_failed = true;
                    self.wake_after_suspend("suspend failed");
                }
                return;
            }
            // Stay dark and paused; try again after a longer while each time (`Timers::deep_wait`).
            self.timers.failures += 1;
            self.state = State::Light;
            self.timers.light_since = Some(Instant::now());
            println!("sleep: trying to suspend again in {} s", self.timers.deep_wait().unwrap_or_default().as_secs());
            return;
        }
        println!(
            "{} seq={}",
            wake_timeline(
                self.resumed_us,
                POWER_KEY_US.load(Ordering::SeqCst),
                self.sys.screen_on_us.load(Ordering::SeqCst),
                self.game_on_us,
                hooks_us,
                volume_us
            ), self.deep_seq
        );
        // Dark again since (the light sleep's `lightsleep`): the game stays as it is, the screen dark.
        if self.state != State::Awake {
            return;
        }
        // The hook set PipeWire's quantum back to 1024 after pocket-core's `wake`: a second `wake` lowers it again
        // (to an awake pocket-core that is all it does).
        if let Some(Game {
            kind: GameKind::PocketCore { .. },
            ..
        }) = &self.game
        {
            control::pocket_core("wake");
        }
        // A hook that turned the backlight off again (ROCKNIX's sleep hooks are not ours): on once more. A read of
        // sysfs here; a write only in that case, and on the screen thread.
        if self.sys.screen_dark() {
            println!("sleep: the screen was dark again after the wake hooks; on again");
            self.screen_job = self.sys.screen_on_soon(self.brightness);
        }
    }

    /// Saves the game, quits it, leaves the resume note and powers off. On this Mini V2 ROCKNIX runs
    /// from RAM: switching on again starts Android, and the game resumes the next time ROCKNIX boots.
    pub fn power_off(&mut self) {
        self.shut_down(PowerAction::PowerOff);
    }

    /// The same for the power menu's Restart (`Reboot`), Restart to boot menu (`RebootBootloader`) and Restart
    /// pocket-ui (`RestartUi`, then `take_restart`): the game is saved and quit first, and the next start of pocket-ui
    /// opens it again.
    /// Asked again for the game whose power off was just refused, with its pause menu still open (the question not
    /// answered: Kids Mode's own pause screen, or only the power key works): the player means it, it goes on
    /// (`shut_down_anyway`).
    pub fn shut_down(&mut self, action: PowerAction) {
        // The same action only: a refused Restart pocket-ui followed by Power off asks again.
        if self.refused_game.is_some() && self.refused_game == self.game.as_ref().and_then(|g| g.pgid).map(|g| (g, action)) {
            println!("sleep: {action:?} asked again after a refusal; going on");
            self.shut_down_anyway(action);
            return;
        }
        self.shut_down_for(action, Why::Asked);
    }

    /// Restart pocket-ui is through (the game saved and quit): true once; the app ends then with exit code 0, which
    /// the launcher answers with a new start (deploy/run-pocket-ui.sh).
    /// A forced power off (empty battery, heat). `during`: its alert came while a power off was under way, so a refused
    /// one's Quit wait is carried over (`System::quit_wait`); otherwise the whole wait.
    fn forced_shut_down(&mut self, why: Why, during: bool) {
        self.sys.carry_refused_wait = during;
        self.shut_down_for(PowerAction::PowerOff, why);
        self.sys.carry_refused_wait = false;
    }

    pub fn take_restart(&mut self) -> bool {
        std::mem::take(&mut self.restart)
    }

    /// `shut_down`, for a reason: the low-battery guard's says so on the screen; switching off after sleeping keeps the
    /// screen dark (from Deep too, where its worker ended without waking anything) and leaves a note for the next start.
    #[cfg(not(feature = "brick"))]
    fn shut_down_for(&mut self, action: PowerAction, why: Why) {
        crate::tape_label::prewarm_stop();
        let dark = matches!(why, Why::Slept(_));
        // The deep sleep's watch, for its switch-off only; never one left over for a later power off.
        let carried = self.slept_watch.take();
        // Switched off from dark light sleep: on the SM8550 its output is off too (below).
        let from_light = dark && self.state == State::Light;
        match self.state {
            State::PoweringOff => return,
            State::Deep if !dark => return,
            State::Deep => {}
            State::Light if dark => {}
            // Dark: on again, so "Saving…" can be seen.
            State::Light => {
                self.screen_job = self.sys.screen_on_soon(self.brightness.take());
            }
            State::Awake if dark => return,
            State::Awake => {}
        }
        self.state = State::PoweringOff;
        media_quiet("the power goes off");
        // Report a problem's download on the phone ends with the power, before the game is saved or anything waits.
        crate::report_share::sleeping();
        // From this moment no alarm may be armed and no deep sleep starts; the disarm itself waits until the game is
        // saved and quit, just before the command (a failed command opens the gate again).
        if action != PowerAction::RestartUi {
            self.rtc.close();
        }
        // A game playing in the dark is quit from where it is (it saves on the way). pocket-core takes no command
        // while its output is off (it waits for a frame that never comes; soak 2026-11-01: Quit after 7-10 s by the
        // fallback, no exit save), so the output goes on first, the backlight staying at 0 where it is dark. The same in
        // light sleep: the frame under way when the output went off waits until it is on, the `sleep` and the `autosave`
        // behind it (Odin 2 Mini 05.11.2026: no state written in 10 s, the switch-off refused).
        let dark_output = output_on_first(self.sys.dpms, self.dark_game, from_light);
        self.dark_game = false;
        let (game, sys, data_dir, overlay) = (self.game.clone(), self.sys.clone(), self.data_dir.clone(), self.overlay.clone());
        let (notify, tx, wake_app) = (self.notify.clone(), self.tx.clone(), self.notify.clone());
        let rtc = self.rtc.clone();
        let stopped = self.stopped_game || self.menu_open;
        // The pause menu stopped this game's processes: a refused power off stops them again.
        let menu_stopped = self.menu_froze;
        let note = match why {
            Why::Slept(minutes) => Some(crate::auto_off::Note::after(minutes, self.brightness.filter(|b| *b > 0))),
            Why::Asked | Why::BatteryEmpty => None,
        };
        // Nothing on a dark screen: a frame drawn for nobody, and pocket-ui's window over a game that is quitting.
        let say = move |s: &str| {
            if dark {
                return;
            }
            if let Ok(mut o) = overlay.lock() {
                *o = Some(s.to_string());
            }
            notify();
        };
        std::thread::spawn(move || {
            crate::shutdown_log::event(&data_dir, &format!("{action:?} asked ({why:?})"));
            media_saved();
            // Nobody asked for a switch-off after sleeping: someone who comes while it goes on (the power key, a
            // clamshell opened) wakes it, never powered off in their hands. The deep sleep's own watch when it came from
            // there (no gap between its last look and this one), else one from now (the dark light sleep).
            let watch = dark.then(|| carried.unwrap_or_else(|| Watch::start(&mut SysSigns(&sys))));
            let someone = |sys: &System| watch.and_then(|w| w.someone(&mut SysSigns(sys)));
            // A store package half moved into place would stay half installed: it finishes first.
            let end = Instant::now() + STORE_WAIT;
            if crate::store::changing() {
                say("Finishing the install…");
                while crate::store::changing() && Instant::now() < end {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
            // What the next start says about the game, when the battery ran out (0.9 #8).
            let mut empty_note = crate::low_battery::EmptyNote::default();
            // Whether the game is gone by the last look (`SwitchOffWoken`): one kept or still running stays the app's.
            let mut game_gone = true;
            if let Some(game) = &game {
                if dark_output {
                    let _turn = sys.screen_lock.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(p) = crate::second_screen::Panels::current() {
                // The second-screen worker restores the lower panel according to the game/setting.
                crate::control::sway_command(&format!("output {} power on", p.top));
            } else {
                crate::control::sway_command("output * power on");
            }
                }
                say(if why == Why::BatteryEmpty { "Battery empty. Saving…" } else { "Saving…" });
                // Nobody asked for this power off: it happens only with the game's spot confirmed saved right now
                // (deep sleep checked once already before it sent `SwitchOff`; the dark light sleep of failed suspends
                // and the SM8550 have only this check). Else the Pocket stays dark, the game paused where it was.
                if note.is_some() && !game.save_for_sleep(stopped, &sys.autosave_receipt) {
                    if let Some(who) = someone(&sys) {
                        switch_off_woken(&data_dir, &rtc, who);
                        let _ = tx.send(Msg::SwitchOffWoken { game_quit: false });
                        wake_app();
                        return;
                    }
                    eprintln!("sleep: switch-off after sleeping: the game's state couldn't be saved; staying on, dark");
                    crate::shutdown_log::event(&data_dir, "PowerOff (Slept): no confirmed save; not switched off");
                    rtc.reopen();
                    let _ = tx.send(Msg::SwitchOffFailed);
                    wake_app();
                    return;
                }
                // Saved, the game still there: someone who came during the save plays on from here.
                if let Some(who) = someone(&sys) {
                    switch_off_woken(&data_dir, &rtc, who);
                    let _ = tx.send(Msg::SwitchOffWoken { game_quit: false });
                    wake_app();
                    return;
                }
                write_resume(&data_dir, game);
                // In a bag: no sound of the game going on for a moment before it quits (RetroArch resumes first).
                let muted = dark.then(mute_sink).flatten();
                let wait = sys.quit_wait(game.pgid, why);
                let quit_until = Instant::now() + wait;
                let PowerOffQuit { end, saved } = game.quit_for_power_off(wait, emergency(why, sys.anyway), &sys);
                game_gone = matches!(end, QuitEnd::Saved | QuitEnd::Ended(_));
                empty_note = crate::low_battery::EmptyNote { game: saved.then(|| game.name.clone()), ran: true };
                if let Some(was) = muted {
                    set_mute(was);
                }
                // The game's progress isn't confirmed on the card: its save failed (pocket-core kept it, paused, or it
                // ended without), or it never quit (no FIFO, SIGTERM ignored, hung). Switching off would lose what it
                // holds. Asked for: the handheld stays on, and the app asks (the game still there) or says so (gone).
                if let Some(refusal) = refusal_for(end, why, action, sys.anyway) {
                    refuse_power_off(&data_dir, action, why, end, &rtc);
                    // The power off let the game run to quit (`control::resume_game`): one the pause menu had stopped stops
                    // again, under the question (before, it ran on behind the menu). pocket-core keeps its own pause.
                    if let (Refusal::Ask { .. }, Some(g), true) = (refusal, game.pgid, menu_stopped) {
                        control::pause_game(g);
                    }
                    // A game switched off from light sleep was told `sleep`: awake again under the question (`wake` keeps
                    // the menu's pause), so Keep playing's `resume` plays on.
                    if matches!((refusal, &game.kind), (Refusal::Ask { .. }, GameKind::PocketCore { .. })) {
                        control::pocket_core("wake");
                    }
                    if let (Some(g), Ok(mut r), Refusal::Ask { .. }) = (game.pgid, sys.refused_quit.lock(), refusal) {
                        *r = Some((g, quit_until));
                    }
                    let _ = tx.send(Msg::PowerOffRefused(refusal));
                    wake_app();
                    return;
                }
                if end != QuitEnd::Saved {
                    eprintln!("sleep: {action:?} ({why:?}): the game's save isn't confirmed ({end:?}); going on");
                    crate::shutdown_log::event(&data_dir, &format!("{action:?} ({why:?}): the game's save isn't confirmed ({end:?}); going on"));
                }
            }
            if let Some(note) = &note {
                crate::auto_off::write_note(&data_dir, note);
            }
            // The next start says why the Pocket was off, and that the game was saved first (0.9 #8).
            if why == Why::BatteryEmpty {
                crate::low_battery::write_empty_note(&data_dir, &empty_note);
            }
            say(if why == Why::BatteryEmpty { crate::low_battery::EMPTY_OFF_TEXT } else { shutdown_text(action) });
            sync_filesystems(&sys);
            if why == Why::BatteryEmpty {
                // Switched on empty, or played down to it: the words say what to do, long enough to read them, the card already synced.
                #[cfg(not(test))]
                std::thread::sleep(Duration::from_secs(3));
            }
            // Restart pocket-ui: the system stays up; the app ends and its launcher starts it again.
            if action == PowerAction::RestartUi {
                println!("sleep: restarting pocket-ui");
                let _ = tx.send(Msg::Restart);
                wake_app();
                return;
            }
            let cmd = sys.shutdown_cmd(action);
            println!("sleep: {action:?} ({cmd})");
            // The last thing before the command: no wake alarm left armed (or in the past) for the power off to
            // meet, and none that a suspend worker could arm again (`Rtc` keeps its gate shut).
            crate::shutdown_log::snapshot(&data_dir, &format!("{action:?} ({why:?}): the state before the command"));
            // The last look right before disarm and the command: the game saved and quit by now, someone who came
            // meanwhile finds the Pocket on (the shelf, Continue there), the note and any alarm gone.
            if let Some(who) = someone(&sys) {
                switch_off_woken(&data_dir, &rtc, who);
                let _ = tx.send(Msg::SwitchOffWoken { game_quit: game_gone });
                wake_app();
                return;
            }
            crate::auto_off::disarm_before_power_off(&rtc, &data_dir, &format!("{action:?}"));
            crate::shutdown_log::event(&data_dir, &format!("{action:?}: running `{cmd}`"));
            let (ok, how) = crate::shutdown_log::run_and_describe(cmd);
            crate::shutdown_log::event(&data_dir, &format!("{action:?}: `{cmd}` ended: {how}"));
            if !ok {
                eprintln!("sleep: {action:?} (`{cmd}`) failed: {how}");
                // Still up: alarms may be set again by the next sleep, and a power cut is unexpected again.
                rtc.reopen();
                crate::logs::unmark_clean(&data_dir);
                crate::low_battery::clear_empty_note(&data_dir);
                if note.is_some() {
                    crate::auto_off::clear_note(&data_dir);
                    let _ = tx.send(Msg::SwitchOffFailed);
                    wake_app();
                    return;
                }
                say(if action == PowerAction::PowerOff { "Couldn't switch off." } else { "Couldn't restart." });
                // Tests exercise completion without waiting out the on-screen notice.
                #[cfg(not(test))]
                std::thread::sleep(Duration::from_secs(3));
                let _ = tx.send(Msg::PowerOffFailed);
                wake_app();
            }
        });
    }

    #[cfg(feature = "brick")]
    fn shut_down_for(&mut self, action: PowerAction, why: Why) {
        crate::tape_label::prewarm_stop();
        let dark = matches!(why, Why::Slept(_));
        // The deep sleep's watch, for its switch-off only; never one left over for a later power off.
        let carried = self.slept_watch.take();
        // Switched off from dark light sleep: on the SM8550 its output is off too (below).
        let from_light = dark && self.state == State::Light;
        match self.state {
            State::PoweringOff => return,
            State::Deep if !dark => return,
            State::Deep => {}
            State::Light if dark => {}
            // Dark: on again, so "Saving…" can be seen.
            State::Light => {
                self.screen_job = self.sys.screen_on_soon(self.brightness.take());
            }
            State::Awake if dark => return,
            State::Awake => {}
        }
        self.state = State::PoweringOff;
        media_quiet("the power goes off");
        // Report a problem's download on the phone ends with the power, before the game is saved or anything waits.
        crate::report_share::sleeping();
        // From this moment no alarm may be armed and no deep sleep starts; the disarm itself waits until the game is
        // saved and quit, just before the command (a failed command opens the gate again).
        if action != PowerAction::RestartUi {
            self.rtc.close();
        }
        // A game playing in the dark is quit from where it is (it saves on the way). pocket-core takes no command
        // while its output is off (it waits for a frame that never comes; soak 2026-11-01: Quit after 7-10 s by the
        // fallback, no exit save), so the output goes on first, the backlight staying at 0 where it is dark. The same in
        // light sleep: the frame under way when the output went off waits until it is on, the `sleep` and the `autosave`
        // behind it (Odin 2 Mini 05.11.2026: no state written in 10 s, the switch-off refused).
        let dark_output = output_on_first(self.sys.dpms, self.dark_game, from_light);
        self.dark_game = false;
        let (game, sys, data_dir, overlay) = (self.game.clone(), self.sys.clone(), self.data_dir.clone(), self.overlay.clone());
        let (notify, tx, wake_app) = (self.notify.clone(), self.tx.clone(), self.notify.clone());
        let rtc = self.rtc.clone();
        let stopped = self.stopped_game || self.menu_open;
        // The pause menu stopped this game's processes: a refused power off stops them again.
        let menu_stopped = self.menu_froze;
        let note = match why {
            Why::Slept(minutes) => Some(crate::auto_off::Note::after(minutes, self.brightness.filter(|b| *b > 0))),
            Why::Asked | Why::BatteryEmpty => None,
            #[cfg(feature = "brick")]
            Why::Hot(_) => None,
        };
        // Nothing on a dark screen: a frame drawn for nobody, and pocket-ui's window over a game that is quitting.
        let say = move |s: &str| {
            if dark {
                return;
            }
            if let Ok(mut o) = overlay.lock() {
                *o = Some(s.to_string());
            }
            notify();
        };
        std::thread::spawn(move || {
            crate::shutdown_log::event(&data_dir, &format!("{action:?} asked ({why:?})"));
            media_saved();
            // Nobody asked for a switch-off after sleeping: someone who comes while it goes on (the power key, a
            // clamshell opened) wakes it, never powered off in their hands. The deep sleep's own watch when it came from
            // there (no gap between its last look and this one), else one from now (the dark light sleep).
            let watch = dark.then(|| carried.unwrap_or_else(|| Watch::start(&mut SysSigns(&sys))));
            let someone = |sys: &System| watch.and_then(|w| w.someone(&mut SysSigns(sys)));
            // A store package half moved into place would stay half installed: it finishes first.
            let end = Instant::now() + STORE_WAIT;
            if crate::store::changing() {
                say("Finishing the install…");
                while crate::store::changing() && Instant::now() < end {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
            // What the next start says about the game, when the battery ran out (0.9 #8).
            let mut empty_note = crate::low_battery::EmptyNote::default();
            // Whether the game is gone by the last look (`SwitchOffWoken`): one kept or still running stays the app's.
            let mut game_gone = true;
            if let Some(game) = &game {
                if dark_output {
                    let _turn = sys.screen_lock.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(p) = crate::second_screen::Panels::current() {
                        // The second-screen worker restores the lower panel according to the game/setting.
                        crate::control::sway_command(&format!("output {} power on", p.top));
                    } else {
                        crate::control::sway_command("output * power on");
                    }
                }
                #[cfg(not(feature = "brick"))]
                say(if why == Why::BatteryEmpty { "Battery empty. Saving…" } else { "Saving…" });
                #[cfg(feature = "brick")]
                say(match why { Why::BatteryEmpty => "Battery empty. Saving…", Why::Hot(_) => "Too hot. Saving…", _ => "Saving…" });
                // Nobody asked for this power off: it happens only with the game's spot confirmed saved right now
                // (deep sleep checked once already before it sent `SwitchOff`; the dark light sleep of failed suspends
                // and the SM8550 have only this check). Else the Pocket stays dark, the game paused where it was.
                if note.is_some() && !game.save_for_sleep(stopped, &sys.autosave_receipt) {
                    if let Some(who) = someone(&sys) {
                        switch_off_woken(&data_dir, &rtc, who);
                        let _ = tx.send(Msg::SwitchOffWoken { game_quit: false });
                        wake_app();
                        return;
                    }
                    eprintln!("sleep: switch-off after sleeping: the game's state couldn't be saved; staying on, dark");
                    crate::shutdown_log::event(&data_dir, "PowerOff (Slept): no confirmed save; not switched off");
                    rtc.reopen();
                    let _ = tx.send(Msg::SwitchOffFailed);
                    wake_app();
                    return;
                }
                // Saved, the game still there: someone who came during the save plays on from here.
                if let Some(who) = someone(&sys) {
                    switch_off_woken(&data_dir, &rtc, who);
                    let _ = tx.send(Msg::SwitchOffWoken { game_quit: false });
                    wake_app();
                    return;
                }
                write_resume(&data_dir, game);
                // In a bag: no sound of the game going on for a moment before it quits (RetroArch resumes first).
                let muted = dark.then(mute_sink).flatten();
                let wait = sys.quit_wait(game.pgid, why);
                let quit_until = Instant::now() + wait;
                let PowerOffQuit { end, saved } = game.quit_for_power_off(wait, emergency(why, sys.anyway), &sys);
                game_gone = matches!(end, QuitEnd::Saved | QuitEnd::Ended(_));
                empty_note = crate::low_battery::EmptyNote { game: saved.then(|| game.name.clone()), ran: true };
                if let Some(was) = muted {
                    set_mute(was);
                }
                // The game's progress isn't confirmed on the card: its save failed (pocket-core kept it, paused, or it
                // ended without), or it never quit (no FIFO, SIGTERM ignored, hung). Switching off would lose what it
                // holds. Asked for: the handheld stays on, and the app asks (the game still there) or says so (gone).
                if let Some(refusal) = refusal_for(end, why, action, sys.anyway) {
                    refuse_power_off(&data_dir, action, why, end, &rtc);
                    // The power off let the game run to quit (`control::resume_game`): one the pause menu had stopped stops
                    // again, under the question (before, it ran on behind the menu). pocket-core keeps its own pause.
                    if let (Refusal::Ask { .. }, Some(g), true) = (refusal, game.pgid, menu_stopped) {
                        control::pause_game(g);
                    }
                    // A game switched off from light sleep was told `sleep`: awake again under the question (`wake` keeps
                    // the menu's pause), so Keep playing's `resume` plays on.
                    if matches!((refusal, &game.kind), (Refusal::Ask { .. }, GameKind::PocketCore { .. })) {
                        control::pocket_core("wake");
                    }
                    if let (Some(g), Ok(mut r), Refusal::Ask { .. }) = (game.pgid, sys.refused_quit.lock(), refusal) {
                        *r = Some((g, quit_until));
                    }
                    let _ = tx.send(Msg::PowerOffRefused(refusal));
                    wake_app();
                    return;
                }
                if end != QuitEnd::Saved {
                    eprintln!("sleep: {action:?} ({why:?}): the game's save isn't confirmed ({end:?}); going on");
                    crate::shutdown_log::event(&data_dir, &format!("{action:?} ({why:?}): the game's save isn't confirmed ({end:?}); going on"));
                }
            }
            if let Some(note) = &note {
                crate::auto_off::write_note(&data_dir, note);
            }
            // The next start says why the Pocket was off, and that the game was saved first (0.9 #8).
            if why == Why::BatteryEmpty {
                crate::low_battery::write_empty_note(&data_dir, &empty_note);
            }
            say(if why == Why::BatteryEmpty { crate::low_battery::EMPTY_OFF_TEXT } else { shutdown_text(action) });
            sync_filesystems(&sys);
            if why == Why::BatteryEmpty {
                // Switched on empty, or played down to it: the words say what to do, long enough to read them, the card already synced.
                #[cfg(not(test))]
                std::thread::sleep(Duration::from_secs(3));
            }
            // Restart pocket-ui: the system stays up; the app ends and its launcher starts it again.
            if action == PowerAction::RestartUi {
                println!("sleep: restarting pocket-ui");
                let _ = tx.send(Msg::Restart);
                wake_app();
                return;
            }
            let cmd = sys.shutdown_cmd(action);
            println!("sleep: {action:?} ({cmd})");
            // The last thing before the command: no wake alarm left armed (or in the past) for the power off to
            // meet, and none that a suspend worker could arm again (`Rtc` keeps its gate shut).
            crate::shutdown_log::snapshot(&data_dir, &format!("{action:?} ({why:?}): the state before the command"));
            // The last look right before disarm and the command: the game saved and quit by now, someone who came
            // meanwhile finds the Pocket on (the shelf, Continue there), the note and any alarm gone.
            if let Some(who) = someone(&sys) {
                switch_off_woken(&data_dir, &rtc, who);
                let _ = tx.send(Msg::SwitchOffWoken { game_quit: game_gone });
                wake_app();
                return;
            }
            crate::auto_off::disarm_before_power_off(&rtc, &data_dir, &format!("{action:?}"));
            crate::shutdown_log::event(&data_dir, &format!("{action:?}: running `{cmd}`"));
            let (ok, how) = crate::shutdown_log::run_and_describe(cmd);
            crate::shutdown_log::event(&data_dir, &format!("{action:?}: `{cmd}` ended: {how}"));
            if !ok {
                eprintln!("sleep: {action:?} (`{cmd}`) failed: {how}");
                // Still up: alarms may be set again by the next sleep, and a power cut is unexpected again.
                rtc.reopen();
                crate::logs::unmark_clean(&data_dir);
                crate::low_battery::clear_empty_note(&data_dir);
                if note.is_some() {
                    crate::auto_off::clear_note(&data_dir);
                    let _ = tx.send(Msg::SwitchOffFailed);
                    wake_app();
                    return;
                }
                say(if action == PowerAction::PowerOff { "Couldn't switch off." } else { "Couldn't restart." });
                // Tests exercise completion without waiting out the on-screen notice.
                #[cfg(not(test))]
                std::thread::sleep(Duration::from_secs(3));
                let _ = tx.send(Msg::PowerOffFailed);
                wake_app();
            }
        });
    }

    /// Notices suspends pocket-ui didn't start, and keeps the last good volume for them.
    #[cfg(target_os = "linux")]
    fn spawn_watcher(&self) {
        let (tx, notify, own, own_asleep, last_volume) = (
            self.tx.clone(),
            self.notify.clone(),
            self.own_suspend.clone(),
            self.own_asleep_base.clone(),
            self.last_volume.clone(),
        );
        #[cfg(feature = "brick")]
        let brick_card = self.brick_card;
        #[cfg(not(feature = "brick"))]
        let brick_card = false;
        let keeps_volume = !brick_card && watcher_keeps_volume();
        std::thread::spawn(move || {
            let mut base = suspended_secs();
            let mut checked = Instant::now() - Duration::from_secs(60);
            loop {
                // CLOCK_BOOTTIME: right after a suspend of logind's this ends at once, so the volume and the quantum
                // are repaired seconds sooner than the rest of a 2 s nap on the monotonic clock.
                boottime_nap(Duration::from_secs(2));
                watcher_tick(
                    &mut base,
                    suspended_secs(),
                    own.load(Ordering::SeqCst),
                    f64::from_bits(own_asleep.load(Ordering::SeqCst)),
                    keeps_volume,
                    &mut checked,
                    Instant::now(),
                    &last_volume,
                    |delta, saved| {
                        crate::wifi::resumed();
                        // Play history: the running game's time goes on after the suspend, on the day it is now.
                        crate::play_log::suspended(delta as u64);
                        if !brick_card {
                            wait_for_wake_hooks();
                            if let Some((v, muted)) = saved {
                                set_volume(v, muted, true);
                            }
                        }
                        let _ = tx.send(Msg::ExternalWake);
                        notify();
                    },
                    sink_volume,
                );
            }
        });
    }
}


#[path = "sleep_child.rs"]
mod sleep_child;


#[cfg(test)]
mod tests {
    /// A wake at 0 % on an H700 with its volume worker: no 1 % step first. The worker would read it as a wish for sound
    /// and power the speaker route (and with an open stream, its amplifier). Elsewhere the kick stays, also at 0 %.
    #[test]
    fn a_wake_at_zero_kicks_no_positive_step_where_the_h700_worker_holds_zero() {
        assert_eq!(kick_to(0, true, true), None, "H700 worker: no positive wake pulse at 0 %");
        assert_eq!(kick_to(0, true, false), Some(1), "other devices: the codec is written again");
        assert_eq!(kick_to(40, true, true), Some(39));
        assert_eq!(kick_to(40, false, false), None);
    }

    use super::*;
    use crate::testutil::TestDir;

    /// A deep sleep's watch that saw nobody, against the tests' signs as they start (`TestSigns::default`).
    const NOBODY: Watch = Watch { presses: 0, lid_opens: 0, lid_was_closed: false };

    /// The Brick's own card guards the battery as every other ROCKNIX-style card does: at 2 % on battery the game is
    /// saved and the Brick switched off. Only NextUI's card leaves it to NextUI.
    #[cfg(feature = "brick")]
    #[test]
    fn the_bricks_own_card_runs_the_low_battery_guard() {
        assert!(battery_guard_runs(true, true), "the Brick's own card: pocket-ui guards the battery");
        assert!(!battery_guard_runs(true, false), "the Brick with NextUI's card: NextUI owns it");
        assert!(battery_guard_runs(false, false), "every other device");
    }

    fn timers(now: Instant) -> Timers {
        Timers {
            light_after: Some(Duration::from_secs(180)),
            deep_after: Some(Duration::from_secs(120)),
            last_input: now,
            light_since: None,
            failures: 0,
        }
    }
    #[test]
    fn buttons_do_nothing_right_after_waking() {
        let t0 = Instant::now();
        let press = |button| PadEvent::Button { button, pressed: true, source: 0 };
        let a = press(Button::South);
        assert!(quiet_after_wake(Some(t0), t0 + Duration::from_millis(200), &a), "a second press in the pocket");
        assert!(!quiet_after_wake(Some(t0), t0 + WAKE_QUIET, &a), "a real press after the pause");
        assert!(!quiet_after_wake(None, t0, &a), "not after a wake");
        assert!(!quiet_after_wake(Some(t0), t0, &press(Button::VolUp)), "volume stays ROCKNIX's");
        assert!(!quiet_after_wake(Some(t0), t0, &press(Button::Power)), "the power key has its own guard");
        assert!(!quiet_after_wake(Some(t0), t0, &PadEvent::Button { button: Button::South, pressed: false, source: 0 }));
    }

    /// Where the system owns sleep (Android's handheld view, NextUI's Brick), a long time without input never makes pocket-ui
    /// dark, and the next press does what it does on the page (the first A after coming back was lost on the Odin, 12.11.2026).
    #[test]
    fn where_the_system_owns_sleep_a_press_after_a_long_idle_is_not_swallowed() {
        let dir = TestDir::new("sleep-host-owned");
        let sys = System::new(None, "false".into(), false);
        let mut sleep = Sleep::build_on(true, dir.to_path_buf(), sys, Arc::new(|| {}), InhibitorSlot::Have(None));
        sleep.timers.last_input = Instant::now() - Duration::from_secs(3600);
        sleep.tick(Ctx::default());
        assert!(matches!(sleep.state, State::Awake), "an hour without input: still awake");
        let a = PadEvent::Button { button: Button::South, pressed: true, source: 0 };
        assert!(!sleep.on_pad(&a, Ctx::default()), "the press reaches the page");
    }

    #[test]
    fn r36s_fix_a_a_loading_game_schedules_the_return_of_idle_sleep() {
        let dir = TestDir::new("sleep-during-load");
        let sys = System::new(None, "false".into(), false);
        let mut sleep = Sleep::build_on(false, dir.to_path_buf(), sys, Arc::new(|| {}), InhibitorSlot::Have(None));
        sleep.rk3326 = true;
        sleep.game_started(Game::new("n64", "Loading", Path::new("/test/game.n64"), "retroarch", None));
        sleep.timers = timers(Instant::now() - Duration::from_secs(600));
        assert!(sleep.tick(Ctx::default()).is_some(), "the event loop must wake again when loading protection ends");
        assert!(matches!(sleep.state, State::Awake), "RetroArch can still be loading");
        sleep.light(Ctx::default());
        assert!(matches!(sleep.state, State::Light), "explicit standby works with a game open");
        sleep.wake_light("test");
        sleep.timers = timers(Instant::now() - Duration::from_secs(600));
        sleep.tick(Ctx { menu_open: true, ..Ctx::default() });
        assert!(matches!(sleep.state, State::Light), "the pause menu still follows the idle timer");
        sleep.wake_light("test");
        sleep.woke_at = None;
        let window_ended = Instant::now() - Duration::from_secs(10);
        sleep.retroarch_load_until = Some(window_ended);
        sleep.timers = timers(window_ended - Duration::from_secs(600));
        assert_eq!(sleep.tick(Ctx::default()), Some(window_ended + Duration::from_secs(180)));
        let a = PadEvent::Button { button: Button::South, pressed: true, source: 0 };
        assert!(!sleep.on_pad(&a, Ctx::default()), "the emulator still gets the input");
        assert!(sleep.tick(Ctx::default()).unwrap() > window_ended + Duration::from_secs(180));
        sleep.timers = timers(window_ended - Duration::from_secs(600));
        sleep.tick(Ctx::default());
        assert!(matches!(sleep.state, State::Light), "after loading, a running game follows the idle timer too");
        sleep.wake_light("test");
        sleep.game_ended();
        sleep.timers = timers(Instant::now() - Duration::from_secs(600));
        sleep.tick(Ctx::default());
        assert!(matches!(sleep.state, State::Light), "the shelf still follows the idle timer");
    }

    #[test]
    fn idle_goes_light_then_deep() {
        let t0 = Instant::now();

        let mut t = timers(t0);
        assert_eq!(
            t.due(State::Awake, t0 + Duration::from_secs(10), true),
            (None, Some(t0 + Duration::from_secs(180)))
        );
        assert_eq!(t.due(State::Awake, t0 + Duration::from_secs(180), true).0, Some(Due::Light));
        t.light_since = Some(t0 + Duration::from_secs(180));
        assert_eq!(
            t.due(State::Light, t0 + Duration::from_secs(200), true),
            (None, Some(t0 + Duration::from_secs(300)))
        );
        assert_eq!(t.due(State::Light, t0 + Duration::from_secs(300), true).0, Some(Due::Deep));
        // Without auto-suspend (testing on the device) light sleep stays; the low-battery guard still watches.
        assert_eq!(t.due(State::Light, t0 + Duration::from_secs(3000), false), (None, None));
        // Off: never.
        t.light_after = None;
        assert_eq!(t.due(State::Awake, t0 + Duration::from_secs(99_999), true), (None, None));
        assert_eq!(t.due(State::Deep, t0, true), (None, None));
    }


    #[test]
    fn a_failed_suspend_is_tried_again_later_and_later_but_never_given_up() {
        // After two failures idle used to stay in light sleep for good.
        let t0 = Instant::now();
        let mut t = timers(t0);
        t.light_since = Some(t0);
        let mut waits = Vec::new();
        for failures in 0..8 {
            t.failures = failures;
            let (due, next) = t.due(State::Light, t0, true);
            assert_eq!(due, None);
            let next = next.expect("a next suspend is always planned");
            waits.push((next - t0).as_secs() / 60);
            assert_eq!(t.due(State::Light, next, true).0, Some(Due::Deep));
        }
        assert_eq!(waits, [2, 4, 8, 16, 30, 30, 30, 30]);
        t.failures = u32::MAX;
        assert_eq!(t.deep_wait(), Some(RETRY_AT_MOST), "no overflow however many");
    }

    #[test]
    fn input_means_buttons_and_real_stick_movement() {
        let b = |pressed| PadEvent::Button {
            source: 0,
            button: Button::South,
            pressed,
        };
        let a = |axis, value| PadEvent::Axis { source: 0, axis, value };
        assert!(is_input(&b(true)));
        assert!(!is_input(&b(false)));
        assert!(!is_input(&a(Axis::LeftX, 0.1)));
        assert!(is_input(&a(Axis::LeftY, -0.8)));
        assert!(!is_input(&a(Axis::L2, 0.2)));
        assert!(is_input(&a(Axis::R2, 0.9)));
    }

    /// 2026-11-14: a lying Mini V2's sticks and triggers (resting off centre, jittering a few hundredths) neither
    /// wake the dark screen nor keep the awake one from going dark; a real push does both. The values are what the
    /// pad reader passes on for the Mini V2 (left X rests at +0.11) plus jitter up to the menus' dead zone and beyond.
    #[test]
    fn stick_and_trigger_jitter_never_wakes_the_dark_screen_nor_keeps_it_awake() {
        let (_dir, mut s, _) = test_sleep("jitter-no-wake");
        let a = |axis, value| PadEvent::Axis { source: 5, axis, value };
        let jitter = [a(Axis::LeftX, 0.11), a(Axis::LeftX, 0.18), a(Axis::LeftY, -0.05), a(Axis::RightX, 0.2), a(Axis::RightY, -0.22), a(Axis::L2, 0.02), a(Axis::R2, 0.3), a(Axis::LeftX, 0.0)];
        // Awake: jitter does not count as use, the idle time goes on.
        let idle_since = Instant::now() - Duration::from_secs(90);
        s.timers.last_input = idle_since;
        for e in &jitter {
            s.on_pad(e, Ctx::default());
        }
        assert_eq!(s.timers.last_input, idle_since, "stick jitter reset the idle time");
        // Dark: jitter is swallowed and does not wake.
        s.light(Ctx::default());
        for e in &jitter {
            assert!(s.on_pad(e, Ctx::default()), "dark: no pad event reaches the UI");
            assert_eq!(s.state(), State::Light, "{e:?} woke the dark screen");
        }
        // A real push wakes it (the Brick's own card: only the power key does).
        #[cfg(not(feature = "brick"))]
        {
            assert!(s.on_pad(&a(Axis::LeftX, 0.9), Ctx::default()));
            assert_ne!(s.state(), State::Light, "a stick pushed out wakes");
            s.screen_job.take().map(|j| j.join().unwrap());
        }
    }

    #[test]
    fn restart_and_the_boot_menu_run_systemctl_like_power_off_does() {
        assert_eq!(default_command(PowerAction::Sleep), "systemctl suspend");
        assert_eq!(default_command(PowerAction::PowerOff), "systemctl poweroff");
        assert_eq!(default_command(PowerAction::Reboot), "systemctl reboot");
        assert_eq!(default_command(PowerAction::RebootBootloader), "systemctl reboot --reboot-argument=bootloader");
    }

    /// A suspend command that never returns (logind behind a hung bus) held the deep-sleep worker for good: the device
    /// never came back to the menu. It is stopped after its limit and counts as "didn't suspend".
    #[test]
    fn a_suspend_command_that_hangs_is_stopped() {
        let t = Instant::now();
        // An hour-long hang and a fixed 5-minute bound: not stopped means an hour, while no load stretches a stopped
        // 200 ms limit that far (a load-scaled bound could outgrow the hang). `true` below proves it starts.
        assert_eq!(run_suspend_within("sleep 3600", false, Duration::from_millis(200)).0, Ran::Stopped);
        assert!(t.elapsed() < Duration::from_secs(300), "waited {:?}", t.elapsed());
        assert_eq!(run_suspend_within("true", false, crate::testutil::timeout(Duration::from_secs(5))).0, Ran::Ok);
        assert_eq!(run_suspend_within("false", false, crate::testutil::timeout(Duration::from_secs(5))).0, Ran::Failed);
    }

    #[test]
    fn only_the_power_key_can_ignore_sleep_inhibitors() {
        let command = default_command(PowerAction::Sleep);
        assert_eq!(suspend_command(&command, SuspendOrigin::Other), "systemctl suspend --check-inhibitors=yes");
        assert_eq!(suspend_command(&command, SuspendOrigin::PowerKey), "systemctl suspend");
        assert_eq!(suspend_command(&command, SuspendOrigin::Lid), "systemctl suspend", "a clamshell closed sleeps as logind's own lid handling does");
        // Explicit virtual-device commands must remain runnable without systemd.
        assert_eq!(suspend_command("sleep 4", SuspendOrigin::Other), "sleep 4");
    }

    #[test]
    fn the_default_no_autosuspend_marker_also_protects_another_data_directory() {
        let data = TestDir::new("sleep-test-data");
        let default = TestDir::new("sleep-default-data");
        assert!(!no_autosuspend(&data, &default));
        std::fs::write(default.join("no-autosuspend"), "").unwrap();
        assert!(no_autosuspend(&data, &default));
        std::fs::remove_file(default.join("no-autosuspend")).unwrap();
        std::fs::write(data.join("no-autosuspend"), "").unwrap();
        assert!(no_autosuspend(&data, &default));
    }

    /// 06.12.2026: forgotten markers kept the RG35XX Plus (since 10.11.) and the Mini V2 (8 days) in light sleep until
    /// the battery was empty. A marker nobody touched for a day no longer holds idle deep sleep off.
    #[test]
    fn a_no_autosuspend_marker_untouched_for_a_day_no_longer_blocks_idle_sleep() {
        use std::time::UNIX_EPOCH;
        let data = TestDir::new("sleep-stale-data");
        let default = TestDir::new("sleep-stale-default");
        let marker = default.join("no-autosuspend");
        std::fs::write(&marker, "").unwrap();
        let touched = UNIX_EPOCH + Duration::from_secs(1_796_000_000);
        std::fs::File::options().write(true).open(&marker).unwrap().set_modified(touched).unwrap();
        let hours = |h: u64| touched + Duration::from_secs(h * 3600);
        assert!(no_autosuspend_at(&data, &default, hours(1)), "a marker touched an hour ago holds idle sleep off");
        assert!(no_autosuspend_at(&data, &default, hours(24)), "still within the day");
        assert!(!no_autosuspend_at(&data, &default, hours(25)), "forgotten for more than a day: idle sleep works again");
        // Touching it again (as every test session does at its start) makes it count again.
        std::fs::File::options().write(true).open(&marker).unwrap().set_modified(hours(25)).unwrap();
        assert!(no_autosuspend_at(&data, &default, hours(26)));
        // An age that can't be known counts: a clock not set yet, a marker made before it was, or one dated ahead.
        assert!(marker_fresh(touched, UNIX_EPOCH + Duration::from_secs(1000)));
        assert!(marker_fresh(UNIX_EPOCH + Duration::from_secs(1000), hours(100)));
        assert!(marker_fresh(hours(2), hours(1)));
        assert!(!marker_fresh(touched, hours(48)));
    }

    /// On a screen-off-only handheld a fresh marker neither holds a recheck deadline nor changes the suspend decision
    /// (there is none), and it never warns.
    #[test]
    fn a_screen_off_only_handheld_never_looks_at_the_marker() {
        let (dir, mut s, _) = test_sleep("screen-only-marker");
        std::fs::write(dir.join("no-autosuspend"), "").unwrap();
        s.screen_only = true;
        s.light(Ctx::default());
        assert_eq!(s.state(), State::Light);
        assert_eq!(s.marker_recheck(Instant::now()), None, "no marker deadline on a screen-off-only handheld");
        assert!(!s.auto_suspend() && !s.autosuspend_marker());
    }

    /// A marker that stops counting while the screen is already dark must still lead on to the suspend: as long as only a
    /// counting marker holds light sleep, the timers look again every `MARKER_RECHECK` (the old code waited for a press).
    #[test]
    fn light_sleep_held_by_a_marker_looks_again_until_it_stops_counting() {
        let (dir, mut s, _) = test_sleep("marker-recheck");
        let marker = dir.join("no-autosuspend");
        std::fs::write(&marker, "").unwrap();
        // A handheld that suspends from idle (the ROCKNIX ones) after 2 minutes, whatever device the test host looks like.
        s.screen_only = false;
        s.nextui_owned = false;
        s.timers.deep_after = Some(Duration::from_secs(120));
        s.light(Ctx::default());
        let before = Instant::now();
        let next = s.tick(Ctx::default()).expect("a counting marker in light sleep keeps a deadline to look again");
        assert!(next > before && next <= Instant::now() + MARKER_RECHECK, "looked at again within {MARKER_RECHECK:?}");
        assert!(!s.auto_suspend(), "the fresh marker holds idle sleep off");
        // A day and more later the marker no longer counts: the next look finds the suspend allowed again.
        let old = std::time::SystemTime::now() - MARKER_FRESH - Duration::from_secs(3600);
        std::fs::File::options().write(true).open(&marker).unwrap().set_modified(old).unwrap();
        assert!(s.auto_suspend(), "a stale marker no longer holds idle sleep off");
        assert_eq!(s.marker_recheck(Instant::now()), None);
        // Sleep after: Never: a fresh marker keeps no deadline, there is no suspend to come back to.
        std::fs::File::options().write(true).open(&marker).unwrap().set_modified(std::time::SystemTime::now()).unwrap();
        s.timers.deep_after = None;
        assert_eq!(s.marker_recheck(Instant::now()), None);
    }

    #[test]
    fn the_no_autosuspend_warning_shows_only_for_a_marker_on_a_sleeping_handheld() {
        let data = TestDir::new("sleep-marker-data");
        let default = TestDir::new("sleep-marker-default");
        assert!(!autosuspend_marker_at(false, false, &data, &default));
        std::fs::write(data.join("no-autosuspend"), "").unwrap();
        assert!(autosuspend_marker_at(false, false, &data, &default), "active marker on a sleeping handheld");
        // Screen-off-only handhelds and those whose host owns sleep stay quiet.
        assert!(!autosuspend_marker_at(true, false, &data, &default));
        assert!(!autosuspend_marker_at(false, true, &data, &default));
        assert!(!autosuspend_marker_at(true, true, &data, &default));
        // The default directory's marker warns even when data_dir is redirected.
        std::fs::remove_file(data.join("no-autosuspend")).unwrap();
        std::fs::write(default.join("no-autosuspend"), "").unwrap();
        assert!(autosuspend_marker_at(false, false, &data, &default));
    }

    #[test]
    fn the_screen_says_what_is_happening() {
        assert_eq!(shutdown_text(PowerAction::PowerOff), "Switching off\u{2026}");
        assert_eq!(shutdown_text(PowerAction::Reboot), "Restarting\u{2026}");
        assert_eq!(shutdown_text(PowerAction::RebootBootloader), "Restarting to the boot menu\u{2026}");
    }

    #[test]
    fn volume_from_pactl() {
        assert_eq!(
            parse_volume("Volume: front-left: 39321 /  60% / -13.31 dB,   front-right: 39321 /  60% / -13.31 dB\n"),
            Some(60)
        );
        assert_eq!(parse_volume("Volume: mono: 0 /   0% / -inf dB"), Some(0));
        assert_eq!(parse_volume("Failed to get sink volume"), None);
    }

    #[test]
    fn resume_note_is_read_once() {
        let dir = TestDir::new("sleep");
        let rom = dir.join("game.gbc");
        std::fs::write(&rom, b"x").unwrap();
        let game = Game {
            system: "gbc".into(),
            name: "Game".into(),
            path: rom.clone(),
            kind: GameKind::Other,
            pgid: None,
        };
        write_resume(&dir, &game);
        assert_eq!(
            take_resume(&dir),
            Some(Resume {
                system: "gbc".into(),
                name: "Game".into(),
                path: rom.clone()
            })
        );
        assert_eq!(take_resume(&dir), None);
        // A game that is gone isn't opened.
        write_resume(&dir, &game);
        std::fs::remove_file(&rom).unwrap();
        assert_eq!(take_resume(&dir), None);
    }

    fn run_sequence(s: &mut impl DeepSteps, plan: Option<crate::auto_off::Plan>, origin: SuspendOrigin) {
        let watch = Watch::start(s);
        deep_sequence(s, plan, origin, watch);
    }

    /// How a suspend of `FakeDeep` ends.
    #[derive(Clone, Copy, Debug)]
    enum Ends {
        /// The kernel refuses it.
        Fails,
        /// The power key after this many seconds, unless the RTC alarm goes off first.
        Key(f64),
        /// The RTC alarm (asleep until it goes off).
        Alarm,
        /// The RTC alarm, and the power key pressed at that moment.
        AlarmAndKey,
        /// The RTC's alarm event this many seconds in, long before its time: the RTC was set past it (a clock set by
        /// hand or by network time; the kernel fires an armed alarm whose time the new RTC time has passed at once).
        RtcJump(f64),
        /// A clamshell's lid opened this many seconds in (its hall sensor's wakeup interrupt), whatever the RTC: the
        /// H700's alarm that was never armed (no `rtc0`), or a time long past. The pad thread reads the opening.
        LidOpens(f64),
        /// The same, but no opening reaches the pad thread across the thaw: only the lid's level says it is open.
        LidOpensUnseen(f64),
    }

    /// The steps of a deep sleep, recorded instead of done, on a fake clock (CLOCK_BOOTTIME), a fake RTC and a fake
    /// power supply.
    struct FakeDeep {
        log: Vec<&'static str>,
        origins: Vec<SuspendOrigin>,
        volume: Option<(u32, bool)>,
        slept: bool,
        /// How the suspends end, in turn (`slept` alone when empty and there is no plan).
        script: std::collections::VecDeque<Ends>,
        clock: f64,
        /// When the RTC alarm goes off, on `clock`.
        rtc: Option<f64>,
        /// Each alarm asked for (None: cleared).
        alarms: Vec<Option<u64>>,
        presses: u64,
        /// The power supply as each reading finds it (the last one stays).
        power: std::collections::VecDeque<Option<crate::low_battery::Level>>,
        switched_off: Option<crate::auto_off::Plan>,
        /// The wall clock against CLOCK_BOOTTIME (`wall_offset`); a clock set moves it.
        offset: f64,
        pauses: usize,
        /// A power key press arrives while the look in the dark (`settle`) or the confirming pause runs.
        press_at_settle: bool,
        press_at_pause: bool,
        /// A power off begins before the next round.
        shutting: bool,
        /// How the saves end, in turn (confirmed when empty).
        saves: std::collections::VecDeque<bool>,
        /// A real clamshell's lid (Some(true): closed); None on a device without one, the RG Rotate's swivel included
        /// (`DeepWorker::lid_closed`).
        lid: Option<bool>,
        lid_opens: u64,
        /// The lid opens while the look in the dark (`settle`) runs.
        lid_open_at_settle: bool,
        /// The lid opens while this save runs (1: the one before the suspend, 2: the switch-off's).
        lid_open_at_save: Option<usize>,
        /// The power key is pressed while this save runs (as `lid_open_at_save`).
        press_at_save: Option<usize>,
        /// The lid opens while the battery is read (Some(seen): whether the pad thread reads the opening).
        lid_open_at_power: Option<bool>,
        saves_done: usize,
        open_during_sync: bool,
        open_on_failure: bool,
        measured: Option<(SuspendResult, f64)>,
        power_reads: usize,
        clock_step: f64,
        key_at_resume: bool,
        /// Where the trail's lines go, as `DeepWorker` writes them (None: nowhere).
        trail_dir: Option<PathBuf>,
        /// The step in the middle of which the power is lost.
        dies_at: Option<&'static str>,
    }

    fn fake(volume: Option<(u32, bool)>, slept: bool) -> FakeDeep {
        FakeDeep {
            log: Vec::new(),
            origins: Vec::new(),
            volume,
            slept,
            script: Default::default(),
            clock: 1000.0,
            rtc: None,
            alarms: Vec::new(),
            presses: 0,
            power: Default::default(),
            switched_off: None,
            offset: 1.7e9,
            pauses: 0,
            press_at_settle: false,
            press_at_pause: false,
            shutting: false,
            saves: Default::default(),
            lid: None,
            lid_opens: 0,
            lid_open_at_settle: false,
            lid_open_at_save: None,
            press_at_save: None,
            lid_open_at_power: None,
            saves_done: 0,
            open_during_sync: false,
            open_on_failure: false,
            measured: None,
            power_reads: 0,
            clock_step: 0.0,
            key_at_resume: false,
            trail_dir: None,
            dies_at: None,
        }
    }

    impl FakeDeep {
        fn at(&self, step: &str) {
            if self.dies_at == Some(step) {
                std::panic::resume_unwind(Box::new("power lost"));
            }
        }
        fn open_lid(&mut self, seen: bool) {
            assert!(self.lid.is_some(), "a lid opens only on a clamshell");
            self.lid = Some(false);
            self.lid_opens += seen as u64;
        }
    }

    impl DeepSteps for FakeDeep {
        fn trail(&mut self, line: &str) {
            if let Some(dir) = &self.trail_dir {
                crate::shutdown_log::event(dir, line);
            }
        }
        fn save(&mut self) -> Saved {
            self.at("save");
            self.log.push("save");
            self.saves_done += 1;
            if self.lid_open_at_save == Some(self.saves_done) {
                self.open_lid(true);
            }
            self.presses += (self.press_at_save == Some(self.saves_done)) as u64;
            if self.saves.pop_front().unwrap_or(true) { Saved::Ok } else { Saved::Failed }
        }
        fn volume(&mut self) -> Option<(u32, bool)> {
            self.log.push("read volume");
            self.volume
        }
        fn set_volume(&mut self, _: (u32, bool), kick: bool) {
            self.log.push(if kick { "volume again" } else { "store volume" });
        }
        fn sync_fs(&mut self) -> bool {
            self.at("sync");
            if self.open_during_sync {
                self.open_lid(true);
            }
            true
        }
        fn suspend(&mut self, origin: SuspendOrigin, _: Watch) -> SuspendResult {
            self.at("before the command");
            self.origins.push(origin);
            self.log.push("suspend");
            self.trail("sleep: suspending");
            self.at("asleep");
            if self.open_on_failure {
                self.open_lid(true);
                return SuspendResult::Failed;
            }
            if let Some((result, elapsed)) = self.measured.take() {
                self.clock += elapsed;
                self.offset += self.clock_step;
                self.presses += self.key_at_resume as u64;
                return result;
            }
            let Some(ends) = self.script.pop_front() else {
                return if self.slept { SuspendResult::Slept } else { SuspendResult::Failed };
            };
            let alarm = |f: &mut FakeDeep| {
                f.clock = f.rtc.take().expect("asleep with no alarm set: it would never wake");
            };
            match ends {
                Ends::Fails => return SuspendResult::Failed,
                Ends::Key(after) => match self.rtc {
                    Some(at) if at <= self.clock + after => alarm(self),
                    _ => {
                        self.clock += after;
                        self.presses += 1;
                    }
                },
                Ends::Alarm => alarm(self),
                Ends::AlarmAndKey => {
                    alarm(self);
                    self.presses += 1;
                }
                Ends::RtcJump(after) => {
                    // CLOCK_BOOTTIME only moves by the time asleep; the alarm is spent. The wall clock was set forward.
                    self.clock += after;
                    self.rtc = None;
                    self.offset += 3600.0;
                }
                Ends::LidOpens(after) | Ends::LidOpensUnseen(after) => {
                    self.clock += after;
                    self.open_lid(matches!(ends, Ends::LidOpens(_)));
                }
            }
            SuspendResult::Slept
        }
        fn resumed(&mut self) {
            self.at("wake");
            self.log.push("screen and game on");
        }
        fn wait_for_hooks(&mut self) {
            self.log.push("wake hooks done");
        }
        fn done(&mut self, slept: bool) {
            self.log.push(if slept { "done" } else { "failed" });
        }
        fn clock(&mut self) -> f64 {
            self.clock
        }
        fn alarm(&mut self, secs: Option<u64>) {
            self.log.push(if secs.is_some() { "alarm" } else { "clear alarm" });
            self.alarms.push(secs);
            self.rtc = secs.map(|s| self.clock + s as f64);
        }
        fn power_presses(&mut self) -> u64 {
            self.presses
        }
        fn lid_opens(&mut self) -> u64 {
            self.lid_opens
        }
        fn lid_closed(&mut self) -> Option<bool> {
            self.lid
        }
        fn settle(&mut self) {
            self.log.push("settle in the dark");
            self.clock += 1.0;
            self.presses += self.press_at_settle as u64;
            if self.lid_open_at_settle {
                self.open_lid(true);
            }
        }
        fn power(&mut self) -> Option<crate::low_battery::Level> {
            self.power_reads += 1;
            if let Some(seen) = self.lid_open_at_power.take() {
                self.open_lid(seen);
            }
            let now = if self.power.len() > 1 { self.power.pop_front() } else { self.power.front().copied() };
            now.flatten()
        }
        fn wall_offset(&mut self) -> f64 {
            self.offset
        }
        fn shutting_down(&mut self) -> bool {
            self.shutting
        }
        fn pause(&mut self, _: Duration) {
            self.log.push("confirm in the dark");
            self.pauses += 1;
            self.clock += 2.0;
            self.presses += self.press_at_pause as u64;
        }
        fn switch_off(&mut self, plan: crate::auto_off::Plan, _: Watch) {
            self.log.push("switch off");
            self.switched_off = Some(plan);
        }
    }

    fn run_deep(volume: Option<(u32, bool)>, slept: bool) -> Vec<&'static str> {
        let mut f = fake(volume, slept);
        run_sequence(&mut f, None, SuspendOrigin::Other);
        f.log
    }

    const HOUR: f64 = 3600.0;
    const MIN: f64 = 60.0;

    fn on_battery() -> Option<crate::low_battery::Level> {
        Some(crate::low_battery::Level { percent: 70, external_power: false })
    }

    fn on_charger() -> Option<crate::low_battery::Level> {
        Some(crate::low_battery::Level { percent: 70, external_power: true })
    }

    /// A deep sleep with switch-off after 3 h, from the fake clock's start, the suspends ending as `script` says.
    fn run_plan(script: &[Ends], power: &[Option<crate::low_battery::Level>]) -> FakeDeep {
        let mut f = fake(Some((60, false)), true);
        f.script = script.iter().copied().collect();
        f.power = power.iter().copied().collect();
        let plan = crate::auto_off::Plan::new(f.clock, 180, MIN);
        run_sequence(&mut f, Some(plan), SuspendOrigin::Other);
        assert!(f.script.is_empty(), "every suspend of the script happened");
        f
    }

    #[test]
    fn rtc_and_clock_step_re_suspends_do_not_inherit_a_power_keys_permission() {
        let mut f = fake(None, true);
        f.script = [Ends::RtcJump(60.0), Ends::Alarm, Ends::Key(1.0)].into();
        f.power = [on_charger()].into();
        let plan = crate::auto_off::Plan::new(f.clock, 180, MIN);
        run_sequence(&mut f, Some(plan), SuspendOrigin::PowerKey);
        assert!(f.script.is_empty());
        assert_eq!(f.origins, [SuspendOrigin::PowerKey, SuspendOrigin::Other, SuspendOrigin::Other]);

        let mut blocked = fake(None, false);
        let plan = crate::auto_off::Plan::new(blocked.clock, 180, MIN);
        run_sequence(&mut blocked, Some(plan), SuspendOrigin::Other);
        assert_eq!(blocked.origins, [SuspendOrigin::Other]);
        assert_eq!(blocked.rtc, None, "a refused suspend leaves no alarm armed");
        assert_eq!(blocked.log.last(), Some(&"failed"));
        assert!(!blocked.log.contains(&"screen and game on"));
    }

    #[test]
    fn the_alarm_on_battery_switches_off_with_nothing_turned_on() {
        let f = run_plan(&[Ends::Alarm], &[on_battery()]);
        assert_eq!(
            f.log,
            [
                "save", "read volume", "store volume", "alarm", "suspend", "settle in the dark",
                "confirm in the dark", "confirm in the dark", "save", "clear alarm", "switch off"
            ],
            "no screen, no game, no volume: the screen stays dark; the battery was read three times, the game saved again"
        );
        assert_eq!(f.alarms, [Some(3 * 3600), None]);
        assert_eq!(f.switched_off.map(|p| p.minutes), Some(180));
    }

    #[test]
    fn a_save_that_fails_at_the_switch_off_time_keeps_it_asleep_with_no_alarm() {
        // Long asleep on battery, but the game's state can't be confirmed (a failed write, or RetroArch): never
        // switched off; asleep again with no alarm, and the next wake is the player's, the game where it was.
        let mut f = fake(Some((60, false)), true);
        f.script = [Ends::Alarm, Ends::Key(5.0 * HOUR)].into();
        f.power = [on_battery()].into();
        f.saves = [true, false].into();
        let plan = crate::auto_off::Plan::new(f.clock, 180, MIN);
        run_sequence(&mut f, Some(plan), SuspendOrigin::Other);
        assert!(f.script.is_empty());
        assert_eq!(f.switched_off, None, "no power off without the game saved");
        assert_eq!(f.alarms, [Some(3 * 3600), None], "no alarm armed again: it stays asleep until woken");
        assert_eq!(
            f.log,
            [
                "save", "read volume", "store volume", "alarm", "suspend", "settle in the dark",
                "confirm in the dark", "confirm in the dark", "save", "clear alarm", "suspend",
                "screen and game on", "volume again", "wake hooks done", "volume again", "done"
            ]
        );
        // The save before the suspend failing too changes nothing: the one that counts is the one at the time.
        let mut f = fake(None, true);
        f.script = [Ends::Alarm].into();
        f.power = [on_battery()].into();
        f.saves = [false, true].into();
        let plan = crate::auto_off::Plan::new(f.clock, 180, MIN);
        run_sequence(&mut f, Some(plan), SuspendOrigin::Other);
        assert!(f.switched_off.is_some(), "saved at the switch-off time: switched off");
    }

    #[test]
    fn on_the_charger_it_stays_asleep_and_looks_again_a_period_later() {
        // Two alarms on the charger, then woken by the power key: never switched off, never visible before the key.
        let f = run_plan(&[Ends::Alarm, Ends::Alarm, Ends::Key(600.0)], &[on_charger()]);
        assert_eq!(f.switched_off, None);
        assert_eq!(
            f.log,
            [
                "save", "read volume", "store volume",
                "alarm", "suspend", "settle in the dark",
                "alarm", "suspend", "settle in the dark",
                "alarm", "suspend",
                "screen and game on", "clear alarm", "volume again", "wake hooks done", "volume again", "done"
            ]
        );
        // Each new alarm a full period after the decision (the settle took a second of the fake clock).
        assert_eq!(f.alarms, [Some(3 * 3600), Some(3 * 3600), Some(3 * 3600), None]);
        // Unplugged in the bag between the first and the second look: the second one switches off.
        let f = run_plan(&[Ends::Alarm, Ends::Alarm], &[on_charger(), on_battery()]);
        assert!(f.switched_off.is_some());
        // A battery that can't be read is no reason to switch off either.
        let f = run_plan(&[Ends::Alarm, Ends::Key(5.0)], &[None]);
        assert_eq!(f.switched_off, None);
    }

    #[test]
    fn a_button_wake_before_the_alarm_is_a_normal_wake_with_nothing_added_before_the_screen() {
        let f = run_plan(&[Ends::Key(HOUR)], &[on_battery()]);
        assert_eq!(f.switched_off, None);
        assert_eq!(
            f.log,
            ["save", "read volume", "store volume", "alarm", "suspend", "screen and game on", "clear alarm", "volume again", "wake hooks done", "volume again", "done"],
            "no settling, no battery read on the way to the screen; the alarm is cleared after it"
        );
        assert_eq!(f.rtc, None, "no alarm left to go off later");
        // Without switch-off nothing about the alarm happens at all (the wake of before 2026-10-25).
        assert!(!run_deep(Some((60, false)), true).iter().any(|s| s.contains("alarm")));
    }

    /// Settings › System › Advanced › Time › Date and time sets the wall clock and the RTC (`manual_time`). Switching off after
    /// sleeping counts on CLOCK_BOOTTIME, not the wall clock, and arms the RTC alarm relative ("+N") just before each
    /// suspend and clears it after every wake, so a clock set while awake finds no alarm, and moves nothing it counts
    /// on. An alarm the jump fires early (the kernel does for an armed alarm the new RTC time has passed, between the
    /// arming and the suspend) is no wake of a player and no new start of the count: the wall clock against
    /// CLOCK_BOOTTIME moved, so it is asleep again for what is left (2026-10-26; before, the screen came on in the bag
    /// and the next sleep began a full 3 h).
    #[test]
    fn a_clock_set_by_hand_neither_switches_off_nor_wakes_the_screen_nor_restarts_the_count() {
        // The plan's clock is not the wall clock: a set of the wall clock doesn't move it.
        let wall = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64();
        assert!((wall - crate::auto_off::clock()).abs() > 1e8, "auto_off counts on CLOCK_BOOTTIME");
        // A wake by the power key an hour in: no alarm is left armed while the Pocket is awake (and the clock is set).
        let f = run_plan(&[Ends::Key(HOUR)], &[on_battery()]);
        assert_eq!((f.rtc, f.switched_off), (None, None));
        // The clock set, the alarm fired early, on battery, nobody there: the screen stays dark and the game paused;
        // asleep again for what is left of the period, then the alarm at its real time switches off.
        let f = run_plan(&[Ends::RtcJump(600.0), Ends::Alarm], &[on_battery()]);
        assert_eq!(f.switched_off.map(|p| p.minutes), Some(180));
        assert_eq!(
            f.log,
            [
                "save", "read volume", "store volume", "alarm", "suspend", "settle in the dark",
                "alarm", "suspend", "settle in the dark", "confirm in the dark", "confirm in the dark", "save", "clear alarm", "switch off"
            ]
        );
        // The second alarm is what was left of the first period (600 s asleep and the 1 s look), not a new 3 h.
        assert_eq!(f.alarms, [Some(3 * 3600), Some(3 * 3600 - 601), None]);
        // A key pressed at that moment is someone there: a normal wake, as after any wake.
        let mut g = fake(Some((60, false)), true);
        g.script = [Ends::RtcJump(600.0)].into_iter().collect();
        g.press_at_settle = true;
        let plan = crate::auto_off::Plan::new(g.clock, 180, MIN);
        run_sequence(&mut g, Some(plan), SuspendOrigin::Other);
        assert_eq!(g.switched_off, None);
        assert_eq!(
            g.log,
            ["save", "read volume", "store volume", "alarm", "suspend", "settle in the dark", "screen and game on", "clear alarm", "volume again", "wake hooks done", "volume again", "done"]
        );
        assert_eq!(g.rtc, None);
        // The next dark spell keeps counting on its own clock: the switch-off is a full period after its first suspend.
        let next = plan_for_deep(Some(180), None, g.clock, MIN).unwrap();
        assert!(!next.due(g.clock + 60.0));
        assert_eq!(next.secs_left(g.clock), 3 * 3600);
    }

    /// A clamshell (RG35XX SP, RG34XX SP, Flip 2, RG DS Plus) closed and put away, opened long past its switch-off time:
    /// the lid's own wake is someone there. It wakes as always, the screen and the game on, and never powers off in
    /// the player's hands. Read either way: the opening the pad thread saw, or only the lid's level now (no event
    /// across the thaw), as it was closed at the suspend.
    #[test]
    fn a_clamshell_opened_past_the_switch_off_time_wakes_and_never_switches_off() {
        let awake = [
            "save", "read volume", "store volume", "alarm", "suspend", "settle in the dark",
            "screen and game on", "clear alarm", "volume again", "wake hooks done", "volume again", "done",
        ];
        for ends in [Ends::LidOpens(2.0 * HOUR), Ends::LidOpensUnseen(2.0 * HOUR)] {
            let mut f = fake(Some((60, false)), true);
            f.lid = Some(true);
            f.script = [ends].into();
            f.power = [on_battery()].into();
            let plan = crate::auto_off::Plan::new(f.clock, 60, MIN);
            run_sequence(&mut f, Some(plan), SuspendOrigin::Lid);
            assert_eq!(f.switched_off, None, "{ends:?}: switched off in the player's hands");
            assert_eq!(f.log, awake, "{ends:?}");
            assert_eq!(f.rtc, None, "no alarm left armed while awake");
        }
        // The alarm on time with the lid closed, and the lid opened while it looks in the dark: someone, a normal wake.
        let mut f = fake(Some((60, false)), true);
        f.lid = Some(true);
        f.script = [Ends::Alarm].into();
        f.power = [on_battery()].into();
        f.lid_open_at_settle = true;
        let plan = crate::auto_off::Plan::new(f.clock, 60, MIN);
        run_sequence(&mut f, Some(plan), SuspendOrigin::Lid);
        assert_eq!(f.switched_off, None);
        assert_eq!(f.log, awake);
        // The lid stays closed (in a bag): the alarm switches it off as chosen.
        let mut f = fake(Some((60, false)), true);
        f.lid = Some(true);
        f.script = [Ends::Alarm].into();
        f.power = [on_battery()].into();
        let plan = crate::auto_off::Plan::new(f.clock, 60, MIN);
        run_sequence(&mut f, Some(plan), SuspendOrigin::Lid);
        assert_eq!(f.switched_off.map(|p| p.minutes), Some(60), "closed and nobody there: switched off");
    }

    /// The clock set during the suspend fires the alarm early; a lid opened while it looks is someone there, as the
    /// power key is: awake, not asleep again.
    #[test]
    fn a_clamshell_opened_at_a_clock_step_wake_is_someone_there() {
        let mut g = fake(Some((60, false)), true);
        g.lid = Some(true);
        g.script = [Ends::RtcJump(600.0)].into();
        g.lid_open_at_settle = true;
        let plan = crate::auto_off::Plan::new(g.clock, 180, MIN);
        run_sequence(&mut g, Some(plan), SuspendOrigin::Lid);
        assert_eq!(g.switched_off, None);
        assert_eq!(
            g.log,
            ["save", "read volume", "store volume", "alarm", "suspend", "settle in the dark", "screen and game on", "clear alarm", "volume again", "wake hooks done", "volume again", "done"]
        );
        // Nobody opened it: asleep again for what is left, as before.
        let f = {
            let mut f = fake(Some((60, false)), true);
            f.lid = Some(true);
            f.script = [Ends::RtcJump(600.0), Ends::Alarm].into();
            f.power = [on_battery()].into();
            let plan = crate::auto_off::Plan::new(f.clock, 180, MIN);
            run_sequence(&mut f, Some(plan), SuspendOrigin::Lid);
            f
        };
        assert_eq!(f.alarms, [Some(3 * 3600), Some(3 * 3600 - 601), None]);
        assert_eq!(f.switched_off.map(|p| p.minutes), Some(180));
    }

    /// A clamshell put to sleep open (the power key, or the timers) and woken by its alarm with the lid still open is
    /// nobody there: the lid's level counts only when it was closed at the suspend, so it still switches off.
    #[test]
    fn a_clamshell_slept_open_still_switches_off_at_its_alarm() {
        for origin in [SuspendOrigin::PowerKey, SuspendOrigin::Other] {
            let mut f = fake(Some((60, false)), true);
            f.lid = Some(false);
            f.script = [Ends::Alarm].into();
            f.power = [on_battery()].into();
            let plan = crate::auto_off::Plan::new(f.clock, 30, MIN);
            run_sequence(&mut f, Some(plan), origin);
            assert_eq!(f.switched_off.map(|p| p.minutes), Some(30), "{origin:?}");
            assert_eq!(f.log.last(), Some(&"switch off"));
        }
    }

    /// Only a real clamshell's lid is read (`on_clamshell`): the RG Rotate's swivel, played turned, and handhelds
    /// without a lid never count it, so their alarm still switches off whatever the switch says.
    #[test]
    fn the_rotates_swivel_and_lidless_handhelds_never_count_as_someone_there() {
        use crate::device::from_override;
        for k in ["rg35xx-sp", "rg34xx-sp", "flip2", "rgdsplus"] {
            assert_eq!(on_clamshell(&from_override(k), || 7), Some(7), "{k}");
        }
        for k in ["rgrotate", "miniv2", "rg35xx-plus", "rg556", ""] {
            assert_eq!(on_clamshell(&from_override(k), || 7), None, "{k}");
        }
        // What the worker then reads on them (no lid level, no openings): the alarm on battery switches off.
        let f = run_plan(&[Ends::Alarm], &[on_battery()]);
        assert_eq!(f.switched_off.map(|p| p.minutes), Some(180));
    }

    /// The switch-off's save takes its moment; a clamshell opened meanwhile is someone there: it wakes as always and is
    /// never powered off in the player's hands.
    #[test]
    fn a_clamshell_opened_while_the_game_saves_for_the_switch_off_wakes() {
        let mut f = fake(Some((60, false)), true);
        f.lid = Some(true);
        f.script = [Ends::Alarm].into();
        f.power = [on_battery()].into();
        f.lid_open_at_save = Some(2);
        let plan = crate::auto_off::Plan::new(f.clock, 60, MIN);
        run_sequence(&mut f, Some(plan), SuspendOrigin::Lid);
        assert_eq!(f.switched_off, None);
        assert_eq!(
            f.log,
            [
                "save", "read volume", "store volume", "alarm", "suspend", "settle in the dark", "confirm in the dark",
                "confirm in the dark", "save", "screen and game on", "clear alarm", "volume again", "wake hooks done",
                "volume again", "done"
            ]
        );
    }

    /// The first save, before any suspend, takes its moment too: a clamshell opened or the power key pressed meanwhile
    /// is someone there. Never suspended in their hands: awake at once, the alarm never armed.
    #[test]
    fn someone_who_comes_during_the_first_save_is_never_suspended_on() {
        for (lid, press) in [(true, false), (false, true)] {
            for planned in [false, true] {
                let mut f = fake(Some((60, false)), true);
                f.lid = Some(true);
                if lid {
                    f.lid_open_at_save = Some(1);
                }
                if press {
                    f.press_at_save = Some(1);
                }
                f.power = [on_battery()].into();
                let plan = planned.then(|| crate::auto_off::Plan::new(f.clock, 60, MIN));
                run_sequence(&mut f, plan, SuspendOrigin::Lid);
                let case = format!("lid {lid}, key {press}, planned {planned}");
                assert!(f.origins.is_empty(), "{case}: no suspend");
                assert!(f.alarms.iter().all(Option::is_none), "{case}: no alarm armed");
                assert_eq!(f.switched_off, None, "{case}");
                let mut want = vec!["save", "read volume", "store volume", "screen and game on"];
                if planned {
                    want.push("clear alarm");
                }
                want.extend(["volume again", "wake hooks done", "volume again", "done"]);
                assert_eq!(f.log, want, "{case}");
            }
        }
    }

    /// Asleep again in the same deep sleep (here on the charger): a lid opened between the verdict and the next suspend
    /// wakes it rather than suspending in the player's hands, also when only its level says so. The lid counted closed
    /// at the first suspend stays so: re-read now (open) it would look like a Pocket put to sleep open.
    #[test]
    fn a_clamshell_opened_before_it_goes_asleep_again_wakes() {
        for seen in [true, false] {
            let mut f = fake(Some((60, false)), true);
            f.lid = Some(true);
            f.script = [Ends::Alarm].into();
            f.power = [on_charger()].into();
            f.lid_open_at_power = Some(seen);
            let plan = crate::auto_off::Plan::new(f.clock, 60, MIN);
            run_sequence(&mut f, Some(plan), SuspendOrigin::Lid);
            assert_eq!(f.switched_off, None, "seen {seen}");
            assert_eq!(f.origins.len(), 1, "seen {seen}: no second suspend");
            assert_eq!(
                f.log,
                [
                    "save", "read volume", "store volume", "alarm", "suspend", "settle in the dark", "screen and game on",
                    "clear alarm", "volume again", "wake hooks done", "volume again", "done"
                ],
                "seen {seen}"
            );
        }
        // Nobody there: asleep again on the charger as before.
        let f = run_plan(&[Ends::Alarm, Ends::Key(600.0)], &[on_charger()]);
        assert_eq!((f.switched_off, f.origins.len()), (None, 2));
    }

    /// A clamshell closed in the middle of an update, install, download or backup (`Ctx::busy`) goes dark at once but
    /// never suspends while it lasts, not even by the idle timer; the lid's suspend comes once it is over. Opened
    /// meanwhile, it is awake and nothing waits. Not busy: asleep at once, as always.
    #[test]
    fn a_lid_closed_while_something_is_busy_waits_for_it_before_the_suspend() {
        let busy = Ctx { busy: true, ..Ctx::default() };
        let (_dir, mut s, file) = test_sleep("lid-busy");
        s.force_power_key = true;
        s.game_started(some_game());
        assert!(s.on_pad(&lid(true), busy));
        assert_eq!((s.state(), s.lid_held, level(&file).as_str()), (State::Light, true, "0"), "dark at once, no suspend");
        // Long dark: the idle timer would suspend by now; it doesn't while the lid is held.
        s.timers.light_since = Some(Instant::now() - Duration::from_secs(3600));
        let next = s.tick(busy);
        assert_eq!(s.state(), State::Light, "still busy: no suspend");
        assert!(next.is_some_and(|t| t <= Instant::now() + LID_RETRY), "it looks again");
        s.tick(Ctx::default());
        assert_eq!((s.state(), s.deep_origin, s.lid_held), (State::Deep, Some(SuspendOrigin::Lid), false), "over: asleep");

        let (_dir, mut s, _) = test_sleep("lid-busy-open");
        s.force_power_key = true;
        s.on_pad(&lid(true), busy);
        s.on_pad(&lid(false), busy);
        s.tick(Ctx::default());
        assert_eq!((s.state(), s.lid_held), (State::Awake, false), "opened while held: awake, nothing waits");

        let (_dir, mut s, _) = test_sleep("lid-not-busy");
        s.force_power_key = true;
        s.game_started(some_game());
        s.on_pad(&lid(true), Ctx::default());
        assert_eq!((s.state(), s.deep_origin), (State::Deep, Some(SuspendOrigin::Lid)), "not busy: asleep at once");
    }

    /// A power off that began while the deep sleep went round again: it neither arms an alarm nor suspends.
    #[test]
    fn a_deep_sleep_that_finds_a_power_off_under_way_neither_arms_nor_suspends() {
        let mut f = fake(Some((60, false)), true);
        f.shutting = true;
        let plan = crate::auto_off::Plan::new(f.clock, 180, MIN);
        run_sequence(&mut f, Some(plan), SuspendOrigin::Other);
        assert!(!f.log.contains(&"alarm") && !f.log.contains(&"suspend") && !f.log.contains(&"done"), "{:?}", f.log);
        assert!(f.alarms.is_empty());
    }

    /// The wake hooks can outlast their 15 s cap and a charger's state arrives seconds after the wake: the first
    /// reading of "battery" is not enough to switch off.
    #[test]
    fn a_charger_that_shows_up_after_the_first_reading_keeps_it_asleep() {
        // Battery at the alarm, the charger by the second reading: no switch-off; asleep again, a full period on.
        let f = run_plan(&[Ends::Alarm, Ends::Key(5.0)], &[on_battery(), on_charger()]);
        assert_eq!(f.switched_off, None);
        assert_eq!(f.pauses, 1);
        assert_eq!(&f.log[3..6], ["alarm", "suspend", "settle in the dark"]);
        assert_eq!(f.log[6], "confirm in the dark");
        assert_eq!(f.alarms.len(), 3, "armed again, then cleared at the key's wake: {:?}", f.alarms);
        // Charger only at the third reading.
        let f = run_plan(&[Ends::Alarm, Ends::Key(5.0)], &[on_battery(), on_battery(), on_charger()]);
        assert_eq!((f.switched_off, f.pauses), (None, 2));
        // A battery that cannot be read on the way is no reason either.
        let f = run_plan(&[Ends::Alarm, Ends::Key(5.0)], &[on_battery(), None]);
        assert_eq!(f.switched_off, None);
        // The power key in that window: someone is there.
        let mut g = fake(Some((60, false)), true);
        g.script = [Ends::Alarm].into_iter().collect();
        g.power = [on_battery()].into_iter().collect();
        g.press_at_pause = true;
        let plan = crate::auto_off::Plan::new(g.clock, 180, MIN);
        run_sequence(&mut g, Some(plan), SuspendOrigin::Other);
        assert_eq!(g.switched_off, None);
        assert!(g.log.contains(&"screen and game on"), "{:?}", g.log);
    }

    #[test]
    fn the_power_key_at_the_moment_of_the_alarm_wakes_it() {
        let f = run_plan(&[Ends::AlarmAndKey], &[on_battery()]);
        assert_eq!(f.switched_off, None);
        assert_eq!(
            &f.log[3..],
            ["alarm", "suspend", "settle in the dark", "screen and game on", "clear alarm", "volume again", "wake hooks done", "volume again", "done"]
        );
    }

    #[test]
    fn a_failed_suspend_clears_the_alarm_and_the_next_try_sets_only_what_is_left() {
        let f = run_plan(&[Ends::Fails], &[on_battery()]);
        assert_eq!(f.log, ["save", "read volume", "store volume", "alarm", "suspend", "clear alarm", "failed"]);
        assert_eq!(f.rtc, None);
        // The next try (2 min later, `Timers::deep_wait`) keeps the dark spell's plan: the alarm for what is left.
        let plan = plan_for_deep(Some(180), None, 1000.0, MIN).unwrap();
        let later = plan_for_deep(Some(180), Some(plan), 1120.0, MIN).unwrap();
        assert_eq!(later, plan);
        assert_eq!(later.secs_left(1120.0), 3 * 3600 - 120);
        // A time that passed with nothing able to act (on the charger in light sleep): a full period from now.
        assert_eq!(plan_for_deep(Some(180), Some(plan), plan.at + 50.0, MIN).unwrap().at, plan.at + 50.0 + 3.0 * HOUR);
        // Changed in Settings since: the new time, from now. Off: none.
        assert_eq!(plan_for_deep(Some(60), Some(plan), 2000.0, MIN).unwrap().at, 2000.0 + HOUR);
        assert_eq!(plan_for_deep(None, Some(plan), 2000.0, MIN), None);
    }

    #[test]
    fn screen_and_game_come_on_before_the_wake_hooks_and_the_volume() {
        // Instant on: before 2026-10-24 the screen waited for ROCKNIX's wake hooks and the volume (seconds).
        assert_eq!(
            run_deep(Some((60, false)), true),
            [
                "save",
                "read volume",
                "store volume",
                "suspend",
                "screen and game on",
                "volume again",
                "wake hooks done",
                "volume again",
                "done"
            ]
        );
        assert_eq!(
            run_deep(None, true),
            ["save", "read volume", "suspend", "screen and game on", "wake hooks done", "done"]
        );
        // A suspend that didn't happen: nothing comes on (it stays in light sleep and tries again later).
        assert_eq!(run_deep(Some((60, false)), false), ["save", "read volume", "store volume", "suspend", "failed"]);
    }

    #[test]
    fn hardening_slow_systemctl_hooks_are_not_sleep() {
        let start = SuspendProbe { stats: Some((7, 1)), asleep: 4.0 };
        let slow = Duration::from_secs(8);
        let default = default_command(PowerAction::Sleep);
        for command in [
            suspend_command(&default, SuspendOrigin::Lid),
            suspend_command(&default, SuspendOrigin::Other),
            "sync; /usr/bin/systemctl suspend".into(),
        ] {
            let blocked = custom_block(&command, slow);
            assert_eq!(suspend_outcome(start, start, blocked), None, "{command}");
            let bare = SuspendProbe { stats: None, ..start };
            assert_eq!(suspend_outcome(bare, bare, blocked), None);
            let failed = SuspendProbe { stats: Some((7, 2)), ..start };
            assert_eq!(suspend_outcome(start, failed, blocked), Some(false));
            let back = SuspendProbe { stats: Some((8, 1)), ..start };
            assert_eq!(suspend_outcome(start, back, blocked), Some(true));
        }
        assert_eq!(suspend_outcome(start, start, custom_block("sleep 8", slow)), Some(true));
    }

    fn rtc_cycle() -> (SuspendSample, SuspendSample) {
        let dir = TestDir::new("sleep-rtc1");
        let path = dir.join("rtc1");
        std::fs::create_dir(&path).unwrap();
        let rtc = crate::auto_off::Rtc::at(path.join("wakealarm"));
        let read = |success, epoch: &str, alarm: &str| {
            std::fs::write(path.join("since_epoch"), epoch).unwrap();
            std::fs::write(rtc.path(), alarm).unwrap();
            SuspendSample {
                probe: SuspendProbe { stats: Some((success, 0)), asleep: 8.0 },
                boot: 1000.0,
                rtc: rtc.reading(),
            }
        };
        (read(3, "87145\n", "88045\n"), read(4, "88045\n", ""))
    }

    fn measured_wake(result: SuspendResult, key: bool, step: f64) -> FakeDeep {
        let mut f = fake(None, false);
        f.measured = Some((result, 0.0));
        f.key_at_resume = key;
        f.clock_step = step;
        f.power = [on_battery()].into();
        let plan = crate::auto_off::Plan::new(f.clock, 15, MIN);
        run_sequence(&mut f, Some(plan), SuspendOrigin::Other);
        f
    }

    #[test]
    fn hardening_rtc1_restores_only_missing_sleep_and_honours_the_alarm() {
        let (before, mut after) = rtc_cycle();
        let target = before.rtc.armed_for(900);
        assert_eq!(target, Some(88045));
        assert_eq!(after.result(&before, target, false, None), SuspendResult::Wake);
        assert_eq!(before.result(&before, target, true, None), SuspendResult::Wake);
        assert_eq!(after.rtc_correction(&before), Some(900.0));
        let f = measured_wake(after.result(&before, target, true, None), false, 0.0);
        assert_eq!(f.switched_off.map(|p| p.minutes), Some(15));
        assert_eq!(f.pauses, 2);
        assert!(!f.log.contains(&"screen and game on"));
        let f = measured_wake(after.result(&before, target, true, None), false, 900.0);
        assert_eq!(f.switched_off.map(|p| p.minutes), Some(15), "the system set the clock on by the time asleep");
        for (key, step) in [(true, 0.0), (true, 900.0), (false, 3600.0), (false, -3600.0), (false, -900.0)] {
            let f = measured_wake(after.result(&before, target, true, None), key, step);
            assert_eq!(f.switched_off, None);
            assert!(f.log.contains(&"screen and game on"));
            assert!(!f.log.contains(&"settle in the dark"));
            assert_eq!(f.origins.len(), 1);
        }
        // Nine RTC seconds include four seconds of awake work in the hooks.
        after.boot += 4.0;
        after.rtc.since_epoch = Some(87154);
        assert_eq!(after.rtc_correction(&before), Some(5.0));
        after.boot += 5.0;
        after.probe.asleep += 5.0;
        assert_eq!(after.rtc_correction(&before), None);
        after.rtc.since_epoch = Some(88045);
        assert_eq!(after.rtc_correction(&before), None, "a running suspend clock wins over an RTC step");
    }

    #[test]
    fn hardening_uncertain_rtc_evidence_never_switches_off_or_retries() {
        for case in 0..13 {
            let (before, mut after) = rtc_cycle();
            let mut target = before.rtc.armed_for(900);
            match case {
                0 => after.rtc.since_epoch = None,
                1 => after.rtc.since_epoch = Some(87100),
                2 => after.rtc.since_epoch = Some(u64::MAX),
                3 => after.rtc.since_epoch = Some(89045),
                4 => after.rtc.name = "rtc0".into(),
                5 => after.rtc.wakealarm = "88045".into(),
                6 => after.probe.stats = None,
                7 => after.probe.stats = before.probe.stats,
                8 => target = None,
                9 => target = Some(88044),
                10 => after.probe.stats = Some((4, 1)),
                11 => after.boot -= 1.0,
                _ => after.probe.stats = Some((5, 0)),
            }
            let result = after.result(&before, target, true, None);
            assert_eq!(result, SuspendResult::Wake, "{case}");
            let f = measured_wake(result, false, 0.0);
            assert_eq!(f.switched_off, None, "{case}");
            assert_eq!(f.alarms, [Some(900), None], "{case}");
            assert!(f.log.contains(&"screen and game on"), "{case}");
        }
    }

    fn s2idle_cycle(boot: f64, monotonic: f64, rtc: u64, period: u64) -> (SuspendSample, SuspendSample) {
        let (mut before, mut after) = rtc_cycle();
        let start = before.rtc.since_epoch.unwrap();
        before.rtc.wakealarm = (start + period).to_string();
        after.boot += boot;
        after.probe.asleep += boot - monotonic;
        after.rtc.since_epoch = Some(start + rtc);
        (before, after)
    }

    fn run_s2idle(before: &SuspendSample, after: &SuspendSample, period: u64, f: &mut FakeDeep) {
        let plan = crate::auto_off::Plan::new(f.clock, 15, period as f64 / 15.0);
        let target = before.rtc.armed_for(plan.secs_left(f.clock));
        f.measured = Some((after.result(before, target, true, None), after.boot - before.boot));
        run_sequence(f, Some(plan), SuspendOrigin::PowerKey);
    }

    #[test]
    fn s2idle_alarm_on_battery_checks_power_three_times_and_saves_before_switching_off() {
        // Both clocks advance together, even with a small negative change in their difference.
        for (boot, mono, rtc, period) in [(8.5465, 8.5470, 9, 8), (900.0, 900.0, 900, 900)] {
            let (before, after) = s2idle_cycle(boot, mono, rtc, period);
            let mut f = fake(None, false);
            f.power = [on_battery()].into();
            run_s2idle(&before, &after, period, &mut f);
            assert_eq!(f.power_reads, 3);
            assert_eq!(f.switched_off.map(|p| p.minutes), Some(15));
            assert_eq!(f.alarms, [Some(period), None]);
            assert!(f.log.ends_with(&["save", "clear alarm", "switch off"]));
            assert!(!f.log.contains(&"screen and game on"));
        }
    }

    #[test]
    fn s2idle_alarm_on_usb_rearms_a_full_period_and_suspends_without_lighting_the_screen() {
        let (before, after) = s2idle_cycle(900.0, 900.0, 900, 900);
        let mut f = fake(None, false);
        f.power = [on_charger()].into();
        // Stop the sequence at the second suspend.
        f.script = [Ends::Fails].into();
        run_s2idle(&before, &after, 900, &mut f);
        assert_eq!(f.power_reads, 1);
        assert_eq!(f.origins, [SuspendOrigin::PowerKey, SuspendOrigin::Other]);
        assert_eq!(f.alarms, [Some(900), Some(900), None]);
        assert_eq!(f.switched_off, None);
        assert!(!f.log.contains(&"screen and game on"));
    }

    #[test]
    fn s2idle_early_wake_power_key_and_open_lid_restore_the_game() {
        for case in ["early", "power", "lid"] {
            let elapsed = if case == "early" { 60 } else { 900 };
            let (before, mut after) = s2idle_cycle(elapsed as f64, elapsed as f64, elapsed, 900);
            if case == "early" {
                after.rtc.wakealarm = before.rtc.wakealarm.clone();
            }
            let mut f = fake(None, false);
            f.key_at_resume = case == "power";
            f.lid = Some(true);
            f.lid_open_at_settle = case == "lid";
            f.power = [on_battery()].into();
            run_s2idle(&before, &after, 900, &mut f);
            assert_eq!(f.lid_opens, u64::from(case == "lid"));
            assert_eq!(f.switched_off, None, "{case}");
            assert_eq!(f.alarms, [Some(900), None], "{case}");
            assert!(f.log.contains(&"screen and game on"), "{case}");
            assert_eq!(f.log.last(), Some(&"done"));
        }
    }

    #[test]
    fn s2idle_alarm_cannot_override_a_clock_step_or_an_unconfirmed_save() {
        let (before, after) = s2idle_cycle(900.0, 900.0, 900, 900);
        for step in [-3600.0, 3600.0] {
            let mut f = fake(None, false);
            f.power = [on_battery()].into();
            f.clock_step = step;
            run_s2idle(&before, &after, 900, &mut f);
            assert_eq!(f.power_reads, 0);
            assert!(f.log.contains(&"screen and game on"));
            assert_eq!(f.switched_off, None);
        }
        let mut f = fake(None, false);
        f.power = [on_battery()].into();
        f.saves = [true, false].into();
        run_s2idle(&before, &after, 900, &mut f);
        assert_eq!(f.alarms, [Some(900), None]);
        assert_eq!(f.origins, [SuspendOrigin::PowerKey, SuspendOrigin::Other]);
        assert_eq!(f.switched_off, None);
        assert!(!f.log.contains(&"screen and game on"));
    }

    #[test]
    fn s2idle_needs_one_success_and_a_matching_expired_alarm_even_if_the_command_blocked() {
        for case in ["unchanged", "failed", "multiple", "no stats", "no RTC", "other RTC",
                     "no target", "wrong target", "still armed", "late", "short", "clock mismatch"] {
            let (mut before, mut after) = s2idle_cycle(900.0, 900.0, 900, 900);
            let mut target = before.rtc.armed_for(900);
            match case {
                "unchanged" => after.probe.stats = before.probe.stats,
                "failed" => after.probe.stats = Some((4, 1)),
                "multiple" => after.probe.stats = Some((5, 0)),
                "no stats" => { before.probe.stats = None; after.probe.stats = None; }
                "no RTC" => after.rtc.since_epoch = None,
                "other RTC" => after.rtc.name = "rtc0".into(),
                "no target" => target = None,
                "wrong target" => target = Some(88044),
                "still armed" => after.rtc.wakealarm = before.rtc.wakealarm.clone(),
                "late" => { after.boot += 6.0; after.rtc.since_epoch = Some(88051); }
                "short" => {
                    (before, after) = s2idle_cycle(0.1, 0.1, 1, 1);
                    target = before.rtc.armed_for(1);
                }
                "clock mismatch" => after.boot += 10.0,
                _ => unreachable!(),
            }
            for blocked in [None, Some(Duration::from_secs(900))] {
                let result = after.result(&before, target, true, blocked);
                if case == "failed" && blocked.is_some() {
                    assert_eq!(result, SuspendResult::Failed);
                } else {
                    assert_eq!(result, SuspendResult::Wake, "{case} {blocked:?}");
                }
            }
        }
    }

    #[test]
    fn hardening_input_while_waiting_for_the_previous_worker_restores_the_screen() {
        for case in ["edge", "level", "power", "ui"] {
            let (dir, mut s, file) = test_sleep("waiting-for-turn");
            let ran = dir.join("ran");
            s.sys.suspend_cmd = format!("touch {}; exit 1", ran.display());
            s.light(Ctx::default());
            let turn = s.suspend_turn.clone();
            let previous = turn.lock().unwrap();
            s.deep(Ctx::default(), SuspendOrigin::Lid);
            assert_eq!(s.state(), State::Deep);
            match case {
                "edge" => s.sys.signs.lock().unwrap().lid_opens += 1,
                "level" => s.sys.signs.lock().unwrap().lid = Some(false),
                "power" => s.sys.signs.lock().unwrap().presses += 1,
                _ => assert!(press(&mut s, Button::Power)),
            }
            drop(previous);
            let end = Instant::now() + crate::testutil::timeout(Duration::from_secs(5));
            while s.state() == State::Deep && Instant::now() < end {
                s.tick(Ctx::default());
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(!ran.exists(), "suspended after {case}");
            assert_eq!(s.state(), State::Awake, "{case}");
            s.screen_job.take().unwrap().join().unwrap();
            assert_eq!(level(&file), "120");
        }
    }

    #[test]
    fn hardening_opening_during_sync_cancels_the_command() {
        let mut f = fake(None, false);
        f.lid = Some(true);
        f.open_during_sync = true;
        let plan = crate::auto_off::Plan::new(f.clock, 15, MIN);
        run_sequence(&mut f, Some(plan), SuspendOrigin::Lid);
        assert!(f.origins.is_empty());
        assert_eq!(f.alarms, [Some(900), None]);
        assert!(f.log.contains(&"screen and game on"));
    }

    fn trail_lines(dir: &Path) -> Vec<String> {
        let text = std::fs::read_to_string(dir.join("logs/shutdown.log")).unwrap_or_default();
        text.lines().filter_map(|l| Some(l[l.find("sleep: ")?..].to_string())).collect()
    }

    /// A Pocket that dies on its way down (or never wakes) leaves the last step it reached as the last line.
    #[test]
    fn a_power_loss_on_the_way_into_sleep_leaves_the_last_step_reached() {
        let steps = ["sleep: requested", "sleep: saved ok", "sleep: synced", "sleep: suspending", "sleep: returned result=Slept"];
        for (dies_at, reached) in [("save", 1), ("sync", 2), ("before the command", 3), ("asleep", 4), ("wake", 4), ("never", 5)] {
            let dir = TestDir::new("sleep-trail");
            let mut f = fake(None, true);
            f.trail_dir = Some(dir.to_path_buf());
            f.dies_at = Some(dies_at);
            let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_sequence(&mut f, None, SuspendOrigin::PowerKey)));
            assert_eq!(ended.is_ok(), dies_at == "never", "{dies_at}");
            let lines = trail_lines(&dir);
            assert_eq!(lines.len(), reached, "{dies_at}: {lines:?}");
            assert!(lines.iter().zip(steps).all(|(l, s)| l.starts_with(s)), "{dies_at}: {lines:?}");
            assert!(lines[0].contains("origin=PowerKey"), "{lines:?}");
        }
        // The card can't take the game's state: said, and asleep all the same.
        let dir = TestDir::new("sleep-trail");
        let mut f = fake(None, true);
        f.trail_dir = Some(dir.to_path_buf());
        f.saves = [false].into();
        run_sequence(&mut f, None, SuspendOrigin::PowerKey);
        assert!(trail_lines(&dir)[1].starts_with("sleep: saved failed"), "{:?}", trail_lines(&dir));
        assert_eq!(f.origins, [SuspendOrigin::PowerKey]);
    }

    fn deep_sleep_over(s: &mut Sleep, ctx: Ctx) {
        let end = Instant::now() + crate::testutil::timeout(Duration::from_secs(15));
        while (s.state() == State::Deep || s.own_suspend.load(Ordering::SeqCst)) && Instant::now() < end {
            s.tick(ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
        if let Some(job) = s.screen_job.take() { job.join().unwrap(); }
    }

    #[test]
    fn the_trail_names_who_asked_what_ran_and_a_save_that_failed() {
        for (kind, saved) in [
            (None, "sleep: saved none (no game)"),
            (Some(GameKind::RetroArch), "sleep: saved none (this emulator"),
            // No process to ask: pocket-core can save for a sleep, and didn't.
            (Some(GameKind::PocketCore { auto_state: PathBuf::new() }), "sleep: saved failed"),
        ] {
            let (dir, mut s, _) = test_sleep("trail");
            s.sys.suspend_cmd = "exit 1".into();
            let running = match &kind {
                None => "running=none",
                Some(GameKind::RetroArch) => "running=gba/retroarch",
                _ => "running=gba/pocket-core",
            };
            s.game = kind.map(|kind| Game { system: "gba".into(), name: "Secret Name".into(), path: dir.join("g.gba"), kind, pgid: None });
            let ctx = Ctx { menu_open: true, ..Ctx::default() };
            s.light(ctx);
            s.deep(ctx, SuspendOrigin::PowerKey);
            deep_sleep_over(&mut s, ctx);
            let lines = trail_lines(&dir);
            let first = &lines[0];
            assert!(first.starts_with("sleep: requested origin=PowerKey") && first.contains("menu_open=true") && first.ends_with(running), "{lines:?}");
            assert!(lines[1].starts_with(saved), "{lines:?}");
            let kinds: Vec<&str> = lines[2..].iter().map(|l| l.split_whitespace().nth(1).unwrap()).collect();
            assert_eq!(kinds, ["synced", "suspending", "returned"], "{lines:?}");
            assert!(!lines.iter().any(|l| l.contains("Secret")), "no game's name: {lines:?}");
        }
    }

    /// Our screen bridge's socket, as `pocket-fb` answers it: each command goes into `events`. `mute`: it never answers.
    fn fake_bridge(dir: &Path, events: &Path, mute: bool) -> PathBuf {
        use std::io::{Read as _, Write as _};
        let socket = dir.join("bridge.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let events = events.to_path_buf();
        std::thread::spawn(move || {
            let mut held = Vec::new();
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut head = [0u8; 14];
                if stream.read_exact(&mut head).is_err() { continue; }
                let mut text = vec![0u8; u32::from_ne_bytes(head[6..10].try_into().unwrap()) as usize];
                if stream.read_exact(&mut text).is_err() { continue; }
                let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&events) else { return };
                writeln!(f, "{}", String::from_utf8_lossy(&text)).unwrap();
                if mute {
                    held.push(stream);
                    continue;
                }
                let reply = br#"[{"success":true}]"#;
                let mut answer = control::ipc::MAGIC.to_vec();
                answer.extend((reply.len() as u32).to_ne_bytes());
                answer.extend(control::ipc::RUN_COMMAND.to_ne_bytes());
                answer.extend(reply);
                let _ = stream.write_all(&answer);
            }
        });
        socket
    }

    /// BaseOS: the suspend script switches the panel off under the bridge, so the bridge is quiet before it starts. One that is
    /// stopped for taking too long gets its recovery, and only then the bridge draws and the Pocket counts as awake.
    #[test]
    fn a_stopped_suspend_is_recovered_before_the_bridge_draws_and_the_screen_is_awake() {
        let (dir, mut s, file) = test_sleep("stopped");
        let events = dir.join("events");
        s.sys.bridge = Some(fake_bridge(&dir, &events, false));
        // `systemctl` in it, as on the device: a command that took long is no sleep then.
        s.sys.suspend_cmd = format!("echo asleep >>{}; : systemctl; sleep 60", events.display());
        s.sys.suspend_limit = Duration::from_millis(500);
        s.sys.recover_cmd = Some(format!("echo recovered >>{}", events.display()));
        s.light(Ctx::default());
        s.deep(Ctx::default(), SuspendOrigin::PowerKey);
        deep_sleep_over(&mut s, Ctx::default());
        assert_eq!(std::fs::read_to_string(&events).unwrap().lines().collect::<Vec<_>>(), ["pocket_quiet on", "asleep", "recovered", "pocket_quiet off"]);
        assert_eq!((s.state(), level(&file).as_str()), (State::Awake, "120"));
        let lines = trail_lines(&dir);
        assert!(lines.iter().any(|l| l.starts_with("sleep: suspending") && l.ends_with("bridge=quiet")), "{lines:?}");
        assert!(lines.iter().any(|l| l.starts_with("sleep: stopped the suspend command")), "{lines:?}");
        // Killed by someone else (the kernel out of memory), or ended with any failure: the same. One that slept, and one whose
        // lid opened on the way down, brought everything back themselves.
        for (end, recovered) in [("kill -9 $$", true), ("exit 1", true), ("exit 0", false), ("exit 90", false)] {
            std::fs::remove_file(&events).unwrap();
            s.sys.suspend_cmd = format!("echo asleep >>{}; : systemctl; {end}", events.display());
            s.sys.suspend_limit = crate::testutil::timeout(Duration::from_secs(10));
            s.sys.suspend_timeout = Duration::ZERO;
            s.light(Ctx::default());
            s.deep(Ctx::default(), SuspendOrigin::PowerKey);
            deep_sleep_over(&mut s, Ctx::default());
            let want: &[&str] = if recovered { &["pocket_quiet on", "asleep", "recovered", "pocket_quiet off"] } else { &["pocket_quiet on", "asleep", "pocket_quiet off"] };
            assert_eq!(std::fs::read_to_string(&events).unwrap().lines().collect::<Vec<_>>(), want, "{end}");
        }
    }

    /// The lid opened again while the suspend script was on its way down: it said so, and the Pocket is awake at once instead of
    /// waiting 30 s for a suspend that never came.
    #[test]
    fn a_lid_reopened_on_the_way_down_is_a_wake_at_once() {
        let (_dir, mut s, file) = test_sleep("lid-reopened");
        s.sys.suspend_cmd = ": systemctl; exit 90".into();
        s.sys.recover_cmd = Some("true".into());
        // Longer than this test waits for the wake.
        s.sys.suspend_timeout = Duration::from_secs(3600);
        s.light(Ctx::default());
        s.deep(Ctx::default(), SuspendOrigin::Lid);
        deep_sleep_over(&mut s, Ctx::default());
        assert_eq!((s.state(), level(&file).as_str()), (State::Awake, "120"));
    }

    /// The screen bridge still drew when the panel went off under it: that froze the whole Pocket. Without its word no suspend.
    #[test]
    fn a_bridge_that_does_not_confirm_its_quiet_stops_the_suspend() {
        let (dir, mut s, _) = test_sleep("mute-bridge");
        let events = dir.join("events");
        s.sys.bridge = Some(fake_bridge(&dir, &events, true));
        s.sys.suspend_cmd = format!("echo asleep >>{}; exit 1", events.display());
        s.light(Ctx::default());
        s.deep(Ctx::default(), SuspendOrigin::PowerKey);
        deep_sleep_over(&mut s, Ctx::default());
        assert!(!s.own_suspend.load(Ordering::SeqCst), "the worker is through");
        assert_eq!(std::fs::read_to_string(&events).unwrap().lines().collect::<Vec<_>>(), ["pocket_quiet on", "pocket_quiet off"]);
        assert!(trail_lines(&dir).iter().any(|l| l.starts_with("sleep: not suspended, the screen bridge")), "{:?}", trail_lines(&dir));
        // One that ended (nothing listens on its socket) draws nothing: the Pocket sleeps.
        s.sys.bridge = Some(dir.join("no-bridge"));
        s.light(Ctx::default());
        s.deep(Ctx::default(), SuspendOrigin::PowerKey);
        deep_sleep_over(&mut s, Ctx::default());
        assert!(std::fs::read_to_string(&events).unwrap().ends_with("asleep\n"));
    }

    #[test]
    fn hardening_opening_during_a_failed_suspend_is_a_wake() {
        let mut f = fake(None, false);
        f.lid = Some(true);
        f.open_on_failure = true;
        let plan = crate::auto_off::Plan::new(f.clock, 15, MIN);
        run_sequence(&mut f, Some(plan), SuspendOrigin::Lid);
        assert_eq!(f.origins, [SuspendOrigin::Lid]);
        assert_eq!(f.alarms, [Some(900), None]);
        assert!(f.log.contains(&"screen and game on"));
        assert!(f.switched_off.is_none());
    }

    #[test]
    fn h700_suspend_protects_the_whole_session_on_every_board() {
        let power = TestDir::new("sleep-h700");
        let mem = power.join("mem_sleep");
        let pm = power.join("pm_async");
        for board in crate::device::H700_BOARDS {
            let model = crate::device::from_override(board.key).model;
            std::fs::write(&mem, "s2idle [deep]\n").unwrap();
            std::fs::write(&pm, "1\n").unwrap();
            {
                let _session = SuspendSession::for_model(model, &power, None).unwrap();
                assert_eq!(std::fs::read_to_string(&mem).unwrap(), "s2idle", "{}", board.key);
                assert_eq!(std::fs::read_to_string(&pm).unwrap(), "0", "{}", board.key);
            }
            assert_eq!(std::fs::read_to_string(&mem).unwrap(), "deep", "{}", board.key);
            assert_eq!(std::fs::read_to_string(&pm).unwrap(), "1", "{}", board.key);
        }
    }

    #[test]
    fn h700_suspend_leaves_other_devices_and_inherited_values_alone() {
        use crate::device::{Model, RK3326_BOARDS, RK3566_BOARDS};
        let power = TestDir::new("sleep-other");
        let mem = power.join("mem_sleep");
        let pm = power.join("pm_async");
        std::fs::write(&mem, "s2idle [deep]\n").unwrap();
        std::fs::write(&pm, "1\n").unwrap();
        let others = Model::FIXED.into_iter()
            .chain(RK3326_BOARDS.iter().map(Model::Rk3326))
            .chain(RK3566_BOARDS.iter().map(Model::Rk3566))
            .chain(crate::devices::DARKOS_BOARDS.iter().map(Model::H700));
        #[cfg(feature = "brick")]
        let others = others.chain(crate::brick_profile::Board::ALL.into_iter().map(Model::Brick));
        for model in others.map(Some).chain([None]) {
            let _session = SuspendSession::for_model(model, &power, None);
            assert_eq!(std::fs::read_to_string(&mem).unwrap(), "s2idle [deep]\n", "{model:?}");
            assert_eq!(std::fs::read_to_string(&pm).unwrap(), "1\n", "{model:?}");
        }
        let model = crate::device::from_override("rg35xx-sp").model;
        for (mode, during, after) in [("inherit", "1\n", "1\n"), ("deep", "0", "1")] {
            let guard = SuspendSession::for_model(model, &power, Some(mode)).unwrap();
            assert_eq!(std::fs::read_to_string(&mem).unwrap(), "s2idle [deep]\n");
            assert_eq!(std::fs::read_to_string(&pm).unwrap(), during);
            drop(guard);
            assert_eq!(std::fs::read_to_string(&mem).unwrap(), "s2idle [deep]\n");
            assert_eq!(std::fs::read_to_string(&pm).unwrap(), after);
        }
    }

    #[test]
    fn baseos_h700_preserves_deep_sleep_without_forcing_s2idle() {
        let power = TestDir::new("sleep-baseos");
        let mem = power.join("mem_sleep");
        let pm = power.join("pm_async");
        std::fs::write(&mem, "s2idle [deep]\n").unwrap();
        std::fs::write(&pm, "1\n").unwrap();
        for key in ["rg35xx-plus", "rg40xx-v", "rg28xx"] {
            let model = crate::device::from_override(key).model;
            for mode in [None, Some("inherit")] {
                let guard = SuspendSession::for_model_on(model, &power, mode, true).unwrap();
                assert_eq!(std::fs::read_to_string(&mem).unwrap(), "s2idle [deep]\n", "{key} {mode:?} must keep mem deep sleep");
                assert_eq!(std::fs::read_to_string(&pm).unwrap(), "1\n", "{key} {mode:?} must keep pm_async");
                drop(guard);
            }
            // ROCKNIX (baseos=false) still switches to s2idle when no mode override is set.
            let guard = SuspendSession::for_model_on(model, &power, None, false).unwrap();
            assert_eq!(std::fs::read_to_string(&mem).unwrap(), "s2idle", "{key} ROCKNIX still forces s2idle");
            drop(guard);
            assert_eq!(std::fs::read_to_string(&mem).unwrap(), "deep");
            std::fs::write(&mem, "s2idle [deep]\n").unwrap();
            std::fs::write(&pm, "1\n").unwrap();
        }
    }

    #[test]
    fn h700_suspend_handles_each_control_independently_and_skips_redundant_writes() {
        let power = TestDir::new("sleep-options");
        let mem = power.join("mem_sleep");
        let pm = power.join("pm_async");
        let model = crate::device::from_override("rg35xx-plus").model;
        drop(SuspendSession::for_model(model, &power, None).unwrap());
        assert!(!mem.exists() && !pm.exists());
        std::fs::write(&mem, "s2idle [shallow] deep\n").unwrap();
        let guard = SuspendSession::for_model(model, &power, None).unwrap();
        assert_eq!(std::fs::read_to_string(&mem).unwrap(), "s2idle");
        drop(guard);
        assert_eq!(std::fs::read_to_string(&mem).unwrap(), "shallow");
        assert!(!pm.exists());
        for modes in ["[s2idle] deep\n", "[deep]\n", "s2idle deep", "[shallow] [deep] s2idle"] {
            std::fs::write(&mem, modes).unwrap();
            std::fs::write(&pm, "0\n").unwrap();
            let guard = SuspendSession::for_model(model, &power, None).unwrap();
            assert_eq!(std::fs::read_to_string(&mem).unwrap(), modes);
            assert_eq!(std::fs::read_to_string(&pm).unwrap(), "0\n");
            drop(guard);
            assert_eq!(std::fs::read_to_string(&mem).unwrap(), modes);
            assert_eq!(std::fs::read_to_string(&pm).unwrap(), "0\n");
        }
        std::fs::remove_file(&mem).unwrap();
        std::fs::write(&pm, "1\n").unwrap();
        let guard = SuspendSession::for_model(model, &power, None).unwrap();
        assert_eq!(std::fs::read_to_string(&pm).unwrap(), "0");
        drop(guard);
        assert!(!mem.exists());
        assert_eq!(std::fs::read_to_string(&pm).unwrap(), "1");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn h700_suspend_an_unwritable_control_does_not_block_the_other() {
        use std::os::fd::FromRawFd;
        use std::os::unix::fs::symlink;
        let power = TestDir::new("sleep-sealed");
        let model = crate::device::from_override("rg35xx-plus").model;
        for (locked, value, other, old, target, restored) in [
            ("mem_sleep", "s2idle [deep]", "pm_async", "1\n", "0", "1"),
            ("pm_async", "1\n", "mem_sleep", "s2idle [deep]", "s2idle", "deep"),
        ] {
            // A sealed file rejects writes even when tests run as root.
            // SAFETY: the name is terminated and the new descriptor belongs to this test.
            let fd = unsafe { libc::memfd_create(c"sleep".as_ptr(), libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING) };
            assert!(fd >= 0);
            // SAFETY: the descriptor is valid and ownership passes to the File exactly once.
            let _file = unsafe { std::fs::File::from_raw_fd(fd) };
            let path = power.join(locked);
            symlink(format!("/proc/self/fd/{fd}"), &path).unwrap();
            std::fs::write(&path, value).unwrap();
            // SAFETY: fd is still open and F_ADD_SEALS takes an integer mask.
            assert_eq!(unsafe { libc::fcntl(fd, libc::F_ADD_SEALS, libc::F_SEAL_WRITE | libc::F_SEAL_SHRINK) }, 0);
            let writable = power.join(other);
            std::fs::write(&writable, old).unwrap();
            let guard = SuspendSession::for_model(model, &power, None).unwrap();
            assert_eq!(std::fs::read_to_string(&writable).unwrap(), target);
            drop(guard);
            assert_eq!(std::fs::read_to_string(&writable).unwrap(), restored);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), value);
            std::fs::remove_file(path).unwrap();
            std::fs::remove_file(writable).unwrap();
        }
    }

    #[test]
    fn h700_suspend_stays_safe_after_a_request_times_out() {
        let (dir, mut s, _) = test_sleep("late-suspend");
        let mem = dir.join("mem_sleep");
        let pm = dir.join("pm_async");
        std::fs::write(&mem, "s2idle [deep]").unwrap();
        std::fs::write(&pm, "1").unwrap();
        let model = crate::device::from_override("rg35xx-plus").model;
        let session = SuspendSession::for_model(model, &dir, None).unwrap();
        session.attach(&mut s);
        // sysfs shows the selected mode in brackets on the next read.
        assert_eq!(std::fs::read_to_string(&mem).unwrap(), "s2idle");
        std::fs::write(&mem, "[s2idle] deep").unwrap();
        s.sys.suspend_cmd = format!("touch {}", dir.join("requested").display());
        s.sys.suspend_timeout = Duration::ZERO;
        s.config.off_after = None;
        s.light(Ctx::default());
        s.deep(Ctx::default(), SuspendOrigin::Other);
        wake_up(&mut s, Ctx::default());
        assert!(dir.join("requested").exists());
        assert_eq!(std::fs::read_to_string(&mem).unwrap(), "[s2idle] deep");
        assert_eq!(std::fs::read_to_string(&pm).unwrap(), "0");
        drop(session);
        assert_eq!(std::fs::read_to_string(&mem).unwrap(), "deep");
        assert_eq!(std::fs::read_to_string(&pm).unwrap(), "1");
    }

    #[test]
    fn hardening_the_command_can_read_its_own_handoff_in_the_report() {
        let (dir, mut s, _) = test_sleep("handoff");
        let copy = dir.join("at-command");
        let log = dir.join("logs/shutdown.log");
        let mem = dir.join("mem_sleep");
        let pm = dir.join("pm_async");
        std::fs::write(&mem, "s2idle [deep]").unwrap();
        std::fs::write(&pm, "1").unwrap();
        let model = crate::device::from_override("rg35xx-sp").model;
        let session = SuspendSession::for_model(model, &dir, None).unwrap();
        session.attach(&mut s);
        // A hook reset both controls. Reapply them without losing the initial mode.
        std::fs::write(&mem, "s2idle [shallow] deep").unwrap();
        std::fs::write(&pm, "1").unwrap();
        s.sys.suspend_cmd = format!("cp {} {}; cp {} {}; cp {} {}; exit 1",
            log.display(), copy.display(), mem.display(), dir.join("mode").display(), pm.display(), dir.join("async").display());
        s.config.off_after = None;
        s.sys.signs.lock().unwrap().lid = Some(true);
        std::fs::write(dir.join("since_epoch"), "87145").unwrap();
        std::fs::write(s.rtc.path(), "87153").unwrap();
        s.light(Ctx::default());
        s.deep(Ctx::default(), SuspendOrigin::Lid);
        let end = Instant::now() + crate::testutil::timeout(Duration::from_secs(5));
        while s.own_suspend.load(Ordering::SeqCst) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(std::fs::read_to_string(dir.join("mode")).unwrap(), "s2idle");
        assert_eq!(std::fs::read_to_string(dir.join("async")).unwrap(), "0");
        assert_eq!(std::fs::read_to_string(&mem).unwrap(), "s2idle");
        assert_eq!(std::fs::read_to_string(&pm).unwrap(), "0");
        let line = std::fs::read_to_string(copy).expect("handoff on disk before the command");
        assert!(line.contains("mem_sleep=shallow->s2idle pm_async=1->0"), "{line}");
        for field in ["seq=1.1", "origin=Lid", "lid_closed=Some(true)", "inhibitor=none", "boottime=",
            "monotonic=", "success=", "fail=", "since_epoch=Some(87145)", "wakealarm=87153"] {
            assert!(line.contains(field), "missing {field} in {line}");
        }
        // The worker has returned, but the UI has yet to consume its failure.
        s.force_power_key = true;
        s.on_pad(&lid(false), Ctx::default());
        wake_up(&mut s, Ctx::default());
        s.screen_job.take().unwrap().join().unwrap();
        drop(session);
        assert_eq!(std::fs::read_to_string(&mem).unwrap(), "deep");
        assert_eq!(std::fs::read_to_string(&pm).unwrap(), "1");
    }

    #[test]
    fn a_suspend_is_seen_by_the_kernels_counters_short_ones_too() {
        let p = |ok, fail, asleep| SuspendProbe { stats: Some((ok, fail)), asleep };
        let bare = |asleep| SuspendProbe { stats: None, asleep };
        let ms = |n| Some(Duration::from_millis(n));
        assert_eq!(suspend_outcome(p(3, 0, 10.0), p(3, 0, 10.0), ms(100)), None, "not yet");
        assert_eq!(suspend_outcome(p(3, 0, 10.0), p(4, 0, 10.3), ms(900)), Some(true), "under a second asleep (power pressed at once)");
        assert_eq!(suspend_outcome(p(3, 0, 10.0), p(3, 1, 10.0), ms(500)), Some(false), "the kernel says it failed: no 30 s wait");
        assert_eq!(suspend_outcome(p(3, 0, 10.0), p(3, 0, 40.0), ms(500)), Some(true), "the clock says so too");
        assert_eq!(suspend_outcome(bare(10.0), bare(40.0), ms(500)), Some(true), "no counters (virtual device): the clock");
        assert_eq!(suspend_outcome(bare(10.0), bare(10.5), ms(500)), None);
        assert_eq!(suspend_outcome(bare(0.0), bare(0.0), Some(Duration::from_secs(4))), Some(true), "a test command that blocks");
    }

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_the_wake_timeline_says_where_the_time_went() {
        assert_eq!(
            wake_timeline(1_000_000, 900_000, 1_004_000, Some(1_001_000), Some(1_800_000), Some(1_150_000)),
            "sleep: wake timeline, ms after the system was back: power key seen by the kernel -100 ms, screen on +4 ms, game on +1 ms, \
             ROCKNIX's wake hooks done +800 ms, volume set +150 ms"
        );
        // A power key pressed long before (not what woke it) and the screen-on of an earlier wake are left out.
        assert_eq!(wake_timeline(100_000_000, 1_000, 50, None, None, None), "sleep: wake timeline, ms after the system was back: nothing recorded");
    }

    /// A test's scratch folder that waits for the deep sleep's thread before it goes: the thread is still writing the
    /// RTC alarm when a test has seen `State::Deep`, and would make the folder again.
    struct SleepDir(crate::testutil::TestDir, Arc<AtomicBool>);

    impl std::ops::Deref for SleepDir {
        type Target = Path;
        fn deref(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for SleepDir {
        fn drop(&mut self) {
            let end = Instant::now() + crate::testutil::timeout(Duration::from_secs(3));
            while self.1.load(Ordering::SeqCst) && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    #[cfg(feature = "brick")]
    #[test]
    fn blanking_does_not_interrupt_a_still_running_native_pcm() {
        use std::cell::Cell;
        let pcm_running = Cell::new(true);
        let xruns = Cell::new(0);
        let brightness = Cell::new(3);
        let saved = pause_and_blank(|| pcm_running.set(false), || {
            // The real LCD transition exhausted the native PCM before its
            // sleep command arrived. Model that externally visible glitch.
            if pcm_running.get() { xruns.set(xruns.get() + 1); }
            brightness.set(0);
            Some(3)
        });
        assert_eq!(xruns.get(), 0, "turning the display off interrupted game sound");
        assert_eq!((brightness.get(), saved), (0, Some(3)));
    }

    #[cfg(feature = "brick")]
    #[test]
    fn a_hung_core_cannot_keep_the_screen_lit() {
        use std::cell::Cell;
        let brightness = Cell::new(3);
        let start = Instant::now();
        let saved = pause_and_blank(|| pause_core_for_screen_off(Some(9_731_905), || true), || {
            brightness.set(0);
            Some(3)
        });
        assert_eq!((brightness.get(), saved), (0, Some(3)), "screen must go dark even without a core acknowledgement");
        assert!(start.elapsed() < crate::testutil::timeout(Duration::from_secs(2)), "missing acknowledgement hung screen-off");
    }

    /// The scratch folder comes first: a `let (dir, sleep, ..)` drops the `Sleep` before the folder goes.
    fn test_sleep(name: &str) -> (SleepDir, Sleep, PathBuf) {
        let dir = TestDir::new(&format!("sleep-{name}"));
        std::fs::create_dir_all(dir.join("backlight")).unwrap();
        let level = dir.join("backlight/brightness");
        std::fs::write(&level, "120").unwrap();
        let mut sys = System::new(Some(dir.join("backlight")), "false".into(), false);
        sys.dark_file = dir.join("dark-note");
        // Never the real thing from a test: a power off is a line in a file.
        sys.poweroff_cmd = format!("echo off >> {}", dir.join("powered-off").display());
        // pocket-core's exit receipt of this test's games (`exit_receipt`), never the shared one in /tmp.
        sys.receipt = dir.join("pocket-core.exit");
        sys.core_pipe = dir.join("pocket-core.cmd");
        sys.autosave_receipt = dir.join("pocket-core.autosaved");
        let mut sleep = Sleep::build(dir.to_path_buf(), sys, Arc::new(|| {}), InhibitorSlot::Have(None));
        sleep.rtc = crate::auto_off::Rtc::at(dir.join("wakealarm"));
        let dir = SleepDir(dir, sleep.own_suspend.clone());
        (dir, sleep, level)
    }

    /// The UI paints nothing while the screen is dark, on every device: from the moment light sleep darkens it until a wake,
    /// a game playing on behind it or not. A power off asked for lights it again for "Saving…"; one after sleeping stays
    /// dark.
    #[test]
    fn nothing_is_seen_from_the_dark_until_a_wake_or_a_power_off_s_words() {
        let (_dir, mut s, file) = test_sleep("unseen");
        assert!(!s.unseen(), "awake");
        s.light(Ctx::default());
        assert!(s.unseen() && level(&file) == "0", "light sleep: the backlight alone is off");
        assert!(s.wake_from_light("test"));
        assert!(!s.unseen() && s.take_woke(), "awake again, and a frame is due");
        s.game_started(some_game());
        s.screen_off_now(Ctx::default());
        assert!(s.dark_game() && s.unseen(), "the game goes on in the dark");
        s.game_ended();
        s.state = State::Deep;
        assert!(s.unseen(), "suspending, or back and not lit yet");

        let (dir, mut s, _) = test_sleep("unseen-off");
        s.light(Ctx::default());
        s.shut_down(PowerAction::PowerOff);
        assert!(powered_off(&dir));
        assert!(s.overlay().is_some() && !s.unseen(), "its words are on the screen");

        let (dir, mut s, _) = test_sleep("unseen-slept");
        this_boot_started(&dir);
        s.light(Ctx::default());
        s.state = State::Deep;
        s.tx.send(Msg::SwitchOff { seq: s.deep_seq, minutes: 180, watch: NOBODY }).unwrap();
        s.tick(Ctx::default());
        assert!(powered_off(&dir));
        assert!(s.state() == State::PoweringOff && s.unseen(), "nobody asked: dark to the end");
    }

    /// Waits (up to 5 s) for the power-off thread to run the command: the note has its line. The shell's `>>` makes the
    /// file before it writes, so the file being there is not the command having run (a gate read it empty once).
    fn powered_off(dir: &Path) -> bool {
        let end = Instant::now() + crate::testutil::timeout(Duration::from_secs(5));
        while Instant::now() < end {
            if std::fs::read_to_string(dir.join("powered-off")).is_ok_and(|s| !s.trim().is_empty()) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    #[test]
    fn switching_off_after_sleeping_keeps_the_screen_dark_and_leaves_a_note() {
        let (dir, mut s, file) = test_sleep("switch-off");
        this_boot_started(&dir);
        s.light(Ctx::default());
        s.state = State::Deep;
        s.deep_seq = 4;
        // An older deep sleep's news is not this one's.
        s.tx.send(Msg::SwitchOff { seq: 3, minutes: 180, watch: NOBODY }).unwrap();
        s.tick(Ctx::default());
        assert_eq!(s.state(), State::Deep);
        s.tx.send(Msg::SwitchOff { seq: 4, minutes: 180, watch: NOBODY }).unwrap();
        s.tick(Ctx::default());
        assert_eq!(s.state(), State::PoweringOff);
        assert!(powered_off(&dir));
        assert!(shutdown_log_with(&dir, "ended: exit 0").contains("RTC alarm disarm"), "the auto-off switch-off disarms like the others");
        assert_eq!(level(&file), "0", "the screen never came on");
        assert!(s.screen_job.is_none() && s.overlay().is_none());
        // RG353M on dArkOS 0.5.0 (reukiodo): switched off by this rule, every next start said the device had shut down
        // unexpectedly. No logger runs there to mark the boot's end; the switch-off itself must.
        assert_eq!(next_start_notice(&dir), None, "a switch-off after sleeping is a clean shutdown");
        // The next start: the screen at its level again, and the line to say once.
        let note = crate::auto_off::take_note(&dir).unwrap();
        assert_eq!(note, crate::auto_off::Note { minutes: 180, hours: 0, brightness: Some(120) });
    }

    /// The switch-off after sleeping saves and quits the game before its command, and that takes its moment: the power
    /// key pressed or a clamshell opened meanwhile (after the deep sleep's last look) is someone there. No power off in
    /// their hands: awake, no note for a next start, no alarm left armed, the gate open for the next sleep's alarm.
    #[test]
    fn someone_who_comes_during_the_switch_off_after_sleeping_finds_it_on() {
        let lid_closed_at_sleep = Watch { lid_was_closed: true, ..NOBODY };
        for (name, watch, now) in [
            ("key", NOBODY, TestSigns { presses: 1, ..TestSigns::default() }),
            ("lid", lid_closed_at_sleep, TestSigns { lid: Some(false), ..TestSigns::default() }),
            ("lid-seen", lid_closed_at_sleep, TestSigns { lid_opens: 1, lid: Some(false), ..TestSigns::default() }),
        ] {
            let (dir, mut s, file) = test_sleep(&format!("switch-off-woken-{name}"));
            this_boot_started(&dir);
            std::fs::write(dir.join("wakealarm"), "1793051031").unwrap();
            s.light(Ctx::default());
            s.state = State::Deep;
            s.deep_seq = 4;
            *s.sys.signs.lock().unwrap() = now;
            s.tx.send(Msg::SwitchOff { seq: 4, minutes: 180, watch }).unwrap();
            s.tick(Ctx::default());
            assert_eq!(s.state(), State::PoweringOff, "{name}");
            let end = Instant::now() + crate::testutil::timeout(Duration::from_secs(5));
            while s.state() == State::PoweringOff && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(20));
                s.tick(Ctx::default());
            }
            assert_eq!(s.state(), State::Awake, "{name}: awake");
            assert!(shutdown_log_with(&dir, "not switched off").contains("not switched off"), "{name}");
            assert!(!std::fs::read_to_string(dir.join("powered-off")).is_ok_and(|t| !t.trim().is_empty()), "{name}: no power off");
            assert_eq!(crate::auto_off::take_note(&dir), None, "{name}: no note for a start that never followed");
            assert_eq!(std::fs::read_to_string(dir.join("wakealarm")).unwrap().trim(), "0", "{name}: no alarm left armed");
            assert!(!s.rtc.shut(), "{name}: the next sleep may arm its alarm again");
            let end = Instant::now() + crate::testutil::timeout(Duration::from_secs(5));
            while level(&file) != "120" && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert_eq!(level(&file), "120", "{name}: the screen on again");
        }
    }

    /// The shutdown log once it says `what` (the thread writes the end after the command), up to 5 s.
    fn shutdown_log_with(dir: &Path, what: &str) -> String {
        let end = Instant::now() + crate::testutil::timeout(Duration::from_secs(5));
        loop {
            let text = std::fs::read_to_string(dir.join("logs/shutdown.log")).unwrap_or_default();
            if text.contains(what) || Instant::now() >= end {
                return text;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The boot a test's power off ends, as `logs::begin_boot` records it at a start. No logger runs in a test, as none
    /// runs on dArkOS or the Brick: only pocket-ui's own mark can say the boot ended on purpose.
    fn this_boot_started(dir: &Path) {
        assert_eq!(crate::logs::begin_boot(dir, "boot-before", 1_791_900_000), None);
    }

    /// What the next boot's start says about this one: the crash notice, if any (`main`: `begin_boot_now`, `take_marker`).
    fn next_start_notice(dir: &Path) -> Option<String> {
        crate::logs::begin_boot(dir, "boot-after", 1_791_990_000);
        crate::crash::take_marker(dir)
    }

    #[test]
    fn power_off_and_restart_disarm_an_armed_alarm_before_their_command() {
        for (action, name) in [(PowerAction::PowerOff, "off"), (PowerAction::Reboot, "reboot"), (PowerAction::RebootBootloader, "bootloader")] {
            let (dir, mut s, _file) = test_sleep(&format!("disarm-{name}"));
            let alarm = dir.join("wakealarm");
            // An alarm armed (or long past) when the power menu is used; the command copies what it finds.
            std::fs::write(&alarm, "1793051031").unwrap();
            let record = format!("cat {} > {}; echo ran >> {}", alarm.display(), dir.join("seen").display(), dir.join("powered-off").display());
            s.sys.poweroff_cmd = record.clone();
            s.sys.reboot_cmd = record.clone();
            s.sys.bootloader_cmd = record;
            this_boot_started(&dir);
            s.shut_down(action);
            assert!(powered_off(&dir), "{name}");
            assert_eq!(std::fs::read_to_string(dir.join("seen")).unwrap(), "0", "{name}: the alarm was disarmed before the command");
            let log = shutdown_log_with(&dir, "ended: exit 0");
            for want in [format!("{action:?} asked"), "RTC alarm disarm verified (before=1793051031".into(), "running `".into(), "ended: exit 0".into()] {
                assert!(log.contains(&want), "{name}: {want} in\n{log}");
            }
            assert!(s.rtc.shut(), "{name}: nothing arms it again");
            assert_eq!(next_start_notice(&dir), None, "{name}: the power menu's power off and restart are clean");
        }
    }

    #[test]
    fn a_power_off_from_the_shelf_waits_for_what_the_card_writer_still_has() {
        // RG353M on dArkOS (reukiodo): switched off from the shelf while box art and descriptions came in. A list handed
        // to the card writer just before must be on the card when the command runs, not lost with the power.
        let (dir, mut s, _file) = test_sleep("settle");
        let list = dir.join("recent.json");
        crate::fsutil::slow_write_of(&list, Duration::from_millis(1500));
        crate::fsutil::write_json_soon(&list, &["Tetris"]);
        s.sys.poweroff_cmd = format!("if test -s {}; then echo there; else echo missing; fi >> {}", list.display(), dir.join("powered-off").display());
        this_boot_started(&dir);
        s.shut_down(PowerAction::PowerOff);
        assert!(powered_off(&dir));
        assert_eq!(std::fs::read_to_string(dir.join("powered-off")).unwrap().trim(), "there", "the write waiting for the card landed first");
        assert_eq!(next_start_notice(&dir), None);
    }

    #[test]
    fn the_gate_is_shut_when_the_power_off_begins_not_when_the_game_has_quit() {
        let (dir, mut s, _file) = test_sleep("gate-early");
        let (entered, waiting) = channel();
        let (release, resume) = channel();
        let resume = Mutex::new(resume);
        // Hold the worker at its visible notice, before it can disarm or run the command. No timed shell sleep.
        s.notify = Arc::new(move || {
            entered.send(()).unwrap();
            resume.lock().unwrap().recv_timeout(crate::testutil::timeout(Duration::from_secs(5))).unwrap();
        });
        s.shut_down(PowerAction::PowerOff);
        waiting.recv_timeout(crate::testutil::timeout(Duration::from_secs(5))).unwrap();
        assert!(s.rtc.shut(), "shut before the worker can disarm");
        assert!(!s.rtc.set(Some(30)));
        release.send(()).unwrap();
        assert!(shutdown_log_with(&dir, "ended: exit 0").contains("ended: exit 0"));
    }

    #[test]
    fn restart_pocket_ui_leaves_the_alarm_alone_because_the_system_stays_up() {
        let (dir, mut s, _file) = test_sleep("disarm-ui");
        std::fs::write(dir.join("wakealarm"), "1793051031").unwrap();
        s.shut_down(PowerAction::RestartUi);
        // Wait for the worker's completion message, then feed it through the ordinary tick handler.
        let message = s.rx.recv_timeout(crate::testutil::timeout(Duration::from_secs(5))).unwrap();
        assert!(matches!(message, Msg::Restart));
        s.tx.send(message).unwrap();
        s.tick(Ctx::default());
        assert!(s.take_restart(), "the worker completed without a system command");
        assert_eq!(std::fs::read_to_string(dir.join("wakealarm")).unwrap(), "1793051031");
        assert!(!s.rtc.shut());
    }

    #[test]
    fn an_alarm_that_cannot_be_cleared_is_logged_and_the_power_off_goes_on() {
        let (dir, mut s, _file) = test_sleep("disarm-fails");
        // Every write to the alarm file fails.
        std::fs::create_dir(dir.join("wakealarm")).unwrap();
        s.shut_down(PowerAction::PowerOff);
        assert!(powered_off(&dir), "the power off is never blocked");
        let log = shutdown_log_with(&dir, "ended: exit 0");
        assert!(log.contains("RTC alarm disarm NOT verified") && log.contains("write=failed"), "{log}");
        assert!(log.contains("ended: exit 0"), "{log}");
    }

    #[test]
    fn a_failed_power_off_lets_alarms_be_set_again() {
        let (dir, mut s, _file) = test_sleep("disarm-fail-reopen");
        s.sys.poweroff_cmd = "false".into();
        std::fs::write(dir.join("wakealarm"), "1793051031").unwrap();
        s.shut_down(PowerAction::PowerOff);
        // Completion, rather than three seconds of wall time, drives the test's notice deadline.
        let message = s.rx.recv_timeout(crate::testutil::timeout(Duration::from_secs(5))).unwrap();
        assert!(matches!(message, Msg::PowerOffFailed));
        s.tx.send(message).unwrap();
        s.tick(Ctx::default());
        assert_eq!(s.state(), State::Awake);
        let log = shutdown_log_with(&dir, "ended: exit 1");
        assert!(log.contains("RTC alarm disarm verified") && log.contains("ended: exit 1"), "{log}");
        assert!(!s.rtc.shut());
        assert!(s.rtc.set(Some(30)), "the next sleep can arm its alarm");
    }

    /// Powering off (and restarting) closes Report a problem's download on the phone at once, on both power-off paths.
    #[test]
    fn powering_off_closes_the_report_download() {
        for action in [PowerAction::PowerOff, PowerAction::RestartUi] {
            let (dir, mut s, _file) = test_sleep("report-share-off");
            this_boot_started(&dir);
            let before = crate::report_share::sleeping_calls();
            s.shut_down(action);
            assert!(crate::report_share::sleeping_calls() > before, "{action:?}");
        }
    }

    /// Going dark (light sleep, the power key's sleep) closes "Send from your phone" and the report's download first.
    #[test]
    fn going_dark_closes_the_phone_page() {
        let (_dir, mut s, _file) = test_sleep("phone-page");
        let (before, report) = (crate::phone_upload::sleeping_calls(), crate::report_share::sleeping_calls());
        s.light(Ctx::default());
        assert!(crate::phone_upload::sleeping_calls() > before, "light sleep");
        assert!(crate::report_share::sleeping_calls() > report, "light sleep closes the report's download too");
        let (_dir, mut s, _file) = test_sleep("phone-page-2");
        let (before, report) = (crate::phone_upload::sleeping_calls(), crate::report_share::sleeping_calls());
        s.sleep_now(Ctx::default());
        assert!(crate::phone_upload::sleeping_calls() > before, "the power key");
        assert!(crate::report_share::sleeping_calls() > report, "the power key closes the report's download too");
    }

    #[cfg(not(feature = "brick"))]
    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_a_switch_off_that_fails_stays_dark_in_light_sleep() {
        let (dir, mut s, file) = test_sleep("switch-off-fails");
        this_boot_started(&dir);
        s.sys.poweroff_cmd = "false".into();
        s.light(Ctx::default());
        s.auto_off = Some(crate::auto_off::Plan::new(0.0, 180, MIN));
        s.state = State::Deep;
        s.deep_seq = 1;
        s.tx.send(Msg::SwitchOff { seq: 1, minutes: 180, watch: NOBODY }).unwrap();
        s.tick(Ctx::default());
        let end = Instant::now() + crate::testutil::timeout(Duration::from_secs(5));
        while s.state() != State::Light && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
            s.tick(Ctx::default());
        }
        assert_eq!((s.state(), level(&file).as_str()), (State::Light, "0"));
        assert_eq!(s.auto_off, None, "no second try in this dark spell");
        assert_eq!(crate::auto_off::take_note(&dir), None, "no note for a start that didn't follow a switch-off");
        assert!(next_start_notice(&dir).is_some(), "still on after a failed switch-off: a power cut later is unexpected again");
    }

    #[cfg(feature = "brick")]
    #[test]
    fn a_switch_off_that_fails_stays_dark_in_light_sleep() {
        let (dir, mut s, file) = test_sleep("switch-off-fails");
        this_boot_started(&dir);
        s.sys.poweroff_cmd = "false".into();
        s.light(Ctx::default());
        s.auto_off = Some(crate::auto_off::Plan::new(0.0, 180, MIN));
        s.state = State::Deep;
        s.deep_seq = 1;
        s.tx.send(Msg::SwitchOff { seq: 1, minutes: 180, watch: NOBODY }).unwrap();
        s.tick(Ctx::default());
        let end = Instant::now() + crate::testutil::timeout(Duration::from_secs(5));
        while s.state() != State::Light && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
            s.tick(Ctx::default());
        }
        assert_eq!((s.state(), level(&file).as_str()), (State::Light, "0"));
        assert_eq!(s.auto_off, None, "no second try in this dark spell");
        assert_eq!(crate::auto_off::take_note(&dir), None, "no note for a start that didn't follow a switch-off");
        assert!(next_start_notice(&dir).is_some(), "still on after a failed switch-off: a power cut later is unexpected again");
    }

    #[cfg(not(feature = "brick"))]
    #[test]
    fn a_switch_off_from_the_dark_turns_the_output_on_so_the_game_can_save() {
        // Odin 2 Mini 05.11.2026: with the output off pocket-core never took its `autosave`; the game would have been lost.
        assert!(output_on_first(true, false, true), "SM8550 light sleep: the output on before the save");
        assert!(output_on_first(true, true, false), "a game playing behind the dark screen");
        assert!(!output_on_first(false, false, true), "the output was never off (backlight-only devices)");
        assert!(!output_on_first(true, false, false), "a power off with the screen on");
    }

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_dark_and_due_on_battery_it_never_switches_off_a_game_it_could_not_save() {
        // The SM8550's (and failed suspends') light-sleep path: RetroArch can't confirm a state, so the game stays
        // open behind the dark screen instead of being quit by a power off.
        let (dir, mut s, file) = test_sleep("unsaved-off");
        s.game_started(Game::new("gba", "Advance Wars", Path::new("/storage/roms/gba/aw.gba"), "retroarch", None));
        s.light(Ctx::default());
        s.auto_off = Some(crate::auto_off::Plan::new(crate::auto_off::clock() - 4.0 * HOUR, 180, MIN));
        let battery = dir.join("battery");
        std::fs::create_dir_all(&battery).unwrap();
        std::fs::write(battery.join("capacity"), "60").unwrap();
        std::fs::write(battery.join("status"), "Discharging").unwrap();
        s.battery_dir = battery;
        s.tick(Ctx::default());
        let end = Instant::now() + crate::testutil::timeout(Duration::from_secs(5));
        while s.state() != State::Light && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
            s.tick(Ctx::default());
        }
        assert_eq!((s.state(), level(&file).as_str()), (State::Light, "0"), "still dark, still on");
        assert!(!powered_off(&dir), "no power off");
        assert!(shutdown_log_with(&dir, "no confirmed save").contains("not switched off"));
        assert_eq!(crate::auto_off::take_note(&dir), None);
        assert!(s.game.is_some(), "the game is still open");
    }

    #[test]
    fn sm8550_never_suspends_or_sets_an_alarm_and_can_switch_off_in_the_dark() {
        let (dir, mut s, file) = test_sleep("sm8550");
        s.screen_only = true;
        let forbidden = dir.join("suspended");
        s.sys.suspend_cmd = format!("touch {}", forbidden.display());
        s.set_config(Config { screen_off: Some(30), off_after: Some(60), ..Config::default() });
        assert_eq!(s.config.short_press, ShortPress::ScreenOff);
        assert_eq!(s.config.sleep_after, None);
        s.timers.last_input = Instant::now() - Duration::from_secs(60);
        assert!(s.tick(Ctx::default()).is_some(), "idle screen-off schedules the optional power-off deadline");
        s.sleep_now(Ctx::default());
        assert_eq!((s.state(), level(&file).as_str()), (State::Light, "0"));
        assert!(s.auto_off.is_some(), "power-off counts from screen off, no suspend required");
        s.deep(Ctx::default(), SuspendOrigin::Other); // final barrier even if a future caller bypasses sleep_now
        assert_eq!(s.state(), State::Light);
        s.timers.light_since = Some(Instant::now() - Duration::from_secs(3600));
        s.tick(Ctx::default());
        assert_eq!(s.state(), State::Light);
        assert!(!forbidden.exists() && !dir.join("wakealarm").exists(), "no alarm set before the switch-off");
        s.auto_off = Some(crate::auto_off::Plan::new(crate::auto_off::clock() - 2.0 * HOUR, 60, MIN));
        let battery = dir.join("battery");
        std::fs::create_dir_all(&battery).unwrap();
        s.battery_dir = battery.clone();
        std::fs::write(battery.join("capacity"), "60").unwrap();
        std::fs::write(battery.join("status"), "Charging").unwrap();
        s.tick(Ctx::default());
        assert_eq!(s.state(), State::Light, "never auto-off on the charger");
        std::fs::write(battery.join("status"), "Discharging").unwrap();
        s.tick(Ctx::default());
        assert_eq!(s.state(), State::PoweringOff);
        assert!(powered_off(&dir));
        assert!(!forbidden.exists());
        // The switch-off is a power off like the others: the alarm disarmed and read back first (nothing was ever armed:
        // the file did not exist before; the disarm made it in this fake folder and it says 0, never "+N").
        let log = shutdown_log_with(&dir, "ended: exit 0");
        assert!(log.contains("RTC alarm disarm verified") && log.contains("before=no-rtc"), "nothing was ever armed: {log}");
        assert_eq!(std::fs::read_to_string(dir.join("wakealarm")).unwrap_or_default(), "0");
    }

    #[test]
    fn dark_in_light_sleep_after_failed_suspends_it_switches_off_on_battery_only() {
        let (dir, mut s, file) = test_sleep("light-off");
        s.light(Ctx::default());
        // The failed suspend's news: back to light sleep, the plan kept.
        s.state = State::Deep;
        s.deep_seq = 2;
        let plan = crate::auto_off::Plan::new(crate::auto_off::clock() - 4.0 * HOUR, 180, MIN);
        s.auto_off = Some(plan);
        s.tx.send(Msg::Woke { seq: 2, restored: false, hooks_us: None, volume_us: None }).unwrap();
        s.tick(Ctx::default());
        assert_eq!(s.state(), State::Light);
        // On the charger (or not read yet): it stays dark and looks again a minute on.
        let battery = dir.join("battery");
        std::fs::create_dir_all(&battery).unwrap();
        s.battery_dir = battery.clone();
        std::fs::write(battery.join("capacity"), "60").unwrap();
        std::fs::write(battery.join("status"), "Charging").unwrap();
        let next = s.tick(Ctx::default()).expect("a next look");
        assert!(next <= Instant::now() + Duration::from_secs(61));
        std::fs::remove_file(battery.join("capacity")).unwrap();
        s.tick(Ctx::default());
        assert_eq!(s.state(), State::Light, "a battery that can't be read is no reason");
        // Unplugged: switched off, dark.
        std::fs::write(battery.join("capacity"), "60").unwrap();
        std::fs::write(battery.join("status"), "Discharging").unwrap();
        s.tick(Ctx::default());
        assert_eq!(s.state(), State::PoweringOff);
        assert!(powered_off(&dir));
        assert_eq!(level(&file), "0");
    }

    #[test]
    fn a_wake_ends_the_plan_and_a_late_switch_off_does_nothing() {
        let (dir, mut s, file) = test_sleep("late-alarm");
        s.light(Ctx::default());
        s.state = State::Deep;
        s.deep_seq = 5;
        s.auto_off = Some(crate::auto_off::Plan::new(0.0, 180, MIN));
        s.tx.send(Msg::Resumed { seq: 5, at_us: crate::trace::now_us() }).unwrap();
        s.tick(Ctx::default());
        s.screen_job.take().unwrap().join().unwrap();
        assert_eq!((s.state(), level(&file).as_str()), (State::Awake, "120"));
        assert_eq!(s.auto_off, None, "the next dark spell counts from its own first suspend");
        // News of a switch-off arriving now (an alarm after the manual wake) changes nothing.
        s.tx.send(Msg::SwitchOff { seq: 5, minutes: 180, watch: NOBODY }).unwrap();
        s.tick(Ctx::default());
        assert_eq!(s.state(), State::Awake);
        assert!(!powered_off_now(&dir));
    }

    /// The incident of 2026-10-26 (touch dead for a while): `touched` is derived from the one state value, so no way
    /// back to Awake can leave touch off. Every way there, then a finger: it counts as activity again. A finger in
    /// every dark state does not wake and does not count.
    #[test]
    fn touch_counts_again_after_every_way_back_to_awake_and_never_wakes() {
        let (_dir, mut s, _) = test_sleep("touch-after-wake");
        let press = |button| PadEvent::Button { button, pressed: true, source: 0 };
        assert!(s.touched(), "awake from the start");
        // Light sleep, then a button.
        s.light(Ctx::default());
        assert!(!s.touched() && s.state() == State::Light, "a finger in light sleep: nothing, not awake");
        assert!(s.on_pad(&press(Button::South), Ctx::default()));
        s.screen_job.take().map(|j| j.join().unwrap());
        assert!(s.touched());
        // Screen off with the game going on, then a button.
        s.game_started(some_game());
        with_buttons(&mut s, ShortPress::ScreenOff, Hold::Menu);
        s.screen_off_now(Ctx::default());
        assert!(s.dark_game() && !s.touched() && s.state() == State::Light);
        assert!(s.on_pad(&press(Button::South), Ctx::default()));
        s.screen_job.take().map(|j| j.join().unwrap());
        assert!(!s.dark_game() && s.touched(), "the dark-game flag is gone with the wake");
        s.game_ended();
        // Deep sleep and back from it.
        s.light(Ctx::default());
        s.state = State::Deep;
        s.deep_seq = 9;
        assert!(!s.touched());
        s.tx.send(Msg::Resumed { seq: 9, at_us: crate::trace::now_us() }).unwrap();
        s.tick(Ctx::default());
        s.screen_job.take().map(|j| j.join().unwrap());
        assert!(s.state() == State::Awake && s.touched(), "back from deep sleep");
        // A suspend that did not happen stays dark; a button ends it.
        s.light(Ctx::default());
        s.state = State::Deep;
        s.deep_seq = 10;
        s.tx.send(Msg::Woke { seq: 10, restored: false, hooks_us: None, volume_us: None }).unwrap();
        s.tick(Ctx::default());
        assert!(s.state() == State::Light && !s.touched(), "dark and paused again");
        assert!(s.on_pad(&press(Button::South), Ctx::default()));
        s.screen_job.take().map(|j| j.join().unwrap());
        assert!(s.touched());
        // A switch-off that failed.
        s.state = State::PoweringOff;
        assert!(!s.touched());
        s.tx.send(Msg::PowerOffFailed).unwrap();
        s.tick(Ctx::default());
        assert!(s.state() == State::Awake && s.touched(), "power off failed: awake, touch counts");
    }

    /// A game of another emulator without a process: what the power button does with a game running.
    fn some_game() -> Game {
        Game { system: "gb".into(), name: "Tetris".into(), path: "/roms/gb/Tetris.gb".into(), kind: GameKind::Other, pgid: None }
    }

    fn with_buttons(s: &mut Sleep, short_press: ShortPress, hold: Hold) {
        s.config.short_press = short_press;
        s.config.hold = hold;
    }

    /// Ticks as the app does until the deep sleep's worker has come back (at most 10 s).
    fn wake_up(s: &mut Sleep, ctx: Ctx) {
        let end = Instant::now() + crate::testutil::timeout(Duration::from_secs(10));
        while s.state() != State::Awake {
            assert!(Instant::now() < end, "no wake: {:?}", s.state());
            s.tick(ctx);
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The Brick's own card, Power button: Sleep (08.11.): a short press saves and suspends for real; the wake leaves the
    /// game paused behind its pause menu (asked for once), and pocket-core hears "pause" before "wake".
    #[cfg(feature = "brick")]
    #[test]
    fn on_the_brick_set_to_sleep_the_power_button_suspends_and_wakes_into_the_pause_menu() {
        let (dir, mut s, file) = test_sleep("brick-sleeps");
        s.brick_card = true;
        s.screen_only = true;
        with_buttons(&mut s, ShortPress::Sleep, Hold::Menu);
        let suspended = dir.join("suspended");
        // A command that blocks past BLOCKING_SUSPEND stands for a suspend.
        s.sys.suspend_cmd = format!("touch {}; sleep 3.5", suspended.display());
        s.game_started(some_game());
        assert!(s.power_step(Step::Short, true, Ctx::default()));
        assert_eq!(s.state(), State::Deep, "saved and suspending, not only dark");
        assert_eq!(level(&file), "0");
        wake_up(&mut s, Ctx::default());
        assert!(suspended.exists(), "brick-suspend ran");
        s.screen_job.take().unwrap().join().unwrap();
        assert_eq!((s.state(), level(&file).as_str()), (State::Awake, "120"), "the screen is back");
        assert!(s.take_menu_after_wake(), "the pause menu opens");
        assert!(!s.take_menu_after_wake(), "once");
        assert!(!s.take_suspend_failed());
        // The long press is unchanged: the power menu.
        assert!(s.power_step(Step::Long, false, Ctx::default()));
        assert!(s.take_menu_request());
    }

    #[cfg(feature = "brick")]
    #[test]
    fn on_the_brick_a_failed_suspend_restores_the_screen_and_reports_the_failure() {
        for (playing, menu_open) in [(false, false), (true, false), (true, true)] {
            let (dir, mut s, file) = test_sleep("brick-suspend-failed");
            s.brick_card = true;
            s.screen_only = true;
            with_buttons(&mut s, ShortPress::Sleep, Hold::Menu);
            s.sys.suspend_cmd = "false".into();
            if playing {
                s.game_started(some_game());
            }
            let ctx = Ctx { menu_open, ..Ctx::default() };
            assert!(s.power_step(Step::Short, true, ctx));
            assert_eq!((s.state(), level(&file).as_str()), (State::Deep, "0"));

            wake_up(&mut s, ctx);
            s.screen_job.take().unwrap().join().unwrap();
            assert_eq!(level(&file), "120");
            assert!(s.take_suspend_failed() && !s.take_suspend_failed(), "show the failure once");
            assert_eq!(s.take_menu_after_wake(), playing && !menu_open);
            assert_eq!(take_resume(&dir), None, "the game is still here, with no stale resume note");
            assert!(s.power_step(Step::Long, false, ctx));
            assert!(s.take_menu_request(), "the first hold opens the power menu");
        }
    }

    /// The TrimUI card dark after a while without input, on battery, with Sleep after over.
    #[cfg(feature = "brick")]
    fn brick_idle(name: &str) -> (SleepDir, Sleep, PathBuf) {
        let (dir, mut s, file) = test_sleep(name);
        s.brick_card = true;
        s.screen_only = true;
        s.nextui_owned = false;
        s.set_config(Config::default());
        let battery = dir.join("battery");
        std::fs::create_dir_all(&battery).unwrap();
        std::fs::write(battery.join("capacity"), "60").unwrap();
        std::fs::write(battery.join("status"), "Discharging").unwrap();
        s.battery_dir = battery;
        s.sys.suspend_cmd = format!("touch {}; sleep 3.5", dir.join("suspended").display());
        s.timers.last_input = Instant::now() - Duration::from_secs(125);
        s.tick(Ctx::default());
        assert_eq!((s.state(), level(&file).as_str()), (State::Light, "0"), "dark first");
        s.tick(Ctx::default());
        assert_eq!(s.state(), State::Light, "not before Sleep after is over");
        s.timers.light_since = Some(Instant::now() - Duration::from_secs(125));
        (dir, s, file)
    }

    /// The TrimUI card left alone went dark and stayed awake, warm, until the battery was empty. It sleeps for real after Sleep
    /// after, whatever the power button is set to, and the power key wakes it into the pause menu.
    #[cfg(feature = "brick")]
    #[test]
    fn on_the_brick_left_alone_the_dark_screen_goes_on_into_deep_sleep() {
        for short_press in ShortPress::ALL {
            let (dir, mut s, file) = brick_idle("brick-idle");
            s.config.short_press = short_press;
            s.game_started(some_game());
            s.tick(Ctx::default());
            assert_eq!(s.state(), State::Deep, "{short_press:?}: suspended, not only dark");
            wake_up(&mut s, Ctx::default());
            s.screen_job.take().unwrap().join().unwrap();
            assert!(dir.join("suspended").exists() && level(&file) == "120");
            assert!(s.take_menu_after_wake() && !s.take_suspend_failed());
        }
    }

    /// Sleep after: Never leaves the screen dark, as does a host's card, which owns sleep itself.
    #[cfg(feature = "brick")]
    #[test]
    fn on_the_brick_sleep_after_never_and_a_hosts_card_never_suspend_from_idle() {
        let (_dir, mut s, _) = brick_idle("brick-idle-never");
        s.set_config(Config { sleep_after: None, ..s.config });
        s.tick(Ctx::default());
        assert_eq!(s.state(), State::Light);
        let (_dir, mut s, _) = brick_idle("brick-idle-host");
        s.brick_card = false;
        s.nextui_owned = true;
        s.tick(Ctx::default());
        assert_eq!(s.state(), State::Light);
    }

    /// Nothing that needs the TrimUI awake is cut off: a charger, an update or transfer (`Ctx::busy`), a download and the
    /// `no-autosuspend` marker each keep it dark but awake, looked at again, and it sleeps once they are gone.
    #[cfg(feature = "brick")]
    #[test]
    fn on_the_brick_a_charger_work_under_way_or_the_marker_hold_the_idle_sleep() {
        for hold in ["charger", "busy", "download", "marker"] {
            let (dir, mut s, _) = brick_idle(&format!("brick-idle-{hold}"));
            let marker = dir.join("no-autosuspend");
            let status = s.battery_dir.join("status");
            let mut lane = None;
            match hold {
                "charger" => std::fs::write(&status, "Charging").unwrap(),
                "marker" => std::fs::write(&marker, "").unwrap(),
                "download" => lane = crate::optional_data::lock(&crate::update::Cancel::new()),
                _ => {}
            }
            let ctx = Ctx { busy: hold == "busy", ..Ctx::default() };
            let again = s.tick(ctx);
            assert_eq!(s.state(), State::Light, "{hold} holds it");
            assert!(again.is_some_and(|t| t <= Instant::now() + MARKER_RECHECK), "{hold}: looked at again without a button");
            assert_eq!(s.autosuspend_marker(), hold == "marker", "only a forgotten marker is said on screen");
            std::fs::write(&status, "Discharging").unwrap();
            let _ = std::fs::remove_file(&marker);
            drop(lane);
            // Another test of this process may hold the download lane for a moment.
            let end = Instant::now() + crate::testutil::timeout(Duration::from_secs(10));
            while s.state() == State::Light && Instant::now() < end {
                s.tick(Ctx::default());
                std::thread::sleep(Duration::from_millis(20));
            }
            assert_eq!(s.state(), State::Deep, "{hold} gone: asleep");
        }
    }

    /// `brick-suspend` refused by the kernel for good, called as on the card (through `systemctl`). Nobody there: dark, and
    /// tried again after a longer while. Someone pressed Power: the screen comes back and says so.
    #[cfg(feature = "brick")]
    #[test]
    fn on_the_brick_a_failed_idle_sleep_stays_dark_and_tries_again_later() {
        use std::os::unix::fs::PermissionsExt;
        for idle in [true, false] {
            let (dir, mut s, file) = brick_idle("brick-idle-failed");
            let tool = dir.join("systemctl");
            std::fs::write(&tool, "#!/bin/sh\nexit 1\n").unwrap();
            std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
            s.sys.suspend_cmd = format!("{} suspend", tool.display());
            if idle { s.tick(Ctx::default()); } else { s.sleep_now(Ctx::default()); }
            assert_eq!(s.state(), State::Deep);
            let end = Instant::now() + crate::testutil::timeout(Duration::from_secs(10));
            while s.state() == State::Deep && Instant::now() < end {
                s.tick(Ctx::default());
                std::thread::sleep(Duration::from_millis(20));
            }
            if idle {
                assert_eq!((s.state(), level(&file).as_str()), (State::Light, "0"), "still dark");
                assert_eq!((s.timers.failures, s.take_suspend_failed()), (1, false));
                assert!(s.tick(Ctx::default()).is_some_and(|t| t > Instant::now() + Duration::from_secs(120)), "a longer wait");
            } else {
                assert_eq!(s.state(), State::Awake);
                s.screen_job.take().unwrap().join().unwrap();
                assert!(level(&file) == "120" && s.take_suspend_failed());
            }
        }
    }

    /// The helper's own second try worked: the kernel counts a failure and a sleep for one request. That is a sleep, and the
    /// switch-off alarm that ended it is still known.
    #[cfg(feature = "brick")]
    #[test]
    fn on_the_brick_a_sleep_after_a_refused_try_counts_as_slept() {
        let (mut before, mut after) = rtc_cycle();
        let target = before.rtc.armed_for(900);
        after.probe.stats = Some((4, 2));
        before.probe = before.probe.past_refused_tries(after.probe);
        assert_eq!(suspend_outcome(before.probe, after.probe, None), Some(true));
        assert_eq!(after.result(&before, target, true, None), SuspendResult::RtcAlarm { missing: 900.0 });
        // Refused every time: still a failure.
        let (before, _) = rtc_cycle();
        let refused = SuspendProbe { stats: Some((3, 5)), ..before.probe };
        assert_eq!(suspend_outcome(before.probe.past_refused_tries(refused), refused, None), Some(false));
    }

    #[cfg(feature = "brick")]
    #[test]
    fn on_the_brick_set_to_screen_off_the_power_button_does_not_suspend() {
        let (dir, mut s, file) = test_sleep("brick-screen");
        s.brick_card = true;
        s.screen_only = true;
        with_buttons(&mut s, ShortPress::ScreenOff, Hold::Menu);
        let suspended = dir.join("suspended");
        s.sys.suspend_cmd = format!("touch {}", suspended.display());
        s.game_started(some_game());
        assert!(s.power_step(Step::Short, true, Ctx::default()));
        assert_eq!((s.state(), level(&file).as_str()), (State::Light, "0"), "dark, the game paused");
        s.deep(Ctx::default(), SuspendOrigin::Other); // the barrier holds for any caller but Sleep after
        assert_eq!(s.state(), State::Light);
        assert!(!suspended.exists());
        assert!(!s.take_menu_after_wake());
        assert!(!s.take_suspend_failed());
    }

    /// The pause menu that was open before the sleep stays open: no second one is asked for.
    #[cfg(feature = "brick")]
    #[test]
    fn on_the_brick_an_open_pause_menu_is_not_opened_again_after_the_wake() {
        let (_dir, mut s, _) = test_sleep("brick-menu-open");
        s.brick_card = true;
        s.screen_only = true;
        with_buttons(&mut s, ShortPress::Sleep, Hold::Menu);
        s.sys.suspend_cmd = "sleep 3.5".into();
        s.game_started(some_game());
        s.sleep_now(Ctx { menu_open: true, ..Ctx::default() });
        assert_eq!(s.state(), State::Deep);
        wake_up(&mut s, Ctx { menu_open: true, ..Ctx::default() });
        assert!(!s.take_menu_after_wake());
    }

    #[test]
    fn a_short_press_sleeps_by_default_and_turns_only_the_screen_off_when_set_so() {
        let (_dir, mut s, _) = test_sleep("short-sleep");
        assert_eq!((s.config.short_press, s.config.hold), (ShortPress::Sleep, Hold::Menu), "the defaults");
        s.game_started(some_game());
        assert!(s.power_step(Step::Short, true, Ctx::default()));
        assert_eq!(s.state(), State::Deep, "saved and suspending");
        assert!(!s.dark_game());

        let (_dir2, mut s, _) = test_sleep("short-screen");
        with_buttons(&mut s, ShortPress::ScreenOff, Hold::Menu);
        s.game_started(some_game());
        assert!(s.power_step(Step::Short, true, Ctx::default()));
        assert_eq!(s.state(), State::Light, "dark, not suspending");
        assert!(s.dark_game(), "the game goes on");
        assert!(!s.stopped_game, "nothing stopped");
    }

    #[test]
    fn screen_off_keeps_the_game_running_never_sleeps_by_itself_and_any_button_wakes_it() {
        let (_dir, mut s, file) = test_sleep("screen-off");
        with_buttons(&mut s, ShortPress::ScreenOff, Hold::Menu);
        s.game_started(some_game());
        s.screen_off_now(Ctx::default());
        assert_eq!((s.state(), s.dark_game()), (State::Light, true));
        assert_eq!(level(&file), "0", "the screen is dark");
        // Long past Sleep after: still dark, still playing, no suspend.
        s.timers.deep_after = Some(Duration::ZERO);
        s.timers.light_since = Some(Instant::now() - Duration::from_secs(3600));
        s.tick(Ctx::default());
        assert_eq!((s.state(), s.dark_game()), (State::Light, true), "the timers leave a playing game alone");
        // The volume keys don't wake it; any other button does, and is the wake's only.
        let press = |button| PadEvent::Button { button, pressed: true, source: 0 };
        assert!(s.on_pad(&press(Button::VolUp), Ctx::default()));
        assert_eq!(s.state(), State::Light);
        assert!(s.on_pad(&press(Button::South), Ctx::default()), "the waking press goes nowhere else");
        assert_eq!((s.state(), s.dark_game()), (State::Awake, false));
        s.screen_job.take().unwrap().join().unwrap();
        assert_eq!(level(&file), "120", "the screen at its level again");
    }
    #[test]
    fn a_film_holds_the_idle_sleep_off_and_the_time_begins_anew_after_it() {
        let (_dir, mut s, _) = test_sleep("film-hold");
        let film = Ctx { media_hold: true, ..Ctx::default() };
        s.timers.light_after = Some(Duration::from_secs(300));
        let long_ago = || Instant::now() - Duration::from_secs(3600);
        s.timers.last_input = long_ago();
        s.tick(film);
        assert_eq!(s.state(), State::Awake);
        // Nothing woke the app for the rest of the film: its end counts, not the last look.
        s.timers.last_input = long_ago();
        s.tick(Ctx::default());
        assert_eq!(s.state(), State::Awake);
        s.timers.last_input = long_ago();
        s.tick(Ctx::default());
        assert_eq!(s.state(), State::Light, "without a film the time counts");
        // The power key asks nobody.
        let (_dir, mut s, _) = test_sleep("film-power");
        s.sleep_now(film);
        assert_eq!(s.state(), State::Deep);
    }

    /// A closed lid silences a film and music before the system suspends.
    #[cfg(not(feature = "brick"))]
    #[test]
    fn a_closed_lid_silences_pocket_media() {
        let hushed = || HUSHED.with(|h| std::mem::take(&mut *h.borrow_mut()));
        for (what, media) in [("film", Ctx { media_hold: true, ..Ctx::default() }), ("music", Ctx { music: Some(true), ..Ctx::default() })] {
            let (_dir, mut s, _) = test_sleep("lid-media");
            (s.force_power_key, s.config.short_press) = (true, ShortPress::Sleep);
            hushed();
            assert!(s.on_pad(&PadEvent::Lid { source: 3, closed: true }, media));
            assert_eq!((s.state(), hushed().first().copied()), (State::Deep, Some("the device sleeps")), "{what}");
        }
    }

    #[test]
    fn music_goes_on_behind_the_dark_screen_until_it_stops() {
        let (_dir, mut s, file) = test_sleep("music-dark");
        let (plays, paused) = (Ctx { music: Some(true), ..Ctx::default() }, Ctx { music: Some(false), ..Ctx::default() });
        s.timers.light_after = Some(Duration::from_secs(300));
        s.timers.deep_after = Some(Duration::from_secs(300));
        let long_ago = Instant::now() - Duration::from_secs(3600);
        s.timers.last_input = long_ago;
        s.tick(plays);
        assert_eq!((s.state(), level(&file).as_str()), (State::Light, "0"), "only the screen went off");
        for _ in 0..2 {
            s.timers.light_since = Some(long_ago);
            s.tick(plays);
            assert_eq!(s.state(), State::Light, "no sleep while it plays");
        }
        let key = |button, pressed| PadEvent::Button { button, pressed, source: 0 };
        for b in [Button::R1, Button::L2] {
            assert!(s.on_pad(&key(b, true), plays) && s.on_pad(&key(b, false), plays));
            assert_eq!((s.take_music_key(), s.take_music_key(), s.state()), (Some(b), None, State::Light));
        }
        // What a pocket presses.
        assert!(s.on_pad(&key(Button::Down, true), plays) && s.on_pad(&key(Button::Select, true), plays));
        assert_eq!((s.take_music_key(), s.state()), (None, State::Light));
        // The volume keys do what they always do, and SELECT, which turned the screen off, is seen to go up. The screen stays off.
        for (b, pressed) in [(Button::VolUp, true), (Button::VolUp, false), (Button::VolDown, true), (Button::VolDown, false), (Button::Select, false)] {
            assert!(!s.on_pad(&key(b, pressed), plays), "{b:?} {pressed}");
            assert_eq!((s.take_music_key(), s.state()), (None, State::Light), "{b:?} {pressed}");
        }
        // Paused, the time begins anew, and the shoulders still are the music's.
        s.timers.light_since = Some(long_ago);
        s.tick(paused);
        assert_eq!(s.state(), State::Light);
        assert!(s.on_pad(&key(Button::R2, true), paused));
        assert_eq!((s.take_music_key(), s.state()), (Some(Button::R2), State::Light));
        // A brings the screen back, and letting it go is no press for the desk.
        assert!(s.on_pad(&key(Button::East, true), paused));
        assert_eq!(s.state(), State::Awake);
        assert!(s.on_pad(&key(Button::East, false), paused));
        assert!(s.woke_with.is_none());
        s.screen_job.take().unwrap().join().unwrap();
        assert_eq!(level(&file), "120");
    }

    #[test]
    fn paused_or_ended_music_in_the_dark_sleeps_like_everything_else() {
        for (name, then) in [("music-paused", Some(false)), ("music-ended", None)] {
            let (_dir, mut s, _) = test_sleep(name);
            s.timers.deep_after = Some(Duration::from_secs(300));
            s.screen_off_now(Ctx { music: Some(true), ..Ctx::default() });
            assert!(s.state() == State::Light && s.dark_music, "{name}");
            let quiet = Ctx { music: then, ..Ctx::default() };
            s.tick(quiet);
            assert_eq!((s.state(), s.dark_music), (State::Light, then.is_some()), "{name}");
            s.timers.light_since = Some(Instant::now() - Duration::from_secs(3600));
            s.tick(quiet);
            assert_eq!(s.state(), State::Deep, "{name}");
        }
    }

    /// Pocket Media closes its sound when it is silenced, so whatever puts the device to sleep has to do that first. A closed lid
    /// always means sleep to it, whatever a short press of the power key does.
    #[test]
    fn whatever_puts_the_device_to_sleep_silences_pocket_media_first() {
        let hushed = || HUSHED.with(|h| std::mem::take(&mut *h.borrow_mut())).len();
        let media = Ctx { media: true, ..Ctx::default() };
        let (plays, paused) = (Ctx { music: Some(true), ..media }, Ctx { music: Some(false), ..media });
        let film = Ctx { media_hold: true, ..media };
        let long_ago = Instant::now() - Duration::from_secs(3 * 3600);
        type Way = fn(&mut Sleep, Ctx, Ctx, Instant);
        let ways: [(&str, Ctx, Way); 10] = [
            ("the power key", plays, |s, now, _, _| s.sleep_now(now)),
            ("the power key in a film", film, |s, now, _, _| s.sleep_now(now)),
            ("the lid", plays, |s, now, _, _| drop(s.on_pad(&lid(true), now))),
            ("the lid, short press: screen off", plays, |s, now, _, _| {
                s.config.short_press = ShortPress::ScreenOff;
                s.on_pad(&lid(true), now);
            }),
            ("the lid, short press: screen off, dark already", plays, |s, now, paused, _| {
                s.config.short_press = ShortPress::ScreenOff;
                s.screen_off_now(now);
                s.on_pad(&lid(true), paused);
            }),
            ("the lid, short press: screen off, paused and then dark", paused, |s, now, _, _| {
                s.config.short_press = ShortPress::ScreenOff;
                s.screen_off_now(now);
                s.on_pad(&lid(true), now);
            }),
            ("the lid, short press: screen off, in a film", film, |s, now, _, _| {
                s.config.short_press = ShortPress::ScreenOff;
                s.on_pad(&lid(true), now);
            }),
            ("the lid, short press: screen off, a paused film and then dark", media, |s, now, _, _| {
                s.config.short_press = ShortPress::ScreenOff;
                s.screen_off_now(now);
                s.on_pad(&lid(true), now);
            }),
            ("time, paused", plays, |s, _, paused, long_ago| {
                s.timers.last_input = long_ago;
                s.tick(paused);
                s.timers.light_since = Some(long_ago);
                s.tick(paused);
            }),
            ("time, paused in the dark", plays, |s, now, paused, long_ago| {
                s.screen_off_now(now);
                s.tick(paused);
                s.timers.light_since = Some(long_ago);
                s.tick(paused);
            }),
        ];
        let awake: Vec<_> = ways.into_iter().enumerate().filter_map(|(i, (what, now, way))| {
            let (_dir, mut s, _) = test_sleep(&format!("media-way-{i}"));
            s.force_power_key = true;
            hushed();
            way(&mut s, now, paused, long_ago);
            let got = (s.state(), hushed() > 0);
            (got != (State::Deep, true)).then_some((what, got))
        }).collect();
        assert!(awake.is_empty(), "{awake:?}");
    }

    /// On the TrimUI's own card a game waits while the screen is off, but music goes on. Sleep silences it, and a film is
    /// silent with the screen already.
    #[cfg(feature = "brick")]
    #[test]
    fn on_the_brick_s_own_card_music_goes_on_in_the_dark_and_sleep_silences_it() {
        let hushed = || HUSHED.with(|h| std::mem::take(&mut *h.borrow_mut()));
        let plays = Ctx { music: Some(true), ..Ctx::default() };
        let (_dir, mut s, file) = test_sleep("brick-music");
        s.brick_card = true;
        hushed();
        s.screen_off_now(plays);
        assert_eq!((s.state(), level(&file).as_str(), hushed()), (State::Light, "0", vec![]));
        s.sleep_now(plays);
        assert_eq!((s.state(), hushed().first().copied()), (State::Deep, Some("the device sleeps")));
        let (_dir, mut s, _) = test_sleep("brick-film");
        s.brick_card = true;
        s.screen_off_now(Ctx { media_hold: true, ..Ctx::default() });
        assert_eq!((s.state(), hushed()), (State::Light, vec!["the device sleeps"]));
    }

    /// On PaperPlaneOS a closed lid silences a film and music before the system suspends.
    #[cfg(feature = "brick")]
    #[test]
    fn on_paperplane_a_closed_lid_silences_pocket_media() {
        crate::paperplane::check_hosts(|h| if h == "paperplane" {
            let hushed = || HUSHED.with(|h| std::mem::take(&mut *h.borrow_mut()));
            for (what, media) in [("film", Ctx { media_hold: true, ..Ctx::default() }), ("music", Ctx { music: Some(true), ..Ctx::default() })] {
                let (_dir, mut s, _) = test_sleep("paperplane-media");
                (s.force_power_key, s.config.short_press) = (true, ShortPress::Sleep);
                hushed();
                assert!(s.on_pad(&PadEvent::Lid { source: 3, closed: true }, media));
                assert_eq!((s.state(), hushed().first().copied()), (State::Deep, Some("the device sleeps")), "{what}");
            }
        });
    }

    #[test]
    fn only_a_closed_lids_sleep_says_so_to_the_suspend_command() {
        let said = |lid| {
            let dir = tempfile::tempdir().unwrap();
            let out = dir.path().join("said");
            let ran = run_suspend_within(&format!("printf '%s' \"${{POCKETUI_LID_SLEEP:-none}}\" >'{}'", out.display()), lid, Duration::from_secs(20));
            assert_eq!(ran.0, Ran::Ok);
            std::fs::read_to_string(out).unwrap()
        };
        assert_eq!((said(true).as_str(), said(false).as_str()), ("1", "none"));
    }

    #[test]
    fn a_game_that_ends_behind_the_dark_screen_leaves_the_usual_light_sleep() {
        let (_dir, mut s, _) = test_sleep("screen-off-ended");
        with_buttons(&mut s, ShortPress::ScreenOff, Hold::Menu);
        s.game_started(some_game());
        s.screen_off_now(Ctx::default());
        s.game_ended();
        assert_eq!((s.state(), s.dark_game()), (State::Light, false));
        s.timers.deep_after = Some(Duration::ZERO);
        s.tick(Ctx::default());
        assert_eq!(s.state(), State::Deep, "Sleep after counts again: nothing plays any more");
    }
    #[test]
    fn screen_off_without_a_game_or_with_the_pause_menu_open_is_the_usual_light_sleep() {
        let (_dir, mut s, _) = test_sleep("screen-off-shelf");
        with_buttons(&mut s, ShortPress::ScreenOff, Hold::Menu);
        s.power_step(Step::Short, true, Ctx::default());
        assert_eq!((s.state(), s.dark_game()), (State::Light, false), "the shelf: light sleep, Sleep after counts");
        s.timers.deep_after = Some(Duration::ZERO);
        s.tick(Ctx::default());
        assert_eq!(s.state(), State::Deep, "and the Pocket sleeps after it");

        let (_dir, mut s, _) = test_sleep("screen-off-menu");
        with_buttons(&mut s, ShortPress::ScreenOff, Hold::Menu);
        s.game_started(some_game());
        let menu = Ctx { menu_open: true, ..Ctx::default() };
        s.power_step(Step::Short, true, menu);
        assert_eq!((s.state(), s.dark_game()), (State::Light, false), "a paused game stays paused");
    }

    /// The Flip 2's lid as pocket-ui's pad reader passes it on (`pad::linux::switch`), in a stream with other input.
    fn lid(closed: bool) -> PadEvent {
        PadEvent::Lid { source: 3, closed }
    }

    /// RG556 29.11.2026: in the open power menu the power key was all that still worked. Whatever Short press and Hold
    /// say, a press there is the menu's: a short one is Next and never sleeps or turns the screen off, a held one runs
    /// the entry; nothing reopens the menu.
    #[test]
    fn in_the_open_power_menu_the_power_key_steps_through_it_whatever_the_settings() {
        use crate::powerkey::MenuKey;
        let menu = Ctx { power_menu: true, ..Ctx::default() };
        for (short, hold) in [(ShortPress::Sleep, Hold::Menu), (ShortPress::ScreenOff, Hold::Menu), (ShortPress::Sleep, Hold::Sleep), (ShortPress::ScreenOff, Hold::Sleep)] {
            let (_dir, mut s, _) = test_sleep("power-menu-key");
            s.force_power_key = true;
            with_buttons(&mut s, short, hold);
            assert!(s.on_pad(&PadEvent::Button { button: Button::Power, pressed: true, source: 0 }, menu), "{short:?}/{hold:?}");
            assert!(s.on_pad(&PadEvent::Button { button: Button::Power, pressed: false, source: 0 }, menu));
            assert_eq!(s.take_menu_key(), Some(MenuKey::Next), "{short:?}/{hold:?}");
            assert_eq!(s.take_menu_key(), None, "once");
            assert_eq!((s.state(), s.dark_game()), (State::Awake, false), "{short:?}/{hold:?}: no sleep, no dark screen");
            assert!(!s.take_menu_request(), "the menu is not opened again");
            // The held press's two steps, as `powerkey` tells them (its own tests time them).
            assert!(s.power_step(Step::MenuHeld, false, menu));
            assert_eq!(s.take_menu_key(), Some(MenuKey::Held));
            assert!(s.power_step(Step::MenuRun, true, menu));
            assert_eq!(s.take_menu_key(), Some(MenuKey::Run));
            assert_eq!(s.state(), State::Awake, "{short:?}/{hold:?}: the menu runs the entry, not the settings");
        }
        // The device holding the key went away (`app_players` drops `Mux`'s made-up release): nothing runs, nothing sleeps.
        let (_dir, mut s, _) = test_sleep("power-menu-key-lost");
        s.force_power_key = true;
        s.on_pad(&PadEvent::Button { button: Button::Power, pressed: true, source: 0 }, menu);
        assert!(s.power_step(Step::MenuHeld, false, menu));
        s.power_key_lost();
        assert_eq!(s.take_menu_key(), None, "the held prompt is gone");
        s.on_pad(&PadEvent::Button { button: Button::Power, pressed: false, source: 0 }, menu);
        assert_eq!((s.take_menu_key(), s.state()), (None, State::Awake), "a later release has no press to end");
        // Without the menu the settings hold as before: the short press sleeps.
        let (_dir, mut s, _) = test_sleep("power-menu-key-closed");
        s.force_power_key = true;
        s.on_pad(&PadEvent::Button { button: Button::Power, pressed: true, source: 0 }, Ctx::default());
        s.on_pad(&PadEvent::Button { button: Button::Power, pressed: false, source: 0 }, Ctx::default());
        assert_eq!(s.take_menu_key(), None);
        assert_ne!(s.state(), State::Awake, "a short press outside the menu sleeps");
    }

    #[test]
    fn closing_the_lid_does_what_the_power_buttons_short_press_does() {
        let (_dir, mut s, _) = test_sleep("lid-sleep");
        s.force_power_key = true;
        s.game_started(some_game());
        let stream = [PadEvent::Button { button: Button::South, pressed: true, source: 0 }, PadEvent::Button { button: Button::South, pressed: false, source: 0 }];
        for e in &stream {
            s.on_pad(e, Ctx::default());
        }
        assert_eq!(s.state(), State::Awake);
        assert!(s.on_pad(&lid(true), Ctx::default()), "the lid never reaches the UI");
        assert_eq!(s.state(), State::Deep, "Sleep, the default: saved and suspending");
        assert_eq!(s.deep_origin, Some(SuspendOrigin::Lid), "a person's own act, as the power key: no inhibitor holds it in light sleep");
        assert!(s.on_pad(&lid(false), Ctx::default()), "opened while asleep: the system's own wake brings it back");

        let (_dir, mut s, file) = test_sleep("lid-screen-off");
        s.force_power_key = true;
        with_buttons(&mut s, ShortPress::ScreenOff, Hold::Menu);
        s.game_started(some_game());
        s.on_pad(&lid(true), Ctx::default());
        assert_eq!((s.state(), s.dark_game()), (State::Light, true), "Screen off: dark, the game goes on");
        assert_eq!(level(&file), "0");
        s.on_pad(&lid(true), Ctx::default());
        assert_eq!(s.state(), State::Light, "a second close (a bounce) changes nothing");
        assert!(s.on_pad(&lid(false), Ctx::default()));
        assert_eq!((s.state(), s.dark_game()), (State::Awake, false), "opening it wakes the screen");
        s.screen_job.take().unwrap().join().unwrap();
        assert_eq!(level(&file), "120");
    }

    #[test]
    fn the_lid_puts_a_dark_screen_to_sleep_and_opening_it_wakes_one() {
        let (_dir, mut s, _) = test_sleep("lid-light");
        s.force_power_key = true;
        s.light(Ctx::default());
        assert_eq!(s.state(), State::Light);
        s.on_pad(&lid(false), Ctx::default());
        assert_eq!(s.state(), State::Awake, "opened: awake, as any button would");
        // Right after waking a press is swallowed (`WAKE_QUIET`); closing the lid is not a press: it still sleeps.
        assert!(s.woke_at.is_some());
        s.on_pad(&lid(true), Ctx::default());

        assert_eq!(s.state(), State::Deep);

        let (_dir, mut s, _) = test_sleep("lid-light-close");
        s.force_power_key = true;
        s.light(Ctx::default());
        s.on_pad(&lid(true), Ctx::default());
        assert_eq!(s.state(), State::Deep, "closed while dark: on into deep sleep");
        assert_eq!(s.deep_origin, Some(SuspendOrigin::Lid));
        // The timers' own deep sleep still respects an inhibitor.
        let (_dir, mut s, _) = test_sleep("lid-light-timer");
        s.light(Ctx::default());
        s.deep(Ctx::default(), SuspendOrigin::Other);
        assert_eq!(s.deep_origin, Some(SuspendOrigin::Other));
    }

    /// The RG Rotate's swivel reports `SW_LID` (base618's "Hall Swivel"). Swivel closed: Rotate picture, the behaviour
    /// before the setting: turning the screen is a way to play, so it neither sleeps nor darkens, awake or dark; the lid's
    /// own handling stays on the Flip 2.
    #[test]
    fn the_rotates_swivel_set_to_turn_never_sleeps_or_darkens_the_screen() {
        for short_press in [ShortPress::Sleep, ShortPress::ScreenOff] {
            let (_dir, mut s, file) = swivel_sleep_test("swivel-awake", Swivel::Turn);
            with_buttons(&mut s, short_press, Hold::Menu);
            s.game_started(some_game());
            assert!(s.on_pad(&lid(true), Ctx::default()), "the swivel never reaches the UI");
            settle(&mut s);
            assert_eq!((s.state(), s.dark_game()), (State::Awake, false), "{short_press:?}: turned, still playing");
            assert_ne!(level(&file), "0", "{short_press:?}: the screen stays lit");
            assert!(s.on_pad(&lid(false), Ctx::default()));
            assert_eq!(s.state(), State::Awake, "turned back: still playing");
        }
        // Dark already: turning it neither wakes the screen nor sends it on into deep sleep.
        let (_dir, mut s, _) = swivel_sleep_test("swivel-light", Swivel::Turn);
        s.light(Ctx::default());
        s.on_pad(&lid(true), Ctx::default());
        assert_eq!(s.state(), State::Light);
        s.on_pad(&lid(false), Ctx::default());
        assert_eq!(s.state(), State::Light);
    }

    /// A Rotate as the pad reader leaves it: the swivel's start level (open) already reported.
    fn swivel_sleep_test(name: &str, swivel: Swivel) -> (SleepDir, Sleep, PathBuf) {
        let (dir, mut s, file) = test_sleep(name);
        s.force_power_key = true;
        s.lid_turns = true;
        s.config.swivel = swivel;
        s.udc_dir = dir.0.join("udc");
        s.on_pad(&lid(false), Ctx::default());
        (dir, s, file)
    }

    /// The swivel's settling time is over: the sleep it waits for is due now.
    fn settle(s: &mut Sleep) {
        if let Some(due) = s.swivel_due.as_mut() {
            *due = Instant::now() - Duration::from_millis(1);
        }
        s.tick(Ctx::default());
    }

    fn press(s: &mut Sleep, button: Button) -> bool {
        let down = s.on_pad(&PadEvent::Button { button, pressed: true, source: 0 }, Ctx::default());
        s.on_pad(&PadEvent::Button { button, pressed: false, source: 0 }, Ctx::default());
        down
    }

    /// 02.12.2026: "open = wake, close = sleep" on the RG Rotate (Swivel closed: Sleep, the default). Closed, it
    /// waits `SWIVEL_SETTLE`, then the screen goes off with the game paused (the light sleep, not Power's Screen off
    /// where the game plays on); the shoulder keys of a pocket don't wake it; opening it does, the game back where it was.
    #[test]
    fn closing_the_rotates_swivel_sleeps_once_settled_and_opening_it_wakes() {
        assert_eq!(Config::default().swivel, Swivel::Sleep, "the default");
        let (_dir, mut s, file) = swivel_sleep_test("swivel-sleep", Swivel::Sleep);
        s.game_started(some_game());
        s.game_since = Some(Instant::now() - SWIVEL_LAUNCH_HOLD);
        assert!(s.on_pad(&lid(true), Ctx::default()), "the swivel never reaches the UI");
        s.tick(Ctx::default());
        assert_eq!(s.state(), State::Awake, "not before the swivel has settled");
        let due = s.swivel_due.expect("a sleep waits for the swivel to settle");
        assert!(due > Instant::now() + SWIVEL_SETTLE - Duration::from_millis(200));
        settle(&mut s);
        assert_eq!((s.state(), s.dark_game(), level(&file).as_str()), (State::Light, false, "0"), "dark, the game paused");
        for b in [Button::R1, Button::L1, Button::Start, Button::South] {
            assert!(press(&mut s, b), "{b:?} is sleep's while dark");
            assert_eq!(s.state(), State::Light, "{b:?} in a pocket doesn't wake a closed swivel");
        }
        assert!(s.on_pad(&lid(false), Ctx::default()));
        assert_eq!(s.state(), State::Awake, "opened: awake");
        s.screen_job.take().unwrap().join().unwrap();
        assert_eq!(level(&file), "120", "the screen as bright as before");
    }

    /// The hall sensor flickers while the magnet passes, and a screen swung over and straight back is no wish to sleep.
    #[test]
    fn a_swivel_bounce_or_a_swing_back_never_sleeps() {
        let (_dir, mut s, _) = swivel_sleep_test("swivel-bounce", Swivel::Sleep);
        for _ in 0..5 {
            s.on_pad(&lid(true), Ctx::default());
            s.on_pad(&lid(false), Ctx::default());
        }
        assert_eq!(s.swivel_due, None, "open again: nothing waits");
        settle(&mut s);
        assert_eq!(s.state(), State::Awake);
        // Closed twice (a bounce) counts from the first close; still one sleep.
        s.on_pad(&lid(true), Ctx::default());
        let due = s.swivel_due;
        s.on_pad(&lid(true), Ctx::default());
        assert_eq!(s.swivel_due, due, "a repeated close doesn't start the wait again");
        settle(&mut s);
        assert_eq!(s.state(), State::Light);
    }

    /// Only the closing edge sleeps: a reader's start level (booted or restarted with the swivel closed), and a swivel
    /// still closed after Power woke the screen, leave it awake: Power on a closed Rotate is a wish to look at it.
    #[test]
    fn a_swivel_closed_at_start_or_after_power_woke_it_stays_awake() {
        let (_dir, mut s, _) = test_sleep("swivel-start");
        s.force_power_key = true;
        s.lid_turns = true;
        s.on_pad(&lid(true), Ctx::default());
        settle(&mut s);
        assert_eq!((s.state(), s.swivel_due), (State::Awake, None), "the start level is no close");

        let (_dir, mut s, _) = swivel_sleep_test("swivel-power", Swivel::Sleep);
        s.on_pad(&lid(true), Ctx::default());
        settle(&mut s);
        assert_eq!(s.state(), State::Light);
        assert!(press(&mut s, Button::Power), "Power wakes it, closed or not");
        assert_eq!(s.state(), State::Awake);
        s.on_pad(&lid(true), Ctx::default());
        settle(&mut s);
        assert_eq!(s.state(), State::Awake, "still closed: no new close, no sleep");
    }

    /// A press while the swivel is closed: someone plays it turned (the touch screen, the shoulder keys).
    #[test]
    fn a_press_with_the_swivel_closed_keeps_it_awake() {
        let (_dir, mut s, _) = swivel_sleep_test("swivel-press", Swivel::Sleep);
        s.on_pad(&lid(true), Ctx::default());
        s.woke_at = None;
        press(&mut s, Button::R1);
        settle(&mut s);
        assert_eq!(s.state(), State::Awake);
    }

    /// Nothing that must not be interrupted is: a game starting or quitting, an update or install (`Ctx::busy`), the
    /// first-start setup, the power menu, a test card's USB network to a computer. The sleep waits for it and comes
    /// once it is over, if the swivel is still closed.
    #[test]
    fn the_swivel_waits_for_what_must_not_be_interrupted() {
        let held = [
            ("busy", Ctx { busy: true, ..Ctx::default() }),
            ("setup", Ctx { setup: true, ..Ctx::default() }),
            ("power menu", Ctx { power_menu: true, ..Ctx::default() }),
        ];
        for (what, ctx) in held {
            let (_dir, mut s, _) = swivel_sleep_test("swivel-held", Swivel::Sleep);
            s.on_pad(&lid(true), ctx);
            if let Some(due) = s.swivel_due.as_mut() {
                *due = Instant::now() - Duration::from_millis(1);
            }
            let next = s.tick(ctx);
            assert_eq!(s.state(), State::Awake, "{what}: no sleep");
            assert!(s.swivel_due.is_some() && next.is_some(), "{what}: it looks again");
            settle(&mut s);
            assert_eq!(s.state(), State::Light, "{what}: over, still closed: asleep");
        }
        let (dir, mut s, _) = swivel_sleep_test("swivel-usb", Swivel::Sleep);
        std::fs::create_dir_all(dir.0.join("udc/musb-hdrc.0")).unwrap();
        std::fs::write(dir.0.join("udc/musb-hdrc.0/state"), "configured\n").unwrap();
        s.on_pad(&lid(true), Ctx::default());
        settle(&mut s);
        assert_eq!(s.state(), State::Awake, "a computer on the test card's USB network: no sleep");
        std::fs::write(dir.0.join("udc/musb-hdrc.0/state"), "not attached\n").unwrap();
        settle(&mut s);
        assert_eq!(s.state(), State::Light, "unplugged: asleep");
        // Opened while held: nothing waits any more.
        let (dir, mut s, _) = swivel_sleep_test("swivel-held-open", Swivel::Sleep);
        let _ = dir;
        s.on_pad(&lid(true), Ctx::default());
        s.tick(Ctx { busy: true, ..Ctx::default() });
        s.on_pad(&lid(false), Ctx::default());
        settle(&mut s);
        assert_eq!((s.state(), s.swivel_due), (State::Awake, None));
    }

    /// Dark already (a while without input, or Power's Screen off with the game playing on): closing it pauses that game,
    /// and from then on only Power or opening it wakes the screen.
    #[test]
    fn closing_the_swivel_on_a_dark_screen_pauses_a_game_playing_on_and_opening_wakes_it() {
        let (_dir, mut s, _) = swivel_sleep_test("swivel-dark", Swivel::Sleep);
        with_buttons(&mut s, ShortPress::ScreenOff, Hold::Menu);
        s.game_started(some_game());
        s.screen_off_now(Ctx::default());
        assert_eq!((s.state(), s.dark_game()), (State::Light, true));
        s.on_pad(&lid(true), Ctx::default());
        assert_eq!((s.state(), s.dark_game()), (State::Light, false), "paused, still dark");
        assert!(press(&mut s, Button::R1));
        assert_eq!(s.state(), State::Light);
        s.on_pad(&lid(false), Ctx::default());
        assert_eq!(s.state(), State::Awake);
        // Idle light sleep with the swivel open: opening isn't needed, any button wakes as always.
        s.light(Ctx::default());
        assert!(press(&mut s, Button::South));
        assert_eq!(s.state(), State::Awake);
    }

    /// Without logind's inhibitor the lid is logind's (as on the Flip 2): pocket-ui never sleeps on the swivel then.
    #[test]
    fn without_the_inhibitor_the_swivel_never_sleeps() {
        let (_dir, mut s, _) = swivel_sleep_test("swivel-logind", Swivel::Sleep);
        s.force_power_key = false;
        s.on_pad(&lid(true), Ctx::default());
        settle(&mut s);
        assert_eq!(s.state(), State::Awake);
    }

    /// A reader that starts again (a new source) with the swivel closed in the gap reports its
    /// start level, which is no close; a close the idle timer overtook stays a closed swivel's sleep; a game still
    /// loading holds the sleep; a held sleep looks again once a second, not on every frame.
    #[test]
    fn a_new_readers_level_is_no_close_and_the_swivel_sleep_survives_the_races() {
        let (_dir, mut s, _) = swivel_sleep_test("swivel-reader", Swivel::Sleep);
        assert!(s.on_pad(&PadEvent::Lid { source: 9, closed: true }, Ctx::default()));
        settle(&mut s);
        assert_eq!((s.state(), s.swivel_due), (State::Awake, None), "the replacement reader's start level");
        s.on_pad(&PadEvent::Lid { source: 9, closed: false }, Ctx::default());
        s.on_pad(&PadEvent::Lid { source: 9, closed: true }, Ctx::default());
        assert!(s.swivel_due.is_some(), "its own later close is one");

        let (_dir, mut s, _) = swivel_sleep_test("swivel-idle-race", Swivel::Sleep);
        s.on_pad(&lid(true), Ctx::default());
        s.light(Ctx::default());
        settle(&mut s);
        assert_eq!(s.state(), State::Light);
        assert!(press(&mut s, Button::R1));
        assert_eq!(s.state(), State::Light, "dark by idle while it settled: still only Power or opening wakes it");

        let (_dir, mut s, _) = swivel_sleep_test("swivel-launch", Swivel::Sleep);
        s.game_started(some_game());
        s.on_pad(&lid(true), Ctx::default());
        settle(&mut s);
        assert_eq!(s.state(), State::Awake, "a game that just started may still be loading");
        let next = s.swivel_due.expect("it waits");
        assert!(next > Instant::now() + SWIVEL_RETRY - Duration::from_millis(200), "once a second, not every frame");
        s.game_since = Some(Instant::now() - SWIVEL_LAUNCH_HOLD);
        settle(&mut s);
        assert_eq!(s.state(), State::Light, "loaded: asleep");
    }

    #[test]
    fn a_usb_host_session_is_a_configured_device_controller() {
        let dir = TestDir::new("sleep-udc");
        assert!(!usb_host_session(&dir.join("none")), "no controller folder");
        std::fs::create_dir_all(dir.join("udc/a")).unwrap();
        std::fs::write(dir.join("udc/a/state"), "not attached\n").unwrap();
        assert!(!usb_host_session(&dir.join("udc")));
        std::fs::write(dir.join("udc/a/state"), "configured\n").unwrap();
        assert!(usb_host_session(&dir.join("udc")));
    }

    #[test]
    fn without_the_inhibitor_the_lid_is_left_to_logind() {
        let (_dir, mut s, _) = test_sleep("lid-logind");
        assert!(!s.power_key_ours());
        s.game_started(some_game());
        assert!(s.on_pad(&lid(true), Ctx::default()), "still not the UI's");
        assert_eq!(s.state(), State::Awake, "logind suspends by itself (HandleLidSwitch=suspend); pocket-ui does nothing");
    }

    #[test]
    fn only_a_device_with_a_lid_inhibits_loginds_lid_handling() {
        assert_eq!(inhibit_what(false), "--what=handle-power-key", "the Mini V2's inhibitor, unchanged");
        assert_eq!(inhibit_what(true), "--what=handle-power-key:handle-lid-switch");
    }

    #[test]
    fn holding_opens_the_power_menu_by_default_or_sleeps_when_let_go() {
        let (_dir, mut s, _) = test_sleep("hold-menu");
        assert!(s.power_step(Step::Long, false, Ctx::default()));
        assert!(s.take_menu_request(), "the menu opens while the button is held");
        assert!(s.power_step(Step::LongEnd, true, Ctx::default()));
        assert!(!s.take_menu_request());
        assert_eq!(s.state(), State::Awake, "letting go does nothing more");

        let (_dir, mut s, _) = test_sleep("hold-sleep");
        with_buttons(&mut s, ShortPress::Sleep, Hold::Sleep);
        assert!(s.power_step(Step::Long, false, Ctx::default()));
        assert_eq!(s.state(), State::Awake, "nothing while it is still held");
        assert!(!s.take_menu_request(), "no menu");
        assert!(s.power_step(Step::LongEnd, true, Ctx::default()));
        assert_eq!(s.state(), State::Deep, "asleep when let go");

        // A long press the timer didn't catch, told at its release: the same.
        let (_dir, mut s, _) = test_sleep("hold-sleep-late");
        with_buttons(&mut s, ShortPress::ScreenOff, Hold::Sleep);
        s.power_step(Step::Long, true, Ctx::default());
        assert_eq!(s.state(), State::Deep);
    }

    #[test]
    fn sleep_after_never_stays_dark_but_a_failed_sleep_is_still_tried_again() {
        let t0 = Instant::now();
        let mut t = timers(t0);
        t.deep_after = None;


        t.light_since = Some(t0);
        assert_eq!(t.due(State::Light, t0 + Duration::from_secs(99_999), true), (None, None));
        t.failures = 1;
        assert_eq!(t.due(State::Light, t0, true).1, Some(t0 + RETRY_FIRST * 2));
    }


    #[test]
    fn new_times_count_from_the_change() {
        let (dir, mut s, _) = test_sleep("set-config");
        let mut c = s.config;
        c.screen_off = Some(30);
        c.sleep_after = None;
        s.set_config(c);
        assert_eq!(s.timers.light_after, Some(minute() / 2));
        assert_eq!(s.timers.deep_after, None);
        assert_eq!(Config::load(&dir), c, "kept in sleep.json");
    }

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_restart_pocket_ui_saves_and_quits_the_game_first_and_never_runs_a_system_command() {
        let (dir, mut s, _) = test_sleep("restart-ui");
        s.sys.reboot_cmd = format!("echo reboot >> {}", dir.join("powered-off").display());
        // The game: a process group of its own that ends on SIGTERM (reparented, so nothing here has to reap it).
        let out = Command::new("sh").args(["-c", "setsid sleep 30 >/dev/null 2>&1 & echo $!"]).output().unwrap();
        let pgid: i32 = String::from_utf8_lossy(&out.stdout).trim().parse().unwrap();
        std::thread::sleep(Duration::from_millis(100));
        // The next start opens only a game whose file is there.
        std::fs::write(dir.join("Tetris.gb"), "rom").unwrap();
        s.game_started(Game { pgid: Some(pgid), path: dir.join("Tetris.gb"), ..some_game() });
        s.shut_down(PowerAction::RestartUi);
        assert_eq!(s.state(), State::PoweringOff);
        let end = Instant::now() + crate::testutil::timeout(Duration::from_secs(10));
        let mut restart = false;
        while !restart && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
            s.tick(Ctx::default());
            restart = s.take_restart();
        }
        assert!(restart, "the app is told to end");
        // SAFETY: kill(2) with signal 0 only checks that the process group exists.
        assert_ne!(unsafe { libc::kill(-pgid, 0) }, 0, "the game was quit before");
        assert_eq!(take_resume(&dir).map(|r| r.name), Some("Tetris".into()), "the next start opens the game again");
        assert!(!dir.join("powered-off").exists(), "no reboot, no power off");
        assert_eq!(s.overlay().as_deref(), Some("Restarting pocket-ui\u{2026}"));
        assert!(!s.take_restart(), "once");
    }

    /// A game in a process group of its own running `script` in sh (reparented, so nothing here has to reap it). The
    /// script sets a TERM trap first; this returns once the kernel shows it, not after a fixed sleep (a loaded host
    /// could send the power off's SIGTERM before the trap was set, and the game died where it should have stayed).
    fn game_group(script: &str) -> i32 {
        let out = Command::new("sh").arg("-c").arg(format!("setsid sh -c \"{script}\" >/dev/null 2>&1 & echo $!")).output().unwrap();
        let pgid: i32 = String::from_utf8_lossy(&out.stdout).trim().parse().unwrap();
        crate::testutil::clock::wait_for(|| term_trapped(pgid), Duration::from_secs(5), "the game's TERM trap");
        pgid
    }

    /// SIGTERM is caught or ignored by `pid` (/proc/<pid>/status: SigCgt, SigIgn).
    fn term_trapped(pid: i32) -> bool {
        let bit = 1u64 << (libc::SIGTERM - 1);
        std::fs::read_to_string(format!("/proc/{pid}/status")).is_ok_and(|status| {
            status
                .lines()
                .filter_map(|l| l.strip_prefix("SigCgt:").or_else(|| l.strip_prefix("SigIgn:")))
                .any(|mask| u64::from_str_radix(mask.trim(), 16).is_ok_and(|m| m & bit != 0))
        })
    }

    /// Ticks as the app does until the power off is over: powered off, or back on (at most 10 s).
    fn power_off_settles(s: &mut Sleep, dir: &Path) {
        let end = Instant::now() + crate::testutil::timeout(Duration::from_secs(10));
        while s.state() == State::PoweringOff && !powered_off_now(dir) && Instant::now() < end {
            s.tick(Ctx::default());
        }
    }

    fn group_alive(pgid: i32) -> bool {
        // SAFETY: kill(2) with signal 0 only checks that the process group exists.
        unsafe { libc::kill(-pgid, 0) == 0 }
    }

    fn kill_group(pgid: i32) {
        // SAFETY: SIGKILL to the test's own game group.
        unsafe { libc::kill(-pgid, libc::SIGKILL) };
    }

    /// The power menu's Switch off with a game that never quit (its FIFO gone, or hung): the handheld stays on, the game
    /// keeps running, not even asked with a signal, and the screen says why.
    #[test]
    fn a_requested_power_off_keeps_a_game_that_did_not_quit_and_says_why() {
        for hears in [false, true] {
            let (dir, mut s, _) = test_sleep(&format!("power-off-game-stays-{hears}"));
            s.sys.power_off_wait = Duration::from_secs(1);
            let pgid = pocket_core_game(&mut s, &dir, ":");
            if !hears {
                std::fs::remove_file(&s.sys.core_pipe).unwrap();
            }
            s.shut_down(PowerAction::PowerOff);
            assert_eq!(s.state(), State::PoweringOff);
            power_off_settles(&mut s, &dir);
            let alive = group_alive(pgid);
            kill_group(pgid);
            assert!(!powered_off_now(&dir), "switched off under a game that never saved");
            assert!(alive, "the game keeps running");
            assert!(!dir.join("signals").exists(), "a wish came as a signal");
            // Asked twice at most, and the second time for the same answer.
            let orders = orders(&dir);
            assert_eq!(orders.len(), if hears { 2 } else { 0 }, "{orders:?}");
            assert!(orders.iter().all(|o| o.0 == "confirm" && *o == orders[0]), "{orders:?}");
            assert_eq!(s.state(), State::Awake);
            assert!(s.overlay().is_none(), "the screen is the app's again");
            assert!(shutdown_log_with(&dir, "didn't quit").contains("the game didn't quit; not switched off"));
            assert!(take_resume(&dir).is_none(), "no note to open the game at a next start that this power off never made");
            assert_eq!(s.take_power_refusal(), Some(Refusal::Ask { action: PowerAction::PowerOff, hung: true, trouble: None, frozen: false }), "the pause menu asks");
            assert_eq!(s.take_power_refusal(), None, "once");
        }
    }

    /// #4: a game the pause menu had stopped (SIGSTOP) was let run for the power off's Quit and, refused, ran on behind
    /// the menu (its sound and all) while the screen showed the pause menu. Now it is stopped again under the question.
    /// One the menu didn't stop (RetroArch pauses itself when it loses the focus) is left as it is: Keep playing sends
    /// it no SIGCONT.
    #[test]
    fn a_refused_power_off_stops_the_game_behind_the_pause_menu_again() {
        for froze in [true, false] {
            let (dir, mut s, _) = test_sleep(&format!("power-off-stops-again-{froze}"));
            s.sys.power_off_wait = Duration::from_secs(1);
            let pgid = game_group("trap '' TERM; while :; do sleep 0.1; done");
            s.game_started(Game { pgid: Some(pgid), kind: GameKind::Other, ..some_game() });
            // The pause menu is open over it (and has stopped it, or not).
            s.tick(Ctx { menu_open: true, menu_froze: froze, ..Ctx::default() });
            if froze {
                crate::control::pause_game(pgid);
            }
            s.shut_down(PowerAction::PowerOff);
            power_off_settles(&mut s, &dir);
            let state = std::fs::read_to_string(format!("/proc/{pgid}/stat")).unwrap_or_default();
            let state = state.rsplit_once(')').map(|(_, rest)| rest.trim().chars().next().unwrap_or('?')).unwrap_or('?');
            kill_group(pgid);
            assert!(!powered_off_now(&dir));
            assert_eq!(s.take_power_refusal(), Some(Refusal::Ask { action: PowerAction::PowerOff, hung: true, trouble: None, frozen: false }));
            if froze {
                assert_eq!(state, 'T', "the game runs on behind the pause menu");
            } else {
                assert_ne!(state, 'T', "stopped although the menu hadn't stopped it");
            }
        }
    }

    /// A pocket-core-like game for the power off: it reads the orders of its FIFO and runs `on_quit` for each (`$kind`,
    /// `$token`), with `$R` its receipt file and `$$` its group (`exit_receipt`). SIGTERM runs `on_quit` too, as the forced
    /// end without a number. What came is in [`orders`] and in the file `signals`.
    fn pocket_core_game(s: &mut Sleep, dir: &Path, on_quit: &str) -> i32 {
        let pipe = std::ffi::CString::new(s.sys.core_pipe.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: a NUL-terminated path of the test's own folder.
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
        let script = format!("cd '{}'; R='{}'; exec 3<>'{}'\nquit() {{ {on_quit}\n}}\ntrap 'echo TERM >> signals; kind=forced; token=1; quit' TERM\n\
            while :; do if read -r word kind token <&3 && [ \"$word\" = quit ]; then echo \"$kind $token\" >> orders; quit; fi; done\n",
            dir.display(), s.sys.receipt.display(), s.sys.core_pipe.display());
        std::fs::write(dir.join("game.sh"), script).unwrap();
        let pgid = game_group(&format!("exec sh '{}'", dir.join("game.sh").display()));
        std::fs::write(dir.join("Tetris.gb"), "rom").unwrap();
        let auto_state = dir.join("Tetris.state.auto");
        s.game_started(Game { pgid: Some(pgid), path: dir.join("Tetris.gb"), kind: GameKind::PocketCore { auto_state }, ..some_game() });
        pgid
    }

    /// The orders that reached a [`pocket_core_game`]: their word and number.
    fn orders(dir: &Path) -> Vec<(String, u64)> {
        let text = std::fs::read_to_string(dir.join("orders")).unwrap_or_default();
        text.lines().filter_map(|l| l.split_once(' ')).map(|(kind, token)| (kind.to_string(), token.parse().unwrap())).collect()
    }

    /// #4 (exit save receipt): the game ended at the power off's Quit, but its exit save didn't reach the card (a full card:
    /// its receipt says so), or it ended with no receipt at all (killed or crashed in the middle of the save). Before, an
    /// ended game counted as saved and the handheld switched off without a word; no test looked past the process ending.
    /// Now it stays on, the log says why, and the app says it on the shelf (`Refusal::Ended`).
    #[test]
    fn a_requested_power_off_stays_on_when_the_game_ended_without_a_confirmed_save() {
        for (name, on_quit) in [("full", "echo $$ failed full ended $token > $R; exit 0"), ("no-receipt", "exit 0"), ("unnumbered", "echo $$ saved - ended > $R; exit 0"),
            ("other-order", "echo $$ saved - ended 7 > $R; exit 0"), ("other-game", "echo 1 saved - ended $token > $R; exit 0")] {
            let (dir, mut s, _) = test_sleep(&format!("power-off-unsaved-{name}"));
            s.sys.power_off_wait = Duration::from_secs(3);
            let pgid = pocket_core_game(&mut s, &dir, on_quit);
            s.shut_down(PowerAction::PowerOff);
            power_off_settles(&mut s, &dir);
            kill_group(pgid);
            assert!(!powered_off_now(&dir), "{name}: switched off with the game's progress not on the card");
            assert_eq!(s.state(), State::Awake, "{name}");
            assert_eq!(s.take_power_refusal(), Some(Refusal::Ended { action: PowerAction::PowerOff }), "{name}");
            assert!(shutdown_log_with(&dir, "confirmed save").contains("without a confirmed save"), "{name}");
            assert!(take_resume(&dir).is_none(), "{name}: no resume note for a power off that didn't happen");
        }
    }

    /// The other side (no regression, not a red-on-old test): a confirmed save (pocket-core's receipt), also from a slow
    /// card that takes its time, switches off as ever, without a question.
    #[test]
    fn a_power_off_with_a_confirmed_save_switches_off_also_after_a_slow_save() {
        let (dir, mut s, _) = test_sleep("power-off-confirmed");
        s.sys.power_off_wait = Duration::from_secs(5);
        let pgid = pocket_core_game(&mut s, &dir, "sleep 1.5; echo $$ saved - ended $token > $R; exit 0");
        s.shut_down(PowerAction::PowerOff);
        power_off_settles(&mut s, &dir);
        kill_group(pgid);
        assert!(powered_off(&dir));
        assert_eq!(s.take_power_refusal(), None);
    }

    /// #4: pocket-core kept the game because its save failed (`quit confirm`, receipt "alive"): the power off stops waiting
    /// (before, the whole wait went by and it was taken for a game that didn't quit), the game stays, and the pause menu
    /// asks with the reason (full card, not "didn't quit"). "Switch off anyway" then goes on: the game is told to quit, and stopped when it doesn't.
    #[test]
    fn a_power_off_asks_when_pocket_core_kept_its_game_and_anyway_switches_off() {
        let (dir, mut s, _) = test_sleep("power-off-kept");
        let wait = Duration::from_secs(8);
        s.sys.power_off_wait = wait;
        let pgid = pocket_core_game(&mut s, &dir, "echo $$ failed full alive $token > $R");
        s.shut_down(PowerAction::PowerOff);
        power_off_settles(&mut s, &dir);
        assert!(!powered_off_now(&dir), "switched off under a game whose save failed");
        assert!(group_alive(pgid), "the game is kept");
        assert_eq!(s.take_power_refusal(), Some(Refusal::Ask { action: PowerAction::PowerOff, hung: false, trouble: Some(crate::save_trouble::Trouble::Full), frozen: false }));
        s.sys.power_off_wait = Duration::from_secs(1);
        s.shut_down_anyway(PowerAction::PowerOff);
        power_off_settles(&mut s, &dir);
        let alive = group_alive(pgid);
        kill_group(pgid);
        assert!(powered_off(&dir), "the player chose to switch off anyway");
        assert!(!alive, "a game that doesn't end is stopped");
        let orders = orders(&dir);
        assert_eq!(orders.iter().map(|o| o.0.as_str()).collect::<Vec<_>>(), ["confirm", "forced"], "the player's answer is an order of its own");
        assert_ne!(orders[0].1, orders[1].1);
        assert_eq!(s.take_power_refusal(), None, "no second question");
    }

    /// The question can't always be answered (Kids Mode paints its own pause screen; with a dead controller only the power
    /// key works): the same power off asked again for the same game, its pause menu still open, goes on. Back in the game
    /// first, it asks again; another action (a refused Restart pocket-ui, then Power off) asks for itself.
    #[test]
    fn a_power_off_asked_again_with_the_menu_still_open_goes_on() {
        for (case, first) in [("again", PowerAction::PowerOff), ("back-in-game", PowerAction::PowerOff), ("other-action", PowerAction::RestartUi)] {
            let (dir, mut s, _) = test_sleep(&format!("power-off-{case}"));
            s.sys.power_off_wait = Duration::from_secs(1);
            let pgid = pocket_core_game(&mut s, &dir, "echo $$ failed full alive $token > $R");
            let menu = Ctx { menu_open: true, ..Ctx::default() };
            let between = if case == "back-in-game" { Ctx::default() } else { menu };
            s.tick(menu);
            s.shut_down(first);
            let end = Instant::now() + crate::testutil::timeout(Duration::from_secs(10));
            while s.state() == State::PoweringOff && Instant::now() < end {
                s.tick(menu);
            }
            assert!(matches!(s.take_power_refusal(), Some(Refusal::Ask { .. })), "{case}");
            s.tick(between);
            s.shut_down(PowerAction::PowerOff);
            power_off_settles(&mut s, &dir);
            let refusal = s.take_power_refusal();
            kill_group(pgid);
            if case == "again" {
                assert!(powered_off(&dir), "asked twice for the same game: it goes on");
                assert_eq!(refusal, None);
            } else {
                assert!(!powered_off_now(&dir), "{case}: asks again");
                assert!(matches!(refusal, Some(Refusal::Ask { action: PowerAction::PowerOff, .. })), "{case}: {refusal:?}");
            }
        }
    }

    /// The freeze guard kept the Continue (the game looked frozen, its moment not written): pocket-core keeps the game for
    /// the power off's question, which says why (before, a kept Continue counted as saved and the handheld switched off
    /// with the older moment and no word).
    #[test]
    fn a_power_off_asks_when_the_game_looked_frozen() {
        let (dir, mut s, _) = test_sleep("power-off-frozen");
        s.sys.power_off_wait = Duration::from_secs(5);
        let pgid = pocket_core_game(&mut s, &dir, "echo $$ failed frozen alive $token > $R");
        s.shut_down(PowerAction::PowerOff);
        power_off_settles(&mut s, &dir);
        kill_group(pgid);
        assert!(!powered_off_now(&dir));
        let refusal = s.take_power_refusal().expect("asked");
        assert_eq!(refusal, Refusal::Ask { action: PowerAction::PowerOff, hung: false, trouble: None, frozen: true });
        assert_eq!(refusal.rows()[1].1, FROZEN_RISK_OFF);
    }

    /// "Couldn't save. Switch off?" explained itself with "Quitting now loses progress…" (the
    /// pause menu's Quit line), and the hung and frozen cases with "Going on now…" (German "Wer jetzt weitermacht…",
    /// no "du", and "going on" read like Keep playing). Every question's risk names its own action, in German too.
    #[test]
    fn a_power_questions_risk_names_its_own_action() {
        use crate::i18n::{tr_in, Lang};
        use crate::save_trouble::Trouble;
        for action in [PowerAction::PowerOff, PowerAction::Reboot] {
            for (hung, frozen, trouble) in [(true, false, None), (false, true, None), (false, false, Some(Trouble::Full)), (false, false, Some(Trouble::Unwritable)), (false, false, None)] {
                let refusal = Refusal::Ask { action, hung, trouble, frozen };
                let risk = refusal.rows()[1].1;
                let (own, own_de) = if action == PowerAction::PowerOff { ("Switching off now", "Wenn du jetzt ausschaltest") } else { ("Restarting now", "Wenn du jetzt neu startest") };
                assert!(risk.contains(own) && !risk.contains("Quitting") && !risk.contains("Going on"), "{refusal:?}: {risk}");
                let de = tr_in(Lang::De, risk);
                assert!(de.contains(own_de) && !de.contains("Wer ") && !de.contains("Beendest"), "{refusal:?}: {de}");
            }
        }
    }

    /// The switch-off after sleeping goes only with the game's spot confirmed saved: by pocket-core's receipt of the sleep
    /// save now, which says whether the moment read back from the card (before, a new file time alone, also for a moment
    /// whose folder sync had failed).
    #[test]
    fn a_sleep_save_counts_only_with_its_receipt() {
        let d = TestDir::new("sleep-autosave-receipt");
        std::fs::create_dir_all(&*d).unwrap();
        let file = d.join("pocket-core.autosaved");
        let r = |verdict| crate::exit_receipt::Receipt { pgid: 77, verdict, alive: true };
        let wait = Duration::from_millis(300);
        assert!(!autosave_confirmed(&file, 77, 5, wait), "none came");
        crate::exit_receipt::write_answer(&file, &r(crate::exit_receipt::Verdict::Failed(None)), Some(5));
        assert!(!autosave_confirmed(&file, 77, 5, wait), "not on the card");
        crate::exit_receipt::write_answer(&file, &r(crate::exit_receipt::Verdict::Saved), Some(5));
        assert!(!autosave_confirmed(&file, 78, 5, wait), "another game's");
        assert!(!autosave_confirmed(&file, 77, 6, wait), "the answer to the request before (review: a late one)");
        assert!(autosave_confirmed(&file, 77, 5, wait));
    }

    /// A card that stopped answering held sync(2) for good: the power off stayed at "Switching off…" until the battery
    /// ran out, the power key no help (review of the bounded settle). Now it goes on after the sync's limit.
    #[test]
    fn a_power_off_goes_on_when_the_card_never_finishes_syncing() {
        let (dir, mut s, _) = test_sleep("power-off-sync-hangs");
        s.sys.sync_hangs = true;
        s.sys.sync_limit = Duration::from_millis(300);
        s.shut_down(PowerAction::PowerOff);
        assert!(powered_off(&dir), "stuck in the sync");
    }

    /// An empty battery's power off gives pocket-core its plain `quit` (with `quit confirm` a failed save kept the
    /// game paused, and the power went off under it without its last try at the battery save on the way out): the game
    /// ends before the power goes.
    #[test]
    fn an_empty_battery_lets_the_game_end_before_the_power_goes() {
        let (dir, mut s, _) = test_sleep("power-off-empty-plain-quit");
        s.sys.power_off_wait = Duration::from_secs(5);
        let pgid = pocket_core_game(&mut s, &dir, "echo $$ failed full alive > $R; sleep 1; exit 0");
        s.forced_shut_down(Why::BatteryEmpty, false);
        let end = Instant::now() + crate::testutil::timeout(Duration::from_secs(10));
        while !dir.join("powered-off").exists() && Instant::now() < end {
            s.tick(Ctx::default());
            std::thread::sleep(Duration::from_millis(20));
        }
        let alive = group_alive(pgid);
        kill_group(pgid);
        assert!(powered_off(&dir));
        assert!(!alive, "switched off under a game still ending");
    }

    /// An empty battery doesn't wait for an answer: the power goes anyway, and the log says the save wasn't confirmed.
    #[test]
    fn an_empty_battery_switches_off_with_an_unconfirmed_save_and_logs_it() {
        let (dir, mut s, _) = test_sleep("power-off-empty-unsaved");
        s.sys.power_off_wait = Duration::from_secs(3);
        let pgid = pocket_core_game(&mut s, &dir, "echo $$ failed full ended > $R; exit 0");
        s.forced_shut_down(Why::BatteryEmpty, false);
        let end = Instant::now() + crate::testutil::timeout(Duration::from_secs(10));
        while !powered_off_now(&dir) && Instant::now() < end {
            s.tick(Ctx::default());
        }
        kill_group(pgid);
        assert!(powered_off(&dir));
        assert!(shutdown_log_with(&dir, "isn't confirmed").contains("the game's save isn't confirmed"));
        assert_eq!(s.take_power_refusal(), None);
    }

    /// Whose signal ends a pocket-core game nobody can talk to (no FIFO): an empty battery's and the player's "anyway", for
    /// one more try at the save. A switch-off after sleeping has no such right: that game was only ever asked.
    #[test]
    fn only_an_emergency_ends_a_game_that_can_t_be_asked() {
        for (name, why, anyway, right) in [("asked", Why::Asked, false, false), ("slept", Why::Slept(30), false, false), ("battery", Why::BatteryEmpty, false, true), ("anyway", Why::Asked, true, true)] {
            for hears in [true, false] {
                let (dir, mut s, _) = test_sleep(&format!("power-off-right-{name}-{hears}"));
                let pgid = pocket_core_game(&mut s, &dir, "echo save >> saves; [ $kind != forced ] || { echo $$ saved - ended $token > $R; exit 0; }");
                if !hears {
                    std::fs::remove_file(&s.sys.core_pipe).unwrap();
                }
                let game = s.game.clone().expect("the game");
                let quit = game.quit_for_power_off(crate::testutil::timeout(Duration::from_secs(if right { 5 } else { 1 })), emergency(why, anyway), &s.sys);
                let (alive, signals) = (group_alive(pgid), std::fs::read_to_string(dir.join("signals")).unwrap_or_default());
                kill_group(pgid);
                assert_eq!(alive, !right, "{name}, hears {hears}");
                assert_eq!(signals, if right && !hears { "TERM\n" } else { "" }, "{name}, hears {hears}");
                assert_eq!(quit.end == QuitEnd::Running, !right, "{name}, hears {hears}: {:?}", quit.end);
                if right {
                    assert_eq!(std::fs::read_to_string(dir.join("saves")).unwrap(), "save\n", "{name}, hears {hears}: one try");
                }
            }
        }
    }

    /// A pocket-core game whose saves are all on the card and whose teardown hangs: that is no question for the player, and
    /// the proof is reason enough to end it.
    #[test]
    fn a_game_that_saved_and_hangs_in_its_teardown_is_ended_without_a_question() {
        let (dir, mut s, _) = test_sleep("power-off-hangs-saved");
        s.sys.power_off_wait = Duration::from_secs(1);
        let pgid = pocket_core_game(&mut s, &dir, "echo $$ saved - ended $token > $R; trap '' TERM");
        s.shut_down(PowerAction::PowerOff);
        power_off_settles(&mut s, &dir);
        let alive = group_alive(pgid);
        kill_group(pgid);
        assert!(powered_off(&dir) && !alive);
        assert_eq!(s.take_power_refusal(), None);
    }

    /// A Sleep with a battery at 2 %, a quit wait of `wait` and a game that ignores SIGTERM (it never quits).
    fn stuck_game_on_empty_battery(name: &str, wait: Duration) -> (SleepDir, Sleep, i32) {
        let (dir, mut s, _) = test_sleep(name);
        let battery = dir.join("battery");
        std::fs::create_dir_all(&battery).unwrap();
        std::fs::write(battery.join("capacity"), "2").unwrap();
        std::fs::write(battery.join("status"), "Discharging").unwrap();
        s.battery_dir = battery;
        s.sys.power_off_wait = wait;
        let pgid = game_group("trap '' TERM; while :; do sleep 0.1; done");
        s.game_started(Game { pgid: Some(pgid), kind: GameKind::Other, ..some_game() });
        (dir, s, pgid)
    }

    /// A critical battery latched while a requested power off was refused started a second whole Quit
    /// wait (25 s) after the refusal. Now the forced power off gets only what is left of the first wait: one wait in all.
    /// The waits handed to the game's Quit are checked, not the wall clock: a loaded gate host stretched the run past a
    /// stopwatch bound with no second wait at all (04.12.2026).
    #[test]
    fn a_critical_battery_during_a_refused_power_off_waits_no_second_time() {
        let wait = Duration::from_secs(1);
        let (dir, mut s, pgid) = stuck_game_on_empty_battery("power-off-refused-then-battery", wait);
        let t = Instant::now();
        // The alert is taken while the requested power off is still waiting for the game: queued before the worker can
        // queue its refusal, so a slow test thread can't let the refusal be read first.
        s.tx.send(Msg::Battery(crate::low_battery::Alert::Critical(2))).unwrap();
        s.shut_down(PowerAction::PowerOff);
        s.tick(Ctx::default());
        assert_eq!(s.state(), State::PoweringOff);
        let end = Instant::now() + crate::testutil::timeout(Duration::from_secs(15));
        while !powered_off_now(&dir) && Instant::now() < end {
            s.tick(Ctx::default());
        }
        let took = t.elapsed();
        kill_group(pgid);
        assert!(powered_off_now(&dir));
        assert!(shutdown_log_with(&dir, "didn't quit").contains("the game didn't quit; not switched off"), "refused first");
        // The refused Quit had its whole wait; the forced one only what was left of it, and the refusal came after
        // that wait had run out: nothing.
        let waits = s.sys.quit_waits.lock().unwrap().clone();
        assert_eq!(waits, [wait, Duration::ZERO], "a second Quit wait after the refused one");
        assert!(took >= wait, "{took:?}: switched off before the game's one wait was over");
    }

    /// A refused power off during which both the critical battery and the heat guard spoke,
    /// and a charger came: the battery's branch took the "came during it" mark and kept the Pocket on (charger), so the
    /// heat's power off waited a second whole Quit wait. Now the heat keeps what is left of the one wait.
    #[cfg(feature = "brick")]
    #[test]
    fn heat_after_a_refused_power_off_and_a_charger_waits_no_second_time() {
        let wait = Duration::from_secs(3);
        let (dir, mut s, pgid) = stuck_game_on_empty_battery("power-off-refused-heat-charger", wait);
        s.shut_down(PowerAction::PowerOff);
        s.tx.send(Msg::Battery(crate::low_battery::Alert::Critical(2))).unwrap();
        s.tx.send(Msg::Hot(95)).unwrap();
        s.tick(Ctx::default());
        assert_eq!(s.state(), State::PoweringOff);
        std::fs::write(s.battery_dir.join("status"), "Charging").unwrap();
        let end = Instant::now() + crate::testutil::timeout(Duration::from_secs(15));
        while !powered_off_now(&dir) && Instant::now() < end {
            s.tick(Ctx::default());
        }
        kill_group(pgid);
        assert!(powered_off_now(&dir), "the heat guard switches off");
        let waits = s.sys.quit_waits.lock().unwrap().clone();
        assert_eq!(waits.len(), 2, "{waits:?}");
        assert!(waits[1] < wait, "{waits:?}: a second whole Quit wait after the refused one");
    }

    /// A critical battery long after a refusal (the game played on) inherited the long expired deadline and
    /// got no time at all for its save. Only an alert that came during the refused power off carries its wait over.
    #[test]
    fn a_critical_battery_long_after_a_refused_power_off_gets_the_whole_wait() {
        let wait = Duration::from_secs(1);
        let (dir, mut s, pgid) = stuck_game_on_empty_battery("power-off-refused-later-battery", wait);
        s.shut_down(PowerAction::PowerOff);
        power_off_settles(&mut s, &dir);
        assert_eq!(s.state(), State::Awake, "the requested power off was refused");
        // Played on well past that wait's end; then the battery runs empty.
        std::thread::sleep(wait * 2);
        s.tx.send(Msg::Battery(crate::low_battery::Alert::Critical(2))).unwrap();
        let t = Instant::now();
        s.tick(Ctx::default());
        assert_eq!(s.state(), State::PoweringOff);
        if let Some(job) = s.screen_job.take() {
            job.join().unwrap();
        }
        let off = powered_off(&dir);
        let took = t.elapsed();
        kill_group(pgid);
        assert!(off);
        assert!(took >= wait - Duration::from_millis(100), "{took:?}: switched off without giving the game its wait");
        assert_eq!(*s.sys.quit_waits.lock().unwrap(), [wait, wait], "the late alert's power off gets the whole wait again");
    }

    /// The bounded side: an empty battery switches off even when the game doesn't end (the power goes anyway).
    #[test]
    fn an_empty_battery_still_switches_off_when_the_game_does_not_quit() {
        let (dir, mut s, _) = test_sleep("power-off-battery-stuck");
        let battery = dir.join("battery");
        std::fs::create_dir_all(&battery).unwrap();
        std::fs::write(battery.join("capacity"), "2").unwrap();
        std::fs::write(battery.join("status"), "Discharging").unwrap();
        s.battery_dir = battery;
        s.sys.power_off_wait = Duration::from_secs(1);
        let pgid = game_group("trap '' TERM; while :; do sleep 0.1; done");
        s.game_started(Game { pgid: Some(pgid), kind: GameKind::Other, ..some_game() });
        s.tx.send(Msg::Battery(crate::low_battery::Alert::Critical(2))).unwrap();
        s.tick(Ctx::default());
        assert_eq!(s.state(), State::PoweringOff);
        if let Some(job) = s.screen_job.take() {
            job.join().unwrap();
        }
        let off = powered_off(&dir);
        kill_group(pgid);
        assert!(off);
    }

    fn powered_off_now(dir: &Path) -> bool {
        std::thread::sleep(Duration::from_millis(200));
        dir.join("powered-off").exists()
    }

    /// Android's Handheld view never runs the shelf's low-battery guard (26.11.2026): it would say "the Pocket switches
    /// off" and try a power-off an app can't do. Every Linux build keeps it.
    #[test]
    fn the_shelf_s_battery_guard_is_off_in_android_s_handheld_view_only() {
        assert!(!shelf_battery_guard_runs(true));
        assert!(shelf_battery_guard_runs(false));
        let src = include_str!("sleep.rs");
        let new = &src[src.find("    pub fn new(data_dir: PathBuf, notify: Arc<dyn Fn() + Send + Sync>) -> Sleep {").unwrap()..];
        let new = &new[..new.find("\n    }\n").unwrap()];
        assert!(new.contains("if shelf_battery_guard_runs(cfg!(all(target_os = \"android\", feature = \"handheld\")))"), "{new}");
    }

    #[test]
    fn the_low_battery_guard_still_switches_off_with_the_screen_on_and_only_once() {
        let (dir, mut s, file) = test_sleep("guard");
        s.light(Ctx::default());
        s.auto_off = Some(crate::auto_off::Plan::new(0.0, 180, MIN));
        // Critical while a suspend is under way: nothing until it comes back.
        s.state = State::Deep;
        s.deep_seq = 1;
        s.tx.send(Msg::Battery(crate::low_battery::Alert::Critical(2))).unwrap();
        s.tick(Ctx::default());
        assert_eq!(s.state(), State::Deep);
        // The suspend failed: back in light sleep, the guard's power-off with the screen on ("Battery empty").
        s.tx.send(Msg::Woke { seq: 1, restored: false, hooks_us: None, volume_us: None }).unwrap();
        s.tick(Ctx::default());
        assert_eq!(s.state(), State::PoweringOff);
        s.screen_job.take().unwrap().join().unwrap();
        assert_eq!(level(&file), "120", "the guard shows what it does, as before");
        assert!(powered_off(&dir));
        // A switch-off after sleeping on top of it: nothing more.
        s.tx.send(Msg::SwitchOff { seq: 1, minutes: 180, watch: NOBODY }).unwrap();
        s.tick(Ctx::default());
        assert_eq!(std::fs::read_to_string(dir.join("powered-off")).unwrap().lines().count(), 1);
        assert_eq!(crate::auto_off::take_note(&dir), None, "the guard's power-off leaves no switch-off note");
        // 0.9 (#8): it leaves its own, so the next start says why the Pocket was off (red before: none).
        let said = crate::low_battery::take_empty_note(&dir).map(|n| n.text()).unwrap_or_default();
        assert!(said.starts_with(crate::low_battery::EMPTY_SAID), "{said:?}");
    }

    /// The critical reading came while a suspend was under way, the charger was plugged in
    /// before the Pocket came back: it used to switch off anyway on waking. Now a fresh look at the battery keeps it on.
    #[test]
    fn a_charger_plugged_in_after_the_critical_reading_keeps_the_pocket_on() {
        let (dir, mut s, _file) = test_sleep("guard-charger");
        let battery = dir.join("battery");
        std::fs::create_dir_all(&battery).unwrap();
        std::fs::write(battery.join("capacity"), "4").unwrap();
        std::fs::write(battery.join("status"), "Discharging").unwrap();
        s.battery_dir = battery.clone();
        s.light(Ctx::default());
        s.state = State::Deep;
        s.deep_seq = 1;
        s.tx.send(Msg::Battery(crate::low_battery::Alert::Critical(4))).unwrap();
        s.tick(Ctx::default());
        assert_eq!(s.state(), State::Deep);
        std::fs::write(battery.join("status"), "Charging").unwrap();
        s.tx.send(Msg::Woke { seq: 1, restored: false, hooks_us: None, volume_us: None }).unwrap();
        s.tick(Ctx::default());
        assert_ne!(s.state(), State::PoweringOff, "on the charger by the time it acts");
        assert!(!powered_off(&dir));
        assert!(s.battery_rearm.load(std::sync::atomic::Ordering::SeqCst), "the guard asks again once off the charger");
        // Unplugged again and critical again: then it switches off.
        std::fs::write(battery.join("status"), "Discharging").unwrap();
        s.tx.send(Msg::Battery(crate::low_battery::Alert::Critical(4))).unwrap();
        s.tick(Ctx::default());
        assert_eq!(s.state(), State::PoweringOff);
        if let Some(job) = s.screen_job.take() {
            job.join().unwrap();
        }
        assert!(powered_off(&dir));
        // The last words say what to do, not just "Switching off…".
        assert_eq!(s.overlay().as_deref(), Some(crate::low_battery::EMPTY_OFF_TEXT));
    }

    fn level(file: &Path) -> String {
        std::fs::read_to_string(file).unwrap().trim().to_string()
    }

    #[test]
    fn the_screen_comes_on_as_soon_as_the_system_is_back() {
        let (_dir, mut s, file) = test_sleep("resumed");
        let ctx = Ctx::default();
        s.light(ctx);
        assert_eq!((s.state(), level(&file).as_str()), (State::Light, "0"));
        assert!(!s.take_woke());
        // As `deep` leaves it while its worker suspends (the worker itself isn't started here).
        s.state = State::Deep;
        s.deep_seq = 7;
        // News of an earlier deep sleep (overtaken): nothing happens.
        s.tx.send(Msg::Resumed { seq: 6, at_us: 1 }).unwrap();
        s.tick(ctx);
        assert_eq!((s.state(), level(&file).as_str()), (State::Deep, "0"));
        // The system is back, ROCKNIX's wake hooks still run: awake now, screen on, the app draws a frame.
        s.tx.send(Msg::Resumed { seq: 7, at_us: crate::trace::now_us() }).unwrap();
        s.tick(ctx);
        assert_eq!(s.state(), State::Awake);
        s.screen_job.take().unwrap().join().unwrap();
        assert_eq!(level(&file), "120");
        assert!(s.take_woke() && !s.take_woke(), "once");
        // A hook turns the backlight off; then the worker ends: on again, still awake, no second wake.
        std::fs::write(&file, "0").unwrap();
        s.tx.send(Msg::Woke { seq: 7, restored: true, hooks_us: Some(crate::trace::now_us()), volume_us: None }).unwrap();
        s.tick(ctx);
        s.screen_job.take().unwrap().join().unwrap();
        assert_eq!((s.state(), level(&file).as_str()), (State::Awake, "120"));
        assert!(!s.take_woke());
    }

    #[test]
    fn a_failed_suspend_stays_dark_and_nothing_comes_on() {
        let (_dir, mut s, file) = test_sleep("failed");
        s.light(Ctx::default());
        s.state = State::Deep;
        s.deep_seq = 1;
        s.tx.send(Msg::Woke { seq: 1, restored: false, hooks_us: None, volume_us: None }).unwrap();
        s.tick(Ctx::default());
        assert_eq!((s.state(), level(&file).as_str()), (State::Light, "0"));
        assert!(s.screen_job.is_none() && !s.take_woke());
        s.wake_light("test");
        s.screen_job.take().unwrap().join().unwrap();
    }

    #[test]
    fn a_screen_off_after_a_screen_on_wins() {
        let dir = TestDir::new("sleep-gen");
        let file = dir.join("brightness");
        std::fs::write(&file, "0").unwrap();
        let mut sys = System::new(Some(dir.to_path_buf()), "false".into(), false);
        sys.dark_file = dir.join("dark-note");
        // The screen-on thread waits for the lock; meanwhile the device goes dark again (what `screen_off` does first).
        let turn = sys.screen_lock.lock().unwrap();
        let job = sys.screen_on_soon(Some(90)).unwrap();
        sys.screen_gen.fetch_add(1, Ordering::SeqCst);
        drop(turn);
        job.join().unwrap();
        assert_eq!(level(&file), "0", "it stays dark");
        // Without one, it comes on.
        sys.screen_on_soon(Some(90)).unwrap().join().unwrap();
        assert_eq!(level(&file), "90");
    }

    #[test]
    fn backlight_recovery_without_a_note_lights_each_panel_range() {
        // Brick, H700 and pocket use different raw ranges; all must show a
        // usable picture after restart even when the previous process lost its note.
        for (name, max) in [("brick", 255u32), ("h700", 100), ("pocket", 4095)] {
            let (_dir, s, file) = test_sleep(name);
            std::fs::write(file.parent().unwrap().join("max_brightness"), max.to_string()).unwrap();
            for note in [None, Some("0"), Some("broken")] {
                let _ = std::fs::remove_file(&s.sys.dark_file);
                if let Some(note) = note { std::fs::write(&s.sys.dark_file, note).unwrap(); }
                std::fs::write(&file, "0").unwrap();
                s.sys.recover();
                let raw: u32 = level(&file).parse().unwrap();
                assert!(raw > 0 && raw <= max, "{name}: restart left the picture dark ({note:?})");
            }
        }
    }

    #[test]
    fn backlight_wake_without_a_saved_level_shows_the_menu() {
        let (_dir, mut s, file) = test_sleep("lost-level");
        std::fs::write(file.parent().unwrap().join("max_brightness"), "255").unwrap();
        // A restored dark panel, with neither this new process nor its note
        // remembering the level. A normal button wake still needs a picture.
        std::fs::write(&file, "0").unwrap();
        s.light(Ctx::default());
        assert!(s.wake_from_light("test button"));
        s.screen_job.take().unwrap().join().unwrap();
        assert_eq!(s.state(), State::Awake);
        assert!(level(&file).parse::<u32>().unwrap() > 0, "awake must have a visible menu");
    }

    #[test]
    fn backlight_awake_wake_repairs_a_panel_left_dark() {
        let (_dir, mut s, file) = test_sleep("awake-dark");
        std::fs::write(&file, "0").unwrap();
        assert!(s.wake_from_light("remote wake"));
        s.screen_job.take().unwrap().join().unwrap();
        assert!(level(&file).parse::<u32>().unwrap() > 0);
        assert!(!s.wake_from_light("already visible"));
    }

    #[test]
    fn backlight_write_failure_keeps_the_level_for_the_next_wake() {
        let (_dir, s, file) = test_sleep("write-failed");
        std::fs::write(&s.sys.dark_file, "120").unwrap();
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        s.sys.screen_on_now(None);
        assert_eq!(level(&s.sys.dark_file), "120", "a failed write must keep the player's level");
        std::fs::remove_dir(&file).unwrap();
        std::fs::write(&file, "0").unwrap();
        s.sys.recover();
        assert_eq!(level(&file), "120");
        assert!(!s.sys.dark_file.exists());
    }

    #[test]
    fn backlight_probe_wake_preserves_the_owners_dark_note() {
        let (dir, mut owner, file) = test_sleep("owner-note");
        owner.light(Ctx::default());
        let mut probe = System::new(Some(file.parent().unwrap().into()), "false".into(), false);
        probe.dark_file = dir.join("probe-note");
        std::fs::write(&probe.dark_file, "3").unwrap();
        probe.screen_on_now(None);
        assert_eq!(level(&owner.sys.dark_file), "120", "private wake must keep the owner's restart level");
        std::fs::write(&file, "0").unwrap();
        owner.sys.recover();
        assert_eq!(level(&file), "120", "the owner returns at the player's brightness");
    }

    #[test]
    fn pocket_core_games_know_their_auto_state() {
        let g = Game::new("gbc", "uCity", Path::new("/storage/roms/gbc/uCity.gbc"), "pocket-core", Some(42));
        assert_eq!(
            g.kind,
            GameKind::PocketCore {
                auto_state: PathBuf::from("/storage/roms/savestates/gbc/uCity.pstate.auto.z")
            }
        );
        assert_eq!(Game::new("n64", "x", Path::new("/r/x.z64"), "retroarch", None).kind, GameKind::RetroArch);
    }

    #[test]
    fn power_sleep_works_shortly_after_wake_while_immediate_bounce_is_ignored() {
        let (_dir, mut s, _) = test_sleep("wake-guard-resleep");
        s.force_power_key = true;
        s.light(Ctx::default());
        s.wake_light("Power");
        assert_eq!(s.state(), State::Awake);
        // Immediate bounce within WAKE_GUARD is still swallowed and does not re-sleep.
        s.woke_at = Some(Instant::now() - Duration::from_millis(150));
        assert!(press(&mut s, Button::Power));
        assert_eq!(s.state(), State::Awake, "immediate wake bounce must not sleep");
        // An intentional short press shortly after waking (past WAKE_GUARD, well under 1.5 s) sleeps cleanly.
        s.woke_at = Some(Instant::now() - Duration::from_millis(700));
        assert!(press(&mut s, Button::Power));
        assert_eq!(s.state(), State::Deep, "intentional power press shortly after wake must sleep");
    }

    #[test]
    fn own_suspend_finishing_before_watcher_poll_does_not_trigger_external_wake() {
        let mut base = 10.0;
        // Our own suspend slept 30 s, updated own_asleep to 40.0, and cleared own=false before the watcher woke.
        assert_eq!(watcher_external_wake(&mut base, 40.0, false, 40.0), None);
        assert_eq!(base, 40.0);
        // A real external suspend afterwards still triggers ExternalWake.
        assert_eq!(watcher_external_wake(&mut base, 52.0, false, 40.0), Some(12.0));
        assert_eq!(base, 52.0);
    }

    #[test]
    fn suspend_probe_falls_back_to_debugfs_suspend_stats() {
        let dir = TestDir::new("debug-suspend-stats");
        let missing = dir.join("no-power-stats");
        let debug = dir.join("suspend_stats");
        std::fs::write(&debug, "success: 4\nfail: 1\nfailed_freeze: 0\n").unwrap();
        let before = SuspendProbe::at(&missing, &debug);
        assert_eq!(before.stats, Some((4, 1)));
        std::fs::write(&debug, "success: 5\nfail: 1\nfailed_freeze: 0\n").unwrap();
        let after = SuspendProbe::at(&missing, &debug);
        assert_eq!(suspend_outcome(before, after, None), Some(true));
    }

    /// Headphones at 65 % before the sleep, not back yet after it: PaperPlaneOS has written the speaker's own level by then.
    #[cfg(all(target_os = "linux", feature = "brick"))]
    #[test]
    fn paperplane_keeps_the_level_its_own_suspend_wrote() {
        crate::paperplane::check_hosts(|h| assert_eq!(writes_its_own_volume(), h == "paperplane", "{h}"));
    }

    #[test]
    fn deep_sequence_closes_ui_audio_before_every_suspend() {
        struct AudioOrderSteps {
            events: Vec<&'static str>,
            suspends: usize,
            clock: f64,
        }
        impl DeepSteps for AudioOrderSteps {
            fn save(&mut self) -> Saved { self.events.push("save"); Saved::NoGame }
            fn volume(&mut self) -> Option<(u32, bool)> { None }
            fn set_volume(&mut self, _: (u32, bool), _: bool) {}
            fn close_ui_audio(&mut self) { self.events.push("close_ui_audio"); }
            fn suspend(&mut self, _: SuspendOrigin, _: Watch) -> SuspendResult {
                self.events.push("suspend");
                self.suspends += 1;
                self.clock += if self.suspends == 1 { 60.0 } else { 10.0 };
                SuspendResult::Slept
            }
            fn resumed(&mut self) { self.events.push("resumed"); }
            fn wait_for_hooks(&mut self) {}
            fn done(&mut self, _: bool) { self.events.push("done"); }
            fn clock(&mut self) -> f64 { self.clock }
            fn alarm(&mut self, _: Option<u64>) {}
            fn power_presses(&mut self) -> u64 { 0 }
            fn lid_opens(&mut self) -> u64 { 0 }
            fn lid_closed(&mut self) -> Option<bool> { None }
            fn settle(&mut self) {}
            fn power(&mut self) -> Option<crate::low_battery::Level> {
                // On charger at the first auto-off alarm -> re-suspends once.
                Some(crate::low_battery::Level { percent: 80, external_power: true })
            }
            fn wall_offset(&mut self) -> f64 { 0.0 }
            fn shutting_down(&mut self) -> bool { false }
            fn pause(&mut self, _: Duration) {}
            fn switch_off(&mut self, _: crate::auto_off::Plan, _: Watch) {}
        }

        let mut steps = AudioOrderSteps { events: Vec::new(), suspends: 0, clock: 100.0 };
        let plan = crate::auto_off::Plan::new(100.0, 1, 60.0);
        run_sequence(&mut steps, Some(plan), SuspendOrigin::PowerKey);
        assert_eq!(steps.suspends, 2, "expected initial suspend and charger re-suspend");
        let close_positions: Vec<usize> = steps.events.iter().enumerate()
            .filter_map(|(i, e)| (*e == "close_ui_audio").then_some(i))
            .collect();
        let suspend_positions: Vec<usize> = steps.events.iter().enumerate()
            .filter_map(|(i, e)| (*e == "suspend").then_some(i))
            .collect();
        assert_eq!(close_positions.len(), 2, "UI audio must close before every suspend: {:?}", steps.events);
        assert_eq!(suspend_positions.len(), 2);
        for (c, s) in close_positions.iter().zip(suspend_positions.iter()) {
            assert_eq!(*c + 1, *s, "close_ui_audio must run immediately before suspend: {:?}", steps.events);
        }
    }

    #[test]
    fn watcher_skips_volume_polling_on_brick_card_and_during_own_suspend() {
        let start = Instant::now();
        let later = start + Duration::from_secs(30);

        // Standalone Brick card: never polls pactl and never restores a PipeWire sink volume.
        let mut base = 10.0;
        let mut checked = start;
        let last = AtomicU32::new(75);
        let mut polls = 0usize;
        let mut wakes = Vec::new();
        watcher_tick(
            &mut base, 10.0, false, 0.0, false, &mut checked, later, &last,
            |d, v| wakes.push((d, v)),
            || { polls += 1; Some((50, false)) },
        );
        assert_eq!(polls, 0, "standalone Brick card must not fork pactl every 15 s");
        watcher_tick(
            &mut base, 25.0, false, 0.0, false, &mut checked, later, &last,
            |d, v| wakes.push((d, v)),
            || { polls += 1; Some((50, false)) },
        );
        assert_eq!(wakes, vec![(15.0, None)], "standalone Brick card must not restore PipeWire volume on wake");

        // During our own suspend: never polls pactl concurrently with suspending audio.
        let mut base2 = 10.0;
        let mut checked2 = start;
        let last2 = AtomicU32::new(u32::MAX);
        let mut polls2 = 0usize;
        watcher_tick(
            &mut base2, 10.0, true, 0.0, true, &mut checked2, later, &last2,
            |_, _| panic!("own suspend must not fire external wake"),
            || { polls2 += 1; Some((70, false)) },
        );
        assert_eq!(polls2, 0, "watcher must not poll pactl while own suspend is active");

        // Awake on a PipeWire device: polls once per 15 s and passes saved volume to external wake.
        let mut wakes2 = Vec::new();
        watcher_tick(
            &mut base2, 10.0, false, 0.0, true, &mut checked2, later, &last2,
            |d, v| wakes2.push((d, v)),
            || { polls2 += 1; Some((70, false)) },
        );
        assert_eq!(polls2, 1);
        watcher_tick(
            &mut base2, 20.0, false, 0.0, true, &mut checked2, later + Duration::from_secs(2), &last2,
            |d, v| wakes2.push((d, v)),
            || { polls2 += 1; Some((70, false)) },
        );
        assert_eq!(wakes2, vec![(10.0, Some((70, false)))]);
    }

    /// The watcher asked `pactl` twice every 15 s on every host but the standalone Brick. Without PipeWire those are shell
    /// scripts whose answer nothing could use: the stand-ins set no volume after a wake.
    #[cfg(all(target_os = "linux", feature = "brick"))]
    #[test]
    fn the_watcher_starts_pactl_only_where_pipewire_runs() {
        const CHILD: &str = "POCKETUI_TEST_WATCHER_HOST";
        if let Some(dir) = std::env::var_os(CHILD) {
            let start = Instant::now();
            let (mut base, mut checked, last) = (10.0, start, AtomicU32::new(u32::MAX));
            let mut wakes = Vec::new();
            for turn in 1..=4 {
                watcher_tick(
                    &mut base, 10.0, false, 0.0, watcher_keeps_volume(), &mut checked, start + Duration::from_secs(16 * turn), &last,
                    |d, v| wakes.push((d, v)), sink_volume,
                );
            }
            watcher_tick(
                &mut base, 30.0, false, 0.0, watcher_keeps_volume(), &mut checked, start + Duration::from_secs(80), &last,
                |d, v| wakes.push((d, v)), sink_volume,
            );
            let asked = std::fs::read_to_string(Path::new(&dir).join("pactl.log")).unwrap().lines().count();
            let pipewire = std::env::var_os("POCKETUI_HOST").is_none();
            assert_eq!(asked, if pipewire { 8 } else { 0 }, "programs started in a minute");
            assert_eq!(wakes, vec![(20.0, pipewire.then_some((40, false)))], "PipeWire's volume comes back after a foreign suspend");
            return;
        }
        for host in [None, Some("baseos"), Some("darkos")] {
            let dir = crate::testutil::TestDir::new("watcher-host");
            let log = dir.join("pactl.log");
            std::fs::write(&log, "").unwrap();
            crate::testutil::write_executable(
                &dir.join("pactl"),
                format!("#!/bin/sh\necho \"$1\" >>'{}'\ncase \"$1\" in get-sink-volume) echo 'Volume: front-left: 26214 / 40% / 0 dB' ;; *) echo 'Mute: no' ;; esac\n", log.display()),
            );
            let mut cmd = Command::new(std::env::current_exe().unwrap());
            cmd.args(["sleep::tests::the_watcher_starts_pactl_only_where_pipewire_runs", "--exact", "--nocapture"])
                .env(CHILD, &*dir)
                .env("POCKETUI_DEVICE", "rg35xx-plus")
                .env("BASEOS_STATE", &*dir)
                .env("PATH", format!("{}:{}", dir.display(), std::env::var("PATH").unwrap_or_default()))
                .env_remove("POCKETUI_HOST");
            if let Some(host) = host {
                cmd.env("POCKETUI_HOST", host);
            }
            let out = cmd.output().unwrap();
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && stdout.contains("1 passed"), "{host:?}: {stdout}{}", String::from_utf8_lossy(&out.stderr));
        }
    }

    /// Pocket TV's `screensaver_hold` holds ONLY the idle screen-off transition while within its capped budget,
    /// without resetting `last_input`. The instant the 10-minute battery cap (or < 20 % low battery) clears
    /// `screensaver_hold`, `Sleep::tick` immediately enters `State::Light` and proceeds to `State::Deep`.
    #[test]
    fn screensaver_hold_caps_wake_budget_and_enters_light_then_deep_sleep_immediately_after() {
        use crate::pocket_tv::{Candidate, Mode, Place, Playlist, PocketTv, PocketTvConfig, StopReason, Tick};

        let (_dir, mut s, file) = test_sleep("pocket-tv-budget");
        s.timers.light_after = Some(Duration::from_secs(120));
        s.timers.deep_after = Some(Duration::from_secs(120));

        let cands = vec![
            Candidate { system: "snes".into(), name: "Chrono Trigger".into(), path: PathBuf::from("/roms/snes/ct.sfc"), played: false, kid_allowed: true, hidden: false },
            Candidate { system: "gba".into(), name: "Advance Wars".into(), path: PathBuf::from("/roms/gba/aw.gba"), played: false, kid_allowed: true, hidden: false },
        ];
        let t0 = Instant::now();
        let cfg = PocketTvConfig { mode: Mode::Always, delay_secs: 120, battery_cap_mins: 10, ..PocketTvConfig::default() };
        let mut tv = PocketTv::new(cfg, t0);
        let place = Place { charging: false, battery_percent: Some(75), free_shelf: true, has_games: true, reduced_motion: true };

        // At 120 s idle: Pocket TV enters first, raising `screensaver_hold` before `sleep.tick`.
        let t_enter = t0 + Duration::from_secs(120);
        assert!(matches!(tv.tick(t_enter, place, || Playlist::build(&cands, false, cfg.pool, 1)), Tick::Entered { .. }));
        let hold_now = tv.active_and_within_budget(t_enter, place.charging, place.battery_percent);
        assert!(hold_now);

        // Simulate Sleep's idle timer already past 120 s while `screensaver_hold` is true: stays Awake!
        s.timers.last_input = Instant::now() - Duration::from_secs(125);
        s.tick(Ctx { screensaver_hold: hold_now, ..Ctx::default() });
        assert_eq!((s.state(), level(&file).as_str()), (State::Awake, "120"), "screensaver_hold keeps screen awake within budget");

        // At 10 min battery cap: Pocket TV stops, `screensaver_hold` drops to false, and Sleep IMMEDIATELY enters Light!
        let t_cap = t_enter + Duration::from_secs(600);
        assert_eq!(tv.tick(t_cap, place, || Playlist::build(&cands, false, cfg.pool, 1)), Tick::Stopped(StopReason::BudgetExpired));
        let hold_after = tv.active_and_within_budget(t_cap, place.charging, place.battery_percent);
        assert!(!hold_after);
        s.tick(Ctx { screensaver_hold: hold_after, ..Ctx::default() });
        assert_eq!((s.state(), level(&file).as_str()), (State::Light, "0"), "light sleep fires immediately once budget expires");

        // After `sleep_after` (2 min) in Light: proceeds cleanly to Deep sleep!
        s.timers.light_since = Some(Instant::now() - Duration::from_secs(125));
        s.tick(Ctx { screensaver_hold: false, ..Ctx::default() });
        assert_eq!(s.state(), State::Deep, "deep sleep follows light sleep reliably");
    }

    /// Power key, clamshell lid, RG Rotate swivel, and critical battery MUST ALWAYS win immediately even when
    /// `Ctx::screensaver_hold` is true (never blocked like `Ctx::busy`).
    #[test]
    fn screensaver_hold_never_blocks_power_key_lid_swivel_or_critical_battery() {
        let hold = Ctx { screensaver_hold: true, ..Ctx::default() };

        // 1. Power button short press sleeps immediately.
        let (_dir, mut s, file) = test_sleep("pocket-tv-power");
        s.force_power_key = true;
        assert!(s.on_pad(&PadEvent::Button { button: Button::Power, pressed: true, source: 0 }, hold));
        assert!(s.on_pad(&PadEvent::Button { button: Button::Power, pressed: false, source: 0 }, hold));
        assert_eq!((s.state(), level(&file).as_str()), (State::Deep, "0"), "Power button overrides screensaver_hold immediately");

        // 2. Clamshell lid close suspends immediately (not held in Light like Ctx::busy).
        let (_dir, mut s, _) = test_sleep("pocket-tv-lid");
        s.force_power_key = true;
        assert!(s.on_pad(&lid(true), hold));
        assert_eq!((s.state(), s.deep_origin, s.lid_held), (State::Deep, Some(SuspendOrigin::Lid), false), "lid close overrides screensaver_hold immediately");

        // 3. RG Rotate swivel close sleeps immediately once settled (swivel_held ignores screensaver_hold).
        let (_dir, mut s, file) = swivel_sleep_test("pocket-tv-swivel", Swivel::Sleep);
        assert!(s.on_pad(&lid(true), hold));
        s.swivel_due = Some(Instant::now() - Duration::from_millis(1));
        s.tick(hold);
        assert_eq!((s.state(), level(&file).as_str()), (State::Light, "0"), "swivel close overrides screensaver_hold immediately");

        // 4. Critical battery shuts down immediately despite screensaver_hold.
        let (dir, mut s, _) = test_sleep("pocket-tv-critical-battery");
        let battery = dir.join("battery");
        std::fs::create_dir_all(&battery).unwrap();
        std::fs::write(battery.join("capacity"), "2\n").unwrap();
        std::fs::write(battery.join("status"), "Discharging\n").unwrap();
        s.battery_dir = battery;
        s.tx.send(Msg::Battery(crate::low_battery::Alert::Critical(2))).unwrap();
        s.tick(hold);
        assert_eq!(s.state(), State::PoweringOff, "critical battery overrides screensaver_hold immediately");
    }

    /// When `screen_off` (60 s) is shorter than Pocket TV's `delay_secs` (120 s), `screen_off` fires at 60 s while
    /// Pocket TV is still idle, so the user's shorter screen-off preference always wins.
    #[test]
    fn shorter_screen_off_wins_before_pocket_tv_enters() {
        use crate::pocket_tv::{Candidate, Mode, Place, Playlist, PocketTv, PocketTvConfig, Tick};

        let (_dir, mut s, file) = test_sleep("pocket-tv-short-screen-off");
        s.timers.light_after = Some(Duration::from_secs(60));
        let t0 = Instant::now();
        let cfg = PocketTvConfig { mode: Mode::Always, delay_secs: 120, ..PocketTvConfig::default() };
        let mut tv = PocketTv::new(cfg, t0);
        let cands = vec![
            Candidate { system: "snes".into(), name: "Chrono Trigger".into(), path: PathBuf::from("/roms/snes/ct.sfc"), played: false, kid_allowed: true, hidden: false },
        ];
        let place = Place { charging: false, battery_percent: Some(80), free_shelf: true, has_games: true, reduced_motion: true };

        // At 60 s: Pocket TV is still waiting until 120 s, so `screensaver_hold` is false.
        let t60 = t0 + Duration::from_secs(60);
        assert_eq!(tv.tick(t60, place, || Playlist::build(&cands, false, cfg.pool, 1)), Tick::WaitUntil(t0 + Duration::from_secs(120)));
        assert!(!tv.active_and_within_budget(t60, false, Some(80)));

        // Sleep fires Light sleep at 60 s; free_shelf becomes false (state != Awake), so Pocket TV never enters at 120 s.
        s.timers.last_input = Instant::now() - Duration::from_secs(61);
        s.tick(Ctx { screensaver_hold: false, ..Ctx::default() });
        assert_eq!((s.state(), level(&file).as_str()), (State::Light, "0"));

        let dark_place = Place { free_shelf: s.state() == State::Awake, ..place };
        assert_eq!(tv.tick(t0 + Duration::from_secs(120), dark_place, || Playlist::build(&cands, false, cfg.pool, 1)), Tick::Idle);
        assert!(!tv.is_active());
    }
}
