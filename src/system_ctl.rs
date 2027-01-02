//! The system controls the quick settings and the OSD need: brightness, volume, Wi-Fi, Bluetooth,
//! battery, time zone, network time and power. Everything goes through ROCKNIX's own mechanisms:
//!
//! | what | ROCKNIX |
//! |---|---|
//! | brightness | `/sys/class/backlight/*/brightness` (raw, max in `max_brightness`); `brightness set N` also stores `display.brightness`. Steps are 5 %, minimum 5 %. |
//! | volume | `pactl get-sink-volume @DEFAULT_SINK@` and `get-sink-mute` to read; `volume N` sets the default sink and stores `audio.volume` |
//! | Wi-Fi | `wifictl enable\|disable` (`rfkill unblock\|block wifi`), then `nmcli radio wifi on` if NetworkManager's own switch is off; read back from `/sys/class/rfkill` and `nmcli radio wifi`; `wifi.enabled` in system.cfg only once the radio really changed (`net_state`) |
//! | Bluetooth | `rocknix-bluetooth enable\|disable` (starts or stops bluetooth.service and the agent, stores `controllers.bluetooth.enabled`) |
//! | battery | `/sys/class/power_supply/`: system battery capacity and status, checked against input supplies |
//! | time zone | `steamos-set-timezone <zone>`: `system.timezone`, `/storage/.cache/timezone`, `tz-data.service`, `timedatectl` |
//! | network time | systemd-timesyncd; `timedatectl show` for the state, restarting the service syncs again |
//! | date and time by hand | `clock_settime` and the RTC's `RTC_SET_TIME` (`manual_time`); network time stays on and wins later |
//! | power | `systemctl suspend\|poweroff\|reboot` |
//!
//! On affected H700 UCM, `h700_volume` also follows the sink to the physical speaker DAC and switches.
//!
//! `Hw` is the seam: `RealHw` talks to the system, `MockHw` keeps the values in memory, and `AutoHw` takes
//! the real one for each control the machine actually has and the mock for the rest. So the virtual device
//! (no backlight, no radios, no battery, no systemd) still shows a working quick settings panel.
//! `POCKETUI_MOCK=1` forces the mock for everything (desktop preview).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};

use crate::net_state::{Cause, Radio};
use crate::timezone;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Charge {
    Charging,
    Discharging,
    Full,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Battery {
    pub percent: u8,
    pub charge: Charge,
}

impl Battery {
    /// "78 %", "78 %, charging", "Full"; "58%, plugged in" when the kernel says Full below
    /// [`FULL_FROM`](crate::battery::FULL_FROM) (charging stopped early).
    pub fn label(&self) -> String {
        match self.charge {
            Charge::Charging => format!("{}%, charging", self.percent),
            Charge::Full if self.percent < crate::battery::FULL_FROM => format!("{}%, plugged in", self.percent),
            Charge::Full => "Full".into(),
            Charge::Discharging => format!("{}%", self.percent),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NtpState {
    /// The clock was set from a time server.
    Synced,
    /// Network time is on, but no server has answered yet (no network, or just started).
    Waiting,
    Off,
    Unknown,
}

/// What setting the clock by hand did (`Hw::set_clock`).
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ClockSet {
    /// The system clock and the hardware clock: it stays after a restart.
    Saved,
    /// Only the system clock: the RTC refused (the reason, for the log). Right until the next start.
    ClockOnly(String),
    /// The mock: nothing was changed (virtual device, tests).
    Mock,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum PowerAction {
    Sleep,
    PowerOff,
    Reboot,
    /// Restart into the bootloader's fastboot screen (`systemctl reboot --reboot-argument=bootloader`).
    /// Only where the kernel's reboot-mode for the PMIC knows `bootloader` (`Hw::boot_menu_supported`).
    RebootBootloader,
    /// Not the system's: only pocket-ui starts afresh (the power menu's Restart pocket-ui). The game is saved and quit
    /// first (`Sleep::shut_down`), then pocket-ui ends with exit code 0 and its launcher starts it again
    /// (deploy/run-pocket-ui.sh). No `systemctl` behind it: `argv` is empty and `Hw::power` refuses it.
    RestartUi,
}

impl PowerAction {
    /// The `systemctl` arguments that do it (none for `RestartUi`).
    pub fn argv(self) -> &'static [&'static str] {
        match self {
            PowerAction::Sleep => &["suspend"],
            PowerAction::PowerOff => &["poweroff"],
            PowerAction::Reboot => &["reboot"],
            PowerAction::RebootBootloader => &["reboot", "--reboot-argument=bootloader"],
            PowerAction::RestartUi => &[],
        }
    }
}

/// Brightness never goes below this (ROCKNIX's own floor: a black screen cannot be undone without a display).
pub const MIN_BRIGHTNESS: u8 = 5;
pub const STEP: u8 = 5;

/// The levels a fine-stepped device (`volume_step`) goes through above silence: 5 % steps from 50 % up (2.7 dB there,
/// 1.3 dB at the top), below that about 3 dB a step (never more than 3.5 dB from 10 % up) on PipeWire's cubic curve
/// (dB = 60 log10(volume)); under 10 % (-60 dB and quieter) whole percents, 5 % (-78 dB) the last level before silence.
const FINE_LEVELS: [u8; 30] = [5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 16, 18, 20, 22, 25, 28, 32, 36, 40, 45, 50, 55, 60, 65, 70, 75, 80, 85, 90, 95];

/// The volume one press moves `v` to (`dir` +1 louder, -1 quieter). Normally 5 %. With `fine` (the RG556, 27.11.2026,
/// "+/- jumps much too far"), the next of `FINE_LEVELS` (or 100 or silence): never more than about 3 dB a press. The curve
/// itself stays PipeWire's one software volume on the sink with a fixed codec gain (as on H700, docs/H700-VOLUME.md);
/// only the presses get finer where 5 % is a big jump in dB.
pub fn volume_step(v: u8, dir: i32, fine: bool) -> u8 {
    let v = v.min(100);
    if !fine {
        return (v as i32 + dir * STEP as i32).clamp(0, 100) as u8;
    }
    match dir.signum() {
        1 => FINE_LEVELS.iter().copied().find(|&l| l > v).unwrap_or(100),
        -1 => FINE_LEVELS.iter().copied().rev().find(|&l| l < v).unwrap_or(0),
        _ => v,
    }
}

pub trait Hw: Send + Sync {
    /// 5..=100; `None` if the machine has no backlight.
    fn brightness(&self) -> Option<u8>;
    /// Moves the backlight now. Does not store anything: see `persist_brightness`.
    fn set_brightness(&self, pct: u8);
    /// Stores the level for the next start (runs ROCKNIX's `brightness set`; slow, call it once the level has settled).
    fn persist_brightness(&self, pct: u8);
    fn volume(&self) -> Option<u8>;
    /// Android media volume steps (`index, max, muted`); `None` on Linux/Brick where volume is a percentage.
    fn volume_levels(&self) -> Option<crate::volume_steps::Levels> {
        None
    }
    /// Sets Android's media volume directly to step `index`; no-op where `volume_levels` is `None`.
    fn set_volume_index(&self, _index: u32) {}
    /// Whether the output is muted (the volume stays where it was); `None` where that can't be asked. A process, like
    /// `volume`: call it from a worker.
    fn muted(&self) -> Option<bool> {
        None
    }
    /// Sets the volume and stores it (ROCKNIX's `volume N`; slow, call it from a worker).
    fn set_volume(&self, pct: u8);
    /// Where the sound goes (speaker, wired jack, Bluetooth …): processes, so call it from a worker. `None` where that
    /// can't be asked.
    fn sound(&self) -> Option<crate::audio_route::Sound> {
        None
    }
    /// Whether asking for the volume or mute starts programs that have nothing new to tell while nobody changes them: a
    /// host without PipeWire whose level is in no file. Regular looks leave both out there (`quick::poll_all`).
    fn volume_is_costly(&self) -> bool {
        false
    }
    /// Whether the Wi-Fi radio lets traffic through (rfkill soft and hard block); `None` if the machine has no radio.
    fn wifi(&self) -> Option<bool>;
    /// The radio as it really is: rfkill's soft and hard block, and NetworkManager's own switch.
    fn wifi_radio(&self) -> Radio {
        match self.wifi() {
            Some(true) => Radio::On,
            Some(false) => Radio::Off(Cause::Soft),
            None => Radio::Absent,
        }
    }
    /// Switches the radio and waits until it has really changed (read back), or says why not. Stores nothing: the wish
    /// (`persist_wifi`) follows only after a switch that worked. Slow: call it from a worker.
    fn set_wifi(&self, on: bool) -> Result<(), String>;
    /// `wifi.enabled` in system.cfg: what the player asked for. `None` where it can't be read.
    fn wifi_wanted(&self) -> Option<bool> {
        None
    }
    /// Stores `wifi.enabled`; false when that did not work.
    fn persist_wifi(&self, _on: bool) -> bool {
        true
    }
    fn bluetooth(&self) -> Option<bool>;
    /// Can take a few seconds (the Bluetooth agent has to start).
    fn set_bluetooth(&self, on: bool);
    fn battery(&self) -> Option<Battery>;
    fn timezone(&self) -> Option<String>;
    /// Whether the system's zone was chosen by someone (ROCKNIX stores `system.timezone` in system.cfg when it is). A
    /// zone nobody chose is the image's default (New York), no sign of where the player is: the first-run wizard
    /// must not call it "already set".
    fn timezone_chosen(&self) -> bool {
        true
    }
    /// A handheld already set up: the zone it has now is the owner's, whatever it is (`timezone_chosen` true from here
    /// on), so that nothing outside a fresh card's first start ever re-guesses it. Called once the first start is done
    /// and at every start of a set-up handheld; cheap when there is nothing to do.
    fn keep_zone_as_chosen(&self) {}
    fn set_timezone(&self, zone: &str) -> Result<(), String>;
    fn zones(&self) -> Vec<String>;
    /// The offset of `zone` from UTC in seconds at the Unix time `at`.
    fn zone_offset(&self, zone: &str, at: i64) -> Option<i32>;
    /// What the Wi-Fi chip's regulatory domain says: the output of `iw reg get`. Read-only; `None` where `iw` is missing.
    fn regdomain(&self) -> Option<String> {
        None
    }
    /// A text file of the zoneinfo folder (`zone.tab`, `iso3166.tab`), for the first start's guess.
    fn zoneinfo_file(&self, _name: &str) -> Option<String> {
        None
    }
    fn ntp(&self) -> NtpState;
    /// Asks the time service to ask a server again.
    fn sync_time(&self);
    /// Sets the system clock and the hardware clock to `unix` (UTC), chosen by hand (Settings › System › Advanced › Time › Date
    /// and time). Network time is left as it is. A syscall and an ioctl: call it from a worker.
    fn set_clock(&self, unix: i64) -> Result<ClockSet, String>;
    /// ROCKNIX was started from RAM (`fastboot boot`): a reboot goes back to Android.
    fn ram_booted(&self) -> bool;
    /// `reboot bootloader` leads to the fastboot screen: the kernel's reboot-mode has a `bootloader` entry.
    fn boot_menu_supported(&self) -> bool;
    fn power(&self, action: PowerAction) -> Result<(), String>;
}

// ---------------------------------------------------------------------------------------------------
// The real system

pub struct RealHw {
    root: PathBuf,
    /// How long a switch of the Wi-Fi radio waits for the system to follow before it says it did not work.
    settle: std::time::Duration,
    /// NetworkManager's radio switch as last read, and when (`nmcli radio wifi` is a process: not at every look).
    nm_radio: Mutex<Option<(std::time::Instant, Option<bool>)>>,
}

/// How long a read of NetworkManager's radio switch is trusted.
const NM_RADIO_KEPT: std::time::Duration = std::time::Duration::from_secs(8);

/// The RTC device the clock set by hand is written to, under `root`: `rtc0`, or the H700's `rtc1` (`rtc::time_device`).
fn rtc_device(root: &Path) -> PathBuf {
    crate::rtc::time_device(&root.join("sys/class/rtc"), &root.join("dev"))
}

fn read(p: &Path) -> Option<String> {
    std::fs::read_to_string(p).ok().map(|s| s.trim().to_string())
}

/// The zone name kept on the card: a plain file of at most 64 bytes, as the start scripts write it. Anything else
/// (a pipe, a file grown large) is no name and is not read.
#[cfg(feature = "brick")]
fn kept_zone(path: &Path) -> Option<String> {
    use std::io::Read;
    const MOST: u64 = 64;
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MOST {
        return None;
    }
    let mut name = String::new();
    std::fs::File::open(path).ok()?.take(MOST).read_to_string(&mut name).ok()?;
    Some(name.trim().to_string()).filter(|name| !name.is_empty())
}

/// How long a quick query or setter (`brightness`, `volume`, `pactl`, `iw`, `timedatectl show`, `systemctl is-active`)
/// may take. They answer in milliseconds; a helper stuck on a hung bus (29.11.2026, RG556: a hung PMIC) costs this,
/// not the caller's thread for good.
const QUICK: Duration = crate::proc::HELPER;
/// How long a service restart or the power-command fallback may take before it counts as failed.
const SERVICE: Duration = Duration::from_secs(30);
/// Each step of a time zone change. The setter runs on the UI thread (Quick settings, first start): three steps at
/// most 30 s together, never a minute and a half.
const ZONE_STEP: Duration = Duration::from_secs(10);
/// `rocknix-bluetooth enable|disable` (a worker): it waits for BlueZ and then starts the pairing agent, so a slow
/// BlueZ start must not be cut before the agent.
const BLUETOOTH: Duration = Duration::from_secs(60);

/// Runs a command under `timeout`, true if it started and exited with 0. Output is dropped. A helper that doesn't
/// answer in time is killed (with its process group) and logged: false, never a hang.
fn run(program: &str, args: &[&str], timeout: Duration) -> bool {
    match crate::proc::status_with_timeout(Command::new(program).args(args), timeout) {
        Ok(status) => status.success(),
        Err(e) => {
            if e.kind() == std::io::ErrorKind::TimedOut {
                eprintln!("system: `{program} {}` gave no answer in {timeout:?}; stopped it", args.join(" "));
            }
            false
        }
    }
}

/// Runs a command under `timeout`, its stdout if it exited with 0. A timeout is logged like `run`'s.
fn run_out(program: &str, args: &[&str], timeout: Duration) -> Option<String> {
    match crate::proc::run_with_timeout(Command::new(program).args(args), timeout) {
        Ok(out) => out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned()),
        Err(e) => {
            if e.kind() == std::io::ErrorKind::TimedOut {
                eprintln!("system: `{program} {}` gave no answer in {timeout:?}; stopped it", args.join(" "));
            }
            None
        }
    }
}

/// Whether system.cfg has no GPU overclock choice. ROCKNIX's 400-set_gpu_overclock then passes an empty value to
/// `gpu_overclock`, which matches no case, and the GPU keeps its highest OPP: 925 MHz on SM8250 instead of the
/// stock 587. Under heavy PS2 load that froze the whole device (Mini V2, SSX Tricky, 2026-10-22).
pub fn gpu_overclock_unset(system_cfg: &str) -> bool {
    !system_cfg.lines().any(|l| l.strip_prefix("gpu-overclock-speed=").is_some_and(|v| !v.trim().is_empty()))
}

/// Puts the GPU on its stock clock when no overclock was chosen, through ROCKNIX's own script (it also saves the
/// choice, so the next boot applies it). Only ROCKNIX's SM8250 image (`sm8250_image`): every other device is left alone.
pub fn cap_gpu_if_unset() {
    cap_gpu_at(Path::new("/"), std::env::var_os("POCKETUI_MOCK").is_some());
}

/// Whether this is ROCKNIX's SM8250 image (Retroid Pocket 5, Mini, Mini V2, Flip 2, AYN Thor Lite): `HW_DEVICE="SM8250"`
/// in its os-release, or a `qcom,sm8250` board. ROCKNIX copies every platform's quirks into every image, so the SM8250
/// `gpu_overclock` script is on the H700, RK3566, RK3326 and T618 cards too, where its 587 MHz is not the stock clock:
/// on the RG Rotate (T618, Mali-G52 up to 850 MHz) it held the GPU at 512 MHz after the first start (01.12.2026).
fn sm8250_image(root: &Path) -> bool {
    let hw = std::fs::read_to_string(root.join("etc/os-release")).ok().and_then(|s| {
        s.lines().find_map(|l| l.trim().strip_prefix("HW_DEVICE=").map(|v| v.trim().trim_matches(|c| c == '"' || c == '\'').to_string()))
    });
    match hw {
        Some(hw) => hw == "SM8250",
        None => std::fs::read(root.join("sys/firmware/devicetree/base/compatible"))
            .is_ok_and(|b| b.split(|v| *v == 0).any(|c| c == b"qcom,sm8250")),
    }
}

fn cap_gpu_at(root: &Path, mocked: bool) {
    if mocked || crate::device::rocknix_cooling(root) || !sm8250_image(root) {
        return;
    }
    let script = root.join("usr/lib/autostart/quirks/platforms/SM8250/bin/gpu_overclock");
    let cfg = std::fs::read_to_string(root.join("storage/.config/system/configs/system.cfg")).unwrap_or_default();
    if script.exists() && gpu_overclock_unset(&cfg) {
        // On a host/virtual image GPU_FREQ can be empty: the platform script then redirects into /max_freq.
        // Only a real sysfs clock is eligible, and a mock preview never changes the machine's GPU or system.cfg.
        let profile = root.join("etc/profile");
        let ok = run("bash", &["-c", r#". "$1" >/dev/null 2>&1; [ -n "${GPU_FREQ:-}" ] && [ -f "$GPU_FREQ/max_freq" ] && "$2" 0"#,
            "gpu_overclock", &profile.to_string_lossy(), &script.to_string_lossy()], SERVICE);
        println!("gpu: no overclock chosen, stock clock (587 MHz): {}", if ok { "set" } else { "failed" });
    }
}

/// The first percentage in `pactl get-sink-volume` output: "Volume: front-left: 22937 /  35% / ...".
pub fn parse_pactl_volume(out: &str) -> Option<u8> {
    let before = out.split('%').next()?;
    let digits: String = before
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    digits.parse::<u32>().ok().map(|v| v.min(100) as u8)
}

/// `pactl get-sink-mute` output: "Mute: yes" or "Mute: no".
pub fn parse_pactl_mute(out: &str) -> Option<bool> {
    match out.trim().strip_prefix("Mute:")?.trim() {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    }
}

/// `NTP=yes` / `NTPSynchronized=no` lines of `timedatectl show`.
pub fn parse_ntp(out: &str) -> NtpState {
    let get = |key: &str| out.lines().find_map(|l| l.strip_prefix(key)).map(str::trim);
    match (get("NTP="), get("NTPSynchronized=")) {
        (Some("no"), _) => NtpState::Off,
        (Some("yes"), Some("yes")) => NtpState::Synced,
        (Some("yes"), _) => NtpState::Waiting,
        _ => NtpState::Unknown,
    }
}

/// Whether the `reboot_modes` file of a reboot-mode class device lists `bootloader`.
/// Bluetooth is there: the board has its radio chip (Wi-Fi and Bluetooth come together on every handheld we know; not the
/// boards of `device::Device::needs_wifi_adapter`, whose USB Wi-Fi stick says nothing about Bluetooth), or, on a board without one (the R36S, the RG28XX), a controller showed up (a USB stick
/// plugged in before the start). Boards with a chip keep the old rule: their adapter may come up only with the service.
pub fn radio_or_stick(board_has_radio: bool, controller: bool) -> bool {
    board_has_radio || controller
}

/// Whether the Wi-Fi pages say "no radio" (`Radio::Absent`) instead of the mock's pretend radio. A board without a chip,
/// a board that needs a USB stick that is not there, and on BaseOS and PaperPlaneOS (`card_host`) any handheld whose radio
/// is not there right now: one BaseOS image serves the RG35XX Plus and the radio-less RG35XX 2024 and says Wi-Fi for both
/// (`BASEOS_WIFI=1`). The check is live (`wifi_is_real` looks again every time), so a Plus whose chip comes up a few
/// seconds after pocket-ui turns real.
pub fn wifi_absent_for(real: bool, board_has_wifi: bool, needs_adapter: bool, forced_mock: bool, card_host: bool) -> bool {
    !real && (!board_has_wifi || (needs_adapter || card_host) && !forced_mock)
}

/// No Bluetooth on this handheld: a board without a radio chip and no controller at the start (read once; `POCKETUI_MOCK`
/// reads none). Settings and the quick settings leave the Bluetooth row out then (R36S hand test 20.11.2026 #13/#15e).
pub fn no_bluetooth() -> bool {
    static NONE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *NONE.get_or_init(|| {
        let mocked = std::env::var_os("POCKETUI_MOCK").is_some() || cfg!(not(target_os = "linux"));
        // BaseOS: the card's Bluetooth service is linked into the stand-in root only on boards with a radio (start.sh),
        // so the RG28XX and the RG35XX 2024 get no pretend radio and no row. PaperPlaneOS says it with a file of its image.
        if crate::card_host::here() && !mocked {
            return !RealHw::system().has_bluetooth();
        }
        !radio_or_stick(!crate::device::current().needs_wifi_adapter(), !mocked && RealHw::system().bluetooth_controller())
    })
}

/// The RG556 Linux image uses the bootloader framebuffer until a native display driver supplies a backlight.
pub fn brightness_available() -> bool {
    // A TV keeps its own picture settings: the window's brightness does nothing there (`tv_mode`).
    if crate::tv_mode::on() {
        return false;
    }
    if crate::device::current().model != Some(crate::device::Model::Rg556) || crate::device::android_profile() {
        return true;
    }
    static BACKLIGHT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *BACKLIGHT.get_or_init(|| std::env::var_os("POCKETUI_MOCK").is_none() && RealHw::system().has_backlight())
}

pub fn reboot_modes_have_bootloader(text: &str) -> bool {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
        .any(|word| word == "bootloader" || word == "mode-bootloader")
}

/// Parses a power_supply `status` word.
pub fn parse_charge(status: &str) -> Charge {
    match status.trim() {
        "Charging" => Charge::Charging,
        // The charger in and not charging: full, or a charge that stopped early ("40%, plugged in"), as `battery::read`.
        "Full" | "Not charging" => Charge::Full,
        _ => Charge::Discharging,
    }
}

/// The Steam package's helper (SM8250, SM8550). Absent on the H700 and RK3566 images.
const STEAMOS_TIMEZONE: &str = "usr/bin/steamos-polkit-helpers/steamos-set-timezone";

/// On ROCKNIX: the zone pocket-ui set, by name (`RealHw::note_zone_chosen`, `timezone_chosen`).
const ZONE_CHOSEN: &str = "storage/.config/pocket-ui/timezone-chosen";

impl RealHw {
    /// The time zone without the Steam helper, in the helper's own steps: `system.timezone` stored (ROCKNIX's
    /// `set_setting`, a shell function from /etc/profile.d/001-functions), `tz-data.service` writes the link, then
    /// `timedatectl`. Only the first step must work; the others are tried and logged.
    fn set_timezone_rocknix(&self, zone: &str) -> bool {
        let stored = run("bash", &["-c", ". /etc/profile.d/001-functions && set_setting system.timezone \"$1\"", "set_setting", zone], ZONE_STEP);
        if !stored {
            return false;
        }
        if !run("systemctl", &["restart", "tz-data.service"], ZONE_STEP) {
            eprintln!("time: tz-data.service did not restart; trying timedatectl alone");
        }
        run("timedatectl", &["set-timezone", zone], ZONE_STEP) || self.timezone().as_deref() == Some(zone)
    }

    /// This root is the Brick standalone card's stand-in root (`POCKETUI_HW_ROOT`, `RealHw::system`): no ROCKNIX, no
    /// systemd; the card's own files and helpers answer instead (docs/TRIMUI-BRICK-STANDALONE.md).
    #[cfg(feature = "brick")]
    fn brick_root(&self) -> bool {
        std::env::var_os("POCKETUI_HW_ROOT").filter(|r| !r.is_empty()).is_some_and(|r| PathBuf::from(r) == self.root)
    }

    /// The zone on the Brick's own card: the name is kept on the card (`storage/.config/pocket-ui/timezone`, a FAT
    /// card takes no symlink, so the name is the record), the stand-in root's `etc/localtime` link is repointed at
    /// the card's zone data, and this process follows at once. The start script rebuilds the link from the name at
    /// every boot and exports `TZ` for pocket-core, so the choice survives.
    #[cfg(feature = "brick")]
    fn set_timezone_brick(&self, zone: &str) -> Result<(), String> {
        let kept = self.root.join("storage/.config/pocket-ui/timezone");
        if let Some(dir) = kept.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        crate::fsutil::write_atomic(&kept, format!("{zone}\n").as_bytes()).map_err(|e| format!("The time zone could not be kept on the card: {e}"))?;
        let etc = self.root.join("etc");
        let _ = std::fs::create_dir_all(&etc);
        let link = etc.join("localtime");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(format!("../usr/share/zoneinfo/{zone}"), &link).map_err(|e| format!("The system didn't take the new time zone: {e}"))?;
        // libc gets the zone file's own path: the firmware's zone data may not hold the zone at all.
        if let Ok(file) = std::fs::canonicalize(self.root.join("usr/share/zoneinfo").join(zone)) {
            apply_process_zone_file(&file);
        }
        if self.timezone().as_deref() == Some(zone) {
            Ok(())
        } else {
            Err("The system didn't take the new time zone.".into())
        }
    }

    /// The zone on BaseOS: its own `timedatectl set-timezone` keeps the name in `/data/timezone` and points `/run/localtime`
    /// at the zone, and its boot relinks `/run/localtime` from that name. The stand-in root's `etc/localtime` is a link to
    /// `/run/localtime` (deploy/baseos/start.sh), so it follows without being replaced. The name also goes on the card for
    /// `timezone_chosen`, and this process follows at once.
    #[cfg(feature = "brick")]
    fn set_timezone_baseos(&self, zone: &str) -> Result<(), String> {
        if !run("timedatectl", &["set-timezone", zone], ZONE_STEP) {
            return Err("The system didn't take the new time zone.".into());
        }
        let kept = self.root.join("storage/.config/pocket-ui/timezone");
        if let Some(dir) = kept.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = crate::fsutil::write_atomic(&kept, format!("{zone}\n").as_bytes()) {
            eprintln!("time: zone set, but its name could not be noted on the card: {e}");
        }
        if let Ok(file) = std::fs::canonicalize(self.root.join("usr/share/zoneinfo").join(zone)) {
            apply_process_zone_file(&file);
        }
        if self.timezone().as_deref() == Some(zone) {
            Ok(())
        } else {
            Err("The system didn't take the new time zone.".into())
        }
    }

    pub fn system() -> Self {
        // The Brick's standalone card has no ROCKNIX: its sysfs files and stand-in helpers sit in a folder of their own
        // (deploy/brick/updater builds it, docs/TRIMUI-BRICK-STANDALONE.md).
        #[cfg(feature = "brick")]
        if let Some(root) = std::env::var_os("POCKETUI_HW_ROOT").filter(|r| !r.is_empty()) {
            return Self::with_root(PathBuf::from(root));
        }
        Self::with_root("/")
    }

    /// Paths below `root` (a fake sysfs in tests).
    pub fn with_root(root: impl Into<PathBuf>) -> Self {
        RealHw { root: root.into(), settle: std::time::Duration::from_secs(4), nm_radio: Mutex::new(None) }
    }

    /// The first backlight by name; on a handheld with two panels the upper one's (`second_screen::Panels`), whose
    /// level the lower one follows.
    fn backlight(&self) -> Option<(PathBuf, u32)> {
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(self.root.join("sys/class/backlight"))
            .ok()?
            .flatten()
            .map(|e| e.path())
            .collect();
        dirs.sort();
        if let Some(upper) = crate::second_screen::Panels::current().and_then(|p| crate::second_screen::light_dir(&self.root, &p.top_light)) {
            dirs.insert(0, upper);
        }
        dirs.into_iter().find_map(|d| {
            let max: u32 = read(&d.join("max_brightness"))?.parse().ok()?;
            (max > 0 && d.join("brightness").exists()).then_some((d, max))
        })
    }

    fn rfkill(&self, kind: &str) -> Option<bool> {
        self.rfkill_blocks(kind).map(|(soft, hard)| !soft && !hard)
    }

    /// Tests: the Wi-Fi switch gives up after `settle`.
    pub fn with_settle(mut self, settle: std::time::Duration) -> Self {
        self.settle = settle;
        self
    }

    /// ROCKNIX's system.cfg (below `root` on a fake root), under ROCKNIX's lock.
    fn system_cfg(&self) -> crate::system_cfg::SystemCfg {
        crate::system_cfg::SystemCfg::at(&self.root.join("storage/.config/system/configs/system.cfg"))
    }

    /// The system.cfg the ROCKNIX image ships (read-only in SYSTEM), which its first start copies into place: what a
    /// value there is when nobody changed it (`timezone_chosen`).
    fn rocknix_default_cfg(&self) -> crate::system_cfg::SystemCfg {
        crate::system_cfg::SystemCfg::at(&self.root.join("usr/config/system/configs/system.cfg"))
    }

    /// On ROCKNIX, after pocket-ui set the zone (the first start, Settings): its name in `ZONE_CHOSEN`, so that the image's
    /// own zone, chosen on purpose, is a choice too (`timezone_chosen`). A write that fails only costs that.
    fn note_zone_chosen(&self, zone: &str) {
        if !self.has_rocknix_timezone() {
            return;
        }
        let kept = self.root.join(ZONE_CHOSEN);
        if let Some(dir) = kept.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = crate::fsutil::write_atomic(&kept, format!("{zone}\n").as_bytes()) {
            eprintln!("time: the chosen zone could not be noted: {e}");
        }
    }

    /// A program of the system: by name on the device, below `root`'s `usr/bin` on a fake root (stand-in scripts).
    fn tool(&self, name: &str) -> PathBuf {
        if self.root == Path::new("/") {
            PathBuf::from(name)
        } else {
            self.root.join("usr/bin").join(name)
        }
    }

    /// `(soft, hard)` of the first rfkill entry of `kind`.
    fn rfkill_blocks(&self, kind: &str) -> Option<(bool, bool)> {
        let dir = self.root.join("sys/class/rfkill");
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).collect();
        entries.sort();
        entries.into_iter().find(|p| read(&p.join("type")).as_deref() == Some(kind)).map(|p| {
            let blocked = |f: &str| read(&p.join(f)).as_deref() == Some("1");
            (blocked("soft"), blocked("hard"))
        })
    }

    /// NetworkManager's own radio switch (`nmcli radio wifi`): `None` where nmcli isn't there or doesn't say. Kept for
    /// `NM_RADIO_KEPT` unless `fresh`.
    fn nm_radio_on(&self, fresh: bool) -> Option<bool> {
        // No NetworkManager to ask (`wifi::connman_only`, AURKNIX): rfkill alone tells the radio (`radio_now`).
        if crate::wifi::connman_only() {
            return None;
        }
        let now = std::time::Instant::now();
        if !fresh {
            if let Some((at, v)) = *self.nm_radio.lock().unwrap_or_else(|e| e.into_inner()) {
                if now.duration_since(at) < NM_RADIO_KEPT {
                    return v;
                }
            }
        }
        let out = crate::proc::run_with_timeout(Command::new(self.tool("nmcli")).args(["radio", "wifi"]), crate::proc::HELPER).ok();
        let v = out.filter(|o| o.status.success()).and_then(|o| match String::from_utf8_lossy(&o.stdout).trim() {
            "enabled" => Some(true),
            "disabled" => Some(false),
            _ => None,
        });
        *self.nm_radio.lock().unwrap_or_else(|e| e.into_inner()) = Some((now, v));
        v
    }

    fn radio_now(&self, fresh: bool) -> Radio {
        match self.rfkill_blocks("wlan") {
            None => Radio::Absent,
            Some((_, true)) => Radio::Off(Cause::Hard),
            Some((true, _)) => Radio::Off(Cause::Soft),
            Some(_) if self.nm_radio_on(fresh) == Some(false) => Radio::Off(Cause::Manager),
            Some(_) => Radio::On,
        }
    }

    /// A command of the system with its exit status turned into a message; its last line of complaint comes along.
    fn command(&self, name: &str, args: &[&str]) -> Result<(), String> {
        let out = crate::proc::run_with_timeout(Command::new(self.tool(name)).args(args), std::time::Duration::from_secs(20))
            .map_err(|e| format!("{name} {}: {e}", args.join(" ")))?;
        if out.status.success() {
            return Ok(());
        }
        let err = String::from_utf8_lossy(&out.stderr);
        let line = err.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
        Err(match out.status.code() {
            Some(c) => format!("{name} {} exited with {c}: {line}", args.join(" ")),
            None => format!("{name} {} was stopped: {line}", args.join(" ")),
        })
    }

    pub fn has_backlight(&self) -> bool {
        self.backlight().is_some()
    }
    /// The Brick's own remembered target, not a transient raw tick halfway through its fade.
    /// Reads happen on the controls worker and avoid spawning pactl/amixer for every held key.
    #[cfg(feature = "brick")]
    fn brick_volume_state(&self) -> Option<PathBuf> {
        if !self.root.join("usr/bin/brick-volume-profile").is_file() { return None; }
        std::env::var_os("BRICK_STATE").filter(|p| !p.is_empty()).map(PathBuf::from)
    }

    /// `pactl` and ROCKNIX's `volume`. Not tried against the sound server: it may still be starting.
    pub fn has_volume(&self) -> bool {
        self.root.join("usr/bin/pactl").exists() && self.root.join("usr/bin/volume").exists()
    }
    pub fn has_wifi(&self) -> bool {
        self.rfkill("wlan").is_some() && self.root.join("usr/bin/wifictl").exists()
    }
    pub fn has_bluetooth(&self) -> bool {
        #[cfg(feature = "brick")]
        if self.brick_root() && crate::brick_profile::card_bluetooth() {
            return self.card_bluetooth_helpers() && (!crate::paperplane::host() || crate::paperplane::has_bluetooth_image());
        }
        self.systemd() && self.root.join("usr/bin/rocknix-bluetooth").exists() && radio_or_stick(!crate::device::current().needs_wifi_adapter(), self.bluetooth_controller())
    }
    /// The card's Bluetooth service and its `bluetoothctl` are in this stand-in root (the standalone Brick, and BaseOS's
    /// start script links them there only on boards with a radio). PaperPlaneOS always has them there
    /// (`paperplane::has_bluetooth_image`).
    pub fn card_bluetooth_helpers(&self) -> bool {
        self.root.join("usr/bin/brick-bluetooth").exists() && self.root.join("usr/bin/brick-bluetoothctl").exists()
    }
    /// A Bluetooth controller the kernel knows: an adapter in `/sys/class/bluetooth` (`hci0`, also a USB stick's) or a
    /// Bluetooth rfkill switch. Every ROCKNIX card has `rocknix-bluetooth`, also the R36S's, which has no chip (R36S hand test
    /// 20.11.2026 #13: a Bluetooth row that did nothing).
    pub fn bluetooth_controller(&self) -> bool {
        let adapter = std::fs::read_dir(self.root.join("sys/class/bluetooth"))
            .is_ok_and(|d| d.flatten().any(|e| e.file_name().to_str().is_some_and(|n| n.starts_with("hci") && !n.contains(':'))));
        adapter || self.rfkill_blocks("bluetooth").is_some()
    }
    pub fn has_battery(&self) -> bool {
        self.battery().is_some()
    }
    pub fn has_time(&self) -> bool {
        #[cfg(feature = "brick")]
        if self.brick_root() {
            return self.root.join("usr/share/zoneinfo").is_dir() && self.root.join("etc/localtime").exists();
        }
        self.systemd() && (self.root.join(STEAMOS_TIMEZONE).exists() || self.has_rocknix_timezone())
    }
    /// ROCKNIX without the Steam package (the H700 image): the zone goes through `set_setting` and `tz-data.service`,
    /// the way the helper does it.
    fn has_rocknix_timezone(&self) -> bool {
        self.root.join("etc/profile.d/001-functions").exists()
    }
    /// systemd is PID 1 (not a container without it).
    pub fn systemd(&self) -> bool {
        self.root.join("run/systemd/system").exists()
    }
}

impl Hw for RealHw {
    fn brightness(&self) -> Option<u8> {
        let (dir, max) = self.backlight()?;
        let raw: u32 = read(&dir.join("brightness"))?.parse().ok()?;
        Some(((raw * 100 + max / 2) / max).clamp(MIN_BRIGHTNESS as u32, 100) as u8)
    }

    fn set_brightness(&self, pct: u8) {
        if let Some((dir, max)) = self.backlight() {
            let raw = pct.clamp(MIN_BRIGHTNESS, 100) as u32 * max / 100;
            let _ = std::fs::write(dir.join("brightness"), raw.to_string());
            crate::second_screen::follow_light(&self.root, raw, max);
        }
    }

    fn persist_brightness(&self, pct: u8) {
        run("brightness", &["set", &pct.clamp(MIN_BRIGHTNESS, 100).to_string()], QUICK);
    }

    fn volume(&self) -> Option<u8> {
        #[cfg(feature = "brick")]
        if let Some((pct, _)) = self.brick_volume_state().and_then(|state| brick_sink(&state)) {
            return Some(pct as u8);
        }
        #[cfg(feature = "brick")]
        if let Some((pct, _)) = crate::baseos::host().then(state_file_sink).flatten() {
            return Some(pct as u8);
        }
        run_out("pactl", &["get-sink-volume", "@DEFAULT_SINK@"], QUICK).as_deref().and_then(parse_pactl_volume)
    }

    fn muted(&self) -> Option<bool> {
        #[cfg(feature = "brick")]
        if let Some(state) = self.brick_volume_state() {
            return Some(brick_muted(&state));
        }
        #[cfg(feature = "brick")]
        if let Some((_, muted)) = crate::baseos::host().then(state_file_sink).flatten() {
            return Some(muted);
        }
        run_out("pactl", &["get-sink-mute", "@DEFAULT_SINK@"], QUICK).as_deref().and_then(parse_pactl_mute)
    }

    fn set_volume(&self, pct: u8) {
        if run("volume", &[&pct.min(100).to_string()], QUICK) {
            crate::h700_volume::changed();
            crate::ui_sound::recheck_mute();
        }
    }

    fn sound(&self) -> Option<crate::audio_route::Sound> {
        Some(crate::audio_route::sound_now())
    }

    #[cfg(feature = "brick")]
    fn volume_is_costly(&self) -> bool {
        crate::audio_route::native_alsa_host() && state_file_sink().is_none()
    }

    fn wifi(&self) -> Option<bool> {
        self.rfkill("wlan")
    }

    fn wifi_radio(&self) -> Radio {
        self.radio_now(false)
    }

    /// ROCKNIX's `wifictl enable|disable` is `rfkill unblock|block wifi`; NetworkManager's own radio switch is its
    /// state file's business, so a radio it holds off is switched on too. Then the system is asked until it says the
    /// radio is in the state wanted, for `settle` at most; nothing is stored here (`persist_wifi`).
    fn set_wifi(&self, on: bool) -> Result<(), String> {
        let ran = self.command("wifictl", &[if on { "enable" } else { "disable" }]);
        if on && self.nm_radio_on(true) == Some(false) {
            if let Err(e) = self.command("nmcli", &["radio", "wifi", "on"]) {
                println!("wifi: {e}");
            }
        }
        let until = std::time::Instant::now() + self.settle;
        // rfkill is a file: looked at every 100 ms. NetworkManager's switch is a process: asked at most every 500 ms, and
        // only when the radio is being switched on and rfkill already lets it through.
        let mut nm: Option<(std::time::Instant, Option<bool>)> = None;
        loop {
            let radio = match self.rfkill_blocks("wlan") {
                None => Radio::Absent,
                Some((_, true)) => Radio::Off(Cause::Hard),
                Some((true, _)) => Radio::Off(Cause::Soft),
                Some(_) if !on => Radio::On,
                Some(_) => {
                    let known = match nm {
                        Some((at, v)) if at.elapsed() < std::time::Duration::from_millis(500) => v,
                        _ => {
                            let v = self.nm_radio_on(true);
                            nm = Some((std::time::Instant::now(), v));
                            v
                        }
                    };
                    if known == Some(false) { Radio::Off(Cause::Manager) } else { Radio::On }
                }
            };
            if (on && radio.is_on()) || (!on && radio.is_off()) {
                // The radio is as asked, whatever the command said (it may have warned about something else).
                if let Err(e) = &ran {
                    println!("wifi: {e}, but the radio is {radio:?}");
                }
                return Ok(());
            }
            if std::time::Instant::now() >= until {
                return Err(match ran {
                    Err(e) => e,
                    Ok(()) => format!("the radio is still {radio:?} {} s after switching it {}", self.settle.as_secs(), if on { "on" } else { "off" }),
                });
            }
            std::thread::sleep(std::time::Duration::from_millis(100).min(self.settle));
        }
    }

    fn wifi_wanted(&self) -> Option<bool> {
        crate::system_cfg::wifi_enabled(&self.system_cfg().read())
    }

    fn persist_wifi(&self, on: bool) -> bool {
        match self.system_cfg().set("wifi.enabled", if on { "1" } else { "0" }) {
            Ok(()) => true,
            Err(e) => {
                eprintln!("system.cfg: couldn't set wifi.enabled: {e}");
                false
            }
        }
    }

    fn bluetooth(&self) -> Option<bool> {
        #[cfg(feature = "brick")]
        if self.brick_root() && crate::brick_profile::card_bluetooth() {
            return Some(crate::proc::run_with_timeout(
                Command::new(self.tool("systemctl")).args(["is-active", "bluetooth"]),
                std::time::Duration::from_secs(3),
            ).is_ok_and(|out| out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "active"));
        }
        run_out("systemctl", &["is-active", "bluetooth"], QUICK).map(|s| s.trim() == "active").or(Some(false))
    }

    fn set_bluetooth(&self, on: bool) {
        #[cfg(feature = "brick")]
        if self.brick_root() && crate::brick_profile::card_bluetooth() {
            let _ = crate::proc::status_with_timeout(
                Command::new(self.tool("systemctl")).args([if on { "start" } else { "stop" }, "bluetooth"]),
                std::time::Duration::from_secs(55),
            );
            return;
        }
        run("rocknix-bluetooth", &[if on { "enable" } else { "disable" }], BLUETOOTH);
    }

    fn battery(&self) -> Option<Battery> {
        let dir = self.root.join("sys/class/power_supply");
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(&dir).ok()?.flatten().map(|e| e.path()).collect();
        dirs.sort();
        dirs.into_iter().find_map(|d| {
            // The Brick's stand-in root links only the battery. Its charger is beside the real battery.
            #[cfg(feature = "brick")]
            let d = if self.brick_root() {
                std::fs::read_link(&d).map(|target| dir.join(target)).unwrap_or(d)
            } else {
                d
            };
            let percent: u8 = read(&d.join("capacity"))?.parse().ok()?;
            if crate::battery::peripheral_supply(&d) || read(&d.join("type")).is_some_and(|kind| kind != "Battery") {
                return None;
            }
            Some(Battery {
                percent: percent.min(100),
                charge: crate::battery::read_charge(&d),
            })
        })
    }

    fn timezone(&self) -> Option<String> {
        let target = std::fs::canonicalize(self.root.join("etc/localtime")).ok()?;
        let base = std::fs::canonicalize(self.root.join("usr/share/zoneinfo")).ok()?;
        let rel = target.strip_prefix(base).ok()?;
        Some(rel.to_string_lossy().into_owned())
    }

    fn timezone_chosen(&self) -> bool {
        // The Brick's card keeps the choice as the zone's name in its own state folder (`set_timezone_brick`).
        #[cfg(feature = "brick")]
        if self.brick_root() {
            return kept_zone(&self.root.join("storage/.config/pocket-ui/timezone")).is_some();
        }
        // Only ROCKNIX images keep the zone in system.cfg; elsewhere (SteamOS, a container, dArkOS) the zone is the owner's.
        if !self.has_rocknix_timezone() {
            return true;
        }
        let Some(zone) = self.system_cfg().get("system.timezone").map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) else {
            return false;
        };
        // ROCKNIX's own system.cfg already says New York (`usr/config/system/configs/system.cfg`, copied into place at the
        // first start by `chksysconfig`; H700, RK3326, RK3566, our RG556 card and beebono's T618 alike, checked 01.12.2026): that
        // line is the image's, no choice. Another zone was chosen by someone (pocket-ui, EmulationStation); the image's
        // own zone counts only when pocket-ui set it (`ZONE_CHOSEN`).
        let image_default = self.rocknix_default_cfg().get("system.timezone").map(|v| v.trim().to_string());
        image_default.as_deref() != Some(zone.as_str()) || read(&self.root.join(ZONE_CHOSEN)).is_some_and(|v| v.trim() == zone)
    }

    fn keep_zone_as_chosen(&self) {
        #[cfg(feature = "brick")]
        if self.brick_root() {
            return;
        }
        if !self.has_rocknix_timezone() || self.root.join(ZONE_CHOSEN).exists() {
            return;
        }
        if let Some(zone) = self.system_cfg().get("system.timezone").map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) {
            self.note_zone_chosen(&zone);
        }
    }

    fn set_timezone(&self, zone: &str) -> Result<(), String> {
        if !timezone::is_valid(zone) || !self.root.join("usr/share/zoneinfo").join(zone).is_file() {
            return Err(format!("Unknown time zone {zone}."));
        }
        #[cfg(feature = "brick")]
        if self.brick_root() {
            if crate::baseos::host() {
                return self.set_timezone_baseos(zone);
            }
            return self.set_timezone_brick(zone);
        }
        let ok = if self.root.join(STEAMOS_TIMEZONE).exists() {
            run(&format!("/{STEAMOS_TIMEZONE}"), &[zone], ZONE_STEP)
        } else {
            self.set_timezone_rocknix(zone)
        };
        if ok {
            self.note_zone_chosen(zone);
            Ok(())
        } else {
            Err("The system didn't take the new time zone.".into())
        }
    }

    fn zones(&self) -> Vec<String> {
        timezone::list(&self.root.join("usr/share/zoneinfo"), &self.root.join("usr/config/system/configs/tz"))
    }

    fn zone_offset(&self, zone: &str, at: i64) -> Option<i32> {
        timezone::Tz::load(&self.root.join("usr/share/zoneinfo"), zone).map(|tz| tz.offset_at(at))
    }

    fn regdomain(&self) -> Option<String> {
        run_out("iw", &["reg", "get"], QUICK)
    }

    fn zoneinfo_file(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.root.join("usr/share/zoneinfo").join(name)).ok()
    }

    fn ntp(&self) -> NtpState {
        run_out("timedatectl", &["show", "-p", "NTP", "-p", "NTPSynchronized"], QUICK).map_or(NtpState::Unknown, |o| parse_ntp(&o))
    }

    fn sync_time(&self) {
        run("systemctl", &["restart", "systemd-timesyncd"], SERVICE);
    }

    #[cfg(not(feature = "brick"))]
    fn set_clock(&self, unix: i64) -> Result<ClockSet, String> {
        // Only the machine's own root: a test's `with_root` never sets a clock.
        if self.root != Path::new("/") {
            return Err("Not the system's clock.".into());
        }
        if let Err(e) = crate::manual_time::set_system_clock(unix) {
            eprintln!("time: couldn't set the clock: {e}");
            return Err("The system didn't take the new time.".into());
        }
        Ok(match crate::manual_time::write_rtc(&rtc_device(&self.root), unix) {
            Ok(()) => ClockSet::Saved,
            Err(e) => ClockSet::ClockOnly(e),
        })
    }

    #[cfg(feature = "brick")]
    fn set_clock(&self, unix: i64) -> Result<ClockSet, String> {
        // Only the machine's own root: a test's `with_root` never sets a clock. The Brick's card root is the
        // machine's own too (pocket-ui is the system there and runs as root); its RTC is the machine's real one.
        let brick = {
            #[cfg(feature = "brick")]
            {
                self.brick_root()
            }
            #[cfg(not(feature = "brick"))]
            {
                false
            }
        };
        if self.root != Path::new("/") && !brick {
            return Err("Not the system's clock.".into());
        }
        if let Err(e) = crate::manual_time::set_system_clock(unix) {
            eprintln!("time: couldn't set the clock: {e}");
            return Err("The system didn't take the new time.".into());
        }
        let rtc = rtc_device(if brick { Path::new("/") } else { &self.root });
        Ok(match crate::manual_time::write_rtc(&rtc, unix) {
            Ok(()) => ClockSet::Saved,
            Err(e) => ClockSet::ClockOnly(e),
        })
    }

    fn ram_booted(&self) -> bool {
        read(&self.root.join("proc/cmdline")).is_some_and(|c| c.split_whitespace().any(|a| a == "nodtbo"))
    }

    /// The kernel registers a reboot-mode device for the PMIC's power-on block (`qcom-pon`), but lists only the
    /// modes the device tree defines (`mode-bootloader = <...>` in the `pon` node). Without that entry
    /// `reboot bootloader` is an ordinary restart, so the menu doesn't offer it.
    fn boot_menu_supported(&self) -> bool {
        let Ok(dir) = std::fs::read_dir(self.root.join("sys/class/reboot-mode")) else {
            return false;
        };
        dir.flatten()
            .any(|d| read(&d.path().join("reboot_modes")).is_some_and(|t| reboot_modes_have_bootloader(&t)))
    }

    #[cfg(not(feature = "brick"))]
    fn power(&self, action: PowerAction) -> Result<(), String> {
        if action == PowerAction::Sleep && crate::device::rocknix_screen_off_only(&self.root) {
            return Err(crate::sleep_settings::NO_SLEEP.into());
        }
        if action.argv().is_empty() {
            return Err("Only pocket-ui itself can restart pocket-ui.".into());
        }
        power_via(action, &crate::auto_off::Rtc::from_env(), &crate::shutdown_log::default_dir(), &|p, a| run(p, a, SERVICE))
    }

    #[cfg(feature = "brick")]
    fn power(&self, action: PowerAction) -> Result<(), String> {
        if action == PowerAction::Sleep && crate::device::rocknix_screen_off_only(&self.root) {
            return Err(crate::sleep_settings::no_sleep().into());
        }
        if action.argv().is_empty() {
            return Err("Only pocket-ui itself can restart pocket-ui.".into());
        }
        power_via(action, &crate::auto_off::Rtc::from_env(), &crate::shutdown_log::default_dir(), &|p, a| run(p, a, SERVICE))
    }
}

/// `RealHw::power`: the fallback when the app has no shutdown handler (`Sleep::shut_down` is the normal way). A power
/// off or restart gets the same RTC disarm and log as there; a Sleep is only `systemctl suspend`: the alarm and its
/// gate stay as they are (a closed gate would end "Switch off after sleeping" for the rest of the run).
fn power_via(action: PowerAction, rtc: &crate::auto_off::Rtc, data: &Path, runner: &dyn Fn(&str, &[&str]) -> bool) -> Result<(), String> {
    let terminal = action != PowerAction::Sleep;
    let who = format!("quick settings {action:?}");
    if terminal {
        crate::fsutil::settle();
        crate::auto_off::disarm_before_power_off(rtc, data, &who);
        crate::shutdown_log::event(data, &format!("{who}: running `systemctl {}`", action.argv().join(" ")));
    }
    let args = if action == PowerAction::Sleep { &["suspend", "--check-inhibitors=yes"][..] } else { action.argv() };
    if action == PowerAction::Sleep {
        println!("sleep: quick settings suspend respects logind sleep inhibitors");
    }
    if runner("systemctl", args) {
        if terminal {
            crate::shutdown_log::event(data, &format!("{who}: systemctl ended: exit 0"));
        }
        Ok(())
    } else {
        if action == PowerAction::Sleep {
            eprintln!("sleep: quick settings suspend refused; check logind sleep inhibitors and systemctl diagnostics");
        }
        if terminal {
            crate::shutdown_log::event(data, &format!("{who}: systemctl failed"));
            rtc.reopen();
            crate::logs::unmark_clean(data);
        }
        Err(format!("systemctl {} failed.", action.argv().join(" ")))
    }
}

// ---------------------------------------------------------------------------------------------------
// The mock

#[derive(Clone, Debug, PartialEq)]
pub struct MockState {
    pub brightness: u8,
    pub volume: u8,
    pub muted: bool,
    /// Optional discrete Android media volume steps for testing Android night volume stepping.
    pub volume_levels: Option<crate::volume_steps::Levels>,
    /// What `sound` answers.
    pub sound: crate::audio_route::Sound,
    pub wifi: bool,
    /// `wifi.enabled`, as `persist_wifi` left it.
    pub wifi_wanted: bool,
    pub bluetooth: bool,
    pub battery: Battery,
    pub zone: String,
    /// The zone is the image's default, nobody chose it (`timezone_chosen` answers false).
    pub zone_unchosen: bool,
    /// What `regdomain` answers (the text of `iw reg get`).
    pub regdomain: Option<String>,
    pub ntp: NtpState,
    /// Each time set by hand (`set_clock`); the clock itself is never changed.
    pub clock_log: Vec<i64>,
    /// What `set_clock` answers (`ClockSet::Mock` unless a test wants the real device's answers).
    pub clock_answer: Result<ClockSet, String>,
    pub ram_booted: bool,
    /// The mock offers "Restart to boot menu".
    pub boot_menu: bool,
    /// Power actions asked for (nothing is ever executed).
    pub power_log: Vec<PowerAction>,
    pub persisted_brightness: Option<u8>,
}

impl Default for MockState {
    fn default() -> Self {
        MockState {
            brightness: 60,
            volume: 45,
            muted: false,
            volume_levels: None,
            sound: crate::audio_route::Sound::Speaker,
            wifi: true,
            wifi_wanted: true,
            bluetooth: false,
            battery: Battery {
                percent: 72,
                charge: Charge::Discharging,
            },
            zone: "America/New_York".into(),
            zone_unchosen: false,
            regdomain: None,
            ntp: NtpState::Synced,
            clock_log: Vec::new(),
            clock_answer: Ok(ClockSet::Mock),
            ram_booted: true,
            boot_menu: true,
            power_log: Vec::new(),
            persisted_brightness: None,
        }
    }
}

pub struct MockHw {
    state: Mutex<MockState>,
    zoneinfo: PathBuf,
    /// Also move this process's clock to the chosen zone (TZ), so a changed time zone shows on screen.
    apply_tz: bool,
}

impl Default for MockHw {
    fn default() -> Self {
        Self::new(MockState::default())
    }
}

impl MockHw {
    pub fn new(state: MockState) -> Self {
        MockHw {
            state: Mutex::new(state),
            zoneinfo: PathBuf::from("/usr/share/zoneinfo"),
            apply_tz: false,
        }
    }

    /// A mock whose time zone changes the process's own clock.
    pub fn with_clock(mut self) -> Self {
        self.apply_tz = true;
        let zone = self.state.lock().unwrap().zone.clone();
        apply_process_zone(&zone);
        self
    }

    pub fn with_zoneinfo(mut self, dir: impl Into<PathBuf>) -> Self {
        self.zoneinfo = dir.into();
        self
    }

    pub fn state(&self) -> MockState {
        self.state.lock().unwrap().clone()
    }

    pub(crate) fn with<R>(&self, f: impl FnOnce(&mut MockState) -> R) -> R {
        f(&mut self.state.lock().unwrap())
    }
}

/// Whether the mock's zone becomes this process's clock (TZ): without a real time service, but never on Android, whose
/// libc follows the system's zone by itself (`persist.sys.timezone`) as long as TZ is unset.
fn mock_owns_clock(time_service: bool, android: bool) -> bool {
    !time_service && !android
}

/// Moves libc's local time to `zone` for this process.
#[cfg(not(feature = "brick"))]
fn apply_process_zone(zone: &str) {
    if timezone::is_valid(zone) {
        // SAFETY: called from the UI thread at start-up and on a user's choice; the night light's thread reads the
        // local time under the same lock (`timezone::zone_lock`).
        let _zone = timezone::zone_lock();
        unsafe {
            libc::setenv(c"TZ".as_ptr(), std::ffi::CString::new(zone).unwrap().as_ptr(), 1);
            crate::timezone::tzset();
        }
    }
}

#[cfg(feature = "brick")]
fn apply_process_zone(zone: &str) {
    if timezone::is_valid(zone) {
        set_tz(zone);
    }
}

/// `apply_process_zone` with a zone file's own path (`TZ=/…/zoneinfo/Europe/Berlin`, which glibc reads as that
/// file): the Brick's card carries zones the firmware's own zone data may not have. Only a real file goes in, so
/// nothing the caller invented can reach the environment.
#[cfg(feature = "brick")]
fn apply_process_zone_file(file: &Path) {
    if file.is_file() {
        if let Some(s) = file.to_str() {
            if !s.contains('\0') {
                set_tz(s);
            }
        }
    }
}

#[cfg(feature = "brick")]
fn set_tz(value: &str) {
    // SAFETY: called from the UI thread at start-up and on a user's choice; the night light's thread reads the
    // local time under the same lock (`timezone::zone_lock`).
    let _zone = timezone::zone_lock();
    unsafe {
        libc::setenv(c"TZ".as_ptr(), std::ffi::CString::new(value).unwrap().as_ptr(), 1);
        crate::timezone::tzset();
    }
}

impl Hw for MockHw {
    fn brightness(&self) -> Option<u8> {
        Some(self.with(|s| s.brightness))
    }
    fn set_brightness(&self, pct: u8) {
        self.with(|s| s.brightness = pct.clamp(MIN_BRIGHTNESS, 100));
    }
    fn persist_brightness(&self, pct: u8) {
        self.with(|s| s.persisted_brightness = Some(pct));
    }
    fn volume(&self) -> Option<u8> {
        Some(self.with(|s| match s.volume_levels {
            Some(lv) => if lv.muted { 0 } else { lv.percent() },
            None => s.volume,
        }))
    }
    fn muted(&self) -> Option<bool> {
        Some(self.with(|s| match s.volume_levels {
            Some(lv) => lv.muted,
            None => s.muted,
        }))
    }
    fn set_volume(&self, pct: u8) {
        self.with(|s| {
            s.volume = pct.min(100);
            if let Some(lv) = s.volume_levels.as_mut() {
                lv.index = crate::volume_steps::index_for(pct, *lv);
                lv.muted = lv.index == 0;
            }
        });
    }
    fn volume_levels(&self) -> Option<crate::volume_steps::Levels> {
        self.with(|s| s.volume_levels)
    }
    fn set_volume_index(&self, index: u32) {
        self.with(|s| {
            if let Some(lv) = s.volume_levels.as_mut() {
                lv.index = index.min(lv.max);
                lv.muted = lv.index == 0;
                s.volume = if lv.muted { 0 } else { lv.percent() };
                s.muted = lv.muted;
            }
        });
    }
    fn sound(&self) -> Option<crate::audio_route::Sound> {
        Some(self.with(|s| s.sound.clone()))
    }
    fn wifi(&self) -> Option<bool> {
        Some(self.with(|s| s.wifi))
    }
    fn set_wifi(&self, on: bool) -> Result<(), String> {
        self.with(|s| s.wifi = on);
        Ok(())
    }
    fn wifi_wanted(&self) -> Option<bool> {
        Some(self.with(|s| s.wifi_wanted))
    }
    fn persist_wifi(&self, on: bool) -> bool {
        self.with(|s| s.wifi_wanted = on);
        true
    }
    fn bluetooth(&self) -> Option<bool> {
        Some(self.with(|s| s.bluetooth))
    }
    fn set_bluetooth(&self, on: bool) {
        std::thread::sleep(std::time::Duration::from_millis(600)); // the real one starts a service
        self.with(|s| s.bluetooth = on);
    }
    fn battery(&self) -> Option<Battery> {
        Some(self.with(|s| s.battery))
    }
    fn timezone(&self) -> Option<String> {
        Some(self.with(|s| s.zone.clone()))
    }
    fn timezone_chosen(&self) -> bool {
        self.with(|s| !s.zone_unchosen)
    }
    fn keep_zone_as_chosen(&self) {
        self.with(|s| s.zone_unchosen = false);
    }
    fn set_timezone(&self, zone: &str) -> Result<(), String> {
        if !timezone::is_valid(zone) {
            return Err(format!("Unknown time zone {zone}."));
        }
        self.with(|s| {
            s.zone = zone.to_string();
            s.zone_unchosen = false;
        });
        if self.apply_tz {
            apply_process_zone(zone);
        }
        Ok(())
    }
    fn zones(&self) -> Vec<String> {
        let zones = timezone::list(&self.zoneinfo, Path::new("/nonexistent"));
        if zones.is_empty() {
            ["America/New_York", "Asia/Tokyo", "Europe/Berlin", "Europe/London", "Europe/Vienna", "UTC"]
                .iter()
                .map(|s| s.to_string())
                .collect()
        } else {
            zones
        }
    }
    fn zone_offset(&self, zone: &str, at: i64) -> Option<i32> {
        timezone::Tz::load(&self.zoneinfo, zone).map(|tz| tz.offset_at(at))
    }
    fn regdomain(&self) -> Option<String> {
        self.with(|s| s.regdomain.clone())
    }
    fn zoneinfo_file(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.zoneinfo.join(name)).ok()
    }
    fn ntp(&self) -> NtpState {
        self.with(|s| s.ntp)
    }
    fn sync_time(&self) {
        self.with(|s| s.ntp = NtpState::Synced);
    }
    fn set_clock(&self, unix: i64) -> Result<ClockSet, String> {
        println!("time: set by hand to {unix} (mock: the clock is not changed)");
        self.with(|s| {
            s.clock_log.push(unix);
            s.clock_answer.clone()
        })
    }
    fn ram_booted(&self) -> bool {
        self.with(|s| s.ram_booted)
    }
    fn boot_menu_supported(&self) -> bool {
        self.with(|s| s.boot_menu)
    }
    fn power(&self, action: PowerAction) -> Result<(), String> {
        self.with(|s| s.power_log.push(action));
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------------
// Real where the machine has it, mock for the rest

/// Which controls are backed by the real system.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Caps {
    pub backlight: bool,
    pub volume: bool,
    pub wifi: bool,
    pub bluetooth: bool,
    pub battery: bool,
    pub time: bool,
    pub power: bool,
}

pub struct AutoHw {
    real: RealHw,
    mock: MockHw,
    pub caps: Caps,
    /// `POCKETUI_MOCK` or not Linux: nothing is looked for later.
    forced_mock: bool,
}

impl AutoHw {
    pub fn detect() -> Self {
        let real = RealHw::system();
        let forced_mock = std::env::var_os("POCKETUI_MOCK").is_some() || cfg!(not(target_os = "linux"));
        let caps = if forced_mock {
            Caps::default()
        } else {
            Caps {
                backlight: real.has_backlight(),
                volume: real.has_volume(),
                wifi: !crate::device::current().wifi_adapter_missing_at_start() && real.has_wifi(),
                bluetooth: real.has_bluetooth(),
                battery: real.has_battery(),
                time: real.has_time(),
                power: real.systemd(),
            }
        };
        Self::new(real, caps)
    }

    pub fn new(real: RealHw, caps: Caps) -> Self {
        let mut mock = MockHw::default();
        // Android: a TZ inherited by this process would be followed instead of the system's zone.
        #[cfg(target_os = "android")]
        std::env::remove_var("TZ");
        // A fresh ROCKNIX is on UTC; POCKETUI_MOCK_ZONE=UTC lets a virtual device start like that (docs/VIRTUAL-DEVICE.md).
        if let Some(z) = std::env::var("POCKETUI_MOCK_ZONE").ok().filter(|z| timezone::is_valid(z)) {
            mock.with(|s| s.zone = z);
        }
        // Android owns the zone: the mock shows the system's, and libc (TZ unset) follows Android's own setting, also when it
        // changes while pocket-ui runs. The mock's New York moved every local time of the handheld view 5 h back (19.11.2026).
        #[cfg(target_os = "android")]
        {
            let z = crate::render_scale::android_property("persist.sys.timezone");
            if timezone::is_valid(&z) {
                mock.with(|s| s.zone = z);
            }
        }
        // Without the real time service the mock owns the zone, and shows it on this process's clock.
        if mock_owns_clock(caps.time, cfg!(target_os = "android")) {
            // The Brick's card zone, unless a zone was asked for above (the journeys' fresh UTC start).
            #[cfg(feature = "brick")] if std::env::var_os("POCKETUI_MOCK_ZONE").is_none() { if let Some(z) = real.timezone() { mock.with(|s| s.zone = z); } }
            mock = mock.with_clock();
        } else {
            if let Some(z) = real.timezone() {
                mock.with(|s| s.zone = z);
            }
            // The Brick's card carries its own zoneinfo: always align this process's TZ with the stand-in root's link.
            #[cfg(feature = "brick")]
            if caps.time && real.brick_root() {
                if let Ok(file) = std::fs::canonicalize(real.root.join("etc/localtime")) {
                    apply_process_zone_file(&file);
                }
            }
        }
        // The real volume (seeding the mock with it) is read by `seed_volume`, on a thread: `pactl` is a process and
        // PipeWire may still be starting at boot, and the first frame doesn't need it.
        // To see the power menu of a device whose kernel can't restart into the bootloader (the Mini V2 today).
        if std::env::var_os("POCKETUI_NO_BOOT_MENU").is_some() {
            mock.with(|s| s.boot_menu = false);
        }
        let forced_mock = std::env::var_os("POCKETUI_MOCK").is_some() || cfg!(not(target_os = "linux"));
        AutoHw { real, mock, caps, forced_mock }
    }

    /// Gives the mock the real volume, as `new` used to. Runs `pactl`: call it off the UI thread.
    pub fn seed_volume(&self) {
        if let Some(v) = self.caps.volume.then(|| self.real.volume()).flatten() {
            self.mock.with(|s| s.volume = v);
        }
    }

    /// What is mocked, for the log.
    pub fn mocked(&self) -> Vec<&'static str> {
        let c = self.caps;
        [
            ("brightness", c.backlight),
            ("volume", c.volume),
            ("wifi", c.wifi),
            ("bluetooth", c.bluetooth),
            ("battery", c.battery),
            ("time", c.time),
            ("power", c.power),
        ]
        .iter()
        .filter(|(_, real)| !real)
        .map(|(n, _)| *n)
        .collect()
    }

    pub fn mock(&self) -> &MockHw {
        &self.mock
    }

    /// Built-in radios can finish starting after pocket-ui. On boards that need an adapter the session's initial
    /// interface check decides whether to use the hardware.
    fn wifi_is_real(&self) -> bool {
        !crate::device::current().wifi_adapter_missing_at_start()
            && (self.caps.wifi || (!self.forced_mock && self.real.has_wifi()))
    }

    /// A device without a Wi-Fi chip (the RG28XX, `device::Device::has_wifi`) and none showing up: not the mock's
    /// pretend radio and networks, but "no radio" (`Radio::Absent`), which the Wi-Fi pages say in words.
    fn wifi_absent(&self) -> bool {
        let d = crate::device::current();
        wifi_absent_for(self.wifi_is_real(), d.has_wifi(), d.needs_wifi_adapter(), self.forced_mock, crate::card_host::here())
    }
}

#[cfg_attr(all(target_os = "android", feature = "handheld"), allow(unreachable_code))]
impl Hw for AutoHw {
    fn brightness(&self) -> Option<u8> {
        #[cfg(all(target_os = "android", feature = "handheld"))]
        {
            return crate::android_controls::brightness();
        }
        if self.caps.backlight {
            self.real.brightness()
        } else {
            self.mock.brightness()
        }
    }
    fn set_brightness(&self, pct: u8) {
        #[cfg(all(target_os = "android", feature = "handheld"))]
        {
            return crate::android_controls::set_brightness(pct);
        }
        if self.caps.backlight {
            self.real.set_brightness(pct)
        } else {
            self.mock.set_brightness(pct)
        }
    }
    fn persist_brightness(&self, pct: u8) {
        #[cfg(all(target_os = "android", feature = "handheld"))]
        {
            return crate::android_controls::set_brightness(pct); // the Activity keeps it
        }
        if self.caps.backlight {
            self.real.persist_brightness(pct)
        } else {
            self.mock.persist_brightness(pct)
        }
    }
    fn volume(&self) -> Option<u8> {
        #[cfg(all(target_os = "android", feature = "handheld"))]
        {
            return crate::android_controls::levels().map(|l| l.percent());
        }
        if self.caps.volume {
            self.real.volume()
        } else {
            self.mock.volume()
        }
    }
    fn volume_levels(&self) -> Option<crate::volume_steps::Levels> {
        #[cfg(all(target_os = "android", feature = "handheld"))]
        {
            return crate::android_controls::levels();
        }
        None
    }
    fn set_volume_index(&self, index: u32) {
        #[cfg(all(target_os = "android", feature = "handheld"))]
        {
            return crate::android_controls::set_volume_index(index);
        }
        let _ = index;
    }
    fn muted(&self) -> Option<bool> {
        #[cfg(all(target_os = "android", feature = "handheld"))]
        {
            return crate::android_controls::levels().map(|l| l.muted);
        }
        if self.caps.volume {
            self.real.muted()
        } else {
            self.mock.muted()
        }
    }
    fn set_volume(&self, pct: u8) {
        #[cfg(all(target_os = "android", feature = "handheld"))]
        {
            crate::android_controls::set_volume(pct);
            crate::ui_sound::recheck_mute();
            return;
        }
        if self.caps.volume {
            self.real.set_volume(pct)
        } else {
            self.mock.set_volume(pct)
        }
    }
    fn sound(&self) -> Option<crate::audio_route::Sound> {
        #[cfg(all(target_os = "android", feature = "handheld"))]
        {
            return Some(if crate::platform::is_speaker() { crate::audio_route::Sound::Speaker } else { crate::audio_route::Sound::Bluetooth(None) });
        }
        if self.caps.volume {
            self.real.sound()
        } else {
            self.mock.sound()
        }
    }
    fn volume_is_costly(&self) -> bool {
        self.caps.volume && self.real.volume_is_costly()
    }
    fn wifi(&self) -> Option<bool> {
        if self.wifi_absent() {
            None
        } else if self.wifi_is_real() {
            self.real.wifi()
        } else {
            self.mock.wifi()
        }
    }
    fn wifi_radio(&self) -> Radio {
        if self.wifi_absent() {
            Radio::Absent
        } else if self.wifi_is_real() {
            self.real.wifi_radio()
        } else {
            self.mock.wifi_radio()
        }
    }
    fn set_wifi(&self, on: bool) -> Result<(), String> {
        if self.wifi_absent() {
            Err("This device has no Wi-Fi.".into())
        } else if self.wifi_is_real() {
            self.real.set_wifi(on)
        } else {
            self.mock.set_wifi(on)
        }
    }
    fn wifi_wanted(&self) -> Option<bool> {
        if self.wifi_is_real() {
            self.real.wifi_wanted()
        } else {
            self.mock.wifi_wanted()
        }
    }
    fn persist_wifi(&self, on: bool) -> bool {
        if self.wifi_is_real() {
            self.real.persist_wifi(on)
        } else {
            self.mock.persist_wifi(on)
        }
    }
    fn bluetooth(&self) -> Option<bool> {
        if self.caps.bluetooth {
            self.real.bluetooth()
        } else if no_bluetooth() {
            // No chip and no stick: no pretend radio (the quick settings leave the row out on None).
            None
        } else {
            self.mock.bluetooth()
        }
    }
    fn set_bluetooth(&self, on: bool) {
        if self.caps.bluetooth {
            self.real.set_bluetooth(on)
        } else if !no_bluetooth() {
            self.mock.set_bluetooth(on)
        }
    }
    fn battery(&self) -> Option<Battery> {
        if self.caps.battery {
            self.real.battery()
        } else {
            self.mock.battery()
        }
    }
    fn timezone(&self) -> Option<String> {
        if self.caps.time {
            self.real.timezone()
        } else {
            self.mock.timezone()
        }
    }
    fn timezone_chosen(&self) -> bool {
        if self.caps.time {
            self.real.timezone_chosen()
        } else {
            self.mock.timezone_chosen()
        }
    }
    fn keep_zone_as_chosen(&self) {
        if self.caps.time {
            self.real.keep_zone_as_chosen()
        } else {
            self.mock.keep_zone_as_chosen()
        }
    }
    fn set_timezone(&self, zone: &str) -> Result<(), String> {
        if self.caps.time {
            self.real.set_timezone(zone)
        } else {
            self.mock.set_timezone(zone)
        }
    }
    fn zones(&self) -> Vec<String> {
        let z = if self.caps.time { self.real.zones() } else { self.mock.zones() };
        if z.is_empty() {
            self.mock.zones()
        } else {
            z
        }
    }
    fn zone_offset(&self, zone: &str, at: i64) -> Option<i32> {
        if self.caps.time {
            self.real.zone_offset(zone, at)
        } else {
            self.mock.zone_offset(zone, at)
        }
    }
    /// Reading the regulatory domain changes nothing, so it is the real one wherever `iw` answers (the mock where it doesn't).
    fn regdomain(&self) -> Option<String> {
        self.real.regdomain().or_else(|| self.mock.regdomain())
    }
    fn zoneinfo_file(&self, name: &str) -> Option<String> {
        if self.caps.time {
            self.real.zoneinfo_file(name)
        } else {
            self.mock.zoneinfo_file(name)
        }
    }
    fn ntp(&self) -> NtpState {
        if self.caps.time {
            self.real.ntp()
        } else {
            self.mock.ntp()
        }
    }
    fn sync_time(&self) {
        if self.caps.time {
            self.real.sync_time()
        } else {
            self.mock.sync_time()
        }
    }
    fn set_clock(&self, unix: i64) -> Result<ClockSet, String> {
        if self.caps.time {
            self.real.set_clock(unix)
        } else {
            self.mock.set_clock(unix)
        }
    }
    fn ram_booted(&self) -> bool {
        if self.caps.power {
            self.real.ram_booted()
        } else {
            self.mock.ram_booted()
        }
    }
    fn boot_menu_supported(&self) -> bool {
        if self.caps.power {
            self.real.boot_menu_supported()
        } else {
            self.mock.boot_menu_supported()
        }
    }
    fn power(&self, action: PowerAction) -> Result<(), String> {
        if self.caps.power {
            self.real.power(action)
        } else {
            self.mock.power(action)
        }
    }
}

// ---------------------------------------------------------------------------------------------------
// Slow things off the UI thread

type Job = Box<dyn FnOnce() + Send>;

/// Runs jobs one after the other on a thread of its own. Jobs with the same key that are still waiting
/// when a newer one arrives are dropped: holding Vol+ queues twenty `volume N` calls, only the last matters.
#[derive(Clone)]
pub struct Worker {
    tx: Sender<(&'static str, Job)>,
}

impl Default for Worker {
    fn default() -> Self {
        Self::new()
    }
}

impl Worker {
    pub fn new() -> Self {
        let (tx, rx) = channel::<(&'static str, Job)>();
        std::thread::spawn(move || {
            while let Ok(first) = rx.recv() {
                let mut batch = vec![first];
                batch.extend(rx.try_iter());
                // Keep the last job of each key, in the order they were last submitted.
                let mut keep: Vec<(&'static str, Job)> = Vec::new();
                for (key, job) in batch.into_iter().rev() {
                    if key.is_empty() || !keep.iter().any(|(k, _)| *k == key) {
                        keep.push((key, job));
                    }
                }
                for (_, job) in keep.into_iter().rev() {
                    job();
                }
            }
        });
        Worker { tx }
    }

    /// A worker without a thread: what it is given never runs.
    pub fn without_thread() -> Self {
        Worker { tx: channel().0 }
    }

    /// `key` "" never replaces anything.
    pub fn submit(&self, key: &'static str, job: impl FnOnce() + Send + 'static) {
        let _ = self.tx.send((key, Box::new(job)));
    }
}

pub type SharedHw = Arc<dyn Hw>;

/// The TrimUI Brick's sound as pocket-ui keeps it in its state folder (`BRICK_STATE`): the volume in percent (the
/// newest curve's file, the older one's) and whether the slider mutes it (`brick-muted`). What `hwroot/usr/bin/pactl`
/// answers, read without starting a process: that stand-in is a shell script running `amixer`, `sed` and `head`, and
/// the menu sounds' mute check started it twice per move (about 90 processes per 20 moves, 15.11.2026). None without
/// a volume file.
pub fn brick_sink(state: &Path) -> Option<(u32, bool)> {
    let pct = ["brick-volume-curve3", "brick-volume-curve2"]
        .iter()
        .find_map(|file| std::fs::read_to_string(state.join(file)).ok().and_then(|s| s.trim().parse::<u32>().ok()).filter(|v| *v <= 100))?;
    Some((pct, brick_muted(state)))
}

/// BaseOS's sound as its `volume` helper keeps it in `BASEOS_STATE`: what `deploy/baseos/hwroot/usr/bin/pactl` answers,
/// read without starting that shell script. Mute is looked at first, as the helper does, so an unmute never pairs with an
/// older level; 0 % counts as muted, and no readable level is the helper's first one.
#[cfg(feature = "brick")]
pub fn baseos_sink(state: &Path) -> (u32, bool) {
    let muted = state.join("baseos-muted").exists();
    let pct = crate::audio_route::read_baseos_volume(state).map_or(60, u32::from);
    (pct, muted || pct == 0)
}

/// The volume and mute on a host whose own `volume` helper keeps both in state files (BaseOS, the Brick), read from those
/// files. None where a program has to be asked: PipeWire, dArkOS (its volume lives in an ALSA control), or a Brick
/// without a stored volume yet.
#[cfg(feature = "brick")]
pub fn state_file_sink() -> Option<(u32, bool)> {
    let state = |key: &str| std::env::var_os(key).filter(|p| !p.is_empty()).map(PathBuf::from);
    if crate::baseos::host() {
        return Some(baseos_sink(&state("BASEOS_STATE").unwrap_or_else(|| "/tmp".into())));
    }
    if crate::device::brick() {
        return state("BRICK_STATE").and_then(|s| brick_sink(&s));
    }
    None
}

/// The slider's mute. The speaker amplifier override also applies while other outputs remain audible: only the slider
/// marker freezes the shared headphone/Bluetooth volume.
fn brick_muted(state: &Path) -> bool {
    state.join("brick-muted").exists()
}

#[cfg(test)]
mod tests {
    /// 27.11.2026, RG556: "+/- jumps much too far". Never more than about 3 dB a press on PipeWire's cubic curve, the same
    /// levels down and up again, 5 % steps elsewhere as before.
    #[test]
    fn fine_volume_steps_stay_within_three_db_and_retrace_their_way() {
        let db = |p: u8| 60.0 * (f64::from(p) / 100.0).log10();
        let mut down = vec![100u8];
        while *down.last().unwrap() > 0 {
            down.push(volume_step(*down.last().unwrap(), -1, true));
        }
        assert_eq!(&down[..13], &[100, 95, 90, 85, 80, 75, 70, 65, 60, 55, 50, 45, 40]);
        assert!(down.contains(&25) && down.contains(&10) && down.ends_with(&[5, 0]) && down.len() == 32, "{down:?}");
        for w in down.windows(2).filter(|w| w[1] >= 10) {
            assert!(db(w[0]) - db(w[1]) <= 3.5, "{} -> {}: {:.1} dB", w[0], w[1], db(w[0]) - db(w[1]));
        }
        let mut up = vec![0u8];
        while *up.last().unwrap() < 100 {
            up.push(volume_step(*up.last().unwrap(), 1, true));
        }
        up.reverse();
        assert_eq!(up, down, "the way up is the way down");
        assert_eq!((volume_step(50, 1, false), volume_step(50, -1, false), volume_step(3, -1, false)), (55, 45, 0), "other devices: 5 %");
        assert_eq!(volume_step(100, 1, true), 100);
        assert_eq!((volume_step(37, 1, true), volume_step(37, -1, true)), (40, 36), "a level between the steps goes to the next one");
        assert_eq!(volume_step(4, -1, true), 0);
    }

    use super::*;
    use crate::testutil::TestDir;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// BaseOS: a zone chosen in pocket-ui is still the zone after a restart. Its boot rebuilds `/run/localtime` from
    /// `/data/timezone` and start.sh points the stand-in root's `etc/localtime` at `/run/localtime` again, so the choice has
    /// to go through BaseOS's own `timedatectl`. Red before: the Brick writer only repointed the stand-in link, which the
    /// next boot replaced (back to UTC).
    #[cfg(feature = "brick")]
    #[test]
    fn a_baseos_zone_choice_survives_a_restart() {
        const CHILD: &str = "POCKETUI_TEST_BASEOS_TZ";
        if std::env::var_os(CHILD).is_some() {
            RealHw::system().set_timezone("Europe/Berlin").expect("BaseOS takes the zone");
            return;
        }
        let dir = TestDir::new("baseos-tz");
        let root = dir.join("hw");
        let zones = root.join("usr/share/zoneinfo");
        for z in ["Etc/UTC", "Europe/Berlin"] {
            std::fs::create_dir_all(zones.join(z).parent().unwrap()).unwrap();
            std::fs::write(zones.join(z), format!("TZif {z}")).unwrap();
        }
        let (data, run) = (dir.join("data"), root.join("run"));
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&run).unwrap();
        std::fs::create_dir_all(root.join("etc")).unwrap();
        let runl = run.join("localtime");
        // What BaseOS's boot does (`timedatectl apply` in rcS) and what start.sh does with the stand-in root.
        let boot = || {
            let zone = std::fs::read_to_string(data.join("timezone")).map(|z| z.trim().to_string()).unwrap_or_else(|_| "Etc/UTC".into());
            let _ = std::fs::remove_file(&runl);
            std::os::unix::fs::symlink(zones.join(&zone), &runl).unwrap();
            let _ = std::fs::remove_file(root.join("etc/localtime"));
            std::os::unix::fs::symlink(&runl, root.join("etc/localtime")).unwrap();
        };
        boot();
        // BaseOS's timedatectl in its own steps: the name on /data, /run/localtime relinked.
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let td = bin.join("timedatectl");
        std::fs::write(
            &td,
            format!(
                "#!/bin/sh\n[ \"$1\" = set-timezone ] || exit 2\n[ -f '{z}'/\"$2\" ] || exit 1\nprintf '%s\\n' \"$2\" >'{d}/timezone.n' && mv -f '{d}/timezone.n' '{d}/timezone' || exit 1\nrm -f '{r}.n'; ln -s '{z}'/\"$2\" '{r}.n' && mv -f '{r}.n' '{r}'\n",
                z = zones.display(),
                d = data.display(),
                r = runl.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&td, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["system_ctl::tests::a_baseos_zone_choice_survives_a_restart", "--exact", "--nocapture"])
            .env(CHILD, "1")
            .env("POCKETUI_HOST", "baseos")
            .env("POCKETUI_HW_ROOT", &root)
            .env("PATH", path)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && stdout.contains("1 passed"), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(RealHw::with_root(&root).timezone().as_deref(), Some("Europe/Berlin"), "the zone holds in this run");
        boot();
        assert_eq!(RealHw::with_root(&root).timezone().as_deref(), Some("Europe/Berlin"), "and after the next start");
        assert_eq!(std::fs::read_to_string(root.join("storage/.config/pocket-ui/timezone")).unwrap().trim(), "Europe/Berlin");
    }

    /// PaperPlaneOS, with the zone data its package ships and the links its start script makes: a chosen zone moves the
    /// clock of pocket-ui and of what it starts at once, is kept on the card for the next start, and moves no file time.
    #[cfg(feature = "brick")]
    #[test]
    fn a_paperplane_zone_choice_moves_the_clock_at_once() {
        const CHILD: &str = "POCKETUI_TEST_PAPERPLANE_TZ";
        // 1 January and 1 July 2027, 00:00 UTC.
        const WINTER: i64 = 1_798_761_600;
        const SUMMER: i64 = 1_814_400_000;
        let offset = crate::timezone::utc_offset_now;
        let program_sees = || {
            let out = std::process::Command::new("date").args(["-d", &format!("@{WINTER}"), "+%H:%M"]).output().unwrap();
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        if let Some(save) = std::env::var_os(CHILD) {
            let written = || std::fs::metadata(&save).unwrap().modified().unwrap();
            let before = written();
            assert!(!crate::device::hides_here("time"), "the Time page is there");
            let hw = AutoHw::detect();
            assert!(hw.caps.time, "the real clock, not a made-up one");
            assert_eq!((hw.timezone().as_deref(), offset(WINTER), program_sees().as_str()), (Some("UTC"), 0, "00:00"));
            let zones = hw.zones();
            for z in ["America/New_York", "Asia/Kolkata", "Europe/Berlin", "UTC"] {
                assert!(zones.iter().any(|have| have == z), "{z} is offered");
            }
            assert_eq!(hw.zone_offset("Asia/Kolkata", WINTER), Some(19_800), "the list shows each zone's offset");
            assert!(hw.zoneinfo_file("zone.tab").is_some_and(|t| t.contains("Europe/Berlin")));
            let kept = PathBuf::from(std::env::var_os("POCKETUI_HW_ROOT").unwrap()).join("storage/.config/pocket-ui/timezone");
            std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
            std::fs::write(&kept, "Europe/Berlin".repeat(10)).unwrap();
            assert!(!hw.timezone_chosen(), "a file grown large names no zone");
            hw.set_timezone("Europe/Berlin").expect("the zone is taken");
            assert!(hw.timezone_chosen());
            assert_eq!((offset(WINTER), offset(SUMMER), program_sees().as_str()), (3600, 7200, "01:00"));
            assert_eq!(AutoHw::detect().timezone().as_deref(), Some("Europe/Berlin"), "a pocket-ui started again");
            assert_eq!(written(), before);
            return;
        }
        let dir = TestDir::new("paperplane-tz");
        let root = dir.join("hw");
        let zones = crate::testutil::manifest_dir().join("deploy/paperplane/frontend/overlay/frontend/pocket-ui/app/zoneinfo");
        for folder in ["usr/share", "etc", "run/systemd/system", "storage/.config"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        std::os::unix::fs::symlink(&zones, root.join("usr/share/zoneinfo")).unwrap();
        std::os::unix::fs::symlink("../usr/share/zoneinfo/UTC", root.join("etc/localtime")).unwrap();
        let save = dir.join("game.srm");
        std::fs::write(&save, b"save").unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["system_ctl::tests::a_paperplane_zone_choice_moves_the_clock_at_once", "--exact", "--nocapture"])
            .env(CHILD, &save)
            .env("POCKETUI_HOST", "paperplane")
            .env("POCKETUI_DEVICE", "rg35xx-sp")
            .env("POCKETUI_HW_ROOT", &root)
            .env("TZ", zones.join("UTC"))
            .env_remove("POCKETUI_MOCK")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && stdout.contains("1 passed"), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(std::fs::read_to_string(root.join("storage/.config/pocket-ui/timezone")).unwrap(), "Europe/Berlin\n",
                   "the name the start script reads");
    }

    /// A system helper that never answers (brightness, volume, bluetooth, the time service behind a hung PMIC: RG556,
    /// 29.11.2026) cost the calling thread for good; the power menu then could not restart the device. Every runner
    /// has a limit now and says false/None in time.
    #[test]
    fn a_helper_that_hangs_gives_up_in_time() {
        let t = std::time::Instant::now();
        assert!(!run("sh", &["-c", "sleep 20"], Duration::from_millis(200)), "a hung helper is a failure");
        assert_eq!(run_out("sh", &["-c", "echo late; sleep 20"], Duration::from_millis(200)), None);
        assert!(t.elapsed() < Duration::from_secs(5), "waited {:?} for hung helpers", t.elapsed());
        // Helpers that answer behave as before.
        assert!(run("sh", &["-c", "exit 0"], QUICK));
        assert!(!run("sh", &["-c", "exit 1"], QUICK));
        assert_eq!(run_out("sh", &["-c", "echo Mute: no"], QUICK).as_deref().and_then(parse_pactl_mute), Some(false));
        assert!(!run("pocket-ui-no-such-helper", &[], QUICK));
    }

    /// Android's handheld view has no time service of ours: the mock's zone (New York) became the process's TZ and every
    /// local time there (Two versions, Pocket Sync's "3 min ago", the evening light, play days) was 5 h behind Vienna
    /// (Mini V2, 19.11.2026; the header clock is Android's own text, so it looked right). On Android the system's zone
    /// rules libc; elsewhere without a time service the mock still does.
    #[test]
    fn android_keeps_its_own_time_zone() {
        assert!(!mock_owns_clock(false, true), "Android: libc follows the system's zone");
        assert!(mock_owns_clock(false, false), "a Linux device without the time service: the mock's zone");
        assert!(!mock_owns_clock(true, false), "the real time service owns it");
        // The New York default stays the mock's, so it must never reach Android's clock.
        assert_eq!(MockState::default().zone, "America/New_York");
    }

    #[test]
    fn file_source_rule_real_hardware_preferences() {
        let d=TestDir::new("realhw-file-rule");
        put(&d,"etc/profile.d/001-functions","set_setting() { :; }\n");
        let cfg="storage/.config/system/configs/system.cfg";
        let zones="usr/config/system/configs/tz";
        let table="usr/share/zoneinfo/zone.tab";
        for (rel,seed) in [
            (cfg,b"wifi.enabled=1\nsystem.timezone=Europe/Vienna\n".as_slice()),
            (zones,b"UTC\nEurope/Vienna\n".as_slice()),
            (table,b"AT\t+4813+01620\tEurope/Vienna\n".as_slice()),
            ("brick-volume-curve3",b"37\n".as_slice()),
            ("brick-volume-curve2",b"37\n".as_slice()),
        ] {
            let file=d.join(rel);std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            for (label,bytes) in crate::file_faults::faults(seed) {
                let _=std::fs::remove_file(&file);if let Some(bytes)=bytes {std::fs::write(&file,bytes).unwrap();}
                let hw=RealHw::with_root(&d);
                if rel==cfg {let wanted=hw.wifi_wanted();let chosen=hw.timezone_chosen();if label=="valid" {assert_eq!(wanted,Some(true));assert!(chosen);}}
                else if rel==zones {let got=hw.zones();if label=="valid" {assert!(got.contains(&"UTC".into()));}assert!(got.iter().all(|n|!n.trim().is_empty()));}
                else if rel==table {let got=hw.zoneinfo_file("zone.tab");if label=="valid" {assert!(got.unwrap().contains("Europe/Vienna"));}}
                else {let got=brick_sink(&d);if label=="valid" {assert_eq!(got,Some((37,false)));}assert!(got.is_none_or(|(v,_)|v<=100));}
            }
            let _=std::fs::remove_file(file);
        }
    }

    #[test]
    fn the_bricks_sound_is_read_from_its_state_files() {
        let d = TestDir::new("brick-sink");
        assert_eq!(brick_sink(&d), None, "no volume file: ask pactl");
        std::fs::write(d.join("brick-volume-curve2"), "35\n").unwrap();
        assert_eq!(brick_sink(&d), Some((35, false)));
        std::fs::write(d.join("brick-volume-curve3"), "42\n").unwrap();
        assert_eq!(brick_sink(&d), Some((42, false)), "the newest curve first");
        std::fs::write(d.join("brick-muted"), "").unwrap();
        assert_eq!(brick_sink(&d), Some((42, true)));
        std::fs::write(d.join("brick-volume-curve3"), "250\n").unwrap();
        assert_eq!(brick_sink(&d), Some((35, true)), "a damaged file is passed over");
    }

    /// Read in-process, BaseOS's sound is what its `pactl` stand-in says, for every state its `volume` helper leaves behind.
    #[cfg(all(target_os = "linux", feature = "brick"))]
    #[test]
    fn baseoss_sound_from_its_state_files_is_what_its_pactl_answers() {
        let d = TestDir::new("baseos-sink");
        let shim = Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/baseos/hwroot/usr/bin/pactl");
        let ask = |what: &str| {
            let out = Command::new("sh").arg(&shim).arg(what).env("BASEOS_STATE", &*d).env_remove("BASEOS_FIRST_VOLUME").output().unwrap();
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        for level in [None, Some("60\n"), Some("1\n"), Some("0\n"), Some("100\n"), Some("250\n"), Some(""), Some("junk\n")] {
            for muted in [false, true] {
                let (file, marker) = (d.join("baseos-volume"), d.join("baseos-muted"));
                match level {
                    Some(l) => std::fs::write(&file, l).unwrap(),
                    None => { let _ = std::fs::remove_file(&file); }
                }
                if muted { std::fs::write(&marker, "").unwrap(); } else { let _ = std::fs::remove_file(&marker); }
                let shell = (parse_pactl_volume(&ask("get-sink-volume")).unwrap() as u32, parse_pactl_mute(&ask("get-sink-mute")).unwrap());
                assert_eq!(baseos_sink(&d), shell, "level {level:?}, muted {muted}");
            }
        }
    }

    #[test]
    fn an_unset_gpu_overclock_gets_the_stock_clock() {
        // ROCKNIX 20261001 leaves the GPU at its highest OPP (925 MHz) when the setting is empty or missing.
        assert!(gpu_overclock_unset("system.cpugovernor=ondemand\ngpu-overclock-speed=\n"));
        assert!(gpu_overclock_unset("system.cpugovernor=ondemand\n"));
        assert!(!gpu_overclock_unset("gpu-overclock-speed=0\n"), "stock, chosen");
        assert!(!gpu_overclock_unset("gpu-overclock-speed=670\n"), "an overclock the player chose stays");
        assert!(gpu_overclock_unset("#gpu-overclock-speed=750\n"), "commented out counts as unset");
    }

    #[test]
    fn a_mock_start_leaves_gpu_and_system_settings_alone_and_a_missing_gpu_never_runs_the_helper() {
        let d = TestDir::new("gpu-cap-host");
        let root: &Path = &d;
        let script = root.join("usr/lib/autostart/quirks/platforms/SM8250/bin/gpu_overclock");
        let cfg = root.join("storage/.config/system/configs/system.cfg");
        let gpu = root.join("sys/gpu/max_freq");
        put(root, "etc/os-release", "HW_DEVICE=\"SM8250\"\n");
        put(root, "etc/profile", &format!("export GPU_FREQ='{}'\n", gpu.parent().unwrap().display()));
        put(root, "sys/gpu/max_freq", "650000000\n");
        put(root, "storage/.config/system/configs/system.cfg", "chosen=keep\n");
        std::fs::create_dir_all(script.parent().unwrap()).unwrap();
        crate::testutil::write_executable(&script, format!(
            "#!/bin/sh\nprintf '587000000\\n' > \"$GPU_FREQ/max_freq\"\nprintf called > \"$0.called\"\nprintf changed > '{}'\n", cfg.display()));
        let called = script.with_file_name("gpu_overclock.called");
        cap_gpu_at(root, true);
        assert_eq!(std::fs::read_to_string(&gpu).unwrap(), "650000000\n", "a mock start leaves the player's clock alone");
        assert_eq!(std::fs::read_to_string(&cfg).unwrap(), "chosen=keep\n", "a preview cannot rewrite system settings");
        assert!(!called.exists());
        cap_gpu_at(root, false);
        assert_eq!(std::fs::read_to_string(&gpu).unwrap(), "587000000\n", "a real GPU still gets its safe stock cap");
        assert!(called.exists());
        std::fs::remove_file(&called).unwrap();
        put(root, "etc/profile", "unset GPU_FREQ\n");
        cap_gpu_at(root, false);
        assert!(!called.exists(), "an image with no GPU must never run a helper that writes /max_freq");
    }

    /// A ROCKNIX card as it ships: the SM8250 `gpu_overclock` (copied into every image, like on beebono's T618
    /// beta-20260818), the board's own GPU clock and no overclock chosen. Returns the GPU's max_freq and system.cfg after
    /// pocket-ui's start.
    fn gpu_after_start(name: &str, hw_device: Option<&str>, compatible: &[u8], max_freq: &str) -> (String, String) {
        let d = TestDir::new(&format!("gpu-cap-{name}"));
        let root: &Path = &d;
        let script = root.join("usr/lib/autostart/quirks/platforms/SM8250/bin/gpu_overclock");
        let cfg = root.join("storage/.config/system/configs/system.cfg");
        let gpu = root.join("sys/gpu");
        if let Some(hw) = hw_device {
            // As ROCKNIX writes it (double quotes), unless the fixture gives its own quoting.
            let hw = if hw.starts_with('\'') { hw.to_string() } else { format!("\"{hw}\"") };
            put(root, "etc/os-release", &format!("NAME=\"ROCKNIX\"\nHW_DEVICE={hw}\n"));
        }
        let dt = root.join("sys/firmware/devicetree/base/compatible");
        std::fs::create_dir_all(dt.parent().unwrap()).unwrap();
        std::fs::write(&dt, compatible).unwrap();
        put(root, "etc/profile", &format!("export GPU_FREQ='{}'\n", gpu.display()));
        put(root, "sys/gpu/max_freq", max_freq);
        put(root, "storage/.config/system/configs/system.cfg", "system.cpugovernor=ondemand\n");
        std::fs::create_dir_all(script.parent().unwrap()).unwrap();
        // The SM8250 script's `0` case: 587 MHz into max_freq and the choice into system.cfg.
        crate::testutil::write_executable(&script, format!(
            "#!/bin/sh\n[ \"$1\" = 0 ] || exit 1\nprintf '587000000\\n' > \"$GPU_FREQ/max_freq\"\nprintf 'gpu-overclock-speed=0\\n' >> '{}'\n", cfg.display()));
        cap_gpu_at(root, false);
        (std::fs::read_to_string(gpu.join("max_freq")).unwrap(), std::fs::read_to_string(&cfg).unwrap())
    }

    #[test]
    fn only_the_sm8250_card_gets_the_587_mhz_gpu_cap() {
        // The SM8250 handhelds: ROCKNIX leaves their Adreno 650 at 925 MHz without a choice (froze the Mini V2 in PS2).
        for (name, hw, compatible) in [
            ("miniv2", Some("SM8250"), &b"retroidpocket,rpminiv2\0qcom,sm8250\0"[..]),
            ("rp5", Some("SM8250"), b"retroidpocket,rp5\0qcom,sm8250\0"),
            ("flip2", Some("SM8250"), b"retroidpocket,rpflip2\0qcom,sm8250\0"),
            ("thorlite", Some("SM8250"), b"ayn,thorlite\0qcom,sm8250\0"),
            ("sm8250-board-only", None, b"retroidpocket,rpminiv2\0qcom,sm8250\0"),
            ("single-quoted", Some("'SM8250'"), b"retroidpocket,rpminiv2\0qcom,sm8250\0"),
        ] {
            let (max, cfg) = gpu_after_start(name, hw, compatible, "925000000\n");
            assert_eq!(max, "587000000\n", "{name}: the SM8250 stock clock");
            assert!(cfg.contains("gpu-overclock-speed=0"), "{name}: the choice is saved for the next boot");
        }
        // Every other ROCKNIX family has the SM8250 script on its card too, and its own stock clock above 587 MHz.
        for (name, hw, compatible, stock) in [
            // RG Rotate: Mali-G52 MC2, OPPs 384/512/614.4/768/850 MHz (beebono beta-20260818): was held at 512 MHz.
            ("rgrotate", Some("T618"), &b"sprd,ums512-1h10\0sprd,ums512\0"[..], "850000000\n"),
            // RG556 card: the RK3566 userland on a UMS9620 board (Mali-G57 up to 858 MHz).
            ("rg556", Some("RK3566"), b"sprd,ums9620-2h10\0sprd,ums9620\0", "858000000\n"),
            ("h700", Some("H700"), b"anbernic,rg35xx-plus\0allwinner,sun50i-h700\0", "600000000\n"),
            ("rk3566", Some("RK3566"), b"powkiddy,x55\0rockchip,rk3566\0", "800000000\n"),
            ("rk3326", Some("RK3326"), b"anbernic,rg351v\0rockchip,rk3326\0", "520000000\n"),
            ("sm6115", Some("SM6115"), b"qcom,sm6115\0", "1114800000\n"),
            ("sm8650", Some("SM8650"), b"qcom,sm8650\0", "903000000\n"),
            ("sm8750", Some("SM8750"), b"qcom,sm8750\0", "1100000000\n"),
            ("sm8550", Some("SM8550"), b"ayn,odin2\0qcom,sm8550\0", "680000000\n"),
            // No os-release: only a qcom,sm8250 board counts.
            ("rg556-board-only", None, b"sprd,ums9620-2h10\0sprd,ums9620\0", "858000000\n"),
            ("rgrotate-board-only", None, b"sprd,ums512-1h10\0sprd,ums512\0", "850000000\n"),
            // An os-release that names another family wins over a stray board string.
            ("t618-named", Some("T618"), b"qcom,sm8250\0", "850000000\n"),
        ] {
            let (max, cfg) = gpu_after_start(name, hw, compatible, stock);
            assert_eq!(max, stock, "{name}: the GPU keeps its own clock");
            assert!(!cfg.contains("gpu-overclock-speed"), "{name}: no SM8250 choice lands in system.cfg");
        }
    }

    fn fake_root(name: &str) -> crate::testutil::TestDir {
        TestDir::new(&format!("sysctl-{name}"))
    }

    fn put(root: &Path, file: &str, content: &str) {
        let p = root.join(file);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, content).unwrap();
    }

    /// R36S hand test 20.11.2026 #13/#15e: every ROCKNIX card has `rocknix-bluetooth`, so Bluetooth counted as there on
    /// the R36S (no chip) and Settings and the quick settings showed a row that did nothing. A controller (an adapter in
    /// /sys/class/bluetooth or a Bluetooth rfkill switch) is what says it is there; a board with a chip keeps the old rule.
    #[test]
    fn bluetooth_needs_a_controller_on_a_board_without_a_chip() {
        let t = fake_root("bt-none");
        let hw = RealHw::with_root(t.to_path_buf());
        assert!(!hw.bluetooth_controller(), "nothing in /sys/class/bluetooth");
        put(&t, "sys/class/bluetooth/hci0:12/x", "");
        assert!(!hw.bluetooth_controller(), "a link alone is no adapter");
        put(&t, "sys/class/bluetooth/hci0/name", "stick");
        assert!(hw.bluetooth_controller(), "an adapter (a USB stick too)");
        let r = fake_root("bt-rfkill");
        put(&r, "sys/class/rfkill/rfkill1/type", "bluetooth");
        assert!(RealHw::with_root(r.to_path_buf()).bluetooth_controller(), "a Bluetooth rfkill switch");
        let w = fake_root("bt-wlan-only");
        put(&w, "sys/class/rfkill/rfkill0/type", "wlan");
        assert!(!RealHw::with_root(w.to_path_buf()).bluetooth_controller(), "a Wi-Fi switch is no Bluetooth");

        assert!(!radio_or_stick(false, false), "R36S without a stick: no Bluetooth");
        assert!(radio_or_stick(false, true), "R36S with a USB stick plugged in before the start");
        assert!(radio_or_stick(true, false), "a board with its chip keeps the old rule");
    }

    /// BaseOS: the Bluetooth switch used to need ROCKNIX's helper, so it showed the mock. The card's
    /// service in the stand-in root is what makes Bluetooth real; a board whose root has neither file (RG28XX, RG35XX 2024:
    /// start.sh links nothing there) has none, and `no_bluetooth` then leaves the row out instead of pretending.
    #[test]
    fn baseos_bluetooth_is_real_only_with_the_card_service_linked() {
        let r = fake_root("baseos-bt");
        let hw = RealHw::with_root(r.to_path_buf());
        assert!(!hw.card_bluetooth_helpers(), "a board without a radio: nothing linked");
        put(&r, "usr/bin/brick-bluetooth", "#!/bin/sh\n");
        assert!(!hw.card_bluetooth_helpers(), "the service without its bluetoothctl is not enough");
        put(&r, "usr/bin/brick-bluetoothctl", "#!/bin/sh\n");
        assert!(hw.card_bluetooth_helpers());
    }

    /// BaseOS: one image for the RG35XX Plus and the radio-less RG35XX 2024 says Wi-Fi for both. Without a radio right now the
    /// Wi-Fi pages say "no radio", never the mock's pretend networks; a Plus whose chip shows up later turns real on the next look.
    /// ROCKNIX and the Brick keep their rules (a board with a chip that is still starting stays on the mock until it is there).
    #[test]
    fn baseos_without_a_radio_says_absent_and_a_late_chip_turns_real() {
        let r = fake_root("baseos-late-wifi");
        put(&r, "usr/bin/wifictl", "#!/bin/sh\n");
        let hw = RealHw::with_root(r.to_path_buf());
        // RG35XX 2024 (or a Plus a second after boot): no wlan rfkill yet.
        assert!(!hw.has_wifi());
        assert!(wifi_absent_for(hw.has_wifi(), true, false, false, true), "BaseOS: no pretend radio");
        assert!(!wifi_absent_for(hw.has_wifi(), true, false, false, false), "ROCKNIX/Brick: unchanged rule");
        assert!(!wifi_absent_for(hw.has_wifi(), true, false, true, true), "a desktop preview (POCKETUI_MOCK) keeps its mock");
        assert!(wifi_absent_for(false, false, false, false, false), "RG28XX: no chip on any host");
        // The 8821cs driver comes up after pocket-ui: the same live check now finds the radio.
        put(&r, "sys/class/rfkill/rfkill0/type", "wlan");
        put(&r, "sys/class/rfkill/rfkill0/soft", "0");
        put(&r, "sys/class/rfkill/rfkill0/hard", "0");
        assert!(hw.has_wifi(), "late chip found");
        assert!(!wifi_absent_for(hw.has_wifi(), true, false, false, true), "BaseOS Plus with its chip: real Wi-Fi");
    }

    /// One start script serves PaperPlaneOS images with and without radios, and it links the same helpers in both: the rows
    /// follow the image, and a missing radio is never the mock's pretend one.
    #[cfg(all(feature = "brick", target_os = "linux"))]
    #[test]
    fn radio_per_image() {
        for radio in [true, false] {
            let r = fake_root("radio-image");
            for helper in ["brick-bluetooth", "brick-bluetoothctl", "wifictl"] {
                put(&r, &format!("usr/bin/{helper}"), "#!/bin/sh\n");
            }
            if radio {
                put(&r, "etc/ppbt/device.conf", "");
                for (file, text) in [("type", "wlan"), ("soft", "0"), ("hard", "0")] {
                    put(&r, &format!("sys/class/rfkill/rfkill0/{file}"), text);
                }
            }
            crate::paperplane::check_hosts_with(|cmd, _| {
                cmd.env("POCKETUI_HW_ROOT", &*r).env("PPBT_DEVICE_CONF", r.join("etc/ppbt/device.conf"));
            }, |h| {
                let radio = Path::new(&std::env::var_os("PPBT_DEVICE_CONF").unwrap()).exists();
                let card = matches!(h, "paperplane" | "baseos");
                // BaseOS's start script leaves the helpers out instead; here they are.
                assert_eq!(no_bluetooth(), h == "paperplane" && !radio);
                let hw = AutoHw::detect();
                assert_eq!(hw.bluetooth().is_none(), h == "paperplane" && !radio);
                assert_eq!(hw.wifi_radio() == Radio::Absent, card && !radio);
                assert_eq!(hw.set_wifi(true).is_err_and(|e| e == "This device has no Wi-Fi."), card && !radio);
            });
        }
    }

    #[test]
    fn pactl_output_gives_the_percentage() {
        assert_eq!(
            parse_pactl_volume("Volume: front-left: 22937 /  35% / -27.36 dB,   front-right: 22937 /  35% / -27.36 dB\n        balance 0.00"),
            Some(35)
        );
        assert_eq!(parse_pactl_volume("Volume: front-left: 65536 / 100% / 0.00 dB"), Some(100));
        assert_eq!(parse_pactl_volume("Volume: mono: 0 /   0% / -inf dB"), Some(0));
        assert_eq!(parse_pactl_volume("Volume: 70000 / 107% / 1 dB"), Some(100), "over-amplified counts as full");
        assert_eq!(parse_pactl_volume("nothing here"), None);
    }

    #[test]
    fn pactl_output_gives_the_mute_state() {
        assert_eq!(parse_pactl_mute("Mute: yes\n"), Some(true));
        assert_eq!(parse_pactl_mute("Mute: no"), Some(false));
        // An error or another language: not known, so the row shows the level alone.
        assert_eq!(parse_pactl_mute("Failure: No such entity"), None);
        assert_eq!(parse_pactl_mute(""), None);
    }

    #[test]
    fn timedatectl_output_gives_the_ntp_state() {
        assert_eq!(parse_ntp("NTP=yes\nNTPSynchronized=yes\n"), NtpState::Synced);
        assert_eq!(parse_ntp("NTP=yes\nNTPSynchronized=no\n"), NtpState::Waiting);
        assert_eq!(parse_ntp("NTP=no\nNTPSynchronized=yes\n"), NtpState::Off);
        assert_eq!(parse_ntp(""), NtpState::Unknown);
    }

    #[test]
    fn brightness_is_read_and_written_in_percent_of_the_raw_range() {
        let root = fake_root("backlight");
        put(&root, "sys/class/backlight/panel/max_brightness", "255\n");
        put(&root, "sys/class/backlight/panel/brightness", "128\n");
        let hw = RealHw::with_root(&root);
        assert!(hw.has_backlight());
        assert_eq!(hw.brightness(), Some(50));
        hw.set_brightness(100);
        assert_eq!(read(&root.join("sys/class/backlight/panel/brightness")).as_deref(), Some("255"));
        hw.set_brightness(0);
        assert_eq!(
            read(&root.join("sys/class/backlight/panel/brightness")).as_deref(),
            Some("12"),
            "5%, never dark"
        );
        assert_eq!(hw.brightness(), Some(5));
        let empty = fake_root("no-backlight");
        let none = RealHw::with_root(empty.to_path_buf());
        assert!(none.brightness().is_none() && !none.has_backlight());
    }

    /// The RG Rotate's panel (beebono 7.1: `pwm_bl` makes its own CIE 1931 table from the 40 us PWM period, so sysfs says
    /// `max_brightness` 2499 whatever the device tree's `max-brightness` says) is black at a raw 80 or less and equally
    /// dim from 90 to 170; 200 is the first brighter step (Thwonp's measurement, base618 docs/hardware.md, CC-BY-4.0).
    /// The lowest step must stay lit and the next one a visible step up, also after ROCKNIX's own linear
    /// `brightness set` (start, hotkeys), which computes the same raw value. Guards `MIN_BRIGHTNESS` and `STEP`.
    #[test]
    fn the_rg_rotates_lowest_brightness_is_lit_and_the_next_step_is_visible() {
        let root = fake_root("backlight-rotate");
        put(&root, "sys/class/backlight/backlight/max_brightness", "2499\n");
        put(&root, "sys/class/backlight/backlight/brightness", "1249\n");
        let hw = RealHw::with_root(&root);
        let raw = |_: &RealHw| read(&root.join("sys/class/backlight/backlight/brightness")).unwrap().parse::<u32>().unwrap();
        hw.set_brightness(0);
        let lowest = raw(&hw);
        assert!(lowest > 80, "the lowest step {lowest} is black on the Rotate");
        assert_eq!(hw.brightness(), Some(MIN_BRIGHTNESS));
        // ROCKNIX's `brightness set <pct>`: `pct / 100 * max`, cut to a whole number.
        assert_eq!(lowest, MIN_BRIGHTNESS as u32 * 2499 / 100, "pocket-ui and ROCKNIX agree on the lowest step");
        hw.set_brightness(MIN_BRIGHTNESS + STEP);
        assert!(raw(&hw) >= 200, "one step up ({}) is still in the panel's flat dim zone", raw(&hw));
    }

    #[test]
    fn radios_come_from_rfkill_and_a_hard_block_counts() {
        let root = fake_root("rfkill");
        put(&root, "sys/class/rfkill/rfkill0/type", "wlan\n");
        put(&root, "sys/class/rfkill/rfkill0/soft", "0\n");
        put(&root, "sys/class/rfkill/rfkill0/hard", "0\n");
        put(&root, "sys/class/rfkill/rfkill1/type", "bluetooth\n");
        put(&root, "sys/class/rfkill/rfkill1/soft", "1\n");
        put(&root, "sys/class/rfkill/rfkill1/hard", "0\n");
        let hw = RealHw::with_root(&root);
        assert_eq!(hw.wifi(), Some(true));
        assert_eq!(hw.rfkill("bluetooth"), Some(false));
        put(&root, "sys/class/rfkill/rfkill0/hard", "1\n");
        assert_eq!(hw.wifi(), Some(false));
    }

    #[test]
    fn battery_and_charging_status() {
        let root = fake_root("battery");
        put(&root, "sys/class/power_supply/battery/capacity", "81\n");
        put(&root, "sys/class/power_supply/battery/status", "Charging\n");
        let hw = RealHw::with_root(&root);
        let b = hw.battery().unwrap();
        assert_eq!((b.percent, b.charge), (81, Charge::Charging));
        assert_eq!(b.label(), "81%, charging");
        assert_eq!(
            Battery {
                percent: 100,
                charge: Charge::Full
            }
            .label(),
            "Full"
        );
        assert_eq!(
            Battery {
                percent: 40,
                charge: parse_charge("Not charging")
            }
            .label(),
            "40%, plugged in"
        );
    }

    #[test]
    fn unplugged_pocket_uses_battery_power_everywhere_even_with_a_stale_status() {
        use crate::{auto_off, battery, battery_estimate, low_battery, status_corner};

        let root = fake_root("pocket-stale-charge");
        let supplies = "sys/class/power_supply";
        let dir = root.join(supplies).join("battery");
        let hw = RealHw::with_root(&root);
        let write = |file: &str, value: &str| put(&root, &format!("{supplies}/{file}"), value);

        for (file, value) in [
            ("battery/type", "Battery"),
            ("battery/capacity", "85"),
            ("battery/current_now", "335000"),
            ("battery/voltage_now", "4135000"),
            ("pm8150b-charger/type", "USB"),
            ("pm8150b-charger/status", "Discharging"),
            ("pm8150b-charger/online", "0"),
            ("tcpm-source-psy/type", "USB"),
            ("tcpm-source-psy/online", "0"),
            ("ps-controller-battery-test/type", "Battery"),
            ("ps-controller-battery-test/status", "Full"),
            ("ps-controller-battery-test/capacity", "100"),
        ] {
            write(file, value);
        }

        for status in ["Charging", "Full", "Not charging"] {
            write("battery/status", status);
            let corner = status_corner::read(&root.join("net"), &dir).battery.unwrap();
            let sample = battery::read(&dir, 1_000_000).unwrap();
            let estimate = battery_estimate::estimate(&[sample], sample.t);
            let level = low_battery::read(&dir);
            assert_eq!(
                (corner.label(), hw.battery().unwrap().label(), battery::headline(estimate.as_ref()), level.unwrap().external_power),
                ("85%".into(), "85%".into(), "Not enough data yet".into(), false),
                "{status} with both supplies offline",
            );
            assert_eq!((sample.capacity, sample.ma, sample.mv), (85, 335, 4135));
            assert_eq!(auto_off::decide(false, level), auto_off::Verdict::SwitchOff);
        }

        write("battery/status", "Charging");
        write("battery/capacity", "2");
        write("battery/voltage_now", "3400000");
        let model = crate::device::identify("Retroid Pocket Mini V2", b"retroidpocket,rpminiv2\0").model;
        // Also with the USB-C port's contract left over (05.12.2026): the warning and the switch-off still come.
        for port in ["0", "1"] {
            write("tcpm-source-psy/online", port);
            let level = low_battery::read_for_guard(&dir, model);
            let mut guard = low_battery::Guard::default();
            assert_eq!(guard.observe_reading(level), Some(low_battery::Alert::Low(2)), "port online {port}");
            assert_eq!(guard.observe_reading(level), Some(low_battery::Alert::Critical(2)), "port online {port}");
        }
        write("tcpm-source-psy/online", "0");

        write("battery/capacity", "85");
        // The USB-C port's contract alone, the charger off: still the battery (the Mini V2 on 05.12.2026, its level
        // falling with "Charging" and `tcpm-source-psy` online 1).
        write("tcpm-source-psy/online", "1");
        assert_eq!(status_corner::read(&root.join("net"), &dir).battery.unwrap().label(), "85%");
        assert_eq!(hw.battery().unwrap().label(), "85%");
        assert!(!low_battery::read(&dir).unwrap().external_power);
        write("tcpm-source-psy/online", "0");
        for online in ["1", "16"] {
            write("pm8150b-charger/online", online);
            assert_eq!(status_corner::read(&root.join("net"), &dir).battery.unwrap().label(), "85%, charging");
            assert_eq!(hw.battery().unwrap().label(), "85%, charging");
            assert!(battery::read(&dir, 1_000_000).unwrap().charging);
            assert!(low_battery::read(&dir).unwrap().external_power);
            write("pm8150b-charger/online", "0");
        }
    }

    #[test]
    fn controller_supplies_do_not_take_over_quick_settings_or_keep_the_pocket_on() {
        let root = fake_root("controller-power");
        let supplies = root.join("sys/class/power_supply");
        let battery = supplies.join("rk817-battery");
        let hw = RealHw::with_root(&root);

        for (name, kind, scope) in [
            ("a-peripheral", "Battery", "Device"),
            ("hid-test-battery", "USB", ""),
            ("ps-controller-battery-test", "Battery", ""),
            ("usb-peripheral", "USB", "Device"),
        ] {
            let node = supplies.join(name);
            for (file, value) in [("type", kind), ("scope", scope), ("capacity", "100"), ("status", "Full"), ("online", "1")] {
                put(&node, file, value);
            }
        }
        assert_eq!(hw.battery(), None, "with only peripherals connected");

        for (file, value) in [("type", "Battery"), ("capacity", "48"), ("voltage_avg", "3598000"), ("status", "Discharging")] {
            put(&battery, file, value);
        }
        assert_eq!(hw.battery().unwrap().label(), "48%");
        assert!(!crate::low_battery::read(&battery).unwrap().external_power);

        put(&battery, "status", "Charging");
        assert_eq!(hw.battery().unwrap().label(), "48%, charging", "peripherals do not disable the fallback");
        assert!(crate::low_battery::read(&battery).unwrap().external_power);
    }

    #[test]
    fn zone_is_the_zoneinfo_file_localtime_points_to() {
        let root = fake_root("tz");
        put(&root, "usr/share/zoneinfo/Europe/Vienna", "x");
        std::fs::create_dir_all(root.join("etc")).unwrap();
        std::os::unix::fs::symlink(root.join("usr/share/zoneinfo/Europe/Vienna"), root.join("etc/localtime")).unwrap();
        let hw = RealHw::with_root(&root);
        assert_eq!(hw.timezone().as_deref(), Some("Europe/Vienna"));
        assert!(hw.set_timezone("Europe/../../etc/passwd").is_err());
        assert!(hw.set_timezone("Mars/Olympus").is_err(), "not in zoneinfo");
        put(&root, "proc/cmdline", "console=tty0 nodtbo quiet");
        assert!(hw.ram_booted());
    }

    /// The H700 image has no Steam helper: the zone goes through ROCKNIX's `set_setting` and `tz-data.service`.
    #[test]
    fn the_time_zone_works_without_the_steam_helper_on_rocknix() {
        let root = fake_root("tz-h700");
        put(&root, "run/systemd/system/.keep", "");
        let hw = RealHw::with_root(&root);
        assert!(!hw.has_time(), "no helper and no ROCKNIX functions: no time zone setting");
        put(&root, "etc/profile.d/001-functions", "set_setting() { :; }\n");
        assert!(hw.has_time(), "ROCKNIX's set_setting is enough");
        put(&root, "usr/bin/steamos-polkit-helpers/steamos-set-timezone", "#!/bin/sh\n");
        assert!(hw.has_time());
    }

    /// RG Rotate 01.12.2026: a fresh card's first start never asked, the clock stood at New York (6 h behind Vienna).
    /// ROCKNIX's own system.cfg already has `system.timezone=America/New_York` (line 194 on H700 20261129, RK3326/RK3566
    /// 20261101; 193 on beebono's T618), and its first start copies it into /storage: the line is the image's, no choice.
    #[test]
    fn rocknix_s_own_new_york_line_is_not_a_chosen_zone() {
        let root = fake_root("tz-image-line");
        put(&root, "etc/profile.d/001-functions", "set_setting() { :; }\n");
        // As a fresh card has it: the image's file and its copy alike, the rest of the file around it.
        let shipped = "system.hostname=ROCKNIX\nsystem.timezone=America/New_York\nupdates.enabled=1\n";
        put(&root, "usr/config/system/configs/system.cfg", shipped);
        put(&root, "storage/.config/system/configs/system.cfg", shipped);
        let hw = RealHw::with_root(&root);
        assert!(!hw.timezone_chosen(), "the image's New York: the first start asks or takes the Wi-Fi country");
        // pocket-ui set the zone: noted, a choice, also when it is the image's own.
        hw.note_zone_chosen("America/New_York");
        assert_eq!(std::fs::read_to_string(root.join(ZONE_CHOSEN)).unwrap(), "America/New_York\n");
        assert!(hw.timezone_chosen(), "New York picked on purpose");
        hw.note_zone_chosen("Europe/Vienna");
        assert!(!hw.timezone_chosen(), "the note names another zone: the New York line is the image's again");
        // Any other zone in system.cfg was chosen by someone (pocket-ui, EmulationStation), noted or not.
        std::fs::remove_file(root.join(ZONE_CHOSEN)).unwrap();
        put(&root, "storage/.config/system/configs/system.cfg", "system.hostname=pocket-rgrotate\nsystem.timezone=Europe/Vienna\n");
        assert!(hw.timezone_chosen());
        // An image without the line in its own file (or without the file): every value was somebody's.
        put(&root, "usr/config/system/configs/system.cfg", "system.hostname=ROCKNIX\n");
        put(&root, "storage/.config/system/configs/system.cfg", "system.timezone=America/New_York\n");
        assert!(hw.timezone_chosen());
        std::fs::remove_file(root.join("usr/config/system/configs/system.cfg")).unwrap();
        assert!(hw.timezone_chosen());
    }

    /// A handheld set up before this fix, New York chosen on purpose and no note, must keep it
    /// when the first start is run again from Settings: a set-up handheld notes the zone it has, once.
    #[test]
    fn a_set_up_handheld_keeps_the_zone_it_has() {
        let root = fake_root("tz-keep");
        put(&root, "etc/profile.d/001-functions", "set_setting() { :; }\n");
        let shipped = "system.timezone=America/New_York\n";
        put(&root, "usr/config/system/configs/system.cfg", shipped);
        let hw = RealHw::with_root(&root);
        hw.keep_zone_as_chosen();
        assert!(!root.join(ZONE_CHOSEN).exists(), "no zone in system.cfg yet: nothing to note");
        put(&root, "storage/.config/system/configs/system.cfg", shipped);
        assert!(!hw.timezone_chosen());
        hw.keep_zone_as_chosen();
        assert!(hw.timezone_chosen(), "the zone a set-up handheld has is its owner's");
        // A note that is there stays as it is.
        put(&root, ZONE_CHOSEN, "Europe/Vienna\n");
        hw.keep_zone_as_chosen();
        assert_eq!(std::fs::read_to_string(root.join(ZONE_CHOSEN)).unwrap(), "Europe/Vienna\n");
    }

    /// Not ROCKNIX (dArkOS, a container): nothing is noted, the zone stays the owner's.
    #[test]
    fn without_rocknix_nothing_is_noted() {
        let root = fake_root("tz-no-rocknix");
        let hw = RealHw::with_root(&root);
        hw.note_zone_chosen("Europe/Vienna");
        hw.keep_zone_as_chosen();
        assert!(!root.join(ZONE_CHOSEN).exists());
        assert!(hw.timezone_chosen());
    }

    /// New-user test 2026-10-30: ROCKNIX's default zone (New York) was shown as "already set" to someone in Austria.
    /// On ROCKNIX only a `system.timezone` line in system.cfg means somebody chose the zone.
    #[test]
    fn a_rocknix_default_zone_is_not_a_chosen_one() {
        let root = fake_root("tz-chosen");
        let hw = RealHw::with_root(&root);
        assert!(hw.timezone_chosen(), "no ROCKNIX: the zone is the owner's");
        put(&root, "etc/profile.d/001-functions", "set_setting() { :; }\n");
        assert!(!hw.timezone_chosen(), "ROCKNIX without system.timezone: the image default");
        put(&root, "storage/.config/system/configs/system.cfg", "system.timezone=\n");
        assert!(!hw.timezone_chosen(), "an empty value is no choice");
        put(&root, "storage/.config/system/configs/system.cfg", "system.timezone=Europe/Vienna\n");
        assert!(hw.timezone_chosen());
    }

    #[test]
    fn zone_tables_come_from_the_zoneinfo_folder() {
        let root = fake_root("tz-tables");
        put(&root, "usr/share/zoneinfo/zone.tab", "AT\t+4813+01620\tEurope/Vienna\n");
        let hw = RealHw::with_root(&root);
        assert_eq!(hw.zoneinfo_file("zone.tab").as_deref(), Some("AT\t+4813+01620\tEurope/Vienna\n"));
        assert_eq!(hw.zoneinfo_file("iso3166.tab"), None);
        // A mock answers with what it was given, and nothing from a zoneinfo folder that isn't there.
        let mock = MockHw::new(MockState {
            regdomain: Some("global\ncountry AT: DFS-ETSI\n".into()),
            ..MockState::default()
        })
        .with_zoneinfo("/nonexistent");
        assert_eq!(mock.regdomain().as_deref(), Some("global\ncountry AT: DFS-ETSI\n"));
        assert_eq!(mock.zoneinfo_file("zone.tab"), None);
    }

    #[test]
    fn the_mock_keeps_values_and_never_runs_power_actions() {
        let hw = MockHw::default();
        hw.set_brightness(0);
        assert_eq!(hw.brightness(), Some(MIN_BRIGHTNESS));
        hw.set_volume(150);
        assert_eq!(hw.volume(), Some(100));
        hw.set_wifi(false).unwrap();
        assert_eq!(hw.wifi(), Some(false));
        hw.power(PowerAction::Reboot).unwrap();
        hw.power(PowerAction::PowerOff).unwrap();
        assert_eq!(hw.state().power_log, [PowerAction::Reboot, PowerAction::PowerOff]);
        hw.set_timezone("Europe/Vienna").unwrap();
        assert_eq!(hw.timezone().as_deref(), Some("Europe/Vienna"));
        assert!(hw.set_timezone("bad zone").is_err());
        hw.sync_time();
        assert_eq!(hw.ntp(), NtpState::Synced);
    }

    /// Setting the clock by hand never reaches the computer running the tests: the mock records it, a `RealHw` on a
    /// test's own root refuses before any syscall.
    #[test]
    fn a_clock_set_by_hand_is_recorded_by_the_mock_and_refused_off_the_real_root() {
        let mock = MockHw::default();
        assert_eq!(mock.set_clock(1_793_019_900), Ok(ClockSet::Mock));
        assert_eq!(mock.state().clock_log, [1_793_019_900]);
        let clock_root = fake_root("clock");
        assert!(RealHw::with_root(clock_root.to_path_buf()).set_clock(1_793_019_900).is_err());
        // The virtual device (no systemd, no time service) takes the mock.
        let auto_root = fake_root("clock-auto");
        let auto = AutoHw::new(RealHw::with_root(auto_root.to_path_buf()), Caps::default());
        assert_eq!(auto.set_clock(1_793_019_900), Ok(ClockSet::Mock));
    }

    #[test]
    fn every_power_action_maps_to_its_systemctl_command() {
        assert_eq!(PowerAction::Sleep.argv(), ["suspend"]);
        assert_eq!(PowerAction::PowerOff.argv(), ["poweroff"]);
        assert_eq!(PowerAction::Reboot.argv(), ["reboot"]);
        assert_eq!(PowerAction::RebootBootloader.argv(), ["reboot", "--reboot-argument=bootloader"]);
        // Restart pocket-ui is no system command: never a bare `systemctl` (which would only list the units).
        assert!(PowerAction::RestartUi.argv().is_empty());
        let root = crate::testutil::TestDir::new("sysctl-restart-ui");
        assert!(RealHw::with_root(root.to_path_buf()).power(PowerAction::RestartUi).is_err());
    }

    #[test]
    fn the_fallback_disarms_for_power_off_and_restart_but_never_for_sleep() {
        let dir = crate::testutil::TestDir::new("power-via");
        let file = dir.join("wakealarm");
        let rtc = crate::auto_off::Rtc::at(file.clone());
        let ran = Mutex::new(Vec::new());
        let ok = |p: &str, a: &[&str]| {
            ran.lock().unwrap().push(format!("{p} {}", a.join(" ")));
            true
        };
        // Sleep is `systemctl suspend`: the process lives on, so the alarm stays and the gate stays open.
        std::fs::write(&file, "1793051031").unwrap();
        assert_eq!(power_via(PowerAction::Sleep, &rtc, &dir, &ok), Ok(()));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "1793051031", "untouched");
        assert!(!rtc.shut() && rtc.set(Some(30)), "a later deep sleep can still arm its alarm");
        assert!(!dir.join("logs/shutdown.log").exists(), "no shutdown entry for a suspend");
        // Power off: disarmed first, the gate shut, the command run, logged, and the boot marked clean for the next start.
        std::fs::write(&file, "1793051031").unwrap();
        assert_eq!(crate::logs::begin_boot(&dir, "boot-a", 1_791_900_000), None);
        assert_eq!(power_via(PowerAction::PowerOff, &rtc, &dir, &ok), Ok(()));
        assert!(crate::logs::boot_marked_clean(&dir), "a power off pocket-ui asked for is a clean end");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "0");
        assert!(rtc.shut());
        assert_eq!(*ran.lock().unwrap(), ["systemctl suspend --check-inhibitors=yes", "systemctl poweroff"]);
        let log = std::fs::read_to_string(dir.join("logs/shutdown.log")).unwrap();
        assert!(log.contains("RTC alarm disarm verified") && log.contains("systemctl ended: exit 0"), "{log}");
        // A restart that fails opens the gate again.
        rtc.reopen();
        let fails = |_: &str, _: &[&str]| false;
        assert!(power_via(PowerAction::Reboot, &rtc, &dir, &fails).is_err());
        assert!(!rtc.shut());
        assert!(!crate::logs::boot_marked_clean(&dir), "still on: a power cut now would be unexpected");
    }

    #[test]
    fn the_bootloader_mode_is_read_from_the_reboot_mode_class() {
        // An empty list is what the Mini V2's kernel has today: the PON node defines no mode-* property.
        assert!(!reboot_modes_have_bootloader(""));
        assert!(!reboot_modes_have_bootloader("recovery\t1\n"));
        assert!(reboot_modes_have_bootloader("bootloader\t2\nrecovery\t1\n"));
        assert!(reboot_modes_have_bootloader("mode-bootloader = 0x2\n"));
        assert!(!reboot_modes_have_bootloader("bootloader-fake\n"));

        let root = fake_root("bootmenu");
        assert!(!RealHw::with_root(&root).boot_menu_supported(), "no reboot-mode device at all");
        put(&root, "sys/class/reboot-mode/qcom-pon/reboot_modes", "");
        assert!(!RealHw::with_root(&root).boot_menu_supported(), "the device is there but knows no mode");
        put(&root, "sys/class/reboot-mode/qcom-pon/reboot_modes", "bootloader\t2\n");
        assert!(RealHw::with_root(&root).boot_menu_supported());
    }

    #[test]
    fn the_mock_offers_the_boot_menu_unless_told_not_to() {
        assert!(MockHw::default().boot_menu_supported());
        let off = MockHw::new(MockState { boot_menu: false, ..MockState::default() });
        assert!(!off.boot_menu_supported());
        off.power(PowerAction::RebootBootloader).unwrap();
        assert_eq!(off.state().power_log, [PowerAction::RebootBootloader]);
    }

    #[test]
    fn auto_uses_the_mock_for_what_the_machine_lacks() {
        let auto_root = fake_root("auto");
        let hw = AutoHw::new(RealHw::with_root(auto_root.to_path_buf()), Caps::default());
        assert_eq!(hw.mocked().len(), 7);
        hw.set_brightness(30);
        assert_eq!(hw.brightness(), Some(30));
        assert!(hw.battery().is_some());
        assert!(hw.zones().iter().any(|z| z == "Europe/Vienna"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_wifi_radio_that_appears_after_the_start_is_the_real_one() {
        // The chip's driver came up after pocket-ui started: the Wi-Fi row must not stay a mock for the whole run.
        let root = fake_root("auto-late-wifi");
        let hw = AutoHw::new(RealHw::with_root(&root), Caps::default());
        assert_eq!(hw.wifi_radio(), crate::net_state::Radio::On, "the mock's, until there is a radio");
        put(&root, "sys/class/rfkill/rfkill0/type", "wlan\n");
        put(&root, "sys/class/rfkill/rfkill0/soft", "1\n");
        put(&root, "sys/class/rfkill/rfkill0/hard", "0\n");
        std::fs::create_dir_all(root.join("usr/bin")).unwrap();
        crate::testutil::write_executable(&root.join("usr/bin/wifictl"), "#!/bin/sh\nexit 0\n");
        assert!(hw.wifi_radio().is_off(), "now the system's");
        assert_eq!(hw.wifi(), Some(false));
    }

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_the_worker_drops_superseded_jobs_with_the_same_key() {
        let w = Worker::new();
        let (gate_tx, gate_rx) = channel::<()>();
        let ran = Arc::new(Mutex::new(Vec::new()));
        // Block the worker so the next jobs queue up.
        w.submit("", move || {
            let _ = gate_rx.recv();
        });
        for n in 1..=5 {
            let ran = ran.clone();
            w.submit("volume", move || ran.lock().unwrap().push(n));
        }
        let other = ran.clone();
        w.submit("wifi", move || other.lock().unwrap().push(100));
        let _ = gate_tx.send(());
        let done = Arc::new(AtomicUsize::new(0));
        let d = done.clone();
        w.submit("", move || d.store(1, Ordering::SeqCst));
        for _ in 0..200 {
            if done.load(Ordering::SeqCst) == 1 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(*ran.lock().unwrap(), [5, 100], "only the newest volume job ran, in order with the wifi one");
    }

    // -----------------------------------------------------------------------------------------------------
    // Wi-Fi with stand-ins for rfkill (a fake sysfs), wifictl and nmcli (scripts below the fake root's usr/bin)

    /// A fake root with a Wi-Fi radio: rfkill0 (`soft` "1"/"0"), a `wifictl` that flips the soft block like ROCKNIX's
    /// does (`wifictl_works`: it only logs and exits 1 when not), an `nmcli` that answers `radio wifi` from the file
    /// `nm_radio` and a scan from `scan_out` (or fails with `scan_fail` present). Every call is logged in `calls`.
    #[cfg(target_os = "linux")]
    fn wifi_root(name: &str, soft: &str, nm_radio: &str, wifictl_works: bool) -> crate::testutil::TestDir {
        let root = fake_root(name);
        put(&root, "sys/class/rfkill/rfkill0/type", "wlan\n");
        put(&root, "sys/class/rfkill/rfkill0/soft", &format!("{soft}\n"));
        put(&root, "sys/class/rfkill/rfkill0/hard", "0\n");
        put(&root, "nm_radio", &format!("{nm_radio}\n"));
        put(&root, "scan_out", "");
        put(&root, "storage/.config/system/configs/system.cfg", "wifi.enabled=0\n");
        std::fs::create_dir_all(root.join("usr/bin")).unwrap();
        let r = root.display();
        let flip = if wifictl_works {
            format!("case \"$1\" in enable) echo 0 > {r}/sys/class/rfkill/rfkill0/soft;; disable) echo 1 > {r}/sys/class/rfkill/rfkill0/soft;; esac\n")
        } else {
            "echo \"rfkill: no such device\" >&2\nexit 1\n".to_string()
        };
        crate::testutil::write_executable(&root.join("usr/bin/wifictl"), format!("#!/bin/sh\necho \"wifictl $*\" >> {r}/calls\n{flip}"));
        crate::testutil::write_executable(
            &root.join("usr/bin/nmcli"),
            format!(
                "#!/bin/sh\necho \"nmcli $*\" >> {r}/calls\ncase \"$*\" in\n\"radio wifi\") cat {r}/nm_radio;;\n\"radio wifi on\") echo enabled > {r}/nm_radio;;\n*\"dev wifi list\"*) if [ -f {r}/scan_fail ]; then echo \"Error: No Wi-Fi device found.\" >&2; exit 10; fi; cat {r}/scan_out;;\nesac\n"
            ),
        );
        root
    }

    #[cfg(target_os = "linux")]
    fn calls(root: &Path) -> Vec<String> {
        read(&root.join("calls")).map(|c| c.lines().map(String::from).collect()).unwrap_or_default()
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_wifi_radio_is_rfkills_soft_and_hard_block_and_networkmanagers_switch() {
        use crate::net_state::{Cause, Radio};
        let radio = |root: &Path| RealHw::with_root(root).wifi_radio();
        assert_eq!(radio(&wifi_root("radio-soft", "1", "enabled", true)), Radio::Off(Cause::Soft));
        assert_eq!(radio(&wifi_root("radio-on", "0", "enabled", true)), Radio::On);
        assert_eq!(radio(&wifi_root("radio-nm", "0", "disabled", true)), Radio::Off(Cause::Manager), "rfkill lets it through, NetworkManager does not");
        let hard = wifi_root("radio-hard", "0", "enabled", true);
        put(&hard, "sys/class/rfkill/rfkill0/hard", "1\n");
        assert_eq!(radio(&hard), Radio::Off(Cause::Hard));
        // No nmcli answer: rfkill decides alone.
        let quiet = wifi_root("radio-no-nm", "0", "garbage", true);
        assert_eq!(radio(&quiet), Radio::On);
        assert_eq!(radio(&fake_root("radio-none")), Radio::Absent, "no radio at all");
        // NetworkManager's switch is not asked at every look.
        let root = wifi_root("radio-cached", "0", "enabled", true);
        let hw = RealHw::with_root(&root);
        hw.wifi_radio();
        hw.wifi_radio();
        assert_eq!(calls(&root).iter().filter(|c| *c == "nmcli radio wifi").count(), 1);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn switching_wifi_on_unblocks_the_radio_switches_networkmanagers_on_and_reads_it_back() {
        use crate::net_state::Radio;
        let root = wifi_root("switch-on", "1", "disabled", true);
        let hw = RealHw::with_root(&root).with_settle(std::time::Duration::from_secs(2));
        assert_eq!(hw.set_wifi(true), Ok(()));
        assert_eq!(hw.wifi_radio(), Radio::On);
        let calls = calls(&root);
        assert!(calls.contains(&"wifictl enable".to_string()) && calls.contains(&"nmcli radio wifi on".to_string()), "{calls:?}");
        // Off again: rfkill blocks.
        assert_eq!(hw.set_wifi(false), Ok(()));
        assert!(hw.wifi_radio().is_off());
        assert_eq!(read(&root.join("sys/class/rfkill/rfkill0/soft")).as_deref(), Some("1"));
        // wifi.enabled was not touched by switching: the wish is stored apart, after the switch worked.
        assert_eq!(hw.wifi_wanted(), Some(false));
        assert!(hw.persist_wifi(true));
        assert_eq!(hw.wifi_wanted(), Some(true));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_wifictl_that_fails_or_changes_nothing_is_an_error_not_a_success() {
        let root = wifi_root("switch-fails", "1", "enabled", false);
        let hw = RealHw::with_root(&root).with_settle(std::time::Duration::from_millis(150));
        let err = hw.set_wifi(true).unwrap_err();
        assert!(err.contains("wifictl enable exited with 1") && err.contains("no such device"), "{err}");
        assert!(hw.wifi_radio().is_off());
        // Exit 0, radio unchanged (the chip is not there yet): still no success.
        let root = wifi_root("switch-nothing", "1", "enabled", true);
        crate::testutil::write_executable(&root.join("usr/bin/wifictl"), "#!/bin/sh\nexit 0\n");
        let hw = RealHw::with_root(&root).with_settle(std::time::Duration::from_millis(150));
        let err = hw.set_wifi(true).unwrap_err();
        assert!(err.contains("still"), "{err}");
    }

    /// The pieces of `HwNet` on a fake root: the radio through `RealHw`, the scan through the fake `nmcli`.
    #[cfg(target_os = "linux")]
    struct RootNet {
        hw: RealHw,
        nmcli: PathBuf,
    }

    #[cfg(target_os = "linux")]
    impl crate::net_state::NetOps for RootNet {
        fn radio(&self) -> crate::net_state::Radio {
            self.hw.wifi_radio()
        }
        fn set_radio(&self, on: bool) -> Result<(), String> {
            self.hw.set_wifi(on)
        }
        fn wanted(&self) -> Option<bool> {
            self.hw.wifi_wanted()
        }
        fn persist_wanted(&self, on: bool) -> bool {
            self.hw.persist_wifi(on)
        }
        fn saving(&self, _stop: &std::sync::atomic::AtomicBool) -> (crate::wifi::Saving, String) {
            (crate::wifi::Saving::default(), String::new())
        }
        fn address(&self) -> Option<String> {
            None
        }
        fn scan(&self, stop: &std::sync::atomic::AtomicBool) -> Result<Vec<crate::wifi::Network>, crate::net_state::ScanError> {
            crate::wifi::scan_until(&self.nmcli, stop)
        }
    }

    #[cfg(target_os = "linux")]
    fn root_net(root: &Path) -> Arc<crate::net_state::NetState> {
        let hw = RealHw::with_root(root).with_settle(std::time::Duration::from_millis(200));
        crate::net_state::NetState::inline(Arc::new(RootNet { hw, nmcli: root.join("usr/bin/nmcli") }))
    }

    /// The toggle with the system's own tools, both ways: the wish in system.cfg follows a switch that worked and only that.
    #[cfg(target_os = "linux")]
    #[test]
    fn toggling_wifi_stores_the_wish_after_the_radio_changed_and_not_when_wifictl_failed() {
        use crate::net_state::{Cause, Radio};
        let root = wifi_root("toggle-ok", "1", "enabled", true);
        put(&root, "scan_out", "Home:78:WPA2:*\nCafe guest:41::\n");
        let net = root_net(&root);
        net.toggle();
        let s = net.snapshot();
        assert_eq!((s.radio, s.wanted, s.notice), (Radio::On, Some(true), None));
        assert!(read(&root.join("storage/.config/system/configs/system.cfg")).unwrap().contains("wifi.enabled=1"));
        assert!(matches!(&s.scan, crate::net_state::Scan::Found(n) if n.len() == 2), "turned on: the networks are listed: {:?}", s.scan);
        net.toggle();
        let s = net.snapshot();
        assert_eq!((s.radio, s.wanted), (Radio::Off(Cause::Soft), Some(false)));
        assert!(read(&root.join("storage/.config/system/configs/system.cfg")).unwrap().contains("wifi.enabled=0"));

        // wifictl fails: the file keeps its value, the switch shows the radio as it is, the snapshot carries the notice.
        let root = wifi_root("toggle-fails", "1", "enabled", false);
        let net = root_net(&root);
        net.toggle();
        let s = net.snapshot();
        assert_eq!((s.radio, s.wanted), (Radio::Off(Cause::Soft), Some(false)));
        assert!(read(&root.join("storage/.config/system/configs/system.cfg")).unwrap().contains("wifi.enabled=0"), "nothing stored");
        let n = s.notice.expect("a notice");
        assert!(n.on && n.why.contains("exited with 1"), "{n:?}");
    }

    /// The boot of the incident with the wish off: the radio is blocked, pocket-ui never shows "No networks found" for
    /// that and never switches it on; when the hooks let the radio go, one scan lists the networks without any press.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_radio_blocked_at_boot_is_off_not_empty_and_the_networks_come_when_it_is_released() {
        use crate::net_state::{Cause, Radio, Scan};
        let root = wifi_root("boot-block", "1", "enabled", true);
        put(&root, "storage/.config/system/configs/system.cfg", "wifi.enabled=0\n");
        put(&root, "scan_out", "Home:78:WPA2:*\n");
        let net = root_net(&root);
        net.request_scan();
        let s = net.snapshot();
        assert_eq!((s.radio, s.wanted, s.scan.clone()), (Radio::Off(Cause::Soft), Some(false), Scan::NotYet));
        assert!(!calls(&root).iter().any(|c| c.contains("dev wifi list") || c.starts_with("wifictl")), "nothing searched, nothing switched: {:?}", calls(&root));
        // ~14 s later the boot hooks unblock it.
        put(&root, "sys/class/rfkill/rfkill0/soft", "0\n");
        net.poll();
        let s = net.snapshot();
        assert_eq!(s.radio, Radio::On);
        assert!(matches!(&s.scan, Scan::Found(n) if n.len() == 1), "{:?}", s.scan);
    }

    /// The same boot with the wish on (`wifi.enabled=1`, the player's own choice): the radio is switched on once, with
    /// the system's own tools, and the networks are listed.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_radio_blocked_at_boot_while_the_wish_is_on_is_switched_on_and_listed() {
        use crate::net_state::{Radio, Scan};
        let root = wifi_root("boot-unblock", "1", "enabled", true);
        put(&root, "storage/.config/system/configs/system.cfg", "wifi.enabled=1\n");
        put(&root, "scan_out", "Home:78:WPA2:*\n");
        let net = root_net(&root);
        net.request_scan();
        let s = net.snapshot();
        assert_eq!((s.radio, s.wanted), (Radio::On, Some(true)));
        assert!(matches!(&s.scan, Scan::Found(n) if n.len() == 1), "{:?}", s.scan);
        assert_eq!(calls(&root).iter().filter(|c| *c == "wifictl enable").count(), 1);
        assert!(read(&root.join("storage/.config/system/configs/system.cfg")).unwrap().contains("wifi.enabled=1"));
        // A radio that will not come on is tried once and left, for the page to say "Wi-Fi is off".
        let root = wifi_root("boot-unblock-fails", "1", "enabled", false);
        put(&root, "storage/.config/system/configs/system.cfg", "wifi.enabled=1\n");
        let net = root_net(&root);
        net.request_scan();
        net.poll();
        net.poll();
        assert!(net.snapshot().radio.is_off() && net.snapshot().notice.is_none());
        assert_eq!(calls(&root).iter().filter(|c| *c == "wifictl enable").count(), 1);
    }

    /// Looking for the radio's state does not run `nmcli` at every 100 ms of the wait (it is a process).
    #[cfg(target_os = "linux")]
    #[test]
    fn waiting_for_the_radio_asks_networkmanager_only_now_and_then() {
        let root = wifi_root("settle-nm", "0", "disabled", true);
        // An nmcli that never comes round: `radio wifi on` changes nothing.
        crate::testutil::write_executable(
            &root.join("usr/bin/nmcli"),
            format!("#!/bin/sh\necho \"nmcli $*\" >> {r}/calls\ncase \"$*\" in \"radio wifi\") cat {r}/nm_radio;; esac\n", r = root.display()),
        );
        let hw = RealHw::with_root(&root).with_settle(std::time::Duration::from_millis(450));
        let err = hw.set_wifi(true).unwrap_err();
        assert!(err.contains("still"), "{err}");
        let asked = calls(&root).iter().filter(|c| *c == "nmcli radio wifi").count();
        assert!(asked <= 3, "{asked} looks at NetworkManager in 0.45 s (one per 100 ms would be 6)");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_scan_that_nmcli_refused_is_an_error_and_one_that_found_nobody_is_empty() {
        use crate::net_state::Scan;
        let root = wifi_root("scan-kinds", "0", "enabled", true);
        // Fails (exit 10, "Error: No Wi-Fi device found."): typed, with the code and the last line.
        put(&root, "scan_fail", "1\n");
        let net = root_net(&root);
        net.request_scan();
        match net.snapshot().scan {
            Scan::Failed(e) => assert_eq!((e.code, e.detail.as_str()), (Some(10), "No Wi-Fi device found."), "{e}"),
            other => panic!("{other:?}"),
        }
        // Works, sees nobody: an empty list.
        let root = wifi_root("scan-empty", "0", "enabled", true);
        let net = root_net(&root);
        net.request_scan();
        assert_eq!(net.snapshot().scan, Scan::Found(Vec::new()));
        // No nmcli at all: also an error, never an empty list.
        let root = wifi_root("scan-no-nmcli", "0", "enabled", true);
        std::fs::remove_file(root.join("usr/bin/nmcli")).unwrap();
        let net = root_net(&root);
        net.request_scan();
        assert!(matches!(net.snapshot().scan, Scan::Failed(e) if e.code.is_none()));
    }
}

/// Tests: a system that notes every look at it made on the thread that made the spy (the test's own, standing for
/// the UI thread). A page that reads the system while it opens, paints or handles a key lands in `on_ui`; what a
/// worker thread reads does not. Writes (set_*, power) are not looks and are not noted.
#[cfg(test)]
pub(crate) mod spy {
    use super::*;
    use std::sync::Mutex;

    pub(crate) struct Spy {
        pub inner: MockHw,
        ui: std::thread::ThreadId,
        pub on_ui: Mutex<Vec<&'static str>>,
    }

    impl Spy {
        /// Notes the looks made on the calling thread.
        pub fn new(inner: MockHw) -> Spy {
            Spy { inner, ui: std::thread::current().id(), on_ui: Mutex::new(Vec::new()) }
        }

        fn note(&self, what: &'static str) {
            if std::thread::current().id() == self.ui {
                self.on_ui.lock().unwrap().push(what);
            }
        }

        /// What was noted so far, and forgotten again.
        pub fn take(&self) -> Vec<&'static str> {
            std::mem::take(&mut *self.on_ui.lock().unwrap())
        }
    }

    impl Hw for Spy {
        fn brightness(&self) -> Option<u8> {
            self.note("brightness");
            self.inner.brightness()
        }
        fn set_brightness(&self, pct: u8) {
            self.inner.set_brightness(pct)
        }
        fn persist_brightness(&self, pct: u8) {
            self.inner.persist_brightness(pct)
        }
        fn volume(&self) -> Option<u8> {
            self.note("volume (pactl)");
            self.inner.volume()
        }
        fn muted(&self) -> Option<bool> {
            self.note("muted (pactl)");
            self.inner.muted()
        }
        fn set_volume(&self, pct: u8) {
            self.inner.set_volume(pct)
        }
        fn sound(&self) -> Option<crate::audio_route::Sound> {
            self.note("sound (pw-metadata)");
            self.inner.sound()
        }
        fn wifi(&self) -> Option<bool> {
            self.note("wifi (rfkill)");
            self.inner.wifi()
        }
        fn wifi_radio(&self) -> Radio {
            self.note("wifi (rfkill, nmcli radio)");
            self.inner.wifi_radio()
        }
        fn set_wifi(&self, on: bool) -> Result<(), String> {
            self.inner.set_wifi(on)
        }
        fn wifi_wanted(&self) -> Option<bool> {
            self.note("wifi.enabled (system.cfg)");
            self.inner.wifi_wanted()
        }
        fn persist_wifi(&self, on: bool) -> bool {
            self.inner.persist_wifi(on)
        }
        fn bluetooth(&self) -> Option<bool> {
            self.note("bluetooth (systemctl)");
            self.inner.bluetooth()
        }
        fn set_bluetooth(&self, on: bool) {
            self.inner.set_bluetooth(on)
        }
        fn battery(&self) -> Option<Battery> {
            self.note("battery");
            self.inner.battery()
        }
        fn timezone(&self) -> Option<String> {
            self.note("timezone (/etc/localtime)");
            self.inner.timezone()
        }
        fn set_timezone(&self, zone: &str) -> Result<(), String> {
            self.inner.set_timezone(zone)
        }
        fn zones(&self) -> Vec<String> {
            self.note("zones (zoneinfo tree)");
            self.inner.zones()
        }
        fn zone_offset(&self, zone: &str, at: i64) -> Option<i32> {
            self.note("zone_offset (zoneinfo file)");
            self.inner.zone_offset(zone, at)
        }
        fn regdomain(&self) -> Option<String> {
            self.note("regdomain (iw reg get)");
            self.inner.regdomain()
        }
        fn zoneinfo_file(&self, name: &str) -> Option<String> {
            self.note("zoneinfo_file");
            self.inner.zoneinfo_file(name)
        }
        fn ntp(&self) -> NtpState {
            self.note("ntp (timedatectl)");
            self.inner.ntp()
        }
        fn sync_time(&self) {
            self.inner.sync_time()
        }
        fn set_clock(&self, unix: i64) -> Result<ClockSet, String> {
            self.note("set_clock (clock_settime, RTC)");
            self.inner.set_clock(unix)
        }
        fn ram_booted(&self) -> bool {
            self.note("ram_booted (/proc/cmdline)");
            self.inner.ram_booted()
        }
        fn boot_menu_supported(&self) -> bool {
            self.note("boot_menu_supported (sysfs)");
            self.inner.boot_menu_supported()
        }
        fn power(&self, action: PowerAction) -> Result<(), String> {
            self.inner.power(action)
        }
    }
}
