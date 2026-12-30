//! Vibration: game rumble for pocket-core (libretro `GET_RUMBLE_INTERFACE`) and the subtle tick of
//! pocket-ui's menus, both through the Mini V2's vibration motor with evdev force feedback.
//!
//! Which device: the Retroid Pocket Mini V2's device tree has a Qualcomm PMI8998 haptics block (ERM
//! motor, `status = "okay"`), and ROCKNIX's udev rules name its input device `pmi8998_haptics`. That
//! device is preferred; failing it, any other input device with force feedback (InputPlumber's virtual
//! DualSense, the virtual device's test pad) is used. `POCKET_RUMBLE_DEVICE=/dev/input/eventN` forces one.
//! The effect type follows what the device advertises: `FF_RUMBLE`, else sine `FF_PERIODIC`, else
//! `FF_CONSTANT`.
//!
//! Every player rumbles their own controller (couch co-op, `players`): libretro port N goes to `Target` N of
//! `set_targets`, the Pocket's motor for the built-in controls, a Bluetooth pad's own force feedback (its event node,
//! hid-playstation and xpad offer `FF_RUMBLE`) for that pad, nothing for a player without one. Before pocket-core
//! seated anyone, and in pocket-ui, port 0 is the motor as it always was.
//!
//! Nothing here blocks the emulation thread: the libretro callback only posts a message to a worker
//! thread, which owns the devices. Rumble is a lease of `LEASE_MS` that the worker renews while it is
//! on, so a crashed pocket-core cannot leave the motor running (and closing the device erases it anyway).

use std::ffi::{c_uint, c_void};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicU8, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// `RETRO_ENVIRONMENT_GET_RUMBLE_INTERFACE`.
const ENV_GET_RUMBLE_INTERFACE: c_uint = 23;

/// How strongly games shake the pad (pause menu > Options > Extras > Rumble).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Strength {
    Off,
    Low,
    Medium,
    High,
}

impl Strength {
    pub fn parse(s: &str) -> Strength {
        match s {
            "off" => Strength::Off,
            "low" => Strength::Low,
            "high" => Strength::High,
            _ => Strength::Medium,
        }
    }

    fn gain(self) -> f32 {
        match self {
            Strength::Off => 0.0,
            Strength::Low => 0.4,
            Strength::Medium => 0.7,
            Strength::High => 1.0,
        }
    }

    fn to_u8(self) -> u8 {
        self as u8
    }

    fn from_u8(v: u8) -> Strength {
        [Strength::Off, Strength::Low, Strength::Medium, Strength::High]
            .get(v as usize)
            .copied()
            .unwrap_or(Strength::Medium)
    }
}

/// What a request from the core becomes: its 0..65535 strength, scaled by the setting.
pub fn scaled(core_strength: u16, strength: Strength) -> u16 {
    (core_strength as f32 * strength.gain()).round().min(65535.0) as u16
}

// ---- state shared with the callbacks ------------------------------------------------------------------

/// Players that can rumble (libretro ports 0..3, `players::MAX`).
pub const PORTS: usize = 4;

static STRENGTH: AtomicU8 = AtomicU8::new(2);
#[allow(clippy::declare_interior_mutable_const)]
const ZERO: AtomicU16 = AtomicU16::new(0);
static STRONG: [AtomicU16; PORTS] = [ZERO; PORTS];
static WEAK: [AtomicU16; PORTS] = [ZERO; PORTS];
/// The level last sent to the worker, so a core that repeats itself every frame doesn't flood it.
static SENT: [AtomicU16; PORTS] = [ZERO; PORTS];
static MENU: AtomicBool = AtomicBool::new(false);
/// Game rumble for every game (Settings > Controls > Game rumble): false is off in every game whatever a
/// game's or console's Rumble row says. On by default; `haptics.json` keeps it as `"games"`.
static GAMES: AtomicBool = AtomicBool::new(true);
/// How strong the menu ticks are when `MENU` is on: 1 low, 2 medium, 3 high (Settings > Haptics on the Brick).
#[cfg(feature = "brick")]
static MENU_STEP: AtomicU8 = AtomicU8::new(2);
static LAST_TICK_MS: AtomicU64 = AtomicU64::new(0);

/// Where one player's rumble goes.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Target {
    /// The player has no controller (or one without force feedback): nothing.
    #[default]
    None,
    /// The Pocket's vibration motor (`Haptics::open`).
    Motor,
    /// A controller's own event node.
    Node(String),
}

static TARGETS: Mutex<[Target; PORTS]> = Mutex::new([Target::Motor, Target::None, Target::None, Target::None]);

/// Which device each player's rumble goes to (`players::Inputs` after the seats changed). A rumble that is on moves
/// with its player.
pub fn set_targets(targets: [Target; PORTS]) {
    {
        let mut t = TARGETS.lock().unwrap_or_else(|e| e.into_inner());
        if *t == targets {
            return;
        }
        *t = targets;
    }
    if SENT.iter().any(|s| s.load(Ordering::Relaxed) > 0) {
        send(Cmd::Retarget);
    }
}

fn targets() -> [Target; PORTS] {
    TARGETS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

enum Cmd {
    /// Rumble this player at this magnitude (already scaled) until told otherwise.
    Level { port: usize, magnitude: u16 },
    /// One short burst of the Pocket's motor.
    Pulse {
        ms: u16,
        magnitude: u16,
    },
    Stop,
    /// `set_targets` moved players to other devices.
    Retarget,
}

fn worker() -> &'static Mutex<Sender<Cmd>> {
    static W: OnceLock<Mutex<Sender<Cmd>>> = OnceLock::new();
    W.get_or_init(|| {
        let (tx, rx) = channel();
        std::thread::Builder::new().name("rumble".into()).spawn(move || run_worker(rx)).ok();
        Mutex::new(tx)
    })
}

fn send(cmd: Cmd) {
    let _ = worker().lock().unwrap_or_else(|e| e.into_inner()).send(cmd);
}

/// The strength setting of the game that runs (from its settings, `Extras` applies it).
pub fn set_strength(s: Strength) {
    STRENGTH.store(s.to_u8(), Ordering::Relaxed);
    if s == Strength::Off {
        stop();
    } else {
        // A rumble that is already on follows the new strength.
        for port in 0..PORTS {
            update_level(port);
        }
    }
}

/// The strength games rumble with now: the game's own, or Off while Game rumble is off for every game.
pub fn strength() -> Strength {
    effective(Strength::from_u8(STRENGTH.load(Ordering::Relaxed)), games_rumble())
}

/// A game's Rumble choice under the switch for every game: Off wins (28.11.: off means off, also for a game
/// whose own row says High).
pub fn effective(game: Strength, games_on: bool) -> Strength {
    if games_on { game } else { Strength::Off }
}

/// Whether games may rumble at all (`GAMES`).
pub fn games_rumble() -> bool {
    GAMES.load(Ordering::Relaxed)
}

/// Game rumble for every game, in memory only (the pause menu and `pad_bridge`; the file is pocket-ui's): off stops a
/// rumble that is on, on lets the next request through at the game's strength.
pub fn set_games_rumble_live(on: bool) {
    GAMES.store(on, Ordering::Relaxed);
    if on {
        for port in 0..PORTS {
            update_level(port);
        }
    } else {
        stop();
    }
}

fn update_level(port: usize) {
    let raw = STRONG[port].load(Ordering::Relaxed).max(WEAK[port].load(Ordering::Relaxed));
    let level = scaled(raw, strength());
    if SENT[port].swap(level, Ordering::Relaxed) != level {
        send(Cmd::Level { port, magnitude: level });
    }
}

/// A core's request for player `port`: `effect` 0 is the strong motor, 1 the weak one; the Mini V2 has one motor
/// (and we drive a pad's two together), so the stronger of the two counts.
pub(crate) fn core_rumble(port: usize, effect: c_uint, strength: u16) {
    if port >= PORTS {
        return;
    }
    #[cfg(target_os = "android")]
    {
        static FIRST: AtomicBool = AtomicBool::new(true);
        if strength > 0 && FIRST.swap(false, Ordering::Relaxed) {
            dev::log(&format!("first request: port {port} effect {effect} strength {strength}, setting {:?}", self::strength()));
        }
    }
    match effect {
        0 => STRONG[port].store(strength, Ordering::Relaxed),
        _ => WEAK[port].store(strength, Ordering::Relaxed),
    }
    update_level(port);
}

/// Every motor off now (menu opened, game ended).
pub fn stop() {
    let mut was_on = false;
    for port in 0..PORTS {
        STRONG[port].store(0, Ordering::Relaxed);
        WEAK[port].store(0, Ordering::Relaxed);
        was_on |= SENT[port].swap(0, Ordering::Relaxed) != 0;
    }
    if was_on {
        send(Cmd::Stop);
    }
}

// ---- libretro ------------------------------------------------------------------------------------------

#[repr(C)]
struct RumbleInterface {
    set_rumble_state: unsafe extern "C" fn(port: c_uint, effect: c_uint, strength: u16) -> bool,
}

unsafe extern "C" fn set_rumble_state(port: c_uint, effect: c_uint, strength: u16) -> bool {
    core_rumble(port as usize, effect, strength);
    true
}

/// Answers `GET_RUMBLE_INTERFACE`; None for every other command.
///
/// # Safety
/// `data` is the pointer the core passed to its environment callback.
pub unsafe fn environment(cmd: c_uint, data: *mut c_void) -> Option<bool> {
    if cmd != ENV_GET_RUMBLE_INTERFACE {
        return None;
    }
    if !data.is_null() {
        (*(data as *mut RumbleInterface)).set_rumble_state = set_rumble_state;
    }
    #[cfg(target_os = "android")]
    dev::log("interface handed to the core");
    Some(true)
}

// ---- menu haptics --------------------------------------------------------------------------------------

/// A tick of the menus: this long, this strong (of 65535). Felt, not heard; tune on the device with
/// `POCKET_HAPTIC_TICK=<ms>,<strength>`.
const TICK_MS: u16 = 22;
const TICK_STRENGTH: u16 = 36000;
/// Menus repeat at about 14 Hz when a direction is held; ticks keep at least this much apart.
const TICK_GAP_MS: u64 = 55;

fn tick_params() -> (u16, u16) {
    static P: OnceLock<(u16, u16)> = OnceLock::new();
    *P.get_or_init(|| {
        std::env::var("POCKET_HAPTIC_TICK")
            .ok()
            .and_then(|v| {
                let (a, b) = v.split_once(',')?;
                Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
            })
            .unwrap_or_else(|| tick_default(dark_os()))
    })
}

/// ERM motor hosts (dArkOS and BaseOS H700 PWM rumble).
fn dark_os() -> bool {
    #[cfg(feature = "brick")]
    return crate::darkos::host() || crate::baseos::host();
    #[cfg(not(feature = "brick"))]
    false
}

/// A tick when nothing tunes it: the Mini V2's haptics chip feels 22 ms at 55 %. dArkOS's pads drive a plain motor
/// through a PWM (`singleadcjoy.c` on the RG353M and the other RK3566 boards, `odroidgo3_joypad` on the RK3326 ones: FF_RUMBLE,
/// the strong channel sets the duty cycle): at 55 % for 22 ms it doesn't spin up, and a dArkOS player with an RG353M felt
/// nothing with Haptics on (21.11.2026). There the tick is a full-power pulse, a little longer than the Brick's medium one
/// (its motor is a pin, on or off: `brick_hw::pulse_ms`).
fn tick_default(dark_os: bool) -> (u16, u16) {
    if dark_os {
        (DARKOS_TICK_MS, u16::MAX)
    } else {
        (TICK_MS, TICK_STRENGTH)
    }
}

const DARKOS_TICK_MS: u16 = 30;

/// `<data>/haptics.json`: the menu ticks and Game rumble.
pub fn haptics_file(data_dir: &std::path::Path) -> std::path::PathBuf {
    data_dir.join("haptics.json")
}

/// Reads the menu haptics choice (`<data>/haptics.json`, `{"menu": true, "step": 2}`); off when there is no file. `step` is the
/// Brick's strength (1 low, 2 medium, 3 high); a file without it means medium.
#[cfg(not(feature = "brick"))]
pub fn load_menu_haptics(data_dir: &std::path::Path) -> bool {
    let v = read_haptics(data_dir);
    let on = v.as_ref().and_then(|v| v["menu"].as_bool()).unwrap_or(false);
    MENU.store(on, Ordering::Relaxed);
    GAMES.store(games_in(v.as_ref()), Ordering::Relaxed);
    on
}

fn read_haptics(data_dir: &std::path::Path) -> Option<serde_json::Value> {
    std::fs::read(haptics_file(data_dir)).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
}

/// Game rumble as the file says: on unless it says `"games": false` (no file, an old file or a damaged one: on, as before).
fn games_in(v: Option<&serde_json::Value>) -> bool {
    v.and_then(|v| v["games"].as_bool()).unwrap_or(true)
}

/// Game rumble for every game as `haptics.json` in `data_dir` says, for a process that only reads it (pocket-core, the
/// Android player): sets the switch and gives it back.
pub fn load_games_rumble(data_dir: &std::path::Path) -> bool {
    let on = games_in(read_haptics(data_dir).as_ref());
    set_games_rumble_live(on);
    on
}

/// Game rumble as `haptics.json` in `data_dir` says, nothing switched.
pub fn games_rumble_in(data_dir: &std::path::Path) -> bool {
    games_in(read_haptics(data_dir).as_ref())
}

/// Game rumble in Android's player: the handheld view's choice when it started the game (`android_handheld::launch_settings`
/// hands it as `games_rumble`), else the app's own `haptics.json` in `files` (a game from the Mobile view; no file: on).
pub fn player_games_rumble(prefs: &serde_json::Value, files: &std::path::Path) -> bool {
    prefs["games_rumble"].as_bool().unwrap_or_else(|| games_rumble_in(files))
}

/// Switches Game rumble for every game and remembers it, menu haptics untouched.
pub fn set_games_rumble(data_dir: &std::path::Path, on: bool) {
    set_games_rumble_live(on);
    save_haptics(data_dir);
}

/// Writes the switches as they are in memory now: for a thread started after a change (the pause menu).
/// Whichever thread writes last writes the newest state, so a slow one never brings back an older choice.
pub fn save_haptics_now(data_dir: &std::path::Path) {
    save_haptics(data_dir);
}

/// `haptics.json` with these choices over what the file held (`old`): keys this build doesn't set stay, so a build without
/// the Brick's strength keeps a Brick's `step` (`step`: Some only on the Brick).
fn haptics_json_of(old: Option<serde_json::Value>, menu: bool, step: Option<u8>, games: bool) -> String {
    let mut v = old.filter(|v| v.is_object()).unwrap_or_else(|| serde_json::json!({}));
    v["menu"] = menu.into();
    if let Some(n) = step {
        v["step"] = n.into();
    }
    v["games"] = games.into();
    format!("{v}\n")
}

/// One writer at a time, each with the memory of the moment it writes (`save_haptics_now`).
static SAVING: Mutex<()> = Mutex::new(());

fn save_haptics(data_dir: &std::path::Path) {
    let _one = SAVING.lock().unwrap_or_else(|e| e.into_inner());
    #[cfg(feature = "brick")]
    let step = Some(MENU_STEP.load(Ordering::Relaxed));
    #[cfg(not(feature = "brick"))]
    let step = None;
    let json = haptics_json_of(read_haptics(data_dir), menu_haptics(), step, games_rumble());
    let _ = crate::fsutil::write_atomic(&haptics_file(data_dir), json.as_bytes());
}

#[cfg(feature = "brick")]
pub fn load_menu_haptics(data_dir: &std::path::Path) -> bool {
    let v = read_haptics(data_dir);
    let on = v.as_ref().and_then(|v| v["menu"].as_bool()).unwrap_or(false);
    let step = v.as_ref().and_then(|v| v["step"].as_u64()).map_or(2, |n| n.clamp(1, 3) as u8);
    MENU.store(on, Ordering::Relaxed);
    MENU_STEP.store(step, Ordering::Relaxed);
    GAMES.store(games_in(v.as_ref()), Ordering::Relaxed);
    on
}

pub fn menu_haptics() -> bool {
    MENU.load(Ordering::Relaxed)
}

/// The menu ticks' strength: 0 off, else 1 low, 2 medium, 3 high.
#[cfg(feature = "brick")]
pub fn menu_step() -> u8 {
    if menu_haptics() { MENU_STEP.load(Ordering::Relaxed) } else { 0 }
}


/// Switches the menu ticks and remembers the choice. A tick confirms "on".
#[cfg(not(feature = "brick"))]
pub fn set_menu_haptics(data_dir: &std::path::Path, on: bool) {
    MENU.store(on, Ordering::Relaxed);
    save_haptics(data_dir);
    if on {
        tick();
    }
}

#[cfg(feature = "brick")]
pub fn set_menu_haptics(data_dir: &std::path::Path, on: bool) {
    MENU.store(on, Ordering::Relaxed);
    save_haptics(data_dir);
    if on {
        tick();
    }
}

/// Off, Low, Medium, High as one setting (the Brick's Settings row goes round them): `step` 0 is off. A tick shows the new strength.
#[cfg(feature = "brick")]
pub fn set_menu_step(data_dir: &std::path::Path, step: u8) {
    if step > 0 {
        MENU_STEP.store(step.min(3), Ordering::Relaxed);
    }
    MENU.store(step > 0, Ordering::Relaxed);
    save_haptics(data_dir);
    // Let the new strength be felt at once, whatever the gap since the last tick.
    LAST_TICK_MS.store(0, Ordering::Relaxed);
    tick();
}

/// Whether `look_for_motor` found something to vibrate: 0 not looked yet, 1 found, 2 nothing.
static MOTOR_FOUND: AtomicU8 = AtomicU8::new(0);

/// What `look_for_motor` found: `None` until it has looked.
pub fn motor_found() -> Option<bool> {
    match MOTOR_FOUND.load(Ordering::Relaxed) {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    }
}

/// Hosts where the Haptics rows are there only with a motor: dArkOS and BaseOS run on handhelds that have
/// none. pocket-ui looks for it at the start (`look_for_motor`).
#[cfg(feature = "brick")]
pub fn motor_decides() -> bool {
    crate::darkos::host() || crate::card_host::here()
}

/// Looks once, on a thread of its own, for the device the menu ticks and port 0 would rumble (`Haptics::open`, the
/// worker's choice). For a handheld whose kernel may have no motor at all (the dArkOS port: `darkos::hides` leaves out
/// Haptics then). Opening and closing the event nodes takes the kernel up to 45 ms each: never on the UI thread.
pub fn look_for_motor() {
    if MOTOR_FOUND.load(Ordering::Relaxed) != 0 {
        return;
    }
    let _ = std::thread::Builder::new().name("rumble-probe".into()).spawn(|| {
        let found = Haptics::open();
        match found.as_ref() {
            Some(h) => eprintln!("[rumble] motor: {} ({}), {:?}", h.name, h.path, h.kind),
            None => eprintln!("[rumble] motor: no force-feedback device on this handheld"),
        }
        MOTOR_FOUND.store(if found.is_some() { 1 } else { 2 }, Ordering::Relaxed);
    });
}

/// The menu moved: a very short, soft buzz, if menu haptics are on.
pub fn tick() {
    if !menu_haptics() {
        return;
    }
    static START: OnceLock<Instant> = OnceLock::new();
    // Offset by a second so that 0 means "no tick yet".
    let now = START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1000;
    if now < LAST_TICK_MS.load(Ordering::Relaxed) + TICK_GAP_MS {
        return;
    }
    LAST_TICK_MS.store(now, Ordering::Relaxed);
    let (ms, magnitude) = tick_params();
    // The Brick's motor has no known strength scale yet: the pulse is as long as the setting says (`brick_hw::pulse_ms`).
    #[cfg(feature = "brick")]
    if crate::device::brick() {
        send(Cmd::Pulse { ms: crate::brick_hw::pulse_ms(menu_step()), magnitude: 65535 });
        return;
    }
    send(Cmd::Pulse { ms, magnitude });
}

// ---- the evdev side -------------------------------------------------------------------------------------

const EV_FF: u16 = 0x15;
const FF_RUMBLE: u16 = 0x50;
const FF_PERIODIC: u16 = 0x51;
const FF_CONSTANT: u16 = 0x52;
const FF_SINE: u16 = 0x5a;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const FF_MAX: usize = 0x7f;

/// A play request this short is a pulse (a menu tick): the Brick's motor is timed by the worker, not by the driver.
#[cfg(feature = "brick")]
const PULSE_MAX_MS: u16 = 200;

/// A play request lasts this long; the worker renews it while the rumble is on.
const LEASE_MS: u16 = 1500;
const RENEW: Duration = Duration::from_millis(1000);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Rumble,
    Periodic,
    Constant,
}

/// `struct ff_effect` for 64-bit Linux, 48 bytes: `type`, `id`, `direction`, trigger, replay
/// (`length`, `delay`) and then the union at offset 16.
pub fn effect_bytes(kind: Kind, id: i16, magnitude: u16, ms: u16) -> [u8; 48] {
    let mut b = [0u8; 48];
    let put16 = |b: &mut [u8; 48], at: usize, v: u16| b[at..at + 2].copy_from_slice(&v.to_ne_bytes());
    put16(&mut b, 2, id as u16);
    put16(&mut b, 10, ms);
    let half = (magnitude >> 1).min(0x7fff);
    match kind {
        Kind::Rumble => {
            put16(&mut b, 0, FF_RUMBLE);
            // One motor: it is driven by the strong channel, the weak one follows it.
            put16(&mut b, 16, magnitude);
            put16(&mut b, 18, magnitude);
        }
        Kind::Periodic => {
            put16(&mut b, 0, FF_PERIODIC);
            put16(&mut b, 16, FF_SINE);
            put16(&mut b, 18, 40); // period in ms
            put16(&mut b, 20, half);
        }
        Kind::Constant => {
            put16(&mut b, 0, FF_CONSTANT);
            put16(&mut b, 16, half);
        }
    }
    b
}

/// `struct input_event` with an EV_FF type: play (`value` 1) or stop (0) effect `id`.
pub fn play_event(id: i16, value: i32) -> [u8; 24] {
    let mut b = [0u8; 24];
    b[16..18].copy_from_slice(&EV_FF.to_ne_bytes());
    b[18..20].copy_from_slice(&(id as u16).to_ne_bytes());
    b[20..24].copy_from_slice(&value.to_ne_bytes());
    b
}

#[cfg(target_os = "linux")]
mod dev {
    use super::*;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    /// `_IOC(dir, 'E', nr, size)`.
    const fn eio(dir: u32, nr: u32, size: u32) -> libc::c_ulong {
        ((dir << 30) | (size << 16) | ((b'E' as u32) << 8) | nr) as libc::c_ulong
    }
    const EVIOCSFF: libc::c_ulong = eio(1, 0x80, 48);
    const EVIOCRMFF: libc::c_ulong = eio(1, 0x81, 4);
    const fn eviocgbit(ev: u32, len: u32) -> libc::c_ulong {
        eio(2, 0x20 + ev, len)
    }
    const fn eviocgname(len: u32) -> libc::c_ulong {
        eio(2, 0x06, len)
    }

    pub struct Haptics {
        /// The evdev node; None for the Brick's sysfs motor.
        #[cfg(feature = "brick")]
        fd: Option<OwnedFd>,
        #[cfg(not(feature = "brick"))]
        fd: OwnedFd,
        #[cfg(feature = "brick")]
        motor: Option<crate::brick_hw::Motor>,
        pub kind: Kind,
        pub name: String,
        pub path: String,
        id: i16,
    }

    fn open_rw(path: &str) -> Option<OwnedFd> {
        let c = std::ffi::CString::new(path).ok()?;
        let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDWR | libc::O_NONBLOCK | libc::O_CLOEXEC) };
        (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
    }

    fn probe(path: &str) -> Option<(OwnedFd, Kind, String)> {
        let fd = open_rw(path)?;
        let mut bits = [0u8; FF_MAX / 8 + 1];
        if unsafe { libc::ioctl(fd.as_raw_fd(), eviocgbit(EV_FF as u32, bits.len() as u32), bits.as_mut_ptr()) } < 0 {
            return None;
        }
        let has = |code: u16| bits[code as usize / 8] & (1 << (code % 8)) != 0;
        let kind = if has(FF_RUMBLE) {
            Kind::Rumble
        } else if has(FF_PERIODIC) && has(FF_SINE) {
            Kind::Periodic
        } else if has(FF_CONSTANT) {
            Kind::Constant
        } else {
            return None;
        };
        let mut name = [0u8; 128];
        let n = unsafe { libc::ioctl(fd.as_raw_fd(), eviocgname(name.len() as u32), name.as_mut_ptr()) };
        let name = if n > 0 {
            String::from_utf8_lossy(&name[..(n as usize - 1).min(name.len())]).into_owned()
        } else {
            String::new()
        };
        if name == crate::pad::bridge::NAME { return None; }
        Some((fd, kind, name))
    }

    /// Rank of a device name: built-in haptics motor first (including H700 ANBERNIC-keys), then pads.
    pub(super) fn rank(name: &str) -> u8 {
        let n = name.to_ascii_lowercase();
        if n.contains("haptic") || n.contains("vibra") || n == "anbernic-keys" {
            0
        } else if n.contains("pad") || n.contains("controller") || n.contains("dualsense") || n.contains("gamepad") {
            1
        } else {
            2
        }
    }

    impl Haptics {
        pub fn open() -> Option<Haptics> {
            Self::open_excluding(&[])
        }

        /// The device at `path` (a player's controller), if it has force feedback.
        #[cfg(not(feature = "brick"))]
        pub fn open_at(path: &str) -> Option<Haptics> {
            probe(path).map(|(fd, kind, name)| Haptics { fd, kind, name, path: path.to_string(), id: -1 })
        }

        #[cfg(feature = "brick")]
        pub fn open_at(path: &str) -> Option<Haptics> {
            probe(path).map(|(fd, kind, name)| Haptics { fd: Some(fd), #[cfg(feature = "brick")] motor: None, kind, name, path: path.to_string(), id: -1 })
        }

        /// The Pocket's motor, not one of `exclude` (the controllers other players rumble).
        #[cfg(not(feature = "brick"))]
        pub fn open_excluding(exclude: &[String]) -> Option<Haptics> {
            let mut paths: Vec<String> = match std::env::var("POCKET_RUMBLE_DEVICE") {
                Ok(p) if !p.is_empty() => vec![p],
                _ => std::fs::read_dir("/dev/input")
                    .ok()?
                    .flatten()
                    .map(|e| e.path().to_string_lossy().into_owned())
                    .filter(|p| p.contains("/event") && !exclude.contains(p))
                    .collect(),
            };
            paths.sort();
            let mut best: Option<(u8, String, OwnedFd, Kind, String)> = None;
            for p in paths {
                if let Some((fd, kind, name)) = probe(&p) {
                    let r = rank(&name);
                    if best.as_ref().is_none_or(|b| r < b.0) {
                        best = Some((r, p, fd, kind, name));
                    }
                }
            }
            best.map(|(_, path, fd, kind, name)| Haptics { fd, kind, name, path, id: -1 })
        }

        #[cfg(feature = "brick")]
        pub fn open_excluding(exclude: &[String]) -> Option<Haptics> {
            let mut paths: Vec<String> = match std::env::var("POCKET_RUMBLE_DEVICE") {
                Ok(p) if !p.is_empty() => vec![p],
                _ => std::fs::read_dir("/dev/input")
                    .ok()?
                    .flatten()
                    .map(|e| e.path().to_string_lossy().into_owned())
                    .filter(|p| p.contains("/event") && !exclude.contains(p))
                    .collect(),
            };
            paths.sort();
            let mut best: Option<(u8, String, OwnedFd, Kind, String)> = None;
            for p in paths {
                if let Some((fd, kind, name)) = probe(&p) {
                    let r = rank(&name);
                    if best.as_ref().is_none_or(|b| r < b.0) {
                        best = Some((r, p, fd, kind, name));
                    }
                }
            }
            best.map(|(_, path, fd, kind, name)| Haptics { fd: Some(fd), #[cfg(feature = "brick")] motor: None, kind, name, path, id: -1 })
        }

        /// The Brick's motor (gpio227, docs/TRIMUI-BRICK-HW.md); None when the pin is not there.
        #[cfg(feature = "brick")]
        pub fn open_brick() -> Option<Haptics> {
            crate::brick_hw::Motor::system().map(|m| Haptics { fd: None, motor: Some(m), kind: Kind::Rumble, name: "Brick motor".into(), path: "gpio227".into(), id: -1 })
        }

        /// Uploads the effect (updating the one already there) and starts it.
        #[cfg(not(feature = "brick"))]
        pub fn play(&mut self, magnitude: u16, ms: u16) -> bool {
            let mut eff = effect_bytes(self.kind, self.id, magnitude, ms);
            if unsafe { libc::ioctl(self.fd.as_raw_fd(), EVIOCSFF, eff.as_mut_ptr()) } < 0 {
                // The driver may have lost it (device reset): ask for a new one next time.
                self.id = -1;
                return false;
            }
            self.id = i16::from_ne_bytes([eff[2], eff[3]]);
            self.write(1)
        }

        #[cfg(feature = "brick")]
        pub fn play(&mut self, magnitude: u16, ms: u16) -> bool {
            #[cfg(feature = "brick")]
            if let Some(m) = self.motor.as_mut() {
                // A pulse (a menu tick) is over before this returns; a lease stays on until the worker renews or stops it.
                let ok = m.on(magnitude);
                if ms <= PULSE_MAX_MS {
                    std::thread::sleep(Duration::from_millis(ms as u64));
                    m.off();
                }
                return ok;
            }
            let Some(raw) = self.fd.as_ref().map(|f| f.as_raw_fd()) else { return false };
            let mut eff = effect_bytes(self.kind, self.id, magnitude, ms);
            if unsafe { libc::ioctl(raw, EVIOCSFF, eff.as_mut_ptr()) } < 0 {
                // The driver may have lost it (device reset): ask for a new one next time.
                self.id = -1;
                return false;
            }
            self.id = i16::from_ne_bytes([eff[2], eff[3]]);
            self.write(1)
        }

        pub fn stop(&mut self) {
            #[cfg(feature = "brick")]
            if let Some(m) = self.motor.as_mut() {
                m.off();
                return;
            }
            if self.id >= 0 {
                self.write(0);
            }
        }

        #[cfg(not(feature = "brick"))]
        fn write(&self, value: i32) -> bool {
            let ev = play_event(self.id, value);
            unsafe { libc::write(self.fd.as_raw_fd(), ev.as_ptr() as *const c_void, ev.len()) == ev.len() as isize }
        }

        #[cfg(feature = "brick")]
        fn write(&self, value: i32) -> bool {
            let Some(fd) = self.fd.as_ref() else { return false };
            let ev = play_event(self.id, value);
            unsafe { libc::write(fd.as_raw_fd(), ev.as_ptr() as *const c_void, ev.len()) == ev.len() as isize }
        }
    }

    impl Drop for Haptics {
        #[cfg(not(feature = "brick"))]
        fn drop(&mut self) {
            if self.id >= 0 {
                let id = self.id as libc::c_int;
                unsafe { libc::ioctl(self.fd.as_raw_fd(), EVIOCRMFF, id as libc::c_ulong) };
            }
        }

        #[cfg(feature = "brick")]
        fn drop(&mut self) {
            if let (true, Some(fd)) = (self.id >= 0, self.fd.as_ref()) {
                let id = self.id as libc::c_int;
                unsafe { libc::ioctl(fd.as_raw_fd(), EVIOCRMFF, id as libc::c_ulong) };
            }
        }
    }
}

/// Android's player: the vibration goes through the Activity (`PlayerActivity.rumble`): a controller's own vibrator (its
/// `InputDevice` id as the target), the handheld's (a built-in pad without one of its own, and `motor`). A rumble is a
/// one-shot of the lease's length that the worker renews, as on Linux, so a player that ends leaves nothing running.
#[cfg(target_os = "android")]
mod dev {
    use super::*;
    pub struct Haptics {
        pub kind: Kind,
        pub name: String,
        pub path: String,
    }
    /// A line in logcat (`player rumble …`): the device found, a refusal, the first rumble, so a game that should shake and
    /// doesn't can be traced on the handheld.
    pub fn log(line: &str) {
        crate::platform::audio_backend::log_line(4, &format!("player rumble {line}"));
    }
    fn call(target: &str, magnitude: u16, ms: u16) -> Result<(), String> {
        let said = crate::platform::android::strings("rumble", &[target, &magnitude.to_string(), &ms.to_string()])?;
        if said.is_empty() { Ok(()) } else { Err(said) }
    }
    impl Haptics {
        pub fn open() -> Option<Haptics> {
            Self::open_at("motor")
        }
        pub fn open_at(target: &str) -> Option<Haptics> {
            match call(target, 0, 0) {
                Ok(()) => {
                    log(&format!("{target}: a vibrator"));
                    Some(Haptics { kind: Kind::Rumble, name: "Android vibrator".into(), path: target.into() })
                }
                Err(e) => {
                    log(&format!("{target}: {e}"));
                    None
                }
            }
        }
        pub fn open_excluding(_: &[String]) -> Option<Haptics> {
            Self::open()
        }
        pub fn play(&mut self, magnitude: u16, ms: u16) -> bool {
            match call(&self.path, magnitude, ms) {
                Ok(()) => true,
                Err(e) => {
                    log(&format!("{}: {e}", self.path));
                    false
                }
            }
        }
        pub fn stop(&mut self) {
            let _ = call(&self.path, 0, 0);
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
mod dev {
    use super::*;
    pub struct Haptics {
        pub kind: Kind,
        pub name: String,
        pub path: String,
    }
    impl Haptics {
        pub fn open() -> Option<Haptics> {
            None
        }
        pub fn open_at(_: &str) -> Option<Haptics> {
            None
        }
        pub fn open_excluding(_: &[String]) -> Option<Haptics> {
            None
        }
        pub fn play(&mut self, _: u16, _: u16) -> bool {
            false
        }
        pub fn stop(&mut self) {}
    }
}

pub use dev::Haptics;

/// One device the worker has open (or looked for in vain), by what it is for.
struct Dev {
    target: Target,
    haptics: Option<Haptics>,
    tried: Instant,
}

/// The device of `target`, opened when first needed; a missing one is looked for again after a few seconds.
fn device<'a>(devs: &'a mut Vec<Dev>, target: &Target) -> Option<&'a mut Haptics> {
    if *target == Target::None {
        return None;
    }
    let at = match devs.iter().position(|d| d.target == *target) {
        Some(i) if devs[i].haptics.is_none() && devs[i].tried.elapsed() > Duration::from_secs(5) => {
            devs.remove(i);
            None
        }
        found => found,
    };
    let at = at.unwrap_or_else(|| {
        // The motor is never one of the controllers the other players have.
        let others: Vec<String> = targets().iter().filter_map(|t| if let Target::Node(n) = t { Some(n.clone()) } else { None }).collect();
        let haptics = match target {
            #[cfg(feature = "brick")]
            Target::Motor if crate::device::brick() => Haptics::open_brick(),
            Target::Motor => Haptics::open_excluding(&others),
            Target::Node(path) => Haptics::open_at(path),
            Target::None => None,
        };
        match haptics.as_ref() {
            Some(h) => eprintln!("[rumble] {:?}: {} ({}), {:?}", target, h.name, h.path, h.kind),
            None => eprintln!("[rumble] {target:?}: no force-feedback device"),
        }
        devs.push(Dev { target: target.clone(), haptics, tried: Instant::now() });
        devs.len() - 1
    });
    devs[at].haptics.as_mut()
}

fn run_worker(rx: std::sync::mpsc::Receiver<Cmd>) {
    let mut devs: Vec<Dev> = Vec::new();
    // Each player's level, and the device it is playing on.
    let mut level = [0u16; PORTS];
    let mut on: [Target; PORTS] = Default::default();
    loop {
        let cmd = if level.iter().any(|l| *l > 0) {
            match rx.recv_timeout(RENEW) {
                Ok(c) => Some(c),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match rx.recv() {
                Ok(c) => Some(c),
                Err(_) => break,
            }
        };
        match cmd {
            Some(Cmd::Level { port, magnitude }) => {
                level[port] = magnitude;
                if magnitude == 0 {
                    if let Some(h) = device(&mut devs, &on[port]) {
                        h.stop();
                    }
                } else {
                    on[port] = targets()[port].clone();
                    if let Some(h) = device(&mut devs, &on[port]) {
                        h.play(magnitude, LEASE_MS);
                    }
                }
            }
            Some(Cmd::Pulse { ms, magnitude }) => {
                if let Some(h) = device(&mut devs, &Target::Motor) {
                    h.play(magnitude, ms);
                }
            }
            Some(Cmd::Stop) => {
                level = [0; PORTS];
                for d in devs.iter_mut() {
                    if let Some(h) = d.haptics.as_mut() {
                        h.stop();
                    }
                }
            }
            // Players moved to other controllers: what rumbles stops where it was and goes on where it is now; devices
            // nobody uses any more are closed (which also erases their effect).
            Some(Cmd::Retarget) => {
                let now = targets();
                for port in 0..PORTS {
                    if level[port] > 0 && on[port] != now[port] {
                        if let Some(h) = device(&mut devs, &on[port]) {
                            h.stop();
                        }
                        on[port] = now[port].clone();
                        if let Some(h) = device(&mut devs, &on[port]) {
                            h.play(level[port], LEASE_MS);
                        }
                    }
                }
                devs.retain(|d| d.target == Target::Motor || now.contains(&d.target));
            }
            // The lease is about to run out while a rumble is still on.
            None => {
                for port in 0..PORTS {
                    if level[port] > 0 {
                        if let Some(h) = device(&mut devs, &on[port]) {
                            h.play(level[port], LEASE_MS);
                        }
                    }
                }
            }
        }
    }
}

/// `pocket-core --rumble-test [ms]`: goes through the same path a core's rumble takes, so the motor can be
/// checked without a game. Reports the device it found. Returns the exit code.
pub fn selftest(args: &[String]) -> i32 {
    let hold: u64 = args.first().and_then(|a| a.parse().ok()).unwrap_or(700);
    #[cfg(feature = "brick")]
    let found = if crate::device::brick() { Haptics::open_brick() } else { Haptics::open() };
    #[cfg(not(feature = "brick"))]
    let found = Haptics::open();
    match &found {
        Some(h) => println!("device {} ({}), effect {:?}", h.name, h.path, h.kind),
        None => {
            println!("no force-feedback device found");
            return 1;
        }
    }
    drop(found);
    let mut iface = RumbleInterface { set_rumble_state };
    unsafe { environment(ENV_GET_RUMBLE_INTERFACE, &mut iface as *mut RumbleInterface as *mut c_void) };
    let wait = |ms: u64| std::thread::sleep(Duration::from_millis(ms));
    for s in [Strength::Low, Strength::Medium, Strength::High] {
        set_strength(s);
        println!("core rumble 65535 at {s:?} for {hold} ms");
        unsafe { (iface.set_rumble_state)(0, 0, 65535) };
        wait(hold);
        unsafe { (iface.set_rumble_state)(0, 0, 0) };
        wait(500);
    }
    set_strength(Strength::Medium);
    println!("weak motor only, 30000");
    unsafe { (iface.set_rumble_state)(0, 1, 30000) };
    wait(hold);
    stop();
    wait(400);
    MENU.store(true, Ordering::Relaxed);
    println!("5 menu ticks");
    for _ in 0..5 {
        tick();
        wait(300);
    }
    wait(200);
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    /// The Haptics rows go where the look at the start found nothing to vibrate, and stay until it has looked.
    #[cfg(all(target_os = "linux", feature = "brick"))]
    #[test]
    fn haptics_need_a_motor() {
        crate::hosts::check_hosts_with(|cmd, _| { cmd.env("POCKET_RUMBLE_DEVICE", "/nonexistent/motor"); }, |h| {
            let hidden = || ["haptics", "game_rumble"].map(|k| crate::device::hides(k, true, false));
            assert_eq!(hidden(), [false; 2], "not looked yet");
            let decides = crate::rumble::motor_decides();
            if decides { crate::rumble::look_for_motor(); }
            let limit = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while decides && crate::rumble::motor_found().is_none() {
                assert!(std::time::Instant::now() < limit, "the look for a motor never ended");
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            assert_eq!(hidden(), [matches!(h, "baseos" | "darkos"); 2]);
        });
    }

    /// A dArkOS player with an RG353M (0.6.0, 21.11.2026): Haptics on, and the menus never shook. dArkOS's RK3566 pad
    /// (`singleadcjoy.c`) offers FF_RUMBLE and sets its motor's PWM from the strong channel alone; the tick was the Mini V2's,
    /// 22 ms at 55 %, too little for a plain motor to spin up. Missed because the tick was tuned on one device and only its
    /// bytes were tested, never what it is on another motor. On dArkOS: full power on the strong channel, at least as long as
    /// the Brick's medium pulse (its plain motor, `brick_hw::pulse_ms`); elsewhere as it was.
    #[test]
    fn the_menu_tick_on_dark_os_is_a_full_power_pulse_on_the_strong_channel() {
        let (ms, magnitude) = tick_default(true);
        assert_eq!(magnitude, u16::MAX);
        assert!((22..=40).contains(&ms), "{ms} ms");
        #[cfg(feature = "brick")]
        assert!(ms >= crate::brick_hw::pulse_ms(2), "{ms} ms: shorter than the Brick's medium pulse");
        let b = effect_bytes(Kind::Rumble, -1, magnitude, ms);
        assert_eq!(u16::from_ne_bytes([b[16], b[17]]), u16::MAX, "the strong channel, the one the driver reads");
        assert_eq!(u16::from_ne_bytes([b[10], b[11]]), ms, "the replay length: ff-memless stops it");
        assert_eq!(tick_default(false), (TICK_MS, TICK_STRENGTH), "the Mini V2 keeps its tick");
    }

    #[test]
    fn strength_scales_the_cores_request() {
        assert_eq!(scaled(65535, Strength::Off), 0);
        assert_eq!(scaled(65535, Strength::High), 65535);
        assert!(scaled(65535, Strength::Low) < scaled(65535, Strength::Medium));
        assert!(scaled(65535, Strength::Medium) < scaled(65535, Strength::High));
        assert_eq!(scaled(0, Strength::High), 0);
        assert_eq!(Strength::parse("low"), Strength::Low);
        assert_eq!(Strength::parse("nonsense"), Strength::Medium);
    }

    #[test]
    fn rumble_effect_has_the_kernels_layout() {
        let b = effect_bytes(Kind::Rumble, -1, 0x1234, 1500);
        assert_eq!(u16::from_ne_bytes([b[0], b[1]]), 0x50);
        assert_eq!(i16::from_ne_bytes([b[2], b[3]]), -1);
        assert_eq!(u16::from_ne_bytes([b[10], b[11]]), 1500, "replay.length");
        assert_eq!(u16::from_ne_bytes([b[16], b[17]]), 0x1234, "strong");
        assert_eq!(u16::from_ne_bytes([b[18], b[19]]), 0x1234, "weak");
    }

    #[test]
    fn periodic_and_constant_use_signed_magnitudes() {
        let p = effect_bytes(Kind::Periodic, 3, 65535, 20);
        assert_eq!(u16::from_ne_bytes([p[0], p[1]]), 0x51);
        assert_eq!(u16::from_ne_bytes([p[16], p[17]]), 0x5a, "sine");
        assert_eq!(i16::from_ne_bytes([p[20], p[21]]), 32767);
        let c = effect_bytes(Kind::Constant, 0, 1000, 20);
        assert_eq!(u16::from_ne_bytes([c[0], c[1]]), 0x52);
        assert_eq!(i16::from_ne_bytes([c[16], c[17]]), 500);
    }

    #[test]
    fn play_event_is_an_input_event() {
        let e = play_event(5, 1);
        assert_eq!(u16::from_ne_bytes([e[16], e[17]]), 0x15);
        assert_eq!(u16::from_ne_bytes([e[18], e[19]]), 5);
        assert_eq!(i32::from_ne_bytes([e[20], e[21], e[22], e[23]]), 1);
    }

    #[test]
    fn libretro_interface_is_answered_only_for_its_command() {
        unsafe extern "C" fn refuse(_: c_uint, _: c_uint, _: u16) -> bool {
            false
        }
        let mut iface = RumbleInterface { set_rumble_state: refuse };
        unsafe {
            assert_eq!(environment(24, &mut iface as *mut _ as *mut c_void), None);
            assert_eq!(environment(23, &mut iface as *mut _ as *mut c_void), Some(true));
            assert!((iface.set_rumble_state)(1, 0, 0), "other players are accepted");
            assert!((iface.set_rumble_state)(9, 0, 65535), "and ports beyond the fourth ignored");
        }
    }

    /// On the RG556 rumble got annoying in every game, and the only switch was each game's or console's Rumble row.
    /// Game rumble Off now wins over every game's own choice, High included; On leaves each game its own.
    #[test]
    fn game_rumble_off_wins_over_every_games_own_strength() {
        for s in [Strength::Off, Strength::Low, Strength::Medium, Strength::High] {
            assert_eq!(effective(s, false), Strength::Off, "{s:?}");
            assert_eq!(effective(s, true), s, "{s:?}");
            assert_eq!(scaled(65535, effective(s, false)), 0, "{s:?}: nothing reaches the motor");
        }
    }

    /// Game rumble is kept in haptics.json beside the menu ticks: on unless the file says `"games": false` (an old file, none,
    /// a damaged one: on, as before), and writing the menu ticks keeps it.
    #[test]
    fn game_rumble_is_kept_beside_the_menu_ticks() {
        let parse = |t: &str| serde_json::from_str::<serde_json::Value>(t).ok();
        assert!(games_in(None), "no file: on");
        assert!(games_in(parse("{\"menu\": true}").as_ref()), "a file from before: on");
        assert!(!games_in(parse("{\"menu\": true, \"games\": false}").as_ref()));
        assert!(games_in(parse("junk").as_ref()));
        for (menu, step, games) in [(true, None, false), (false, Some(3), false), (false, None, true)] {
            let v = parse(&haptics_json_of(None, menu, step, games)).expect("valid JSON");
            assert_eq!((v["menu"].as_bool(), games_in(Some(&v))), (Some(menu), games), "{v}");
            assert_eq!(v["step"].as_u64(), step.map(u64::from), "{v}");
        }
        // A Brick's file saved by a build without the Brick's strength keeps its step.
        let v = parse(&haptics_json_of(parse("{\"menu\": true, \"step\": 3}"), true, None, false)).unwrap();
        assert_eq!((v["step"].as_u64(), games_in(Some(&v))), (Some(3), false), "{v}");
        // What pocket-core and the bridge read at their start (the value only: other tests share the switch).
        let dir = TestDir::new("game-rumble");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(haptics_file(&dir), haptics_json_of(None, false, None, false)).unwrap();
        assert!(!games_in(read_haptics(&dir).as_ref()), "pocket-core and the bridge read it off");
    }

    /// pocket-core and the standalone controller bridge read Game rumble at their start, before the game's settings are applied.
    #[test]
    fn pocket_core_and_bridge_read_game_rumble_at_start() {
        let core = include_str!("bin/pocket_core.rs");
        let (read, extras) = (core.find("pocket_ui::rumble::load_games_rumble(&data)"), core.find("let mut ex = Extras::new(&values"));
        assert!(read.is_some() && read < extras, "read before the game's own Rumble is applied");
        assert!(include_str!("pad_bridge.rs").contains("crate::rumble::load_games_rumble(data)"), "ARMSX2 and Dolphin: the bridge reads it");
    }

    /// Android's player runs the core's first frame inside `Player::new` (and one more after a resume): Game rumble Off must be
    /// set before it, or the start can shake.
    #[test]
    fn android_s_player_sets_game_rumble_before_the_core_runs() {
        let player = include_str!("../android/player/src/player.rs");
        let set = player.find("set_games_rumble_live(pocket_ui::rumble::player_games_rumble(").expect("the player sets Game rumble");
        let start = player.find("match Player::new(&core").expect("the player's start");
        assert!(set < start, "Game rumble is set before the core runs");
    }

    #[test]
    fn menu_haptics_are_remembered() {
        let dir = TestDir::new("haptics");
        assert!(!load_menu_haptics(&dir), "off by default");
        MENU.store(false, Ordering::Relaxed);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(haptics_file(&dir), "{\"menu\": true}").unwrap();
        assert!(load_menu_haptics(&dir));
        std::fs::write(haptics_file(&dir), "junk").unwrap();
        assert!(!load_menu_haptics(&dir));
    }

    #[test]
    fn baseos_rumble_tick_uses_erm_pulse_and_ranks_anbernic_keys_ahead_of_bt_pads() {
        assert_eq!(tick_default(true), (30, u16::MAX));
        assert_eq!(tick_default(false), (22, 36000));
        #[cfg(target_os = "linux")]
        {
            assert_eq!(dev::rank("ANBERNIC-keys"), 0);
            assert!(dev::rank("ANBERNIC-keys") < dev::rank("DualSense Wireless Controller"));
            assert!(dev::rank("ANBERNIC-keys") < dev::rank("Xbox Wireless Controller"));
        }
    }
}
