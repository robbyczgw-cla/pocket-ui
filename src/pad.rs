//! Controller state, fed by evdev on Linux and by the keyboard on the desktop preview.

#[cfg(target_os = "linux")]
#[path = "pad_linux_decode.rs"]
pub mod decode;
#[cfg(target_os = "linux")]
#[path = "pad_bridge.rs"]
pub mod bridge;
#[cfg(target_os = "linux")]
#[path = "pad_chords.rs"]
pub mod chords;

#[path = "pad_bindings.rs"]
pub mod bindings;

use std::collections::VecDeque;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Button {
    Up, Down, Left, Right,
    South, East, North, West,
    L1, R1, L2, R2, L3, R3,
    Select, Start, Mode, Back,
    Power, VolUp, VolDown,
    /// The TrimUI Brick's two extra keys beside the screen (`brick_hw`); no other pad has them.
    #[cfg(feature = "brick")]
    F1,
    #[cfg(feature = "brick")]
    F2,
}

impl Button {
    #[cfg(not(feature = "brick"))]
    pub const ALL: [Button; 21] = [
        Button::Up, Button::Down, Button::Left, Button::Right,
        Button::South, Button::East, Button::North, Button::West,
        Button::L1, Button::R1, Button::L2, Button::R2, Button::L3, Button::R3,
        Button::Select, Button::Start, Button::Mode, Button::Back,
        Button::Power, Button::VolUp, Button::VolDown,
    ];

    #[cfg(feature = "brick")]
    pub const ALL: [Button; 23] = [
        Button::Up, Button::Down, Button::Left, Button::Right,
        Button::South, Button::East, Button::North, Button::West,
        Button::L1, Button::R1, Button::L2, Button::R2, Button::L3, Button::R3,
        Button::Select, Button::Start, Button::Mode, Button::Back,
        Button::Power, Button::VolUp, Button::VolDown,
        Button::F1, Button::F2,
    ];

    fn index(self) -> usize {
        Self::ALL.iter().position(|b| *b == self).unwrap()
    }

    /// This button's bit in a mask of `Button`s (`Mux::buttons_of`).
    pub fn bit(self) -> u32 {
        1 << self.index()
    }

    pub fn label(self) -> &'static str {
        match self {
            Button::Up => "UP", Button::Down => "DOWN", Button::Left => "LEFT", Button::Right => "RIGHT",
            Button::South => "SOUTH", Button::East => "EAST", Button::North => "NORTH", Button::West => "WEST",
            Button::L1 => "L1", Button::R1 => "R1", Button::L2 => "L2", Button::R2 => "R2",
            Button::L3 => "L3", Button::R3 => "R3",
            Button::Select => "SELECT", Button::Start => "START", Button::Mode => "HOME", Button::Back => "BACK",
            Button::Power => "POWER", Button::VolUp => "VOL+", Button::VolDown => "VOL-",
            #[cfg(feature = "brick")]
            Button::F1 => "F1",
            #[cfg(feature = "brick")]
            Button::F2 => "F2",
        }
    }
}

pub const STICK_DEADZONE: f32 = 0.15;
/// A stick counts as somebody using the device only past this. The menus' `STICK_DEADZONE` is smaller, but the
/// Mini V2's left stick already rests at about +0.12 and drifts a few hundredths with warmth: past 0.15 it would keep
/// a lying device "in use".
pub const ACTIVITY_STICK: f32 = 0.35;
/// An analog trigger counts as somebody using the device past half its travel.
pub const ACTIVITY_TRIGGER: f32 = 0.5;

/// The one rule for "somebody is using the device" (waking a dark screen, the sleep timers, the UI's own quiet
/// spells): a button pressed, a stick pushed well out, a trigger pulled half way. Releases, stick drift and resting
/// offsets, a controller connecting and the lid are not. Motion sensors and controller touchpads never get here:
/// `linux::is_wanted` does not read them.
pub fn counts_as_input(e: &PadEvent) -> bool {
    match e {
        PadEvent::Button { pressed, .. } => *pressed,
        PadEvent::Axis { axis: Axis::L2 | Axis::R2, value, .. } => *value > ACTIVITY_TRIGGER,
        PadEvent::Axis { value, .. } => value.abs() > ACTIVITY_STICK,
        PadEvent::Raw { .. } | PadEvent::Connected { .. } | PadEvent::Disconnected { .. } | PadEvent::Lid { .. } => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Axis { LeftX, LeftY, RightX, RightY, L2, R2 }

impl Axis {
    pub const ALL: [Axis; 6] = [Axis::LeftX, Axis::LeftY, Axis::RightX, Axis::RightY, Axis::L2, Axis::R2];

    fn index(self) -> usize {
        Self::ALL.iter().position(|a| *a == self).unwrap()
    }
}

/// Hardware identity and raw evdev details carried on `PadEvent::Raw` so diagnostic logging
/// (`Test buttons`) can report the exact VID:PID, version, evdev code and capability index
/// without cluttering the short on-screen label.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawKey {
    pub bus: u16,
    pub vendor: u16,
    pub product: u16,
    pub version: u16,
    pub code: u16,
    pub index: Option<usize>,
    pub value: i32,
}

#[derive(Clone, Debug)]
pub enum PadEvent {
    Button { source: usize, button: Button, pressed: bool },
    Axis { source: usize, axis: Axis, value: f32 },
    /// A key or axis we do not map yet, shown raw in the log.
    Raw { source: usize, text: String, key: Option<RawKey> },
    /// `supervise` opened a device: which controller it belongs to. Comes before any other event of `source`.
    Connected { source: usize, controller: Controller },
    /// The device of `source` is gone; the releases of what it held came just before.
    Disconnected { source: usize },
    /// The Flip 2's lid (`SW_LID` of its hall sensor, a `gpio-keys` device): closed or opened; on the RG Rotate its
    /// swivel turned or opened (`lid_at_start` also sends the level a swivel already had when its reader started).
    /// Sleep acts on it (docs/SLEEP.md "Lid"), and the pad reader keeps `touch::SWIVEL` with it.
    Lid { source: usize, closed: bool },
}

/// A lid reader just started: the switch's level (`EVIOCGSW`; `None` when the device has no `SW_LID` or the read
/// failed) as an event, because the kernel only reports changes. Only for a swivel that turns the screen
/// (`Model::lid_turns_screen`, the RG Rotate): started turned, the touch panel must be turned from the first tap
/// (`touch::SWIVEL`). A real lid (the Flip 2) closed at start sends nothing, as before: it is only logged.
pub fn lid_at_start(source: usize, level: Option<bool>, turns_screen: bool) -> Option<PadEvent> {
    let closed = level?;
    println!("pad: source {source} {} at start", match (turns_screen, closed) {
        (true, true) => "swivel turned",
        (true, false) => "swivel open",
        (false, true) => "lid closed (left alone)",
        (false, false) => "lid open",
    });
    turns_screen.then_some(PadEvent::Lid { source, closed })
}

/// What a lid reader does with each of its lid events before passing it on: the level goes to `swivel` (`touch::SWIVEL`),
/// tagged with the reader's source, so a retiring reader can't undo its replacement's level (`touch::Swivel::publish`).
/// Linux only: on Android `crate::touch` is the touch UI (`touch_ui.rs`) and no reader has a lid.
#[cfg(target_os = "linux")]
pub fn publish_lid(swivel: &crate::touch::Swivel, e: &PadEvent) {
    if let PadEvent::Lid { source, closed } = *e {
        if !swivel.publish(source, closed) {
            println!("pad: source {source}'s lid level ignored, a newer reader has published one");
        }
    }
}

/// The key of the Pocket's own controls: every device that is part of the handheld (InputPlumber's virtual pad and
/// keyboard, the volume and power keys) belongs to this one controller.
pub const BUILTIN: &str = "builtin";

/// One controller, as both programs name it (`linux::identify`): several devices can be one controller (the Pocket's
/// pad, its keyboard and its keys are all `BUILTIN`), a Bluetooth or USB controller is one of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Controller {
    /// The same in pocket-ui and pocket-core and across reconnects (`controller_key`): `builtin`, `bt:<address>`,
    /// `usb:…`. Players are remembered by it (`players`).
    pub key: String,
    /// What the device calls itself ("Sony Interactive Entertainment DualSense Wireless Controller").
    pub name: String,
    /// A gamepad (it has a south face button), not only keys (a headset's volume buttons): only gamepads are players.
    pub gamepad: bool,
    /// The event node, for its rumble (`rumble`).
    pub node: String,
}

impl Controller {
    /// What a source nobody introduced belongs to: the desktop preview's keyboard, the command FIFO, tests.
    pub fn builtin() -> Controller {
        Controller { key: BUILTIN.into(), name: "Pocket".into(), gamepad: true, node: String::new() }
    }

    pub fn is_builtin(&self) -> bool {
        self.key == BUILTIN
    }
}

/// `BUS_USB` and `BUS_BLUETOOTH` of linux/input.h.
pub const BUS_USB: u16 = 0x03;
pub const BUS_BLUETOOTH: u16 = 0x05;

/// Which controller a device is part of, from what the kernel says about it: `uniq` (a Bluetooth controller's
/// address), `phys`, the bus and the device's place in sysfs (`/sys/class/input/eventN/device`, resolved).
/// - Bluetooth: its own controller, also when bluetoothd makes it through uhid (Bluetooth LE pads such as newer Xbox
///   controllers are virtual devices on the Bluetooth bus).
/// - USB, below one of the USB host's root hubs in sysfs (`/usbN/`): a controller on the USB-C port.
/// - Everything else is the Pocket: the platform's keys and InputPlumber's virtual pad and keyboard (InputPlumber
///   presents the built-in pad as a virtual DualSense on the USB bus, through uhid, so the name is no help), and a built-in
///   pad that only says USB: AURKNIX's `rocknix-joypad` on the MiniLoong Pocket 1 takes BUS_USB by default, from
///   `/sys/devices/platform/…`, where no USB port is.
pub fn controller_key(bus: u16, vendor: u16, product: u16, uniq: &str, phys: &str, sysfs: &str) -> String {
    let uniq = uniq.trim().to_ascii_lowercase();
    let own = |kind: &str| {
        if uniq.is_empty() {
            format!("{kind}:{vendor:04x}:{product:04x}:{}", phys.trim())
        } else {
            format!("{kind}:{uniq}")
        }
    };
    if bus == BUS_BLUETOOTH {
        own("bt")
    } else if bus == BUS_USB && !sysfs.contains("/virtual/") && on_usb_port(sysfs) {
        own("usb")
    } else {
        BUILTIN.into()
    }
}

/// Whether a device's sysfs place is below a USB root hub (`/sys/devices/…/usb1/1-1/…`): a USB device, not a platform one.
fn on_usb_port(sysfs: &str) -> bool {
    sysfs.split('/').any(|part| part.len() > 3 && part.starts_with("usb") && part[3..].bytes().all(|b| b.is_ascii_digit()))
}

/// What one device has down right now.
struct Source {
    controller: Controller,
    /// When it was connected, for the order of `Mux::controllers`.
    seq: u64,
    buttons: u32,
    axes: [f32; 6],
}

/// Several devices as one pad: every device's buttons and sticks are kept apart, and what goes on is
/// the state of all of them together. A button is down while any device holds it, so a second controller pressing and
/// letting go of a button the first one holds changes nothing; a stick or trigger is the one pushed furthest. A device
/// that goes away (`Disconnected`) lets go of only what it held itself.
///
/// pocket-ui feeds every pad event through one (`PadState::merge`); pocket-core through `players::Inputs`, which also
/// reads each controller on its own for its player.
#[derive(Default)]
pub struct Mux {
    sources: std::collections::BTreeMap<usize, Source>,
    /// The device whose press made a button go down: the release is reported under its number too.
    owner: [Option<usize>; Button::ALL.len()],
    next_seq: u64,
}

impl Mux {
    /// Takes one event of one device; returns what changed for all of them together: nothing (another device holds
    /// the button already), the event itself, or for a device that went away the releases it causes.
    /// `Connected` and `Disconnected` themselves are not passed on.
    pub fn feed(&mut self, ev: PadEvent) -> Vec<PadEvent> {
        let mut out = Vec::new();
        match ev {
            PadEvent::Connected { source, controller } => {
                // Source numbers are never reused; a second introduction only renames.
                let seq = self.next_seq;
                self.next_seq += 1;
                match self.sources.get_mut(&source) {
                    Some(s) => s.controller = controller,
                    None => {
                        self.sources.insert(source, Source { controller, seq, buttons: 0, axes: [0.0; 6] });
                    }
                }
            }
            PadEvent::Disconnected { source } => {
                if !self.sources.contains_key(&source) {
                    return out;
                }
                let buttons = self.buttons();
                let axes: Vec<f32> = Axis::ALL.iter().map(|a| self.axis(*a)).collect();
                self.sources.remove(&source);
                for b in Button::ALL {
                    if buttons & b.bit() != 0 && !self.is_pressed(b) {
                        let owner = self.owner[b.index()].take().unwrap_or(source);
                        out.push(PadEvent::Button { source: owner, button: b, pressed: false });
                    }
                }
                for (a, was) in Axis::ALL.iter().zip(axes) {
                    let now = self.axis(*a);
                    if now != was {
                        out.push(PadEvent::Axis { source, axis: *a, value: now });
                    }
                }
            }
            PadEvent::Button { source, button, pressed } => {
                let was = self.is_pressed(button);
                let s = self.source(source);
                if pressed {
                    s.buttons |= button.bit();
                } else {
                    s.buttons &= !button.bit();
                }
                let now = self.is_pressed(button);
                if now != was {
                    let at = button.index();
                    let source = if now { *self.owner[at].insert(source) } else { self.owner[at].take().unwrap_or(source) };
                    out.push(PadEvent::Button { source, button, pressed: now });
                }
            }
            PadEvent::Axis { source, axis, value } => {
                let was = self.axis(axis);
                self.source(source).axes[axis.index()] = value;
                let now = self.axis(axis);
                if now != was {
                    out.push(PadEvent::Axis { source, axis, value: now });
                }
            }
            PadEvent::Raw { .. } | PadEvent::Lid { .. } => out.push(ev),
        }
        out
    }

    fn source(&mut self, source: usize) -> &mut Source {
        let seq = self.next_seq;
        let s = self.sources.entry(source).or_insert_with(|| Source { controller: Controller::builtin(), seq, buttons: 0, axes: [0.0; 6] });
        if s.seq == seq {
            self.next_seq += 1;
        }
        s
    }

    /// Down on any device.
    pub fn is_pressed(&self, b: Button) -> bool {
        self.buttons() & b.bit() != 0
    }

    fn buttons(&self) -> u32 {
        self.sources.values().fold(0, |m, s| m | s.buttons)
    }

    /// The axis of the device that pushes it furthest.
    pub fn axis(&self, a: Axis) -> f32 {
        furthest(self.sources.values().map(|s| s.axes[a.index()]))
    }

    /// The buttons (`Button::bit`) one controller holds, all its devices together.
    pub fn buttons_of(&self, key: &str) -> u32 {
        self.sources.values().filter(|s| s.controller.key == key).fold(0, |m, s| m | s.buttons)
    }

    /// The buttons held on the controller `source` belongs to, on any of its devices.
    pub fn held_with(&self, source: usize) -> u32 {
        self.buttons_of(self.key_of(source))
    }

    /// Whether one controller holds all of `mask` (`Button::bit`): two controllers' buttons do not add up.
    pub fn one_controller_holds(&self, mask: u32) -> bool {
        self.sources.values().any(|s| self.buttons_of(&s.controller.key) & mask == mask)
    }

    /// One controller's sticks and triggers, in `Axis::ALL` order.
    pub fn axes_of(&self, key: &str) -> [f32; 6] {
        std::array::from_fn(|i| furthest(self.sources.values().filter(|s| s.controller.key == key).map(|s| s.axes[i])))
    }

    /// The key of the controller a device belongs to (`controller_of` without the copy).
    pub fn key_of(&self, source: usize) -> &str {
        self.sources.get(&source).map_or(BUILTIN, |s| s.controller.key.as_str())
    }

    /// The controller a device belongs to; the Pocket for one that was never introduced.
    pub fn controller_of(&self, source: usize) -> Controller {
        self.sources.get(&source).map_or_else(Controller::builtin, |s| s.controller.clone())
    }

    /// The controllers connected now, each once, in the order they came (the first device of each counts).
    pub fn controllers(&self) -> Vec<Controller> {
        let mut by_seq: Vec<&Source> = self.sources.values().collect();
        by_seq.sort_by_key(|s| s.seq);
        let mut out: Vec<Controller> = Vec::new();
        for s in by_seq {
            match out.iter_mut().find(|c| c.key == s.controller.key) {
                // A controller is a gamepad when one of its devices is; its node is that device's (for rumble).
                Some(c) if s.controller.gamepad && !c.gamepad => *c = s.controller.clone(),
                Some(_) => {}
                None => out.push(s.controller.clone()),
            }
        }
        out
    }

    /// Forgets what is held (input that may have been missed: pocket-ui after a game, see `PadState::let_go`); the
    /// devices stay known.
    pub fn let_go(&mut self) {
        for s in self.sources.values_mut() {
            s.buttons = 0;
            s.axes = [0.0; 6];
        }
        self.owner = Default::default();
    }
}

/// The value furthest from rest (0); the first of equals.
fn furthest(values: impl Iterator<Item = f32>) -> f32 {
    values.fold(0.0, |best: f32, v| if v.abs() > best.abs() { v } else { best })
}

/// pocket-ui's pad: every device merged (`Mux`), the sticks with their dead zone, and the last events for hello-pad.
pub struct PadState {
    mux: Mux,
    pub left: (f32, f32),
    pub right: (f32, f32),
    pub l2: f32,
    pub r2: f32,
    pub sources: Vec<String>,
    pub log: VecDeque<(Instant, String)>,
    pub events: u64,
}

impl PadState {
    pub fn new(sources: Vec<String>) -> Self {
        Self {
            mux: Mux::default(),
            left: (0.0, 0.0),
            right: (0.0, 0.0),
            l2: 0.0,
            r2: 0.0,
            sources,
            log: VecDeque::new(),
            events: 0,
        }
    }

    /// Down on any controller.
    pub fn is_pressed(&self, b: Button) -> bool {
        self.mux.is_pressed(b)
    }

    /// Down now on the controller `source` belongs to, any of its devices: for two buttons that count together only on one
    /// controller. It is the pad as it is, also after releases a page or the sleep never passed on.
    pub fn same_controller_holds(&self, source: usize, b: Button) -> bool {
        self.mux.held_with(source) & b.bit() != 0
    }

    /// The controllers connected now, in the order they came.
    pub fn controllers(&self) -> Vec<Controller> {
        self.mux.controllers()
    }

    pub fn controller_of(&self, source: usize) -> Controller {
        self.mux.controller_of(source)
    }

    /// Takes one event of one device and returns what changed for the pad as a whole (`Mux::feed`): what pocket-ui
    /// acts on. A second controller's press of a held button, and its release, come back as nothing.
    pub fn merge(&mut self, ev: PadEvent) -> Vec<PadEvent> {
        self.events += 1;
        let line = match &ev {
            PadEvent::Button { source, button, pressed } => Some(format!("{} {}  src {}", button.label(), if *pressed { "down" } else { "up" }, source)),
            PadEvent::Raw { source, text, .. } => Some(format!("{}  src {}", text, source)),
            PadEvent::Connected { source, controller } => Some(format!("{} connected  src {}", controller.name, source)),
            PadEvent::Disconnected { source } => Some(format!("disconnected  src {}", source)),
            PadEvent::Lid { source, closed } => Some(format!("lid {}  src {}", if *closed { "closed" } else { "open" }, source)),
            PadEvent::Axis { .. } => None,
        };
        if let Some(line) = line {
            self.log.push_front((Instant::now(), line));
            self.log.truncate(9);
        }
        let out = self.mux.feed(ev);
        for e in &out {
            if let PadEvent::Axis { axis, value, .. } = *e {
                // The Mini V2 left stick rests around +0.12, so small values count as centered.
                let value = if matches!(axis, Axis::L2 | Axis::R2) || value.abs() >= STICK_DEADZONE { value } else { 0.0 };
                match axis {
                    Axis::LeftX => self.left.0 = value,
                    Axis::LeftY => self.left.1 = value,
                    Axis::RightX => self.right.0 = value,
                    Axis::RightY => self.right.1 = value,
                    Axis::L2 => self.l2 = value,
                    Axis::R2 => self.r2 = value,
                }
            }
        }
        out
    }

    /// `merge`, for callers that only keep the state.
    pub fn apply(&mut self, ev: &PadEvent) {
        self.merge(ev.clone());
    }

    /// Lets go of everything (pocket-ui after a game or an app: stick movements were thinned out while it ran, see
    /// `idle::StickThrottle`). The controllers stay known.
    pub fn let_go(&mut self) {
        self.mux.let_go();
        (self.left, self.right, self.l2, self.r2) = ((0.0, 0.0), (0.0, 0.0), 0.0, 0.0);
    }
}

/// Which buttons and sticks one device left "down", so they can be let go when it disappears.
#[derive(Default)]
pub struct Held {
    buttons: Vec<Button>,
    axes: Vec<(Axis, f32)>,
}

impl Held {
    pub fn observe(&mut self, ev: &PadEvent) {
        match *ev {
            PadEvent::Button { button, pressed, .. } => {
                self.buttons.retain(|b| *b != button);
                if pressed {
                    self.buttons.push(button);
                }
            }
            PadEvent::Axis { axis, value, .. } => {
                self.axes.retain(|(a, _)| *a != axis);
                if value != 0.0 {
                    self.axes.push((axis, value));
                }
            }
            PadEvent::Raw { .. } | PadEvent::Connected { .. } | PadEvent::Disconnected { .. } | PadEvent::Lid { .. } => {}
        }
    }

    /// Events that undo everything still held (button up, stick and trigger back to rest); empties the tracker.
    pub fn release(&mut self, source: usize) -> Vec<PadEvent> {
        let buttons = std::mem::take(&mut self.buttons).into_iter().map(|button| PadEvent::Button { source, button, pressed: false });
        let axes = std::mem::take(&mut self.axes).into_iter().map(|(axis, _)| PadEvent::Axis { source, axis, value: 0.0 });
        buttons.chain(axes).collect()
    }

    /// Events emitted when a controller disconnects: releases for held inputs except buttons whose release triggers a
    /// tap or hold action (`Power`, and `North` and `West`: X and Y, which of them is which the Button layout decides),
    /// followed by `Disconnected` so downstream handlers disarm before `Mux` clears the pulled device's held state.
    pub fn disconnect(&mut self, source: usize) -> Vec<PadEvent> {
        let mut out: Vec<PadEvent> = self
            .release(source)
            .into_iter()
            .filter(|e| !matches!(e, PadEvent::Button { button: Button::Power | Button::North | Button::West, .. }))
            .collect();
        out.push(PadEvent::Disconnected { source });
        out
    }
}

/// Input that comes before the UI thread can take it. The pads are opened first thing in `main`, on a thread, before
/// the event loop exists (its proxy is what carries events to the UI thread): a press reaches the kernel's queue of a
/// device only once the device is open, and one that came before was lost. On the Mini V2 (2026-10-26) Home was on
/// the screen at about 190 ms after `systemctl start essway`, but a press at about 210 ms did nothing; the pads were
/// opened only after the event loop had been built. Until `attach` the events wait here in the order they came,
/// then go through the deliverer; from then on straight through, on the reader's thread as before.
pub struct Early<E> {
    state: std::sync::Mutex<EarlyState<E>>,
}

type Deliver<E> = Box<dyn Fn(E) -> bool + Send + Sync>;

enum EarlyState<E> {
    Waiting(Vec<E>),
    Attached(Deliver<E>),
}

impl<E> Default for Early<E> {
    fn default() -> Self {
        Early { state: std::sync::Mutex::new(EarlyState::Waiting(Vec::new())) }
    }
}

impl<E> Early<E> {
    /// Events kept before `attach`; later ones are dropped (a stuck event loop is not waited for with all memory).
    pub const LIMIT: usize = 4096;

    /// An event from a reader: kept until `attach`, else delivered. False when the deliverer says nobody listens.
    pub fn send(&self, e: E) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        match &mut *state {
            EarlyState::Waiting(kept) => {
                if kept.len() < Self::LIMIT {
                    kept.push(e);
                }
                true
            }
            EarlyState::Attached(deliver) => deliver(e),
        }
    }

    /// The UI thread can take events now: what waited goes first, in order (under the same lock, so an event that
    /// comes meanwhile waits for them), then everything else as it comes.
    pub fn attach(&self, deliver: impl Fn(E) -> bool + Send + Sync + 'static) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if let EarlyState::Waiting(kept) = &mut *state {
            for e in kept.drain(..) {
                deliver(e);
            }
        }
        *state = EarlyState::Attached(Box::new(deliver));
    }

    /// How many events wait for `attach` (0 once attached).
    pub fn waiting(&self) -> usize {
        match &*self.state.lock().unwrap_or_else(|p| p.into_inner()) {
            EarlyState::Waiting(kept) => kept.len(),
            EarlyState::Attached(_) => 0,
        }
    }
}

/// Closes an input device on a thread of its own (`input-close`) and returns at once. Closing an evdev node waits
/// in the kernel for an RCU grace period, and for the driver to power the device down when it was its last reader:
/// on the Mini V2 (2026-10-26) 7 to 45 ms per node, about 110 ms for the six nodes the pad scan opens, looks at and
/// doesn't keep (the haptics, the DualSense's touchpad and jack, a volume key, the touch panel, the DP jack). Closed
/// in turn on the scanning thread, they kept InputPlumber's pad, whose node comes last, closed until about 220 ms after
/// the start, well after the first frame (about 60 ms): a press in between was lost. The touch screen's search
/// opens every node and keeps one, the same way. When the thread can't be started the device is closed here.
pub fn close_later(device: Box<dyn Send>) {
    static CLOSER: std::sync::OnceLock<Option<std::sync::mpsc::Sender<Box<dyn Send>>>> = std::sync::OnceLock::new();
    let closer = CLOSER.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<Box<dyn Send>>();
        std::thread::Builder::new().name("input-close".into()).spawn(move || rx.into_iter().for_each(drop)).ok().map(|_| tx)
    });
    if let Some(tx) = closer {
        if let Err(back) = tx.send(device) {
            drop(back.0);
        }
    }
}

/// Why a pump returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PumpEnd {
    /// Reading failed: the device was unplugged, unpaired or destroyed.
    DeviceGone,
    /// `send` refused an event: the receiver is gone, there is no point in reading on.
    Closed,
}

/// One event node as the supervisor sees it: its path and an identity that changes when the node is
/// deleted and created again (rdev, inode, ctime).
pub type Node = (String, u64);

/// What probing one node found.
pub enum Probe<D> {
    /// A gamepad or a power/volume device: its display name and the open device.
    Wanted(String, D),
    /// Opened fine, but not a device we read (touchscreen, sensor); not probed again until the node is recreated.
    NotWanted,
    /// Could not be opened (just removed, no permission, dead node); tried again next time.
    Failed,
}

/// The `event*` nodes in `dir` (/dev/input), sorted, each with an identity that changes when the node is deleted and
/// created again (a pad that came back has another inode or ctime). A controller paired or reconnected over
/// Bluetooth is a new node here: the supervisor opens it on its next look (`Supervisor::tick`, once a second).
pub fn event_nodes(dir: &std::path::Path) -> Vec<Node> {
    use std::os::unix::fs::MetadataExt;
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut nodes: Vec<Node> = entries
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().starts_with("event"))
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            let id = m.rdev() ^ m.ino().rotate_left(17) ^ (m.ctime() as u64).rotate_left(31) ^ (m.ctime_nsec() as u64).rotate_left(47);
            Some((e.path().to_string_lossy().into_owned(), id))
        })
        .collect();
    nodes.sort();
    nodes
}

/// Wakes the device supervisor when something changes in a directory (/dev/input): inotify, so a pad that comes back
/// (after a deep sleep, InputPlumber made its virtual pad again) is opened at once instead of at the next once-a-second
/// look.
#[cfg(target_os = "linux")]
pub struct DirWatch {
    fd: std::os::fd::OwnedFd,
}

#[cfg(target_os = "linux")]
impl DirWatch {
    /// None when inotify can't be had (then the caller looks once a second, as before).
    pub fn new(dir: &std::path::Path) -> Option<DirWatch> {
        use std::os::fd::FromRawFd;
        use std::os::unix::ffi::OsStrExt;
        // SAFETY: inotify_init1 takes flags only and returns a new descriptor or -1.
        let raw = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if raw < 0 {
            return None;
        }
        // SAFETY: `raw` is a descriptor we own from here on.
        let fd = unsafe { std::os::fd::OwnedFd::from_raw_fd(raw) };
        let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
        let mask = libc::IN_CREATE | libc::IN_DELETE | libc::IN_ATTRIB | libc::IN_MOVED_TO | libc::IN_MOVED_FROM;
        // SAFETY: a valid descriptor and a NUL-terminated path that lives through the call.
        if unsafe { libc::inotify_add_watch(std::os::fd::AsRawFd::as_raw_fd(&fd), path.as_ptr(), mask) } < 0 {
            return None;
        }
        Some(DirWatch { fd })
    }

    /// Returns when something in the directory changed, or after `timeout`. Changes that come in a burst (udev
    /// creates the node, then sets its owner and mode) are taken together: one look after the burst.
    pub fn wait(&self, timeout: std::time::Duration) -> bool {
        use std::os::fd::AsRawFd;
        let fd = self.fd.as_raw_fd();
        let poll = |ms: i32| {
            let mut p = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
            // SAFETY: one pollfd that lives through the call.
            unsafe { libc::poll(&mut p, 1, ms) > 0 && p.revents & libc::POLLIN != 0 }
        };
        let drain = || {
            let mut buf = [0u8; 4096];
            // SAFETY: reads into a buffer of the length given; the descriptor is non-blocking.
            while unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) } > 0 {}
        };
        if !poll(timeout.as_millis().min(i32::MAX as u128) as i32) {
            return false;
        }
        drain();
        // The rest of the burst, a few ms behind its first event (at most 200 ms of it: then it is looked at anyway).
        for _ in 0..10 {
            if !poll(20) {
                break;
            }
            drain();
        }
        true
    }
}

/// The device directory, fakeable in tests.
pub trait DeviceBus {
    type Dev;
    fn nodes(&mut self) -> Vec<Node>;
    fn open(&mut self, node: &str) -> Probe<Self::Dev>;
}

pub struct Started<D> {
    pub source: usize,
    pub node: String,
    pub name: String,
    pub dev: D,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    stop: std::sync::Arc<ReaderStop>,
}

/// Retiring a node must also wake its reader: an open fd can still be valid after a node/udev metadata change.
/// Linux readers poll this eventfd alongside evdev, so idle pads need neither a timer nor another physical press.
struct ReaderStop {
    active: std::sync::atomic::AtomicBool,
    #[cfg(target_os = "linux")]
    wake: Option<std::os::fd::OwnedFd>,
}

impl ReaderStop {
    fn new() -> Self {
        Self {
            active: std::sync::atomic::AtomicBool::new(true),
            #[cfg(target_os = "linux")]
            wake: {
                use std::os::fd::FromRawFd;
                // SAFETY: eventfd returns a fresh owned descriptor, or -1 on failure.
                let fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
                (fd >= 0).then(|| unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) })
            },
        }
    }

    #[cfg(target_os = "linux")]
    fn active(&self) -> bool { self.active.load(std::sync::atomic::Ordering::Acquire) }

    fn cancel(&self) {
        if !self.active.swap(false, std::sync::atomic::Ordering::AcqRel) { return; }
        #[cfg(target_os = "linux")]
        if let Some(fd) = &self.wake {
            use std::os::fd::AsRawFd;
            let value = 1u64;
            loop {
                // SAFETY: a valid eventfd and an eight-byte value alive for the write; never blocking.
                let written = unsafe { libc::write(fd.as_raw_fd(), (&value as *const u64).cast(), std::mem::size_of_val(&value)) };
                if written >= 0 || std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted { break; }
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Lost {
    pub source: usize,
    pub node: String,
    pub name: String,
}

pub struct Tick<D> {
    pub started: Vec<Started<D>>,
    pub lost: Vec<Lost>,
}

/// Decides which devices to read: new ones are opened, dead ones forgotten, nothing is opened twice.
#[derive(Default)]
pub struct Supervisor {
    /// Devices being read, by source number (never reused, so a late "ended" cannot hit a newer device).
    live: std::collections::BTreeMap<usize, LiveDev>,
    /// Nodes that opened fine but are not ours, with the identity they had.
    rejected: std::collections::HashMap<String, u64>,
    next_source: usize,
}

struct LiveDev {
    node: String,
    id: u64,
    name: String,
    stop: std::sync::Arc<ReaderStop>,
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        for live in self.live.values() { live.stop.cancel(); }
    }
}

impl Supervisor {
    /// Looks at the device directory: forgets devices whose node is gone or was recreated, opens new ones.
    pub fn tick<B: DeviceBus>(&mut self, bus: &mut B) -> Tick<B::Dev> {
        let nodes = bus.nodes();
        let mut tick = Tick { started: Vec::new(), lost: Vec::new() };
        let gone: Vec<usize> = self.live.iter().filter(|(_, l)| !nodes.iter().any(|(n, id)| *n == l.node && *id == l.id)).map(|(s, _)| *s).collect();
        tick.lost.extend(gone.into_iter().filter_map(|s| self.ended(s)));
        self.rejected.retain(|n, id| nodes.iter().any(|(m, mid)| m == n && mid == id));
        for (node, id) in nodes {
            if self.live.values().any(|l| l.node == node) || self.rejected.get(&node) == Some(&id) {
                continue;
            }
            match bus.open(&node) {
                Probe::Wanted(name, dev) => {
                    let source = self.next_source;
                    self.next_source += 1;
                    let stop = std::sync::Arc::new(ReaderStop::new());
                    self.live.insert(source, LiveDev { node: node.clone(), id, name: name.clone(), stop: stop.clone() });
                    tick.started.push(Started { source, node, name, dev, stop });
                }
                Probe::NotWanted => {
                    self.rejected.insert(node, id);
                }
                Probe::Failed => {}
            }
        }
        tick
    }

    /// The pump of `source` ended (read error): forget it so its node can be opened again.
    /// `None` when it was already forgotten because its node vanished.
    pub fn ended(&mut self, source: usize) -> Option<Lost> {
        self.live.remove(&source).map(|l| {
            l.stop.cancel();
            Lost { source, node: l.node, name: l.name }
        })
    }
}

/// Android's gamepad keys (`KeyEvent.KEYCODE_*`), one table for the launcher and the player: a button a hint names is a
/// button that arrives (the launcher's game card offered "R2 Controls" while R2 never reached it, 10.11.2026 on an Odin 2 Mini).
pub mod android {
    use super::Button;
    /// Launcher: Android's A (the bottom face button) confirms like pocket-ui's A, its B goes back.
    pub fn button(key: i32) -> Option<Button> {
        Some(match key {
            19 => Button::Up,
            20 => Button::Down,
            21 => Button::Left,
            22 => Button::Right,
            23 | 96 => Button::East,
            4 | 97 => Button::South,
            99 => Button::North,
            100 => Button::West,
            102 => Button::L1,
            103 => Button::R1,
            104 => Button::L2,
            105 => Button::R2,
            106 => Button::L3,
            107 => Button::R3,
            108 => Button::Start,
            109 => Button::Select,
            _ => return None,
        })
    }
    /// The key a tap on a hint pill presses (Android's player, its list menu): `button`'s way back, one code per button.
    /// The player knew only B and A, so the pause menu's "< > Slot" and "< > Change" took no tap (04.12.2026).
    pub fn key(b: Button) -> Option<i32> {
        Some(match b {
            Button::Up => 19,
            Button::Down => 20,
            Button::Left => 21,
            Button::Right => 22,
            Button::East => 96,
            Button::South => 4,
            Button::North => 99,
            Button::West => 100,
            Button::L1 => 102,
            Button::R1 => 103,
            Button::L2 => 104,
            Button::R2 => 105,
            Button::L3 => 106,
            Button::R3 => 107,
            Button::Start => 108,
            Button::Select => 109,
            _ => return None,
        })
    }
    /// Where Android's A/B/X/Y sit on a pad. Android has no one answer: `BUTTON_A` is the letter printed on the
    /// button, and an Xbox pad prints A at the bottom while a Nintendo pad prints it on the right (AYN's Odin has
    /// both as its "Controller style"; a Switch Pro Controller's key layout is the Nintendo one).
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub enum Arrangement {
        /// A bottom, B right, X left, Y top (Android's own convention, and the default for a pad we don't know).
        #[default]
        Xbox,
        /// A right, B bottom, X top, Y left.
        Nintendo,
    }
    /// AYN's built-in pad. The Odin's "Controller style" (Settings → Controller style, `Settings.System
    /// flip_button_layout`) swaps the whole virtual device its input service shows: 2020:0112 "Xbox Wireless Controller"
    /// is the Xbox style (1), 2020:0111 "Odin Controller" the Odin style (0). The two have the same key layout; the
    /// service sends the evdev codes of the other buttons, which no input from below can tell, so the style is read from
    /// the device (read from OdinSettings.apk and `dumpsys input`). The Odin prints A at the bottom; Odin style sends
    /// `BUTTON_A` from the right button, Xbox style from the bottom one (pressed by hand, 15.11.2026, `recorded::ODIN`).
    pub fn is_odin_pad(vendor: u16, product: u16) -> bool {
        vendor == 0x2020 && matches!(product, 0x0111 | 0x0112)
    }
    /// The handheld's own pad, which has no vibrator of its own (its motor is the handheld's): the Odin's, and the Retroid
    /// Pocket Mini V2's (2022:3002 "Xbox Wireless Controller", a USB device Android calls external, `dumpsys input`
    /// 18.11.2026). Rumble for it goes to the handheld's motor, as Linux's `rumble::Target::Motor` for the built-in controls.
    pub fn is_handheld_pad(vendor: u16, product: u16) -> bool {
        is_odin_pad(vendor, product) || (vendor == 0x2022 && product == 0x3002)
    }
    /// Which arrangement a controller's letters follow when its identity says so: the Odin by its style (Xbox style:
    /// Xbox places; Odin style: A on the right, as on a Nintendo pad), Nintendo's own pads (Switch Pro, Joy-Con, NES/SNES
    /// Online, 8BitDo pads in Switch mode: vendor 057e) as Nintendo, every other as Xbox. A press's scan code does not tell
    /// instead: on the Odin 2 Mini a simulated 057e pad's right-hand button arrived as BUTTON_A with scan code 304 (the
    /// bottom one's), so Android or the driver rewrites it before an app sees it (11.11.2026).
    pub fn arrangement(vendor: u16, product: u16) -> Arrangement {
        if vendor == 0x2020 && product == 0x0111 || vendor == 0x057e {
            Arrangement::Nintendo
        } else {
            Arrangement::Xbox
        }
    }
    /// A pad whose letters its maker's id already tells: Nintendo's own (057e), Microsoft's (045e: Xbox pads and every
    /// pad in X-input mode) and Sony's (054c, the PlayStation shapes sit where Xbox letters do). Settings › Controls ›
    /// Buttons › Game buttons leaves them alone.
    pub fn known_maker(vendor: u16) -> bool {
        matches!(vendor, 0x057e | 0x045e | 0x054c)
    }
    /// Settings › Controls › Buttons › Game buttons (Android, settings.json `game_buttons`): where a handheld's own pad has
    /// its A in games. Android has no one answer (`Arrangement`): Retroid, Anbernic and AYN have a switch of their own that
    /// makes the right button send `BUTTON_A` ("Nintendo"), and nothing Android tells an app says which way it stands. Auto
    /// is the identity's answer (`arrangement`: the Odin by its Controller style, every other as Xbox). A choice applies to
    /// every pad but those whose maker tells (`known_maker`), so an Xbox or PlayStation pad picked up beside the handheld
    /// keeps its places. Menus are not touched: Android's A confirms there (`button_layout::effective_on`).
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[serde(rename_all = "lowercase")]
    pub enum GameButtons {
        #[default]
        Auto,
        /// A at the bottom (Android's own convention).
        Xbox,
        /// A on the right.
        Nintendo,
    }
    impl GameButtons {
        pub const ALL: [GameButtons; 3] = [GameButtons::Auto, GameButtons::Xbox, GameButtons::Nintendo];
        /// The value on the Settings row.
        pub fn label(self) -> &'static str {
            match self {
                GameButtons::Auto => "Auto",
                GameButtons::Xbox => "Xbox",
                GameButtons::Nintendo => "Nintendo",
            }
        }
        /// The next value to the right (`forward`) or left, round the three.
        pub fn step(self, forward: bool) -> GameButtons {
            let i = GameButtons::ALL.iter().position(|g| *g == self).unwrap_or(0);
            GameButtons::ALL[(i + if forward { 1 } else { 2 }) % 3]
        }
        /// Where this pad's A/B/X/Y sit in games with this choice.
        pub fn arrangement_of(self, vendor: u16, product: u16) -> Arrangement {
            match self {
                _ if known_maker(vendor) => arrangement(vendor, product),
                GameButtons::Auto => arrangement(vendor, product),
                GameButtons::Xbox => Arrangement::Xbox,
                GameButtons::Nintendo => Arrangement::Nintendo,
            }
        }
    }
    static GAME_BUTTONS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
    /// The choice in use: the Handheld view sets it from settings.json and its Settings row, its save writes it back.
    pub fn set_game_buttons(g: GameButtons) {
        GAME_BUTTONS.store(g as u8, std::sync::atomic::Ordering::Relaxed);
    }
    pub fn game_buttons() -> GameButtons {
        GameButtons::ALL.get(GAME_BUTTONS.load(std::sync::atomic::Ordering::Relaxed) as usize).copied().unwrap_or_default()
    }
    /// Player: the libretro joypad bit of an Android key, by where the button sits (`Arrangement::Xbox`).
    pub fn retro_bit(key: i32) -> Option<u16> {
        retro_bit_on(key, Arrangement::Xbox)
    }
    /// Player: the libretro joypad bit of an Android key on a pad of this arrangement. A button keeps its place on the
    /// pad: libretro's B is the bottom button, A the right, Y the left, X the top (the original console's places), so
    /// Android's A/B/X/Y land on B/A/Y/X on an Xbox-lettered pad and on A/B/X/Y on a Nintendo-lettered one.
    pub fn retro_bit_on(key: i32, arrangement: Arrangement) -> Option<u16> {
        let nintendo = arrangement == Arrangement::Nintendo;
        Some(match key {
            96 => if nintendo { 8 } else { 0 },
            97 => if nintendo { 0 } else { 8 },
            // 6-button handhelds (such as Retroid Pocket Classic 6-button): map C and Z into the
            // L3/R3 slots so Mega Drive profile defaults and user remaps can bind them cleanly.
            98 => 14,
            99 => if nintendo { 9 } else { 1 },
            100 => if nintendo { 1 } else { 9 },
            101 => 15,
            19 => 4,
            20 => 5,
            21 => 6,
            22 => 7,
            108 => 3,
            109 => 2,
            102 => 10,
            103 => 11,
            104 => 12,
            105 => 13,
            106 => 14,
            107 => 15,
            _ => return None,
        })
    }
    /// An analog trigger (L2/R2 as an axis) as a button: down past 3/4, up again under 1/2. A trigger resting part
    /// way in (an Odin 2 Mini once reported 0.43) neither presses nor sticks.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct Trigger(bool);
    impl Trigger {
        pub const PRESS: f32 = 0.75;
        pub const RELEASE: f32 = 0.5;
        /// The new state when it changed.
        pub fn update(&mut self, value: f32) -> Option<bool> {
            let down = if self.0 { value >= Self::RELEASE } else { value > Self::PRESS };
            (down != self.0).then(|| {
                self.0 = down;
                down
            })
        }
        pub fn down(self) -> bool {
            self.0
        }
    }
    /// The D-pad key (Android's 19 up, 20 down, 21 left, 22 right) a hat or stick position stands for, 0 for none.
    /// The longer axis wins, and a direction counts past 0.55 (a stick resting a little off centre presses nothing).
    pub fn direction_of(x: f32, y: f32) -> i32 {
        if x.abs() > y.abs() {
            if x < -0.55 {
                21
            } else if x > 0.55 {
                22
            } else {
                0
            }
        } else if y < -0.55 {
            19
        } else if y > 0.55 {
            20
        } else {
            0
        }
    }
    /// A direction held on a hat or stick in a menu. Android repeats a held D-pad *key* by itself, but a hat is an axis:
    /// it reports the press and the let-go and nothing in between, so a held hat made one step and then sat still.
    /// Down it steps once; held it repeats like a key (after `DELAY` ms, then every `EVERY` ms); let go it stops.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct DirectionRepeat {
        key: i32,
        at: u64,
    }
    impl DirectionRepeat {
        pub const DELAY: u64 = 400;
        pub const EVERY: u64 = 90;
        /// The direction changed (`key` 0 = let go) at `now` ms: the step to make now.
        pub fn set(&mut self, key: i32, now: u64) -> Option<i32> {
            self.key = key;
            self.at = now + Self::DELAY;
            (key != 0).then_some(key)
        }
        /// `now` ms: the step to repeat, when a held direction's time has come. A long gap between two looks is one
        /// step, not a burst.
        pub fn due(&mut self, now: u64) -> Option<i32> {
            if self.key == 0 || now < self.at {
                return None;
            }
            self.at = now + Self::EVERY;
            Some(self.key)
        }
        pub fn held(&self) -> bool {
            self.key != 0
        }
    }

    /// Presses as Android hands them to an app, for the tests of the menus (`button_layout::effective_on`) and the
    /// player (`retro_bit_on`): the face button's place, the device, Android's key and the evdev code under it, and the
    /// letter the pad's setting gives that place (what the hint bar must call it).
    #[cfg(test)]
    pub(crate) mod recorded {
        #[derive(Clone, Copy, Debug)]
        pub(crate) struct Press {
            pub pad: &'static str,
            pub device: &'static str,
            pub vendor: u16,
            pub product: u16,
            /// "bottom" or "right".
            pub place: &'static str,
            pub key: i32,
            pub scan: u16,
            /// The letter this place has with the pad's setting: the one that confirms is "A".
            pub letter: &'static str,
        }
        const fn p(pad: &'static str, device: &'static str, vendor: u16, product: u16, place: &'static str, key: i32, scan: u16, letter: &'static str) -> Press {
            Press { pad, device, vendor, product, place, key, scan, letter }
        }
        /// The Odin 2 Mini's own pad in its two Controller styles. A hand test (15.11.2026, 0.5.0-android.2): Odin
        /// style should confirm with the right button and Xbox style with the bottom one (the switch's purpose); the
        /// Handheld view confirmed with the bottom one in Odin style and the right one in Xbox style. The view confirmed
        /// with `BUTTON_B` then (the Odin's default Xbox layout swapped `pad::android::button`'s roles), so the right button
        /// sends `BUTTON_A` in Odin style and the bottom one in Xbox style: AYN's input service swaps the evdev codes
        /// below Android (the same key layout in both, `is_odin_pad`), and these keys are what reaches the app.
        pub(crate) const ODIN: [Press; 4] = [
            p("Odin, Odin style", "Odin Controller", 0x2020, 0x0111, "right", 96, 304, "A"),
            p("Odin, Odin style", "Odin Controller", 0x2020, 0x0111, "bottom", 97, 305, "B"),
            p("Odin, Xbox style", "Xbox Wireless Controller", 0x2020, 0x0112, "bottom", 96, 304, "A"),
            p("Odin, Xbox style", "Xbox Wireless Controller", 0x2020, 0x0112, "right", 97, 305, "B"),
        ];
        /// Other pads by make, with the letters they print. Xbox, PlayStation (cross = A) and 8BitDo in X-input mode send
        /// `BUTTON_A` from the bottom button (Android's convention); a simulated Nintendo pad (057e) on the Odin sent it from
        /// the right one (11.11.2026), as Switch Pro, Joy-Con and 8BitDo in Switch mode print it. Retroid's own pad is read
        /// as Android's convention until one is checked.
        pub(crate) const OTHERS: [Press; 10] = [
            p("Xbox Wireless", "Xbox Wireless Controller", 0x045e, 0x0b13, "bottom", 96, 304, "A"),
            p("Xbox Wireless", "Xbox Wireless Controller", 0x045e, 0x0b13, "right", 97, 305, "B"),
            p("DualShock 4", "Wireless Controller", 0x054c, 0x09cc, "bottom", 96, 304, "A"),
            p("DualShock 4", "Wireless Controller", 0x054c, 0x09cc, "right", 97, 305, "B"),
            p("Switch Pro", "Pro Controller", 0x057e, 0x2009, "right", 96, 304, "A"),
            p("Switch Pro", "Pro Controller", 0x057e, 0x2009, "bottom", 97, 305, "B"),
            p("8BitDo X-input", "8BitDo Pro 2", 0x045e, 0x028e, "bottom", 96, 304, "A"),
            p("8BitDo X-input", "8BitDo Pro 2", 0x045e, 0x028e, "right", 97, 305, "B"),
            p("Retroid (assumed)", "Retroid Pocket Controller", 0x0000, 0x0000, "bottom", 96, 304, "A"),
            p("Retroid (assumed)", "Retroid Pocket Controller", 0x0000, 0x0000, "right", 97, 305, "B"),
        ];
    }
}

#[cfg(test)]
mod tests {
    /// What a player does to the pause sheet with a D-pad hat: every press steps once, however fast or slow, and a held
    /// hat repeats like a held key. The sheet's walk is `pause_head::pad_step`; the hat's events are what Android hands
    /// the player (a press, a let-go, nothing in between).
    fn walk(events: &[(u64, f32)], end: u64) -> Vec<i32> {
        // events: (time ms, hat y); polled like a frame every 16 ms; returns the keys the sheet got.
        let mut repeat = super::android::DirectionRepeat::default();
        let mut keys = Vec::new();
        let mut current = 0;
        let mut next = 0;
        for now in (0..=end).step_by(16) {
            while next < events.len() && events[next].0 <= now {
                let direction = super::android::direction_of(0.0, events[next].1);
                next += 1;
                if direction != current {
                    current = direction;
                    keys.extend(repeat.set(direction, now));
                }
            }
            keys.extend(repeat.due(now));
        }
        keys
    }
    #[test]
    fn a_single_hat_press_is_one_step_whether_quick_or_slow_or_after_a_pause() {
        for hold in [32, 80, 150, 390] {
            assert_eq!(walk(&[(100, 1.0), (100 + hold, 0.0)], 3000), vec![20], "a press held {hold} ms");
        }
    }
    #[test]
    fn eight_quick_hat_presses_are_eight_steps_and_the_first_press_after_a_pause_counts_too() {
        let mut events = Vec::new();
        for n in 0..8u64 {
            events.push((n * 140, -1.0));
            events.push((n * 140 + 70, 0.0));
        }
        assert_eq!(walk(&events, 2000), vec![19; 8]);
        // 1.5 s apart, as in the field report
        let slow: Vec<_> = (0..6u64).flat_map(|n| [(n * 1500, 1.0), (n * 1500 + 150, 0.0)]).collect();
        assert_eq!(walk(&slow, 9500), vec![20; 6]);
    }
    #[test]
    fn a_held_hat_repeats_like_a_held_key_and_stops_when_let_go() {
        let keys = walk(&[(0, 1.0), (1600, 0.0)], 3000);
        assert_eq!(keys[0], 20);
        // one step, a pause of 400 ms, then a step about every 90 ms: 1 + (1600 - 400) / 90 + 1
        assert!((13..=17).contains(&keys.len()), "{} steps in 1.6 s", keys.len());
        assert!(keys.iter().all(|k| *k == 20));
        let quiet = keys.len();
        assert_eq!(walk(&[(0, 1.0), (1600, 0.0)], 5000).len(), quiet, "nothing after the let-go");
        // a hold shorter than the delay is still only the one step
        assert_eq!(walk(&[(0, 1.0), (380, 0.0)], 2000), vec![20]);
    }
    #[test]
    fn a_stalled_frame_gives_one_repeat_not_a_burst() {
        let mut repeat = super::android::DirectionRepeat::default();
        assert_eq!(repeat.set(20, 0), Some(20));
        assert_eq!(repeat.due(10_000), Some(20));
        assert_eq!(repeat.due(10_016), None);
        assert_eq!(repeat.due(10_100), Some(20));
    }
    #[test]
    fn going_straight_from_one_direction_to_another_steps_and_starts_the_delay_again() {
        let mut repeat = super::android::DirectionRepeat::default();
        assert_eq!(repeat.set(20, 0), Some(20));
        assert_eq!(repeat.set(19, 300), Some(19));
        assert_eq!(repeat.due(500), None, "the delay counts from the new direction");
        assert_eq!(repeat.due(700), Some(19));
        assert_eq!(repeat.set(0, 750), None);
        assert!(!repeat.held());
    }
    #[test]
    fn a_resting_stick_off_centre_and_the_longer_axis() {
        use super::android::direction_of;
        assert_eq!(direction_of(0.3, 0.2), 0);
        assert_eq!(direction_of(0.0, 1.0), 20);
        assert_eq!(direction_of(-1.0, 0.4), 21);
        assert_eq!(direction_of(0.6, -0.9), 19);
    }
    /// Analog L2/R2: a trigger resting part way in (0.43 on an Odin 2 Mini) neither presses nor sticks pressed.
    #[test]
    fn an_analog_trigger_presses_past_three_quarters_and_lets_go_under_half() {
        let mut t = super::android::Trigger::default();
        assert_eq!(t.update(0.43), None, "resting part way in is no press");
        assert_eq!(t.update(0.8), Some(true));
        assert_eq!(t.update(0.6), None, "easing off a little keeps it held");
        assert_eq!(t.update(0.43), Some(false), "back at its resting point it is let go");
        assert!(!t.down());
    }

    use super::*;
    use crate::testutil::TestDir;
    use std::collections::HashMap;

    #[derive(Clone, Copy, PartialEq)]
    enum Kind {
        Pad,
        Touch,
        /// Node exists but opening fails (a dead uinput node that was not deleted).
        Dead,
    }

    #[derive(Default)]
    struct Fake {
        nodes: Vec<(String, u64, Kind)>,
        opens: HashMap<String, usize>,
    }

    impl Fake {
        fn put(&mut self, path: &str, id: u64, kind: Kind) {
            self.nodes.retain(|(p, _, _)| p != path);
            self.nodes.push((path.to_string(), id, kind));
        }
        fn remove(&mut self, path: &str) {
            self.nodes.retain(|(p, _, _)| p != path);
        }
        fn opens(&self, path: &str) -> usize {
            self.opens.get(path).copied().unwrap_or(0)
        }
    }

    impl DeviceBus for Fake {
        type Dev = u64;
        fn nodes(&mut self) -> Vec<Node> {
            self.nodes.iter().map(|(p, id, _)| (p.clone(), *id)).collect()
        }
        fn open(&mut self, node: &str) -> Probe<u64> {
            *self.opens.entry(node.to_string()).or_default() += 1;
            match self.nodes.iter().find(|(p, _, _)| p == node) {
                Some((_, id, Kind::Pad)) => Probe::Wanted(format!("pad {node}"), *id),
                Some((_, _, Kind::Touch)) => Probe::NotWanted,
                _ => Probe::Failed,
            }
        }
    }

    fn started(t: &Tick<u64>) -> Vec<(usize, &str)> {
        t.started.iter().map(|s| (s.source, s.node.as_str())).collect()
    }

    #[test]
    fn pad_appears_disappears_reappears() {
        let mut bus = Fake::default();
        let mut sup = Supervisor::default();
        bus.put("/dev/input/event3", 1, Kind::Pad);

        let t = sup.tick(&mut bus);
        assert_eq!(started(&t), [(0, "/dev/input/event3")]);

        // Still there: not opened a second time.
        assert!(sup.tick(&mut bus).started.is_empty());
        assert_eq!(bus.opens("/dev/input/event3"), 1);

        // Pad removed: the pump of source 0 dies, the node is gone.
        bus.remove("/dev/input/event3");
        let lost = sup.ended(0).expect("loss is reported");
        assert_eq!((lost.source, lost.node.as_str()), (0, "/dev/input/event3"));
        let t = sup.tick(&mut bus);
        assert!(t.started.is_empty() && t.lost.is_empty());

        // Created again, the kernel may even hand out the same eventN: a new source, opened once.
        bus.put("/dev/input/event3", 2, Kind::Pad);
        let t = sup.tick(&mut bus);
        assert_eq!(started(&t), [(1, "/dev/input/event3")]);
        assert!(sup.tick(&mut bus).started.is_empty());
        assert_eq!(bus.opens("/dev/input/event3"), 2);
    }

    #[test]
    fn node_that_outlives_its_device_is_retried_until_it_works() {
        // The virtual Mini V2 keeps the mknod'ed node after the uinput pad is gone, with the same identity.
        let mut bus = Fake::default();
        let mut sup = Supervisor::default();
        bus.put("/dev/input/event4", 7, Kind::Pad);
        assert_eq!(sup.tick(&mut bus).started.len(), 1);

        bus.put("/dev/input/event4", 7, Kind::Dead);
        assert!(sup.ended(0).is_some());
        for _ in 0..3 {
            assert!(sup.tick(&mut bus).started.is_empty());
        }
        assert!(bus.opens("/dev/input/event4") >= 4, "a failed open is retried every tick");

        bus.put("/dev/input/event4", 7, Kind::Pad);
        let t = sup.tick(&mut bus);
        assert_eq!(started(&t), [(1, "/dev/input/event4")]);
    }

    #[test]
    fn node_that_vanishes_before_its_pump_notices_is_reported_once() {
        let mut bus = Fake::default();
        let mut sup = Supervisor::default();
        bus.put("/dev/input/event5", 1, Kind::Pad);
        sup.tick(&mut bus);

        bus.remove("/dev/input/event5");
        let t = sup.tick(&mut bus);
        assert_eq!(t.lost.len(), 1);
        assert_eq!(t.lost[0].source, 0);
        // The pump of source 0 only now notices; nothing more to report.
        assert!(sup.ended(0).is_none());

        // The replacement under the same name must not be killed by the late news about the old one.
        bus.put("/dev/input/event5", 2, Kind::Pad);
        assert_eq!(sup.tick(&mut bus).started.len(), 1);
        assert!(sup.ended(0).is_none());
        assert!(sup.tick(&mut bus).started.is_empty());
        assert_eq!(bus.opens("/dev/input/event5"), 2);
    }

    #[test]
    fn node_reused_for_another_device_is_reopened() {
        let mut bus = Fake::default();
        let mut sup = Supervisor::default();
        bus.put("/dev/input/event6", 1, Kind::Pad);
        sup.tick(&mut bus);
        bus.put("/dev/input/event6", 2, Kind::Pad); // deleted and created between two looks
        let t = sup.tick(&mut bus);
        assert_eq!(t.lost.len(), 1);
        assert_eq!(started(&t), [(1, "/dev/input/event6")]);
    }

    #[test]
    fn devices_we_do_not_read_are_probed_once_per_node() {
        let mut bus = Fake::default();
        let mut sup = Supervisor::default();
        bus.put("/dev/input/event0", 1, Kind::Touch);
        bus.put("/dev/input/event1", 2, Kind::Pad);
        for _ in 0..5 {
            sup.tick(&mut bus);
        }
        assert_eq!(bus.opens("/dev/input/event0"), 1);
        assert_eq!(bus.opens("/dev/input/event1"), 1);

        // A new node under the same name is looked at again, and may now be a pad.
        bus.put("/dev/input/event0", 9, Kind::Pad);
        assert_eq!(started(&sup.tick(&mut bus)), [(1, "/dev/input/event0")]);
    }

    #[test]
    fn two_pads_at_once_get_two_sources_and_only_the_gone_one_is_lost() {
        let mut bus = Fake::default();
        let mut sup = Supervisor::default();
        bus.put("/dev/input/event2", 1, Kind::Pad);
        bus.put("/dev/input/event8", 2, Kind::Pad);
        let t = sup.tick(&mut bus);
        assert_eq!(t.started.len(), 2);
        let bt = t.started.iter().find(|s| s.node.ends_with("event8")).unwrap().source;
        bus.remove("/dev/input/event8");
        let lost = sup.ended(bt).unwrap();
        assert_eq!(lost.node, "/dev/input/event8");
        assert!(sup.tick(&mut bus).lost.is_empty());
        assert_eq!(bus.opens("/dev/input/event2"), 1);
    }

    #[test]
    fn a_controller_paired_while_running_is_opened_on_the_next_look() {
        // The built-in pad and the touch screen from the start; nothing else for a while.
        let mut bus = Fake::default();
        let mut sup = Supervisor::default();
        bus.put("/dev/input/event0", 1, Kind::Touch);
        bus.put("/dev/input/event3", 2, Kind::Pad);
        assert_eq!(started(&sup.tick(&mut bus)), [(0, "/dev/input/event3")]);
        for _ in 0..3 {
            assert!(sup.tick(&mut bus).started.is_empty());
        }
        // Paired over Bluetooth: a node that never existed before, plus the controller's motion sensors (not a pad).
        bus.put("/dev/input/event9", 3, Kind::Pad);
        bus.put("/dev/input/event10", 4, Kind::Touch);
        let t = sup.tick(&mut bus);
        assert_eq!(started(&t), [(1, "/dev/input/event9")]);
        assert!(t.lost.is_empty(), "the built-in pad keeps going");
        assert!(sup.tick(&mut bus).started.is_empty());
        assert_eq!((bus.opens("/dev/input/event9"), bus.opens("/dev/input/event10"), bus.opens("/dev/input/event3")), (1, 1, 1));
    }

    #[test]
    fn a_new_controller_that_cannot_be_opened_yet_is_tried_again() {
        // udev may not have given the new node its group yet: the first open fails, a later one works.
        let mut bus = Fake::default();
        let mut sup = Supervisor::default();
        bus.put("/dev/input/event11", 5, Kind::Dead);
        assert!(sup.tick(&mut bus).started.is_empty());
        bus.put("/dev/input/event11", 5, Kind::Pad);
        assert_eq!(started(&sup.tick(&mut bus)), [(0, "/dev/input/event11")]);
    }

    #[test]
    fn the_device_directory_shows_new_nodes_and_recreated_ones_as_new() {
        let dir = TestDir::new("pad-nodes");
        let path = |n: &str| dir.join(n).to_string_lossy().into_owned();
        std::fs::write(dir.join("event0"), b"").unwrap();
        std::fs::write(dir.join("mice"), b"").unwrap();
        let before = event_nodes(&dir);
        assert_eq!(before.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>(), [path("event0")], "only event nodes");
        // A controller connects: a brand-new node.
        std::fs::write(dir.join("event12"), b"").unwrap();
        let after = event_nodes(&dir);
        assert_eq!(after.len(), 2);
        assert!(after.contains(&before[0]), "the old node keeps its identity");
        let new = after.iter().find(|(n, _)| *n == path("event12")).unwrap().clone();
        // It goes and comes back under the same name (sleep, reconnect): another identity, so it is opened again.
        std::fs::remove_file(dir.join("event12")).unwrap();
        std::fs::write(dir.join("keep"), b"").unwrap(); // takes the old inode number, if the file system reuses it
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(dir.join("event12"), b"").unwrap();
        let again = event_nodes(&dir).into_iter().find(|(n, _)| *n == path("event12")).unwrap();
        assert_ne!(again.1, new.1);
        assert!(event_nodes(&dir.join("missing")).is_empty());
    }

    /// Instant on: a pad whose node is made again after a deep sleep is looked at when the node appears, not at the
    /// next once-a-second look.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_a_new_device_node_wakes_the_supervisor_at_once() {
        let dir = TestDir::new("pad-watch");
        let watch = DirWatch::new(&dir).expect("inotify");
        assert!(!watch.wait(std::time::Duration::from_millis(30)), "nothing changed: the timeout");
        let d = dir.to_path_buf();
        let maker = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(30));
            std::fs::write(d.join("event9"), b"").unwrap();
        });
        let t0 = std::time::Instant::now();
        assert!(watch.wait(std::time::Duration::from_secs(5)));
        assert!(t0.elapsed() < crate::testutil::timeout(std::time::Duration::from_millis(900)), "{:?}", t0.elapsed());
        maker.join().unwrap();
        assert!(DirWatch::new(&dir.join("missing")).is_none());
    }

    fn press(source: usize, button: Button, pressed: bool) -> PadEvent {
        PadEvent::Button { source, button, pressed }
    }

    fn pad(key: &str, gamepad: bool) -> Controller {
        Controller { key: key.into(), name: format!("pad {key}"), gamepad, node: format!("/dev/input/{key}") }
    }

    /// What one device's reader gets: the kernel queues a device's events for a reader only from its open on.
    fn read_after_open(events: &[(u64, PadEvent)], opened_ms: u64) -> Vec<PadEvent> {
        events.iter().filter(|(t, _)| *t >= opened_ms).map(|(_, e)| e.clone()).collect()
    }

    /// What the shelf acts on: the presses that come out of the merged pad.
    fn presses_acted_on(events: Vec<PadEvent>) -> Vec<Button> {
        let mut p = PadState::new(vec![]);
        events.into_iter().flat_map(|e| p.merge(e)).filter_map(|e| match e {
            PadEvent::Button { button, pressed: true, .. } => Some(button),
            _ => None,
        }).collect()
    }

    #[test]
    fn a_press_before_the_pad_is_open_leaves_only_its_release_and_the_shelf_does_nothing() {
        // The Mini V2's cold start, 2026-10-26, ms after `systemctl start essway`: Home on the screen at 192, Down
        // pressed at 208 for 100 ms, again at 569. With the pads opened late, only the second press did anything.
        let input = [(208, press(9, Button::Down, true)), (308, press(9, Button::Down, false)), (569, press(9, Button::Down, true)), (669, press(9, Button::Down, false))];
        assert_eq!(presses_acted_on(read_after_open(&input, 250)), [Button::Down], "opened at 250 ms: the first press is lost");
        assert_eq!(presses_acted_on(read_after_open(&input, 150)), [Button::Down, Button::Down], "opened before the press: both");
    }

    #[test]
    fn events_before_the_ui_can_take_them_wait_and_come_in_order() {
        let early = Early::default();
        assert!(early.send(press(1, Button::Down, true)) && early.send(press(1, Button::Down, false)));
        assert_eq!(early.waiting(), 2);
        let got = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = got.clone();
        early.attach(move |e: PadEvent| {
            sink.lock().unwrap().push(e);
            true
        });
        assert_eq!(early.waiting(), 0);
        assert!(early.send(press(1, Button::South, true)));
        assert_eq!(presses_acted_on(got.lock().unwrap().clone()), [Button::Down, Button::South]);
        // Nobody listens any more (the event loop is gone): the reader is told, as with the proxy.
        let closed = Early::default();
        closed.attach(|_: PadEvent| false);
        assert!(!closed.send(press(1, Button::Down, true)));
    }

    #[test]
    fn a_press_while_the_ui_thread_still_starts_is_acted_on_when_it_is_ready() {
        // Hand over the first complete press before attaching the UI, then let
        // the reader send the next press. Scheduling cannot exchange these phases.
        let early = std::sync::Arc::new(Early::default());
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (go_tx, go_rx) = std::sync::mpsc::channel();
        let reader = {
            let early = early.clone();
            std::thread::spawn(move || {
                early.send(press(3, Button::Down, true));
                early.send(press(3, Button::Down, false));
                ready_tx.send(()).unwrap();
                go_rx.recv().unwrap();
                early.send(press(3, Button::Down, true));
                early.send(press(3, Button::Down, false));
            })
        };
        ready_rx.recv_timeout(crate::testutil::timeout(std::time::Duration::from_secs(5))).unwrap();
        assert_eq!(early.waiting(), 2, "the first press waited for the event loop");
        let (tx, rx) = std::sync::mpsc::channel();
        early.attach(move |e| tx.send(e).is_ok());
        go_tx.send(()).unwrap();
        reader.join().unwrap();
        let got: Vec<PadEvent> = rx.try_iter().collect();
        assert_eq!(got.len(), 4);
        assert_eq!(presses_acted_on(got), [Button::Down, Button::Down], "both presses, the early one first");
    }

    #[test]
    fn events_sent_while_the_waiting_ones_are_handed_over_keep_their_order() {
        let early = std::sync::Arc::new(Early::default());
        // The reader holds at 2000 until the hand-over starts, so the waiting ones stay under Early::LIMIT even on a
        // loaded machine (past it, early events are dropped by design), and it sends on while attach runs.
        let go = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let reader = {
            let (early, go) = (early.clone(), go.clone());
            std::thread::spawn(move || {
                for i in 0..20_000usize {
                    early.send(i);
                    if i == 2000 {
                        while !go.load(std::sync::atomic::Ordering::Acquire) {
                            std::thread::yield_now();
                        }
                    }
                }
            })
        };
        while early.waiting() < 1000 {
            std::thread::yield_now();
        }
        let (tx, rx) = std::sync::mpsc::channel();
        // Release the reader from inside `attach` once it holds the lock and starts draining the waiting events, so a
        // scheduling stall before `attach` cannot let the reader fill `Early::LIMIT` and drop events beforehand.
        let go_cb = go.clone();
        early.attach(move |i| {
            if i == 0 {
                go_cb.store(true, std::sync::atomic::Ordering::Release);
            }
            tx.send(i).is_ok()
        });
        go.store(true, std::sync::atomic::Ordering::Release);
        reader.join().unwrap();
        let got: Vec<usize> = rx.try_iter().collect();
        assert!(got.windows(2).all(|w| w[0] < w[1]), "in order");
        assert_eq!(got.first(), Some(&0));
        assert_eq!(got.last(), Some(&19_999), "nothing after the hand-over is lost");
    }

    /// A node the scan looks at and lets go of, closed as slowly as the Mini V2's kernel closes it.
    struct SlowClose(u64, std::sync::Arc<std::sync::atomic::AtomicUsize>);

    impl Drop for SlowClose {
        fn drop(&mut self) {
            std::thread::sleep(std::time::Duration::from_millis(self.0));
            self.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_the_pad_is_open_before_the_first_frame_although_closing_the_other_nodes_takes_the_kernel_long() {
        // /dev/input of the Mini V2 in the scan's (name) order, 2026-10-26: the close of each node the scan doesn't
        // keep, in ms; InputPlumber's pad (event9) comes last. Closed on the scanning thread, it was open only at
        // about 220 ms after the start, the first frame at about 60 ms (`start.pads` of the speed guard).
        let nodes: [(&str, Option<u64>); 11] = [
            ("spmi_haptics", Some(37)),
            ("pm8941_pwrkey", None),
            ("DualSense Touchpad", Some(7)),
            ("DualSense Headset Jack", Some(24)),
            ("pm8941_resin", Some(7)),
            ("gpio-keys", None),
            ("generic ft5x06 (8d)", Some(15)),
            ("RetroidPocket Headset Jack", None),
            ("RetroidPocket DP0 Jack", Some(23)),
            ("InputPlumber Keyboard", None),
            ("DualSense Wireless Controller", None),
        ];
        let closed = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let t0 = Instant::now();
        let mut kept = Vec::new();
        for (name, close_ms) in nodes {
            match close_ms {
                Some(ms) => close_later(Box::new(SlowClose(ms, closed.clone()))),
                None => kept.push(name),
            }
        }
        let pad_open = t0.elapsed();
        assert_eq!(kept.last(), Some(&"DualSense Wireless Controller"));
        assert!(pad_open < std::time::Duration::from_millis(30), "the pad open {pad_open:?} after the scan began, the closes waited for");
        // They are all closed, in the background, in about the time they take.
        let wait = Instant::now();
        while closed.load(std::sync::atomic::Ordering::SeqCst) < 6 {
            assert!(wait.elapsed() < crate::testutil::timeout(std::time::Duration::from_secs(5)), "the nodes are closed in the end");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn a_second_pad_letting_go_keeps_the_first_pads_button() {
        // Review, its public API test: pad 1 holds South, pad 2 presses and lets go of South.
        let mut p = PadState::new(vec![]);
        for (source, pressed) in [(1, true), (2, true), (2, false)] {
            p.apply(&press(source, Button::South, pressed));
        }
        assert!(p.is_pressed(Button::South), "source 1 still holds South");
        p.apply(&press(1, Button::South, false));
        assert!(!p.is_pressed(Button::South));
    }

    #[test]
    fn a_pad_disconnecting_mid_press_lets_go_of_only_its_own_buttons() {
        let mut p = PadState::new(vec![]);
        p.apply(&PadEvent::Connected { source: 1, controller: Controller::builtin() });
        p.apply(&PadEvent::Connected { source: 2, controller: pad("bt:aa", true) });
        p.apply(&press(1, Button::South, true));
        p.apply(&press(2, Button::South, true));
        p.apply(&press(2, Button::Up, true));
        p.apply(&PadEvent::Axis { source: 1, axis: Axis::LeftX, value: 0.8 });
        p.apply(&PadEvent::Axis { source: 2, axis: Axis::LeftX, value: 0.0 });
        assert_eq!(p.left.0, 0.8, "a centred stick on pad 2 doesn't centre pad 1's");
        // Pad 2 vanishes without its releases (the pump's own releases come first normally; this is the worst case).
        let out = p.merge(PadEvent::Disconnected { source: 2 });
        assert!(p.is_pressed(Button::South), "pad 1 still holds South");
        assert!(!p.is_pressed(Button::Up), "pad 2's Up is let go");
        assert_eq!(p.left.0, 0.8, "pad 1's stick stays where it is");
        assert!(matches!(out.as_slice(), [PadEvent::Button { source: 2, button: Button::Up, pressed: false }]), "{out:?}");
        // And pad 1 going away too releases the rest.
        let out = p.merge(PadEvent::Disconnected { source: 1 });
        assert!(!p.is_pressed(Button::South) && p.left.0 == 0.0, "{out:?}");
        assert!(p.merge(PadEvent::Disconnected { source: 1 }).is_empty(), "gone once");
    }

    #[test]
    fn the_merged_pad_reports_only_changes_and_releases_under_the_pressing_source() {
        let mut m = Mux::default();
        assert_eq!(m.feed(press(1, Button::Down, true)).len(), 1);
        assert!(m.feed(press(2, Button::Down, true)).is_empty(), "already down");
        assert!(m.feed(press(1, Button::Down, false)).is_empty(), "pad 2 still holds it");
        let out = m.feed(press(2, Button::Down, false));
        assert!(matches!(out.as_slice(), [PadEvent::Button { source: 1, button: Button::Down, pressed: false }]), "under the source that pressed it: {out:?}");
        // Sticks: the one pushed furthest counts.
        assert_eq!(m.feed(PadEvent::Axis { source: 1, axis: Axis::RightY, value: -0.9 }).len(), 1);
        assert!(m.feed(PadEvent::Axis { source: 2, axis: Axis::RightY, value: 0.3 }).is_empty());
        let out = m.feed(PadEvent::Axis { source: 1, axis: Axis::RightY, value: 0.0 });
        assert!(matches!(out.as_slice(), [PadEvent::Axis { source: 1, axis: Axis::RightY, value }] if *value == 0.3), "{out:?}");
        assert!(m.feed(PadEvent::Connected { source: 3, controller: pad("bt:bb", true) }).is_empty(), "introductions are not input");
    }

    #[test]
    fn the_pockets_devices_are_one_controller_and_each_bluetooth_pad_its_own() {
        let mut m = Mux::default();
        let keys = |m: &Mux| m.controllers().iter().map(|c| c.key.clone()).collect::<Vec<_>>();
        m.feed(PadEvent::Connected { source: 0, controller: Controller { gamepad: false, ..Controller::builtin() } });
        m.feed(PadEvent::Connected { source: 1, controller: pad("bt:aa", true) });
        m.feed(PadEvent::Connected { source: 2, controller: Controller { node: "/dev/input/event9".into(), ..Controller::builtin() } });
        m.feed(PadEvent::Connected { source: 3, controller: pad("bt:cc", false) });
        assert_eq!(keys(&m), ["builtin", "bt:aa", "bt:cc"]);
        let builtin = &m.controllers()[0];
        assert!(builtin.gamepad && builtin.node == "/dev/input/event9", "the Pocket's pad, not its keys, for rumble");
        // Each controller's own buttons and sticks, all its devices together.
        m.feed(press(0, Button::VolUp, true));
        m.feed(press(2, Button::East, true));
        m.feed(press(1, Button::East, true));
        m.feed(PadEvent::Axis { source: 1, axis: Axis::LeftY, value: -1.0 });
        assert_eq!(m.buttons_of(BUILTIN), Button::VolUp.bit() | Button::East.bit());
        assert_eq!(m.buttons_of("bt:aa"), Button::East.bit());
        assert_eq!(m.axes_of("bt:aa")[1], -1.0);
        assert_eq!(m.axes_of(BUILTIN)[1], 0.0);
        m.feed(PadEvent::Disconnected { source: 1 });
        assert_eq!(keys(&m), ["builtin", "bt:cc"]);
        assert_eq!(m.controller_of(1), Controller::builtin(), "a source nobody knows is the Pocket");
        // Let go after a game: nothing held, everyone still known.
        m.let_go();
        assert_eq!(m.buttons_of(BUILTIN), 0);
        assert_eq!(keys(&m), ["builtin", "bt:cc"]);
    }

    #[test]
    fn controllers_are_told_apart_by_bus_address_and_place() {
        // A DualSense over classic Bluetooth (hid-playstation): its address is its name.
        assert_eq!(controller_key(BUS_BLUETOOTH, 0x054c, 0x0ce6, "3C:4D:BE:01:02:03", "a0:b1:c2:d3:e4:f5", "/sys/devices/platform/soc/x/bluetooth/hci0/hci0:256/0005:054C:0CE6.0003/input/input12"), "bt:3c:4d:be:01:02:03");
        // Bluetooth LE through bluetoothd's uhid: virtual in sysfs, still a controller of its own.
        assert_eq!(controller_key(BUS_BLUETOOTH, 0x045e, 0x0b13, "", "a0:b1:c2:d3:e4:f5", "/sys/devices/virtual/misc/uhid/0005:045E:0B13.0004/input/input20"), "bt:045e:0b13:a0:b1:c2:d3:e4:f5");
        // A pad on the USB-C port.
        assert_eq!(controller_key(BUS_USB, 0x045e, 0x028e, "", "usb-xhci-hcd.1.auto-1/input0", "/sys/devices/platform/soc/a600000.usb/xhci-hcd.1.auto/usb1/1-1/1-1:1.0/input/input21"), "usb:045e:028e:usb-xhci-hcd.1.auto-1/input0");
        // InputPlumber's virtual DualSense for the built-in pad (USB bus, uhid), its keyboard, the keys, the test pad.
        assert_eq!(controller_key(BUS_USB, 0x054c, 0x0ce6, "", "", "/sys/devices/virtual/misc/uhid/0003:054C:0CE6.0001/input/input9"), BUILTIN);
        assert_eq!(controller_key(0x06, 0, 0, "", "", "/sys/devices/virtual/input/input8"), BUILTIN);
        assert_eq!(controller_key(0x19, 0, 0, "", "gpio-keys/input0", "/sys/devices/platform/gpio-keys/input/input3"), BUILTIN);
        assert_eq!(controller_key(BUS_USB, 0x1234, 0x5678, "", "", "/sys/devices/virtual/input/input30"), BUILTIN);
        assert_eq!(controller_key(BUS_USB, 0x1234, 0x5678, "", "", ""), BUILTIN, "nothing known about it: the Pocket");
        // AURKNIX's rocknix-joypad on the MiniLoong Pocket 1 ("retrogame_joypad", 484b:1101): BUS_USB by the driver's default,
        // but a platform device. It is the Pocket, with its keys, so it is player 1; a USB pad on the same board is not.
        assert_eq!(controller_key(BUS_USB, 0x484b, 0x1101, "", "rocknix-joypad/input0", "/sys/devices/platform/rocknix-joypad/input/input2"), BUILTIN);
        assert_eq!(controller_key(BUS_USB, 0x045e, 0x028e, "", "usb-fcc00000.usb-1/input0", "/sys/devices/platform/fcc00000.usb/xhci-hcd.0.auto/usb3/3-1/3-1:1.0/input/input5"), "usb:045e:028e:usb-fcc00000.usb-1/input0");
    }

    #[test]
    fn a_vanished_pad_lets_go_of_everything_it_held() {
        let mut state = PadState::new(vec![]);
        let mut held = Held::default();
        let feed = |state: &mut PadState, held: &mut Held, ev: PadEvent| {
            held.observe(&ev);
            state.apply(&ev);
        };
        feed(&mut state, &mut held, PadEvent::Button { source: 2, button: Button::South, pressed: true });
        feed(&mut state, &mut held, PadEvent::Button { source: 2, button: Button::Right, pressed: true });
        feed(&mut state, &mut held, PadEvent::Button { source: 2, button: Button::L1, pressed: true });
        feed(&mut state, &mut held, PadEvent::Button { source: 2, button: Button::L1, pressed: false });
        feed(&mut state, &mut held, PadEvent::Axis { source: 2, axis: Axis::LeftX, value: 0.9 });
        feed(&mut state, &mut held, PadEvent::Axis { source: 2, axis: Axis::R2, value: 1.0 });
        feed(&mut state, &mut held, PadEvent::Axis { source: 2, axis: Axis::RightY, value: 0.0 });
        assert!(state.is_pressed(Button::South) && state.left.0 > 0.8 && state.r2 == 1.0);

        let undo = held.release(2);
        assert_eq!(undo.len(), 4, "South, Right, LeftX and R2; not L1 (already up) or RightY (at rest): {undo:?}");
        for ev in &undo {
            state.apply(ev);
        }
        assert!(!state.is_pressed(Button::South) && !state.is_pressed(Button::Right) && !state.is_pressed(Button::L1));
        assert_eq!((state.left, state.right, state.l2, state.r2), ((0.0, 0.0), (0.0, 0.0), 0.0, 0.0));
        assert!(undo.iter().all(|e| matches!(e, PadEvent::Button { source: 2, pressed: false, .. } | PadEvent::Axis { source: 2, value: 0.0, .. })));

        assert!(held.release(2).is_empty(), "released once is enough");
    }

    #[test]
    fn disconnect_disarms_box_key_before_synthetic_x_release() {
        use crate::box_key::{BoxKey, Press, HOLD};
        use std::time::{Duration, Instant};

        const GAME_A: u64 = 1;
        let t0 = Instant::now();
        let mut state = PadState::new(vec![]);
        let mut held = Held::default();
        let mut box_key = BoxKey::default();

        state.merge(PadEvent::Connected { source: 2, controller: pad("bt:aa", true) });
        for ev in [
            PadEvent::Button { source: 2, button: Button::L2, pressed: true },
            PadEvent::Button { source: 2, button: Button::North, pressed: true },
        ] {
            held.observe(&ev);
            state.merge(ev);
        }
        assert_eq!(box_key.pressed(Button::North, Some(GAME_A), t0), Press::Wait);
        assert!(state.is_pressed(Button::North) && state.is_pressed(Button::L2));

        let events = held.disconnect(2);
        assert!(
            events.iter().any(|e| matches!(e, PadEvent::Button { source: 2, button: Button::L2, pressed: false })),
            "non-gesture buttons still release before disconnect: {events:?}"
        );
        assert!(
            !events.iter().any(|e| matches!(e, PadEvent::Button { button: Button::North, .. })),
            "synthetic North release must not precede Disconnected: {events:?}"
        );
        assert!(matches!(events.last(), Some(PadEvent::Disconnected { source: 2 })), "{events:?}");

        // Replay the disconnect stream as `app_players::merge_pad` + `user_event` process it.
        for ev in events {
            if matches!(ev, PadEvent::Disconnected { .. }) {
                box_key.cancel_on_pad(&ev);
            }
            for merged in state.merge(ev) {
                box_key.cancel_on_pad(&merged);
                if let PadEvent::Button { button, pressed: false, .. } = merged {
                    assert_eq!(
                        box_key.released(button, Some(GAME_A), t0 + Duration::from_millis(80)),
                        None,
                        "disconnect must never trigger a normal X release for {button:?}"
                    );
                }
            }
        }
        assert_eq!(box_key.wake(), None, "box_key must be disarmed after disconnect");
        assert_eq!(box_key.due(Some(GAME_A), t0 + HOLD), None, "box_key must not fire hold after disconnect");
        assert!(!state.is_pressed(Button::North) && !state.is_pressed(Button::L2), "PadState clears held buttons on disconnect");
    }

    /// X and Y act as they are let go, and the Button layout swaps the two after the reader: a pulled controller makes up
    /// a release of neither, in either layout. `Mux` still lets go of both, after `Disconnected`.
    #[test]
    fn a_pulled_controller_makes_up_no_release_of_x_or_y_in_either_layout() {
        use crate::button_layout::{ButtonLayout, Remap};
        for layout in ButtonLayout::ALL {
            for held_button in [Button::West, Button::North] {
                let (mut held, mut remap, mut state) = (Held::default(), Remap::default(), PadState::new(vec![]));
                state.merge(PadEvent::Connected { source: 2, controller: pad("bt:aa", true) });
                for button in [Button::L2, held_button] {
                    let ev = PadEvent::Button { source: 2, button, pressed: true };
                    held.observe(&ev);
                    state.merge(remap.event_with(layout, ev));
                }
                let role = layout.role(held_button);
                assert!(state.is_pressed(role), "{layout:?} {held_button:?}");
                let events: Vec<PadEvent> = held.disconnect(2).into_iter().map(|e| remap.event_with(layout, e)).collect();
                assert!(
                    matches!(events.as_slice(), [PadEvent::Button { button: Button::L2, pressed: false, .. }, PadEvent::Disconnected { source: 2 }]),
                    "{layout:?} {held_button:?}: {events:?}"
                );
                let merged: Vec<PadEvent> = events.into_iter().flat_map(|e| state.merge(e)).collect();
                assert!(matches!(merged.last(), Some(PadEvent::Button { source: 2, button, pressed: false }) if *button == role), "{layout:?} {held_button:?}: {merged:?}");
                assert!(!state.is_pressed(role) && !state.is_pressed(Button::L2), "{layout:?} {held_button:?}: nothing stays down");
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub mod linux {
    //! Reads every evdev device that looks like a gamepad or carries power/volume keys.
    //! Devices are shared, except the dArkOS UI exclusively owns the separate PMIC power key while it runs.

    use super::{Button, Controller, DeviceBus, Held, Node, PadEvent, Probe, PumpEnd, Supervisor};
    use evdev::{Device, EventSummary, InputEvent, KeyCode, PropType, SwitchCode};

    /// The one place that decides which input devices we read: gamepads, the power and volume keys, and a lid switch
    /// (the Flip 2's hall sensor), plus InputPlumber's keyboard aliases. Touch has its own reader.
    pub fn is_wanted(d: &Device) -> bool {
        if d.name() == Some(super::bridge::NAME) { return false; }
        let keys = d.supported_keys();
        let has = |c: KeyCode| keys.is_some_and(|k| k.contains(c));
        let props = d.properties();
        wanted(
            |c| has(c),
            |p| props.contains(p),
            d.name().is_some_and(|n| n.contains("InputPlumber")),
            d.supported_switches().is_some_and(|s| s.contains(SwitchCode::SW_LID)),
        )
    }

    /// `is_wanted` for a device with these keys and properties. Never a controller's motion sensors (a DualSense's or
    /// DualShock's "Motion Sensors", a Switch pad's "IMU": they report all the time while the pad lies on a table, or
    /// in a bag) and never a touch surface (a controller's touchpad; the touch screen has its own reader, `touch`),
    /// whatever keys they carry. Their events would otherwise count as somebody using the device.
    pub(super) fn wanted(has: impl Fn(KeyCode) -> bool, prop: impl Fn(PropType) -> bool, inputplumber: bool, lid: bool) -> bool {
        let motion = prop(PropType::ACCELEROMETER);
        let touch_surface = has(KeyCode::BTN_TOUCH) || prop(PropType::BUTTONPAD) || prop(PropType::SEMI_MT);
        !motion && !touch_surface && (wants_keys(&has, inputplumber) || lid)
    }

    /// The key part of `is_wanted`, for a device with these keys. Vol- counts on its own: on the Mini V2 the two volume
    /// keys are two devices, Vol+ is `gpio-keys` and Vol- is `pm8941_resin` (that one has nothing else), so without it
    /// the OSD never saw Vol- from the real key (only what InputPlumber's keyboard echoes of it, now and then).
    pub(super) fn wants_keys(has: impl Fn(KeyCode) -> bool, inputplumber: bool) -> bool {
        has(KeyCode::BTN_SOUTH)
            || has(KeyCode::KEY_POWER)
            || has(KeyCode::KEY_VOLUMEUP)
            || has(KeyCode::KEY_VOLUMEDOWN)
            || has(KeyCode::KEY_HOMEPAGE)
            || (inputplumber && (has(KeyCode::KEY_F1) || has(KeyCode::KEY_HOME)))
    }

    /// A switch event as ours: `SW_LID` 1 is the lid closed, 0 opened; every other switch (headphones, a tablet mode)
    /// is not ours.
    pub fn switch(source: usize, ev: &InputEvent) -> Option<PadEvent> {
        match ev.destructure() {
            EventSummary::Switch(_, SwitchCode::SW_LID, value) => Some(PadEvent::Lid { source, closed: value != 0 }),
            _ => None,
        }
    }

    fn display_name(d: &Device, path: &std::path::Path) -> String {
        format!("{} ({})", d.name().unwrap_or("unknown"), path.display())
    }

    /// Which controller the device at `node` is part of (`super::controller_key`).
    pub fn identify(d: &Device, node: &str) -> Controller {
        let id = d.input_id();
        let event = std::path::Path::new(node).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let sysfs = std::fs::canonicalize(format!("/sys/class/input/{event}/device")).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        Controller {
            key: super::controller_key(id.bus_type().0, id.vendor(), id.product(), d.unique_name().unwrap_or(""), d.physical_path().unwrap_or(""), &sysfs),
            name: d.name().unwrap_or("Controller").trim().to_string(),
            gamepad: d.supported_keys().is_some_and(|k| k.contains(KeyCode::BTN_SOUTH)),
            node: node.to_string(),
        }
    }

    /// The `SW_LID` level of the device at `node`, read on an fd of its own that is closed again at once (EVIOCGSW would
    /// drop the switch events queued on a reader's fd). None: not readable or no lid.
    pub fn lid_level_at(node: &std::path::Path) -> Option<bool> {
        let d = Device::open(node).ok()?;
        d.supported_switches().is_some_and(|s| s.contains(SwitchCode::SW_LID)).then_some(())?;
        d.get_switch_state().ok().map(|on| on.contains(SwitchCode::SW_LID))
    }

    /// The lid's level now, from the first event node whose switches include `SW_LID` (found by capability, as the T618
    /// card's `lid-rotate` does: both gpio-keys nodes there have the same name). Only sysfs is read for the search, one
    /// node is opened. For the touch reader, which may start before the lid's pad reader has published its level.
    pub fn lid_level_now() -> Option<bool> {
        let mut nodes: Vec<_> = std::fs::read_dir("/sys/class/input").ok()?.flatten().map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("event")).collect();
        // In number order (event2 before event10), as the early picture's program searches: both pick the same node.
        nodes.sort_by_key(|n| (n["event".len()..].parse::<u32>().unwrap_or(u32::MAX), n.clone()));
        nodes.into_iter().find_map(|n| {
            let caps = std::fs::read_to_string(format!("/sys/class/input/{n}/device/capabilities/sw")).ok()?;
            // The lowest word is the last one; SW_LID is bit 0.
            let low = u64::from_str_radix(caps.split_whitespace().last()?, 16).ok()?;
            (low & 1 == 1).then(|| lid_level_at(std::path::Path::new(&format!("/dev/input/{n}")))).flatten()
        })
    }

    /// Every wanted device right now, once (hello-pad; the real programs use `supervise`).
    pub fn open() -> Vec<(String, Device)> {
        evdev::enumerate().filter(|(_, d)| is_wanted(d)).map(|(path, d)| (display_name(&d, &path), d)).collect()
    }

    /// /dev/input as the supervisor sees it.
    struct EvdevBus { #[cfg_attr(not(feature = "brick"), allow(dead_code))] claim_power: bool }

    // Only the separate power key: never steal a pad, volume keys or headphones from ogage.
    #[cfg(feature = "brick")]
    fn power_only(d: &Device) -> bool {
        d.supported_keys().is_some_and(|keys| {
            keys.contains(KeyCode::KEY_POWER) && keys.iter().all(|k| k == KeyCode::KEY_POWER)
        }) && d.supported_switches().is_none_or(|s| s.iter().next().is_none())
    }

    impl DeviceBus for EvdevBus {
        type Dev = Device;

        fn nodes(&mut self) -> Vec<Node> {
            super::event_nodes(std::path::Path::new("/dev/input"))
        }

        fn open(&mut self, node: &str) -> Probe<Device> {
            match Device::open(node) {
                Ok(mut d) if is_wanted(&d) => {
                    #[cfg(feature = "brick")]
                    if self.claim_power && crate::darkos::host() && power_only(&d) {
                        if let Err(e) = d.grab() {
                            eprintln!("power key: cannot claim {node}: {e}; leaving it to the host");
                            return Probe::Failed;
                        }
                        println!("power key: claimed {} exclusively (released on exit)", display_name(&d, std::path::Path::new(node)));
                    }
                    Probe::Wanted(display_name(&d, std::path::Path::new(node)), d)
                },
                // Not on this thread: each close takes the kernel 7-45 ms, and the pad may be the next node.
                Ok(d) => {
                    super::close_later(Box::new(d));
                    Probe::NotWanted
                }
                Err(_) => Probe::Failed,
            }
        }
    }

    /// Reads every wanted device and keeps doing so: devices that appear later (a Bluetooth pad paired or reconnected,
    /// the virtual pad after an InputPlumber restart, a deep sleep that restarted Bluetooth) are opened within a second,
    /// dead ones are dropped and let go of their buttons. Returns the names found now; `send` gets every event and
    /// returns false when nobody listens any more.
    pub fn supervise(send: impl Fn(PadEvent) -> bool + Send + Sync + 'static) -> Vec<String> {
        supervise_with_power(false, send)
    }

    /// UI only: on dArkOS, EVIOCGRAB keeps ogage/logind from acting on the same power press. The fd belongs to
    /// this UI process; exit (including SIGKILL) closes it and restores delivery to all existing host readers.
    /// pocket-core uses `supervise` and never competes for that grab, including when a game starts or resumes.
    pub fn supervise_ui(send: impl Fn(PadEvent) -> bool + Send + Sync + 'static) -> Vec<String> {
        supervise_with_power(true, send)
    }

    fn supervise_with_power(claim_power: bool, send: impl Fn(PadEvent) -> bool + Send + Sync + 'static) -> Vec<String> {
        let send = std::sync::Arc::new(send);
        #[cfg(feature = "brick")]
        let hallkey_send = send.clone();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<(usize, PumpEnd)>();
        let mut sup = Supervisor::default();
        let mut bus = EvdevBus { claim_power };
        let step = move |sup: &mut Supervisor, bus: &mut EvdevBus| -> Option<Vec<String>> {
            let mut closed = false;
            while let Ok((source, end)) = done_rx.try_recv() {
                closed |= end == PumpEnd::Closed;
                if let Some(l) = sup.ended(source) {
                    println!("pad: lost {} (source {}, reader {end:?})", l.name, l.source);
                }
            }
            if closed {
                return None;
            }
            super::bindings::refresh();
            let tick = sup.tick(bus);
            for l in &tick.lost {
                println!("pad: lost {} (source {}, node changed)", l.name, l.source);
                crate::trace::step("pad: lost");
            }
            Some(
                tick.started
                    .into_iter()
                    .map(|s| {
                        // Which controller it is, before any of its events (`Mux`, `players`).
                        let controller = identify(&s.dev, &s.node);
                        println!("pad: source {} is {} ({})", s.source, controller.key, controller.name);
                        let controller_key = controller.key.clone();
                        send(PadEvent::Connected { source: s.source, controller });
                        let (send, done_tx) = (send.clone(), done_tx.clone());
                        let name = s.name.clone();
                        std::thread::spawn(move || {
                            let source = s.source;
                            let end = pump_started(s, &controller_key, |e| send(e));
                            let _ = done_tx.send((source, end));
                        });
                        name
                    })
                    .collect(),
            )
        };
        // Watched before the first look, so a node that appears in between is not missed.
        let watch = super::DirWatch::new(std::path::Path::new("/dev/input"));
        let names = step(&mut sup, &mut bus).unwrap_or_default();
        for n in &names {
            println!("pad: found {n}");
        }
        // BaseOS clamshell SP targets (RG35XX SP, RG34XX SP, RG SP) report their lid via stock
        // `axp2202-battery/hallkey` sysfs rather than an evdev `SW_LID` node. Strictly gated to
        // UI supervision on BaseOS clamshell targets so ROCKNIX `SW_LID` and RG Rotate swivel stay
        // completely untouched.
        #[cfg(feature = "brick")]
        if claim_power && crate::baseos::clamshell_host() {
            let send = hallkey_send;
            let path = crate::baseos::hallkey_path();
            println!("pad: monitoring BaseOS clamshell hallkey at {}", path.display());
            std::thread::spawn(move || {
                let mut mon = crate::baseos::HallkeyMonitor::new(crate::baseos::hallkey_closed_at(&path));
                loop {
                    std::thread::sleep(std::time::Duration::from_millis(150));
                    if !poll_baseos_hallkey_once(&mut mon, &path, |e| send(e)) {
                        break;
                    }
                }
            });
        }
        std::thread::spawn(move || {
            while let Some(names) = {
                // A node created, removed or given its permissions (a pad re-enumerated after a deep sleep, InputPlumber's
                // virtual pad made again, a Bluetooth pad) is looked at at once; otherwise once a second as before (a
                // pump that ended, a node that could not be opened yet). It used to be up to a second after any change.
                match &watch {
                    Some(w) => {
                        w.wait(std::time::Duration::from_secs(1));
                    }
                    None => std::thread::sleep(std::time::Duration::from_secs(1)),
                }
                step(&mut sup, &mut bus)
            } {
                for n in names {
                    println!("pad: connected {n}");
                    crate::trace::step("pad: connected");
                }
            }
        });
        names
    }

    /// A film or music is silent as soon as the lid closes, whatever the app is busy with and whoever puts the device to sleep.
    fn lid_closes() {
        #[cfg(target_os = "linux")]
        crate::pocket_media_host::quiet::now("the lid closed");
    }

    /// Reads BaseOS clamshell `hallkey` once and emits `PadEvent::Lid` on genuine close/open edges.
    /// Records `sleep::note_lid_open()` on open transitions so auto-off wake detection sees the lid open
    /// immediately even before the UI processes the event. Returns `false` when the receiver closed.
    #[cfg(feature = "brick")]
    pub(crate) fn poll_baseos_hallkey_once(
        mon: &mut crate::baseos::HallkeyMonitor,
        path: &std::path::Path,
        mut send: impl FnMut(PadEvent) -> bool,
    ) -> bool {
        if let Some(closed) = mon.poll(crate::baseos::hallkey_closed_at(path)) {
            if closed {
                lid_closes();
            } else {
                crate::sleep::note_lid_open();
            }
            return send(PadEvent::Lid {
                source: crate::baseos::HALLKEY_SOURCE,
                closed,
            });
        }
        true
    }

    /// ROCKNIX's built-in H700 pad (`rocknix-singleadc-joypad`) reports the printed X key as BTN_WEST and the printed Y
    /// key as BTN_NORTH (ROCKNIX corrects this in its RetroArch and SDL configs). Only that name is crossed over.
    #[cfg(not(feature = "brick"))]
    pub(super) fn is_h700_pad(name: &str) -> bool {
        name.trim() == "H700 Gamepad"
    }

    #[cfg(feature = "brick")]
    pub(super) fn is_h700_pad(name: &str) -> bool {
        name.trim() == "H700 Gamepad" || crate::brick_profile::is_pad(name)
            || (crate::paperplane::host() && name.trim() == "gpio-keys-gamepad")
    }

    /// `button`, for the device called `name`: the H700 pad's X and Y cross over, so printed X is `North` and printed
    /// Y is `West` like on every other pad. This is the only place evdev keys become `Button`, for the UI and the core.
    #[cfg(test)]
    pub(super) fn button_on(name: &str, code: KeyCode) -> Option<Button> {
        #[cfg(feature = "brick")]
        { button_on_for(crate::device::current().model, name, code, crate::brick_profile::legacy_input_fkeys()) }
        #[cfg(not(feature = "brick"))]
        { positional_button_for(crate::device::current().model, name, code) }
    }

    pub(super) fn button_on_for(model: Option<crate::device::Model>, name: &str, code: KeyCode, legacy_fkeys: bool) -> Option<Button> {
        #[cfg(feature = "brick")]
        {
            if let Some(mapped) = crate::baseos::pad_button(name, code.code()) { return mapped; }
            if let Some(b) = crate::darkos::pad_button(name, code.code()) { return Some(b); }
            if crate::brick_profile::is_pad(name) {
                match code {
                    KeyCode::BTN_THUMBL if legacy_fkeys => return Some(Button::F1),
                    KeyCode::BTN_THUMBR if legacy_fkeys => return Some(Button::F2),
                    KeyCode::KEY_F1 => return Some(Button::F1),
                    KeyCode::KEY_F2 => return Some(Button::F2),
                    // Separate HOME key (172) on Brick Pro and Smart Pro S pads.
                    KeyCode::KEY_HOMEPAGE => return Some(Button::Mode),
                    _ => {}
                }
            }
            // Smart Pro S may also emit KEY_HOMEPAGE (172) from an auxiliary gpio-keys input device.
            if matches!(model, Some(crate::device::Model::Brick(crate::brick_profile::Board::SmartProS)))
                && code == KeyCode::KEY_HOMEPAGE
            {
                return Some(Button::Mode);
            }
        }
        #[cfg(not(feature = "brick"))]
        let _ = legacy_fkeys;
        positional_button_for(model, name, code)
    }

    /// Which key besides BTN_MODE is HOME on `model` (`rk3566_home_key`).
    pub(crate) fn home_for(model: Option<crate::device::Model>) -> Option<crate::device::Rk3566Home> {
        match model {
            Some(crate::device::Model::Rk3566(b)) => Some(crate::device::rk3566_home(b)),
            // The RG Vita Pro's HOME key is `adc-keys-home` too (BTN_Z, InputPlumber's F1 in `rg_vita_pro_map`), as the
            // RK3566 boards' F key; its BTN_MODE key comes as Guide and is HOME the usual way.
            Some(crate::device::Model::RgVitaPro) => Some(crate::device::Rk3566Home::FKey),
            // The dArkOS port's RGB30 (an H700-shaped row, `darkos::BOARDS`): its `retrogame_joypad` has no F key (the
            // RK2023's controls), so the right stick's click is HOME, as it is dArkOS's own hotkey there.
            Some(crate::device::Model::H700(b)) if b.key == "darkos-rgb30" => Some(crate::device::Rk3566Home::RightStickClick),
            _ => None,
        }
    }

    fn positional_button_for(model: Option<crate::device::Model>, name: &str, code: KeyCode) -> Option<Button> {
        let home = home_for(model);
        if let Some(b) = rk3566_home_key(home, code) {
            return Some(b);
        }
        match (button(code), is_h700_pad(name)) {
            (Some(Button::North), true) => Some(Button::West),
            (Some(Button::West), true) => Some(Button::North),
            (b, _) => b,
        }
    }

    /// HOME on an RK3566 board (`device::rk3566_home`): the F key (InputPlumber's keyboard sends it as F1, the bare
    /// `adc-keys-home` as BTN_BACK) or, on the boards without one, the right stick's click. None: the usual `button`.
    pub(crate) fn rk3566_home_key(home: Option<crate::device::Rk3566Home>, code: KeyCode) -> Option<Button> {
        use crate::device::Rk3566Home;
        match (home?, code) {
            (Rk3566Home::FKey, KeyCode::KEY_F1 | KeyCode::BTN_BACK) => Some(Button::Mode),
            (Rk3566Home::RightStickClick, KeyCode::BTN_THUMBR) => Some(Button::Mode),
            _ => None,
        }
    }

    pub(super) fn button(code: KeyCode) -> Option<Button> {
        Some(match code {
            KeyCode::BTN_DPAD_UP => Button::Up,
            KeyCode::BTN_DPAD_DOWN => Button::Down,
            KeyCode::BTN_DPAD_LEFT => Button::Left,
            KeyCode::BTN_DPAD_RIGHT => Button::Right,
            KeyCode::BTN_SOUTH => Button::South,
            KeyCode::BTN_EAST => Button::East,
            KeyCode::BTN_NORTH => Button::North,
            KeyCode::BTN_WEST => Button::West,
            KeyCode::BTN_TL => Button::L1,
            KeyCode::BTN_TR => Button::R1,
            KeyCode::BTN_TL2 => Button::L2,
            KeyCode::BTN_TR2 => Button::R2,
            KeyCode::BTN_THUMBL => Button::L3,
            KeyCode::BTN_THUMBR => Button::R3,
            KeyCode::BTN_SELECT => Button::Select,
            KeyCode::BTN_START => Button::Start,
            KeyCode::BTN_MODE | KeyCode::KEY_HOME => Button::Mode,
            KeyCode::BTN_BACK => Button::Back,
            // InputPlumber's ROCKNIX profile turns the Retroid/AYN BACK button into F1 on its virtual keyboard.
            KeyCode::KEY_F1 => Button::Back,
            KeyCode::KEY_POWER => Button::Power,
            KeyCode::KEY_VOLUMEUP => Button::VolUp,
            KeyCode::KEY_VOLUMEDOWN => Button::VolDown,
            _ => return None,
        })
    }

    /// Blocks on one device and forwards its events; meant to run on its own thread. When the device goes away
    /// (or `send` says nobody listens), everything it still held is released first, so no button stays "pressed",
    /// and then `Disconnected` says it is gone.
    pub fn pump(source: usize, dev: Device, send: impl Fn(PadEvent) -> bool) -> PumpEnd {
        use std::os::fd::AsRawFd;
        let node = std::fs::read_link(format!("/proc/self/fd/{}", dev.as_raw_fd())).unwrap_or_default();
        let key = identify(&dev, &node.to_string_lossy()).key;
        pump_for(source, dev, &key, &super::ReaderStop::new(), send)
    }

    fn pump_started(s: super::Started<Device>, key: &str, send: impl Fn(PadEvent) -> bool) -> PumpEnd {
        pump_for(s.source, s.dev, key, &s.stop, send)
    }

    fn pump_for(source: usize, mut dev: Device, key: &str, stop: &super::ReaderStop, send: impl Fn(PadEvent) -> bool) -> PumpEnd {
        let held = std::cell::RefCell::new(Held::default());
        let remap = std::cell::RefCell::new(super::bindings::Remap::default());
        let tracked = |e: PadEvent| {
            super::publish_lid(&crate::touch::SWIVEL, &e);
            if matches!(e, PadEvent::Button { .. }) {
                let layout = super::bindings::layout(key);
                for ev in remap.borrow_mut().events(key, &layout, e) {
                    held.borrow_mut().observe(&ev);
                    if !send(ev) {
                        return false;
                    }
                }
                true
            } else {
                held.borrow_mut().observe(&e);
                send(e)
            }
        };
        // A swivel already turned when this reader starts sends no event (the kernel reports changes only). Read on a
        // second, short-lived fd of the same node, opened after this reader's: EVIOCGSW drops the switch events queued on
        // the fd it is asked on (evdev_handle_get_val flushes them), so asked on ours a lid closed between our open and
        // the question was gone, and only logged. Asked on another fd, that close is still
        // queued here and read as an event.
        let level = if dev.supported_switches().is_some_and(|s| s.contains(SwitchCode::SW_LID)) {
            use std::os::fd::AsRawFd;
            std::fs::read_link(format!("/proc/self/fd/{}", dev.as_raw_fd())).ok().and_then(|node| lid_level_at(&node))
        } else {
            None
        };
        if let Some(e) = super::lid_at_start(source, level, crate::device::current().lid_turns_screen()) {
            if !tracked(e) {
                return PumpEnd::Closed;
            }
        }
        // A Select + Start pause key kept back for its window (`bindings::CHORD_WINDOW`): the reader wakes when it is due.
        let due = || remap.borrow().due();
        let fire = || {
            let late = remap.borrow_mut().tick(std::time::Instant::now());
            late.into_iter().all(|ev| {
                held.borrow_mut().observe(&ev);
                send(ev)
            })
        };
        let end = read_loop(source, &mut dev, stop, &tracked, &due, &fire);
        // No made-up release of buttons whose release triggers tap/hold actions (Power, North/X):
        // downstream handlers disarm on `Disconnected` before `Mux` clears the pulled device's state.
        for e in held.borrow_mut().disconnect(source) {
            send(e);
        }
        end
    }

    fn read_loop(
        source: usize,
        dev: &mut Device,
        stop: &super::ReaderStop,
        send: &impl Fn(PadEvent) -> bool,
        due: &dyn Fn() -> Option<std::time::Instant>,
        fire: &dyn Fn() -> bool,
    ) -> PumpEnd {
        use std::os::fd::AsRawFd;
        // poll readiness is not a promise that the following read can block safely (disconnect/revoke can race).
        if dev.set_nonblocking(true).is_err() { return PumpEnd::DeviceGone; }
        #[cfg(feature = "brick")]
        let host_power = crate::darkos::host() && !dev.is_grabbed();
        let mut decoder = super::decode::Decoder::new(dev);
        let wake = stop.wake.as_ref().map_or(-1, AsRawFd::as_raw_fd);
        loop {
            if !stop.active() { return PumpEnd::DeviceGone; }
            let mut fds = [
                libc::pollfd { fd: dev.as_raw_fd(), events: libc::POLLIN, revents: 0 },
                libc::pollfd { fd: wake, events: libc::POLLIN, revents: 0 },
            ];
            // Only if eventfd creation failed, a bounded wait still lets retirement finish. Normal idle is asleep.
            // A kept-back pause chord key (`bindings::Remap::due`) bounds the sleep to its window.
            let idle = if wake < 0 { 100 } else { -1 };
            let timeout = match due() {
                Some(at) => {
                    let left = at.saturating_duration_since(std::time::Instant::now()).as_millis().min(1000) as i32 + 1;
                    if idle < 0 { left } else { left.min(idle) }
                }
                None => idle,
            };
            // SAFETY: two live descriptors (a negative fd is ignored), and the array lives through poll.
            let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };
            if ready < 0 {
                if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted { continue; }
                return PumpEnd::DeviceGone;
            }
            if due().is_some_and(|at| std::time::Instant::now() >= at) && !fire() {
                return PumpEnd::Closed;
            }
            if !stop.active() || fds[0].revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
                return PumpEnd::DeviceGone;
            }
            if fds[0].revents & libc::POLLIN == 0 { continue; }
            let events = match dev.fetch_events() {
                Ok(events) => events,
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted) => continue,
                Err(_) => return PumpEnd::DeviceGone,
            };
            let mut batch: Vec<_> = events.collect();
            // Only for InputPlumber's pad, whose Guide is a copy of SELECT (`decode::guide_echo_for`); other pads keep their order.
            if decoder.guide_echo() { super::decode::select_before_guide(&mut batch); }
            let now = std::time::SystemTime::now();
            for ev in batch {
                // Unclaimed keys stay the host's. This also prevents the core from forwarding power a second time.
                #[cfg(feature = "brick")]
                if host_power && matches!(ev.destructure(), EventSummary::Key(_, KeyCode::KEY_POWER, _)) { continue; }
                if !stop.active() { return PumpEnd::DeviceGone; }
                // The power key's own time stamp, the kernel's (evdev's clock is CLOCK_REALTIME unless asked otherwise):
                // after a wake by the key, how long the resume took before anything of ours ran (`sleep`'s log line).
                if let EventSummary::Key(_, KeyCode::KEY_POWER, 1) = ev.destructure() {
                    if let Ok(age) = std::time::SystemTime::now().duration_since(ev.timestamp()) {
                        if age < std::time::Duration::from_secs(60) {
                            crate::sleep::note_power_key(age);
                        }
                    }
                }
                // A lid opened, counted here as the power key is: the switch-off after sleeping asks whether someone
                // opened a clamshell during the suspend, even when the UI hasn't read the event yet (`sleep::Watch`).
                match ev.destructure() {
                    EventSummary::Switch(_, SwitchCode::SW_LID, 0) => crate::sleep::note_lid_open(),
                    // The RG Rotate's swivel only turns the screen.
                    EventSummary::Switch(_, SwitchCode::SW_LID, _) if !crate::device::current().lid_turns_screen() => lid_closes(),
                    _ => {}
                }
                // Kernel evdev ring overflow (for example during a long pause menu session under SIGSTOP):
                // resync all buttons, hats, and axes against live kernel state so no dropped release stays stuck.
                if let EventSummary::Synchronization(_, evdev::SynchronizationCode::SYN_DROPPED, _) = ev.destructure() {
                    for out in decoder.resync(source, dev) {
                        if !send(out) { return PumpEnd::Closed; }
                    }
                    continue;
                }
                for out in decoder.event_read_at(source, ev, now) {
                    if !send(out) { return PumpEnd::Closed; }
                }
            }
            // Late stick values go on once the queue is read empty (`Decoder::event_read_at`): only the newest.
            if decoder.has_backlog() && !readable_now(dev.as_raw_fd()) {
                for out in decoder.flush(source) {
                    if !send(out) { return PumpEnd::Closed; }
                }
            }
        }
    }

    /// Whether more events wait on `fd` right now.
    fn readable_now(fd: std::os::fd::RawFd) -> bool {
        let mut fds = [libc::pollfd { fd, events: libc::POLLIN, revents: 0 }];
        // SAFETY: one live descriptor, the array lives through poll; a zero timeout never blocks.
        unsafe { libc::poll(fds.as_mut_ptr(), 1, 0) > 0 && fds[0].revents & libc::POLLIN != 0 }
    }

    #[cfg(test)]
    mod hotplug_tests {
        use super::*;
        use std::sync::mpsc;
        use std::time::{Duration, Instant};

        /// A supervisor can retire an open node before its fd reports ENODEV. The old reader must let go even
        /// while the controller is silent; otherwise it holds a menu direction and survives every replacement.
        #[test]
        #[ignore = "requires /dev/uinput and permission to create/read its event node; run explicitly as root"]
        fn retiring_a_silent_reader_releases_held_input_during_capture() {
            use evdev::{uinput::VirtualDevice, AttributeSet};
            use std::os::unix::ffi::OsStrExt;
            let mut pad = VirtualDevice::builder().unwrap().name("pocket-freeze-proof")
                .with_keys(&AttributeSet::from_iter([KeyCode::BTN_SOUTH, KeyCode::BTN_TL2])).unwrap().build().unwrap();
            let path = pad.enumerate_dev_nodes_blocking().unwrap().next().unwrap().unwrap();
            let created = !path.exists();
            if created {
                let ids = std::fs::read_to_string(pad.get_syspath().unwrap().join(path.file_name().unwrap()).join("dev")).unwrap();
                let (major, minor) = ids.trim().split_once(':').unwrap();
                let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
                assert_eq!(unsafe { libc::mknod(name.as_ptr(), libc::S_IFCHR | 0o600, libc::makedev(major.parse().unwrap(), minor.parse().unwrap())) }, 0);
            }
            struct Bus { node: Node }
            impl DeviceBus for Bus {
                type Dev = Device;
                fn nodes(&mut self) -> Vec<Node> { vec![self.node.clone()] }
                fn open(&mut self, node: &str) -> Probe<Self::Dev> {
                    Probe::Wanted("test pad".into(), Device::open(node).unwrap())
                }
            }
            let mut bus = Bus { node: (path.to_string_lossy().into(), 1) };
            let mut sup = Supervisor::default();
            let start = sup.tick(&mut bus).started.pop().unwrap();
            let (tx, rx) = mpsc::channel();
            let reader = std::thread::spawn(move || pump_started(start, "bt:freeze-proof", |e| tx.send(e).is_ok()));
            pad.emit(&[InputEvent::new(1, KeyCode::BTN_TL2.0, 1)]).unwrap();
            let pressed = rx.recv_timeout(Duration::from_secs(2)).unwrap();
            assert!(matches!(pressed, PadEvent::Button { button: Button::L2, pressed: true, .. }));
            // Capture waits for another press while the node is replaced. No new input wakes the old fd.
            let capture = super::super::bindings::Capture::new(Button::South, Instant::now());
            assert!(!capture.expired(Instant::now()));
            bus.node.1 = 2;
            let tick = sup.tick(&mut bus);
            assert_eq!(tick.lost.len(), 1);
            let release = rx.recv_timeout(Duration::from_secs(1));
            let disconnect = rx.recv_timeout(Duration::from_millis(200));
            // Always destroy our device and join the reader, including on the unfixed code.
            drop(tick);
            drop(pad);
            reader.join().unwrap();
            if created { std::fs::remove_file(path).unwrap(); }
            assert!(matches!(release, Ok(PadEvent::Button { button: Button::L2, pressed: false, .. })), "retired reader kept L2 held: {release:?}");
            assert!(matches!(disconnect, Ok(PadEvent::Disconnected { .. })), "retired reader stayed alive: {disconnect:?}");
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod lid_tests {
    use super::linux::switch;
    use super::PadEvent;
    use evdev::{EventType, InputEvent, SwitchCode};

    /// The Flip 2's hall sensor as the kernel reports it (`gpio-keys`, `linux,code = <SW_LID>`, EV_SW): closed, a
    /// SYN_REPORT, opened. Other switches and the report are not ours.
    #[test]
    fn the_lid_switch_reads_as_closed_and_opened() {
        let stream = [
            InputEvent::new(EventType::SWITCH.0, SwitchCode::SW_LID.0, 1),
            InputEvent::new(EventType::SYNCHRONIZATION.0, 0, 0),
            InputEvent::new(EventType::SWITCH.0, SwitchCode::SW_HEADPHONE_INSERT.0, 1),
            InputEvent::new(EventType::SWITCH.0, SwitchCode::SW_LID.0, 0),
        ];
        let got: Vec<PadEvent> = stream.iter().filter_map(|e| switch(7, e)).collect();
        assert!(matches!(got[..], [PadEvent::Lid { source: 7, closed: true }, PadEvent::Lid { source: 7, closed: false }]), "{got:?}");
    }

    /// The RG Rotate started with its swivel already turned: the kernel reports `SW_LID` only when it changes, so before
    /// 01.12.2026 pocket-ui never heard of the turn and read the touch panel unturned until the swivel moved twice.
    /// The level read at the reader's start is an event now; a real lid (the Flip 2) closed at start stays logged only.
    #[test]
    fn a_swivel_turned_before_the_start_is_an_event_a_closed_lid_is_not() {
        use super::lid_at_start;
        assert!(matches!(lid_at_start(4, Some(true), true), Some(PadEvent::Lid { source: 4, closed: true })), "Rotate, turned");
        assert!(matches!(lid_at_start(4, Some(false), true), Some(PadEvent::Lid { source: 4, closed: false })), "Rotate, open");
        assert!(lid_at_start(4, Some(true), false).is_none(), "Flip 2: a closed lid at start does not sleep the device");
        assert!(lid_at_start(4, None, true).is_none(), "no SW_LID on this device (or EVIOCGSW failed): nothing");
        let rotate = crate::device::from_override("rgrotate");
        let flip = crate::device::from_override("flip2");
        assert!(rotate.lid_turns_screen() && !flip.lid_turns_screen());
    }

    /// Through the lid reader's own path (`lid_at_start`, then `publish_lid` on every event it passes on, as `pump_for`
    /// does) into the touch reader's mapping: started turned, the first tap is turned; a retiring reader's late "turned"
    /// after its replacement read "open" changes nothing; the swivel opened on the current reader turns the taps back.
    #[test]
    fn the_lid_readers_levels_reach_the_touch_mapping() {
        use super::{lid_at_start, publish_lid};
        use crate::touch::tests::{rotate_parser, rotate_tap};
        static LEVEL: crate::touch::Swivel = crate::touch::Swivel::new();
        let mut taps = rotate_parser(&LEVEL, "");
        // Reader 2 starts with the swivel turned: no kernel event, only the level it reads.
        let start = lid_at_start(2, Some(true), true).expect("the Rotate's start level is an event");
        publish_lid(&LEVEL, &start);
        let (x, y) = rotate_tap(&mut taps, 1, 712, 8);
        assert!(x < 20.0 && y < 20.0, "started turned: the picture's top left, got {x} {y}");
        // Its node is replaced; reader 4 starts and reads "open"; then reader 2's last queued event arrives.
        publish_lid(&LEVEL, &lid_at_start(4, Some(false), true).unwrap());
        publish_lid(&LEVEL, &PadEvent::Lid { source: 2, closed: true });
        let (x, y) = rotate_tap(&mut taps, 2, 712, 8);
        assert!(x > 700.0 && y < 20.0, "open: the late event of the retired reader is ignored, got {x} {y}");
        // The current reader's own events go through as they come.
        let turned = [InputEvent::new(EventType::SWITCH.0, SwitchCode::SW_LID.0, 1)];
        for e in turned.iter().filter_map(|e| switch(4, e)) {
            publish_lid(&LEVEL, &e);
        }
        let (x, y) = rotate_tap(&mut taps, 3, 712, 8);
        assert!(x < 20.0 && y < 20.0, "turned on the current reader, got {x} {y}");
    }

    /// EVIOCGSW drops the switch events queued on the fd it is asked on (evdev_handle_get_val). A lid closed between the
    /// reader's open and its start-level question must still reach the reader as an event (a Flip 2 or RG DS Plus would
    /// otherwise stay awake under pocket-ui's inhibitor, since a closed real lid at start is only logged). Needs
    /// /dev/uinput (root); not run in the gate. On the old code (the question asked on the reader's own fd) the queued
    /// close is gone.
    #[test]
    #[ignore = "requires /dev/uinput and permission to create/read its event node; run explicitly as root"]
    fn asking_the_start_level_keeps_a_queued_lid_close_for_the_reader() {
        use evdev::{uinput::VirtualDevice, AttributeSet};
        let mut lid = VirtualDevice::builder().unwrap().name("pocket-lid-proof")
            .with_switches(&AttributeSet::from_iter([SwitchCode::SW_LID])).unwrap().build().unwrap();
        let path = lid.enumerate_dev_nodes_blocking().unwrap().next().unwrap().unwrap();
        let mut reader = evdev::Device::open(&path).unwrap();
        // Closed after the reader opened its fd, before it asks for the level.
        lid.emit(&[InputEvent::new(EventType::SWITCH.0, SwitchCode::SW_LID.0, 1)]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert_eq!(super::linux::lid_level_at(&path), Some(true), "the level is closed");
        reader.set_nonblocking(true).unwrap();
        let queued: Vec<PadEvent> = reader.fetch_events().map(|evs| evs.filter_map(|e| switch(0, &e)).collect()).unwrap_or_default();
        assert!(matches!(queued[..], [PadEvent::Lid { closed: true, .. }]), "the close is still the reader's: {queued:?}");
    }

    #[cfg(feature = "brick")]
    #[test]
    fn baseos_hallkey_poll_emits_lid_close_and_open_events_only_on_edges() {
        let dir = crate::testutil::TestDir::new("pad-baseos-hallkey");
        let hall = dir.join("hallkey");
        std::fs::write(&hall, "1\n").unwrap();
        let mut mon = crate::baseos::HallkeyMonitor::new(crate::baseos::hallkey_closed_at(&hall));
        let mut got = Vec::new();
        assert!(super::linux::poll_baseos_hallkey_once(&mut mon, &hall, |e| { got.push(e); true }));
        assert!(got.is_empty(), "steady open emits no event");

        std::fs::write(&hall, "0\n").unwrap();
        assert!(super::linux::poll_baseos_hallkey_once(&mut mon, &hall, |e| { got.push(e); true }));
        assert!(super::linux::poll_baseos_hallkey_once(&mut mon, &hall, |e| { got.push(e); true }));

        std::fs::write(&hall, "1\n").unwrap();
        assert!(super::linux::poll_baseos_hallkey_once(&mut mon, &hall, |e| { got.push(e); true }));

        assert!(
            matches!(
                got[..],
                [
                    PadEvent::Lid { source, closed: true },
                    PadEvent::Lid { source: s2, closed: false }
                ] if source == crate::baseos::HALLKEY_SOURCE && s2 == crate::baseos::HALLKEY_SOURCE
            ),
            "expected single close then single open event, got {got:?}"
        );
    }
}

#[cfg(all(test, target_os = "linux"))]
mod ayn_input_tests {
    use super::{linux, Button};
    use evdev::KeyCode;

    #[test]
    fn inputplumber_ayn_aliases_keep_home_back_start_and_stick_clicks_distinct() {
        for (code, want) in [
            (KeyCode::BTN_MODE, Button::Mode), (KeyCode::KEY_HOME, Button::Mode),
            (KeyCode::KEY_F1, Button::Back), (KeyCode::BTN_BACK, Button::Back),
            (KeyCode::BTN_SELECT, Button::Select), (KeyCode::BTN_START, Button::Start),
            (KeyCode::BTN_THUMBL, Button::L3), (KeyCode::BTN_THUMBR, Button::R3),
        ] {
            assert_eq!(linux::button(code), Some(want));
        }
        // Plain ds5 target currently drops the Edge-only paddles. Do not turn them into face/menu buttons.
        assert_eq!(linux::button(KeyCode::BTN_Z), None);
        assert_eq!(linux::button(KeyCode::BTN_C), None);
    }

    /// HOME on the RK3566 boards under ROCKNIX's InputPlumber (20261101 maps): the F key (InputPlumber's keyboard F1, or
    /// BTN_BACK from the bare `adc-keys-home`) on the Anbernics, the right stick's click on the Powkiddys without a menu
    /// key; nothing changes on any other device.
    #[test]
    fn rk3566_boards_find_home_on_the_f_key_or_the_right_stick() {
        use crate::device::Rk3566Home::{FKey, RightStickClick};
        assert_eq!(linux::rk3566_home_key(Some(FKey), KeyCode::KEY_F1), Some(Button::Mode));
        assert_eq!(linux::rk3566_home_key(Some(FKey), KeyCode::BTN_BACK), Some(Button::Mode));
        assert_eq!(linux::rk3566_home_key(Some(FKey), KeyCode::BTN_THUMBR), None, "R3 stays R3 where there is an F key");
        assert_eq!(linux::rk3566_home_key(Some(RightStickClick), KeyCode::BTN_THUMBR), Some(Button::Mode));
        assert_eq!(linux::rk3566_home_key(Some(RightStickClick), KeyCode::KEY_F1), None);
        for code in [KeyCode::KEY_F1, KeyCode::BTN_BACK, KeyCode::BTN_THUMBR, KeyCode::BTN_SELECT, KeyCode::BTN_MODE] {
            assert_eq!(linux::rk3566_home_key(None, code), None, "{code:?} on another device");
        }
    }

    /// The RG Vita Pro's HOME key (`adc-keys-home`, InputPlumber's F1) pauses like the RK3566 boards' F key; its other keys
    /// stay what they are (R3 is R3, F1 on another handheld is Back).
    #[test]
    fn the_rg_vita_pro_home_key_is_the_pause_key() {
        let vita = linux::home_for(Some(crate::device::Model::RgVitaPro));
        assert_eq!(linux::rk3566_home_key(vita, KeyCode::KEY_F1), Some(Button::Mode));
        assert_eq!(linux::rk3566_home_key(vita, KeyCode::BTN_THUMBR), None, "R3 stays R3");
        assert_eq!(linux::button(KeyCode::BTN_MODE), Some(Button::Mode), "its BTN_MODE key is HOME too");
        let mini = linux::home_for(Some(crate::device::Model::MiniV2));
        assert_eq!(linux::rk3566_home_key(mini, KeyCode::KEY_F1), None);
        assert_eq!(linux::button(KeyCode::KEY_F1), Some(Button::Back), "F1 stays Back elsewhere");
    }

    /// The Powkiddy RGB30 on dArkOS has no F key: without R3 as HOME the port had no key that opens the pause menu there.
    /// The RG353M keeps its F key and its R3.
    #[cfg(feature = "brick")]
    #[test]
    fn the_rgb30_on_dark_os_pauses_with_r3() {
        let model = |key| crate::device::from_override(key).model;
        let rgb30 = linux::home_for(model("darkos-rgb30"));
        assert_eq!(linux::rk3566_home_key(rgb30, KeyCode::BTN_THUMBR), Some(Button::Mode));
        assert_eq!(crate::device::pause_key_for(model("darkos-rgb30")), "R3", "the hints name the key it has");
        let rg353m = linux::home_for(model("darkos-rg353m"));
        assert_eq!(linux::rk3566_home_key(rg353m, KeyCode::BTN_THUMBR), None, "R3 stays R3 where there is an F key");
    }

    /// An RG28XX (2026-10-31): the built-in "H700 Gamepad" sends the printed X as BTN_WEST and the printed Y as
    /// BTN_NORTH. After the swap printed X is `North` and printed Y `West`; other pads and other keys stay as they are.
    #[test]
    #[cfg(feature = "brick")]
    fn paperplane_buttons() {
        crate::paperplane::check_hosts(|h| {
            let (x, y) = if h == "paperplane" { (Button::North, Button::West) } else { (Button::West, Button::North) };
            assert_eq!(linux::button_on("gpio-keys-gamepad", KeyCode::BTN_WEST), Some(x));
            assert_eq!(linux::button_on("gpio-keys-gamepad", KeyCode::BTN_NORTH), Some(y));
            assert_eq!(linux::button_on("USB pad", KeyCode::BTN_WEST), Some(Button::West));
        });
    }

    #[test]
    fn the_h700_builtin_pad_crosses_x_and_y_and_other_pads_do_not() {
        assert_eq!(linux::button_on("H700 Gamepad", KeyCode::BTN_WEST), Some(Button::North));
        assert_eq!(linux::button_on("H700 Gamepad", KeyCode::BTN_NORTH), Some(Button::West));
        assert_eq!(linux::button_on("H700 Gamepad", KeyCode::BTN_SOUTH), Some(Button::South));
        assert_eq!(linux::button_on("H700 Gamepad", KeyCode::BTN_EAST), Some(Button::East));
        assert_eq!(linux::button_on("Xbox Wireless Controller", KeyCode::BTN_WEST), Some(Button::West));
        assert_eq!(linux::button_on("Xbox Wireless Controller", KeyCode::BTN_NORTH), Some(Button::North));
    }
}

#[cfg(all(test, target_os = "linux"))]
mod volume_key_device_tests {
    use super::linux::wants_keys;
    use evdev::KeyCode;

    /// The Mini V2 (2026-10-28, `/proc/bus/input/devices`): Vol+ is `gpio-keys`, Vol- is `pm8941_resin`, a device with
    /// that one key. "Vol- changes the volume and shows nothing": the resin node was not read.
    #[test]
    fn each_device_with_a_volume_key_is_read_also_when_it_has_only_vol_down() {
        let keys = |list: &'static [KeyCode]| move |c: KeyCode| list.contains(&c);
        assert!(wants_keys(keys(&[KeyCode::KEY_VOLUMEDOWN]), false), "pm8941_resin");
        assert!(wants_keys(keys(&[KeyCode::KEY_VOLUMEUP]), false), "gpio-keys");
        assert!(wants_keys(keys(&[KeyCode::KEY_POWER]), false), "pm8941_pwrkey");
        assert!(wants_keys(keys(&[KeyCode::BTN_SOUTH]), false), "a pad");
        assert!(!wants_keys(keys(&[KeyCode::KEY_A, KeyCode::KEY_MUTE]), false), "a keyboard");
        assert!(!wants_keys(keys(&[KeyCode::KEY_F1]), false), "F1 alone is not ours");
        assert!(wants_keys(keys(&[KeyCode::KEY_F1]), true), "InputPlumber's keyboard");
        assert!(wants_keys(keys(&[KeyCode::KEY_HOMEPAGE]), false), "dedicated HOME key (Smart Pro S)");
    }

    #[cfg(feature = "brick")]
    #[test]
    fn smart_pro_s_homepage_maps_to_mode_and_thumb_clicks_stay_l3_r3() {
        use super::linux::button_on_for;
        use super::Button;
        use crate::brick_profile::Board;
        use crate::device::Model;

        let sps = Some(Model::Brick(Board::SmartProS));
        assert_eq!(button_on_for(sps, "TRIMUI Player1", KeyCode::KEY_HOMEPAGE, false), Some(Button::Mode));
        assert_eq!(button_on_for(sps, "gpio-keys", KeyCode::KEY_HOMEPAGE, false), Some(Button::Mode));
        assert_eq!(button_on_for(sps, "TRIMUI Player1", KeyCode::BTN_THUMBL, false), Some(Button::L3));
        assert_eq!(button_on_for(sps, "TRIMUI Player1", KeyCode::BTN_THUMBR, false), Some(Button::R3));
    }
}

#[cfg(test)]
#[cfg(target_os = "linux")]
mod noise_device_tests {
    use super::linux::wanted;
    use evdev::{KeyCode, PropType};

    const PAD: &[KeyCode] = &[KeyCode::BTN_SOUTH, KeyCode::BTN_EAST, KeyCode::BTN_NORTH, KeyCode::BTN_WEST, KeyCode::BTN_TL, KeyCode::BTN_TR, KeyCode::BTN_SELECT, KeyCode::BTN_START, KeyCode::BTN_MODE];
    const TOUCHPAD: &[KeyCode] = &[KeyCode::BTN_LEFT, KeyCode::BTN_TOOL_FINGER, KeyCode::BTN_TOUCH, KeyCode::BTN_TOOL_DOUBLETAP];

    fn reads(keys: &[KeyCode], props: &[PropType], inputplumber: bool, lid: bool) -> bool {
        wanted(|c| keys.contains(&c), |p| props.contains(&p), inputplumber, lid)
    }

    /// A Mini V2 (`/proc/bus/input/devices`, 2026-11-14): InputPlumber shows the built-in pad as a virtual
    /// DualSense (uhid) with four nodes. Only the pad is read; its motion sensors (PROP 0x40), its touchpad (PROP 0x5,
    /// BTN_TOUCH) and its headset jack never are, so none of them can wake the dark screen or keep it awake.
    #[test]
    fn of_a_dualsense_only_the_pad_is_read_never_its_motion_sensors_touchpad_or_jack() {
        assert!(reads(PAD, &[], false, false), "Sony Interactive Entertainment DualSense Wireless Controller");
        assert!(!reads(&[], &[PropType::ACCELEROMETER], false, false), "… Motion Sensors");
        assert!(!reads(TOUCHPAD, &[PropType::POINTER, PropType::BUTTONPAD], false, false), "… Touchpad");
        assert!(!reads(&[], &[], false, false), "… Headset Jack (a switch, not the lid)");
    }

    /// The same for every pad with a gyro or a touchpad: a DualShock 4 ("Wireless Controller Motion Sensors",
    /// "… Touchpad"), a Switch Pro, Joy-Con or 8BitDo in Switch mode (hid-nintendo's "… IMU"). Even a motion or touch
    /// node that also lists pad keys is not read: what it sends while the pad lies still is not somebody playing.
    #[test]
    fn motion_sensors_and_touch_surfaces_of_any_pad_are_never_read_even_with_pad_keys() {
        for (name, keys, props) in [
            ("DualShock 4 Motion Sensors", &[][..], &[PropType::ACCELEROMETER][..]),
            ("DualShock 4 Touchpad", TOUCHPAD, &[PropType::POINTER, PropType::BUTTONPAD][..]),
            ("Nintendo Switch Pro Controller IMU", &[][..], &[PropType::ACCELEROMETER][..]),
            ("Nintendo Switch Left Joy-Con IMU", &[][..], &[PropType::ACCELEROMETER][..]),
            ("a motion node that also lists pad keys", PAD, &[PropType::ACCELEROMETER][..]),
            ("a touch surface that also lists pad keys", &[KeyCode::BTN_SOUTH, KeyCode::BTN_TOUCH][..], &[][..]),
            ("an old two-finger touchpad with pad keys", PAD, &[PropType::SEMI_MT][..]),
        ] {
            assert!(!reads(keys, props, false, false), "{name} must not be read");
        }
    }

    /// What is read stays read: the pads (Xbox, the H700's, the Brick's, a Switch Pro's own pad node), the power and
    /// volume keys, InputPlumber's keyboard and the Flip 2's lid.
    #[test]
    fn pads_keys_inputplumbers_keyboard_and_the_lid_are_still_read() {
        assert!(reads(PAD, &[], false, false), "a pad");
        assert!(reads(&[KeyCode::KEY_POWER], &[], false, false), "pm8941_pwrkey");
        assert!(reads(&[KeyCode::KEY_VOLUMEDOWN], &[], false, false), "pm8941_resin");
        assert!(reads(&[KeyCode::KEY_F1, KeyCode::KEY_A], &[], true, false), "InputPlumber Keyboard");
        assert!(reads(&[], &[], false, true), "the lid");
    }
}
