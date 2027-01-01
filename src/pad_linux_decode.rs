//! evdev → positional controls. SDL's Linux button/axis indices are capability ordered, never evdev codes.
use super::{Axis, Button, PadEvent};
use evdev::{AbsoluteAxisCode as Abs, Device, EventSummary, InputEvent, KeyCode};
use std::collections::BTreeMap;

const DB: &str = include_str!("../assets/controllers/gamecontrollerdb.txt");
pub const PRESS: f32 = 0.55;
pub const RELEASE: f32 = 0.40;
/// A stick or trigger value older than this when it is read waited in the kernel's queue: nothing read the device
/// for a while (pocket-ui stopped by a test harness and let go on again, a long stall). Readers normally take an
/// event within milliseconds.
pub const STALE: std::time::Duration = std::time::Duration::from_secs(1);

#[derive(Clone, Copy)]
enum Target { Button(Button), Axis(Axis) }

/// Created on the reader thread, once per event node; event processing does no file IO.
pub struct Decoder {
    keys: BTreeMap<u16, Button>,
    axes: BTreeMap<u16, (Axis, i32, i32)>,
    hats: BTreeMap<u16, Vec<(Button, i32)>>,
    /// Signed axis-to-button bindings (SDL `+aN`/`-aN` records and stickless D-pad pads like the 8BitDo M30).
    axis_buttons: BTreeMap<u16, (i32, i32, Vec<(Button, i32)>)>,
    held: BTreeMap<(u16, u16, Button), bool>,
    id: (u16, u16, u16, u16),
    /// Capability-ordered SDL button index (`bN`) for each advertised evdev key code.
    key_indices: BTreeMap<u16, usize>,
    name: String,
    /// The newest value of each stick and trigger that came out of the kernel's queue late (`event_read_at`).
    backlog: BTreeMap<u16, i32>,
    /// On an RK3566 board ROCKNIX's InputPlumber sends Guide (BTN_MODE) with every SELECT (`anbernic_gen1` and `powkiddy`
    /// maps, "Guide Button (Select)", listed after "Select Button"): a BTN_MODE press that comes within `GUIDE_ECHO` of a
    /// SELECT press is that copy, and it and its release are dropped. Otherwise SELECT would be HOME held, and a game would
    /// never get SELECT (`hotkeys`). HOME there is the F key or the right stick's click (`pad::linux::rk3566_home_key`).
    guide_echo: bool,
    select_down_at: Option<std::time::SystemTime>,
    guide_dropped: bool,
    /// On the RG Rotate a d-pad press can close the opposite contact for 40–70 ms right after it (measured 01.12.2026 on
    /// One unit: every LEFT press also fired the RIGHT line 3–13 ms later, its GPIO interrupt count rising by two).
    /// InputPlumber's hat then flips to the other side and back to the middle, while the first direction is still held.
    /// A flip to the other side within `DPAD_REBOUND` of the press is that rebound: dropped, the first direction stays.
    dpad_rebound: bool,
    /// Per hat axis: the direction last pressed and when, and whether a rebound of it was dropped.
    hat_press: BTreeMap<u16, (i32, std::time::SystemTime, bool)>,
}

/// How close behind a SELECT press a Guide press counts as InputPlumber's copy of it (both come from one source event).
pub const GUIDE_ECHO: std::time::Duration = std::time::Duration::from_millis(60);

/// How soon after a d-pad press a flip of the hat to the opposite side counts as the RG Rotate's rebound (`dpad_rebound`):
/// measured 3–13 ms; a thumb rocking from one side to the other takes far longer. A real flip this fast is lost for as
/// long as it is held (the hat sends nothing more until it changes), so the window stays short.
pub const DPAD_REBOUND: std::time::Duration = std::time::Duration::from_millis(20);

/// Whether a pad gets the d-pad rebound filter (`Decoder::dpad_rebound`): on the RG Rotate, only InputPlumber's virtual
/// DualSense (`01-rg-rotate.yaml`, `target_devices: ds5`, made through uhid); a Bluetooth or USB pad keeps every flip.
pub fn dpad_rebound_for(rotate: bool, bus: u16, vendor: u16, product: u16, virtual_dev: bool) -> bool {
    rotate && virtual_dev && bus == 0x03 && vendor == 0x054c && product == 0x0ce6
}

/// Whether a pad gets the Guide-echo filter (`Decoder::guide_echo`): on an RK3566 board, only InputPlumber's virtual pad,
/// the DualSense target of ROCKNIX's RK3566 maps (`target_devices: ds5`, USB bus, 054c:0ce6), made through uhid (`virtual_dev`:
/// its sysfs place is under `/devices/virtual/`; a real DualSense on the USB-C port is not, and keeps its PS button). A pad
/// whose F key is its own BTN_MODE (AURKNIX's `rocknix-joypad`, "retrogame_joypad", on the MiniLoong Pocket 1) keeps every F
/// press, also one right after SELECT.
pub fn guide_echo_for(rk3566: bool, bus: u16, vendor: u16, product: u16, virtual_dev: bool) -> bool {
    rk3566 && virtual_dev && bus == 0x03 && vendor == 0x054c && product == 0x0ce6
}

/// Whether an open event device is a virtual one (`/sys/class/input/eventN/device` under `/devices/virtual/`: uhid, uinput),
/// read once when its reader starts.
fn is_virtual(dev: &Device) -> bool {
    use std::os::fd::AsRawFd;
    std::fs::read_link(format!("/proc/self/fd/{}", dev.as_raw_fd()))
        .ok()
        .and_then(|node| node.file_name().map(|n| n.to_string_lossy().into_owned()))
        .and_then(|event| std::fs::canonicalize(format!("/sys/class/input/{event}/device")).ok())
        .is_some_and(|p| p.to_string_lossy().contains("/virtual/"))
}

/// One read's events with BTN_SELECT ahead of BTN_MODE (the order InputPlumber's map sends them in), so the echo filter
/// sees SELECT first also when both arrive in one report. Nothing else moves.
pub fn select_before_guide(batch: &mut [InputEvent]) {
    let rank = |e: &InputEvent| match e.destructure() {
        EventSummary::Key(_, KeyCode::BTN_SELECT, _) => 0,
        EventSummary::Key(_, KeyCode::BTN_MODE, _) => 1,
        _ => 2,
    };
    let (mut s, mut m) = (None, None);
    for (i, e) in batch.iter().enumerate() {
        match rank(e) { 0 if s.is_none() => s = Some(i), 1 if m.is_none() => m = Some(i), _ => {} }
    }
    if let (Some(s), Some(m)) = (s, m) {
        if m < s { batch[m..=s].rotate_right(1); }
    }
}

impl Decoder {
    pub fn new(dev: &Device) -> Self {
        let id = dev.input_id();
        let keys = dev.supported_keys().map(|k| k.iter().map(|k| k.0).collect()).unwrap_or_default();
        let ranges = dev.get_absinfo().map(|a| a.map(|(c, a)| (c.0, a.minimum(), a.maximum())).collect()).unwrap_or_default();
        let mut d = Self::with_caps(id.bus_type().0, id.vendor(), id.product(), id.version(), dev.name().unwrap_or(""), keys, ranges);
        // InputPlumber's pad is a uhid device: only then is a Guide right after SELECT its copy (`guide_echo_for`), and
        // only then is a flip of the d-pad the RG Rotate's rebound (`dpad_rebound_for`).
        if d.guide_echo || d.dpad_rebound {
            let virtual_dev = is_virtual(dev);
            d.guide_echo = d.guide_echo && virtual_dev;
            d.dpad_rebound = d.dpad_rebound && virtual_dev;
        }
        d
    }

    /// The Guide-echo filter is on for this pad (`guide_echo_for`): then the reader puts SELECT ahead of Guide in a batch.
    pub fn guide_echo(&self) -> bool {
        self.guide_echo
    }

    pub fn with_caps(bus: u16, vendor: u16, product: u16, version: u16, name: &str, keys: Vec<u16>, ranges: Vec<(u16, i32, i32)>) -> Self {
        #[cfg(feature = "brick")]
        let legacy_fkeys = crate::brick_profile::legacy_input_fkeys();
        #[cfg(not(feature = "brick"))]
        let legacy_fkeys = false;
        Self::with_caps_profile((bus, vendor, product, version), name, keys, ranges, legacy_fkeys)
    }

    /// Fixture readers supply the verified physical profile: the Brick advertises the Pro's unused Xbox capabilities too.
    /// Live readers use `with_caps`, which verifies the firmware identity instead of trusting the caller.
    #[doc(hidden)]
    pub fn with_caps_profile(id: (u16, u16, u16, u16), name: &str, keys: Vec<u16>, ranges: Vec<(u16, i32, i32)>, legacy_fkeys: bool) -> Self {
        Self::with_caps_for_device(id, name, keys, ranges, legacy_fkeys, crate::device::current().model)
    }

    /// Same as `with_caps_profile`, parameterized by the target device model so fixtures and journey tests can exercise
    /// model-specific decoder rules (RK3566 HOME/guide-echo, RG Rotate rebound) without mutating process-global state.
    #[doc(hidden)]
    pub fn with_caps_for_device(id: (u16, u16, u16, u16), name: &str, mut keys: Vec<u16>, mut ranges: Vec<(u16, i32, i32)>, legacy_fkeys: bool, model: Option<crate::device::Model>) -> Self {
        let (bus, vendor, product, version) = id;
        // Same two loops as SDL_sysjoystick.c (BTN_JOYSTICK first, then smaller key codes).
        keys.sort_by_key(|k| (*k < 0x120, *k));
        ranges.sort_by_key(|a| a.0);
        // The stock H700 kernel's `ANBERNIC-keys` reports the left stick on ABS_Z/ABS_RX and the right one on
        // ABS_RY/ABS_RZ, centred on 0 with a ±4096 swing. Read the usual way, pushing the left stick sideways would
        // pull L2 and moving it up or down would move the right stick. A property of the driver, so keyed on its name.
        let anbernic_sticks = { #[cfg(feature = "brick")] { crate::baseos::is_anbernic_pad(name) } #[cfg(not(feature = "brick"))] { false } };
        if anbernic_sticks {
            for a in ranges.iter_mut().filter(|a| matches!(Abs(a.0), Abs::ABS_Z | Abs::ABS_RX | Abs::ABS_RY | Abs::ABS_RZ) && a.2 <= a.1) {
                (a.1, a.2) = (-4096, 4096);
            }
        }
        // Virtual or not is read from the device (`Decoder::new`, `is_virtual`); fixtures are taken as InputPlumber's own.
        let guide_echo = guide_echo_for(model.is_some_and(|m| m.is_rk3566()), bus, vendor, product, true);
        let dpad_rebound = dpad_rebound_for(model == Some(crate::device::Model::RgRotate), bus, vendor, product, true);
        let key_indices: BTreeMap<u16, usize> = keys.iter().enumerate().map(|(i, &k)| (k, i)).collect();
        let mut out = Self { keys: BTreeMap::new(), axes: BTreeMap::new(), hats: BTreeMap::new(), axis_buttons: BTreeMap::new(), held: BTreeMap::new(), id, key_indices, name: name.into(), backlog: BTreeMap::new(),
            guide_echo, select_down_at: None, guide_dropped: false, dpad_rebound, hat_press: BTreeMap::new() };
        // The built-in Brick pad borrows the Xbox 360 USB ID. Its measured layout
        // (including F1/F2 and analog triggers) wins over generic Xbox/SDL guesses.
        let brick = name.trim() == "TRIMUI Player1";
        let has = |code: Abs| ranges.iter().any(|a| a.0 == code.0);
        // These raw MCU pads are normally hidden by InputPlumber. Their native
        // fallback keeps direct face positions and Retroid's HAT2 triggers.
        let native_mcu = vendor == 0x2020 && product == 0x3001 && matches!(name, "Retroid Pocket Gamepad" | "AYN Odin2 Gamepad");
        let retroid_triggers = native_mcu && has(Abs::ABS_HAT2X) && has(Abs::ABS_HAT2Y);
        let baseos_pad = { #[cfg(feature = "brick")] { crate::baseos::host() && crate::baseos::is_anbernic_pad(name) } #[cfg(not(feature = "brick"))] { false } };
        let known_layout = brick || native_mcu || baseos_pad || super::linux::is_h700_pad(name);
        // ROCKNIX's joypad driver and the stock H700 kernel's `ANBERNIC-keys` always report four stick axes.
        // On a model with one stick nothing is wired to the right one's.
        let no_right_stick = (name.trim() == "H700 Gamepad" || anbernic_sticks)
            && model.is_some_and(|m| m.is_h700() && m.stick_count() == 1);
        let z_stick = !known_layout && !has(Abs::ABS_RX) && !has(Abs::ABS_RY) && has(Abs::ABS_Z) && has(Abs::ABS_RZ);
        for &key in &keys {
            let mapped = super::linux::button_on_for(model, name, KeyCode(key), legacy_fkeys);
            if let Some(mut b) = mapped {
                // xpad follows Xbox X/Y codes (BTN_NORTH/BTN_WEST), rather than Sony's positional convention.
                if vendor == 0x045e && !known_layout { b = match b { Button::North => Button::West, Button::West => Button::North, b => b }; }
                // 8BitDo's generic HID descriptor has A before B; these are Nintendo letters.
                if vendor == 0x2dc8 && !known_layout && keys.contains(&KeyCode::BTN_C.0) { b = match b { Button::South => Button::East, Button::East => Button::South, b => b }; }
                out.keys.insert(key, b);
            }
        }
        for &(code, lo, hi) in &ranges {
            let axis = match Abs(code) {
                Abs::ABS_X | Abs::ABS_Y if anbernic_sticks => continue,
                Abs::ABS_Z if anbernic_sticks => Axis::LeftX, Abs::ABS_RX if anbernic_sticks => Axis::LeftY,
                Abs::ABS_RY | Abs::ABS_RZ if anbernic_sticks && no_right_stick => continue,
                Abs::ABS_RY if anbernic_sticks => Axis::RightX, Abs::ABS_RZ if anbernic_sticks => Axis::RightY,
                Abs::ABS_X => Axis::LeftX, Abs::ABS_Y => Axis::LeftY,
                Abs::ABS_RX | Abs::ABS_RY if no_right_stick => continue,
                Abs::ABS_RX => Axis::RightX, Abs::ABS_RY => Axis::RightY,
                Abs::ABS_Z | Abs::ABS_RZ if retroid_triggers => continue, // unused MCU axes, not triggers
                Abs::ABS_HAT2X if retroid_triggers => Axis::L2,
                Abs::ABS_HAT2Y if retroid_triggers => Axis::R2,
                Abs::ABS_Z if z_stick => Axis::RightX, Abs::ABS_RZ if z_stick => Axis::RightY,
                Abs::ABS_Z | Abs::ABS_BRAKE => Axis::L2,
                Abs::ABS_RZ | Abs::ABS_GAS => Axis::R2,
                Abs::ABS_HAT0X => { out.hats.insert(code, vec![(Button::Left, -1), (Button::Right, 1)]); continue; }
                Abs::ABS_HAT0Y => { out.hats.insert(code, vec![(Button::Up, -1), (Button::Down, 1)]); continue; }
                _ => continue,
            };
            out.axes.insert(code, (axis, lo, hi));
        }
        let mut applied_db = false;
        if let Some(row) = (!known_layout).then(|| db_row(bus, vendor, product, version)).flatten() {
            applied_db = true;
            let analog: Vec<_> = ranges.iter().filter(|a| !(16..=23).contains(&a.0) || a.2 - a.1 > 2).copied().collect();
            let mut mapped_keys = BTreeMap::new();
            let mut mapped_axes = BTreeMap::new();
            let mut mapped_hats: BTreeMap<u16, Vec<(Button, i32)>> = BTreeMap::new();
            let mut mapped_axis_buttons: BTreeMap<u16, (i32, i32, Vec<(Button, i32)>)> = BTreeMap::new();
            for field in row.split(',').skip(2) {
                let Some((logical, raw)) = field.split_once(':') else { continue };
                let Some(target) = target(logical) else { continue };
                match (raw.as_bytes().first(), target) {
                    (Some(b'b'), Target::Button(b)) => {
                        if let Some(key) = raw[1..].parse::<usize>().ok().and_then(|i| keys.get(i)) { mapped_keys.insert(*key, b); }
                    }
                    (Some(b'b'), Target::Axis(a)) => {
                        if let Some(key) = raw[1..].parse::<usize>().ok().and_then(|i| keys.get(i)) { mapped_keys.insert(*key, trigger_button(a)); }
                    }
                    (Some(b'a'), Target::Axis(a)) => {
                        if let Some(&(code, lo, hi)) = raw[1..].parse::<usize>().ok().and_then(|i| analog.get(i)) { mapped_axes.insert(code, (a, lo, hi)); }
                    }
                    (Some(sign @ (b'+' | b'-')), Target::Button(b)) if raw.as_bytes().get(1) == Some(&b'a') => {
                        if let Some(&(code, lo, hi)) = raw[2..].parse::<usize>().ok().and_then(|i| analog.get(i)) {
                            let dir = if *sign == b'-' { -1 } else { 1 };
                            mapped_axis_buttons.entry(code).or_insert_with(|| (lo, hi, Vec::new())).2.push((b, dir));
                        }
                    }
                    (Some(b'h'), Target::Button(b)) => {
                        if let Some((hat, bit)) = raw[1..].split_once('.') {
                            if let (Ok(hat), Ok(bit)) = (hat.parse::<u16>(), bit.parse::<u16>()) {
                                let (offset, sign) = match bit { 1 => (1, -1), 2 => (0, 1), 4 => (1, 1), 8 => (0, -1), _ => continue };
                                mapped_hats.entry(16 + hat * 2 + offset).or_default().push((b, sign));
                            }
                        }
                    }
                    _ => {}
                }
            }
            // Modern hid-nintendo on NSO SNES (057e:2017) may report Bluetooth version 0x0001 without BTN_C:
            // keep its semantic evdev button codes instead of applying the hid-generic 0x3f indices, while keeping
            // the record's hat bindings.
            let hid_nintendo_snes = vendor == 0x057e && product == 0x2017 && !keys.contains(&KeyCode::BTN_C.0);
            if !hid_nintendo_snes {
                // System keys are independent of a pad's SDL map. Unmapped gamepad buttons stay raw.
                // Older SN30 records omit `guide` although the kernel exposes BTN_MODE. Keep
                // recovery/menu keys; an explicit SDL binding for that code still wins below.
                out.keys.retain(|k, b| *k < 0x120 || matches!(b, Button::Mode | Button::Back)
                    // Some real pads (including InputPlumber's DS5 target) advertise
                    // both trigger keys and axes. Keep the digital aliases of mapped
                    // triggers; `button` holds them together until BOTH are released.
                    || matches!(b, Button::L2) && mapped_axes.values().any(|(a, _, _)| *a == Axis::L2)
                    || matches!(b, Button::R2) && mapped_axes.values().any(|(a, _, _)| *a == Axis::R2));
                out.keys.extend(mapped_keys);
            }
            // Device-specific RK3566 HOME bindings (such as right-stick click on RGB30 and Powkiddy handhelds)
            // must survive generic SDL records like InputPlumber's DualSense mapping rightstick to R3.
            let rk_home = super::linux::home_for(model);
            for &key in &keys {
                if let Some(b) = super::linux::rk3566_home_key(rk_home, KeyCode(key)) {
                    out.keys.insert(key, b);
                }
            }
            out.axes = mapped_axes;
            out.hats = mapped_hats;
            out.axis_buttons = mapped_axis_buttons;
        }
        // NSO NES controllers share 057e:2006 / 057e:2007 with Joy-Cons. Distinguish them by capabilities/name:
        // - hid-nintendo NES exposes 6 semantic keys + HAT0 without X/Y face keys and swaps A (right) onto BTN_SOUTH
        //   and B (left) onto BTN_EAST; restore physical Nintendo positions (B = South, A = East).
        // - hid-generic NES over Bluetooth uses the 0x3f sequential HID layout (BTN_C present), where Select is b8
        //   (BTN_TL2) and Start is b9 (BTN_TR2) instead of L2/R2.
        if !known_layout && vendor == 0x057e && matches!(product, 0x2006 | 0x2007) {
            let hid_nintendo_nes = !keys.contains(&KeyCode::BTN_C.0)
                && !keys.contains(&KeyCode::BTN_NORTH.0)
                && !keys.contains(&KeyCode::BTN_WEST.0)
                && has(Abs::ABS_HAT0X)
                && has(Abs::ABS_HAT0Y);
            if hid_nintendo_nes {
                for b in out.keys.values_mut() {
                    *b = match *b {
                        Button::South => Button::East,
                        Button::East => Button::South,
                        other => other,
                    };
                }
            } else if !applied_db && keys.contains(&KeyCode::BTN_C.0) && is_nes_controller_name(name) {
                out.keys.retain(|k, b| *k < 0x120 || matches!(b, Button::Mode | Button::Back));
                for (index, button) in [
                    (0usize, Button::South),
                    (1, Button::East),
                    (4, Button::L1),
                    (5, Button::R1),
                    (8, Button::Select),
                    (9, Button::Start),
                ] {
                    if let Some(&key) = keys.get(index) {
                        out.keys.insert(key, button);
                    }
                }
            }
        }
        // The 8BitDo M30 has no analog sticks: its D-pad reports HAT0, LeftX/LeftY, or RightX/RightY depending on
        // its mode. Turning stick axes into D-pad buttons keeps all modes working as a D-pad everywhere while
        // leaving L2/R2 triggers untouched.
        if !known_layout && is_m30(vendor, product, name) {
            let dpad_axes: Vec<(u16, Axis, i32, i32)> = out.axes.iter()
                .filter_map(|(&code, &(axis, lo, hi))| {
                    matches!(axis, Axis::LeftX | Axis::LeftY | Axis::RightX | Axis::RightY).then_some((code, axis, lo, hi))
                })
                .collect();
            for (code, axis, lo, hi) in dpad_axes {
                out.axes.remove(&code);
                let dirs = if matches!(axis, Axis::LeftX | Axis::RightX) {
                    vec![(Button::Left, -1), (Button::Right, 1)]
                } else {
                    vec![(Button::Up, -1), (Button::Down, 1)]
                };
                out.axis_buttons.insert(code, (lo, hi, dirs));
            }
        }
        out
    }

    fn button(&mut self, source: usize, kind: u16, code: u16, b: Button, down: bool, out: &mut Vec<PadEvent>) {
        let was = self.held.iter().any(|((_, _, button), down)| *button == b && *down);
        self.held.insert((kind, code, b), down);
        let now = self.held.iter().any(|((_, _, button), down)| *button == b && *down);
        if was != now { out.push(PadEvent::Button { source, button: b, pressed: now }); }
    }

    /// `event`, for an event read at `now` (the live reader). Stick and trigger values that waited in the kernel's
    /// queue (`STALE`) are history: only the newest of each axis goes on, at `flush`, once the queue is read empty.
    /// So a stick pushed and sprung back, or one bad report, while nothing read the device is nothing (it woke a
    /// dark Mini V2 on 2026-11-14 the moment a stopped pocket-ui went on); a stick still held then is still held.
    /// Buttons and the d-pad go on as they came: each press is one.
    pub fn event_read_at(&mut self, source: usize, event: InputEvent, now: std::time::SystemTime) -> Vec<PadEvent> {
        if let EventSummary::AbsoluteAxis(_, code, value) = event.destructure() {
            if self.axes.contains_key(&code.0) {
                if now.duration_since(event.timestamp()).is_ok_and(|age| age > STALE) {
                    self.backlog.insert(code.0, value);
                    return Vec::new();
                }
                // A value read in time is newer than what waited.
                self.backlog.remove(&code.0);
            }
        }
        self.event(source, event)
    }

    /// Whether late stick or trigger values wait for `flush`.
    pub fn has_backlog(&self) -> bool {
        !self.backlog.is_empty()
    }

    /// The newest late value of each stick and trigger (`event_read_at`), now that the queue is read empty.
    pub fn flush(&mut self, source: usize) -> Vec<PadEvent> {
        let backlog = std::mem::take(&mut self.backlog);
        backlog.into_iter().flat_map(|(code, value)| self.event(source, InputEvent::new(evdev::EventType::ABSOLUTE.0, code, value))).collect()
    }

    /// Reconciles decoder state with live kernel key and axis state after `SYN_DROPPED` (e.g. an evdev ring
    /// overflow while the process was stopped by `SIGSTOP`). Releases any button whose release was dropped and
    /// updates hats, triggers, and sticks to their current physical positions.
    pub fn resync_state(&mut self, source: usize, pressed_keys: &[u16], abs_values: &[(u16, i32)]) -> Vec<PadEvent> {
        self.backlog.clear();
        let mut out = Vec::new();
        let keys: Vec<(u16, Button)> = self.keys.iter().map(|(&c, &b)| (c, b)).collect();
        for (code, b) in keys {
            self.button(source, 1, code, b, pressed_keys.contains(&code), &mut out);
        }
        for &(code, value) in abs_values {
            out.extend(self.event(source, InputEvent::new(evdev::EventType::ABSOLUTE.0, code, value)));
        }
        out
    }

    /// Queries the live evdev device after `SYN_DROPPED` and reconciles all buttons, hats, triggers, and sticks.
    pub fn resync(&mut self, source: usize, dev: &Device) -> Vec<PadEvent> {
        let pressed: Vec<u16> = dev.get_key_state().map(|ks| ks.iter().map(|k| k.code()).collect()).unwrap_or_default();
        let abs_values: Vec<(u16, i32)> = match dev.get_abs_state() {
            Ok(abs) => self
                .axes
                .keys()
                .chain(self.hats.keys())
                .chain(self.axis_buttons.keys())
                .filter_map(|&code| abs.get(usize::from(code)).map(|info| (code, info.value)))
                .collect(),
            Err(_) => Vec::new(),
        };
        self.resync_state(source, &pressed, &abs_values)
    }

    /// The RK3566 Guide-echo filter on or off (`guide_echo`), for tests; live readers take it from the device.
    #[doc(hidden)]
    pub fn with_guide_echo(mut self, on: bool) -> Self {
        self.guide_echo = on;
        self
    }

    /// The RG Rotate d-pad rebound filter on or off (`dpad_rebound`), for tests; live readers take it from the device.
    #[doc(hidden)]
    pub fn with_dpad_rebound(mut self, on: bool) -> Self {
        self.dpad_rebound = on;
        self
    }

    /// `dpad_rebound`: whether this hat value is the opposite contact's rebound right after a press, to be dropped. The
    /// middle that ends the rebound goes on: it is the release (the hat no longer says whether the first side is still
    /// held, so holding it ends there, a tap stays one step).
    fn hat_rebound(&mut self, code: u16, value: i32, at: std::time::SystemTime) -> bool {
        if !self.dpad_rebound { return false; }
        let value = value.signum();
        match self.hat_press.get(&code).copied() {
            Some((pressed, since, _)) if pressed != 0 && value == -pressed
                // A clock stepped back (no time since the press to be had) is no rebound: the flip goes on.
                && at.duration_since(since).is_ok_and(|d| d <= DPAD_REBOUND) => {
                self.hat_press.insert(code, (pressed, since, true));
                true
            }
            _ => {
                self.hat_press.insert(code, (value, at, false));
                false
            }
        }
    }

    /// `guide_echo`: whether this key event is InputPlumber's Guide copy of SELECT (or its release), to be dropped.
    fn guide_copy(&mut self, code: KeyCode, value: i32, at: std::time::SystemTime) -> bool {
        if !self.guide_echo { return false; }
        match code {
            KeyCode::BTN_SELECT => { self.select_down_at = (value != 0).then_some(at); false }
            KeyCode::BTN_MODE if value != 0 => {
                let copy = self.select_down_at.is_some_and(|s| at.duration_since(s).map_or(true, |d| d <= GUIDE_ECHO));
                self.guide_dropped = copy;
                copy
            }
            KeyCode::BTN_MODE => std::mem::take(&mut self.guide_dropped),
            _ => false,
        }
    }

    pub fn event(&mut self, source: usize, event: InputEvent) -> Vec<PadEvent> {
        let mut out = Vec::new();
        match event.destructure() {
            EventSummary::Key(_, code, value) if value != 2 && self.guide_copy(code, value, event.timestamp()) => {}
            EventSummary::Key(_, code, value) if value != 2 => {
                if let Some(&b) = self.keys.get(&code.0) {
                    self.button(source, 1, code.0, b, value != 0, &mut out);
                } else {
                    out.push(PadEvent::Raw {
                        source,
                        text: format!("{}: {code:?} {value}", self.name),
                        key: Some(super::RawKey {
                            bus: self.id.0,
                            vendor: self.id.1,
                            product: self.id.2,
                            version: self.id.3,
                            code: code.0,
                            index: self.key_indices.get(&code.0).copied(),
                            value,
                        }),
                    });
                }
            }
            EventSummary::AbsoluteAxis(_, code, value) => {
                if let Some(&(axis, lo, hi)) = self.axes.get(&code.0) {
                    let value = if hi > lo { ((value as f64 - lo as f64) / (hi as f64 - lo as f64)).clamp(0.0, 1.0) as f32 } else { 0.0 };
                    let trigger = matches!(axis, Axis::L2 | Axis::R2);
                    out.push(PadEvent::Axis { source, axis, value: if trigger { value } else { value * 2.0 - 1.0 } });
                    if trigger {
                        let b = trigger_button(axis);
                        let was = self.held.get(&(3, code.0, b)).copied().unwrap_or(false);
                        self.button(source, 3, code.0, b, value >= if was { RELEASE } else { PRESS }, &mut out);
                    }
                } else if let Some(bindings) = self.hats.get(&code.0).cloned() {
                    if self.hat_rebound(code.0, value, event.timestamp()) { return out; }
                    for (b, sign) in bindings { self.button(source, 3, code.0, b, value.signum() == sign, &mut out); }
                } else if let Some((lo, hi, bindings)) = self.axis_buttons.get(&code.0).cloned() {
                    let norm = if hi > lo { (((value as f64 - lo as f64) / (hi as f64 - lo as f64)).clamp(0.0, 1.0) * 2.0 - 1.0) as f32 } else { 0.0 };
                    for (b, sign) in bindings {
                        let mag = norm * sign as f32;
                        let was = self.held.get(&(3, code.0, b)).copied().unwrap_or(false);
                        self.button(source, 3, code.0, b, mag >= if was { RELEASE } else { PRESS }, &mut out);
                    }
                }
            }
            EventSummary::Switch(..) => { if let Some(e) = super::linux::switch(source, &event) { out.push(e); } }
            _ => {}
        }
        out
    }
}

fn trigger_button(a: Axis) -> Button { if a == Axis::L2 { Button::L2 } else { Button::R2 } }

/// Looks up an SDL_GameControllerDB row: exact 32-char GUID first, then a safe same-bus, same-VID/PID,
/// same-driver-class (`version & 0x8000`) fallback only when all matching revisions agree on the same bindings.
fn db_row(bus: u16, vendor: u16, product: u16, version: u16) -> Option<&'static str> {
    let le = |n: u16| format!("{:02x}{:02x}0000", n & 255, n >> 8);
    let prefix = format!("{}{}{}", le(bus), le(vendor), le(product));
    let guid = format!("{prefix}{}", le(version));
    if let Some(exact) = DB.lines().find(|s| s.starts_with(&format!("{guid},"))) {
        return Some(exact);
    }
    let driver_class = version & 0x8000;
    let mut candidates = DB.lines().filter(|s| {
        if !s.starts_with(&prefix) || s.len() < 33 || s.as_bytes()[32] != b',' {
            return false;
        }
        let ver_hex = &s[24..28];
        if &s[28..32] != "0000" {
            return false;
        }
        let Ok(lo) = u16::from_str_radix(&ver_hex[0..2], 16) else { return false };
        let Ok(hi) = u16::from_str_radix(&ver_hex[2..4], 16) else { return false };
        let row_ver = (hi << 8) | lo;
        (row_ver & 0x8000) == driver_class
    });
    let first = candidates.next()?;
    fn row_bindings(row: &str) -> Option<&str> {
        row.split_once(',').and_then(|(_, r)| r.split_once(',')).map(|(_, b)| b)
    }
    let first_bindings = row_bindings(first)?;
    if candidates.all(|row| row_bindings(row) == Some(first_bindings)) {
        Some(first)
    } else {
        None
    }
}

/// Whether a Nintendo 057e:2006/2007 device name identifies an NSO NES/Famicom controller (never SNES or Joy-Con).
fn is_nes_controller_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("famicom")
        || lower.split(|c: char| !c.is_ascii_alphanumeric()).any(|word| word == "nes")
}

/// Whether this device is an 8BitDo M30 (a stickless 6-button D-pad controller whose D-pad can emit LeftX/LeftY).
fn is_m30(vendor: u16, product: u16, name: &str) -> bool {
    (vendor == 0x2dc8 && matches!(product, 0x0651 | 0x5006 | 0x5101 | 0x200a | 0x0600 | 0x0601 | 0x3011 | 0x9015))
        || name.to_ascii_lowercase().contains("m30")
}

fn target(name: &str) -> Option<Target> {
    Some(match name {
        "a" => Target::Button(Button::South), "b" => Target::Button(Button::East),
        "x" => Target::Button(Button::West), "y" => Target::Button(Button::North),
        "back" => Target::Button(Button::Select), "start" => Target::Button(Button::Start), "guide" => Target::Button(Button::Mode),
        "leftshoulder" => Target::Button(Button::L1), "rightshoulder" => Target::Button(Button::R1),
        "leftstick" => Target::Button(Button::L3), "rightstick" => Target::Button(Button::R3),
        "dpup" => Target::Button(Button::Up), "dpdown" => Target::Button(Button::Down),
        "dpleft" => Target::Button(Button::Left), "dpright" => Target::Button(Button::Right),
        "leftx" => Target::Axis(Axis::LeftX), "lefty" => Target::Axis(Axis::LeftY),
        "rightx" => Target::Axis(Axis::RightX), "righty" => Target::Axis(Axis::RightY),
        "lefttrigger" => Target::Axis(Axis::L2), "righttrigger" => Target::Axis(Axis::R2),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pad::{Controller, Held, Mux};
    use crate::players::Inputs;
    use evdev::{uinput::VirtualDevice, AbsInfo, AttributeSet, BusType, InputId, UinputAbsSetup};
    use std::sync::mpsc;
    use std::time::Duration;

    struct Case { name: &'static str, vendor: u16, product: u16, version: u16, keys: Vec<u16>, axes: Vec<(u16, i32, i32)>, l2: (u16, u16), r2: (u16, u16) }
    fn cases() -> Vec<Case> {
        let standard = || vec![304,305,307,308,310,311,312,313,314,315,316,317,318,544,545,546,547];
        let generic = || (304..=318).collect();
        let switch = || vec![304,305,307,308,309,310,311,312,313,314,315,316,317,318];
        let switch_axes = || vec![(0,-32767,32767),(1,-32767,32767),(3,-32767,32767),(4,-32767,32767),(16,-1,1),(17,-1,1)];
        let xy = || vec![(0,-32768,32767),(1,-32768,32767),(2,0,255),(3,-32768,32767),(4,-32768,32767),(5,0,255),(16,-1,1),(17,-1,1)];
        let direct = || vec![(0,0,255),(1,0,255),(2,0,255),(5,0,255),(16,-1,1),(17,-1,1)];
        let brake = || vec![(0,0,65535),(1,0,65535),(2,0,65535),(5,0,65535),(9,0,1023),(10,0,1023),(16,-1,1),(17,-1,1)];
        vec![
            Case { name:"SN30 Pro X-input", vendor:0x045e,product:0x028e,version:0x0114,keys:standard(),axes:xy(),l2:(3,2),r2:(3,5) },
            Case { name:"SN30 Pro D-input", vendor:0x2dc8,product:0x6101,version:0x0100,keys:generic(),axes:direct(),l2:(1,312),r2:(1,313) },
            Case { name:"SN30 Pro Switch", vendor:0x057e,product:0x2009,version:0x8001,keys:switch(),axes:switch_axes(),l2:(1,312),r2:(1,313) },
            Case { name:"SN30 Pro macOS", vendor:0x054c,product:0x05c4,version:0x8100,keys:standard(),axes:xy(),l2:(3,2),r2:(3,5) },
            Case { name:"Pro 2 X-input", vendor:0x045e,product:0x02e0,version:0x0903,keys:standard(),axes:xy(),l2:(3,2),r2:(3,5) },
            Case { name:"Pro 2 D-input", vendor:0x2dc8,product:0x6006,version:0x0100,keys:generic(),axes:brake(),l2:(3,10),r2:(3,9) },
            Case { name:"Pro 2 Switch", vendor:0x057e,product:0x2009,version:0x8001,keys:switch(),axes:switch_axes(),l2:(1,312),r2:(1,313) },
            Case { name:"Pro 2 macOS", vendor:0x054c,product:0x05c4,version:0x8100,keys:standard(),axes:xy(),l2:(3,2),r2:(3,5) },
            Case { name:"Xbox Series BLE", vendor:0x045e,product:0x0b13,version:0x0509,keys:generic(),axes:brake(),l2:(3,10),r2:(3,9) },
            Case { name:"DualSense hid-playstation", vendor:0x054c,product:0x0ce6,version:0x8100,keys:standard().into_iter().filter(|k| ![544,545,546,547].contains(k)).collect(),axes:xy(),l2:(3,2),r2:(3,5) },
            Case { name:"Switch Pro hid-nintendo", vendor:0x057e,product:0x2009,version:0x8001,keys:switch(),axes:switch_axes(),l2:(1,312),r2:(1,313) },
        ]
    }
    fn decoder(c: &Case) -> Decoder { Decoder::with_caps(5,c.vendor,c.product,c.version,c.name,c.keys.clone(),c.axes.clone()) }
    fn value(c: &Case, control: (u16,u16), down: bool) -> i32 {
        if control.0 == 1 { return i32::from(down); }
        let a = c.axes.iter().find(|a| a.0 == control.1).unwrap(); if down { a.2 } else { a.1 }
    }

    #[test]
    #[cfg(feature = "brick")]
    fn the_real_brick_pad_saves_and_loads_with_f_keys_despite_its_xbox_id() {
        use crate::hotkeys::{Action, Enabled, Hotkeys};
        // The verified plain Brick borrows the Xbox 360 ID and advertises dummy stick axes too.
        // Physical F keys still use thumb codes; identity, not these capabilities, establishes that.
        let mut decoder = Decoder::with_caps_profile((3, 0x045e, 0x028e, 0x0114), "TRIMUI Player1",
            vec![59,60,304,305,307,308,310,311,314,315,316,317,318],
            vec![(0,-32767,32767),(1,-32767,32767),(2,0,255),(3,-32767,32767),(4,-32767,32767),(5,0,255),(16,-1,1),(17,-1,1)], true);
        let input = Inputs::new(vec![], None);
        input.feed(PadEvent::Connected { source: 3, controller: Controller::builtin() }, |_| {});
        input.arrange();
        let mut hotkeys = Hotkeys::new(Enabled::default());
        let dir = crate::testutil::TestDir::new("brick-real-fkeys");
        std::fs::write(dir.join("brick-keys.json"), r#"{"f1":"save","f2":"load"}"#).unwrap();
        let keys = crate::brick_hw::FKeys::load(&dir);
        hotkeys.set_f_keys([crate::hotkeys::action_of(keys.f1), crate::hotkeys::action_of(keys.f2)]);
        for (code, action) in [(317, Action::Save), (318, Action::Load)] {
            for down in [1, 2, 0] {
                for e in decoder.event(3, InputEvent::new(1, code, down)) {
                    input.feed(e, |merged| hotkeys.feed(merged));
                }
            }
            assert_eq!(hotkeys.take(), vec![action], "one physical F-key press must complete its configured action");
        }
        for (kind, code, button, value) in [(1,308,Button::North,1),(1,307,Button::West,1),
            (3,2,Button::L2,255),(3,5,Button::R2,255)] {
            assert!(decoder.event(3, InputEvent::new(kind,code,value)).iter().any(|e|
                matches!(e, PadEvent::Button { button: b, pressed: true, .. } if *b == button)), "{button:?} must retain its real Brick position");
        }
    }
    /// Every key the film's desk listens to is on the TrimUI Brick's own pad: A and B, X for its menu, the shoulders,
    /// SELECT for the dark screen and the d-pad.
    #[test]
    #[cfg(feature = "brick")]
    fn the_brick_pad_reaches_every_key_of_the_film_desk() {
        let mut decoder = Decoder::with_caps_profile((3, 0x045e, 0x028e, 0x0114), "TRIMUI Player1",
            vec![59,60,304,305,307,308,310,311,314,315,316,317,318],
            vec![(0,-32767,32767),(1,-32767,32767),(2,0,255),(3,-32767,32767),(4,-32767,32767),(5,0,255),(16,-1,1),(17,-1,1)], true);
        for (kind, code, value, button) in [
            (1,305,1,Button::East), (1,304,1,Button::South), (1,308,1,Button::North), (1,314,1,Button::Select),
            (1,310,1,Button::L1), (1,311,1,Button::R1), (3,2,255,Button::L2), (3,5,255,Button::R2),
            (3,16,-1,Button::Left), (3,16,1,Button::Right), (3,17,-1,Button::Up), (3,17,1,Button::Down),
        ] {
            let got = decoder.event(3, InputEvent::new(kind, code, value));
            assert!(got.iter().any(|e| matches!(e, PadEvent::Button { button: b, pressed: true, .. } if *b == button)), "{button:?}: {got:?}");
            decoder.event(3, InputEvent::new(kind, code, 0));
        }
    }
    /// PaperPlaneOS names an H700's built-in pad `H700 Gamepad` or `gpio-keys-gamepad`: every key of the film's desk is
    /// on either.
    #[test]
    #[cfg(feature = "brick")]
    fn the_paperplane_pads_reach_every_key_of_the_film_desk() {
        crate::paperplane::check_hosts(|h| if h == "paperplane" {
            for name in ["H700 Gamepad", "gpio-keys-gamepad"] {
                let mut decoder = Decoder::with_caps_profile((0x19, 0x484b, 0x14df, 0x0100), name,
                    (304..=318).filter(|k| ![306, 309].contains(k)).collect(), vec![(16,-1,1),(17,-1,1)], false);
                let keys = [304, 305, 307, 308, 310, 311, 312, 313, 314].map(|code| (1, code, 1));
                let mut got = Vec::new();
                for (kind, code, value) in keys.into_iter().chain([(3,16,-1), (3,16,1), (3,17,-1), (3,17,1)]) {
                    got.extend(decoder.event(3, InputEvent::new(kind, code, value)).into_iter()
                        .filter_map(|e| match e { PadEvent::Button { button, pressed: true, .. } => Some(button), _ => None }));
                    decoder.event(3, InputEvent::new(kind, code, 0));
                }
                for button in [Button::East, Button::South, Button::North, Button::Select, Button::L1, Button::R1, Button::L2, Button::R2,
                    Button::Left, Button::Right, Button::Up, Button::Down] {
                    assert!(got.contains(&button), "{name}: no {button:?} in {got:?}");
                }
            }
        });
    }
    #[test]
    #[cfg(feature = "brick")]
    fn brickpro_stick_click_never_quick_saves_or_loads_even_with_legacy_board_detection() {
        use crate::hotkeys::{Action, Enabled, Hotkeys};
        // This test also runs with POCKETUI_DEVICE=brick: without verified plain-Brick identity the guess must fail safe.
        let mut decoder = Decoder::with_caps(3, 0x045e, 0x028e, 0x0114, "TRIMUI Player1",
            vec![59,60,304,305,307,308,310,311,314,315,316,317,318],
            vec![(0,-32768,32767),(1,-32768,32767),(2,0,255),(3,-32768,32767),(4,-32768,32767),(5,0,255),(16,-1,1),(17,-1,1)]);
        let input = Inputs::new(vec![], None);
        input.feed(PadEvent::Connected { source: 3, controller: Controller::builtin() }, |_| {});
        input.arrange();
        let mut hotkeys = Hotkeys::new(Enabled::default());
        hotkeys.set_f_keys([Some(Action::Save), Some(Action::Load)]);
        for (code, want) in [(317,Button::L3),(318,Button::R3)] {
            let mut seen = false;
            for down in [1,2,0] {
                for e in decoder.event(3, InputEvent::new(1, code, down)) {
                    seen |= matches!(e, PadEvent::Button { button, pressed: true, .. } if button == want);
                    input.feed(e, |merged| hotkeys.feed(merged));
                }
            }
            let actions = hotkeys.take();
            assert!(actions.is_empty(), "stick click {code} issued {actions:?}");
            assert!(seen, "stick click {code} must reach the game as {want:?}");
        }
        for (code, want) in [(59,Action::Save),(60,Action::Load)] {
            for down in [1,0] { for e in decoder.event(3, InputEvent::new(1,code,down)) { input.feed(e, |e| hotkeys.feed(e)); } }
            assert_eq!(hotkeys.take(), vec![want], "the separate F key must still work");
        }
        for (index, (code, want)) in [(0,Axis::LeftX),(1,Axis::LeftY),(3,Axis::RightX),(4,Axis::RightY)].into_iter().enumerate() {
            let events = decoder.event(3, InputEvent::new(3,code,-32768));
            assert!(events.iter().any(|e|
                matches!(e, PadEvent::Axis { axis, value, .. } if *axis == want && *value == -1.0)), "{want:?} stays analog");
            for event in events { input.feed(event, |_| {}); }
            assert_eq!(input.sticks(0).analog(true)[index], -32767, "{want:?} reaches the core's analog inputs");
            for event in decoder.event(3, InputEvent::new(3,code,0)) { input.feed(event, |_| {}); }
            assert_eq!(input.sticks(0).analog(true)[index], 0, "{want:?} centers");
        }
    }

    #[test]
    fn every_mode_has_both_triggers_in_the_menu_and_in_a_game() {
        for c in cases() {
            let mut d = decoder(&c); let mut mux = Mux::default(); let input = Inputs::new(vec![],None);
            let controller = Controller { key:"bt:test-a".into(),name:c.name.into(),gamepad:true,node:String::new() };
            let connected = PadEvent::Connected { source:7,controller };
            mux.feed(connected.clone()); input.feed(connected, |_|{}); input.arrange();
            for (control,b,retro) in [(c.l2,Button::L2,12),(c.r2,Button::R2,13)] {
                for down in [true,false] {
                    for ev in d.event(7,InputEvent::new(control.0,control.1,value(&c,control,down))) { mux.feed(ev.clone()); input.feed(ev, |_|{}); }
                    assert_eq!(mux.is_pressed(b),down,"{} {b:?} menu",c.name);
                    assert_eq!(input.buttons(0) & (1<<retro) != 0,down,"{} {b:?} game",c.name);
                }
            }
        }
    }

    #[test]
    fn face_buttons_and_dpad_keep_their_positions_in_each_mode() {
        for c in cases() {
            let mut d = decoder(&c);
            let face = if c.vendor == 0x2dc8 { [305,304,307,308] } else if c.vendor == 0x045e { [304,305,308,307] } else { [304,305,307,308] };
            for (key, button) in face.into_iter().zip([Button::South,Button::East,Button::North,Button::West]) {
                assert!(d.event(3,InputEvent::new(1,key,1)).iter().any(|e|matches!(e,PadEvent::Button{button:b,pressed:true,..} if *b==button)), "{} {button:?}",c.name);
                d.event(3,InputEvent::new(1,key,0));
            }
            assert!(d.event(3,InputEvent::new(3,16,-1)).iter().any(|e|matches!(e,PadEvent::Button{button:Button::Left,pressed:true,..})), "{} hat",c.name);
            assert!(d.event(3,InputEvent::new(3,16,1)).iter().any(|e|matches!(e,PadEvent::Button{button:Button::Left,pressed:false,..})), "{} hat releases before opposite direction",c.name);
        }
    }

    #[test]
    fn trigger_jitter_and_duplicate_axis_button_reports_do_not_repeat_or_release_early() {
        let c = &cases()[0]; let mut d = decoder(c); let mut edges = Vec::new();
        for value in [0,140,130,141,120,103,102,0] {
            edges.extend(d.event(1,InputEvent::new(3,2,value)).into_iter().filter_map(|e| if let PadEvent::Button {button:Button::L2,pressed,..}=e {Some(pressed)} else {None}));
        }
        assert_eq!(edges,[true,false]);
        let mut d = Decoder::with_caps(5,0,0,1,"Dual reports",c.keys.clone(),c.axes.clone());
        let mut held = Held::default();
        for e in d.event(1,InputEvent::new(3,2,255)) { held.observe(&e); }
        assert!(d.event(1,InputEvent::new(1,312,1)).is_empty());
        assert!(d.event(1,InputEvent::new(1,312,0)).is_empty(),"the axis still holds L2");
        assert!(held.release(1).iter().any(|e| matches!(e,PadEvent::Button{button:Button::L2,pressed:false,..})),"disconnect releases L2");
    }

    #[test]
    fn dinput_right_stick_does_not_press_triggers_and_brake_is_left_gas_is_right() {
        let c = &cases()[5]; let mut d = decoder(c);
        let e = d.event(1,InputEvent::new(3,2,65535));
        assert!(matches!(e.as_slice(),[PadEvent::Axis{axis:Axis::RightX,..}]));
        assert!(d.event(1,InputEvent::new(3,10,1023)).iter().any(|e| matches!(e,PadEvent::Button{button:Button::L2,pressed:true,..})));
        assert!(d.event(1,InputEvent::new(3,9,1023)).iter().any(|e| matches!(e,PadEvent::Button{button:Button::R2,pressed:true,..})));
    }

    #[test]
    fn an_sn30_record_without_guide_keeps_the_kernel_home_button() {
        let c = &cases()[1];
        let mut d = Decoder::with_caps(5,0x2dc8,0x2862,0x0100,c.name,c.keys.clone(),c.axes.clone());
        let events = d.event(4,InputEvent::new(1,KeyCode::BTN_MODE.0,1));
        assert!(events.iter().any(|e| matches!(e,PadEvent::Button{button:Button::Mode,pressed:true,..})), "HOME still opens the pause menu: {events:?}");
    }

    struct TestNode { path: std::path::PathBuf, created: bool }
    impl TestNode {
        fn new(dev: &mut VirtualDevice) -> Self {
            let path = dev.enumerate_dev_nodes_blocking().unwrap().next().unwrap().unwrap();
            let created = !path.exists();
            if created {
                use std::os::unix::ffi::OsStrExt;
                let sys = dev.get_syspath().unwrap().join(path.file_name().unwrap()).join("dev");
                let ids = std::fs::read_to_string(sys).unwrap();
                let (major, minor) = ids.trim().split_once(':').unwrap();
                let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
                assert_eq!(unsafe { libc::mknod(name.as_ptr(), libc::S_IFCHR | 0o600, libc::makedev(major.parse().unwrap(), minor.parse().unwrap())) }, 0);
            }
            Self { path, created }
        }
    }
    impl Drop for TestNode { fn drop(&mut self) { if self.created { let _ = std::fs::remove_file(&self.path); } } }

    #[test]
    #[ignore = "requires /dev/uinput and permission to read its event nodes; run explicitly as root"]
    fn uinput_modes_two_pads_and_hotplug_use_the_real_reader() {
        for c in cases() {
            let mut keys = AttributeSet::<KeyCode>::new(); for k in &c.keys { keys.insert(KeyCode(*k)); }
            let mut builder = VirtualDevice::builder().unwrap().name(c.name).input_id(InputId::new(BusType::BUS_BLUETOOTH,c.vendor,c.product,c.version)).with_keys(&keys).unwrap();
            for &(code,lo,hi) in &c.axes { builder = builder.with_absolute_axis(&UinputAbsSetup::new(Abs(code),AbsInfo::new(if lo<0{0}else{lo},lo,hi,0,0,0))).unwrap(); }
            let mut virtual_pad = builder.build().unwrap();
            let node = TestNode::new(&mut virtual_pad);
            let dev = Device::open(&node.path).unwrap(); assert!(super::super::linux::is_wanted(&dev));
            let (tx,rx) = mpsc::channel();
            let reader = std::thread::spawn(move || super::super::linux::pump(17,dev,|e|tx.send(e).is_ok()));
            virtual_pad.emit(&[InputEvent::new(c.l2.0,c.l2.1,value(&c,c.l2,true)),InputEvent::new(c.r2.0,c.r2.1,value(&c,c.r2,true))]).unwrap();
            let mut seen = 0;
            while seen != 3 {
                match rx.recv_timeout(Duration::from_secs(3)).unwrap_or_else(|_|panic!("{} missing trigger {seen}",c.name)) {
                    PadEvent::Button{button:Button::L2,pressed:true,..} => seen|=1,
                    PadEvent::Button{button:Button::R2,pressed:true,..} => seen|=2,
                    _=>{}
                }
            }
            // A second independent controller is live while the first disconnects holding both triggers.
            let mut second = super::super::bridge::device(3).unwrap();
            let node2 = TestNode::new(&mut second);
            let mut dev2 = Device::open(&node2.path).unwrap();
            second.emit(&super::super::bridge::events(Button::South.bit(),[0.0;6])).unwrap();
            drop(virtual_pad);
            let mut released = 0;
            loop {
                match rx.recv_timeout(Duration::from_secs(3)).unwrap() {
                    PadEvent::Button{button:Button::L2,pressed:false,..}=>released|=1,
                    PadEvent::Button{button:Button::R2,pressed:false,..}=>released|=2,
                    PadEvent::Disconnected{source:17}=>break,
                    _=>{}
                }
            }
            assert_eq!(released,3,"{} disconnect",c.name);
            reader.join().unwrap();
            assert!(dev2.fetch_events().unwrap().any(|e|e.event_type().0==1 && e.code()==KeyCode::BTN_SOUTH.0 && e.value()==1));
        }
    }
}

#[cfg(test)]
mod noise_tests {
    use super::*;
    use crate::pad::{counts_as_input, Controller, PadState};
    use std::time::{Duration, SystemTime};

    const ABS: u16 = 3;
    const KEY: u16 = 1;

    /// The Mini V2's built-in pad as InputPlumber shows it (`/proc/bus/input/devices`, 2026-11-14): a virtual DualSense,
    /// sticks and triggers 0-255, the d-pad a hat.
    fn mini_v2() -> Decoder {
        let keys = vec![304, 305, 307, 308, 310, 311, 312, 313, 314, 315, 316, 317, 318];
        let axes = vec![(0, 0, 255), (1, 0, 255), (2, 0, 255), (3, 0, 255), (4, 0, 255), (5, 0, 255), (16, -1, 1), (17, -1, 1)];
        Decoder::with_caps(3, 0x054c, 0x0ce6, 0x8111, "Sony Interactive Entertainment DualSense Wireless Controller", keys, axes)
    }

    /// Reads `events` the way the live reader does when they all come out of the queue `late` after they happened,
    /// then the queue is empty.
    fn read(dec: &mut Decoder, events: &[(u16, u16, i32)], late: Duration) -> Vec<PadEvent> {
        let at = SystemTime::now() + late;
        let mut out: Vec<PadEvent> = events.iter().flat_map(|&(k, c, v)| dec.event_read_at(5, InputEvent::new_now(k, c, v), at)).collect();
        if dec.has_backlog() {
            out.extend(dec.flush(5));
        }
        out
    }

    fn any_input(events: &[PadEvent]) -> bool {
        events.iter().any(counts_as_input)
    }

    /// 2026-11-14 ~22:17: a Mini V2 lay dark ("light" sleep) while a test harness held its pocket-ui stopped.
    /// The left stick went out and back meanwhile; when pocket-ui went on, it read the queue and "sleep: awake (a
    /// stick)" turned the screen on. What waited in the queue is history: a stick that is back at rest by now is
    /// nothing, never a wake.
    #[test]
    fn a_stick_pushed_and_back_while_nothing_read_is_nothing_when_read_late() {
        let mut dec = mini_v2();
        let stream = [(ABS, 0, 142), (ABS, 0, 240), (ABS, 0, 255), (ABS, 1, 30), (ABS, 0, 180), (ABS, 1, 128), (ABS, 0, 142)];
        let out = read(&mut dec, &stream, Duration::from_secs(240));
        assert!(!any_input(&out), "late stick history woke the screen: {out:?}");
        assert!(!dec.has_backlog());
    }

    /// One bad report while nothing read (a value far out and straight back) is the same: nothing.
    #[test]
    fn one_wild_report_in_the_queue_is_nothing_when_read_late() {
        let mut dec = mini_v2();
        let out = read(&mut dec, &[(ABS, 3, 0), (ABS, 3, 132)], Duration::from_secs(5));
        assert!(!any_input(&out), "{out:?}");
    }

    /// A stick still held when the queue is read is still held, and a trigger still pulled still pulled: the newest
    /// value of each goes on, once.
    #[test]
    fn a_stick_still_held_after_a_late_read_is_still_held() {
        let mut dec = mini_v2();
        let out = read(&mut dec, &[(ABS, 0, 200), (ABS, 0, 255), (ABS, 5, 255)], Duration::from_secs(30));
        let axes: Vec<_> = out.iter().filter_map(|e| match *e { PadEvent::Axis { axis, value, .. } => Some((axis, value)), _ => None }).collect();
        assert_eq!(axes, vec![(Axis::LeftX, 1.0), (Axis::R2, 1.0)], "{out:?}");
        assert!(out.iter().any(|e| matches!(e, PadEvent::Button { source: 5, button: Button::R2, pressed: true })));
    }

    /// Buttons and the d-pad are not history: each press that waited in the queue goes on, down and up.
    #[test]
    fn late_buttons_and_dpad_presses_all_go_on() {
        let mut dec = mini_v2();
        let out = read(&mut dec, &[(KEY, 304, 1), (KEY, 304, 0), (ABS, 17, 1), (ABS, 17, 0)], Duration::from_secs(30));
        let presses: Vec<_> = out.iter().filter_map(|e| match *e { PadEvent::Button { source: 5, button, pressed } => Some((button, pressed)), _ => None }).collect();
        assert_eq!(presses, vec![(Button::South, true), (Button::South, false), (Button::Down, true), (Button::Down, false)], "{out:?}");
        assert_eq!(presses.len(), out.len(), "{out:?}");
    }

    /// Stock H700 kernel (`ANBERNIC-keys`): its left stick reports ABS_Z/ABS_RX around 0 (±4096) and its right stick
    /// ABS_RY/ABS_RZ. Pushed right it is the left stick and never L2; pushed up it is LeftY and never the right stick.
    /// The unused ABS_X/ABS_Y and a driver that leaves the stick range empty both rest centred instead of pulling to a
    /// corner. On the one-stick RG40XX V the phantom ABS_RY/ABS_RZ axes are dropped; two-stick models keep them.
    #[test]
    #[cfg(feature = "brick")]
    fn anbernic_keys_left_stick_is_a_stick_not_a_trigger() {
        let keys: Vec<u16> = (304..=316).chain([114, 115, 354]).collect();
        let full = vec![(2, -4096, 4096), (3, -4096, 4096), (4, -4096, 4096), (5, -4096, 4096), (16, -1, 1), (17, -1, 1)];
        let empty = vec![(0, 0, 0), (1, 0, 0), (2, 0, 0), (3, 0, 0), (4, 0, 0), (5, 0, 0), (16, -1, 1), (17, -1, 1)];
        for (device, right) in [("rg40xx-v", false), ("rg40xxv", false), ("rg40xx-h", true), ("rg35xx-h", true)] {
            for ranges in [&full, &empty] {
                let model = crate::device::from_override(device).model;
                let mut dec = Decoder::with_caps_for_device((0x19, 0x0001, 0x0001, 0x0100), "ANBERNIC-keys", keys.clone(), ranges.clone(), false, model);
                let out = read(&mut dec, &[(ABS, 2, 4096), (ABS, 3, -4096), (ABS, 2, 0), (ABS, 3, 0), (ABS, 0, 0), (ABS, 1, 0), (ABS, 4, 4096), (ABS, 5, 4096)], Duration::ZERO);
                let axes: Vec<_> = out.iter().filter_map(|e| match *e { PadEvent::Axis { axis, value, .. } => Some((axis, value)), _ => None }).collect();
                let mut expected = vec![(Axis::LeftX, 1.0), (Axis::LeftY, -1.0), (Axis::LeftX, 0.0), (Axis::LeftY, 0.0)];
                if right { expected.extend([(Axis::RightX, 1.0), (Axis::RightY, 1.0)]); }
                assert_eq!(axes, expected, "{device} {ranges:?}: {out:?}");
                assert!(!out.iter().any(|e| matches!(e, PadEvent::Button { .. })), "a stick never presses L2/R2 or the d-pad ({device}): {out:?}");
            }
        }
    }

    /// The RG40XX V has one stick, but its built-in pad (`H700 Gamepad`) reports four axes, and the two without a stick
    /// can read anything. They never reach the menus or a game. The models with two sticks keep both, and so does a
    /// controller plugged into the RG40XX V.
    #[test]
    fn only_the_built_in_pad_of_a_one_stick_h700_has_no_right_stick() {
        const XBOX: (u16, u16, u16, u16) = (3, 0x045e, 0x028e, 0x0114);
        const BUILT_IN: (u16, u16, u16, u16) = (0x19, 0x484b, 0x14df, 0x0100);
        let keys: Vec<u16> = (304..=318).filter(|k| ![306, 309].contains(k)).collect();
        for (device, id, name, right) in [
            ("rg40xx-v", BUILT_IN, "H700 Gamepad", false),
            ("rg40xxv", BUILT_IN, "H700 Gamepad", false),
            ("rg40xx-h", BUILT_IN, "H700 Gamepad", true),
            ("rg35xx-h", BUILT_IN, "H700 Gamepad", true),
            ("rg34xx-sp", BUILT_IN, "H700 Gamepad", true),
            ("rgcubexx", BUILT_IN, "H700 Gamepad", true),
            ("rg40xx-v", XBOX, "Microsoft X-Box 360 pad", true),
        ] {
            let mut ranges = vec![(0, -1800, 1800), (1, -1800, 1800), (3, -1800, 1800), (4, -1800, 1800), (16, -1, 1), (17, -1, 1)];
            if id == XBOX { ranges.extend([(2, 0, 255), (5, 0, 255)]); }
            let mut dec = Decoder::with_caps_for_device(id, name, keys.clone(), ranges, false, crate::device::from_override(device).model);
            let out = read(&mut dec, &[(ABS, 0, 1800), (ABS, 1, -1800), (ABS, 3, 1800), (ABS, 4, -1800), (KEY, 304, 1)], Duration::ZERO);
            let axes: Vec<_> = out.iter().filter_map(|e| match *e { PadEvent::Axis { axis, value, .. } => Some((axis, value)), _ => None }).collect();
            let mut expected = vec![(Axis::LeftX, 1.0), (Axis::LeftY, -1.0)];
            if right { expected.extend([(Axis::RightX, 1.0), (Axis::RightY, -1.0)]); }
            assert_eq!(axes, expected, "{name} on {device}: {out:?}");
            assert!(out.iter().any(|e| matches!(e, PadEvent::Button { button: Button::South, pressed: true, .. })), "{name} on {device}: {out:?}");
        }
    }

    /// Read in time, every stick value goes on as it came (menus scroll with it, games get it).
    #[test]
    fn stick_values_read_in_time_go_on_as_they_came() {
        let mut dec = mini_v2();
        let out = read(&mut dec, &[(ABS, 0, 200), (ABS, 0, 255), (ABS, 0, 128)], Duration::ZERO);
        assert_eq!(out.len(), 3, "{out:?}");
        assert!(any_input(&out), "a real push counts");
    }

    /// A value read in time after late ones is newer: the late ones of that axis are dropped, not sent after it.
    #[test]
    fn a_value_read_in_time_replaces_what_waited() {
        let mut dec = mini_v2();
        let at = SystemTime::now();
        assert!(dec.event_read_at(5, InputEvent::new_now(ABS, 0, 255), at + Duration::from_secs(9)).is_empty());
        let fresh = dec.event_read_at(5, InputEvent::new_now(ABS, 0, 128), at);
        assert_eq!(fresh.len(), 1);
        assert!(!dec.has_backlog(), "the late 255 must not come after the newer 128");
    }

    /// A lying pad never counts as somebody using it: ten minutes of 100 Hz jitter around the Mini V2's resting
    /// offsets (left X rests at 142 = +0.11, the others near 128) and of a trigger at rest, read in time, through the
    /// menu's pad: nothing counts as input (sleep's timers, the dark screen, the UI's quiet spells), not even the
    /// menus' smaller dead zone's edge.
    #[test]
    fn ten_minutes_of_stick_and_trigger_jitter_never_count_as_input() {
        let mut dec = mini_v2();
        let mut menu = PadState::new(vec![]);
        menu.merge(PadEvent::Connected { source: 5, controller: Controller::builtin() });
        let mut seed = 0x2545_f491_u32;
        let mut noise = |spread: i32| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed % (2 * spread as u32 + 1)) as i32 - spread
        };
        let now = SystemTime::now();
        for _ in 0..60_000 {
            for (code, rest, spread) in [(0u16, 142, 8), (1, 128, 6), (3, 132, 6), (4, 126, 6), (2, 0, 3), (5, 0, 3)] {
                let value = (rest + noise(spread)).clamp(0, 255);
                for e in dec.event_read_at(5, InputEvent::new_now(ABS, code, value), now) {
                    assert!(!counts_as_input(&e), "jitter counted as input: {e:?}");
                    for merged in menu.merge(e) {
                        assert!(!counts_as_input(&merged), "merged jitter counted as input: {merged:?}");
                    }
                }
            }
        }
    }
}

/// ROCKNIX's InputPlumber on the RK3566 boards (20261101, `anbernic_gen1` and `powkiddy` maps) sends Guide with every SELECT.
#[cfg(test)]
mod rk3566_guide_echo_tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    fn at(ms: u64, code: KeyCode, value: i32) -> InputEvent {
        let e = InputEvent::new(evdev::EventType::KEY.0, code.0, value);
        // InputEvent::new has no time of its own: give it one, as the kernel does.
        let t = UNIX_EPOCH + Duration::from_millis(1_000_000 + ms);
        let d = t.duration_since(UNIX_EPOCH).unwrap();
        InputEvent::from(libc::input_event {
            time: libc::timeval { tv_sec: d.as_secs() as _, tv_usec: d.subsec_micros() as _ },
            type_: e.event_type().0, code: e.code(), value: e.value(),
        })
    }

    fn pad(echo: bool) -> Decoder {
        // InputPlumber's DS5 target: face buttons, SELECT/START/MODE, the stick clicks.
        Decoder::with_caps_profile((3, 0x054c, 0x0ce6, 0x8111), "Sony Interactive Entertainment DualSense Wireless Controller",
            vec![304, 305, 307, 308, 310, 311, 312, 313, 314, 315, 316, 317, 318], vec![], false).with_guide_echo(echo)
    }

    fn buttons(events: &[PadEvent]) -> Vec<(Button, bool)> {
        events.iter().filter_map(|e| match e { PadEvent::Button { button, pressed, .. } => Some((*button, *pressed)), _ => None }).collect()
    }

    #[test]
    fn the_guide_copy_of_select_is_dropped_and_select_reaches_the_game() {
        let mut d = pad(true);
        let mut got = Vec::new();
        for e in [at(0, KeyCode::BTN_SELECT, 1), at(1, KeyCode::BTN_MODE, 1), at(120, KeyCode::BTN_SELECT, 0), at(121, KeyCode::BTN_MODE, 0)] {
            got.extend(d.event(0, e));
        }
        assert_eq!(buttons(&got), [(Button::Select, true), (Button::Select, false)]);
        // A real HOME on its own still comes through (a Bluetooth pad on the same handheld), and so does SELECT + HOME later.
        let got: Vec<_> = [at(500, KeyCode::BTN_MODE, 1), at(560, KeyCode::BTN_MODE, 0)].into_iter().flat_map(|e| d.event(0, e)).collect();
        assert_eq!(buttons(&got), [(Button::Mode, true), (Button::Mode, false)]);
        let got: Vec<_> = [at(1000, KeyCode::BTN_SELECT, 1), at(1300, KeyCode::BTN_MODE, 1), at(1400, KeyCode::BTN_MODE, 0)].into_iter().flat_map(|e| d.event(0, e)).collect();
        assert_eq!(buttons(&got), [(Button::Select, true), (Button::Mode, true), (Button::Mode, false)]);
    }

    #[test]
    fn both_in_one_report_are_put_select_first() {
        let mut batch = vec![at(0, KeyCode::BTN_MODE, 1), at(0, KeyCode::BTN_SOUTH, 1), at(0, KeyCode::BTN_SELECT, 1)];
        select_before_guide(&mut batch);
        assert_eq!(batch.iter().map(|e| e.code()).collect::<Vec<_>>(), [KeyCode::BTN_SELECT.0, KeyCode::BTN_MODE.0, KeyCode::BTN_SOUTH.0]);
        let mut d = pad(true);
        let got: Vec<_> = batch.into_iter().flat_map(|e| d.event(0, e)).collect();
        assert_eq!(buttons(&got), [(Button::Select, true), (Button::South, true)]);
    }

    /// AURKNIX's rocknix-joypad on the MiniLoong Pocket 1 (`rk3566-miniloong.dts`: "retrogame_joypad", 484b:1101, F as
    /// BTN_MODE, USB bus by the driver's default): no InputPlumber, so no copy to drop. F pressed right after SELECT is HOME.
    #[test]
    fn rocknix_joypad_keeps_an_f_press_right_after_select() {
        assert!(guide_echo_for(true, 3, 0x054c, 0x0ce6, true), "InputPlumber's DualSense on an RK3566 board");
        assert!(!guide_echo_for(true, 3, 0x054c, 0x0ce6, false), "a real DualSense on the USB-C port keeps its PS button");
        assert!(!guide_echo_for(true, 3, 0x484b, 0x1101, false), "rocknix-joypad");
        assert!(!guide_echo_for(true, 0x19, 0x484b, 0x1101, false), "rocknix-joypad on the host bus");
        assert!(!guide_echo_for(false, 3, 0x054c, 0x0ce6, true), "a DualSense elsewhere");
        let mut d = Decoder::with_caps_profile((3, 0x484b, 0x1101, 0x0100), "retrogame_joypad",
            vec![304, 305, 307, 308, 310, 311, 312, 313, 314, 315, 316, 317, 318], vec![], false)
            .with_guide_echo(guide_echo_for(true, 3, 0x484b, 0x1101, false));
        let got: Vec<_> = [at(0, KeyCode::BTN_SELECT, 1), at(20, KeyCode::BTN_MODE, 1), at(90, KeyCode::BTN_MODE, 0), at(100, KeyCode::BTN_SELECT, 0)]
            .into_iter().flat_map(|e| d.event(0, e)).collect();
        assert_eq!(buttons(&got), [(Button::Select, true), (Button::Mode, true), (Button::Mode, false), (Button::Select, false)]);
    }

    #[test]
    fn other_devices_keep_select_and_home_together() {
        let mut d = pad(false);
        let got: Vec<_> = [at(0, KeyCode::BTN_SELECT, 1), at(1, KeyCode::BTN_MODE, 1)].into_iter().flat_map(|e| d.event(0, e)).collect();
        assert_eq!(buttons(&got), [(Button::Select, true), (Button::Mode, true)]);
    }
}

/// The d-pad hat goes the way the kernel says (input-event-codes: ABS_HAT0Y −1 is up, ABS_HAT0X −1 is left) for every
/// pad the SDL records match. 2026-11-29 on the RG556: InputPlumber's virtual Xbox 360 pad (045e:028e, version 0x0001)
/// matched an upstream record with both hat axes flipped, so up was down and left was right in menus, games and the
/// button test.
#[cfg(test)]
mod hat_direction_tests {
    use super::*;

    const ABS: u16 = 3;

    fn presses(dec: &mut Decoder, code: u16, value: i32) -> Vec<Button> {
        dec.event(0, InputEvent::new(ABS, code, value)).into_iter()
            .filter_map(|e| match e { PadEvent::Button { button, pressed: true, .. } => Some(button), _ => None }).collect()
    }

    /// `hat`: the first ABS_HAT code (ABS_HAT0X = 16 for SDL's hat 0).
    fn assert_kernel_directions(dec: &mut Decoder, hat: u16, what: &str) {
        let (x, y) = (hat, hat + 1);
        for (code, value, want) in [(y, -1, Button::Up), (y, 1, Button::Down), (x, -1, Button::Left), (x, 1, Button::Right)] {
            assert_eq!(presses(dec, code, value), [want], "{what}: hat {code} = {value}");
            presses(dec, code, 0);
        }
    }

    fn xpad_keys() -> Vec<u16> { vec![304, 305, 307, 308, 310, 311, 314, 315, 316, 317, 318] }
    fn xpad_axes() -> Vec<(u16, i32, i32)> {
        vec![(0, -32768, 32767), (1, -32768, 32767), (2, 0, 255), (3, -32768, 32767), (4, -32768, 32767), (5, 0, 255), (16, -1, 1), (17, -1, 1)]
    }

    /// InputPlumber's Xbox 360 target as ROCKNIX shows it (RG556, 2026-11-29): USB bus, 045e:028e, version 0x0001.
    #[test]
    fn inputplumbers_virtual_xbox_360_pad_keeps_up_up_and_left_left() {
        let mut dec = Decoder::with_caps(3, 0x045e, 0x028e, 0x0001, "Microsoft X-Box 360 pad", xpad_keys(), xpad_axes());
        assert_kernel_directions(&mut dec, 16, "InputPlumber Xbox 360 pad");
        // A real wired Xbox 360 pad (xpad, bcdDevice 0x0114) stays as it was.
        let mut dec = Decoder::with_caps(3, 0x045e, 0x028e, 0x0114, "Microsoft X-Box 360 pad", xpad_keys(), xpad_axes());
        assert_kernel_directions(&mut dec, 16, "wired Xbox 360 pad");
    }

    /// The whole class: every record whose d-pad is a hat, decoded for the id it names, keeps the kernel's directions.
    /// The pad advertises no hat axes here, so only the record itself can bind the d-pad (the decoder's own fallback
    /// already has the kernel's directions and would hide a wrong or unapplied record).
    #[test]
    fn every_hat_record_keeps_the_kernels_directions() {
        let le = |hex: &str| u16::from_str_radix(&hex[2..4], 16).unwrap() << 8 | u16::from_str_radix(&hex[0..2], 16).unwrap();
        let sticks: Vec<_> = xpad_axes().into_iter().filter(|a| !(16..=23).contains(&a.0)).collect();
        let mut checked = 0;
        for row in DB.lines().filter(|l| !l.starts_with('#') && l.contains(",dpup:h")) {
            let (guid, rest) = row.split_once(',').unwrap();
            let name = rest.split(',').next().unwrap();
            // Records with a name CRC or a name-based id never match the decoder's ids.
            if guid.len() != 32 || [4, 12, 20, 28].iter().any(|&i| &guid[i..i + 4] != "0000") { continue; }
            let hat: u16 = row.split(",dpup:h").nth(1).and_then(|r| r.split('.').next()).and_then(|n| n.parse().ok())
                .unwrap_or_else(|| panic!("unreadable hat in {row}"));
            let (bus, vendor, product, version) = (le(&guid[0..4]), le(&guid[8..12]), le(&guid[16..20]), le(&guid[24..28]));
            let mut dec = Decoder::with_caps(bus, vendor, product, version, name, xpad_keys(), sticks.clone());
            assert_kernel_directions(&mut dec, 16 + 2 * hat, &format!("{name} {guid}"));
            checked += 1;
        }
        assert!(checked > 100, "only {checked} hat records checked");
    }
}

/// The RG Rotate's d-pad rebound (01.12.2026, one unit, evtest on InputPlumber's DualSense): LEFT pressed, the hat
/// says left, 3–13 ms later right (the RIGHT contact closes too), ~50 ms after that the middle.
#[cfg(test)]
mod rgrotate_dpad_rebound_tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    fn hat(ms: u64, code: Abs, value: i32) -> InputEvent {
        let e = InputEvent::new(evdev::EventType::ABSOLUTE.0, code.0, value);
        let d = (UNIX_EPOCH + Duration::from_millis(1_000_000 + ms)).duration_since(UNIX_EPOCH).unwrap();
        InputEvent::from(libc::input_event {
            time: libc::timeval { tv_sec: d.as_secs() as _, tv_usec: d.subsec_micros() as _ },
            type_: e.event_type().0, code: e.code(), value: e.value(),
        })
    }

    fn pad(on: bool) -> Decoder {
        // InputPlumber's DS5 target as the RG Rotate's `/proc/bus/input/devices` shows it: buttons, two sticks, the hat.
        Decoder::with_caps_profile((3, 0x054c, 0x0ce6, 0x8111), "Sony Interactive Entertainment DualSense Wireless Controller",
            vec![304, 305, 307, 308, 310, 311, 312, 313, 314, 315, 316, 317, 318],
            vec![(0, 0, 255), (1, 0, 255), (2, 0, 255), (3, 0, 255), (4, 0, 255), (5, 0, 255), (16, -1, 1), (17, -1, 1)], false)
            .with_dpad_rebound(on)
    }

    fn run(d: &mut Decoder, events: &[InputEvent]) -> Vec<(Button, bool)> {
        events.iter().flat_map(|e| d.event(0, *e)).filter_map(|e| match e {
            PadEvent::Button { button, pressed, .. } => Some((button, pressed)),
            _ => None,
        }).collect()
    }

    /// Measured at 1796141804.653 / .663 / .715: one LEFT press is one step left, never a step right.
    #[test]
    fn a_left_press_with_the_right_contact_bouncing_is_one_left() {
        let measured = [hat(0, Abs::ABS_HAT0X, -1), hat(10, Abs::ABS_HAT0X, 1), hat(62, Abs::ABS_HAT0X, 0)];
        assert_eq!(run(&mut pad(true), &measured), [(Button::Left, true), (Button::Left, false)]);
        // The old reading: left, then right, the cursor jumps back.
        assert_eq!(run(&mut pad(false), &measured), [(Button::Left, true), (Button::Left, false), (Button::Right, true), (Button::Right, false)]);
        // The fastest one measured (3 ms) and five in a row.
        let mut d = pad(true);
        for i in 0..5u64 {
            let t = i * 700;
            assert_eq!(run(&mut d, &[hat(t, Abs::ABS_HAT0X, -1), hat(t + 3, Abs::ABS_HAT0X, 1), hat(t + 50, Abs::ABS_HAT0X, 0)]),
                [(Button::Left, true), (Button::Left, false)], "press {i}");
        }
    }

    #[test]
    fn clean_presses_holds_and_a_thumb_rocking_across_are_kept() {
        let mut d = pad(true);
        // RIGHT, measured clean: 1796141799.461 → .739.
        assert_eq!(run(&mut d, &[hat(0, Abs::ABS_HAT0X, 1), hat(278, Abs::ABS_HAT0X, 0)]), [(Button::Right, true), (Button::Right, false)]);
        // Held left rocked over to right: a real change of side, long after the press.
        assert_eq!(run(&mut d, &[hat(1000, Abs::ABS_HAT0X, -1), hat(1250, Abs::ABS_HAT0X, 1), hat(1500, Abs::ABS_HAT0X, 0)]),
            [(Button::Left, true), (Button::Left, false), (Button::Right, true), (Button::Right, false)]);
        // A flip just past the window is a real one; so is a flip after the clock stepped back.
        assert_eq!(run(&mut d, &[hat(1700, Abs::ABS_HAT0X, -1), hat(1725, Abs::ABS_HAT0X, 1), hat(1800, Abs::ABS_HAT0X, 0)]),
            [(Button::Left, true), (Button::Left, false), (Button::Right, true), (Button::Right, false)]);
        assert_eq!(run(&mut d, &[hat(1900, Abs::ABS_HAT0X, -1), hat(1850, Abs::ABS_HAT0X, 1), hat(1950, Abs::ABS_HAT0X, 0)]),
            [(Button::Left, true), (Button::Left, false), (Button::Right, true), (Button::Right, false)]);
        // Up and down are their own axis: a quick left while up is held is no rebound of up.
        assert_eq!(run(&mut d, &[hat(2000, Abs::ABS_HAT0Y, -1), hat(2010, Abs::ABS_HAT0X, -1), hat(2100, Abs::ABS_HAT0X, 0), hat(2200, Abs::ABS_HAT0Y, 0)]),
            [(Button::Up, true), (Button::Left, true), (Button::Left, false), (Button::Up, false)]);
        // The same rebound on the up/down axis is dropped too.
        assert_eq!(run(&mut d, &[hat(3000, Abs::ABS_HAT0Y, 1), hat(3008, Abs::ABS_HAT0Y, -1), hat(3060, Abs::ABS_HAT0Y, 0)]),
            [(Button::Down, true), (Button::Down, false)]);
    }

    #[test]
    fn only_inputplumbers_pad_on_the_rg_rotate_gets_the_filter() {
        assert!(dpad_rebound_for(true, 3, 0x054c, 0x0ce6, true), "InputPlumber's DualSense on the RG Rotate");
        assert!(!dpad_rebound_for(true, 3, 0x054c, 0x0ce6, false), "a real DualSense paired with the RG Rotate");
        assert!(!dpad_rebound_for(false, 3, 0x054c, 0x0ce6, true), "InputPlumber's DualSense on another handheld");
        assert!(!dpad_rebound_for(true, 0x19, 0x0001, 0x0001, false), "the raw gpio-keys pad");
    }
}

#[cfg(test)]
mod retro_external_controller_tests {
    use super::*;

    const KEY: u16 = 1;
    const ABS: u16 = 3;

    fn pressed_buttons(dec: &mut Decoder, kind: u16, code: u16, value: i32) -> Vec<Button> {
        dec.event(1, InputEvent::new(kind, code, value))
            .into_iter()
            .filter_map(|e| match e {
                PadEvent::Button { button, pressed: true, .. } => Some(button),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn nso_snes_bluetooth_hid_generic_and_hid_nintendo_map_start_and_select_cleanly() {
        // hid-generic Bluetooth (057e:2017, version 0x0001 and minor firmware bump 0x0002):
        // Nintendo's 0x3f HID descriptor advertises 16 sequential buttons starting at BTN_SOUTH (304..=319),
        // putting ZL on b6 (310 BTN_TL), Select on b8 (312 BTN_TL2), Start on b9 (313 BTN_TR2),
        // and ZR on b15 (319 / 0x13f, the unnamed evdev code after BTN_THUMBR).
        let hid_generic_keys: Vec<u16> = (304..=319).collect();
        let hat = vec![(16, -1, 1), (17, -1, 1)];
        for ver in [0x0001u16, 0x0002u16] {
            let mut dec = Decoder::with_caps(5, 0x057e, 0x2017, ver, "SNES Controller", hid_generic_keys.clone(), hat.clone());
            for (code, want) in [
                (304, Button::South),
                (305, Button::East),
                (306, Button::West),
                (307, Button::North),
                (308, Button::L1),
                (309, Button::R1),
                (310, Button::L2),
                (312, Button::Select),
                (313, Button::Start),
                (319, Button::R2),
            ] {
                assert_eq!(pressed_buttons(&mut dec, KEY, code, 1), [want], "hid-generic ver {ver:#06x} code {code}");
                dec.event(1, InputEvent::new(KEY, code, 0));
            }
            assert_eq!(pressed_buttons(&mut dec, ABS, 17, -1), [Button::Up]);
            assert_eq!(pressed_buttons(&mut dec, ABS, 16, 1), [Button::Right]);

            // Unused bit 7 (311, b7) stays raw with full device identity, code and index metadata.
            let raw = dec.event(1, InputEvent::new(KEY, 311, 1));
            assert_eq!(raw.len(), 1);
            match &raw[0] {
                PadEvent::Raw { source: 1, text, key: Some(k) } => {
                    assert!(text.contains("SNES Controller"), "{text}");
                    assert_eq!(k.bus, 5);
                    assert_eq!(k.vendor, 0x057e);
                    assert_eq!(k.product, 0x2017);
                    assert_eq!(k.version, ver);
                    assert_eq!(k.code, 311);
                    assert_eq!(k.index, Some(7));
                    assert_eq!(k.value, 1);
                }
                other => panic!("expected Raw with metadata for unused b7, got {other:?}"),
            }
            dec.event(1, InputEvent::new(KEY, 311, 0));
        }

        // hid-nintendo Bluetooth (Linux 6.8+ snescon_button_mappings): semantic evdev codes, no BTN_C (306).
        // Must work for both version 0x8001 and modern kernels reporting version 0x0001.
        let hid_nintendo_keys = vec![304, 305, 307, 308, 310, 311, 312, 313, 314, 315];
        for ver in [0x8001u16, 0x0001u16] {
            let mut dec = Decoder::with_caps(5, 0x057e, 0x2017, ver, "SNES Controller", hid_nintendo_keys.clone(), hat.clone());
            for (code, want) in [
                (304, Button::South),
                (305, Button::East),
                (307, Button::North),
                (308, Button::West),
                (310, Button::L1),
                (311, Button::R1),
                (312, Button::L2),
                (313, Button::R2),
                (314, Button::Select),
                (315, Button::Start),
            ] {
                assert_eq!(pressed_buttons(&mut dec, KEY, code, 1), [want], "hid-nintendo ver {ver:#06x} code {code}");
                dec.event(1, InputEvent::new(KEY, code, 0));
            }
        }
    }

    #[test]
    fn nso_nes_bluetooth_hid_generic_and_hid_nintendo_map_buttons_cleanly() {
        let hat = vec![(16, -1, 1), (17, -1, 1)];
        // hid-nintendo NES (057e:2006 / 2007): 6 semantic keys + HAT0, with A on BTN_SOUTH and B on BTN_EAST.
        // Decoder restores physical NES positions (B = South, A = East).
        for product in [0x2006u16, 0x2007u16] {
            let mut dec = Decoder::with_caps(5, 0x057e, product, 0x8001, "NES Controller (L)", vec![304, 305, 310, 311, 314, 315], hat.clone());
            assert_eq!(pressed_buttons(&mut dec, KEY, 304, 1), [Button::East], "physical A is right/East");
            assert_eq!(pressed_buttons(&mut dec, KEY, 305, 1), [Button::South], "physical B is left/South");
            assert_eq!(pressed_buttons(&mut dec, KEY, 314, 1), [Button::Select]);
            assert_eq!(pressed_buttons(&mut dec, KEY, 315, 1), [Button::Start]);
        }

        // hid-generic NES (L) over Bluetooth (0005:057E:2007 "NES Controller (L)"): 0x3f sequential keys
        // with Select on b8 (312) and Start on b9 (313).
        for name in ["NES Controller (L)", "Nintendo Switch Online NES Controller (R)"] {
            let mut dec = Decoder::with_caps(5, 0x057e, 0x2007, 0x0001, name, (304..=315).collect(), hat.clone());
            assert_eq!(pressed_buttons(&mut dec, KEY, 304, 1), [Button::South], "{name}");
            assert_eq!(pressed_buttons(&mut dec, KEY, 305, 1), [Button::East], "{name}");
            assert_eq!(pressed_buttons(&mut dec, KEY, 308, 1), [Button::L1], "{name}");
            assert_eq!(pressed_buttons(&mut dec, KEY, 309, 1), [Button::R1], "{name}");
            assert_eq!(pressed_buttons(&mut dec, KEY, 312, 1), [Button::Select], "{name}: Select must not become L2");
            assert_eq!(pressed_buttons(&mut dec, KEY, 313, 1), [Button::Start], "{name}: Start must not become R2");
        }
    }

    #[test]
    fn eightbitdo_m30_bluetooth_dpad_works_in_both_hat_and_axis_modes() {
        let keys: Vec<u16> = (304..=318).collect();
        let axes = vec![(0, 0, 255), (1, 0, 255), (2, 0, 255), (5, 0, 255), (16, -1, 1), (17, -1, 1)];
        for ver in [0x0100u16, 0x0114u16] {
            let mut dec = Decoder::with_caps(5, 0x2dc8, 0x0651, ver, "8BitDo M30 gamepad", keys.clone(), axes.clone());
            // D-pad in Left-Stick / axis mode must emit D-pad buttons, never LeftX/LeftY joystick axes.
            let left_ev = dec.event(1, InputEvent::new(ABS, 0, 0));
            assert!(left_ev.iter().any(|e| matches!(e, PadEvent::Button { button: Button::Left, pressed: true, .. })), "{left_ev:?}");
            assert!(left_ev.iter().all(|e| !matches!(e, PadEvent::Axis { .. })), "M30 has no analog stick: {left_ev:?}");
            dec.event(1, InputEvent::new(ABS, 0, 128));
            assert_eq!(pressed_buttons(&mut dec, ABS, 0, 255), [Button::Right]);
            dec.event(1, InputEvent::new(ABS, 0, 128));
            assert_eq!(pressed_buttons(&mut dec, ABS, 1, 0), [Button::Up]);
            dec.event(1, InputEvent::new(ABS, 1, 128));
            assert_eq!(pressed_buttons(&mut dec, ABS, 1, 255), [Button::Down]);
            dec.event(1, InputEvent::new(ABS, 1, 128));

            // D-pad in Right-Stick mode (ABS_Z / ABS_RZ) also emits D-pad buttons, never stick axes.
            assert_eq!(pressed_buttons(&mut dec, ABS, 2, 0), [Button::Left]);
            dec.event(1, InputEvent::new(ABS, 2, 128));
            assert_eq!(pressed_buttons(&mut dec, ABS, 5, 255), [Button::Down]);
            dec.event(1, InputEvent::new(ABS, 5, 128));

            // D-pad in standard hat mode also works.
            assert_eq!(pressed_buttons(&mut dec, ABS, 16, -1), [Button::Left]);
            dec.event(1, InputEvent::new(ABS, 16, 0));
            assert_eq!(pressed_buttons(&mut dec, ABS, 17, -1), [Button::Up]);
            dec.event(1, InputEvent::new(ABS, 17, 0));

            // Buttons including Select (b10), Start (b11) and Guide/Heart (b2).
            for (code, want) in [
                (304, Button::South),
                (305, Button::East),
                (306, Button::Mode),
                (307, Button::West),
                (308, Button::North),
                (310, Button::L1),
                (311, Button::R1),
                (312, Button::L2),
                (313, Button::R2),
                (314, Button::Select),
                (315, Button::Start),
            ] {
                assert_eq!(pressed_buttons(&mut dec, KEY, code, 1), [want], "M30 ver {ver:#06x} code {code}");
                dec.event(1, InputEvent::new(KEY, code, 0));
            }
        }

        // Signed axis-to-button DB record (8BitDo Zero 2 USB: dpup:-a1,dpdown:+a1,dpleft:-a0,dpright:+a0).
        let mut zero2 = Decoder::with_caps(3, 0x2dc8, 0x9018, 0x0111, "8BitDo Zero 2", (304..=315).collect(), vec![(0, 0, 255), (1, 0, 255)]);
        assert_eq!(pressed_buttons(&mut zero2, ABS, 1, 0), [Button::Up]);
        zero2.event(1, InputEvent::new(ABS, 1, 128));
        assert_eq!(pressed_buttons(&mut zero2, ABS, 0, 255), [Button::Right]);

        // A sticked pad (8BitDo Pro 2) and OEM PS4 controller (0005:054C:09CC) keep their analog sticks.
        let mut pro2 = Decoder::with_caps(5, 0x2dc8, 0x6006, 0x0100, "8BitDo Pro 2", (304..=318).collect(), axes);
        let stick = pro2.event(1, InputEvent::new(ABS, 0, 0));
        assert!(stick.iter().any(|e| matches!(e, PadEvent::Axis { axis: Axis::LeftX, value, .. } if *value < -0.9)), "{stick:?}");

        let ps4_keys = vec![304, 305, 307, 308, 310, 311, 312, 313, 314, 315, 316, 317, 318];
        let ps4_axes = vec![(0, 0, 255), (1, 0, 255), (2, 0, 255), (3, 0, 255), (4, 0, 255), (5, 0, 255), (16, -1, 1), (17, -1, 1)];
        let mut ps4 = Decoder::with_caps(5, 0x054c, 0x09cc, 0x8100, "Wireless Controller", ps4_keys, ps4_axes);
        let ps4_stick = ps4.event(1, InputEvent::new(ABS, 0, 0));
        assert!(ps4_stick.iter().any(|e| matches!(e, PadEvent::Axis { axis: Axis::LeftX, value, .. } if *value < -0.9)), "{ps4_stick:?}");
        assert_eq!(pressed_buttons(&mut ps4, KEY, 315, 1), [Button::Start]);
        assert_eq!(pressed_buttons(&mut ps4, KEY, 316, 1), [Button::Mode]);
    }
}
