//! The lights around the analog sticks (Retroid Pocket Mini V2, SM8250): Settings > LEDs.
//!
//! What the hardware is: eight RGB LEDs, four per stick, as multicolour LED class devices
//! `/sys/devices/platform/multi-ledl{1..4}/leds/rgb:l{n}` and `multi-ledr{1..4}/leds/rgb:r{n}`. Each has `brightness`
//! (0..255) and `multi_intensity` in the order **blue green red** (ROCKNIX's scripts swap it, so a caller of
//! `analog_sticks_ledcontrol` gives red, green, blue).
//!
//! What ROCKNIX does with them (20261001, `quirks/platforms/SM8250`):
//!
//! | what | where |
//! |---|---|
//! | `/usr/bin/ledcontrol off\|rgb\|battery` | zeroes the LEDs, applies `analogsticks.led`, or starts `batteryledstatus.service`; stores the mode as `led.color` in system.cfg |
//! | `/usr/bin/analog_sticks_ledcontrol B R G B R G B` | brightness, right stick RGB, left stick RGB |
//! | `analogsticks.led` | those seven numbers, what EmulationStation's "Analog sticks LED colour" saves |
//! | `500-enable-led` (boot) | `ledcontrol $led.color`, and **`battery` when nothing is stored**: full brightness green, which is why a fresh install glows |
//! | `031-analog_leds` (boot) | `analog_sticks_ledcontrol $analogsticks.led` |
//! | `sleep.d/pre,post/001-led` | off before suspend, `ledcontrol $sleep.led.color` after |
//!
//! **H700** (RG40XX H and V, RG CubeXX; `quirks/platforms/H700`) is different: there `ledcontrol` drives only the
//! power and status lights (green/red/off/default, `led.color`), and the stick lights sit behind a small controller
//! on a serial line that only `analog_sticks_ledcontrol` writes (seven numbers as above; the RG40XX V has one ring
//! and uses the left colour). The boot applies `analogsticks.led` (`030-analog_leds`), and a model with the lights
//! says so in `/storage/.config/profile.d/010-analog_sticks_led_control` (`DEVICE_ANALOG_STICKS_LED_CONTROL="true"`).
//! No battery colours. So on H700 a choice is the setting plus `analog_sticks_ledcontrol` right away, and
//! `ledcontrol` is never called (`Kind::H700`; until 0.9.1 `ledcontrol rgb|off` changed nothing on the sticks and
//! `off` put out the power light, see `restore_power_light_once`).
//!
//! So pocket-ui talks to the same two scripts and the same two system.cfg keys: what the player picks here is what
//! the next boot applies, and EmulationStation (if it is ever opened) shows the same state. pocket-ui keeps its own
//! copy of the choice in `<data>/leds.json`; the file existing means "configured", and without it the first start
//! switches the lights off once (`default_off_if_unset`), like `system_ctl::cap_gpu_if_unset` does for the GPU.
//!
//! The Anbernic RG Vita Pro (ROCKNIX's RK3576 image, `quirks/devices/Anbernic RG Vita Pro`, `Kind::Rk3576`) has the
//! SM8250's two scripts and keys for its two RGB stick rings, which the joypad's microcontroller drives
//! (`/sys/class/leds/*::joystick-left` and `*::joystick-right`, `multi_intensity` in red green blue): `ledcontrol rgb` and
//! `off` work as there, and its boot turns the rings on in red when nothing is stored. Its `ledcontrol` has no `battery`
//! mode (the board's own status LED shows charging), so the page offers Off and Colour there.
//!
//! The scripts are the seam: `Leds` runs them below a root (`/`, or a fake tree in the tests).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;

use crate::fsutil;

/// The saved choice.
const FILE: &str = "leds.json";

const LEDCONTROL: &str = "usr/bin/ledcontrol";
const STICKS: &str = "usr/bin/analog_sticks_ledcontrol";
const SYSTEMCTL: &str = "usr/bin/systemctl";
/// First LED of the left stick; there when the board has the lights.
const SYSFS_PROBE: &str = "sys/devices/platform/multi-ledl1/leds/rgb:l1/multi_intensity";
/// The service that keeps the LEDs on the battery colour while `led.color` is `battery`.
const BATTERY_UNIT: &str = "batteryledstatus.service";
/// ROCKNIX's platform line (`HW_DEVICE="H700"`).
const OS_RELEASE: &str = "etc/os-release";
/// Written at boot by ROCKNIX's device quirk on the H700 models with stick lights.
const H700_STICKS_FLAG: &str = "storage/.config/profile.d/010-analog_sticks_led_control";
/// The LED class folder, where the RG Vita Pro's left ring is `<name>::joystick-left`.
const LED_CLASS: &str = "sys/class/leds";
const RING_SUFFIX: &str = "::joystick-left";
/// The seven numbers for dark sticks (brightness 0, both colours black).
const DARK: [&str; 7] = ["0"; 7];
/// In pocket-ui's data folder once `restore_power_light_once` has had its turn.
const POWER_LIGHT_DONE: &str = "leds-power-light.done";

/// How ROCKNIX or BaseOS drives the lights on this image.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// `ledcontrol off|rgb|battery` drives the stick lights (SM8250 and the like; the Brick has its own path).
    Scripts,
    /// The H700 image: `ledcontrol` is the power light's; the stick lights (`sticks`: this model has them) only through
    /// `analog_sticks_ledcontrol`.
    H700 { sticks: bool },
    /// The RK3576 image (the RG Vita Pro): `ledcontrol rgb|off` drives the stick rings as on `Scripts`, but it has no
    /// battery colours.
    Rk3576,
    /// BaseOS on Anbernic H700: UART5 serial MCU (`/dev/ttyS5` + `mcu_pwr`) on RG40XX H/V and RG CubeXX.
    #[cfg(feature = "brick")]
    BaseOs { sticks: bool },
}

impl Kind {
    /// What the image below `root` is.
    pub fn detect(root: &Path) -> Kind {
        #[cfg(feature = "brick")]
        if root == Path::new("/") && crate::baseos::host() {
            return Kind::BaseOs { sticks: crate::baseos::has_stick_leds() };
        }
        let os = std::fs::read_to_string(root.join(OS_RELEASE)).unwrap_or_default();
        let device = |name: &str| os.lines().any(|l| l.starts_with("HW_DEVICE=") && l.contains(name));
        if device("RK3576") {
            return Kind::Rk3576;
        }
        if !device("H700") {
            return Kind::Scripts;
        }
        let sticks = std::fs::read_to_string(root.join(H700_STICKS_FLAG))
            .is_ok_and(|s| s.lines().any(|l| l.trim() == r#"DEVICE_ANALOG_STICKS_LED_CONTROL="true""#));
        Kind::H700 { sticks }
    }

    /// The modes the page offers: the H700 has no battery colours for its sticks.
    pub fn modes(self) -> &'static [Mode] {
        match self {
            Kind::Scripts => &Mode::ALL,
            Kind::H700 { .. } | Kind::Rk3576 => &[Mode::Off, Mode::Colour],
            #[cfg(feature = "brick")]
            Kind::BaseOs { .. } => &[Mode::Off, Mode::Colour],
        }
    }
}

/// `Kind::detect` of the running system, read once.
static SYSTEM_KIND: std::sync::OnceLock<Kind> = std::sync::OnceLock::new();

/// A field that falls back to its default when its value doesn't fit (a colour a later version added), instead of
/// failing the whole file and losing the other choices.
fn lenient<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    let v = <serde_json::Value as serde::Deserialize>::deserialize(d)?;
    Ok(serde_json::from_value(v).unwrap_or_default())
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Dark. The default.
    #[default]
    Off,
    /// One colour on all lights (`ledcontrol rgb`).
    Colour,
    /// ROCKNIX's battery colours (`ledcontrol battery`): green, orange, red.
    Battery,
    /// TrimUI Brick per-LED customisation (`Custom LEDs` sub-page); treated as Colour on other boards.
    Custom,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Off, Mode::Colour, Mode::Battery];
    #[cfg(feature = "brick")]
    pub const BRICK_ALL: [Mode; 4] = [Mode::Off, Mode::Colour, Mode::Battery, Mode::Custom];

    pub fn label(self) -> &'static str {
        match self {
            Mode::Off => "Off",
            Mode::Colour => "Colour",
            Mode::Battery => "Battery",
            Mode::Custom => "Custom",
        }
    }

    pub fn blurb(self) -> &'static str {
        #[cfg(feature = "brick")]
        if crate::device::brick() {
            return match self {
                Mode::Off => "The Brick's lights stay dark.",
                Mode::Colour => "The grips, the middle and the F keys glow in the colour you pick.",
                Mode::Battery => "Dark while all is well. Orange breathing while it charges, green when it is full, red breathing when it runs low.",
                Mode::Custom => "Set each light's colour, effect and brightness on its own under Custom LEDs.",
            };
        }
        match self {
            Mode::Off => "The lights around the sticks stay dark.",
            Mode::Colour | Mode::Custom => "Both sticks glow in the colour you pick.",
            Mode::Battery => "Green when charged, orange and then red as it runs low. Always at full brightness.",
        }
    }
}

/// What the lights do while Desk charge mode is active (ignored when `Mode::Off`).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeskLight {
    /// Warm slow candlelight glow at bedtime brightness.
    #[default]
    Candlelight,
    /// Keep the current LED colour or effect unchanged.
    Keep,
    /// Turn the lights off while Desk charge mode is active.
    Off,
}

impl DeskLight {
    pub const ALL: [DeskLight; 3] = [DeskLight::Candlelight, DeskLight::Keep, DeskLight::Off];

    pub fn label(self) -> &'static str {
        match self {
            DeskLight::Candlelight => "Candlelight",
            DeskLight::Keep => "Keep as is",
            DeskLight::Off => "Off",
        }
    }

    pub fn blurb(self) -> &'static str {
        #[cfg(feature = "brick")]
        if crate::device::brick() {
            return match self {
                DeskLight::Candlelight => "Warm slow candlelight glow while Desk charge mode is on; turns off at once with the FN switch.",
                DeskLight::Keep => "Keeps your chosen light while Desk charge mode is on; turns off at once with the FN switch.",
                DeskLight::Off => "Turns the lights off while Desk charge mode is on, and restores them when you wake the shelf.",
            };
        }
        match self {
            DeskLight::Candlelight => "Warm slow candlelight glow while Desk charge mode is on.",
            DeskLight::Keep => "Keeps your chosen stick light while Desk charge mode is on.",
            DeskLight::Off => "Turns the stick lights off while Desk charge mode is on, and restores them when you wake the shelf.",
        }
    }
}

/// The colours on offer: calm ones, and the game's own.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Hue {
    #[default]
    Blue,
    Warm,
    Teal,
    Green,
    Violet,
    Rose,
    /// Follows the selected game's cover on the shelf and while playing, or the console colour when there is no cover.
    Game,
}

impl Hue {
    pub const ALL: [Hue; 7] = [Hue::Blue, Hue::Warm, Hue::Teal, Hue::Green, Hue::Violet, Hue::Rose, Hue::Game];

    pub fn label(self) -> &'static str {
        match self {
            Hue::Blue => "Blue",
            Hue::Warm => "Warm",
            Hue::Teal => "Teal",
            Hue::Green => "Green",
            Hue::Violet => "Violet",
            Hue::Rose => "Rose",
            Hue::Game => "Cover & console",
        }
    }

    /// Red, green, blue as the LEDs show them (their reds are strong, so the pinks and the warm white lean on green and blue).
    pub fn rgb(self) -> (u8, u8, u8) {
        match self {
            Hue::Blue => (30, 90, 255),
            Hue::Warm => (255, 150, 60),
            Hue::Teal => (0, 200, 170),
            Hue::Green => (50, 220, 80),
            Hue::Violet => (140, 70, 255),
            Hue::Rose => (255, 60, 130),
            Hue::Game => Hue::Warm.rgb(),
        }
    }

    pub fn blurb(self) -> &'static str {
        #[cfg(feature = "brick")]
        if crate::device::brick() {
            return match self {
                Hue::Game => "Follows the selected game's cover on the shelf and while playing, or the console colour when there is no cover.",
                _ => "The colour of the Brick's lights.",
            };
        }
        match self {
            Hue::Game => "Follows the selected game's cover on the shelf and while playing, or the console colour when there is no cover.",
            _ => "The colour of both sticks.",
        }
    }
}

/// Normalises a cover or console RGB colour for ambient LED hardware (shared across Brick, H700, SM8250, and RK3576):
/// - Very dark covers (`max < 28`) fall back to a gentle warm amber instead of dead/dull grey.
/// - Pale/greyscale covers (`sat < 0.14`) blend 35% of `console_hint` when present, avoiding harsh clinical white.
/// - Normalises the strongest channel to full scale while gently boosting saturation and softening harsh white.
pub fn calm_ambient(rgb: (u8, u8, u8), console_hint: Option<(u8, u8, u8)>) -> (u8, u8, u8) {
    let hi_raw = rgb.0.max(rgb.1).max(rgb.2);
    if hi_raw < 28 {
        return (210, 155, 95);
    }
    let lo_raw = rgb.0.min(rgb.1).min(rgb.2);
    let sat = (hi_raw - lo_raw) as f32 / hi_raw as f32;
    let (mut r, mut g, mut b) = (rgb.0 as f32, rgb.1 as f32, rgb.2 as f32);
    if sat < 0.14 {
        if let Some((cr, cg, cb)) = console_hint {
            r = r * 0.65 + cr as f32 * 0.35;
            g = g * 0.65 + cg as f32 * 0.35;
            b = b * 0.65 + cb as f32 * 0.35;
        }
    }
    let hi = r.max(g).max(b).max(1.0);
    let k = 255.0 / hi;
    let (nr, ng, nb) = (r * k, g * k, b * k);
    let avg = (nr + ng + nb) / 3.0;
    // Moderate saturation lift (1.15x) counteracts LED white-wash while keeping pastels soft.
    let sat_lift = |v: f32| (avg + (v - avg) * 1.15).clamp(0.0, 255.0);
    let (sr, sg, sb) = (sat_lift(nr), sat_lift(ng), sat_lift(nb));
    // Soften harsh pure white slightly toward warm cozy amber so LEDs never glare.
    let min_ch = sr.min(sg).min(sb);
    if min_ch > 210.0 {
        return (255, 224, 185);
    }
    (sr.round() as u8, sg.round() as u8, sb.round() as u8)
}

/// Brightness steps in percent. The LED's own scale is 0..255.
pub const LEVELS: [u8; 4] = [25, 50, 75, 100];
const DEFAULT_LEVEL: usize = 1;

/// The LED class `brightness` for a step (index into `LEVELS`).
pub fn raw_brightness(level: usize) -> u8 {
    (LEVELS[level.min(LEVELS.len() - 1)] as u32 * 255 / 100) as u8
}

/// Current `leds.json` schema version: v2 separated `Mode::Custom` from `Mode::Colour` on the Brick;
/// v3 adds `desk_light` (`Candlelight` by default, ignored when `mode == Mode::Off`).
pub const VERSION: u8 = 3;
/// Schema version that introduced explicit `Mode::Custom` separation.
const CUSTOM_MODE_VERSION: u8 = 2;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize, serde::Deserialize)]
pub struct Config {
    #[serde(default, deserialize_with = "lenient")]
    pub mode: Mode,
    #[serde(default, deserialize_with = "lenient")]
    pub hue: Hue,
    /// Index into `LEVELS`.
    #[serde(default = "default_level", deserialize_with = "lenient_level")]
    pub level: usize,
    /// What the LEDs do while Desk charge mode is on (ignored when `mode == Mode::Off`).
    #[serde(default, deserialize_with = "lenient")]
    pub desk_light: DeskLight,
    /// Config schema version (`0` for pre-Custom files).
    #[serde(default, deserialize_with = "lenient_version")]
    pub version: u8,
}

fn default_level() -> usize {
    DEFAULT_LEVEL
}

fn lenient_level<'de, D: serde::Deserializer<'de>>(d: D) -> Result<usize, D::Error> {
    let v = <serde_json::Value as serde::Deserialize>::deserialize(d)?;
    Ok(v.as_u64().map_or(DEFAULT_LEVEL, |n| (n as usize).min(LEVELS.len() - 1)))
}

fn lenient_version<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
    let v = <serde_json::Value as serde::Deserialize>::deserialize(d)?;
    Ok(v.as_u64().map_or(0, |n| n.min(u8::MAX as u64) as u8))
}

impl Default for Config {
    fn default() -> Self {
        Config {
            mode: Mode::Off,
            hue: Hue::default(),
            level: DEFAULT_LEVEL,
            desk_light: DeskLight::default(),
            version: VERSION,
        }
    }
}

/// `delta` steps along `all` from `current`, wrapping.
fn cycle<T: Copy + PartialEq>(all: &[T], current: T, delta: i32) -> T {
    let at = all.iter().position(|x| *x == current).unwrap_or(0) as i32;
    all[(at + delta.signum()).rem_euclid(all.len() as i32) as usize]
}

impl Config {
    pub fn load(data_dir: &Path) -> Option<Config> {
        fsutil::read_json_or_backup(&data_dir.join(FILE))
    }

    pub fn save(&self, data_dir: &Path) {
        let mut to_save = *self;
        to_save.version = to_save.version.max(VERSION);
        if let Err(e) = fsutil::write_json(&data_dir.join(FILE), &to_save) {
            eprintln!("leds: can't save {FILE}: {e}");
        }
    }

    /// Normalise a loaded config for the active board:
    /// - On boards without per-LED Custom mode (non-Brick handhelds and Brick Pro), clamp `Mode::Custom` back to
    ///   `Mode::Colour` so Custom never leaks into the UI or skews mode cycling.
    /// - On boards with per-LED Custom mode, migrate legacy (`version < VERSION`) `Colour` configs with custom
    ///   per-LED zones once to `Custom` and bump `version` so a later explicit `Colour` choice survives restarts
    ///   without losing saved per-LED zones.
    /// Returns true when a legacy config was promoted to `Custom` and should be persisted if loaded from disk.
    pub fn normalize_for_board(&mut self, supports_custom: bool, has_custom_zones: bool) -> bool {
        if !supports_custom {
            if self.mode == Mode::Custom {
                self.mode = Mode::Colour;
            }
            self.version = self.version.max(VERSION);
            return false;
        }
        if self.version < CUSTOM_MODE_VERSION {
            self.version = VERSION;
            if self.mode == Mode::Colour && has_custom_zones {
                self.mode = Mode::Custom;
                return true;
            }
        } else {
            self.version = self.version.max(VERSION);
        }
        false
    }

    pub fn step_mode(&mut self, delta: i32) {
        self.step_mode_in(&Mode::ALL, delta);
    }

    /// `step_mode` over the modes this machine offers (`Kind::modes`).
    pub fn step_mode_in(&mut self, modes: &[Mode], delta: i32) {
        let cur = if self.mode == Mode::Custom { Mode::Colour } else { self.mode };
        self.mode = cycle(modes, cur, delta);
    }

    /// A mode this machine doesn't offer (Battery saved on an H700 by 0.8) shows and acts as Off. True when it changed.
    pub fn normalize_for_kind(&mut self, kind: Kind) -> bool {
        let offered = kind.modes().contains(&if self.mode == Mode::Custom { Mode::Colour } else { self.mode });
        if !offered {
            self.mode = Mode::Off;
        }
        !offered
    }

    #[cfg(feature = "brick")]
    pub fn step_brick_mode(&mut self, delta: i32, has_custom: bool) {
        let (modes, cur): (&[Mode], Mode) = if has_custom {
            (&Mode::BRICK_ALL, self.mode)
        } else {
            (&Mode::ALL, if self.mode == Mode::Custom { Mode::Colour } else { self.mode })
        };
        self.mode = cycle(modes, cur, delta);
    }

    pub fn step_hue(&mut self, delta: i32) {
        self.hue = cycle(&Hue::ALL, self.hue, delta);
    }

    /// Brightness stops at the ends: wrapping from full to dim would be a jump into the dark.
    pub fn step_level(&mut self, delta: i32) {
        self.level = (self.level as i32 + delta.signum()).clamp(0, LEVELS.len() as i32 - 1) as usize;
    }

    pub fn step_desk_light(&mut self, delta: i32) {
        self.desk_light = cycle(&DeskLight::ALL, self.desk_light, delta);
    }

    /// The value of the Settings row: "Off", "Battery", "Custom", or the colour.
    pub fn summary(&self) -> &'static str {
        match self.mode {
            Mode::Off => "Off",
            Mode::Battery => "Battery",
            Mode::Colour => self.hue.label(),
            Mode::Custom => "Custom",
        }
    }

    pub fn brightness_label(&self) -> String {
        format!("{}%", LEVELS[self.level.min(LEVELS.len() - 1)])
    }

    /// The seven numbers of `analogsticks.led`: brightness, right RGB, left RGB.
    pub fn sticks_args(&self) -> Vec<String> {
        sticks_args(self.level, self.hue.rgb())
    }
}

fn raw_sticks_args(brightness: u8, (r, g, b): (u8, u8, u8)) -> Vec<String> {
    [brightness, r, g, b, r, g, b].iter().map(|n| n.to_string()).collect()
}

fn sticks_args(level: usize, rgb: (u8, u8, u8)) -> Vec<String> {
    raw_sticks_args(raw_brightness(level), rgb)
}

/// `0xRRGGBB` of a stripe colour.
pub fn unpack(rgb: u32) -> (u8, u8, u8) {
    ((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

/// One thing to do, in order.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Step {
    /// ROCKNIX's `set_setting key value` (system.cfg, written by `system_cfg` under ROCKNIX's lock).
    Setting { key: &'static str, value: String },
    /// A program below the root. `needed` false: a failure doesn't make the whole change count as failed.
    Run { program: &'static str, args: Vec<String>, needed: bool },
    /// The Brick's lights (`brick_hw`): this look now.
    #[cfg(feature = "brick")]
    Look(crate::brick_hw::Look),
    /// The Brick's battery look at this brightness (percent), decided from the battery as it is when the step runs.
    #[cfg(feature = "brick")]
    BrickBattery { percent: u8 },
    /// BaseOS H700 UART5 stick LED rings (`/dev/ttyS5` + `mcu_pwr`): solid colour or off (`brightness == 0`).
    #[cfg(feature = "brick")]
    BaseOsSticks { brightness: u8, right: (u8, u8, u8), left: (u8, u8, u8) },
}

fn run(program: &'static str, args: &[&str]) -> Step {
    Step::Run {
        program,
        args: args.iter().map(|s| s.to_string()).collect(),
        needed: true,
    }
}

/// The battery colours loop would write over a colour or the dark for up to 15 s (ten while it flashes at 10 %):
/// stopped first. ROCKNIX's `ledcontrol battery` starts it again.
fn stop_battery_colours() -> Step {
    Step::Run {
        program: SYSTEMCTL,
        args: vec!["stop".into(), BATTERY_UNIT.into()],
        needed: false,
    }
}

/// What a choice means on the Brick: the driver's files (`brick_hw`), no scripts.
#[cfg(feature = "brick")]
pub fn brick_plan(c: &Config) -> Vec<Step> {
    use crate::brick_hw::{calm, Effect, Look};
    let percent = LEVELS[c.level.min(LEVELS.len() - 1)];
    match c.mode {
        Mode::Off => vec![Step::Look(Look::OFF)],
        Mode::Colour => vec![Step::Look(Look::of(Effect::Static(calm(c.hue.rgb())), percent))],
        Mode::Custom => vec![Step::Look(Look::of(Effect::Static(calm(c.hue.rgb())), percent).with_lights())],
        Mode::Battery => vec![Step::BrickBattery { percent }],
    }
}

/// What a choice means for ROCKNIX's scripts.
pub fn plan(c: &Config) -> Vec<Step> {
    #[cfg(feature = "brick")]
    if crate::device::brick() {
        return brick_plan(c);
    }
    match c.mode {
        Mode::Off => vec![stop_battery_colours(), run(LEDCONTROL, &["off"])],
        // `ledcontrol rgb` reads `analogsticks.led` itself, so the boot applies the same.
        Mode::Colour | Mode::Custom => vec![
            Step::Setting {
                key: "analogsticks.led",
                value: c.sticks_args().join(" "),
            },
            stop_battery_colours(),
            run(LEDCONTROL, &["rgb"]),
        ],
        Mode::Battery => vec![run(LEDCONTROL, &["battery"])],
    }
}

/// What a choice means on this kind of image. The H700: the setting the boot reads, then the stick lights at once; never
/// `ledcontrol`, which is the power light's there. A model without stick lights has nothing to do.
pub fn plan_for(kind: Kind, c: &Config) -> Vec<Step> {
    match kind {
        Kind::Scripts => plan(c),
        // A Battery from elsewhere is Off here: the board's `ledcontrol battery` would do nothing.
        Kind::Rk3576 => plan(&Config { mode: if c.mode == Mode::Battery { Mode::Off } else { c.mode }, ..*c }),
        Kind::H700 { sticks: false } => Vec::new(),
        Kind::H700 { sticks: true } => {
            let args = match c.mode {
                Mode::Colour | Mode::Custom => c.sticks_args(),
                Mode::Off | Mode::Battery => DARK.iter().map(|s| s.to_string()).collect(),
            };
            vec![
                Step::Setting {
                    key: "analogsticks.led",
                    value: args.join(" "),
                },
                Step::Run {
                    program: STICKS,
                    args,
                    needed: true,
                },
            ]
        }
        #[cfg(feature = "brick")]
        Kind::BaseOs { sticks: false } => Vec::new(),
        #[cfg(feature = "brick")]
        Kind::BaseOs { sticks: true } => {
            let (brightness, rgb) = match c.mode {
                Mode::Colour | Mode::Custom => (raw_brightness(c.level), c.hue.rgb()),
                Mode::Off | Mode::Battery => (0, (0, 0, 0)),
            };
            vec![Step::BaseOsSticks { brightness, right: rgb, left: rgb }]
        }
    }
}

/// Ephemeral ambient colour plan (never writes `system.cfg`, never calls `ledcontrol`).
pub fn ambient_plan_for(kind: Kind, level: usize, rgb: (u8, u8, u8), custom: bool) -> Vec<Step> {
    #[cfg(feature = "brick")]
    if crate::device::brick() {
        let percent = LEVELS[level.min(LEVELS.len() - 1)];
        let look = crate::brick_hw::Look::of(crate::brick_hw::Effect::Static(rgb), percent);
        return vec![Step::Look(if custom { look.with_lights() } else { look })];
    }
    let _ = custom;
    match kind {
        Kind::H700 { sticks: false } => Vec::new(),
        Kind::H700 { sticks: true } | Kind::Scripts | Kind::Rk3576 => vec![Step::Run {
            program: STICKS,
            args: sticks_args(level, rgb),
            needed: true,
        }],
        #[cfg(feature = "brick")]
        Kind::BaseOs { sticks: false } => Vec::new(),
        #[cfg(feature = "brick")]
        Kind::BaseOs { sticks: true } => vec![Step::BaseOsSticks {
            brightness: raw_brightness(level),
            right: rgb,
            left: rgb,
        }],
    }
}

/// Ephemeral Desk charge candlelight plan (native kernel `Effect::Breath` on Brick; direct stick step on Linux;
/// never writes `system.cfg`, never calls `ledcontrol`).
pub fn candlelight_plan_for(kind: Kind, step: usize) -> Vec<Step> {
    #[cfg(feature = "brick")]
    if crate::device::brick() {
        let _ = step;
        return vec![Step::Look(crate::brick_hw::candlelight_look())];
    }
    match kind {
        Kind::H700 { sticks: false } => Vec::new(),
        Kind::H700 { sticks: true } | Kind::Scripts | Kind::Rk3576 => {
            let (raw_b, rgb) = crate::led_ambient::candle_step(step);
            vec![Step::Run {
                program: STICKS,
                args: raw_sticks_args(raw_b, rgb),
                needed: true,
            }]
        }
        #[cfg(feature = "brick")]
        Kind::BaseOs { sticks: false } => Vec::new(),
        #[cfg(feature = "brick")]
        Kind::BaseOs { sticks: true } => {
            let (raw_b, rgb) = crate::led_ambient::candle_step(step);
            vec![Step::BaseOsSticks { brightness: raw_b, right: rgb, left: rgb }]
        }
    }
}

/// Ephemeral dark plan without touching `system.cfg` or calling `ledcontrol` (used for Desk charge `Off`).
pub fn dark_plan_for(kind: Kind) -> Vec<Step> {
    #[cfg(feature = "brick")]
    if crate::device::brick() {
        return vec![Step::Look(crate::brick_hw::Look::OFF)];
    }
    match kind {
        Kind::H700 { sticks: false } => Vec::new(),
        Kind::H700 { sticks: true } | Kind::Scripts | Kind::Rk3576 => vec![Step::Run {
            program: STICKS,
            args: DARK.iter().map(|s| s.to_string()).collect(),
            needed: true,
        }],
        #[cfg(feature = "brick")]
        Kind::BaseOs { sticks: false } => Vec::new(),
        #[cfg(feature = "brick")]
        Kind::BaseOs { sticks: true } => vec![Step::BaseOsSticks {
            brightness: 0,
            right: (0, 0, 0),
            left: (0, 0, 0),
        }],
    }
}

/// One colour on both sticks right now (brightness step, red green blue), without touching the stored choice: a
/// game's own colour while it runs (a boot, or waking from sleep, brings the menu colour back).
pub fn lights_plan(level: usize, rgb: (u8, u8, u8)) -> Vec<Step> {
    #[cfg(feature = "brick")]
    if crate::device::brick() {
        let percent = LEVELS[level.min(LEVELS.len() - 1)];
        return vec![Step::Look(crate::brick_hw::Look::of(crate::brick_hw::Effect::Static(crate::brick_hw::calm(rgb)), percent))];
    }
    #[cfg(feature = "brick")]
    if crate::baseos::host() {
        return if crate::baseos::has_stick_leds() {
            vec![Step::BaseOsSticks { brightness: raw_brightness(level), right: rgb, left: rgb }]
        } else {
            Vec::new()
        };
    }
    vec![Step::Run {
        program: STICKS,
        args: sticks_args(level, rgb),
        needed: true,
    }]
}

/// Same as `lights_plan`, applying the Brick's per-LED custom zones (`Mode::Custom`).
#[cfg(feature = "brick")]
pub fn lights_plan_custom(level: usize, rgb: (u8, u8, u8)) -> Vec<Step> {
    if crate::device::brick() {
        let percent = LEVELS[level.min(LEVELS.len() - 1)];
        return vec![Step::Look(crate::brick_hw::Look::of(crate::brick_hw::Effect::Static(crate::brick_hw::calm(rgb)), percent).with_lights())];
    }
    lights_plan(level, rgb)
}

/// The lights, through the scripts below `root`.
pub struct Leds {
    root: PathBuf,
    /// Where the Brick's battery look reads the battery (`battery::dir()` when None).
    #[cfg(feature = "brick")]
    battery: Option<PathBuf>,
}

impl Leds {
    pub fn system() -> Self {
        Self::with_root("/")
    }

    /// Scripts and sysfs below `root` (a fake tree in tests).
    pub fn with_root(root: impl Into<PathBuf>) -> Self {
        Leds {
            root: root.into(),
            #[cfg(feature = "brick")]
            battery: None,
        }
    }

    /// The Brick's battery look reads this battery (a fake in the tests).
    #[cfg(feature = "brick")]
    pub fn with_battery(mut self, dir: impl Into<PathBuf>) -> Self {
        self.battery = Some(dir.into());
        self
    }

    /// How ROCKNIX drives the lights below this root (read once for the real system).
    pub fn kind(&self) -> Kind {
        if self.root == Path::new("/") {
            *SYSTEM_KIND.get_or_init(|| Kind::detect(Path::new("/")))
        } else {
            Kind::detect(&self.root)
        }
    }

    /// ROCKNIX's script is there (any SM8250 image; the lights themselves may still be missing, see `present`).
    pub fn has_scripts(&self) -> bool {
        #[cfg(feature = "brick")]
        if crate::device::brick() {
            return crate::brick_hw::leds_present(&self.root);
        }
        match self.kind() {
            Kind::Scripts | Kind::Rk3576 => self.root.join(LEDCONTROL).exists(),
            // Nothing to run on a model without stick lights: the first start only saves Off.
            Kind::H700 { sticks } => !sticks || self.root.join(STICKS).exists(),
            #[cfg(feature = "brick")]
            Kind::BaseOs { sticks } => !sticks || self.root.join(crate::baseos::LED_TTY_REL).exists(),
        }
    }

    /// The board has the stick lights.
    pub fn present(&self) -> bool {
        #[cfg(feature = "brick")]
        if crate::device::brick() {
            return crate::brick_hw::leds_present(&self.root);
        }
        match self.kind() {
            Kind::Scripts => self.root.join(SYSFS_PROBE).exists(),
            Kind::H700 { sticks } => sticks,
            Kind::Rk3576 => std::fs::read_dir(self.root.join(LED_CLASS))
                .is_ok_and(|d| d.flatten().any(|e| e.file_name().to_string_lossy().ends_with(RING_SUFFIX))),
            #[cfg(feature = "brick")]
            Kind::BaseOs { sticks } => sticks && self.root.join(crate::baseos::LED_TTY_REL).exists(),
        }
    }

    /// Runs the steps in order and stops at the first failing needed one. True when all needed steps worked.
    pub fn run(&self, steps: &[Step]) -> bool {
        for step in steps {
            let (ok, needed) = match step {
                Step::Setting { key, value } => (self.set_setting(key, value), true),
                Step::Run { program, args, needed } => (self.exec(program, args), *needed),
                #[cfg(feature = "brick")]
                Step::Look(look) => (crate::brick_hw::apply_look(&self.root, *look), true),
                #[cfg(feature = "brick")]
                Step::BrickBattery { percent } => {
                    let dir = self.battery.clone().unwrap_or_else(crate::battery::dir);
                    let sample = crate::battery::read(&dir, 0);
                    (crate::brick_hw::apply_look(&self.root, crate::brick_hw::battery_look(sample.as_ref(), *percent)), true)
                }
                #[cfg(feature = "brick")]
                Step::BaseOsSticks { brightness, right, left } => {
                    (crate::baseos::write_stick_leds_under(&self.root, *brightness, *right, *left), true)
                }
            };
            if !ok && needed {
                eprintln!("leds: {step:?} failed");
                return false;
            }
        }
        true
    }

    pub fn apply(&self, c: &Config) -> bool {
        self.run(&plan_for(self.kind(), c))
    }

    fn exec(&self, program: &str, args: &[String]) -> bool {
        Command::new(self.root.join(program))
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    /// ROCKNIX's `set_setting`, done by `system_cfg` on the system.cfg below the root (ROCKNIX's own file and lock
    /// for "/").
    fn set_setting(&self, key: &str, value: &str) -> bool {
        let cfg = self.root.join(crate::system_cfg::PATH.trim_start_matches('/'));
        crate::system_cfg::SystemCfg::at(&cfg).set(key, value).inspect_err(|e| eprintln!("leds: system.cfg: {e}")).is_ok()
    }
}

/// What the first start did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FirstStart {
    /// A choice is saved (by the player, or by an earlier first start): nothing touched.
    Configured,
    /// ROCKNIX's script isn't here (not a ROCKNIX image): nothing touched, tried again next start.
    NoScripts,
    /// The lights were switched off and "Off" saved.
    SwitchedOff,
    /// The script failed: nothing saved, tried again next start.
    Failed,
}

/// ROCKNIX switches the lights on at full brightness when nobody chose (`500-enable-led` falls back to the battery
/// colours). If the player never chose here, they go dark once, through ROCKNIX's script, which also stores `led.color`
/// so the next boot starts dark. A saved choice is never touched.
pub fn default_off_if_unset(leds: &Leds, data_dir: &Path) -> FirstStart {
    if let Some(mut saved) = Config::load(data_dir) {
        // A Battery saved elsewhere (a copied leds.json) on the RG Vita Pro, whose `ledcontrol battery` does nothing: the
        // rings would stay as the boot left them. Switched off through the script and saved as Off, as on a fresh card.
        if !(leds.kind() == Kind::Rk3576 && saved.normalize_for_kind(Kind::Rk3576)) {
            return FirstStart::Configured;
        }
        if !leds.has_scripts() {
            return FirstStart::NoScripts;
        }
        if !leds.apply(&saved) {
            return FirstStart::Failed;
        }
        saved.save(data_dir);
        return FirstStart::SwitchedOff;
    }
    if !leds.has_scripts() {
        return FirstStart::NoScripts;
    }
    let off = Config::default();
    if !leds.apply(&off) {
        return FirstStart::Failed;
    }
    off.save(data_dir);
    FirstStart::SwitchedOff
}

/// What `restore_power_light_once` did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PowerLight {
    /// Not an H700 image: nothing to repair.
    NotH700,
    /// Done on an earlier start.
    AlreadyDone,
    /// Not provably pocket-ui's doing: not our SD card (on a ROCKNIX install EmulationStation can turn the power light off
    /// too), pocket-ui never set the lights here, or `led.color` isn't "off". Marked done.
    NotOurs,
    /// `ledcontrol default` ran: the power light is on again and `led.color` is gone, as ROCKNIX ships it.
    Restored,
    /// system.cfg unreadable, or the script failed or left `led.color=off`: tried again next start.
    Failed,
}

/// `led.color` in the system.cfg below the root (None when the file or the key isn't there); Err when the file is there
/// but can't be read.
fn led_color(leds: &Leds) -> std::io::Result<Option<String>> {
    let text = match std::fs::read_to_string(leds.root.join(crate::system_cfg::PATH.trim_start_matches('/'))) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    Ok(crate::system_cfg::value(&text, "led.color").map(|v| v.trim().to_string()))
}

/// Until 0.9.1 pocket-ui ran `ledcontrol off` on the H700 too (the first start, and every Off): there that script puts
/// out the power light and stores `led.color=off`, so the power light stayed dark on every boot. Once per card: on
/// pocket-ui's own SD card (`update::OS_BRAND_FILE`; EmulationStation isn't there to have chosen it), when pocket-ui had
/// set the lights before (`leds.json` is there, written right after that call) and `led.color` is still "off", ROCKNIX's
/// own `ledcontrol default` turns it back on. Done only when `led.color` is no longer "off" afterwards (the script exits 0 even
/// when its `del_setting` failed). Run before `default_off_if_unset`, which writes `leds.json` on a fresh card.
pub fn restore_power_light_once(leds: &Leds, data_dir: &Path) -> PowerLight {
    if !matches!(leds.kind(), Kind::H700 { .. }) {
        return PowerLight::NotH700;
    }
    let done = data_dir.join(POWER_LIGHT_DONE);
    if done.exists() {
        return PowerLight::AlreadyDone;
    }
    let our_card = leds.root.join(crate::update::OS_BRAND_FILE.trim_start_matches('/')).exists();
    let ours = our_card && data_dir.join(FILE).exists() && match led_color(leds) {
        Ok(color) => color.as_deref() == Some("off"),
        Err(e) => {
            eprintln!("leds: system.cfg: {e}");
            return PowerLight::Failed;
        }
    };
    let result = if !ours {
        PowerLight::NotOurs
    } else if leds.exec(LEDCONTROL, &["default".to_string()]) && led_color(leds).is_ok_and(|c| c.as_deref() != Some("off")) {
        PowerLight::Restored
    } else {
        return PowerLight::Failed;
    };
    if let Err(e) = std::fs::write(&done, "") {
        eprintln!("leds: can't write {POWER_LIGHT_DONE}: {e}");
    }
    result
}

/// On an H700 with stick lights, the saved choice goes to the rings at every start. A card that an older pocket-ui set
/// up has a stale `analogsticks.led` that the boot applies (its Off never reached the rings), and the page would show a
/// choice the rings don't. The steps of the choice in `data_dir` as it is when they are planned; nothing elsewhere or
/// without a saved choice. Run through the worker as `Job::Saved`, so a choice made on the page meanwhile is never undone.
pub fn saved_plan(kind: Kind, data_dir: &Path) -> Vec<Step> {
    let reapplies = match kind {
        Kind::H700 { sticks: true } => true,
        #[cfg(feature = "brick")]
        Kind::BaseOs { sticks: true } => true,
        _ => false,
    };
    if !reapplies {
        return Vec::new();
    }
    let Some(mut c) = Config::load(data_dir) else { return Vec::new() };
    c.normalize_for_kind(kind);
    plan_for(kind, &c)
}

/// Where `Job::Saved` reads the choice: pocket-ui's data folder, set by `first_start`.
static SAVED_IN: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// `restore_power_light_once`, `default_off_if_unset` and, on an H700 with rings, the saved choice to them (`saved_plan`)
/// on the real system, with a line in the log.
pub fn first_start(data_dir: &Path) {
    let leds = Leds::system();
    let p = restore_power_light_once(&leds, data_dir);
    let r = default_off_if_unset(&leds, data_dir);
    let has_rings = match leds.kind() {
        Kind::H700 { sticks: true } => true,
        #[cfg(feature = "brick")]
        Kind::BaseOs { sticks: true } => true,
        _ => false,
    };
    let rings = r == FirstStart::Configured && has_rings;
    if rings {
        let _ = SAVED_IN.set(data_dir.to_path_buf());
        apply_in_background(Job::Saved);
    }
    println!("leds: first start: {r:?}, power light: {p:?}, saved choice to the rings: {rings}");
}

// ---------------------------------------------------------------------------------------------------
// Applying off the UI thread

/// Something to do for the lights.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Job {
    /// A choice from the page.
    Choice(Config),
    /// Colours straight to the sticks, nothing stored: a game's own colour when it starts, the menu colour when it ends.
    Direct(usize, (u8, u8, u8)),
    /// Live shelf or in-game ambient cover/console colour (ephemeral, never touches `system.cfg` or `ledcontrol`).
    Ambient { level: usize, rgb: (u8, u8, u8), custom: bool, glide: bool },
    /// Warm Desk charge candlelight (native kernel `Effect::Breath` on Brick; ultra-low-overhead 4 s step on H700/Linux).
    Candlelight { step: usize },
    /// Ephemeral dark (Desk charge `Off` or temporary blackout without mutating saved config).
    Dark,
    /// The choice saved in pocket-ui's data folder as it is when the job runs (`saved_plan`): the start's re-apply on an
    /// H700. A choice made on the page meanwhile was saved before its own job was queued, so the rings always end on it.
    Saved,
    /// Same as `Direct`, keeping the Brick's per-LED customisations (`Mode::Custom`).
    #[cfg(feature = "brick")]
    DirectCustom(usize, (u8, u8, u8)),
}

impl Job {
    /// The steps on an SM8250-style image (`Kind::Scripts`).
    pub fn steps(self) -> Vec<Step> {
        self.steps_for(Kind::Scripts)
    }

    pub fn steps_for(self, kind: Kind) -> Vec<Step> {
        match self {
            Job::Choice(c) => plan_for(kind, &c),
            Job::Saved => SAVED_IN.get().map_or_else(Vec::new, |d| saved_plan(kind, d)),
            Job::Direct(level, rgb) => {
                if kind == (Kind::H700 { sticks: false }) {
                    Vec::new()
                } else {
                    lights_plan(level, rgb)
                }
            }
            Job::Ambient { level, rgb, custom, .. } => ambient_plan_for(kind, level, rgb, custom),
            Job::Candlelight { step } => candlelight_plan_for(kind, step),
            Job::Dark => dark_plan_for(kind),
            #[cfg(feature = "brick")]
            Job::DirectCustom(level, rgb) => lights_plan_custom(level, rgb),
        }
    }
}

/// The newest job waits here while the one before it runs (ROCKNIX's scripts take a moment, and the player can
/// press faster than that): only the last one matters, and they never run at the same time.
#[derive(Default)]
pub struct Queue {
    pending: Option<Job>,
    running: bool,
}

impl Queue {
    /// Puts `job` first in line. True when the caller must start the worker.
    pub fn push(&mut self, job: Job) -> bool {
        self.pending = Some(job);
        !std::mem::replace(&mut self.running, true)
    }

    /// True when a newer job is already waiting to overtake the current work.
    pub fn has_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// The worker's next job; `None` (and the worker ends) when nothing waits.
    pub fn next(&mut self) -> Option<Job> {
        let job = self.pending.take();
        if job.is_none() {
            self.running = false;
        }
        job
    }
}

static QUEUE: Mutex<Queue> = Mutex::new(Queue { pending: None, running: false });
static LAST_AMBIENT_RGB: Mutex<Option<(u8, u8, u8)>> = Mutex::new(None);
/// Minimum interval between direct H700 serial stick-ring writes so `/dev/ttyS2` never stutters.
const H700_MIN_DIRECT_INTERVAL: std::time::Duration = std::time::Duration::from_millis(350);

/// Applies `job` on a thread of its own.
pub fn apply_in_background(job: Job) {
    let start = QUEUE.lock().map(|mut q| q.push(job)).unwrap_or(false);
    if !start {
        return;
    }
    std::thread::spawn(|| {
        let leds = Leds::system();
        let kind = leds.kind();
        let mut last_direct_at: Option<std::time::Instant> = None;
        while let Some(job) = QUEUE.lock().ok().and_then(|mut q| q.next()) {
            match job {
                Job::Ambient { level, rgb, custom, glide } => {
                    // Brick sysfs glide: 6 small 30 ms steps on the worker thread, aborting at once on
                    // any newer queued job or FN switch LED blackout (`LED_OVERRIDE_OFF`).
                    #[cfg(feature = "brick")]
                    if crate::device::brick() {
                        let prev = LAST_AMBIENT_RGB.lock().ok().and_then(|g| *g);
                        if glide {
                            if let Some(from) = prev.filter(|&p| p != rgb) {
                                let percent = LEVELS[level.min(LEVELS.len() - 1)];
                                const STEPS: u32 = 6;
                                let mut aborted = false;
                                for s in 1..=STEPS {
                                    if QUEUE.lock().is_ok_and(|q| q.has_pending()) {
                                        aborted = true;
                                        break;
                                    }
                                    if crate::brick_hw::led_override_off() {
                                        let _ = leds.run(&[Step::Look(crate::brick_hw::Look::OFF)]);
                                        aborted = true;
                                        break;
                                    }
                                    let lerp = |a: u8, b: u8| {
                                        ((a as i32) + ((b as i32 - a as i32) * s as i32) / STEPS as i32) as u8
                                    };
                                    let cur = (lerp(from.0, rgb.0), lerp(from.1, rgb.1), lerp(from.2, rgb.2));
                                    let look = crate::brick_hw::Look::of(crate::brick_hw::Effect::Static(cur), percent);
                                    let look = if custom { look.with_lights() } else { look };
                                    if !leds.run(&[Step::Look(look)]) {
                                        eprintln!("leds: ambient glide step {s} failed");
                                        break;
                                    }
                                    if let Ok(mut g) = LAST_AMBIENT_RGB.lock() {
                                        *g = Some(cur);
                                    }
                                    if s < STEPS {
                                        std::thread::sleep(std::time::Duration::from_millis(30));
                                    }
                                }
                                if aborted {
                                    continue;
                                }
                                continue;
                            }
                        }
                        if !leds.run(&job.steps_for(kind)) {
                            eprintln!("leds: {job:?} failed");
                        } else if let Ok(mut g) = LAST_AMBIENT_RGB.lock() {
                            *g = Some(rgb);
                        }
                        continue;
                    }
                    let _ = (level, custom, glide);
                    // H700 stick rings use `/dev/ttyS2`: single rate-limited write, never multi-step fork storms.
                    if matches!(kind, Kind::H700 { sticks: true }) {
                        if let Some(prev_at) = last_direct_at {
                            let elapsed = prev_at.elapsed();
                            if elapsed < H700_MIN_DIRECT_INTERVAL {
                                std::thread::sleep(H700_MIN_DIRECT_INTERVAL - elapsed);
                                if QUEUE.lock().is_ok_and(|q| q.has_pending()) {
                                    continue;
                                }
                            }
                        }
                        last_direct_at = Some(std::time::Instant::now());
                    }
                    if !leds.run(&job.steps_for(kind)) {
                        eprintln!("leds: {job:?} failed");
                    } else if let Ok(mut g) = LAST_AMBIENT_RGB.lock() {
                        *g = Some(rgb);
                    }
                }
                other => {
                    if let Ok(mut g) = LAST_AMBIENT_RGB.lock() {
                        *g = None;
                    }
                    if !leds.run(&other.steps_for(kind)) {
                        eprintln!("leds: {other:?} failed");
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    fn dir(name: &str) -> crate::testutil::TestDir {
        TestDir::new(&format!("leds-{name}"))
    }

    #[cfg(unix)]
    fn script(root: &Path, rel: &str, body: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        crate::testutil::write_executable(&p, format!("#!/bin/sh\n{body}\n"));
    }

    /// A tree where ROCKNIX's scripts only write down what they were called with, in `calls.log`.
    #[cfg(unix)]
    fn fake_rocknix(name: &str) -> crate::testutil::TestDir {
        let root = dir(name);
        let log = root.join("calls.log");
        for prog in [LEDCONTROL, STICKS, SYSTEMCTL] {
            script(&root, prog, &format!(r#"echo "$(basename "$0") $*" >> '{}'"#, log.display()));
        }
        // system.cfg below the root, written by `system_cfg`.
        let cfg = root.join(crate::system_cfg::PATH.trim_start_matches('/'));
        std::fs::create_dir_all(cfg.parent().unwrap()).unwrap();
        root
    }

    fn calls(root: &Path) -> Vec<String> {
        std::fs::read_to_string(root.join("calls.log"))
            .unwrap_or_default()
            .lines()
            .map(String::from)
            .collect()
    }

    fn colour(hue: Hue, level: usize) -> Config {
        Config {
            mode: Mode::Colour,
            hue,
            level,
            ..Config::default()
        }
    }

    // --- the mapping -------------------------------------------------------------------------------

    #[test]
    fn off_is_ledcontrol_off_after_the_battery_loop_is_stopped() {
        assert_eq!(
            plan(&Config::default()),
            vec![
                Step::Run {
                    program: SYSTEMCTL,
                    args: vec!["stop".into(), BATTERY_UNIT.into()],
                    needed: false
                },
                Step::Run {
                    program: LEDCONTROL,
                    args: vec!["off".into()],
                    needed: true
                },
            ]
        );
    }

    #[test]
    fn a_colour_is_stored_where_ledcontrol_rgb_and_the_boot_read_it() {
        // Blue at the 50 % step: brightness 127, the same colour for the right and the left stick.
        let steps = plan(&colour(Hue::Blue, 1));
        assert_eq!(
            steps[0],
            Step::Setting {
                key: "analogsticks.led",
                value: "127 30 90 255 30 90 255".into()
            }
        );
        assert_eq!(
            steps.last(),
            Some(&Step::Run {
                program: LEDCONTROL,
                args: vec!["rgb".into()],
                needed: true
            })
        );
        assert!(steps.contains(&Step::Run {
            program: SYSTEMCTL,
            args: vec!["stop".into(), BATTERY_UNIT.into()],
            needed: false
        }));
        // Setting first (ledcontrol rgb reads it), service stopped before the lights are written.
        assert!(matches!(steps[0], Step::Setting { .. }));
        assert!(matches!(steps[1], Step::Run { program: SYSTEMCTL, .. }));
    }

    #[test]
    fn battery_mode_is_ledcontrol_battery_alone() {
        let c = Config {
            mode: Mode::Battery,
            ..Config::default()
        };
        assert_eq!(
            plan(&c),
            vec![Step::Run {
                program: LEDCONTROL,
                args: vec!["battery".into()],
                needed: true
            }]
        );
    }

    #[test]
    fn every_colour_and_step_gives_seven_numbers_in_range() {
        for hue in Hue::ALL {
            for level in 0..LEVELS.len() {
                let args = colour(hue, level).sticks_args();
                assert_eq!(args.len(), 7, "{hue:?} {level}");
                assert!(args.iter().all(|a| a.parse::<u8>().is_ok()));
                assert_eq!(args[1..4], args[4..7], "both sticks the same");
            }
        }
        assert_eq!(raw_brightness(0), 63);
        assert_eq!(raw_brightness(3), 255, "full is the LED's own maximum");
        assert_eq!(raw_brightness(99), 255, "a step out of range is the top");
    }

    #[test]
    fn the_game_colour_is_the_menu_colour_until_a_game_runs() {
        assert_eq!(Hue::Game.rgb(), Hue::Warm.rgb());
        // A game's stripe goes straight to the sticks, nothing stored.
        let steps = lights_plan(1, unpack(0x2b46a8));
        assert_eq!(
            steps,
            vec![Step::Run {
                program: STICKS,
                args: ["127", "43", "70", "168", "43", "70", "168"].map(String::from).to_vec(),
                needed: true
            }]
        );
        assert_eq!(unpack(0x2b46a8), (0x2b, 0x46, 0xa8));
    }

    #[test]
    fn the_page_steps_through_modes_colours_and_brightness() {
        let mut c = Config::default();
        c.step_mode(1);
        assert_eq!(c.mode, Mode::Colour);
        c.step_mode(1);
        c.step_mode(1);
        assert_eq!(c.mode, Mode::Off, "wraps");
        c.step_mode(-1);
        assert_eq!(c.mode, Mode::Battery);
        c.step_hue(-1);
        assert_eq!(c.hue, Hue::Game, "wraps backwards from the first");
        c.step_hue(1);
        assert_eq!(c.hue, Hue::Blue);
        c.level = 3;
        c.step_level(1);
        assert_eq!(c.level, 3, "brightness stops at full");
        c.level = 0;
        c.step_level(-1);
        assert_eq!(c.level, 0, "and at the dimmest");
        assert_eq!(c.brightness_label(), "25%");
    }

    // --- the scripts, against a fake root ----------------------------------------------------------

    #[cfg(unix)]
    #[test]
    fn off_colour_and_battery_call_the_scripts_in_order() {
        let root = fake_rocknix("calls");
        let leds = Leds::with_root(&root);
        assert!(leds.has_scripts());
        assert!(leds.apply(&Config::default()));
        assert_eq!(calls(&root), ["systemctl stop batteryledstatus.service", "ledcontrol off"]);

        std::fs::remove_file(root.join("calls.log")).unwrap();
        assert!(leds.apply(&colour(Hue::Rose, 3)));
        assert_eq!(
            calls(&root),
            ["systemctl stop batteryledstatus.service", "ledcontrol rgb"]
        );
        assert_eq!(
            std::fs::read_to_string(root.join(crate::system_cfg::PATH.trim_start_matches('/'))).unwrap().trim(),
            "analogsticks.led=255 255 60 130 255 60 130"
        );

        std::fs::remove_file(root.join("calls.log")).unwrap();
        assert!(leds.apply(&Config {
            mode: Mode::Battery,
            ..Config::default()
        }));
        assert_eq!(calls(&root), ["ledcontrol battery"]);

        std::fs::remove_file(root.join("calls.log")).unwrap();
        assert!(leds.run(&Job::Direct(2, unpack(0x8a9a3b)).steps()));
        assert_eq!(calls(&root), ["analog_sticks_ledcontrol 191 138 154 59 138 154 59"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_missing_battery_service_does_not_fail_the_change_but_a_failing_script_does() {
        let root = fake_rocknix("failing");
        std::fs::remove_file(root.join(SYSTEMCTL)).unwrap();
        let leds = Leds::with_root(&root);
        assert!(leds.apply(&Config::default()), "no systemctl (the virtual device): off still works");
        assert_eq!(calls(&root), ["ledcontrol off"]);

        script(&root, LEDCONTROL, "exit 1");
        assert!(!leds.apply(&Config::default()));
        let empty_dir = dir("empty");
        let empty = Leds::with_root(empty_dir.to_path_buf());
        assert!(!empty.has_scripts());
        assert!(!empty.apply(&colour(Hue::Teal, 0)), "no script, no success");
    }

    #[test]
    fn the_sticks_lights_are_found_by_their_sysfs_node() {
        let root = dir("sysfs");
        assert!(!Leds::with_root(&root).present());
        let p = root.join(SYSFS_PROBE);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "0 0 0\n").unwrap();
        assert!(Leds::with_root(&root).present());
    }

    // --- persistence and the first start ------------------------------------------------------------

    #[test]
    fn the_choice_is_kept_over_a_restart() {
        let data = dir("persist");
        assert_eq!(Config::load(&data), None, "never configured");
        let c = Config {
            mode: Mode::Colour,
            hue: Hue::Violet,
            level: 2,
            ..Config::default()
        };
        c.save(&data);
        assert_eq!(Config::load(&data), Some(c));
    }

    #[test]
    fn an_unknown_colour_or_step_falls_back_without_losing_the_mode() {
        let data = dir("lenient");
        std::fs::write(data.join(FILE), r#"{"mode":"colour","hue":"ultraviolet","level":9}"#).unwrap();
        assert_eq!(
            Config::load(&data),
            Some(Config {
                mode: Mode::Colour,
                hue: Hue::Blue,
                level: 3,
                desk_light: DeskLight::Candlelight,
                version: 0,
            })
        );
        std::fs::write(data.join(FILE), r#"{"mode":"disco"}"#).unwrap();
        assert_eq!(
            Config::load(&data),
            Some(Config { version: 0, ..Config::default() }),
            "a file that exists still counts as configured"
        );
        std::fs::write(data.join(FILE), "{}").unwrap();
        assert_eq!(Config::load(&data), Some(Config { version: 0, ..Config::default() }));
    }

    #[test]
    fn brick_legacy_colour_with_custom_zones_promotes_once_and_explicit_colour_survives_restart() {
        let data = dir("migrate-brick");
        // Legacy pre-v2 file (no version field) saved in Colour mode while brick-lights.json has custom zones.
        std::fs::write(data.join(FILE), r#"{"mode":"colour","hue":"teal","level":2}"#).unwrap();
        let mut cfg = Config::load(&data).unwrap();
        assert_eq!(cfg.version, 0);
        assert!(cfg.normalize_for_board(true, true), "legacy Colour with custom zones promotes once");
        assert_eq!(cfg.mode, Mode::Custom);
        assert_eq!(cfg.version, VERSION);
        cfg.save(&data);

        // Next boot: stays Custom.
        let mut reboot1 = Config::load(&data).unwrap();
        assert_eq!(reboot1.mode, Mode::Custom);
        assert!(!reboot1.normalize_for_board(true, true));
        assert_eq!(reboot1.mode, Mode::Custom);

        // Player explicitly picks Colour (while keeping their saved per-LED zones in brick-lights.json).
        reboot1.mode = Mode::Colour;
        reboot1.save(&data);

        // Next boot: explicit Colour survives restart, never re-promoted to Custom.
        let mut reboot2 = Config::load(&data).unwrap();
        assert_eq!(reboot2.version, VERSION);
        assert!(!reboot2.normalize_for_board(true, true));
        assert_eq!(reboot2.mode, Mode::Colour);
    }

    #[test]
    fn boards_without_each_light_never_promote_and_normalize_custom_to_colour() {
        let data = dir("migrate-non-custom");
        // Legacy Colour + custom zones on Brick Pro or non-Brick: never promoted to Custom.
        std::fs::write(data.join(FILE), r#"{"mode":"colour","hue":"warm","level":1}"#).unwrap();
        let mut cfg = Config::load(&data).unwrap();
        assert!(!cfg.normalize_for_board(false, true));
        assert_eq!(cfg.mode, Mode::Colour);

        // A Brick card with Mode::Custom loaded on a non-Brick handheld or Brick Pro normalises to Colour.
        std::fs::write(data.join(FILE), r#"{"mode":"custom","hue":"rose","level":3,"version":2}"#).unwrap();
        let mut loaded = Config::load(&data).unwrap();
        assert_eq!(loaded.mode, Mode::Custom);
        assert!(!loaded.normalize_for_board(false, false));
        assert_eq!(loaded.mode, Mode::Colour);
        assert_eq!(loaded.summary(), "Rose");

        // Stepping mode from a raw Custom value on non-Brick steps from Colour -> Battery (not Off -> Colour).
        let mut raw = Config { mode: Mode::Custom, ..Config::default() };
        raw.step_mode(1);
        assert_eq!(raw.mode, Mode::Battery);
    }

    #[cfg(unix)]
    #[test]
    fn the_first_start_switches_off_once_and_remembers_it() {
        let root = fake_rocknix("first");
        let data = dir("first-data");
        let leds = Leds::with_root(&root);
        assert_eq!(default_off_if_unset(&leds, &data), FirstStart::SwitchedOff);
        assert_eq!(calls(&root), ["systemctl stop batteryledstatus.service", "ledcontrol off"]);
        assert_eq!(Config::load(&data), Some(Config::default()));

        // The second start: nothing runs.
        std::fs::remove_file(root.join("calls.log")).unwrap();
        assert_eq!(default_off_if_unset(&leds, &data), FirstStart::Configured);
        assert!(calls(&root).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_choice_made_in_pocket_ui_is_never_overridden() {
        let root = fake_rocknix("kept");
        let data = dir("kept-data");
        let chosen = Config {
            mode: Mode::Battery,
            ..Config::default()
        };
        chosen.save(&data);
        assert_eq!(default_off_if_unset(&Leds::with_root(&root), &data), FirstStart::Configured);
        assert!(calls(&root).is_empty(), "no script ran");
        assert_eq!(Config::load(&data), Some(chosen));
        // Also when the player chose Off themselves: that is a choice too, and the default has nothing to add.
        Config::default().save(&data);
        assert_eq!(default_off_if_unset(&Leds::with_root(&root), &data), FirstStart::Configured);
    }

    #[cfg(unix)]
    #[test]
    fn the_first_start_tries_again_when_it_could_not_switch_off() {
        let data = dir("retry-data");
        // Not a ROCKNIX image: nothing saved, so a later start on the device still gets its turn.
        let empty_dir = dir("retry-empty");
        assert_eq!(default_off_if_unset(&Leds::with_root(empty_dir.to_path_buf()), &data), FirstStart::NoScripts);
        assert_eq!(Config::load(&data), None);

        let root = fake_rocknix("retry");
        script(&root, LEDCONTROL, "exit 1");
        assert_eq!(default_off_if_unset(&Leds::with_root(&root), &data), FirstStart::Failed);
        assert_eq!(Config::load(&data), None);
    }

    // --- the H700 (RG40XX H/V, RG CubeXX) ------------------------------------------------------------

    /// ROCKNIX's H700 image below a fake root: `sticks` writes the flag the RG40XX H/V and CubeXX quirks write at boot.
    #[cfg(unix)]
    fn fake_h700(name: &str, sticks: bool) -> crate::testutil::TestDir {
        let root = fake_rocknix(name);
        std::fs::create_dir_all(root.join("etc")).unwrap();
        std::fs::write(root.join(OS_RELEASE), "NAME=\"ROCKNIX\"\nHW_DEVICE=\"H700\"\n").unwrap();
        if sticks {
            let flag = root.join(H700_STICKS_FLAG);
            std::fs::create_dir_all(flag.parent().unwrap()).unwrap();
            std::fs::write(flag, "DEVICE_ANALOG_STICKS_LED_CONTROL=\"true\"\n").unwrap();
        }
        root
    }

    fn system_cfg(root: &Path) -> String {
        std::fs::read_to_string(root.join(crate::system_cfg::PATH.trim_start_matches('/'))).unwrap_or_default()
    }

    /// The bug: on the H700 `ledcontrol` only knows the power light (green/red/off/default), so `ledcontrol rgb` changed
    /// nothing on the sticks (the old colour stayed until something else wrote them) and `off` put out the power light.
    /// No test caught it because the fake root had SM8250's scripts only. Every H700 model with stick lights, every mode.
    #[cfg(unix)]
    #[test]
    fn on_an_h700_with_stick_lights_every_choice_reaches_the_sticks_at_once_and_never_the_power_light() {
        let root = fake_h700("h700-sticks", true);
        let leds = Leds::with_root(&root);
        assert_eq!(leds.kind(), Kind::H700 { sticks: true });
        assert!(leds.present(), "the page must not say no lights were found");
        assert!(leds.has_scripts());

        assert!(leds.apply(&colour(Hue::Rose, 3)));
        assert_eq!(calls(&root), ["analog_sticks_ledcontrol 255 255 60 130 255 60 130"], "the colour now, no ledcontrol");
        assert_eq!(system_cfg(&root).trim(), "analogsticks.led=255 255 60 130 255 60 130", "and what the boot applies");

        for dark in [Config::default(), Config { mode: Mode::Battery, ..Config::default() }] {
            std::fs::remove_file(root.join("calls.log")).unwrap();
            assert!(leds.apply(&dark));
            assert_eq!(calls(&root), ["analog_sticks_ledcontrol 0 0 0 0 0 0 0"], "{:?}: dark sticks", dark.mode);
            assert_eq!(system_cfg(&root).trim(), "analogsticks.led=0 0 0 0 0 0 0");
        }
        // The same through the page's worker, and a game's colour as before.
        std::fs::remove_file(root.join("calls.log")).unwrap();
        assert!(leds.run(&Job::Choice(colour(Hue::Blue, 1)).steps_for(leds.kind())));
        assert!(leds.run(&Job::Direct(2, unpack(0x8a9a3b)).steps_for(leds.kind())));
        assert_eq!(calls(&root), ["analog_sticks_ledcontrol 127 30 90 255 30 90 255", "analog_sticks_ledcontrol 191 138 154 59 138 154 59"]);
        assert!(calls(&root).iter().all(|c| !c.starts_with("ledcontrol")));

        // A failing write counts as failed (the page's log says so).
        script(&root, STICKS, "exit 1");
        assert!(!leds.apply(&colour(Hue::Teal, 0)));
    }

    /// An H700 without stick lights (RG35XX Plus, SP, 28XX): no script runs at all, the first start only saves Off.
    #[cfg(unix)]
    #[test]
    fn on_an_h700_without_stick_lights_nothing_runs_and_the_power_light_is_left_alone() {
        let root = fake_h700("h700-plain", false);
        let data = dir("h700-plain-data");
        let leds = Leds::with_root(&root);
        assert_eq!(leds.kind(), Kind::H700 { sticks: false });
        assert!(!leds.present());
        assert_eq!(default_off_if_unset(&leds, &data), FirstStart::SwitchedOff);
        assert!(leds.apply(&colour(Hue::Green, 2)));
        assert!(calls(&root).is_empty(), "{:?}", calls(&root));
        assert_eq!(Config::load(&data), Some(Config::default()));
        assert!(system_cfg(&root).is_empty(), "led.color untouched");
    }

    #[cfg(unix)]
    #[test]
    fn the_h700_first_start_darkens_the_sticks_without_ledcontrol_off() {
        let root = fake_h700("h700-first", true);
        let data = dir("h700-first-data");
        assert_eq!(default_off_if_unset(&Leds::with_root(&root), &data), FirstStart::SwitchedOff);
        assert_eq!(calls(&root), ["analog_sticks_ledcontrol 0 0 0 0 0 0 0"]);
    }

    #[test]
    fn the_h700_page_offers_off_and_colour_and_a_saved_battery_shows_as_off() {
        let h700 = Kind::H700 { sticks: true };
        let mut c = Config::default();
        c.step_mode_in(h700.modes(), 1);
        assert_eq!(c.mode, Mode::Colour);
        c.step_mode_in(h700.modes(), 1);
        assert_eq!(c.mode, Mode::Off, "no Battery between");
        c.step_mode_in(h700.modes(), -1);
        assert_eq!(c.mode, Mode::Colour);

        let mut saved = Config { mode: Mode::Battery, ..Config::default() };
        assert!(saved.normalize_for_kind(h700));
        assert_eq!(saved.mode, Mode::Off);
        let mut kept = Config { mode: Mode::Battery, ..Config::default() };
        assert!(!kept.normalize_for_kind(Kind::Scripts), "SM8250 keeps its battery colours");
        assert_eq!(kept.mode, Mode::Battery);
        let mut custom = Config { mode: Mode::Custom, ..Config::default() };
        assert!(!custom.normalize_for_kind(h700), "Custom counts as Colour");
    }

    #[test]
    fn the_kind_comes_from_rocknix_files() {
        let root = dir("kind");
        assert_eq!(Kind::detect(&root), Kind::Scripts, "no os-release: as before");
        std::fs::create_dir_all(root.join("etc")).unwrap();
        std::fs::write(root.join(OS_RELEASE), "HW_DEVICE=\"SM8250\"\n").unwrap();
        assert_eq!(Kind::detect(&root), Kind::Scripts);
        std::fs::write(root.join(OS_RELEASE), "HW_DEVICE=\"H700\"\n").unwrap();
        assert_eq!(Kind::detect(&root), Kind::H700 { sticks: false });
        let flag = root.join(H700_STICKS_FLAG);
        std::fs::create_dir_all(flag.parent().unwrap()).unwrap();
        std::fs::write(&flag, "DEVICE_ANALOG_STICKS_LED_CONTROL=\"false\"\n").unwrap();
        assert_eq!(Kind::detect(&root), Kind::H700 { sticks: false });
        std::fs::write(&flag, "DEVICE_ANALOG_STICKS_LED_CONTROL=\"true\"\n").unwrap();
        assert_eq!(Kind::detect(&root), Kind::H700 { sticks: true });
        std::fs::write(root.join(OS_RELEASE), "HW_DEVICE=\"RK3576\"\n").unwrap();
        assert_eq!(Kind::detect(&root), Kind::Rk3576);
    }

    // --- the RG Vita Pro (RK3576) -----------------------------------------------------------------------

    /// ROCKNIX's RK3576 image below a fake root, with the joypad MCU's rings in the LED class when `rings`.
    #[cfg(unix)]
    fn fake_rk3576(name: &str, rings: bool) -> crate::testutil::TestDir {
        let root = fake_rocknix(name);
        std::fs::create_dir_all(root.join("etc")).unwrap();
        std::fs::write(root.join(OS_RELEASE), "NAME=\"ROCKNIX\"\nHW_DEVICE=\"RK3576\"\n").unwrap();
        std::fs::create_dir_all(root.join("sys/class/leds/green:power")).unwrap();
        if rings {
            std::fs::create_dir_all(root.join("sys/class/leds/spi1.0::joystick-left")).unwrap();
        }
        root
    }

    /// The RG Vita Pro: its rings are found in the LED class (a status LED is no stick light), the page offers Off and
    /// Colour, and a choice runs ROCKNIX's `ledcontrol` as on the SM8250, never `ledcontrol battery`.
    #[test]
    #[cfg(unix)]
    fn the_vita_pro_rings_go_through_rocknix_scripts_without_battery_colours() {
        let bare = fake_rk3576("vita-bare", false);
        assert_eq!(Leds::with_root(&bare).kind(), Kind::Rk3576);
        assert!(!Leds::with_root(&bare).present(), "a status LED is no stick light");
        let root = fake_rk3576("vita", true);
        let leds = Leds::with_root(&root);
        assert!(leds.present() && leds.has_scripts());
        assert_eq!(Kind::Rk3576.modes(), [Mode::Off, Mode::Colour]);
        assert!(leds.apply(&colour(Hue::Teal, 3)));
        assert_eq!(calls(&root).last().map(String::as_str), Some("ledcontrol rgb"));
        assert!(system_cfg(&root).contains("analogsticks.led="), "the boot applies the same colour");
        assert!(leds.apply(&Config { mode: Mode::Battery, ..Config::default() }));
        assert_eq!(calls(&root).last().map(String::as_str), Some("ledcontrol off"), "a Battery from elsewhere is Off here");
        assert!(!calls(&root).iter().any(|c| c == "ledcontrol battery"), "{:?}", calls(&root));
    }

    /// A Battery choice in a copied leds.json would leave the rings as the boot set them: the start switches them off
    /// through the script and saves Off. Elsewhere a saved choice is never touched.
    #[test]
    #[cfg(unix)]
    fn a_saved_battery_choice_on_the_vita_pro_goes_dark_at_start() {
        let root = fake_rk3576("vita-battery", true);
        let data = dir("vita-battery-data");
        Config { mode: Mode::Battery, ..Config::default() }.save(&data);
        assert_eq!(default_off_if_unset(&Leds::with_root(&root), &data), FirstStart::SwitchedOff);
        assert_eq!(Config::load(&data).map(|c| c.mode), Some(Mode::Off));
        assert!(calls(&root).iter().any(|c| c == "ledcontrol off"), "{:?}", calls(&root));
        let colour_data = dir("vita-colour-data");
        colour(Hue::Teal, 2).save(&colour_data);
        let before = calls(&root).len();
        assert_eq!(default_off_if_unset(&Leds::with_root(&root), &colour_data), FirstStart::Configured);
        assert_eq!(calls(&root).len(), before, "a supported choice is left alone");
        let sm8250 = fake_rocknix("sm8250-battery");
        let data = dir("sm8250-battery-data");
        Config { mode: Mode::Battery, ..Config::default() }.save(&data);
        assert_eq!(default_off_if_unset(&Leds::with_root(&sm8250), &data), FirstStart::Configured);
        assert_eq!(Config::load(&data).map(|c| c.mode), Some(Mode::Battery), "the SM8250 keeps its battery colours");
    }

    /// pocket-ui's own SD card below a fake root, with ROCKNIX's `ledcontrol default` acting like the real one on
    /// system.cfg (it removes `led.color`; `clears` false: exits 0 but leaves it, as when its `del_setting` fails).
    #[cfg(unix)]
    fn our_h700_card(name: &str, sticks: bool, clears: bool) -> crate::testutil::TestDir {
        let root = fake_h700(name, sticks);
        let brand = root.join(crate::update::OS_BRAND_FILE.trim_start_matches('/'));
        std::fs::create_dir_all(brand.parent().unwrap()).unwrap();
        std::fs::write(&brand, "NAME=pocket-ui OS\n").unwrap();
        let cfg = root.join(crate::system_cfg::PATH.trim_start_matches('/'));
        let clear = if clears { format!("sed -i '/^led.color=/d' '{}'", cfg.display()) } else { "true".into() };
        script(&root, LEDCONTROL, &format!(r#"echo "ledcontrol $*" >> '{}'; [ "$1" = default ] && {clear}; exit 0"#, root.join("calls.log").display()));
        root
    }

    fn set_color(root: &Path, v: &str) {
        crate::system_cfg::SystemCfg::at(&root.join(crate::system_cfg::PATH.trim_start_matches('/'))).set("led.color", v).unwrap();
    }

    /// Cards where an older pocket-ui ran `ledcontrol off` on the H700 get the power light back, once, and only there.
    #[cfg(unix)]
    #[test]
    fn the_power_light_comes_back_once_only_where_pocket_ui_put_it_out() {
        // Ours: our SD card, leds.json from an earlier pocket-ui and led.color=off.
        let root = our_h700_card("power-ours", false, true);
        let data = dir("power-ours-data");
        Config::default().save(&data);
        set_color(&root, "off");
        let leds = Leds::with_root(&root);
        assert_eq!(restore_power_light_once(&leds, &data), PowerLight::Restored);
        assert_eq!(calls(&root), ["ledcontrol default"]);
        assert_eq!(led_color(&leds).unwrap(), None, "led.color gone, as ROCKNIX ships it");
        std::fs::remove_file(root.join("calls.log")).unwrap();
        assert_eq!(restore_power_light_once(&leds, &data), PowerLight::AlreadyDone, "once");
        assert!(calls(&root).is_empty());

        // Not ours: a fresh card (no leds.json), a colour someone else chose, or a ROCKNIX install (no pocket-ui OS
        // brand: EmulationStation may have turned it off). Marked, never asked again.
        for (name, ours_card, with_json, color) in
            [("power-fresh", true, false, "off"), ("power-green", true, true, "green"), ("power-unset", true, true, ""), ("power-rocknix", false, true, "off")]
        {
            let root = if ours_card { our_h700_card(name, true, true) } else { fake_h700(name, true) };
            let data = dir(&format!("{name}-data"));
            if with_json {
                Config::default().save(&data);
            }
            if !color.is_empty() {
                set_color(&root, color);
            }
            assert_eq!(restore_power_light_once(&Leds::with_root(&root), &data), PowerLight::NotOurs, "{name}");
            assert!(calls(&root).is_empty(), "{name}");
            assert_eq!(restore_power_light_once(&Leds::with_root(&root), &data), PowerLight::AlreadyDone, "{name}");
        }

        // SM8250: `ledcontrol off` is the sticks' there, nothing to repair.
        let sm = fake_rocknix("power-sm8250");
        let data = dir("power-sm8250-data");
        Config::default().save(&data);
        set_color(&sm, "off");
        assert_eq!(restore_power_light_once(&Leds::with_root(&sm), &data), PowerLight::NotH700);
        assert!(calls(&sm).is_empty());

        // Not done, tried again next start: the script fails; it exits 0 but led.color is still "off"; system.cfg can't
        // be read.
        let failing = our_h700_card("power-fail", false, true);
        script(&failing, LEDCONTROL, "exit 1");
        let kept = our_h700_card("power-kept", false, false);
        for (name, root) in [("power-fail-data", &failing), ("power-kept-data", &kept)] {
            let data = dir(name);
            Config::default().save(&data);
            set_color(root, "off");
            assert_eq!(restore_power_light_once(&Leds::with_root(root), &data), PowerLight::Failed);
            assert!(!data.join(POWER_LIGHT_DONE).exists());
        }
        let unreadable = our_h700_card("power-unreadable", false, true);
        let cfg = unreadable.join(crate::system_cfg::PATH.trim_start_matches('/'));
        let _ = std::fs::remove_file(&cfg);
        std::fs::create_dir_all(&cfg).unwrap();
        let data = dir("power-unreadable-data");
        Config::default().save(&data);
        assert_eq!(restore_power_light_once(&Leds::with_root(&unreadable), &data), PowerLight::Failed);
        assert!(!data.join(POWER_LIGHT_DONE).exists());
        assert!(calls(&unreadable).is_empty());
    }

    /// A card an older pocket-ui set up: the page says Off (or a colour) but the boot keeps writing a stale
    /// `analogsticks.led` to the rings. Every start sends the saved choice to the rings on an H700 with them, nowhere else,
    /// read when the job runs, and a choice made on the page meanwhile overtakes it in the worker's queue.
    #[cfg(unix)]
    #[test]
    fn every_start_sends_the_saved_choice_to_h700_rings() {
        let root = fake_h700("reapply", true);
        let data = dir("reapply-data");
        let (leds, rings) = (Leds::with_root(&root), Kind::H700 { sticks: true });
        assert!(saved_plan(rings, &data).is_empty(), "nothing saved: the first start's Off covers it");
        Config { mode: Mode::Battery, ..Config::default() }.save(&data);
        assert!(leds.run(&saved_plan(rings, &data)));
        assert_eq!(calls(&root), ["analog_sticks_ledcontrol 0 0 0 0 0 0 0"], "Battery from 0.8 is Off here");
        // Read when the steps are planned: the newest file counts.
        std::fs::remove_file(root.join("calls.log")).unwrap();
        colour(Hue::Teal, 3).save(&data);
        assert!(leds.run(&saved_plan(rings, &data)));
        assert_eq!(calls(&root), ["analog_sticks_ledcontrol 255 0 200 170 0 200 170"]);
        // Nothing on an H700 without rings or on SM8250.
        assert!(saved_plan(Kind::H700 { sticks: false }, &data).is_empty());
        assert!(saved_plan(Kind::Scripts, &data).is_empty());
        // The page's choice, queued after the start's job, replaces it: only the newest job waits.
        let mut q = Queue::default();
        assert!(q.push(Job::Saved));
        assert!(!q.push(Job::Choice(colour(Hue::Rose, 1))));
        assert_eq!(q.next(), Some(Job::Choice(colour(Hue::Rose, 1))));
        assert_eq!(q.next(), None);
    }

    // --- the queue ---------------------------------------------------------------------------------

    #[test]
    fn only_the_newest_job_waits_and_one_worker_runs_at_a_time() {
        let (a, b, c) = (Config::default(), colour(Hue::Teal, 0), colour(Hue::Green, 1));
        let mut q = Queue::default();
        assert!(q.push(Job::Choice(a)), "the first push starts the worker");
        assert!(!q.push(Job::Choice(b)), "a worker is running: no second one");
        assert!(!q.push(Job::Choice(c)));
        assert_eq!(q.next(), Some(Job::Choice(c)), "b was overtaken");
        assert_eq!(q.next(), None);
        assert!(q.push(Job::Direct(1, (0, 0, 0))), "the worker ended: the next push starts a new one");
    }

    #[cfg(all(unix, feature = "brick"))]
    #[test]
    fn baseos_stick_led_backend_plans_and_writes_uart_frames_and_skips_non_led_models() {
        let root = dir("baseos-rings");
        let tty = root.join(crate::baseos::LED_TTY_REL);
        let mcu = root.join(crate::baseos::LED_MCU_PWR_REL);
        std::fs::create_dir_all(tty.parent().unwrap()).unwrap();
        std::fs::create_dir_all(mcu.parent().unwrap()).unwrap();
        std::fs::write(&tty, b"").unwrap();
        std::fs::write(&mcu, "0\n").unwrap();

        let leds = Leds::with_root(&root);
        let with_rings = Kind::BaseOs { sticks: true };
        let without_rings = Kind::BaseOs { sticks: false };

        assert_eq!(with_rings.modes(), [Mode::Off, Mode::Colour]);
        assert!(plan_for(without_rings, &colour(Hue::Blue, 1)).is_empty());

        let steps = plan_for(with_rings, &colour(Hue::Teal, 2));
        assert_eq!(
            steps,
            vec![Step::BaseOsSticks {
                brightness: raw_brightness(2),
                right: Hue::Teal.rgb(),
                left: Hue::Teal.rgb(),
            }]
        );
        assert!(leds.run(&steps));
        assert_eq!(std::fs::read_to_string(&mcu).unwrap().trim(), "1");
        assert_eq!(
            std::fs::read(&tty).unwrap(),
            crate::baseos::stick_led_solid_frame(raw_brightness(2), Hue::Teal.rgb(), Hue::Teal.rgb())
        );

        // Off or unsupported Battery mode turns off the rings and drops mcu_pwr
        std::fs::write(&tty, b"").unwrap();
        let off_steps = plan_for(with_rings, &Config { mode: Mode::Battery, ..Config::default() });
        assert!(leds.run(&off_steps));
        assert_eq!(std::fs::read_to_string(&mcu).unwrap().trim(), "0");
        assert_eq!(
            std::fs::read(&tty).unwrap(),
            crate::baseos::stick_led_solid_frame(0, (0, 0, 0), (0, 0, 0))
        );

        // saved_plan reapplies stored choice on RG40XX/CubeXX and skips non-LED models
        let data = dir("baseos-rings-data");
        colour(Hue::Violet, 3).save(&data);
        assert_eq!(
            saved_plan(with_rings, &data),
            vec![Step::BaseOsSticks {
                brightness: raw_brightness(3),
                right: Hue::Violet.rgb(),
                left: Hue::Violet.rgb(),
            }]
        );
        assert!(saved_plan(without_rings, &data).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn h700_ambient_and_candlelight_never_call_ledcontrol_and_never_touch_system_cfg() {
        let root = fake_h700("h700-ambient-candle", true);
        let leds = Leds::with_root(&root);
        let kind = leds.kind();
        assert_eq!(kind, Kind::H700 { sticks: true });

        // Pre-seed system.cfg so we prove ambient, candlelight, and ephemeral dark leave it untouched.
        let initial_cfg = "analogsticks.led=127 255 150 60 255 150 60\n";
        std::fs::write(
            root.join(crate::system_cfg::PATH.trim_start_matches('/')),
            initial_cfg,
        )
        .unwrap();

        assert!(leds.run(
            &Job::Ambient {
                level: 2,
                rgb: (80, 210, 255),
                custom: false,
                glide: true,
            }
            .steps_for(kind)
        ));
        for step in 0..4 {
            assert!(leds.run(&Job::Candlelight { step }.steps_for(kind)));
        }
        assert!(leds.run(&Job::Dark.steps_for(kind)));

        let logged = calls(&root);
        assert_eq!(logged.len(), 6, "1 ambient + 4 candlelight + 1 dark: {logged:?}");
        assert!(
            logged.iter().all(|c| c.split_whitespace().next() == Some("analog_sticks_ledcontrol")),
            "H700 must ONLY invoke analog_sticks_ledcontrol, never ledcontrol: {logged:?}"
        );
        assert!(
            logged.iter().all(|c| c.split_whitespace().next() != Some("ledcontrol")),
            "H700 must NEVER invoke ledcontrol: {logged:?}"
        );
        assert_eq!(
            system_cfg(&root),
            initial_cfg,
            "ephemeral ambient/candlelight/dark writes must never mutate system.cfg"
        );
        assert_eq!(logged[0], "analog_sticks_ledcontrol 191 80 210 255 80 210 255");
        assert_eq!(logged[1], "analog_sticks_ledcontrol 45 255 110 22 255 110 22");
        assert_eq!(logged[2], "analog_sticks_ledcontrol 58 255 128 30 255 128 30");
        assert_eq!(logged[5], "analog_sticks_ledcontrol 0 0 0 0 0 0 0");

        // An H700 without stick rings executes ZERO commands for ambient, candlelight, and dark.
        let plain = fake_h700("h700-no-rings-ambient", false);
        let plain_leds = Leds::with_root(&plain);
        let pk = plain_leds.kind();
        assert!(plain_leds.run(&Job::Ambient { level: 1, rgb: (255, 120, 40), custom: false, glide: false }.steps_for(pk)));
        assert!(plain_leds.run(&Job::Candlelight { step: 0 }.steps_for(pk)));
        assert!(plain_leds.run(&Job::Dark.steps_for(pk)));
        assert!(calls(&plain).is_empty());
    }

    #[test]
    fn desk_light_persists_and_migrates_leniently_from_v2() {
        let data = dir("desk-light-persist");
        // Existing v2 file without `desk_light` loads cleanly with default Candlelight and preserves explicit Colour.
        std::fs::write(data.join(FILE), r#"{"mode":"colour","hue":"game","level":2,"version":2}"#).unwrap();
        let mut loaded = Config::load(&data).unwrap();
        assert_eq!(loaded.mode, Mode::Colour);
        assert_eq!(loaded.hue, Hue::Game);
        assert_eq!(loaded.desk_light, DeskLight::Candlelight);
        assert!(!loaded.normalize_for_board(true, true), "v2 explicit Colour must not be re-promoted to Custom");
        assert_eq!(loaded.mode, Mode::Colour);
        assert_eq!(loaded.version, VERSION);

        // Stepping through DeskLight visits Candlelight -> Keep -> Off -> Candlelight.
        loaded.step_desk_light(1);
        assert_eq!(loaded.desk_light, DeskLight::Keep);
        loaded.step_desk_light(1);
        assert_eq!(loaded.desk_light, DeskLight::Off);
        loaded.step_desk_light(1);
        assert_eq!(loaded.desk_light, DeskLight::Candlelight);

        loaded.desk_light = DeskLight::Off;
        loaded.save(&data);
        assert_eq!(Config::load(&data).unwrap().desk_light, DeskLight::Off);

        // Unknown future desk_light falls back leniently to Candlelight without losing mode/hue.
        std::fs::write(data.join(FILE), r#"{"mode":"colour","hue":"rose","level":3,"desk_light":"lava"}"#).unwrap();
        let future = Config::load(&data).unwrap();
        assert_eq!(future.mode, Mode::Colour);
        assert_eq!(future.hue, Hue::Rose);
        assert_eq!(future.desk_light, DeskLight::Candlelight);
    }

    #[test]
    fn calm_ambient_handles_dark_pale_and_vivid_covers() {
        // Dark cover falls back to cozy warm amber.
        assert_eq!(calm_ambient((10, 12, 15), None), (210, 155, 95));
        // Pale monochrome cover blends in 35% of the console stripe (e.g. Game Boy green).
        let tinted = calm_ambient((180, 180, 180), Some((40, 200, 90)));
        assert!(tinted.1 > tinted.0 + 15 && tinted.1 > tinted.2 + 10, "expected green console tint, got {tinted:?}");
        // Vivid red cover stays clearly red.
        let red = calm_ambient((210, 35, 30), Some((30, 90, 255)));
        assert!(red.0 > red.1 + 120 && red.0 > red.2 + 120, "expected vivid red, got {red:?}");
        // Pure harsh white softens toward warm amber.
        let white = calm_ambient((255, 255, 255), None);
        assert!(white.0 >= white.1 && white.1 > white.2, "expected softened warm white, got {white:?}");
    }
}
