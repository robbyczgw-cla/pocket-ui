//! Standalone SDL emulators receive the same identity-bound layouts as pocket-core through four
//! stable uinput seats. The wrapper lives in the game's process group, never on the UI thread.
use super::chords::{monotonic_ms, Port};
use super::{Button, Mux, PadEvent};
#[cfg(test)]
use super::Axis;
use crate::players::{self, EffectiveOrder, Mode, Seats, MAX};
use evdev::{uinput::VirtualDevice, AbsInfo, AbsoluteAxisCode as Abs, AttributeSet, BusType, InputEvent, InputId, KeyCode, UinputAbsSetup};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Once};
use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};
use std::collections::BTreeMap;
use evdev::{EventSummary, FFEffectCode, FFEffectData, FFEffectKind, UInputCode};

pub const NAME: &str = "pocket-ui Controller";
const VENDOR: u16 = 0x1209;

/// Duration after resuming from `SIGSTOP`/`SIGCONT` during which kernel-buffered evdev events from the pause
/// menu are drained into `Mux` without being forwarded to uinput.
pub const RESUME_DRAIN: Duration = Duration::from_millis(80);
/// Monotonic jump between 10 ms worker ticks that also proves the bridge process was stopped (`SIGSTOP`),
/// closing the scheduling window before `SIGCONT` runs on another thread.
pub const PAUSE_GAP: Duration = Duration::from_millis(120);

/// Incremented by the `SIGCONT` handler whenever the bridge's process group wakes from `SIGSTOP`.
static SIGCONT_SEQ: AtomicU64 = AtomicU64::new(0);
static SIGCONT_ONCE: Once = Once::new();

extern "C" fn on_sigcont(_sig: libc::c_int) {
    SIGCONT_SEQ.fetch_add(1, Ordering::SeqCst);
}

/// Installs an `SA_RESTART` `SIGCONT` handler once so `run_bridged`'s worker observes every pause/resume cycle
/// without interrupting `Command::status`'s `waitpid`.
pub fn install_sigcont_handler() {
    SIGCONT_ONCE.call_once(|| unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_sigcont as *const () as usize;
        sa.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut sa.sa_mask);
        libc::sigaction(libc::SIGCONT, &sa, std::ptr::null_mut());
    });
}

/// State of the post-pause input gate for bridged standalone emulators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateState {
    /// Normal play: controller state forwards straight to uinput.
    Open,
    /// Just resumed from `SIGSTOP`: emit neutral `(0, [0.0; 6])` while kernel-buffered pause events drain into `Mux`.
    Draining { until: Instant },
    /// Drain finished, but at least one button (e.g. `A` on Resume/Save) is still held: keep neutral until all released.
    WaitRelease,
}

/// Guards a bridged standalone emulator against pause-menu input bleed after `SIGSTOP`/`SIGCONT`.
///
/// On resume, all evdev events queued during pause still feed `Mux` (so `Mux` tracks true physical controller
/// state), while uinput strictly receives neutral `(0, [0.0; 6])` until `RESUME_DRAIN` elapses and every button
/// is released (`buttons == 0`).
#[derive(Clone, Copy, Debug)]
pub struct ResumeGate {
    state: GateState,
    last_tick: Instant,
    last_sigcont: u64,
}

impl ResumeGate {
    pub fn new(now: Instant, sigcont_seq: u64) -> Self {
        Self { state: GateState::Open, last_tick: now, last_sigcont: sigcont_seq }
    }

    pub fn state(&self) -> GateState {
        self.state
    }

    /// Arms the drain + wait-for-release gate immediately at `now`.
    pub fn on_resume(&mut self, now: Instant) {
        self.state = GateState::Draining { until: now + RESUME_DRAIN };
        self.last_tick = now;
    }

    /// Checks whether a `SIGCONT` signal or a monotonic `PAUSE_GAP` occurred since the previous tick.
    /// Returns `true` when a fresh pause wakeup was detected (caller should immediately emit neutral).
    pub fn observe(&mut self, now: Instant, sigcont_seq: u64) -> bool {
        let signalled = sigcont_seq != self.last_sigcont;
        let gapped = now.saturating_duration_since(self.last_tick) >= PAUSE_GAP;
        self.last_sigcont = sigcont_seq;
        self.last_tick = now;
        if signalled || gapped {
            self.on_resume(now);
            true
        } else {
            false
        }
    }

    /// Advances the gate against `now` and the OR of all seated controllers' currently held `buttons`.
    /// Returns `true` when real controller state may be forwarded to uinput, `false` when neutral must be emitted.
    pub fn poll(&mut self, now: Instant, buttons: u32) -> bool {
        match self.state {
            GateState::Open => true,
            GateState::Draining { until } => {
                if now >= until {
                    if buttons == 0 {
                        self.state = GateState::Open;
                        true
                    } else {
                        self.state = GateState::WaitRelease;
                        false
                    }
                } else {
                    false
                }
            }
            GateState::WaitRelease => {
                if buttons == 0 {
                    self.state = GateState::Open;
                    true
                } else {
                    false
                }
            }
        }
    }
}

pub fn wrap(original: &Command) -> std::io::Result<Command> {
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.arg("--controller-bridge").arg(original.get_program()).args(original.get_args());
    for (k, v) in original.get_envs() { if let Some(v) = v { cmd.env(k, v); } else { cmd.env_remove(k); } }
    if let Some(dir) = original.get_current_dir() { cmd.current_dir(dir); }
    // The hotkeys of this game's emulator go to its seat 1. Without the link they are pressed on the handheld's own pad.
    match super::chords::Link::attach(&mut cmd) {
        Ok(link) => crate::standalone::bridged_by(link),
        Err(e) => eprintln!("controller bridge: no link for hotkeys: {e}"),
    }
    crate::control::die_with_parent(&mut cmd);
    Ok(cmd)
}

pub fn device(player: usize) -> std::io::Result<VirtualDevice> { device_id(player as u16 + 1) }
fn device_id(product: u16) -> std::io::Result<VirtualDevice> {
    let mut keys = AttributeSet::<KeyCode>::new();
    for b in Button::ALL { if let Some(k) = key(b) { keys.insert(k); } }
    let mut builder = VirtualDevice::builder()?.name(NAME).input_id(InputId::new(BusType::BUS_USB, VENDOR, product, 1)).with_keys(&keys)?.with_ff(&AttributeSet::from_iter([FFEffectCode::FF_RUMBLE]))?.with_ff_effects_max(16);
    for code in [Abs::ABS_X, Abs::ABS_Y, Abs::ABS_RX, Abs::ABS_RY] {
        builder = builder.with_absolute_axis(&UinputAbsSetup::new(code, AbsInfo::new(0, -32767, 32767, 0, 0, 0)))?;
    }
    for code in [Abs::ABS_Z, Abs::ABS_RZ] {
        builder = builder.with_absolute_axis(&UinputAbsSetup::new(code, AbsInfo::new(0, 0, 32767, 0, 0, 0)))?;
    }
    let device = builder.build()?;
    // Reader and feedback requests share this worker; no blocking read may delay input.
    let fd = device.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 { return Err(std::io::Error::last_os_error()); }
    Ok(device)
}

/// A full state (not edges) also clears held buttons and sticks after a disconnect or a seat change.
pub fn events(buttons: u32, axes: [f32; 6]) -> Vec<InputEvent> {
    events_for(buttons, axes, &super::bindings::Layout::default())
}
fn events_for(buttons: u32, axes: [f32; 6], layout: &super::bindings::Layout) -> Vec<InputEvent> {
    let mut events: Vec<_> = Button::ALL.into_iter().filter_map(|b| key(b).map(|k| InputEvent::new(1, k.0, i32::from(buttons & b.bit() != 0)))).collect();
    for (i, code) in [Abs::ABS_X, Abs::ABS_Y, Abs::ABS_RX, Abs::ABS_RY].iter().enumerate() {
        events.push(InputEvent::new(3, code.0, (axes[i].clamp(-1.0, 1.0) * 32767.0) as i32));
    }
    // Unchanged analogue triggers keep their travel; remapped triggers follow button edges.
    // A digital trigger has no axis report and therefore uses its button as full travel.
    for (i, code, b) in [(4, Abs::ABS_Z, Button::L2), (5, Abs::ABS_RZ, Button::R2)] {
        let digital = if buttons & b.bit() != 0 { 1.0 } else { 0.0 };
        let value = if layout.role(b) == b && axes[i] > 0.0 { axes[i].clamp(0.0, 1.0) } else { digital };
        events.push(InputEvent::new(3, code.0, (value * 32767.0) as i32));
    }
    events
}

fn key(b: Button) -> Option<KeyCode> {
    Some(match b {
        Button::South => KeyCode::BTN_SOUTH, Button::East => KeyCode::BTN_EAST,
        Button::North => KeyCode::BTN_NORTH, Button::West => KeyCode::BTN_WEST,
        Button::L1 => KeyCode::BTN_TL, Button::R1 => KeyCode::BTN_TR,
        Button::L2 => KeyCode::BTN_TL2, Button::R2 => KeyCode::BTN_TR2,
        Button::L3 => KeyCode::BTN_THUMBL, Button::R3 => KeyCode::BTN_THUMBR,
        Button::Select => KeyCode::BTN_SELECT, Button::Start => KeyCode::BTN_START, Button::Mode => KeyCode::BTN_MODE,
        Button::Up => KeyCode::BTN_DPAD_UP, Button::Down => KeyCode::BTN_DPAD_DOWN,
        Button::Left => KeyCode::BTN_DPAD_LEFT, Button::Right => KeyCode::BTN_DPAD_RIGHT,
        _ => return None,
    })
}

fn sdl_mappings(base: u16) -> String {
    (0..MAX).map(|p| {
        let product = base + p as u16;
        format!("0300000009120000{:02x}{:02x}000001000000,{NAME},a:b0,b:b1,x:b3,y:b2,leftshoulder:b4,rightshoulder:b5,lefttrigger:a2,righttrigger:a5,back:b8,start:b9,guide:b10,leftstick:b11,rightstick:b12,dpup:b13,dpdown:b14,dpleft:b15,dpright:b16,leftx:a0,lefty:a1,rightx:a3,righty:a4,platform:Linux,", product & 255, product >> 8)
    }).collect::<Vec<_>>().join("\n")
}

/// A frozen standalone keeps its devices. Another game must get different SDL IDs, so its
/// whitelist cannot accidentally select the frozen game's seats. Locks survive SIGKILL safely.
fn id_group() -> std::io::Result<(u16, crate::fsutil::FlockGuard)> {
    use std::os::unix::fs::OpenOptionsExt;
    for offset in 0..16383u32 {
        let group = (std::process::id() + offset) % 16383;
        let base = (group * 4 + 1) as u16;
        let file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).mode(0o600).open(format!("/tmp/pocket-controller-id-{base}.lock"))?;
        if let Ok(Some(lock)) = crate::fsutil::FlockGuard::try_lock(file) { return Ok((base, lock)); }
    }
    Err(std::io::Error::other("no free controller bridge IDs"))
}

#[derive(Default)]
struct Feedback { effects: BTreeMap<i16, (FFEffectData, Option<(Instant, Instant)>)> }
impl Feedback {
    fn poll(&mut self, dev: &mut VirtualDevice, player: usize) -> std::io::Result<()> {
        let events: Vec<_> = match dev.fetch_events() {
            Ok(e) => e.collect(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Vec::new(), Err(e) => return Err(e),
        };
        for event in events {
            match event.destructure() {
                EventSummary::UInput(e, UInputCode::UI_FF_UPLOAD, _) => {
                    let mut upload = dev.process_ff_upload(e)?;
                    let data = upload.effect();
                    let old = upload.effect_id();
                    let id = if self.effects.contains_key(&old) { Some(old) } else { (0..16).find(|i| !self.effects.contains_key(i)) };
                    if let (Some(id), FFEffectKind::Rumble { .. }) = (id, data.kind) {
                        let playing = self.effects.get(&id).and_then(|(_, playing)| *playing);
                        self.effects.insert(id, (data, playing)); upload.set_effect_id(id); upload.set_retval(0);
                    } else { upload.set_retval(-libc::EINVAL); }
                }
                EventSummary::UInput(e, UInputCode::UI_FF_ERASE, _) => { let erase = dev.process_ff_erase(e)?; self.effects.remove(&(erase.effect_id() as i16)); }
                EventSummary::ForceFeedback(_, id, count) => {
                    if let Some((effect, playing)) = self.effects.get_mut(&(id.0 as i16)) {
                        let start = Instant::now() + Duration::from_millis(effect.replay.delay as u64);
                        *playing = (count > 0).then(|| (start, start + Duration::from_millis(effect.replay.length.max(1) as u64 * count as u64)));
                    }
                }
                _ => {}
            }
        }
        let now = Instant::now();
        let (mut strong, mut weak) = (0,0);
        for (data, playing) in self.effects.values() {
            if playing.is_some_and(|(start,end)| now >= start && now < end) {
                if let FFEffectKind::Rumble { strong_magnitude, weak_magnitude } = data.kind {
                    strong = strong.max(strong_magnitude); weak = weak.max(weak_magnitude);
                }
            }
        }
        crate::rumble::core_rumble(player, 0, strong);
        crate::rumble::core_rumble(player, 1, weak);
        Ok(())
    }
}

/// Game rumble switched while the game runs (the pause menu Options): pocket-ui writes `haptics.json`, and this
/// process reads the small file again about once a second and follows a changed value. The value, not the file's time:
/// a write between two looks, or on a card with coarse file times, is never missed.
struct GamesRumbleWatch {
    data: std::path::PathBuf,
    next: Instant,
}

impl GamesRumbleWatch {
    const EVERY: Duration = Duration::from_secs(1);

    fn new(data: &Path) -> GamesRumbleWatch {
        GamesRumbleWatch { data: data.to_path_buf(), next: Instant::now() + Self::EVERY }
    }

    /// True when the switch changed.
    fn look(&mut self, now: Instant) -> bool {
        if now < self.next {
            return false;
        }
        self.next = now + Self::EVERY;
        let on = crate::rumble::games_rumble_in(&self.data);
        if on == crate::rumble::games_rumble() {
            return false;
        }
        crate::rumble::set_games_rumble_live(on);
        true
    }
}

/// The standalone emulators that get the bridge's seats (`wrap`): those that find a pad by its SDL name (Dolphin's
/// `Device = SDL/0/<name>`, which start_dolphin_gc.sh writes from what SDL reports) or its index (ARMSX2's `SDL-0`).
/// Not Azahar: its qt-config.ini binds every button to the built-in pad's SDL GUID, and a bridge pad's GUID is
/// another one, new on every start (`id_group`), so a 3DS game had no buttons at all (review 0.3).
pub fn bridged(emulator: &str) -> bool {
    matches!(emulator, "dolphin" | "armsx2")
}

/// Invoked before the graphical main. Returns the external emulator's status; no real controller is grabbed.
/// When the seats can't be made (no uinput, no event node) the game still starts, with the pads as ROCKNIX set
/// them up: a missing bridge must never keep a GameCube or PS2 game from starting.
pub fn run(program: &std::ffi::OsStr, args: &[std::ffi::OsString], data: &Path) -> std::io::Result<i32> {
    if let (Some(system), Some(rom)) = (args.iter().find_map(|a| a.to_str().and_then(|a| a.strip_prefix("-P"))), args.first()) {
        let settings = crate::options::GameSettings::load(data, system, Path::new(rom));
        crate::rumble::set_strength(crate::extras::Settings::from_values(&settings.values).rumble);
    }
    // Game rumble for every game (Settings > Controls, the pause menu): off wins over the game's Rumble.
    crate::rumble::load_games_rumble(data);
    let port = Port::from_env();
    match seats() {
        Ok((base, ids, devices)) => run_bridged(program, args, data, base, ids, devices, port),
        Err(e) => {
            // pocket-ui sees the link close, and presses hotkeys on the handheld's own pad.
            drop(port);
            eprintln!("controller bridge: {e}; the game starts with its own controller setup");
            let mut cmd = Command::new(program);
            cmd.args(args);
            Port::keep_from(&mut cmd);
            crate::armsx2_launch::bind_before_exec(&mut cmd);
            crate::dolphin_launch::bind_before_exec(&mut cmd);
            crate::control::die_with_parent(&mut cmd);
            Ok(cmd.status()?.code().unwrap_or(1))
        }
    }
}

/// The four uinput seats of one game, their id group and its lock (`id_group`), with every event node present.
fn seats() -> std::io::Result<(u16, crate::fsutil::FlockGuard, Vec<VirtualDevice>)> {
    let (base, ids) = id_group()?;
    eprintln!("controller bridge: ids {base}..{}", base + MAX as u16 - 1);
    let mut devices: Vec<_> = (0..MAX).map(|p| device_id(base + p as u16)).collect::<std::io::Result<_>>()?;
    // Wait for our own nodes only; enumeration also waits for udev permissions before SDL starts.
    for d in &mut devices { for node in d.enumerate_dev_nodes_blocking()? {
        let node = node?;
        for _ in 0..200 { if node.exists() { break; } std::thread::sleep(Duration::from_millis(5)); }
        if !node.exists() { return Err(std::io::Error::other("uinput event node did not appear")); }
    } }
    Ok((base, ids, devices))
}

/// Watches `/tmp/pocket-core.effective-players.json` (Auto-Dock & Players page) every 500 ms without
/// blocking input so standalone emulators (Dolphin, ARMSX2) switch Player 1 live with zero restart.
pub struct EffectiveOrderWatch {
    effective: std::path::PathBuf,
    data: std::path::PathBuf,
    next: Instant,
    last: EffectiveOrder,
}

impl EffectiveOrderWatch {
    const EVERY: Duration = Duration::from_millis(500);

    pub fn new(data: &Path) -> Self {
        Self::at(std::path::PathBuf::from(players::EFFECTIVE_FILE), data)
    }

    pub fn at(effective: std::path::PathBuf, data: &Path) -> Self {
        let last = EffectiveOrder::load_at(&effective, data);
        Self { effective, data: data.to_path_buf(), next: Instant::now() + Self::EVERY, last }
    }

    pub fn current(&self) -> &EffectiveOrder {
        &self.last
    }

    /// Returns `Some(new_order)` when the effective player order changed since the last check.
    pub fn poll(&mut self, now: Instant) -> Option<EffectiveOrder> {
        if now < self.next {
            return None;
        }
        self.next = now + Self::EVERY;
        let current = EffectiveOrder::load_at(&self.effective, &self.data);
        if current == self.last {
            return None;
        }
        self.last = current.clone();
        Some(current)
    }
}

/// Manages the four bridged uinput seats and returns which seats changed so the caller flushes neutral
/// `(0, [0.0; 6])` before forwarding the new controller's state (preventing stuck buttons across swaps).
pub struct BridgeSeats {
    pub seats: Seats,
    order: EffectiveOrder,
}

impl BridgeSeats {
    pub fn new(order: EffectiveOrder, connected: &[super::Controller]) -> Self {
        let resolved = players::effective_order(&order.order, connected, order.dock_prefer_external);
        let mode = if order.exact && !order.dock_prefer_external { Mode::Exact } else { Mode::Compact };
        let seats = Seats::arrange(&resolved, connected, mode);
        Self { seats, order }
    }

    /// Re-evaluates seats after a controller connect/disconnect. Returns a bitmask of changed seats.
    pub fn on_roster(&mut self, connected: &[super::Controller]) -> u8 {
        let before = self.seats.keys();
        if self.order.dock_prefer_external {
            let resolved = players::effective_order(&self.order.order, connected, true);
            self.seats = Seats::arrange(&resolved, connected, Mode::Compact);
        } else {
            for c in connected {
                self.seats.connect(c);
            }
            let gone: Vec<_> = (0..MAX)
                .filter_map(|p| self.seats.get(p))
                .filter(|c| !connected.iter().any(|n| n.key == c.key))
                .map(|c| c.key.clone())
                .collect();
            for key in gone {
                self.seats.disconnect(&key);
            }
        }
        Self::diff_mask(&before, &self.seats.keys())
    }

    /// Applies a live [`EffectiveOrder`] update (e.g. dock/undock). Returns a bitmask of changed seats.
    pub fn apply_order(&mut self, order: EffectiveOrder, connected: &[super::Controller]) -> u8 {
        let before = self.seats.keys();
        let resolved = players::effective_order(&order.order, connected, order.dock_prefer_external);
        let mode = if order.exact && !order.dock_prefer_external { Mode::Exact } else { Mode::Compact };
        self.seats = Seats::arrange(&resolved, connected, mode);
        self.order = order;
        Self::diff_mask(&before, &self.seats.keys())
    }

    fn diff_mask(before: &[String], after: &[String]) -> u8 {
        let mut mask = 0u8;
        for p in 0..MAX {
            if before.get(p) != after.get(p) {
                mask |= 1 << p;
            }
        }
        mask
    }
}

type SeatState = (u32, [f32; 6]);
const NEUTRAL: SeatState = (0, [0.0; 6]);

/// What one seat's pad is to show after a tick: the states to send, in order. `flush`: another controller sits here now, so
/// everything is let go first, which keeps no button of the old one held. `chord`: a hotkey pocket-ui presses on this seat;
/// it holds the whole pad, so neither the player's buttons nor a changed controller nor the gate after a pause touch it.
fn seat_states(last: &mut Option<SeatState>, player: SeatState, chord: Option<u32>, flush: bool, allow: bool, resumed: bool) -> Vec<SeatState> {
    let mut out = Vec::new();
    if flush && chord.is_none() {
        out.push(NEUTRAL);
        *last = Some(NEUTRAL);
    }
    let state = match chord {
        Some(held) => (held, [0.0; 6]),
        None if allow => player,
        None => NEUTRAL,
    };
    if resumed || *last != Some(state) {
        out.push(state);
        *last = Some(state);
    }
    out
}

fn run_bridged(
    program: &std::ffi::OsStr,
    args: &[std::ffi::OsString],
    data: &Path,
    base: u16,
    _ids: crate::fsutil::FlockGuard,
    mut devices: Vec<VirtualDevice>,
    mut port: Option<Port>,
) -> std::io::Result<i32> {
    install_sigcont_handler();
    let (tx, rx) = mpsc::channel();
    super::linux::supervise(move |e| tx.send(e).is_ok());
    let mut mux = Mux::default();
    while let Ok(e) = rx.try_recv() { mux.feed(e); }
    let mut order_watch = EffectiveOrderWatch::new(data);
    let mut bridge = BridgeSeats::new(order_watch.current().clone(), &mux.controllers());
    let mut games_rumble = GamesRumbleWatch::new(data);
    let worker = std::thread::spawn(move || {
        let mut last: [Option<SeatState>; MAX] = Default::default();
        let mut feedback: [Feedback; MAX] = Default::default();
        let mut gate = ResumeGate::new(Instant::now(), SIGCONT_SEQ.load(Ordering::SeqCst));
        if let Some(port) = &mut port {
            port.ready();
        }
        loop {
            let now = Instant::now();
            games_rumble.look(now);
            let mut flush_mask = 0u8;
            if let Some(next_order) = order_watch.poll(now) {
                flush_mask |= bridge.apply_order(next_order, &mux.controllers());
            }
            let mut resumed = gate.observe(now, SIGCONT_SEQ.load(Ordering::SeqCst));
            let first = match rx.recv_timeout(Duration::from_millis(10)) {
                Ok(e) => Some(e), Err(mpsc::RecvTimeoutError::Timeout) => None, Err(_) => return,
            };
            let after_wait = Instant::now();
            resumed |= gate.observe(after_wait, SIGCONT_SEQ.load(Ordering::SeqCst));
            // Drain all currently queued events into `mux` in one batch so pause-menu events never replay across ticks.
            let mut feed_event = |e: PadEvent| {
                let roster = matches!(e, PadEvent::Connected { .. } | PadEvent::Disconnected { .. });
                mux.feed(e);
                if roster {
                    flush_mask |= bridge.on_roster(&mux.controllers());
                }
            };
            if let Some(e) = first {
                feed_event(e);
                while let Ok(e) = rx.try_recv() {
                    feed_event(e);
                }
            }
            crate::rumble::set_targets(std::array::from_fn(|p| match bridge.seats.get(p) {
                Some(c) if c.is_builtin() => crate::rumble::Target::Motor,
                Some(c) => crate::rumble::Target::Node(c.node.clone()),
                None => crate::rumble::Target::None,
            }));
            let held_buttons = (0..MAX).fold(0u32, |acc, p| acc | bridge.seats.get(p).map_or(0, |c| mux.buttons_of(&c.key)));
            let allow = gate.poll(after_wait, held_buttons);
            let mut chord = port.as_mut().and_then(|p| p.tick(monotonic_ms()));
            for p in 0..MAX {
                if feedback[p].poll(&mut devices[p], p).is_err() { return; }
                let player = bridge.seats.get(p).map(|c| (mux.buttons_of(&c.key), mux.axes_of(&c.key))).unwrap_or(NEUTRAL);
                // Every emulator here reads its hotkeys from seat 1.
                let states = seat_states(&mut last[p], player, chord.take(), flush_mask & (1 << p) != 0, allow, resumed);
                if states.is_empty() {
                    continue;
                }
                let layout = bridge.seats.get(p).map(|c| super::bindings::layout(&c.key)).unwrap_or_default();
                for state in states {
                    if devices[p].emit(&events_for(state.0, state.1, &layout)).is_err() { return; }
                }
            }
        }
    });
    let mut cmd = Command::new(program);
    // PS2: runemu.sh sees pocket-ui's copy of ROCKNIX's start script (`armsx2_launch`); a GameCube/Wii Continue its
    // copy of Dolphin's (`dolphin_launch`).
    crate::armsx2_launch::bind_before_exec(&mut cmd);
    crate::dolphin_launch::bind_before_exec(&mut cmd);
    cmd.args(args)
        .env("SDL_JOYSTICK_HIDAPI", "0")
        .env("SDL_GAMECONTROLLERCONFIG", sdl_mappings(base))
        .env("SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT", (0..MAX).map(|p| format!("0x{VENDOR:04x}/0x{:04x}", base + p as u16)).collect::<Vec<_>>().join(","));
    Port::keep_from(&mut cmd);
    crate::control::die_with_parent(&mut cmd);
    let status = cmd.status()?;
    // This process exits now, closing precisely its own uinput devices and reader threads.
    drop(worker);
    Ok(status.code().unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Review 0.3: Azahar binds its buttons to the built-in pad's SDL GUID, a bridge pad's GUID is new on every start
    /// (two starts in the vdev: 0300052109120000 1938… and 3d42…): through the bridge a 3DS game had no buttons.
    #[test]
    fn a_3ds_game_keeps_the_pad_its_emulator_is_bound_to() {
        assert!(!bridged("azahar"), "Azahar's qt-config.ini names the built-in pad's GUID");
        assert!(bridged("dolphin") && bridged("armsx2"), "they find the seat by its SDL name or index");
        assert_ne!(sdl_mappings(1)[..32], sdl_mappings(5)[..32], "another start, another GUID");
    }

    /// Review 0.3: when the seats can't be made (no access to /dev/uinput here, as on a box without the module), the
    /// game must still start: before, the bridge ended with an error and a GameCube or PS2 game never came up.
    #[test]
    fn a_game_starts_even_when_the_bridge_cannot_make_its_seats() {
        if std::fs::OpenOptions::new().write(true).open("/dev/uinput").is_ok() {
            eprintln!("skipped: /dev/uinput is writable here, the seats can be made");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let code = run("sh".as_ref(), &["-c".into(), "exit 7".into()], dir.path()).expect("the game runs without the seats");
        assert_eq!(code, 7, "the emulator's own exit status");
    }

    #[test]
    fn unchanged_triggers_keep_half_travel_for_analogue_games() {
        let mut axes = [0.0; 6]; axes[4] = 0.3;
        assert!(events(0, axes).iter().any(|e| e.event_type().0 == 3 && e.code() == Abs::ABS_Z.0 && (9000..11000).contains(&e.value())));
    }
    #[test]
    fn remapped_trigger_cannot_leak_its_old_analogue_action_to_a_standalone() {
        let mut axes = [0.0; 6]; axes[Axis::L2 as usize] = 1.0;
        let mut layout = super::super::bindings::Layout::default();
        layout.assign(Button::L2, Button::South);
        let e = events_for(Button::South.bit(), axes, &layout);
        assert!(e.iter().any(|e| e.event_type().0 == 1 && e.code() == KeyCode::BTN_SOUTH.0 && e.value() == 1));
        assert!(e.iter().any(|e| e.event_type().0 == 3 && e.code() == Abs::ABS_Z.0 && e.value() == 0));
    }

    /// Simulates a full standalone pause/resume cycle (SIGSTOP -> pause-menu D-pad/A presses -> SIGCONT while A
    /// is still held) and proves that zero buffered inputs leak to uinput, neutral (0, [0; 6]) is emitted right on
    /// resume, and fresh input forwards only after all buttons are released.
    #[test]
    fn resume_gate_drains_pause_events_emits_neutral_and_waits_for_all_buttons_released() {
        let t0 = Instant::now();
        let mut gate = ResumeGate::new(t0, 1);
        let mut mux = Mux::default();
        mux.feed(PadEvent::Connected {
            source: 0,
            controller: crate::pad::Controller {
                key: "builtin".into(),
                name: "Built-in".into(),
                node: "/dev/input/event0".into(),
                gamepad: true,
            },
        });
        // Normal play: South held before pause forwards normally.
        mux.feed(PadEvent::Button { source: 0, button: Button::South, pressed: true });
        assert!(gate.poll(t0 + Duration::from_millis(10), mux.buttons_of("builtin")));

        // SIGSTOP -> user navigates pause menu (Down press/release, East/A press on Save/Resume) -> SIGCONT (seq=2).
        let wake = t0 + Duration::from_millis(50);
        assert!(gate.observe(wake, 2), "SIGCONT must arm resume gate");
        assert!(matches!(gate.state(), GateState::Draining { .. }));
        // Buffered events drain into Mux while gate suppresses uinput to neutral (0, [0.0; 6]).
        mux.feed(PadEvent::Button { source: 0, button: Button::South, pressed: false });
        mux.feed(PadEvent::Button { source: 0, button: Button::Down, pressed: true });
        mux.feed(PadEvent::Button { source: 0, button: Button::Down, pressed: false });
        mux.feed(PadEvent::Button { source: 0, button: Button::East, pressed: true });
        mux.feed(PadEvent::Axis { source: 0, axis: Axis::LeftX, value: 0.9 });
        assert!(!gate.poll(wake + Duration::from_millis(20), mux.buttons_of("builtin")), "mid-drain must keep neutral");
        assert!(!gate.poll(wake + RESUME_DRAIN, mux.buttons_of("builtin")), "still holding A after drain must hold WaitRelease");
        assert_eq!(gate.state(), GateState::WaitRelease);

        // User releases A and recentres stick -> gate opens immediately and next fresh press forwards cleanly.
        mux.feed(PadEvent::Button { source: 0, button: Button::East, pressed: false });
        mux.feed(PadEvent::Axis { source: 0, axis: Axis::LeftX, value: 0.0 });
        assert!(gate.poll(wake + RESUME_DRAIN + Duration::from_millis(10), mux.buttons_of("builtin")));
        assert_eq!(gate.state(), GateState::Open);
        mux.feed(PadEvent::Button { source: 0, button: Button::North, pressed: true });
        assert!(gate.poll(wake + RESUME_DRAIN + Duration::from_millis(20), mux.buttons_of("builtin")));
        assert_eq!(mux.buttons_of("builtin"), Button::North.bit());
    }

    /// The pause menu's Save: the game has just been resumed, the player's thumb is still on the button that chose it, and a
    /// controller connects meanwhile. The emulator's pad shows the hotkey alone, step by step, then what the player holds
    /// once the gate is open. Pressed on the handheld's own pad, the same hotkey is held back by that gate.
    #[test]
    fn a_hotkey_reaches_seat_1_right_after_a_pause_with_a_button_still_held() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let (link, mut port) = super::super::chords::test_pair();
        port.ready();
        let sender = std::thread::spawn(move || link.press(&[Button::R3, Button::Select]));
        let mut gate = ResumeGate::new(t0, 0);
        gate.on_resume(t0);
        let (south, start) = (Button::South.bit(), monotonic_ms());
        let (mut last, mut sent, mut own_pad) = (Some((south, [0.5; 6])), Vec::new(), Vec::new());
        let mut seen = false;
        // The player lets go of the button 200 ms after the hotkey, and presses another one.
        for tick in 0..400u64 {
            std::thread::sleep(Duration::from_millis(5));
            let now = monotonic_ms();
            let chord = port.tick(now);
            seen |= chord.is_some();
            let player = if seen && chord.is_none() { Button::North.bit() } else { south };
            let done = seen && chord.is_none();
            let allow = gate.poll(at(now - start), if done { 0 } else { player });
            // What the gate makes of the same hotkey coming in as the player's own buttons.
            if let Some(held) = chord.filter(|_| allow) {
                own_pad.push(held);
            }
            sent.extend(seat_states(&mut last, (player, [0.5; 6]), chord, tick % 7 == 3 && chord.is_some(), allow, tick == 0));
            if done {
                break;
            }
        }
        assert_eq!(sender.join().unwrap(), Some(true));
        let (r3, both) = (Button::R3.bit(), Button::R3.bit() | Button::Select.bit());
        sent.dedup();
        let hotkey = sent.iter().position(|s| s.0 == r3).expect("pressed");
        assert!(sent[..hotkey].iter().all(|s| *s == NEUTRAL), "{sent:?}");
        let quiet = [0.0; 6];
        assert_eq!(sent[hotkey..], [(r3, quiet), (both, quiet), (r3, quiet), (0, quiet), (Button::North.bit(), [0.5; 6])]);
        assert!(own_pad.is_empty(), "the gate would have let it through: this test shows nothing");
        // As the emulator's pad reports it: each step changes one button, and nothing else is ever down.
        let codes = |mask: u32| events(mask, quiet).into_iter().filter(|e| e.event_type().0 == 1 && e.value() == 1).map(|e| e.code()).collect::<Vec<_>>();
        assert_eq!(codes(r3), [KeyCode::BTN_THUMBR.0]);
        assert_eq!(codes(both), [KeyCode::BTN_THUMBR.0, KeyCode::BTN_SELECT.0]);
    }

    #[test]
    fn a_seat_whose_controller_changed_lets_go_first_and_only_changes_are_sent() {
        let (a, b) = ((Button::South.bit(), [0.0; 6]), (Button::East.bit(), [0.0; 6]));
        let mut last = Some(a);
        assert!(seat_states(&mut last, a, None, false, true, false).is_empty());
        assert_eq!(seat_states(&mut last, b, None, true, true, false), [NEUTRAL, b]);
        assert_eq!(seat_states(&mut last, b, None, false, false, true), [NEUTRAL], "the gate after a pause");
        assert_eq!(seat_states(&mut last, b, None, false, true, false), [b]);
    }

    #[test]
    fn monotonic_pause_gap_arms_resume_gate_even_before_sigcont_handler_runs() {
        let t0 = Instant::now();
        let mut gate = ResumeGate::new(t0, 5);
        assert!(!gate.observe(t0 + Duration::from_millis(10), 5));
        assert_eq!(gate.state(), GateState::Open);
        // Same SIGCONT sequence number, but monotonic time jumped by >= PAUSE_GAP.
        let after_stop = t0 + Duration::from_millis(10) + PAUSE_GAP;
        assert!(gate.observe(after_stop, 5), "monotonic gap must also arm resume gate");
        assert!(matches!(gate.state(), GateState::Draining { .. }));
        assert!(!gate.poll(after_stop + Duration::from_millis(10), 0));
        assert!(gate.poll(after_stop + RESUME_DRAIN, 0), "with buttons == 0, gate opens once drain completes");
        assert_eq!(gate.state(), GateState::Open);
    }

    #[test]
    fn sigcont_handler_increments_sequence_counter_without_terminating() {
        install_sigcont_handler();
        let before = SIGCONT_SEQ.load(Ordering::SeqCst);
        unsafe { libc::raise(libc::SIGCONT); }
        let after = SIGCONT_SEQ.load(Ordering::SeqCst);
        assert!(after > before, "SIGCONT handler must advance SIGCONT_SEQ ({before} -> {after})");
    }

    #[test]
    fn decoder_syn_dropped_resync_releases_stuck_buttons_and_keeps_live_ones() {
        let mut dec = super::super::decode::Decoder::with_caps(
            3,
            0x1209,
            0x0001,
            1,
            "Test Pad",
            vec![KeyCode::BTN_SOUTH.0, KeyCode::BTN_EAST.0],
            vec![],
        );
        // Both buttons pressed before kernel ring overflow.
        dec.event(0, InputEvent::new(1, KeyCode::BTN_SOUTH.0, 1));
        dec.event(0, InputEvent::new(1, KeyCode::BTN_EAST.0, 1));
        // After SYN_DROPPED, kernel reports only BTN_EAST still pressed (BTN_SOUTH release was dropped).
        let synced = dec.resync_state(0, &[KeyCode::BTN_EAST.0], &[]);
        assert!(
            matches!(synced.as_slice(), [PadEvent::Button { source: 0, button: Button::South, pressed: false }]),
            "expected BTN_SOUTH release, got {synced:?}"
        );
    }

    #[test]
    fn bridge_seats_live_dock_swap_promotes_external_flushes_changed_seats_and_zero_lockout_recovers() {
        let dir = crate::testutil::TestDir::new("pad-bridge-dock");
        let eff_path = dir.join("effective-players.json");
        let builtin = super::super::Controller::builtin();
        let bt = super::super::Controller { key: "bt:a".into(), name: "DualSense".into(), gamepad: true, node: "/dev/input/event9".into() };
        let both = vec![builtin.clone(), bt.clone()];

        let mut watch = EffectiveOrderWatch::at(eff_path.clone(), &dir);
        let mut bridge = BridgeSeats::new(watch.current().clone(), &both);
        assert_eq!(bridge.seats.keys(), ["builtin", "bt:a", "", ""]);

        // Dock live: write effective file, poll detects it, swaps seats and marks P1+P2 for neutral button flush.
        EffectiveOrder { order: vec!["builtin".into()], dock_prefer_external: true, exact: false }
            .write_at(&eff_path)
            .unwrap();
        let updated = watch.poll(Instant::now() + Duration::from_secs(1)).expect("order change detected");
        let mask = bridge.apply_order(updated, &both);
        assert_eq!(mask, 0b11, "both P1 and P2 changed and require neutral flush");
        assert_eq!(bridge.seats.keys(), ["bt:a", "builtin", "", ""]);

        // BT controller disconnects mid-game while docked -> builtin recovers P1 immediately (Zero-Lockout!).
        let mask_dc = bridge.on_roster(&[builtin.clone()]);
        assert_eq!(mask_dc, 0b11);
        assert_eq!(bridge.seats.keys(), ["builtin", "", "", ""]);

        // BT controller reconnects mid-game while docked -> promoted back to P1.
        let mask_rc = bridge.on_roster(&both);
        assert_eq!(mask_rc, 0b11);
        assert_eq!(bridge.seats.keys(), ["bt:a", "builtin", "", ""]);

        // Undock: clear effective file -> returns to builtin = P1.
        EffectiveOrder::clear_at(&eff_path);
        let reverted = watch.poll(Instant::now() + Duration::from_secs(2)).expect("undock detected");
        let mask_out = bridge.apply_order(reverted, &both);
        assert_eq!(mask_out, 0b11);
        assert_eq!(bridge.seats.keys(), ["builtin", "bt:a", "", ""]);
    }
}
