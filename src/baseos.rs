//! pocket-ui on BaseOS (Anbernic H700): runtime host integration for the `brick` build launched
//! via `deploy/baseos/start.sh` (`POCKETUI_HOST=baseos`).
//!
//! BaseOS keeps the stock 4.9.170 H700 kernel, Mali-G31 fbdev GPU driver, ARISC deep sleep, and
//! BusyBox userspace on a read-only root filesystem. This module maps BaseOS target IDs to
//! `H700_BOARDS` keys, decodes the stock `ANBERNIC-keys` evdev keymap (strictly ignoring the
//! synthetic `KEY_GOTO` short-tap echo pulse), polls the stock clamshell `hallkey` sensor on SP
//! targets, drives the UART5 stick LED ring MCU on RG40XX/CubeXX targets, guards HDMI hotplug
//! and `ahubhdmi` audio routing, and hides settings not wired on BaseOS.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::device::Model;
use crate::pad::Button;

/// `POCKETUI_HOST` value exported by `deploy/baseos/start.sh`.
pub const HOST: &str = "baseos";

/// Built-in gamepad evdev device name on stock 4.9.170 H700 kernels.
pub const PAD: &str = "ANBERNIC-keys";

/// Synthetic short-tap MENU echo pulse emitted by the stock H700 driver (~190 ms after release).
/// Mapping this keycode breaks tap-vs-hold detection, so it must always be ignored.
pub const KEY_GOTO: u16 = 354;

/// Dedicated synthetic `PadEvent::Lid` source id for BaseOS clamshell `hallkey` events,
/// kept disjoint from `pad::Supervisor`'s ascending evdev source ids.
pub const HALLKEY_SOURCE: usize = usize::MAX - 1;

/// Stock H700 clamshell hall sensor sysfs path (`1` = lid open, `0` = lid closed).
pub const HALLKEY_PATH: &str = "/sys/class/power_supply/axp2202-battery/hallkey";

/// UART5 serial device controlling the stick LED ring MCU on RG40XX H/V and RG CubeXX.
pub const LED_TTY_REL: &str = "dev/ttyS5";

/// Power rail sysfs node enabling the stick LED ring MCU (`1` = powered, `0` = off).
pub const LED_MCU_PWR_REL: &str = "sys/class/power_supply/axp2202-battery/mcu_pwr";

/// MCU solid-colour command byte and frame geometry (2 header + 16 RGB pixels + 1 checksum = 51 bytes).
pub const LED_MCU_MODE_SOLID: u8 = 1;
pub const LED_PIXELS_PER_BANK: usize = 8;
pub const LED_SOLID_FRAME_LEN: usize = 2 + (LED_PIXELS_PER_BANK * 2) * 3 + 1;

/// Stock H700 HDMI HPD state candidates (extcon + legacy switch class; missing files degrade to disconnected).
pub const HDMI_EXTCON_RELS: &[&str] = &[
    "sys/class/extcon/hdmi/state",
    "sys/class/extcon/hdmi/cable.0/state",
    "sys/class/extcon/hdmi/cable.1/state",
    "sys/class/switch/hdmi/state",
];

/// Sunxi disp2 live output status sysfs file (`"hdmi output"` when HDMI owns disp0).
pub const DISP_SYS_REL: &str = "sys/class/disp/disp/attr/sys";

/// Sunxi disp2 debugfs switch directory (`name`, `command`, `param`, `start`).
pub const DISPDBG_REL: &str = "sys/kernel/debug/dispdbg";

/// ALSA sound cards table and HDMI audio card name on stock H700 kernels.
pub const ASOUND_CARDS_REL: &str = "proc/asound/cards";
pub const HDMI_ALSA_CARD: &str = "ahubhdmi";

/// Logical framebuffer dimensions used for HDMI output on H700 (hardware-scaled by sunxi DE2).
pub const HDMI_FB_SIZE: (u32, u32) = (1280, 720);

/// `dispdbg` switch parameters for 1080p60 HDMI, 720p60 HDMI, and built-in LCD output.
pub const DISP_SWITCH_HDMI_PARAM: &str = "4 10 0 0 0x4 0x101 0 0 0 8";
pub const DISP_SWITCH_HDMI_720P_PARAM: &str = "4 5 0 0 0x4 0x101 0 0 0 8";
pub const DISP_SWITCH_LCD_PARAM: &str = "1 0";

/// Sysfs directory exposed by BaseOS's `h700_panel_refresh.ko` module for safe panel refresh matching.
pub const PANEL_REFRESH_DIR: &str = "/sys/kernel/baseos_panel";

const PANEL_DEBOUNCE: Duration = Duration::from_millis(500);
const PANEL_RETRY_DELAY: Duration = Duration::from_millis(250);
const PANEL_MAX_RETRIES: u32 = 8;
const PANEL_HYSTERESIS_MHZ: u32 = 2;
const PANEL_CLAMP_MARGIN: f64 = 0.01;
const PANEL_VALID_MHZ_MIN: u32 = 10_000;
const PANEL_VALID_MHZ_MAX: u32 = 150_000;

/// All 11 BaseOS H700 `BASEOS_TARGET` values: `(baseos_target, pocketui_device_key, rotated_90_ccw)`.
/// The RG35XX 2024 shares the `rg35xxplus` image; absent Wi-Fi is detected at runtime.
pub const TARGETS: &[(&str, &str, bool)] = &[
    ("rg28xx", "rg28xx", true),
    ("rg34xx", "rg34xx", false),
    ("rg34xxsp", "rg34xx-sp", false),
    ("rg35xxplus", "rg35xx-plus", false),
    ("rg35xxh", "rg35xx-h", false),
    ("rg35xxpro", "rg35xx-pro", false),
    ("rg35xxsp", "rg35xx-sp", false),
    ("rg40xxh", "rg40xx-h", false),
    ("rg40xxv", "rg40xx-v", false),
    ("rgcubexx", "rgcubexx", false),
    ("rgsp", "rg-sp", false),
];

/// BaseOS targets in the clamshell SP family whose lid switch is exposed via `hallkey` sysfs.
pub const CLAMSHELL_TARGETS: &[&str] = &["rg35xxsp", "rg34xxsp", "rgsp"];

/// BaseOS targets with UART5 RGB stick LED rings (`/dev/ttyS5` + `axp2202-battery/mcu_pwr`).
pub const STICK_LED_TARGETS: &[&str] = &["rg40xxh", "rg40xxv", "rgcubexx"];

/// Settings rows and Tour cards not wired on BaseOS (stick `leds` is gated per model via [`has_stick_leds`]).
/// Updates stay: the card's program folder updates from its own signed channel (`update::BASEOS_DEFAULT_URL`) with the
/// Brick's swap and boot rollback (deploy/brick/boot.sh is the card's pocket-ui/start.sh). Remote access, Tailscale,
/// and Save sync are the card's own (the Brick's helpers, [`CARD_SERVICES`]).
pub const LEAVES_OUT: &[&str] = &[
    "cartridge",
    "pc_streaming",
];

/// Remote access, Tailscale, and Save sync run the card's helpers (`brick-ssh`, `brick-tailscale`, `brick-syncthing`),
/// which start.sh links into pocket-ui's hardware root only on boards with a Wi-Fi chip (not the RG28XX, not the
/// RG35XX 2024) and with the programs in the card's bin/. No link: no row and no Tour card.
pub const CARD_SERVICES: &[(&str, &str)] = &[
    ("remote", "brick-ssh"),
    ("tailscale", "brick-tailscale"),
    ("sync", "brick-syncthing"),
];

/// Whether `key` is a card service ([`CARD_SERVICES`]) whose helper is not in the hardware root `hw_root`.
pub fn service_missing(key: &str, hw_root: Option<&Path>) -> bool {
    CARD_SERVICES
        .iter()
        .find(|(k, _)| *k == key)
        .is_some_and(|(_, helper)| !hw_root.is_some_and(|r| r.join("usr/bin").join(helper).exists()))
}

/// [`service_missing`] for this start's hardware root (`POCKETUI_HW_ROOT`), looked at once: the links stay for the session.
fn service_missing_here(key: &str) -> bool {
    static PRESENT: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    let present = PRESENT.get_or_init(|| {
        let root = std::env::var_os("POCKETUI_HW_ROOT").map(PathBuf::from);
        CARD_SERVICES.iter().filter(|(k, _)| !service_missing(k, root.as_deref())).map(|(k, _)| *k).collect()
    });
    CARD_SERVICES.iter().any(|(k, _)| *k == key) && !present.contains(&key)
}

/// Rows that require the GPU picture path in `pocket-fb`.
pub const NEEDS_GPU: &[&str] = &["frames", "pixel_path_live"];

/// Whether pocket-ui is running under BaseOS (`POCKETUI_HOST=baseos`).
pub fn host() -> bool {
    std::env::var("POCKETUI_HOST").is_ok_and(|h| h.trim() == HOST)
}

/// Maps a BaseOS `BASEOS_TARGET` string to the corresponding `H700_BOARDS` `POCKETUI_DEVICE` key.
pub fn device_for_target(target: &str) -> Option<&'static str> {
    let t = target.trim().to_ascii_lowercase();
    TARGETS.iter().find(|(id, _, _)| *id == t).map(|(_, key, _)| *key)
}

/// Whether `BASEOS_TARGET` has a 90-degree CCW portrait panel (`480x640` -> `640x480` on RG28XX).
pub fn rotated_target(target: &str) -> bool {
    let t = target.trim().to_ascii_lowercase();
    TARGETS.iter().find(|(id, _, _)| *id == t).is_some_and(|(_, _, rot)| *rot)
}

/// Whether `BASEOS_TARGET` is a BaseOS clamshell SP target with a `hallkey` lid sensor.
pub fn clamshell_target(target: &str) -> bool {
    let t = target.trim().to_ascii_lowercase();
    CLAMSHELL_TARGETS.contains(&t.as_str())
}

/// Pure clamshell guard: active ONLY on BaseOS (`baseos_host == true`) and ONLY for SP clamshell targets.
/// Non-BaseOS hosts (ROCKNIX `SW_LID`, RG Rotate swivel, Brick, Android) always return `false`.
pub fn is_clamshell_for(baseos_host: bool, target: Option<&str>, model: Option<Model>) -> bool {
    if !baseos_host {
        return false;
    }
    if let Some(t) = target.map(str::trim).filter(|t| !t.is_empty()) {
        return clamshell_target(t);
    }
    matches!(model, Some(Model::H700(b)) if b.lid)
}

/// Whether the running system is a BaseOS clamshell SP target that should monitor `hallkey`.
pub fn clamshell_host() -> bool {
    let target = std::env::var("BASEOS_TARGET").ok();
    is_clamshell_for(host(), target.as_deref(), crate::device::current().model)
}

/// Path to the `hallkey` sysfs node (supports `POCKETUI_BASEOS_HALLKEY` override for offline tests).
pub fn hallkey_path() -> PathBuf {
    std::env::var_os("POCKETUI_BASEOS_HALLKEY")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(HALLKEY_PATH))
}

/// Parses a `hallkey` sysfs reading (`0` = lid closed -> `Some(true)`, positive = lid open -> `Some(false)`).
pub fn parse_hallkey_closed(raw: &str) -> Option<bool> {
    let v: i32 = raw.trim().parse().ok()?;
    Some(v == 0)
}

/// Reads the clamshell lid state from `path` (`Some(true)` closed, `Some(false)` open, `None` if absent/unreadable).
pub fn hallkey_closed_at(path: &Path) -> Option<bool> {
    let raw = std::fs::read_to_string(path).ok()?;
    parse_hallkey_closed(&raw)
}

/// Reads the live clamshell lid state on a BaseOS SP target; always `None` on non-clamshell or non-BaseOS hosts.
pub fn hallkey_closed_now() -> Option<bool> {
    if !clamshell_host() {
        return None;
    }
    hallkey_closed_at(&hallkey_path())
}

/// Edge detector for polling the stock H700 `hallkey` sysfs attribute without emitting duplicate events.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HallkeyMonitor {
    last_closed: Option<bool>,
}

impl HallkeyMonitor {
    /// Seeds the monitor with the initial lid state read at startup.
    pub fn new(initial_closed: Option<bool>) -> Self {
        Self { last_closed: initial_closed }
    }

    /// Feeds the latest `hallkey_closed_at` reading; returns `Some(closed)` only on a genuine state change.
    pub fn poll(&mut self, now_closed: Option<bool>) -> Option<bool> {
        let now = now_closed?;
        match self.last_closed {
            None => {
                self.last_closed = Some(now);
                None
            }
            Some(prev) if prev != now => {
                self.last_closed = Some(now);
                Some(now)
            }
            Some(_) => None,
        }
    }

    /// Last observed lid state, if any.
    pub fn is_closed(&self) -> Option<bool> {
        self.last_closed
    }
}

/// Whether `BASEOS_TARGET` has UART5 stick LED rings (RG40XX H/V and RG CubeXX only).
pub fn has_stick_leds_target(target: &str) -> bool {
    let t = target.trim().to_ascii_lowercase();
    STICK_LED_TARGETS.contains(&t.as_str())
}

/// Number of physical stick LED ring banks on `BASEOS_TARGET` (`1` on RG40XX V, `2` on RG40XX H/CubeXX, `0` otherwise).
pub fn stick_led_banks_target(target: &str) -> u8 {
    match target.trim().to_ascii_lowercase().as_str() {
        "rg40xxv" => 1,
        "rg40xxh" | "rgcubexx" => 2,
        _ => 0,
    }
}

/// Pure stick-LED capability check for BaseOS: true ONLY on BaseOS and ONLY on RG40XX H/V or RG CubeXX.
pub fn has_stick_leds_for(baseos_host: bool, target: Option<&str>, model: Option<Model>) -> bool {
    if !baseos_host {
        return false;
    }
    if let Some(t) = target.map(str::trim).filter(|t| !t.is_empty()) {
        return has_stick_leds_target(t);
    }
    matches!(model, Some(Model::H700(b)) if matches!(b.key, "rg40xx-h" | "rg40xx-v" | "rgcubexx"))
}

/// Whether the running BaseOS host has UART5 stick LED rings.
pub fn has_stick_leds() -> bool {
    let target = std::env::var("BASEOS_TARGET").ok();
    has_stick_leds_for(host(), target.as_deref(), crate::device::current().model)
}

/// Builds a 51-byte solid-colour UART5 frame for the H700 stick LED MCU:
/// `[mode=1, brightness, right_bank(8xRGB), left_bank(8xRGB), checksum]`.
/// When `brightness == 0`, both banks are zeroed so the rings extinguish completely.
pub fn stick_led_solid_frame(brightness: u8, right: (u8, u8, u8), left: (u8, u8, u8)) -> [u8; LED_SOLID_FRAME_LEN] {
    let mut frame = [0u8; LED_SOLID_FRAME_LEN];
    frame[0] = LED_MCU_MODE_SOLID;
    frame[1] = brightness;
    let (right, left) = if brightness == 0 {
        ((0, 0, 0), (0, 0, 0))
    } else {
        (right, left)
    };
    let mut pos = 2;
    for (r, g, b) in [right, left] {
        for _ in 0..LED_PIXELS_PER_BANK {
            frame[pos] = r;
            frame[pos + 1] = g;
            frame[pos + 2] = b;
            pos += 3;
        }
    }
    let sum: u32 = frame[..LED_SOLID_FRAME_LEN - 1].iter().map(|&b| u32::from(b)).sum();
    frame[LED_SOLID_FRAME_LEN - 1] = (sum & 0xFF) as u8;
    frame
}

/// Writes a solid-colour stick LED frame to `<root>/dev/ttyS5` (configuring 115200 8N1 raw mode when
/// the target is a real TTY) and manages `<root>/sys/class/power_supply/axp2202-battery/mcu_pwr`.
/// Never panics if the serial port or power rail is missing; returns `false` on write failure.
pub fn write_stick_leds_under(root: &Path, brightness: u8, right: (u8, u8, u8), left: (u8, u8, u8)) -> bool {
    // Only settle on real hardware (regular files in tests have no physical power rail).
    let real = root == Path::new("/");
    write_stick_leds_settling(root, brightness, right, left, || {
        if real {
            std::thread::sleep(MCU_SETTLE);
        }
    })
}

/// How long the stick LED MCU needs after its rail comes up before it reads a frame.
const MCU_SETTLE: Duration = Duration::from_millis(100);

/// [`write_stick_leds_under`] with the wait after powering the MCU passed in (`settle`).
fn write_stick_leds_settling(root: &Path, brightness: u8, right: (u8, u8, u8), left: (u8, u8, u8), settle: impl FnOnce()) -> bool {
    let tty_path = root.join(LED_TTY_REL);
    let mcu_path = root.join(LED_MCU_PWR_REL);
    if !tty_path.exists() {
        return false;
    }

    if brightness > 0 && mcu_path.exists() {
        let was_on = std::fs::read_to_string(&mcu_path)
            .ok()
            .is_some_and(|s| s.trim() == "1");
        if !was_on && std::fs::write(&mcu_path, "1\n").is_ok() {
            settle();
        }
    }

    let frame = stick_led_solid_frame(brightness, right, left);
    let ok = write_uart_frame(&tty_path, &frame, brightness == 0);

    if ok && brightness == 0 && mcu_path.exists() {
        let _ = std::fs::write(&mcu_path, "0\n");
    }
    ok
}

/// The screen comes back from a sleep: the MCU may have lost its power meanwhile (`baseos-suspend`
/// cuts `mcu_pwr` and turns it back on right after the wake, and a dark frame queued before the
/// suspend can be replaced by the repaint before it ever ran). Cutting the rail here makes the
/// repaint power the MCU itself and wait for it, so the first frame after a wake is never sent to
/// an MCU that is still starting. The rings are dark at this moment either way.
pub fn stick_leds_woke_under(root: &Path) {
    let mcu_path = root.join(LED_MCU_PWR_REL);
    if mcu_path.exists() {
        let _ = std::fs::write(&mcu_path, "0\n");
    }
}

/// [`stick_leds_woke_under`] on the running BaseOS host with stick LED rings.
pub fn stick_leds_woke() {
    if has_stick_leds() {
        stick_leds_woke_under(Path::new("/"));
    }
}

/// The LED line's lock, so two writers (also across a process handoff) never mix their frames; None while another writes.
fn uart_turn(tty: &std::fs::File) -> Option<crate::fsutil::FlockGuard> {
    crate::fsutil::FlockGuard::try_lock(tty.try_clone().ok()?).ok()?
}

fn write_uart_frame(tty_path: &Path, frame: &[u8], drain: bool) -> bool {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;

    let mut file = match std::fs::OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(tty_path)
    {
        Ok(f) => f,
        Err(_) => return false,
    };
    let fd = file.as_raw_fd();

    // SAFETY: `fd` is a valid open descriptor owned by `file`.
    let is_tty = unsafe { libc::isatty(fd) } == 1;
    let _turn;
    if is_tty {
        let Some(turn) = uart_turn(&file) else { return false };
        _turn = turn;
        // SAFETY: `tio` is initialized by `tcgetattr` before modification.
        let configured = unsafe {
            let mut tio: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(fd, &mut tio) < 0 {
                false
            } else {
                libc::cfmakeraw(&mut tio);
                libc::cfsetispeed(&mut tio, libc::B115200);
                libc::cfsetospeed(&mut tio, libc::B115200);
                tio.c_cflag |= libc::CLOCAL | libc::CREAD | libc::CS8;
                tio.c_cflag &= !(libc::PARENB | libc::CSTOPB | libc::CRTSCTS);
                libc::tcsetattr(fd, libc::TCSANOW, &tio) == 0
            }
        };
        if !configured {
            return false;
        }
    }

    if file.write_all(frame).is_err() {
        return false;
    }
    if is_tty && drain {
        // SAFETY: `fd` is an open TTY; waits for the 51-byte off frame (~4.4 ms at 115200) before cutting `mcu_pwr`.
        unsafe {
            libc::tcdrain(fd);
        }
    }
    true
}

/// Active ALSA output route on BaseOS H700.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AudioRoute {
    /// Built-in `audiocodec` speaker / headphone jack (`pcm.pocket_codec`).
    Codec,
    /// HDMI audio transmitter (`ahubhdmi`, `pcm.pocket_hdmi`).
    Hdmi,
}

/// Parses an HDMI extcon state file (supports both plain integer `"1"`/`"0"` and key-value `"HDMI=1"`/`"HDMI=0"`).
pub fn parse_extcon_connected(raw: &str) -> bool {
    for line in raw.lines() {
        let s = line.trim();
        if s.is_empty() {
            continue;
        }
        if let Ok(v) = s.parse::<i32>() {
            if v > 0 {
                return true;
            }
            continue;
        }
        if let Some((k, v)) = s.split_once('=') {
            if k.trim().eq_ignore_ascii_case("HDMI") && v.trim().parse::<i32>().is_ok_and(|n| n > 0) {
                return true;
            }
        }
    }
    false
}

/// Whether an HDMI cable is reported connected under `root`. Always returns `false` if sysfs is absent.
pub fn hdmi_connected_under(root: &Path) -> bool {
    HDMI_EXTCON_RELS.iter().any(|rel| {
        std::fs::read_to_string(root.join(rel))
            .ok()
            .is_some_and(|s| parse_extcon_connected(&s))
    })
}

/// Whether HDMI is connected on the running BaseOS host (always `false` off BaseOS or if sysfs is absent).
pub fn hdmi_connected() -> bool {
    host() && hdmi_connected_under(Path::new("/"))
}

/// Whether sunxi `disp0` is currently outputting over HDMI under `root` (`false` if sysfs is absent).
pub fn hdmi_output_active_under(root: &Path) -> bool {
    std::fs::read_to_string(root.join(DISP_SYS_REL))
        .ok()
        .is_some_and(|s| s.contains("hdmi output"))
}

/// Whether `/proc/asound/cards` text lists the `ahubhdmi` HDMI audio device.
pub fn has_hdmi_audio_card(cards_text: &str) -> bool {
    cards_text.contains(HDMI_ALSA_CARD)
}

/// Whether the sunxi `dispdbg` switch control files exist under `root`.
pub fn dispdbg_available_under(root: &Path) -> bool {
    let dir = root.join(DISPDBG_REL);
    ["name", "command", "param", "start"].iter().all(|f| dir.join(f).is_file())
}

/// Resolves the safe BaseOS ALSA audio route under `root`: selects [`AudioRoute::Hdmi`] only when
/// `disp0` really outputs HDMI AND `ahubhdmi` is present in `proc/asound/cards`; falls back to
/// [`AudioRoute::Codec`] whenever HDMI sysfs or audio hardware is absent. A plugged cable while the
/// built-in screen stays on keeps the sound on the handheld (as `deploy/baseos/hwroot/usr/bin/baseos-hdmi`).
pub fn audio_route_under(root: &Path) -> AudioRoute {
    if !hdmi_output_active_under(root) {
        return AudioRoute::Codec;
    }
    let cards = std::fs::read_to_string(root.join(ASOUND_CARDS_REL)).unwrap_or_default();
    if has_hdmi_audio_card(&cards) {
        AudioRoute::Hdmi
    } else {
        AudioRoute::Codec
    }
}

/// Physical panel dimensions `(width, height)` for a `BASEOS_TARGET` (used to restore fb0/DE2 on LCD return).
pub fn panel_size_for_target(target: &str) -> (u32, u32) {
    match target.trim().to_ascii_lowercase().as_str() {
        "rg28xx" => (480, 640),
        "rg34xx" | "rg34xxsp" | "rgsp" => (720, 480),
        "rgcubexx" => (720, 720),
        _ => (640, 480),
    }
}

/// Parses the active HDMI output size from sunxi `disp/attr/sys` (e.g. `"hdmi output(1920x1080)"`).
pub fn parse_disp_output_size(disp_sys: &str) -> Option<(u32, u32)> {
    let idx = disp_sys.find("hdmi output(")?;
    let rest = &disp_sys[idx + "hdmi output(".len()..];
    let inner = rest.split(')').next()?;
    let (w, h) = inner.split_once('x')?;
    let w: u32 = w.trim().parse().ok()?;
    let h: u32 = h.trim().parse().ok()?;
    (w >= 64 && h >= 64).then_some((w, h))
}

/// An HDMI switch counts as verified ONLY when HPD is still connected, `disp0` reports `hdmi output`,
/// AND `/dev/fb0` confirmed `1280x720`; any failure must roll back to the built-in LCD.
pub fn hdmi_switch_verified(connected: bool, output_active: bool, fb_size: Option<(u32, u32)>) -> bool {
    connected && output_active && fb_size == Some(HDMI_FB_SIZE)
}

/// Pure hotplug transition guard matching `deploy/baseos/start.sh`:
/// - `Some(true)`: switch to HDMI (only when enabled, cable connected, not yet active, and not latched failed)
/// - `Some(false)`: revert cleanly to built-in LCD (always allowed when HDMI is active and cable unplugged, even if opt-out is set)
/// - `None`: keep current display (steady state, disabled opt-out, or latched after a failed switch until replugged)
pub fn hotplug_next_mode(enabled: bool, connected: bool, hdmi_active: bool, failed_plug: bool) -> Option<bool> {
    if hdmi_active && !connected {
        return Some(false);
    }
    if !enabled {
        return if hdmi_active { Some(false) } else { None };
    }
    if failed_plug {
        return None;
    }
    if connected && !hdmi_active {
        Some(true)
    } else {
        None
    }
}

/// Requests a sunxi `dispdbg` display switch between HDMI (1080p60) and built-in LCD under `root`.
/// Returns `false` safely without panicking when `dispdbg` sysfs is absent or unwritable.
pub fn dispdbg_switch_under(root: &Path, hdmi: bool) -> bool {
    if !dispdbg_available_under(root) {
        return false;
    }
    let dir = root.join(DISPDBG_REL);
    let param = if hdmi { DISP_SWITCH_HDMI_PARAM } else { DISP_SWITCH_LCD_PARAM };
    std::fs::write(dir.join("name"), "disp0").is_ok()
        && std::fs::write(dir.join("command"), "switch").is_ok()
        && std::fs::write(dir.join("param"), param).is_ok()
        && std::fs::write(dir.join("start"), "1").is_ok()
}

/// Whether `name` is the stock 4.9.170 H700 built-in gamepad.
pub fn is_anbernic_pad(name: &str) -> bool {
    name.trim() == PAD
}

/// Stock 4.9.170 `ANBERNIC-keys` evdev decoder, active only on BaseOS.
///
/// Returns `None` when not on BaseOS or for any other input device, leaving ROCKNIX, Brick,
/// dArkOS, and Android input untouched. Returns `Some(mapped)` when `ANBERNIC-keys` is active on
/// BaseOS, including `Some(None)` for `KEY_GOTO` (354) and unmapped codes so they never fall
/// through to generic evdev mappings.
pub fn pad_button(name: &str, code: u16) -> Option<Option<Button>> {
    pad_button_for(host(), name, code)
}

/// Pure, testable core of [`pad_button`].
pub fn pad_button_for(baseos_host: bool, name: &str, code: u16) -> Option<Option<Button>> {
    if !baseos_host || !is_anbernic_pad(name) {
        return None;
    }
    let mapped = match code {
        304 => Some(Button::East),   // Printed A (right)
        305 => Some(Button::South),  // Printed B (bottom)
        306 => Some(Button::West),   // Printed Y (left)
        307 => Some(Button::North),  // Printed X (top)
        308 => Some(Button::L1),
        309 => Some(Button::R1),
        310 => Some(Button::Select),
        311 => Some(Button::Start),
        312 => Some(Button::Mode),   // MENU / F
        313 => Some(Button::L3),
        314 => Some(Button::L2),
        315 => Some(Button::R2),
        316 => Some(Button::R3),
        KEY_GOTO => None,            // Synthetic short-tap MENU echo pulse: strictly ignore
        103 | 544 => Some(Button::Up),
        108 | 545 => Some(Button::Down),
        105 | 546 => Some(Button::Left),
        106 | 547 => Some(Button::Right),
        114 => Some(Button::VolDown),
        115 => Some(Button::VolUp),
        116 => Some(Button::Power),
        _ => None,
    };
    Some(mapped)
}

/// Whether `key` is hidden on BaseOS given GPU picture-path availability and whether this target has stick LED rings.
pub fn leaves_out_for(key: &str, gpu: bool, stick_leds: bool) -> bool {
    LEAVES_OUT.contains(&key) || (key == "leds" && !stick_leds) || (!gpu && NEEDS_GPU.contains(&key))
}

/// Whether `key` is hidden on BaseOS for a target without stick LED rings.
pub fn leaves_out(key: &str, gpu: bool) -> bool {
    leaves_out_for(key, gpu, false)
}

/// Haptics with nothing to vibrate (`rumble::motor_found`): hides Haptics (and Game rumble via `device::hides_with`)
/// on motorless variants without crashing.
pub fn no_motor(key: &str, found: Option<bool>) -> bool {
    key == "haptics" && found == Some(false)
}

/// Whether `key` is hidden on the running BaseOS host.
pub fn hides(key: &str) -> bool {
    host()
        && (leaves_out_for(key, !crate::brick_profile::picture_rows_out(), has_stick_leds())
            || service_missing_here(key)
            || no_motor(key, crate::rumble::motor_found()))
}

/// Sysfs directory for the panel refresh-rate driver (`POCKETUI_BASEOS_PANEL` overrides for offline tests).
pub fn panel_refresh_dir() -> PathBuf {
    std::env::var_os("POCKETUI_BASEOS_PANEL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(PANEL_REFRESH_DIR))
}

/// Plans a safe target panel refresh rate (in mHz) for `core_fps` within `[safe_min, safe_max]`.
///
/// - Exact rates inside `[safe_min, safe_max]` are preserved (`59.7275` -> `59728`, `50.0` -> `50000`, `60.0988` -> `60099`).
/// - Half-rate cores (`24..=30.25 fps`) are doubled into the safe band (e.g. `29.97` -> `59940`, `25.0` -> `50000`).
/// - Rates within ±1% of the safe bounds are clamped strictly to `[safe_min, safe_max]`.
/// - Invalid or wildly out-of-range rates (e.g. `75.47 Hz`, `15 Hz`, `0`, `NaN`) return `None` so stock timing stays intact.
pub fn plan_panel_mhz(core_fps: f64, safe_min: u32, safe_max: u32) -> Option<u32> {
    if !core_fps.is_finite() || core_fps <= 0.0 || core_fps > 1000.0 || safe_min == 0 || safe_min > safe_max {
        return None;
    }
    let raw_mhz = (core_fps * 1000.0).round() as u32;
    if (safe_min..=safe_max).contains(&raw_mhz) {
        return Some(raw_mhz);
    }
    let min_clamp = (safe_min as f64 * (1.0 - PANEL_CLAMP_MARGIN)).floor() as u32;
    let max_clamp = (safe_max as f64 * (1.0 + PANEL_CLAMP_MARGIN)).ceil() as u32;
    if (min_clamp..=max_clamp).contains(&raw_mhz) {
        return Some(raw_mhz.clamp(safe_min, safe_max));
    }
    if raw_mhz < safe_min {
        let doubled = raw_mhz.saturating_mul(2);
        if (safe_min..=safe_max).contains(&doubled) {
            return Some(doubled);
        }
        if (min_clamp..=max_clamp).contains(&doubled) {
            return Some(doubled.clamp(safe_min, safe_max));
        }
    }
    None
}

fn read_panel_u32(path: &Path) -> Option<u32> {
    std::fs::read_to_string(path).ok()?.trim().parse::<u32>().ok()
}

/// Whether LCD is explicitly confirmed as the active `disp0` output under `root`.
/// Conservative on missing or unreadable `disp/attr/sys`: returns `false` so panel refresh never
/// assumes LCD ownership or triggers a reset blindly when display status cannot be read.
pub fn lcd_owns_panel_under(root: &Path) -> bool {
    match std::fs::read_to_string(root.join(DISP_SYS_REL)) {
        Ok(s) => !s.contains("hdmi output") && s.contains("lcd output"),
        Err(_) => false,
    }
}

/// Whether an external/manual unsafe refresh mode (`allow_unsafe == 1`) is active on the panel module.
fn allow_unsafe_active(panel_dir: &Path) -> bool {
    read_panel_u32(&panel_dir.join("allow_unsafe")) == Some(1)
}

/// Reads the live panel refresh rate in mHz from `panel_dir/refresh_mhz`, bounded to plausible display rates.
/// Returns `None` whenever HDMI owns `disp0` (or `disp/attr/sys` reports LCD inactive).
pub fn read_live_panel_mhz_under(root: &Path, panel_dir: &Path) -> Option<u32> {
    if !lcd_owns_panel_under(root) {
        return None;
    }
    let v = read_panel_u32(&panel_dir.join("refresh_mhz"))?;
    (PANEL_VALID_MHZ_MIN..=PANEL_VALID_MHZ_MAX).contains(&v).then_some(v)
}

/// Reads the live BaseOS LCD panel refresh rate in mHz (`None` off BaseOS, on HDMI, or if the module is absent).
pub fn read_live_panel_mhz() -> Option<u32> {
    if !host() {
        return None;
    }
    read_live_panel_mhz_under(Path::new("/"), &panel_refresh_dir())
}

/// Restores exact stock panel timings via `panel_dir/reset` unless HDMI owns `disp0`, LCD is not active,
/// or manual `allow_unsafe == 1` mode is active.
pub fn reset_panel_refresh_under(root: &Path, panel_dir: &Path) -> bool {
    if !lcd_owns_panel_under(root) || allow_unsafe_active(panel_dir) {
        return false;
    }
    let reset = panel_dir.join("reset");
    if !reset.exists() {
        return false;
    }
    std::fs::write(&reset, "1\n").is_ok()
}

/// Restores exact stock panel timings on BaseOS (safe no-op off BaseOS, on HDMI, or without the kernel module).
pub fn reset_panel_refresh() -> bool {
    if !host() {
        return false;
    }
    reset_panel_refresh_under(Path::new("/"), &panel_refresh_dir())
}

/// RAII guard managing safe LCD panel refresh-rate matching via `/sys/kernel/baseos_panel/`.
///
/// Strictly clamps every write within `[safe_min_mhz, safe_max_mhz]`, never touches `allow_unsafe`
/// (and suspends matching whenever `allow_unsafe == 1`), verifies LCD ownership before every readback,
/// write, and reset, debounces dynamic `SET_SYSTEM_AV_INFO` switches, retains `needs_reapply`/`pending_fps`
/// across transient `EBUSY` failures with bounded retry, and restores stock timings on [`reset`](Self::reset)
/// and [`Drop`].
pub struct PanelRefresh {
    root: PathBuf,
    panel_dir: PathBuf,
    applied_mhz: Option<u32>,
    last_change: Option<Instant>,
    pending_fps: Option<f64>,
    retry_fps: Option<f64>,
    retry_force: bool,
    retry_at: Option<Instant>,
    retry_count: u32,
    needs_reapply: bool,
    logged_error: bool,
}

impl PanelRefresh {
    /// Whether the panel refresh sysfs interface is present and LCD (not HDMI) owns `disp0`.
    pub fn available_under(root: &Path, panel_dir: &Path) -> bool {
        lcd_owns_panel_under(root) && Self::sysfs_present(panel_dir)
    }

    fn sysfs_present(panel_dir: &Path) -> bool {
        panel_dir.join("refresh_mhz").is_file()
            && panel_dir.join("safe_min_mhz").is_file()
            && panel_dir.join("safe_max_mhz").is_file()
            && panel_dir.join("reset").exists()
    }

    /// Opens a session on BaseOS unless opted out (`POCKET_BASEOS_REFRESH=0`) or
    /// `/sys/kernel/baseos_panel/refresh_mhz` is absent.
    ///
    /// A transiently unreadable `disp/attr/sys` at startup never drops the session to `None`:
    /// the handle opens in a retryable state (`needs_reapply = true`) so the core's initial
    /// `match_fps` / `flush_pending` retries cleanly once display status becomes readable.
    pub fn open() -> Option<Self> {
        if !host() || std::env::var("POCKET_BASEOS_REFRESH").is_ok_and(|v| v.trim() == "0") {
            return None;
        }
        Self::open_under(PathBuf::from("/"), panel_refresh_dir())
    }

    /// Opens a session against explicit `root` and `panel_dir` paths whenever `refresh_mhz` exists.
    /// Shares the exact open policy with [`open`](Self::open): when `disp/attr/sys` is transiently
    /// unreadable (neither confirmed LCD nor confirmed HDMI), opens with `needs_reapply = true` so
    /// subsequent `match_fps` / `flush_pending` calls apply the target rate once LCD is confirmed.
    pub fn open_under(root: PathBuf, panel_dir: PathBuf) -> Option<Self> {
        if !panel_dir.join("refresh_mhz").is_file() {
            return None;
        }
        let mut session = Self::from_paths(root, panel_dir);
        if !lcd_owns_panel_under(&session.root) && !hdmi_output_active_under(&session.root) {
            session.needs_reapply = true;
        }
        Some(session)
    }

    fn from_paths(root: PathBuf, panel_dir: PathBuf) -> Self {
        Self {
            root,
            panel_dir,
            applied_mhz: None,
            last_change: None,
            pending_fps: None,
            retry_fps: None,
            retry_force: false,
            retry_at: None,
            retry_count: 0,
            needs_reapply: false,
            logged_error: false,
        }
    }

    fn clear_retry(&mut self) {
        self.retry_fps = None;
        self.retry_force = false;
        self.retry_at = None;
        self.retry_count = 0;
    }

    fn schedule_retry(&mut self, core_fps: f64, effective_force: bool, now: Instant) {
        if self.retry_count < PANEL_MAX_RETRIES {
            self.pending_fps = None;
            self.retry_fps = Some(core_fps);
            self.retry_force = effective_force;
            self.retry_count += 1;
            self.retry_at = Some(now + PANEL_RETRY_DELAY);
        } else {
            self.pending_fps = None;
            self.clear_retry();
            self.needs_reapply = false;
        }
    }

    /// Whether a debounced FPS change or bounded `EBUSY` retry is queued for [`flush_pending`](Self::flush_pending).
    pub fn has_pending(&self) -> bool {
        self.pending_fps.is_some() || self.retry_fps.is_some()
    }

    /// Whether a post-suspend re-apply is still outstanding (cleared only after a successful write).
    pub fn needs_reapply(&self) -> bool {
        self.needs_reapply
    }

    /// Applies a deferred FPS change or due bounded `EBUSY` retry once its cooldown has elapsed.
    /// Returns `Some(mhz)` only when a new refresh rate was actually applied (or reset to stock).
    pub fn flush_pending(&mut self) -> Option<u32> {
        self.flush_pending_at(Instant::now(), |p, s| std::fs::write(p, s))
    }

    fn flush_pending_at(
        &mut self,
        now: Instant,
        write_fn: impl FnMut(&Path, &str) -> std::io::Result<()>,
    ) -> Option<u32> {
        if let Some(fps) = self.retry_fps {
            if self.retry_at.is_some_and(|at| now < at) {
                return None;
            }
            return self.match_fps_with(fps, self.retry_force, now, write_fn);
        }
        let fps = self.pending_fps?;
        if self.last_change.is_some_and(|t| now.saturating_duration_since(t) < PANEL_DEBOUNCE) {
            return None;
        }
        // Do NOT drop `pending_fps` before the write succeeds: `match_fps_with` clears it on success
        // or transfers it into bounded `retry_fps` on transient `EBUSY`.
        self.match_fps_with(fps, self.needs_reapply, now, write_fn)
    }

    /// Reads the live hardware panel refresh rate in mHz from `refresh_mhz` (returns `None` on HDMI
    /// or when `disp/attr/sys` reports LCD inactive).
    pub fn read_live_mhz(&self) -> Option<u32> {
        read_live_panel_mhz_under(&self.root, &self.panel_dir)
    }

    /// Marks the session for forced re-apply (e.g. after suspend/resume when the kernel resets to stock).
    pub fn mark_needs_reapply(&mut self) {
        self.needs_reapply = true;
    }

    /// Matches the panel refresh rate to `core_fps` within the kernel's safe window and returns the
    /// live hardware rate read back in mHz (or `None` when HDMI owns `disp0` or sysfs is unreadable).
    pub fn match_fps(&mut self, core_fps: f64, force: bool) -> Option<u32> {
        self.match_fps_with(core_fps, force, Instant::now(), |p, s| std::fs::write(p, s))
    }

    fn match_fps_with(
        &mut self,
        core_fps: f64,
        force: bool,
        now: Instant,
        mut write_fn: impl FnMut(&Path, &str) -> std::io::Result<()>,
    ) -> Option<u32> {
        let effective_force = force || self.needs_reapply;
        if !lcd_owns_panel_under(&self.root) {
            if hdmi_output_active_under(&self.root) {
                self.pending_fps = None;
                self.clear_retry();
                self.needs_reapply = false;
            } else {
                // Display status is missing, unreadable, or transitional: stay conservative (do not
                // write), replace any stale older request with this latest FPS, and keep a bounded retry.
                self.schedule_retry(core_fps, effective_force, now);
            }
            return None;
        }
        // Manual unsafe mode (`allow_unsafe == 1`): suspend automatic matching instead of fighting it.
        if allow_unsafe_active(&self.panel_dir) {
            self.pending_fps = None;
            self.clear_retry();
            self.needs_reapply = false;
            return self.read_live_mhz();
        }
        let (Some(safe_min), Some(safe_max)) = (
            read_panel_u32(&self.panel_dir.join("safe_min_mhz")),
            read_panel_u32(&self.panel_dir.join("safe_max_mhz")),
        ) else {
            self.schedule_retry(core_fps, effective_force, now);
            return self.read_live_mhz();
        };
        if safe_min == 0 || safe_min > safe_max {
            self.schedule_retry(core_fps, effective_force, now);
            return self.read_live_mhz();
        }
        let Some(planned) = plan_panel_mhz(core_fps, safe_min, safe_max) else {
            self.pending_fps = None;
            self.clear_retry();
            self.needs_reapply = false;
            if self.applied_mhz.is_some() {
                self.reset();
            }
            return self.read_live_mhz();
        };
        let target = planned.clamp(safe_min, safe_max);
        let cur = self.read_live_mhz();
        if !effective_force && cur.is_some_and(|c| c.abs_diff(target) <= PANEL_HYSTERESIS_MHZ) {
            self.pending_fps = None;
            self.clear_retry();
            return cur;
        }
        if !effective_force && self.last_change.is_some_and(|t| now.saturating_duration_since(t) < PANEL_DEBOUNCE) {
            self.pending_fps = Some(core_fps);
            self.clear_retry();
            return cur;
        }
        let body = format!("{target}\n");
        match write_fn(&self.panel_dir.join("refresh_mhz"), &body) {
            Ok(()) => {
                self.logged_error = false;
                self.last_change = Some(now);
                if let Some(live) = self.read_live_mhz() {
                    self.pending_fps = None;
                    self.clear_retry();
                    self.needs_reapply = false;
                    self.applied_mhz = Some(live);
                    Some(live)
                } else {
                    // Write succeeded so the panel may have left stock (record applied_mhz for reset/Drop),
                    // but readback failed: retain a bounded pending retry instead of assuming `target`.
                    self.applied_mhz = Some(target);
                    self.schedule_retry(core_fps, effective_force, now);
                    None
                }
            }
            Err(e) => {
                if !self.logged_error {
                    self.logged_error = true;
                    eprintln!("panel refresh: {target} mHz skipped ({e})");
                }
                let transient = matches!(e.raw_os_error(), Some(libc::EBUSY | libc::EAGAIN | libc::EINTR));
                if transient {
                    self.schedule_retry(core_fps, effective_force, now);
                } else {
                    self.pending_fps = None;
                    self.clear_retry();
                    self.needs_reapply = false;
                }
                self.read_live_mhz()
            }
        }
    }

    /// Permanently relinquishes panel ownership so a delayed `Drop` never issues a reset over a
    /// successor core's live refresh rate after a `fast_switch` handover.
    pub fn disarm(&mut self) {
        self.applied_mhz = None;
        self.pending_fps = None;
        self.clear_retry();
        self.needs_reapply = false;
    }

    /// Restores stock panel timings via `reset` unless LCD ownership is unconfirmed or `allow_unsafe == 1`.
    /// Retains `applied_mhz` on failure so a subsequent reset or `Drop` can retry cleanly.
    pub fn reset(&mut self) -> bool {
        self.reset_with(|p, s| std::fs::write(p, s))
    }

    fn reset_with(&mut self, mut write_fn: impl FnMut(&Path, &str) -> std::io::Result<()>) -> bool {
        if !lcd_owns_panel_under(&self.root) || allow_unsafe_active(&self.panel_dir) {
            return false;
        }
        let reset = self.panel_dir.join("reset");
        if !reset.exists() {
            return false;
        }
        let ok = write_fn(&reset, "1\n").is_ok();
        if ok {
            self.disarm();
        }
        ok
    }

    /// Completes the panel reset before a `fast_switch` handover and unconditionally disarms this
    /// handle afterwards so a delayed `Drop` of the outgoing process can NEVER clobber the live
    /// refresh rate already applied by the successor core.
    pub fn handover_reset(&mut self) -> bool {
        self.handover_reset_with(|p, s| std::fs::write(p, s))
    }

    fn handover_reset_with(&mut self, mut write_fn: impl FnMut(&Path, &str) -> std::io::Result<()>) -> bool {
        let ok = if self.applied_mhz.is_some() {
            self.reset_with(&mut write_fn)
        } else {
            true
        };
        self.disarm();
        ok
    }
}

impl Drop for PanelRefresh {
    fn drop(&mut self) {
        if self.applied_mhz.is_some() {
            self.reset();
        }
    }
}

/// Detected USB-C playback sound card (`snd-usb-audio`) on BaseOS H700.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsbAudioCard {
    pub card: u32,
    pub device: u32,
    pub id: String,
    /// Stable connection identity (`card|device|id|usbid|devnum`) shared with `hwroot/usr/bin/volume`
    /// so mixer initialization state is bound to this concrete USB attachment.
    pub conn_key: String,
}

/// Validates a plain Bluetooth MAC address (`XX:XX:XX:XX:XX:XX`, ASCII hex).
/// Used uniformly across audio routing, ALSA device naming, and shell shims so corrupt markers
/// never shadow real routes or inject ALSA syntax.
pub fn valid_bt_mac(s: &str) -> bool {
    s.len() == 17
        && s.bytes()
            .enumerate()
            .all(|(i, b)| if i % 3 == 2 { b == b':' } else { b.is_ascii_hexdigit() })
}

fn sanitize_conn_field(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(c, '|' | '\r' | '\n' | ' ' | '\t'))
        .collect()
}

pub(crate) fn usb_conn_key_for(card: u32, device: u32, id: &str, usbid: &str, devnum: &str) -> String {
    format!(
        "{card}|{device}|{}|{}|{}",
        sanitize_conn_field(id),
        sanitize_conn_field(usbid),
        sanitize_conn_field(devnum),
    )
}

/// Active BaseOS audio destination resolved in strict priority order:
/// `Bluetooth > HDMI > USB-C audio > built-in audiocodec`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BaseosAudioTarget {
    Bluetooth(String),
    Hdmi,
    Usb { card: u32, device: u32 },
    Codec,
}

impl BaseosAudioTarget {
    /// Stable string key for stream route-change tracking (`ui_sound::live_route`).
    pub fn route_key(&self) -> String {
        match self {
            BaseosAudioTarget::Bluetooth(mac) => format!("bt:{mac}"),
            BaseosAudioTarget::Hdmi => "hdmi".into(),
            BaseosAudioTarget::Usb { card, device } => format!("usb:{card}:{device}"),
            BaseosAudioTarget::Codec => "codec".into(),
        }
    }
}

fn is_builtin_sound_id(id: &str) -> bool {
    matches!(id, "audiocodec" | "ahubhdmi" | "ahubdam") || id.starts_with("snddaudio")
}

fn is_usb_sysfs_path(path: &Path) -> bool {
    path.components().any(|c| {
        c.as_os_str()
            .to_str()
            .is_some_and(|s| s.starts_with("usb") && s[3..].chars().next().is_some_and(|ch| ch.is_ascii_digit()))
    })
}

/// Scans `sys_sound` (usually `/sys/class/sound`) and `proc_asound` (usually `/proc/asound`) for the
/// lowest-numbered USB playback sound card. Excludes built-in H700 codecs and capture/MIDI-only USB
/// devices (requires a `pcmC<N>D<D>p` playback node).
pub fn usb_audio_card_under(sys_sound: &Path, proc_asound: &Path) -> Option<UsbAudioCard> {
    let entries = std::fs::read_dir(sys_sound).ok()?;
    let mut cards: Vec<(u32, PathBuf)> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let rest = name.strip_prefix("card")?;
            if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let num: u32 = rest.parse().ok()?;
            let path = e.path();
            path.is_dir().then_some((num, path))
        })
        .collect();
    cards.sort_by_key(|(num, _)| *num);

    for (card_num, card_dir) in cards {
        let id = std::fs::read_to_string(card_dir.join("id"))
            .unwrap_or_default()
            .trim()
            .to_string();
        if is_builtin_sound_id(&id) {
            continue;
        }
        let has_usbid = proc_asound.join(format!("card{card_num}")).join("usbid").is_file();
        let driver_usb = std::fs::canonicalize(card_dir.join("device/driver"))
            .ok()
            .and_then(|p| p.file_name().map(|n| n == "snd-usb-audio"))
            .unwrap_or(false);
        let path_usb = std::fs::canonicalize(card_dir.join("device"))
            .ok()
            .is_some_and(|p| is_usb_sysfs_path(&p));
        if !(has_usbid || driver_usb || path_usb) {
            continue;
        }
        let prefix = format!("pcmC{card_num}D");
        let mut best_dev: Option<u32> = None;
        if let Ok(nodes) = std::fs::read_dir(&card_dir) {
            for entry in nodes.filter_map(Result::ok) {
                let Some(name) = entry.file_name().into_string().ok() else { continue };
                let Some(mid) = name.strip_prefix(&prefix).and_then(|s| s.strip_suffix('p')) else { continue };
                if mid.is_empty() || !mid.bytes().all(|b| b.is_ascii_digit()) {
                    continue;
                }
                if let Ok(dev) = mid.parse::<u32>() {
                    best_dev = Some(best_dev.map_or(dev, |cur| cur.min(dev)));
                }
            }
        }
        if let Some(device) = best_dev {
            let usbid = std::fs::read_to_string(proc_asound.join(format!("card{card_num}")).join("usbid"))
                .unwrap_or_default();
            let devnum = std::fs::read_to_string(card_dir.join("device/../devnum"))
                .or_else(|_| std::fs::read_to_string(card_dir.join("device/devnum")))
                .unwrap_or_default();
            let conn_key = usb_conn_key_for(card_num, device, &id, &usbid, &devnum);
            return Some(UsbAudioCard { card: card_num, device, id, conn_key });
        }
    }
    None
}

fn env_path_or(key: &str, default: &str) -> PathBuf {
    std::env::var_os(key)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

/// Live USB-C playback card detection using `BASEOS_SYS_SOUND` / `BASEOS_PROC_ASOUND` overrides when set.
pub fn usb_audio_card() -> Option<UsbAudioCard> {
    usb_audio_card_under(
        &env_path_or("BASEOS_SYS_SOUND", "/sys/class/sound"),
        &env_path_or("BASEOS_PROC_ASOUND", "/proc/asound"),
    )
}

/// Resolves active BaseOS audio routing under `run`, `sys_sound`, and `proc_asound`:
/// `Bluetooth > HDMI > USB-C audio > built-in audiocodec`.
pub fn active_audio_target_in(run: &Path, sys_sound: &Path, proc_asound: &Path) -> BaseosAudioTarget {
    if let Ok(raw) = std::fs::read_to_string(run.join("bt-audio")) {
        let mac = raw.trim();
        if valid_bt_mac(mac) {
            return BaseosAudioTarget::Bluetooth(mac.to_string());
        }
    }
    if let Ok(raw) = std::fs::read_to_string(run.join("audio-route")) {
        if raw.trim() == HDMI_ALSA_CARD {
            return BaseosAudioTarget::Hdmi;
        }
    }
    if let Some(usb) = usb_audio_card_under(sys_sound, proc_asound) {
        return BaseosAudioTarget::Usb { card: usb.card, device: usb.device };
    }
    BaseosAudioTarget::Codec
}

/// Resolves the live BaseOS audio destination (`Bluetooth > HDMI > USB-C audio > audiocodec`).
pub fn active_audio_target() -> BaseosAudioTarget {
    let run = std::env::var_os("BASEOS_RUN")
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var_os("BRICK_RUN").filter(|v| !v.is_empty()))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp/pocket-ui-baseos"));
    active_audio_target_in(
        &run,
        &env_path_or("BASEOS_SYS_SOUND", "/sys/class/sound"),
        &env_path_or("BASEOS_PROC_ASOUND", "/proc/asound"),
    )
}

/// How the `volume` helper set up the USB sound card connected as `conn_key` (`hw` or `softvol`), from its note
/// `<run>/usb-mixer`. None before it did, also when the note is another connection's.
pub(crate) fn usb_mixer_mode(run: &Path, conn_key: &str) -> Option<String> {
    let note = std::fs::read_to_string(run.join("usb-mixer")).ok()?;
    let (mode, key) = note.trim().split_once(' ')?;
    (key == conn_key && matches!(mode, "hw" | "softvol")).then(|| mode.to_string())
}

/// Whether the `volume` helper has set the mixers up for where the sound goes now: this very USB card (a new one stays
/// silent until then), or the chip's speaker without a USB card's note left over (the helper keeps the speaker off while
/// one is connected). Bluetooth and HDMI have services of their own that call the helper.
fn volume_matches_route() -> Result<(), String> {
    let run = env_path_or("BASEOS_RUN", "/tmp/pocket-ui-baseos");
    match active_audio_target() {
        BaseosAudioTarget::Usb { .. } => match usb_audio_card() {
            Some(usb) if usb_mixer_mode(&run, &usb.conn_key).is_none() => Err(usb.conn_key),
            _ => Ok(()),
        },
        BaseosAudioTarget::Codec if run.join("usb-mixer").exists() => Err("codec".into()),
        _ => Ok(()),
    }
}

/// How often [`settle_volume`] starts the helper for the same connection.
const SETTLE_TRIES: u32 = 3;

/// True once the mixers fit where the sound goes ([`volume_matches_route`]). If they don't, the `volume` helper is started
/// on a thread of its own ([`sync_volume_async`]), at most [`SETTLE_TRIES`] times for one connection. A helper that
/// doesn't manage it is left alone then, and the answer stays false until the mixers do fit, whoever set them up.
///
/// A route change seen by an open stream starts the helper too, but a USB card can come or go while no stream is open and
/// nobody looks. So whoever opens one asks here: the menu sounds, a game's writer and the watcher beside every game.
pub fn settle_volume() -> bool {
    static ASKED: std::sync::Mutex<Option<(String, u32)>> = std::sync::Mutex::new(None);
    if !host() || crate::proc::mock() {
        return true;
    }
    // Read before the look at the mixers: a helper that ends in between has done its work by then.
    let running = VOLUME_SYNC_RUNNING.load(std::sync::atomic::Ordering::Acquire);
    let mut asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
    let Err(connection) = volume_matches_route() else {
        *asked = None;
        return true;
    };
    if running {
        return false;
    }
    let tries = asked.as_ref().filter(|(c, _)| *c == connection).map_or(0, |(_, n)| *n);
    if tries < SETTLE_TRIES {
        *asked = Some((connection, tries + 1));
        sync_volume_async();
    }
    false
}

/// [`sync_volume_async`]'s helper is running, and another run was asked for meanwhile.
static VOLUME_SYNC_RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static VOLUME_SYNC_QUEUED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Triggers a coalesced, non-blocking `volume restore` on BaseOS so the built-in speaker is muted when
/// a USB-C DAC connects (and USB mixer / `usb-softvol` configured) and re-enabled immediately on unplug.
pub fn sync_volume_async() {
    use std::sync::atomic::Ordering;
    use VOLUME_SYNC_QUEUED as QUEUED;
    use VOLUME_SYNC_RUNNING as RUNNING;

    if !host() || crate::proc::mock() {
        return;
    }
    #[cfg(feature = "brick")]
    crate::audio_route::invalidate_digital_route_gain_cache();

    QUEUED.store(true, Ordering::Release);
    if RUNNING.swap(true, Ordering::AcqRel) {
        return;
    }
    let spawned = std::thread::Builder::new().name("baseos-vol-sync".into()).spawn(|| {
        loop {
            QUEUED.store(false, Ordering::Release);
            let bin = std::env::var_os("BASEOS_VOLUME_CMD")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .or_else(|| {
                    std::env::var_os("POCKETUI_HW_ROOT")
                        .filter(|v| !v.is_empty())
                        .map(|r| PathBuf::from(r).join("usr/bin/volume"))
                        .filter(|p| p.is_file())
                })
                .unwrap_or_else(|| PathBuf::from("volume"));
            let mut cmd = std::process::Command::new(bin);
            cmd.arg("restore");
            let _ = crate::proc::run_with_timeout(&mut cmd, Duration::from_secs(3));
            #[cfg(feature = "brick")]
            crate::audio_route::invalidate_digital_route_gain_cache();
            if !QUEUED.load(Ordering::Acquire) {
                RUNNING.store(false, Ordering::Release);
                if !QUEUED.load(Ordering::Acquire) || RUNNING.swap(true, Ordering::AcqRel) {
                    break;
                }
            }
        }
    });
    if spawned.is_err() {
        RUNNING.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    /// The next stick light frame goes out although a program starting meanwhile still holds the line's file.
    #[test]
    fn the_led_lines_turn_ends_with_the_frame() {
        let dir = TestDir::new("baseos-uart-turn");
        let path = dir.join("tty");
        std::fs::write(&path, b"").unwrap();
        let open = || std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        let line = open();
        let turn = uart_turn(&line).expect("nobody writes");
        assert!(uart_turn(&open()).is_none(), "one frame at a time");
        drop(turn);
        // `line` is the same open file and stays open here, as that program's copy would.
        assert!(uart_turn(&open()).is_some(), "the next frame");
        drop(line);
    }

    #[test]
    fn all_eleven_baseos_targets_map_to_known_h700_boards_and_rg28xx_rotates() {
        assert_eq!(TARGETS.len(), 11);
        for &(target, expected_key, expected_rot) in TARGETS {
            assert_eq!(device_for_target(target), Some(expected_key), "{target}");
            assert_eq!(device_for_target(&target.to_ascii_uppercase()), Some(expected_key), "{target} uppercase");
            assert_eq!(rotated_target(target), expected_rot, "{target} rotation");
            let d = crate::device::from_override(expected_key);
            let m = d.model.unwrap_or_else(|| panic!("missing device row for {expected_key}"));
            assert!(m.is_h700(), "{expected_key} must resolve to Model::H700");
            assert_eq!(m.key(), expected_key);
        }
        assert_eq!(device_for_target("rg35xxplus"), Some("rg35xx-plus"));
        assert_eq!(device_for_target("rg40xxv"), Some("rg40xx-v"));
        assert!(rotated_target("rg28xx"));
        assert!(!rotated_target("rg35xxplus"));
        assert!(!rotated_target("rg40xxv"));
        assert_eq!(device_for_target("unknown-target"), None);
    }

    #[test]
    fn clamshell_guard_matches_only_baseos_sp_targets_and_leaves_rocknix_and_rotate_untouched() {
        for &(target, key, _) in TARGETS {
            let model = crate::device::from_override(key).model;
            let expected = matches!(target, "rg35xxsp" | "rg34xxsp" | "rgsp");
            assert_eq!(clamshell_target(target), expected, "clamshell_target({target})");
            assert_eq!(is_clamshell_for(true, Some(target), model), expected, "BaseOS target {target}");
            assert_eq!(is_clamshell_for(true, None, model), expected, "BaseOS model fallback {key}");
            assert!(!is_clamshell_for(false, Some(target), model), "non-BaseOS must never trigger hallkey for {target}");
            assert!(!is_clamshell_for(false, None, model), "non-BaseOS model fallback must never trigger hallkey for {key}");
        }
        // ROCKNIX Flip 2, RG DS Plus, and RG Rotate swivel must stay 100% untouched even if baseos_host were queried.
        for model in [Model::Flip2, Model::RgDsPlus, Model::RgRotate, Model::MiniV2] {
            assert!(!is_clamshell_for(false, None, Some(model)), "non-BaseOS {model:?}");
            assert!(!is_clamshell_for(true, None, Some(model)), "non-H700 {model:?} must never use H700 hallkey");
            assert!(!is_clamshell_for(true, Some("rgrotate"), Some(model)), "swivel target must never use H700 hallkey");
        }
    }

    #[test]
    fn hallkey_monitor_tracks_lid_close_and_open_edges_from_sysfs() {
        let dir = TestDir::new("baseos-hallkey");
        let hall = dir.join("hallkey");
        assert_eq!(hallkey_closed_at(&hall), None, "missing sysfs node must not crash");

        std::fs::write(&hall, "1\n").unwrap();
        assert_eq!(hallkey_closed_at(&hall), Some(false), "1 means open");
        let mut mon = HallkeyMonitor::new(hallkey_closed_at(&hall));
        assert_eq!(mon.is_closed(), Some(false));
        assert_eq!(mon.poll(hallkey_closed_at(&hall)), None, "steady open emits nothing");

        // Close the lid -> edge to closed (true)
        std::fs::write(&hall, "0\n").unwrap();
        assert_eq!(hallkey_closed_at(&hall), Some(true), "0 means closed");
        assert_eq!(mon.poll(hallkey_closed_at(&hall)), Some(true), "open->closed emits true");
        assert_eq!(mon.poll(hallkey_closed_at(&hall)), None, "steady closed emits nothing");

        // Transient unreadable sysfs during suspend/resume must not clear or spuriously fire
        assert_eq!(mon.poll(None), None);
        assert_eq!(mon.is_closed(), Some(true));

        // Open the lid -> edge to open (false)
        std::fs::write(&hall, "1\n").unwrap();
        assert_eq!(mon.poll(hallkey_closed_at(&hall)), Some(false), "closed->open emits false");
        assert_eq!(mon.poll(hallkey_closed_at(&hall)), None, "steady open emits nothing");

        // Uninitialized monitor seeds baseline on first valid read without spurious event
        let mut late = HallkeyMonitor::new(None);
        assert_eq!(late.poll(Some(false)), None);
        assert_eq!(late.poll(Some(true)), Some(true));
        assert_eq!(parse_hallkey_closed("not-a-number"), None);
    }

    #[test]
    fn stick_led_targets_visibility_and_serial_protocol_framing() {
        for &(target, key, _) in TARGETS {
            let model = crate::device::from_override(key).model;
            let has_rings = matches!(target, "rg40xxh" | "rg40xxv" | "rgcubexx");
            assert_eq!(has_stick_leds_target(target), has_rings, "target {target}");
            assert_eq!(has_stick_leds_for(true, Some(target), model), has_rings, "BaseOS {target}");
            assert_eq!(has_stick_leds_for(true, None, model), has_rings, "BaseOS model fallback {key}");
            assert!(!has_stick_leds_for(false, Some(target), model), "non-BaseOS {target}");
            assert_eq!(leaves_out_for("leds", false, has_rings), !has_rings, "leds visibility for {target}");
            assert_eq!(leaves_out_for("leds", true, has_rings), !has_rings, "leds visibility with GPU for {target}");
        }
        assert_eq!(stick_led_banks_target("rg40xxv"), 1);
        assert_eq!(stick_led_banks_target("rg40xxh"), 2);
        assert_eq!(stick_led_banks_target("rgcubexx"), 2);
        assert_eq!(stick_led_banks_target("rg35xxplus"), 0);
        assert_eq!(stick_led_banks_target("rg35xxh"), 0);
        assert_eq!(stick_led_banks_target("rg35xxsp"), 0);

        // Verify 51-byte solid frame header, right-bank-first layout, left bank, and 8-bit checksum
        let frame = stick_led_solid_frame(127, (10, 20, 30), (40, 50, 60));
        assert_eq!(frame.len(), LED_SOLID_FRAME_LEN);
        assert_eq!(frame[0], LED_MCU_MODE_SOLID);
        assert_eq!(frame[1], 127);
        for i in 0..LED_PIXELS_PER_BANK {
            assert_eq!(&frame[2 + i * 3..2 + (i + 1) * 3], &[10, 20, 30], "right LED {i}");
            assert_eq!(&frame[26 + i * 3..26 + (i + 1) * 3], &[40, 50, 60], "left LED {i}");
        }
        let expected_sum: u32 = frame[..50].iter().map(|&b| u32::from(b)).sum();
        assert_eq!(frame[50], (expected_sum & 0xFF) as u8);

        // Brightness 0 forces black solid frame with checksum == 1
        let off = stick_led_solid_frame(0, (255, 100, 50), (255, 100, 50));
        assert_eq!(off[0], LED_MCU_MODE_SOLID);
        assert_eq!(off[1], 0);
        assert!(off[2..50].iter().all(|&b| b == 0), "off frame must zero all RGB bytes");
        assert_eq!(off[50], 1);

        // End-to-end mock root write: powers mcu_pwr on for colour and cuts it on off
        let root = TestDir::new("baseos-leds-uart");
        let tty = root.join(LED_TTY_REL);
        let mcu = root.join(LED_MCU_PWR_REL);
        std::fs::create_dir_all(tty.parent().unwrap()).unwrap();
        std::fs::create_dir_all(mcu.parent().unwrap()).unwrap();
        std::fs::write(&tty, b"").unwrap();
        std::fs::write(&mcu, "0\n").unwrap();

        assert!(write_stick_leds_under(&root, 127, (30, 90, 255), (30, 90, 255)));
        assert_eq!(std::fs::read_to_string(&mcu).unwrap().trim(), "1");
        let written = std::fs::read(&tty).unwrap();
        assert_eq!(written, stick_led_solid_frame(127, (30, 90, 255), (30, 90, 255)));

        // Truncate mock file before off write and verify off frame + mcu_pwr=0
        std::fs::write(&tty, b"").unwrap();
        assert!(write_stick_leds_under(&root, 0, (30, 90, 255), (30, 90, 255)));
        assert_eq!(std::fs::read_to_string(&mcu).unwrap().trim(), "0");
        assert_eq!(std::fs::read(&tty).unwrap(), stick_led_solid_frame(0, (0, 0, 0), (0, 0, 0)));

        // Missing ttyS5 degrades cleanly to false without panic
        let empty = TestDir::new("baseos-leds-missing");
        assert!(!write_stick_leds_under(&empty, 127, (30, 90, 255), (30, 90, 255)));
    }

    #[test]
    fn hdmi_detection_dispdbg_switch_and_audio_routing_fallback_safely_when_sysfs_absent() {
        // Missing sysfs: zero crash, safe Codec fallback
        let empty = TestDir::new("baseos-hdmi-empty");
        assert!(!hdmi_connected_under(&empty));
        assert!(!hdmi_output_active_under(&empty));
        assert!(!dispdbg_available_under(&empty));
        assert_eq!(audio_route_under(&empty), AudioRoute::Codec);
        assert!(!dispdbg_switch_under(&empty, true));

        // Extcon parser accepts both plain integers and HDMI=1 key-value format
        assert!(parse_extcon_connected("1\n"));
        assert!(!parse_extcon_connected("0\n"));
        assert!(parse_extcon_connected("HDMI=1\n"));
        assert!(!parse_extcon_connected("HDMI=0\n"));
        assert!(!parse_extcon_connected("USB=1\n"));

        // A plugged cable with the built-in screen still on keeps the sound on the handheld,
        // also when the ahubhdmi card is there.
        let root = TestDir::new("baseos-hdmi-live");
        let extcon = root.join("sys/class/extcon/hdmi/state");
        std::fs::create_dir_all(extcon.parent().unwrap()).unwrap();
        std::fs::write(&extcon, "HDMI=1\n").unwrap();
        assert!(hdmi_connected_under(&root));
        let cards = root.join(ASOUND_CARDS_REL);
        std::fs::create_dir_all(cards.parent().unwrap()).unwrap();
        std::fs::write(&cards, " 0 [audiocodec     ]: audiocodec - audiocodec\n 2 [ahubhdmi       ]: ahubhdmi - ahubhdmi\n").unwrap();
        assert_eq!(audio_route_under(&root), AudioRoute::Codec, "cable alone, picture on the LCD: sound stays on the handheld");

        // disp0 really outputs HDMI: the sound goes with the picture.
        let disp_sys = root.join(DISP_SYS_REL);
        std::fs::create_dir_all(disp_sys.parent().unwrap()).unwrap();
        std::fs::write(&disp_sys, "screen 0:\nhdmi output(1920x1080)\n").unwrap();
        assert_eq!(audio_route_under(&root), AudioRoute::Hdmi);

        // HDMI output without the ahubhdmi card falls back to Codec.
        std::fs::write(&cards, " 0 [audiocodec     ]: audiocodec - audiocodec\n").unwrap();
        assert_eq!(audio_route_under(&root), AudioRoute::Codec, "missing ahubhdmi card falls back to Codec");
        std::fs::write(&cards, " 0 [audiocodec     ]: audiocodec - audiocodec\n 2 [ahubhdmi       ]: ahubhdmi - ahubhdmi\n").unwrap();

        // Back on the LCD: Codec again.
        std::fs::write(&disp_sys, "screen 0:\nlcd output\n").unwrap();
        std::fs::write(&extcon, "HDMI=0\n").unwrap();
        assert!(!hdmi_connected_under(&root));
        assert_eq!(audio_route_under(&root), AudioRoute::Codec);

        // dispdbg switch writes exact sunxi command sequence
        let dispdbg = root.join(DISPDBG_REL);
        std::fs::create_dir_all(&dispdbg).unwrap();
        for f in ["name", "command", "param", "start"] {
            std::fs::write(dispdbg.join(f), "").unwrap();
        }
        assert!(dispdbg_available_under(&root));
        assert!(dispdbg_switch_under(&root, true));
        assert_eq!(std::fs::read_to_string(dispdbg.join("name")).unwrap(), "disp0");
        assert_eq!(std::fs::read_to_string(dispdbg.join("command")).unwrap(), "switch");
        assert_eq!(std::fs::read_to_string(dispdbg.join("param")).unwrap(), DISP_SWITCH_HDMI_PARAM);
        assert_eq!(std::fs::read_to_string(dispdbg.join("start")).unwrap(), "1");

        assert!(dispdbg_switch_under(&root, false));
        assert_eq!(std::fs::read_to_string(dispdbg.join("param")).unwrap(), DISP_SWITCH_LCD_PARAM);

        let disp_sys = root.join(DISP_SYS_REL);
        std::fs::create_dir_all(disp_sys.parent().unwrap()).unwrap();
        std::fs::write(&disp_sys, "screen 0:\nde_rate 300000000 hz\nhdmi output(1920x1080)\n").unwrap();
        assert!(hdmi_output_active_under(&root));
        assert_eq!(parse_disp_output_size("screen 0:\nhdmi output(1920x1080)\n"), Some((1920, 1080)));
        assert_eq!(parse_disp_output_size("screen 0:\nhdmi output(1280x720)\n"), Some((1280, 720)));
        assert_eq!(parse_disp_output_size("screen 0:\nlcd output(640x480)\n"), None);

        // Legacy switch/hdmi/state fallback when extcon is absent
        let sw_root = TestDir::new("baseos-hdmi-switch");
        let sw = sw_root.join("sys/class/switch/hdmi/state");
        std::fs::create_dir_all(sw.parent().unwrap()).unwrap();
        std::fs::write(&sw, "0\n").unwrap();
        assert!(!hdmi_connected_under(&sw_root));
        std::fs::write(&sw, "1\n").unwrap();
        assert!(hdmi_connected_under(&sw_root));
    }

    #[test]
    fn hdmi_verification_panel_sizes_and_hotplug_state_machine_prevent_lockout() {
        assert_eq!(panel_size_for_target("rg28xx"), (480, 640));
        assert_eq!(panel_size_for_target("rg34xx"), (720, 480));
        assert_eq!(panel_size_for_target("rg34xxsp"), (720, 480));
        assert_eq!(panel_size_for_target("rgsp"), (720, 480));
        assert_eq!(panel_size_for_target("rgcubexx"), (720, 720));
        assert_eq!(panel_size_for_target("rg35xxplus"), (640, 480));
        assert_eq!(panel_size_for_target("rg40xxv"), (640, 480));

        // Verified HDMI requires ALL three: HPD connected + disp0 active + 1280x720 framebuffer
        assert!(hdmi_switch_verified(true, true, Some((1280, 720))));
        assert!(!hdmi_switch_verified(false, true, Some((1280, 720))), "unplugged cable must fail verification");
        assert!(!hdmi_switch_verified(true, false, Some((1280, 720))), "inactive disp0 must fail verification");
        assert!(!hdmi_switch_verified(true, true, Some((640, 480))), "unresized fb0 must fail verification");
        assert!(!hdmi_switch_verified(true, true, None), "unreadable fb0 must fail verification");

        // Hotplug state machine: plug in, unplug revert, failed-plug latch, opt-out disable
        assert_eq!(hotplug_next_mode(true, true, false, false), Some(true), "plug in requests HDMI");
        assert_eq!(hotplug_next_mode(true, true, true, false), None, "steady HDMI does nothing");
        assert_eq!(hotplug_next_mode(true, false, true, false), Some(false), "unplug reverts to LCD");
        assert_eq!(hotplug_next_mode(true, false, false, false), None, "steady LCD does nothing");
        assert_eq!(hotplug_next_mode(true, true, false, true), None, "failed plug stays latched until replug");
        assert_eq!(hotplug_next_mode(false, true, false, false), None, "opt-out keeps LCD");
        assert_eq!(hotplug_next_mode(false, true, true, false), Some(false), "opt-out still reverts stale active HDMI");
        assert_eq!(hotplug_next_mode(false, false, true, false), Some(false), "unplug always reverts even with opt-out");
    }

    /// After a deep sleep `baseos-suspend` turns `mcu_pwr` back on right away, and the dark frame queued before the
    /// suspend may never have run (the LED worker keeps only the newest job). The repaint after the wake must still
    /// power the MCU itself and give it time to start before the first frame, or the rings stay dark.
    #[test]
    fn stick_leds_repaint_after_a_deep_sleep_waits_for_the_mcu_to_start() {
        let root = TestDir::new("baseos-leds-wake");
        let tty = root.join(LED_TTY_REL);
        let mcu = root.join(LED_MCU_PWR_REL);
        std::fs::create_dir_all(tty.parent().unwrap()).unwrap();
        std::fs::create_dir_all(mcu.parent().unwrap()).unwrap();
        std::fs::write(&tty, b"").unwrap();
        std::fs::write(&mcu, "0\n").unwrap();

        // Rings lit before the sleep: the rail comes up and the MCU gets its start-up wait once.
        let mut settles = 0;
        assert!(write_stick_leds_settling(&root, 127, (30, 90, 255), (30, 90, 255), || settles += 1));
        assert_eq!(settles, 1, "first colour after power-up waits for the MCU");

        // Deep sleep: the suspend script cut the rail and turned it back on at the wake (it was on before).
        std::fs::write(&mcu, "1\n").unwrap();
        std::fs::write(&tty, b"").unwrap();

        // The screen comes back, then the saved colour is repainted.
        stick_leds_woke_under(&root);
        let mut settles = 0;
        assert!(write_stick_leds_settling(&root, 127, (30, 90, 255), (30, 90, 255), || settles += 1));
        assert_eq!(settles, 1, "the repaint after a wake waits for the freshly started MCU");
        assert_eq!(std::fs::read_to_string(&mcu).unwrap().trim(), "1", "the rail is on after the repaint");
        assert_eq!(std::fs::read(&tty).unwrap(), stick_led_solid_frame(127, (30, 90, 255), (30, 90, 255)));

        // A colour change while awake does not wait again.
        let mut settles = 0;
        assert!(write_stick_leds_settling(&root, 200, (255, 0, 0), (255, 0, 0), || settles += 1));
        assert_eq!(settles, 0, "no extra wait while the MCU runs");

        // No rail file (another board): nothing to do, nothing breaks.
        let bare = TestDir::new("baseos-leds-wake-bare");
        stick_leds_woke_under(&bare);
        assert!(!bare.join(LED_MCU_PWR_REL).exists());
    }

    #[test]
    fn anbernic_keys_maps_every_h700_control_and_ignores_key_goto_pulse() {
        let cases = [
            (304, Some(Button::East)),
            (305, Some(Button::South)),
            (306, Some(Button::West)),
            (307, Some(Button::North)),
            (308, Some(Button::L1)),
            (309, Some(Button::R1)),
            (310, Some(Button::Select)),
            (311, Some(Button::Start)),
            (312, Some(Button::Mode)),
            (313, Some(Button::L3)),
            (314, Some(Button::L2)),
            (315, Some(Button::R2)),
            (316, Some(Button::R3)),
            (KEY_GOTO, None),
            (103, Some(Button::Up)),
            (108, Some(Button::Down)),
            (105, Some(Button::Left)),
            (106, Some(Button::Right)),
            (114, Some(Button::VolDown)),
            (115, Some(Button::VolUp)),
            (116, Some(Button::Power)),
        ];
        for (code, expected) in cases {
            assert_eq!(pad_button_for(true, PAD, code), Some(expected), "code {code}");
        }
        assert_eq!(pad_button_for(true, "  ANBERNIC-keys  ", 304), Some(Some(Button::East)));
        assert_eq!(pad_button_for(true, PAD, 354), Some(None), "KEY_GOTO (354) must be strictly ignored");
        assert_eq!(pad_button_for(true, PAD, 999), Some(None), "unknown codes must not leak to generic map");
    }

    #[test]
    fn non_baseos_hosts_and_other_pads_are_untouched() {
        for code in [304u16, 305, 306, 307, 312, 314, 315, 316, KEY_GOTO] {
            assert_eq!(pad_button_for(false, PAD, code), None, "ROCKNIX/Brick/Android must ignore BaseOS map");
            assert_eq!(pad_button_for(true, "H700 Gamepad", code), None, "ROCKNIX H700 Gamepad must stay untouched");
            assert_eq!(pad_button_for(true, "TRIMUI Player1", code), None, "TrimUI pad must stay untouched");
        }
    }

    #[test]
    fn baseos_hides_unwired_rows_and_keeps_working_rows() {
        for key in ["cartridge", "pc_streaming"] {
            assert!(leaves_out_for(key, true, true) && leaves_out_for(key, false, false), "{key} hidden on BaseOS");
        }
        // Remote access, Tailscale, and Save sync are the card's own: never on the
        // fixed list, only gone where start.sh did not link their helper.
        for key in ["remote", "tailscale", "sync"] {
            for (gpu, leds) in [(true, true), (true, false), (false, true), (false, false)] {
                assert!(!leaves_out_for(key, gpu, leds), "{key} stays on BaseOS");
            }
        }
        // In-app updates are wired on BaseOS (signed `baseos` channel, atomic app swap, boot rollback).
        for (gpu, leds) in [(true, true), (true, false), (false, true), (false, false)] {
            assert!(!leaves_out_for("updates", gpu, leds), "Settings › System › Updates stays on BaseOS");
        }
        // Stick LEDs shown on RG40XX/CubeXX (stick_leds=true), hidden on Plus/H/SP (stick_leds=false)
        assert!(leaves_out_for("leds", false, false) && leaves_out_for("leds", true, false));
        assert!(!leaves_out_for("leds", false, true) && !leaves_out_for("leds", true, true));

        assert!(leaves_out("frames", false) && !leaves_out("frames", true));
        assert!(leaves_out("pixel_path_live", false) && !leaves_out("pixel_path_live", true));
        for key in ["radios", "bluetooth", "time", "haptics", "sleep", "storage", "web", "pocket_sync", "romm", "kids", "test_buttons", "screenshots"] {
            assert!(!leaves_out(key, false), "{key} stays available on BaseOS");
        }
        if !host() {
            assert!(!hides("leds") && !hides("tailscale") && !hides("frames"));
        }
    }

    /// Remote access, Tailscale, and Save sync show where start.sh linked the card's helper (a board with a Wi-Fi chip
    /// and the programs on the card), and nowhere else: no switch that does nothing on the RG28XX or the RG35XX 2024.
    #[test]
    fn baseos_remote_and_tailscale_follow_the_card_helpers_in_the_hardware_root() {
        let d = TestDir::new("baseos-card-services");
        let root = d.join("hwroot");
        std::fs::create_dir_all(root.join("usr/bin")).unwrap();
        for key in ["remote", "tailscale", "sync"] {
            assert!(service_missing(key, Some(&root)), "{key}: no helper linked, no row");
            assert!(service_missing(key, None), "{key}: no hardware root, no row");
        }
        std::fs::write(root.join("usr/bin/brick-ssh"), "#!/bin/sh\n").unwrap();
        assert!(!service_missing("remote", Some(&root)) && service_missing("tailscale", Some(&root)) && service_missing("sync", Some(&root)));
        std::fs::write(root.join("usr/bin/brick-tailscale"), "#!/bin/sh\n").unwrap();
        assert!(!service_missing("remote", Some(&root)) && !service_missing("tailscale", Some(&root)) && service_missing("sync", Some(&root)));
        std::fs::write(root.join("usr/bin/brick-syncthing"), "#!/bin/sh\n").unwrap();
        assert!(!service_missing("sync", Some(&root)));
        // Every other row is not a card service and never hidden by this rule.
        for key in ["radios", "bluetooth", "updates", "time"] {
            assert!(!service_missing(key, None), "{key}");
        }
        assert_eq!(CARD_SERVICES, &[("remote", "brick-ssh"), ("tailscale", "brick-tailscale"), ("sync", "brick-syncthing")]);
    }

    #[test]
    fn baseos_no_motor_hides_haptics_only_when_probe_found_none() {
        assert!(no_motor("haptics", Some(false)));
        assert!(!no_motor("haptics", Some(true)));
        assert!(!no_motor("haptics", None));
        assert!(!no_motor("radios", Some(false)));
    }

    #[test]
    fn panel_refresh_plans_exact_safe_rates_doubles_30fps_and_skips_wild_out_of_range() {
        // Standard H700 safe band: 48000..=60500 mHz
        assert_eq!(plan_panel_mhz(59.7275, 48_000, 60_500), Some(59_728));
        assert_eq!(plan_panel_mhz(50.0, 48_000, 60_500), Some(50_000));
        assert_eq!(plan_panel_mhz(60.0988, 48_000, 60_500), Some(60_099));
        // Half-rate cores (24..=30.25 fps) double cleanly into the safe band
        assert_eq!(plan_panel_mhz(29.97, 48_000, 60_500), Some(59_940));
        assert_eq!(plan_panel_mhz(25.0, 48_000, 60_500), Some(50_000));
        assert_eq!(plan_panel_mhz(30.25, 48_000, 60_500), Some(60_500));
        assert_eq!(plan_panel_mhz(24.0, 48_000, 60_500), Some(48_000));
        // RG28XX narrower safe ceiling (60137 mHz): rates within +1% clamp strictly to safe_max
        assert_eq!(plan_panel_mhz(60.15, 48_000, 60_137), Some(60_137));
        assert_eq!(plan_panel_mhz(47.8, 48_000, 60_500), Some(48_000));
        // Wildly out-of-range and invalid rates return None (panel stays on stock timing)
        assert_eq!(plan_panel_mhz(75.47, 48_000, 60_500), None);
        assert_eq!(plan_panel_mhz(75.0, 48_000, 60_500), None);
        assert_eq!(plan_panel_mhz(15.0, 48_000, 60_500), None);
        assert_eq!(plan_panel_mhz(0.0, 48_000, 60_500), None);
        assert_eq!(plan_panel_mhz(-60.0, 48_000, 60_500), None);
        assert_eq!(plan_panel_mhz(f64::NAN, 48_000, 60_500), None);
        assert_eq!(plan_panel_mhz(f64::INFINITY, 48_000, 60_500), None);
        assert_eq!(plan_panel_mhz(60.0, 61_000, 60_500), None);
    }

    #[test]
    fn panel_refresh_writes_clamped_mhz_reads_back_real_rate_and_resets_on_drop() {
        let root = TestDir::new("baseos-panel-refresh");
        let panel = root.join("panel");
        let disp_sys = root.join(DISP_SYS_REL);
        std::fs::create_dir_all(&panel).unwrap();
        std::fs::create_dir_all(disp_sys.parent().unwrap()).unwrap();
        std::fs::write(&disp_sys, "screen 0:\nlcd output(640x480)\n").unwrap();
        std::fs::write(panel.join("refresh_mhz"), "59569\n").unwrap();
        std::fs::write(panel.join("safe_min_mhz"), "48000\n").unwrap();
        std::fs::write(panel.join("safe_max_mhz"), "60137\n").unwrap();
        std::fs::write(panel.join("stock_mhz"), "59569\n").unwrap();
        std::fs::write(panel.join("allow_unsafe"), "0\n").unwrap();
        std::fs::write(panel.join("reset"), "").unwrap();

        assert!(PanelRefresh::available_under(&root, &panel));
        {
            let mut pr = PanelRefresh::open_under(root.to_path_buf(), panel.clone()).expect("opens mock panel sysfs");
            // 60.15 fps clamps strictly to safe_max=60137 and never modifies allow_unsafe.
            assert_eq!(pr.match_fps(60.15, true), Some(60_137));
            assert_eq!(std::fs::read_to_string(panel.join("refresh_mhz")).unwrap().trim(), "60137");
            assert_eq!(std::fs::read_to_string(panel.join("allow_unsafe")).unwrap().trim(), "0");

            // Simulate hardware PLL rounding readback (60136) and verify ±2 mHz hysteresis skips redundant write.
            std::fs::write(panel.join("refresh_mhz"), "60136\n").unwrap();
            assert_eq!(pr.read_live_mhz(), Some(60_136));
            assert_eq!(pr.match_fps(60.15, false), Some(60_136));
            assert_eq!(std::fs::read_to_string(panel.join("refresh_mhz")).unwrap().trim(), "60136");

            // Dynamic FPS change within 500 ms debounce is deferred, not dropped.
            assert_eq!(pr.match_fps(50.0, false), Some(60_136));
            assert!(pr.has_pending(), "debounced FPS change stays pending for flush_pending");
            assert_eq!(std::fs::read_to_string(panel.join("refresh_mhz")).unwrap().trim(), "60136");

            // Forced apply (e.g. wake) writes immediately and clears pending.
            assert_eq!(pr.match_fps(59.7275, true), Some(59_728));
            assert!(!pr.has_pending());
            assert_eq!(std::fs::read_to_string(panel.join("refresh_mhz")).unwrap().trim(), "59728");

            // Switching to an out-of-range core (75.47 Hz) resets panel to stock.
            assert_eq!(pr.match_fps(75.47, false), Some(59_728));
            assert_eq!(std::fs::read_to_string(panel.join("reset")).unwrap().trim(), "1");

            // Re-apply a matched rate so Drop exercises automatic reset.
            std::fs::write(panel.join("reset"), "").unwrap();
            assert_eq!(pr.match_fps(50.0, true), Some(50_000));
            assert_eq!(std::fs::read_to_string(panel.join("refresh_mhz")).unwrap().trim(), "50000");
        }
        assert_eq!(std::fs::read_to_string(panel.join("reset")).unwrap().trim(), "1", "Drop must reset panel to stock");
        assert_eq!(std::fs::read_to_string(panel.join("allow_unsafe")).unwrap().trim(), "0");
    }

    #[test]
    fn panel_refresh_never_writes_on_hdmi_or_ebusy_and_reapplies_after_wake() {
        let root = TestDir::new("baseos-panel-hdmi");
        let panel = root.join("panel");
        let disp_sys = root.join(DISP_SYS_REL);
        std::fs::create_dir_all(&panel).unwrap();
        std::fs::create_dir_all(disp_sys.parent().unwrap()).unwrap();
        std::fs::write(panel.join("refresh_mhz"), "59569\n").unwrap();
        std::fs::write(panel.join("safe_min_mhz"), "48000\n").unwrap();
        std::fs::write(panel.join("safe_max_mhz"), "60500\n").unwrap();
        std::fs::write(panel.join("reset"), "").unwrap();
        std::fs::write(&disp_sys, "screen 0:\nhdmi output(1920x1080)\n").unwrap();

        assert!(!PanelRefresh::available_under(&root, &panel), "HDMI active must skip panel refresh");
        let mut pr = PanelRefresh::open_under(root.to_path_buf(), panel.clone()).unwrap();
        assert_eq!(pr.match_fps(50.0, true), None);
        assert_eq!(pr.read_live_mhz(), None, "read_live_mhz must also respect active HDMI");
        assert_eq!(std::fs::read_to_string(panel.join("refresh_mhz")).unwrap().trim(), "59569");
        assert!(!pr.reset());
        assert_eq!(std::fs::read_to_string(panel.join("reset")).unwrap(), "");

        // Switch back to LCD and simulate write error (unwritable node, even under uid 0 in containers):
        // must not panic and must leave applied_mhz unset.
        std::fs::write(&disp_sys, "screen 0:\nlcd output(640x480)\n").unwrap();
        std::fs::remove_file(panel.join("refresh_mhz")).unwrap();
        std::fs::create_dir(panel.join("refresh_mhz")).unwrap();
        assert_eq!(pr.match_fps(50.0, true), None);
        std::fs::remove_dir(panel.join("refresh_mhz")).unwrap();
        std::fs::write(panel.join("refresh_mhz"), "59569\n").unwrap();

        // Normal LCD apply -> simulate kernel suspend reset to stock -> Wake hits transient EBUSY:
        // needs_reapply MUST NOT be consumed before write succeeds, and bounded flush_pending retries and applies!
        let t0 = Instant::now();
        assert_eq!(pr.match_fps_with(50.0, true, t0, |p, s| std::fs::write(p, s)), Some(50_000));
        assert_eq!(std::fs::read_to_string(panel.join("refresh_mhz")).unwrap().trim(), "50000");
        std::fs::write(panel.join("refresh_mhz"), "59569\n").unwrap();
        pr.mark_needs_reapply();
        assert!(pr.needs_reapply());
        // First apply after Wake fails with EBUSY: needs_reapply stays true, retry is queued!
        let live_after_ebusy = pr.match_fps_with(50.0, true, t0 + Duration::from_secs(1), |_, _| {
            Err(std::io::Error::from_raw_os_error(libc::EBUSY))
        });
        assert_eq!(live_after_ebusy, Some(59_569));
        assert!(pr.needs_reapply(), "transient EBUSY must NOT consume needs_reapply");
        assert!(pr.has_pending(), "transient EBUSY must queue bounded retry");
        // Before retry cooldown: flush_pending does not spin.
        assert_eq!(pr.flush_pending_at(t0 + Duration::from_secs(1) + Duration::from_millis(50), |p, s| std::fs::write(p, s)), None);
        // After retry cooldown: flush_pending succeeds, writes 50000, clears needs_reapply and pending!
        assert_eq!(
            pr.flush_pending_at(t0 + Duration::from_secs(1) + PANEL_RETRY_DELAY, |p, s| std::fs::write(p, s)),
            Some(50_000)
        );
        assert!(!pr.needs_reapply(), "needs_reapply clears only after successful write");
        assert!(!pr.has_pending());
        assert_eq!(std::fs::read_to_string(panel.join("refresh_mhz")).unwrap().trim(), "50000");

        // Persistent EBUSY must stop retrying after PANEL_MAX_RETRIES (bounded).
        std::fs::write(panel.join("refresh_mhz"), "59569\n").unwrap();
        let mut now = t0 + Duration::from_secs(5);
        pr.mark_needs_reapply();
        let _ = pr.match_fps_with(50.0, true, now, |_, _| Err(std::io::Error::from_raw_os_error(libc::EBUSY)));
        let mut retries = 0;
        for _ in 0..20 {
            now += PANEL_RETRY_DELAY;
            if pr.has_pending() {
                retries += 1;
                let _ = pr.flush_pending_at(now, |_, _| Err(std::io::Error::from_raw_os_error(libc::EBUSY)));
            }
        }
        assert_eq!(retries, PANEL_MAX_RETRIES, "EBUSY retries must be strictly bounded");
        assert!(!pr.has_pending() && !pr.needs_reapply());

        // Failed reset (e.g. while disp0 momentarily has neither lcd nor hdmi output) must retain applied_mhz!
        std::fs::write(&disp_sys, "screen 0:\n").unwrap();
        assert!(!pr.reset(), "missing lcd output must refuse panel reset");
        assert_eq!(pr.applied_mhz, Some(50_000), "failed reset must keep applied_mhz for retry/Drop");
        std::fs::write(&disp_sys, "screen 0:\nlcd output(640x480)\n").unwrap();

        // Manual allow_unsafe == 1: suspend matching (do NOT overwrite refresh_mhz or write reset), return live Hz.
        std::fs::write(panel.join("allow_unsafe"), "1\n").unwrap();
        std::fs::write(panel.join("refresh_mhz"), "64000\n").unwrap();
        std::fs::write(panel.join("reset"), "").unwrap();
        assert_eq!(pr.match_fps(50.0, true), Some(64_000), "allow_unsafe=1 returns live rate for pacer");
        assert_eq!(std::fs::read_to_string(panel.join("refresh_mhz")).unwrap().trim(), "64000", "allow_unsafe=1 must not be overwritten");
        assert!(!pr.reset(), "allow_unsafe=1 must not be reset automatically");
        assert_eq!(std::fs::read_to_string(panel.join("reset")).unwrap(), "");
        std::fs::write(panel.join("allow_unsafe"), "0\n").unwrap();
        assert!(pr.reset());
        assert_eq!(std::fs::read_to_string(panel.join("reset")).unwrap().trim(), "1");
    }

    #[test]
    fn panel_refresh_conservative_on_unreadable_status_retries_read_errors_and_disarms_on_fast_switch_handover() {
        let root = TestDir::new("baseos-panel-hardening");
        let panel = root.join("panel");
        let disp_sys = root.join(DISP_SYS_REL);
        std::fs::create_dir_all(&panel).unwrap();
        std::fs::write(panel.join("refresh_mhz"), "59569\n").unwrap();
        std::fs::write(panel.join("safe_min_mhz"), "48000\n").unwrap();
        std::fs::write(panel.join("safe_max_mhz"), "60500\n").unwrap();
        std::fs::write(panel.join("reset"), "").unwrap();

        // 1. Missing / unreadable `disp/attr/sys` MUST be treated conservatively (never assume LCD ownership or reset!).
        assert!(!lcd_owns_panel_under(&root), "missing disp/attr/sys must not count as LCD ownership");
        assert!(!PanelRefresh::available_under(&root, &panel));
        assert!(!reset_panel_refresh_under(&root, &panel));
        assert_eq!(std::fs::read_to_string(panel.join("reset")).unwrap(), "");
        let mut pr = PanelRefresh::open_under(root.to_path_buf(), panel.clone()).unwrap();
        let t0 = Instant::now();
        assert_eq!(pr.match_fps_with(50.0, true, t0, |p, s| std::fs::write(p, s)), None);
        assert_eq!(std::fs::read_to_string(panel.join("refresh_mhz")).unwrap().trim(), "59569");
        assert!(pr.has_pending(), "unreadable disp status queues bounded retry for latest FPS");
        // Newer AV event while display status is still unreadable replaces older request cleanly.
        assert_eq!(pr.match_fps_with(59.7275, true, t0 + PANEL_RETRY_DELAY, |p, s| std::fs::write(p, s)), None);

        // Once disp/attr/sys confirms LCD output, flush_pending applies the latest FPS (59.7275 -> 59728).
        std::fs::create_dir_all(disp_sys.parent().unwrap()).unwrap();
        std::fs::write(&disp_sys, "screen 0:\nlcd output(640x480)\n").unwrap();
        assert_eq!(
            pr.flush_pending_at(t0 + PANEL_RETRY_DELAY * 2, |p, s| std::fs::write(p, s)),
            Some(59_728)
        );
        assert_eq!(std::fs::read_to_string(panel.join("refresh_mhz")).unwrap().trim(), "59728");

        // 2. Safe-bounds read error (`safe_min_mhz` transiently empty) retains pending retry instead of dropping!
        let t1 = t0 + Duration::from_secs(2);
        std::fs::write(panel.join("safe_min_mhz"), "").unwrap();
        pr.mark_needs_reapply();
        let _ = pr.match_fps_with(50.0, true, t1, |p, s| std::fs::write(p, s));
        assert!(pr.has_pending(), "bounds read error must retain pending retry");
        assert!(pr.needs_reapply(), "bounds read error must keep needs_reapply");
        std::fs::write(panel.join("safe_min_mhz"), "48000\n").unwrap();
        assert_eq!(
            pr.flush_pending_at(t1 + PANEL_RETRY_DELAY, |p, s| std::fs::write(p, s)),
            Some(50_000)
        );
        assert!(!pr.has_pending() && !pr.needs_reapply());

        // 3. Missing / invalid readback after write Ok(()) retains pending retry instead of silently accepting target!
        let t2 = t1 + Duration::from_secs(2);
        pr.mark_needs_reapply();
        let res_no_readback = pr.match_fps_with(59.7275, true, t2, |p, _| {
            // Simulate kernel accepting write while readback node returns corrupt/empty data.
            std::fs::write(p, "bad\n")
        });
        assert_eq!(res_no_readback, None, "missing readback must not falsely claim target succeeded");
        assert!(pr.has_pending(), "missing readback must keep pending retry");
        assert!(pr.needs_reapply(), "missing readback must keep needs_reapply");
        assert_eq!(
            pr.flush_pending_at(t2 + PANEL_RETRY_DELAY, |p, s| std::fs::write(p, s)),
            Some(59_728)
        );
        assert!(!pr.has_pending() && !pr.needs_reapply());
        assert!(pr.reset());
    }

    #[test]
    fn panel_refresh_fast_switch_handover_disarms_after_reset_failure_so_delayed_drop_preserves_successor() {
        let root = TestDir::new("baseos-panel-fast-switch");
        let panel = root.join("panel");
        let disp_sys = root.join(DISP_SYS_REL);
        std::fs::create_dir_all(&panel).unwrap();
        std::fs::create_dir_all(disp_sys.parent().unwrap()).unwrap();
        std::fs::write(&disp_sys, "screen 0:\nlcd output(640x480)\n").unwrap();
        std::fs::write(panel.join("refresh_mhz"), "59569\n").unwrap();
        std::fs::write(panel.join("safe_min_mhz"), "48000\n").unwrap();
        std::fs::write(panel.join("safe_max_mhz"), "60500\n").unwrap();
        std::fs::write(panel.join("reset"), "").unwrap();

        // fast_switch handover: one-time reset failure + delayed Drop of outgoing core MUST NEVER
        // clobber the successor core's live refresh rate!
        let mut outgoing = PanelRefresh::open_under(root.to_path_buf(), panel.clone()).unwrap();
        assert_eq!(outgoing.match_fps(50.0, true), Some(50_000));
        assert_eq!(std::fs::read_to_string(panel.join("refresh_mhz")).unwrap().trim(), "50000");
        std::fs::write(panel.join("reset"), "").unwrap();

        // Outgoing core attempts handover reset, hitting a one-time EBUSY write error:
        // handover_reset MUST still disarm outgoing so its delayed Drop is a guaranteed no-op!
        assert!(
            !outgoing.handover_reset_with(|_, _| Err(std::io::Error::from_raw_os_error(libc::EBUSY))),
            "one-time EBUSY reset reports false"
        );
        assert_eq!(outgoing.applied_mhz, None, "handover_reset must permanently disarm outgoing handle");

        // Successor core starts immediately after handover and applies 59.728 Hz (59728 mHz).
        let mut successor = PanelRefresh::open_under(root.to_path_buf(), panel.clone()).unwrap();
        assert_eq!(successor.match_fps(59.7275, true), Some(59_728));
        assert_eq!(std::fs::read_to_string(panel.join("refresh_mhz")).unwrap().trim(), "59728");
        std::fs::write(panel.join("reset"), "").unwrap();

        // Outgoing core's delayed Drop runs now while successor is live on LCD:
        // MUST NOT write `reset` or disturb successor's 59728 mHz!
        drop(outgoing);
        assert_eq!(
            std::fs::read_to_string(panel.join("reset")).unwrap(),
            "",
            "delayed Drop of handed-over predecessor must NEVER write panel reset over live successor"
        );
        assert_eq!(
            std::fs::read_to_string(panel.join("refresh_mhz")).unwrap().trim(),
            "59728",
            "successor live panel refresh rate must stay intact"
        );
        // Normal teardown of successor still resets panel cleanly.
        drop(successor);
        assert_eq!(std::fs::read_to_string(panel.join("reset")).unwrap().trim(), "1");
    }

    #[test]
    fn panel_refresh_open_recovers_from_transiently_unreadable_disp_status_via_flush_pending() {
        const CHILD: &str = "POCKETUI_TEST_PANEL_OPEN_RETRY";
        if let Some(panel_env) = std::env::var_os(CHILD) {
            let panel = PathBuf::from(panel_env);
            // Host root `/` has no sunxi `/sys/class/disp/disp/attr/sys` (unreadable display status),
            // yet `refresh_mhz` exists: `PanelRefresh::open()` MUST NOT permanently return `None`!
            let pr = PanelRefresh::open()
                .expect("PanelRefresh::open() must stay retryable when disp/attr/sys is unreadable");
            assert!(pr.needs_reapply(), "unconfirmed display status at open must arm retryable needs_reapply");
            drop(pr);

            // Opt-out (`POCKET_BASEOS_REFRESH=0`) and missing `refresh_mhz` must still return `None`.
            std::fs::remove_file(panel.join("refresh_mhz")).unwrap();
            assert!(PanelRefresh::open().is_none(), "missing refresh_mhz must return None");
            return;
        }

        // 1. Subprocess check exercising the real `PanelRefresh::open()` entry point.
        let open_dir = TestDir::new("baseos-panel-open-retry-env");
        let open_panel = open_dir.join("panel");
        std::fs::create_dir_all(&open_panel).unwrap();
        std::fs::write(open_panel.join("refresh_mhz"), "59569\n").unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "baseos::tests::panel_refresh_open_recovers_from_transiently_unreadable_disp_status_via_flush_pending",
                "--exact",
            ])
            .env(CHILD, &open_panel)
            .env("POCKETUI_HOST", "baseos")
            .env("POCKETUI_BASEOS_PANEL", &open_panel)
            .env_remove("POCKET_BASEOS_REFRESH")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.contains("1 passed"),
            "{stdout}{}",
            String::from_utf8_lossy(&out.stderr)
        );

        // 2. End-to-end open_under -> unreadable disp/attr/sys -> readable `lcd output` -> real `flush_pending()` applies target mHz.
        let root = TestDir::new("baseos-panel-open-under-retry");
        let panel = root.join("panel");
        let disp_sys = root.join(DISP_SYS_REL);
        std::fs::create_dir_all(&panel).unwrap();
        // Only `refresh_mhz` present initially; `disp/attr/sys` missing/unreadable and bounds not ready yet.
        std::fs::write(panel.join("refresh_mhz"), "59569\n").unwrap();

        let mut pr = PanelRefresh::open_under(root.to_path_buf(), panel.clone())
            .expect("open_under must open retryable when refresh_mhz exists and disp/attr/sys is unreadable");
        assert!(pr.needs_reapply(), "open_under with unreadable disp status must start in retryable state");
        assert_eq!(pr.match_fps(59.7275, false), None);
        assert!(pr.has_pending(), "failed initial match_fps must queue bounded retry");
        assert_eq!(std::fs::read_to_string(panel.join("refresh_mhz")).unwrap().trim(), "59569");

        // Display status & bounds become readable as `lcd output`; real `flush_pending()` applies 59728 mHz.
        std::fs::create_dir_all(disp_sys.parent().unwrap()).unwrap();
        std::fs::write(&disp_sys, "screen 0:\nlcd output(640x480)\n").unwrap();
        std::fs::write(panel.join("safe_min_mhz"), "48000\n").unwrap();
        std::fs::write(panel.join("safe_max_mhz"), "60500\n").unwrap();
        std::fs::write(panel.join("reset"), "").unwrap();

        std::thread::sleep(PANEL_RETRY_DELAY + Duration::from_millis(20));
        assert_eq!(pr.flush_pending(), Some(59_728), "flush_pending() must apply target mHz once lcd output is readable");
        assert!(!pr.has_pending() && !pr.needs_reapply());
        assert_eq!(std::fs::read_to_string(panel.join("refresh_mhz")).unwrap().trim(), "59728");

        drop(pr);
        assert_eq!(std::fs::read_to_string(panel.join("reset")).unwrap().trim(), "1");
    }

    #[test]
    fn usb_audio_card_detects_usb_playback_ignores_builtin_and_capture_only() {
        let dir = TestDir::new("baseos-usb-detect");
        let sys = dir.join("sys/class/sound");
        let proc = dir.join("proc/asound");
        // Built-in cards (must always be ignored even with playback nodes)
        for (n, id) in [(0, "audiocodec"), (2, "ahubhdmi")] {
            let c = sys.join(format!("card{n}"));
            std::fs::create_dir_all(&c).unwrap();
            std::fs::write(c.join("id"), format!("{id}\n")).unwrap();
            std::fs::write(c.join(format!("pcmC{n}D0p")), "").unwrap();
        }
        // card1: USB microphone (capture-only pcmC1D0c, no playback node -> must be ignored)
        let mic = sys.join("card1");
        std::fs::create_dir_all(&mic).unwrap();
        std::fs::create_dir_all(proc.join("card1")).unwrap();
        std::fs::write(mic.join("id"), "USBMic\n").unwrap();
        std::fs::write(proc.join("card1/usbid"), "1234:0001\n").unwrap();
        std::fs::write(mic.join("pcmC1D0c"), "").unwrap();

        // card4: USB MIDI controller (no pcm playback node -> must be ignored)
        let midi = sys.join("card4");
        std::fs::create_dir_all(&midi).unwrap();
        std::fs::create_dir_all(proc.join("card4")).unwrap();
        std::fs::write(midi.join("id"), "USBMidi\n").unwrap();
        std::fs::write(proc.join("card4/usbid"), "1234:0002\n").unwrap();
        assert_eq!(usb_audio_card_under(&sys, &proc), None, "built-in, mic-only, and MIDI-only cards must be ignored");

        // card3: USB-C DAC with playback nodes D1p and D0p -> picks card 3, lowest device 0
        let dac = sys.join("card3");
        std::fs::create_dir_all(&dac).unwrap();
        std::fs::create_dir_all(proc.join("card3")).unwrap();
        std::fs::write(dac.join("id"), "USB-DAC\n").unwrap();
        std::fs::write(proc.join("card3/usbid"), "0bda:4b11\n").unwrap();
        std::fs::write(dac.join("pcmC3D1p"), "").unwrap();
        std::fs::write(dac.join("pcmC3D0p"), "").unwrap();
        assert_eq!(
            usb_audio_card_under(&sys, &proc),
            Some(UsbAudioCard {
                card: 3,
                device: 0,
                id: "USB-DAC".into(),
                conn_key: "3|0|USB-DAC|0bda:4b11|".into(),
            })
        );

        // Priority: Bluetooth > HDMI > USB-C audio > Codec
        let run = dir.join("run");
        std::fs::create_dir_all(&run).unwrap();
        assert_eq!(active_audio_target_in(&run, &sys, &proc), BaseosAudioTarget::Usb { card: 3, device: 0 });
        assert_eq!(active_audio_target_in(&run, &sys, &proc).route_key(), "usb:3:0");

        // Corrupt bt-audio marker must be rejected uniformly and never shadow USB/HDMI/Codec.
        std::fs::write(run.join("bt-audio"), "not-a-mac\" } pcm.evil\n").unwrap();
        assert_eq!(active_audio_target_in(&run, &sys, &proc), BaseosAudioTarget::Usb { card: 3, device: 0 });
        std::fs::remove_file(run.join("bt-audio")).unwrap();

        std::fs::write(run.join("audio-route"), "ahubhdmi\n").unwrap();
        assert_eq!(active_audio_target_in(&run, &sys, &proc), BaseosAudioTarget::Hdmi);
        assert_eq!(active_audio_target_in(&run, &sys, &proc).route_key(), "hdmi");

        std::fs::write(run.join("bt-audio"), "AA:BB:CC:DD:EE:FF\n").unwrap();
        assert_eq!(active_audio_target_in(&run, &sys, &proc), BaseosAudioTarget::Bluetooth("AA:BB:CC:DD:EE:FF".into()));
        assert_eq!(active_audio_target_in(&run, &sys, &proc).route_key(), "bt:AA:BB:CC:DD:EE:FF");

        std::fs::remove_file(run.join("bt-audio")).unwrap();
        std::fs::write(run.join("audio-route"), "audiocodec\n").unwrap();
        std::fs::remove_dir_all(&dac).unwrap();
        assert_eq!(active_audio_target_in(&run, &sys, &proc), BaseosAudioTarget::Codec);
        assert_eq!(active_audio_target_in(&run, &sys, &proc).route_key(), "codec");
    }
}
