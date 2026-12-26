//! Android: which controller is which player, and what each one means by its face buttons.
//!
//! Android hands the player one stream of key and motion events with a device id. A handheld's own pad is one
//! device, a Bluetooth or USB pad another. `Pads` knows the gamepads that are connected (the Java side sends the
//! roster whenever `InputManager` reports a change), seats them with the same rules as the handhelds' couch co-op
//! (`players::Seats`: the Pocket first, then in the order they connected; a pad that goes away leaves its seat
//! empty and gets it back; a new one takes the lowest seat nobody had in this game), and keeps the buttons of
//! players 2 to 4. Player 1's buttons stay with the player (touch, pulses, hold-to-toggle live there).
//!
//! - A core that lists only one player port (Game Boy, GBA, most consoles' single-player cores) gets every pad as
//!   player 1: a Bluetooth pad picked up next to the handheld just works, nobody has to find a seat.
//! - Menus take every pad, seated or not.
//! - `pad::android::Arrangement` says where a pad's A/B/X/Y sit (Odin: by its Controller style setting).
use crate::pad::android::{is_handheld_pad, is_odin_pad, retro_bit_on, Arrangement, GameButtons, Trigger};
use crate::pad::{Controller, BUILTIN};
use crate::players::{connected_note, disconnected_note, dock_p1_note, effective_order, Mode, Seats};

/// One gamepad as `InputDevice` describes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub id: i32,
    /// `InputDevice.getDescriptor()`: the same across reconnects.
    pub descriptor: String,
    pub name: String,
    pub vendor: u16,
    pub product: u16,
    /// The pad has a vibrator of its own (`InputDevice`'s); None from a roster line without the field.
    pub vibrator: Option<bool>,
    /// `InputDevice.isExternal()` (column 7 in `PlayerActivity.rosterLine`); None from older roster lines.
    pub external: Option<bool>,
}

impl Device {
    /// `id\tdescriptor\tname\tvendor\tproduct\tvibrator\texternal`, one device a line (what `PlayerActivity.roster` sends;
    /// `vibrator` and `external` are 1 or 0 and may be missing).
    pub fn parse(line: &str) -> Option<Device> {
        let mut f = line.split('\t');
        let id = f.next()?.trim().parse().ok()?;
        let descriptor = f.next()?.to_string();
        let name = f.next()?.to_string();
        let vendor = f.next()?.trim().parse().ok()?;
        let product = f.next()?.trim().parse().ok()?;
        let vibrator = f.next().and_then(|v| match v.trim() {
            "1" => Some(true),
            "0" => Some(false),
            _ => None,
        });
        let external = f.next().and_then(|v| match v.trim() {
            "1" => Some(true),
            "0" => Some(false),
            _ => None,
        });
        Some(Device { id, descriptor, name, vendor, product, vibrator, external })
    }

    /// True when this input device is the handheld's built-in controls rather than a Bluetooth/USB external controller.
    /// Known handheld USB-internal pads (such as the Retroid Pocket Mini V2's `2022:3002` and Odin's `2020:0111/0112`)
    /// always count as built-in even when Android flags them as external.
    pub fn is_builtin_pad(&self) -> bool {
        if is_handheld_pad(self.vendor, self.product) {
            return true;
        }
        match self.external {
            Some(false) => true,
            Some(true) => false,
            None => self.name.to_ascii_lowercase().contains("retrogame_joypad"),
        }
    }

    fn controller(&self, taken: &[Controller]) -> Controller {
        // The Odin's own pad is one controller in either Controller style (the style switch shows another device).
        // Others: make, model and name, not `descriptor`: Android adds a counter to a descriptor that is in use, so the
        // same pad can come back with another one.
        let mut key = if is_odin_pad(self.vendor, self.product) { BUILTIN.to_string() } else { format!("android:{:04x}:{:04x}:{}", self.vendor, self.product, self.name) };
        // Two pads that look alike (no serial number) must not become one player.
        while taken.iter().any(|c| c.key == key) {
            key.push('+');
        }
        Controller { key, name: self.name.clone(), gamepad: true, node: String::new() }
    }
}

/// Numbers for the devices the launcher's key events come from (`PadEvent`'s `source`), in the order they first pressed
/// something: with one number for all, a second controller's release passed for the first one's. winit's id is opaque, so
/// it is only told apart, not read. 0 is no device: Android's Back and a remote's OK, which the app presses itself. A
/// controller that comes back with another id gets another number, and none is used twice.
pub struct Sources<D> {
    seen: Vec<D>,
}

// Not derived: that asks for a default device, and winit's id has none.
impl<D> Default for Sources<D> {
    fn default() -> Self {
        Sources { seen: Vec::new() }
    }
}

impl<D: PartialEq> Sources<D> {
    pub fn of(&mut self, device: D) -> usize {
        let at = self.seen.iter().position(|d| *d == device).unwrap_or_else(|| {
            self.seen.push(device);
            self.seen.len() - 1
        });
        at + 1
    }
}

struct Slot {
    device: Device,
    controller: Controller,
    arrangement: Arrangement,
    /// Held keys, and the buttons the hat, the sticks and the analog triggers hold (apart: a button held by both lets
    /// go only when both do).
    keys: u16,
    analog: u16,
    triggers: [Trigger; 2],
    sticks: [i16; 4],
}

/// libretro's B, Y, A and X (`retro_bit_on`): the bits a change of arrangement moves.
const FACE_BITS: u16 = 1 << 0 | 1 << 1 | 1 << 8 | 1 << 9;

/// The connected gamepads, their seats and the buttons of the players that are not player 1.
pub struct Pads {
    slots: Vec<Slot>,
    seats: Seats,
    /// The core lists more than one player port: only then are pads seated apart.
    multi: bool,
    /// The first roster is in (later changes are announced).
    started: bool,
    /// Settings › Controls › Buttons › Game buttons (`GameButtons`).
    game_buttons: GameButtons,
    /// Auto-Dock mode: promote connected external Bluetooth/USB pads ahead of built-in controls (Zero-Lockout).
    dock_external_p1: bool,
}

impl Default for Pads {
    fn default() -> Self {
        Pads { slots: Vec::new(), seats: Seats::default(), multi: false, started: false, game_buttons: GameButtons::Auto, dock_external_p1: false }
    }
}

impl Pads {
    /// Whether the core has ports for more than one player.
    pub fn set_multiplayer(&mut self, multi: bool) {
        self.multi = multi;
    }

    /// Auto-Dock external controller Player 1 promotion: when enabled and at least one external BT/USB pad is
    /// connected, external pads take Player 1..N and built-in controls move behind them. With zero external pads,
    /// built-in controls stay on Player 1 (hard Zero-Lockout fallback).
    pub fn set_dock_external_p1(&mut self, prefer: bool) -> Vec<String> {
        if self.dock_external_p1 == prefer {
            return Vec::new();
        }
        self.dock_external_p1 = prefer;
        if !self.started || self.slots.is_empty() {
            return Vec::new();
        }
        let prev_p1 = self.seats.get(0).cloned();
        let controllers: Vec<Controller> = self.slots.iter().map(|s| s.controller.clone()).collect();
        let order = self.dock_order();
        self.seats = Seats::arrange(&order, &controllers, Mode::Compact);
        self.release_all();
        let mut notes = Vec::new();
        if prefer {
            if let Some(p1) = self.seats.get(0) {
                let is_ext = self.slots.iter().find(|s| s.controller.key == p1.key).is_some_and(|s| !s.device.is_builtin_pad());
                if is_ext && prev_p1.as_ref().map(|c| &c.key) != Some(&p1.key) {
                    notes.push(dock_p1_note(p1));
                }
            }
        }
        notes
    }

    fn dock_order(&self) -> Vec<String> {
        if !self.dock_external_p1 {
            return Vec::new();
        }
        let mut externals: Vec<String> = Vec::new();
        let mut builtins: Vec<String> = Vec::new();
        for s in &self.slots {
            if s.device.is_builtin_pad() {
                builtins.push(s.controller.key.clone());
            } else {
                externals.push(s.controller.key.clone());
            }
        }
        if externals.is_empty() {
            // Hard Zero-Lockout: no external pad -> built-in stays Player 1.
            return builtins;
        }
        externals.extend(builtins);
        // Also run through shared `effective_order` when builtin uses BUILTIN key.
        let controllers: Vec<Controller> = self.slots.iter().map(|s| s.controller.clone()).collect();
        effective_order(&externals, &controllers, true)
    }

    /// Settings › Controls › Buttons › Game buttons: where the pads' A/B/X/Y sit from now on.
    pub fn set_game_buttons(&mut self, g: GameButtons) {
        self.game_buttons = g;
        for s in &mut self.slots {
            let now = g.arrangement_of(s.device.vendor, s.device.product);
            if now != s.arrangement {
                // A face button held across the change would be let go as another one: the four let go now.
                s.keys &= !FACE_BITS;
            }
            s.arrangement = now;
        }
    }

    /// The roster as of now (all connected gamepads, oldest first).
    /// Returns the notes for the player: a pad that came or went, and the player it is.
    pub fn roster(&mut self, mut devices: Vec<Device>) -> Vec<String> {
        devices.sort_by_key(|d| d.id);
        devices.dedup_by_key(|d| d.id);
        let mut notes = Vec::new();
        let old: Vec<Slot> = std::mem::take(&mut self.slots);
        let mut controllers: Vec<Controller> = Vec::new();
        for d in &devices {
            let c = d.controller(&controllers);
            controllers.push(c);
        }
        // Keep what a pad that stays is holding; a new pad starts at rest.
        let mut gone: Vec<Controller> = old.iter().map(|s| s.controller.clone()).filter(|c| !controllers.iter().any(|n| n.key == c.key)).collect();
        for (d, c) in devices.iter().zip(&controllers) {
            let mut slot = Slot { arrangement: self.game_buttons.arrangement_of(d.vendor, d.product), device: d.clone(), controller: c.clone(), keys: 0, analog: 0, triggers: [Trigger::default(); 2], sticks: [0; 4] };
            if let Some(before) = old.iter().find(|s| s.controller.key == c.key) {
                slot.keys = before.keys;
                slot.analog = before.analog;
                slot.triggers = before.triggers;
                slot.sticks = before.sticks;
            }
            self.slots.push(slot);
        }
        if !self.started {
            // An empty first roster (the player started before Android listed anything) is no first look yet.
            if controllers.is_empty() {
                return notes;
            }
            let order = self.dock_order();
            self.seats = Seats::arrange(&order, &controllers, Mode::Compact);
            self.started = true;
            return notes;
        }
        if self.dock_external_p1 {
            let prev_p1 = self.seats.get(0).cloned();
            let order = self.dock_order();
            let next_seats = Seats::arrange(&order, &controllers, Mode::Compact);
            for c in gone.drain(..) {
                if let Some(p) = self.seats.player_of(&c.key) {
                    notes.push(disconnected_note(&c, p));
                }
            }
            for c in &controllers {
                if old.iter().any(|s| s.controller.key == c.key) {
                    continue;
                }
                let p = next_seats.player_of(&c.key);
                let is_ext = self.slots.iter().find(|s| s.controller.key == c.key).is_some_and(|s| !s.device.is_builtin_pad());
                if p == Some(0) && is_ext && prev_p1.as_ref().map(|x| &x.key) != Some(&c.key) {
                    notes.push(dock_p1_note(c));
                } else {
                    notes.push(connected_note(c, p));
                }
            }
            self.seats = next_seats;
            return notes;
        }
        for c in gone.drain(..) {
            if let Some(p) = self.seats.disconnect(&c.key) {
                notes.push(disconnected_note(&c, p));
            }
        }
        for c in &controllers {
            if old.iter().any(|s| s.controller.key == c.key) {
                // Known already; a different device id of the same pad (it was switched off and on) keeps its seat.
                self.seats.connect(c);
                continue;
            }
            let player = self.seats.connect(c);
            notes.push(connected_note(c, player));
        }
        notes
    }

    fn slot(&self, id: i32) -> Option<&Slot> {
        self.slots.iter().find(|s| s.device.id == id)
    }

    /// 0-based player of this device. A device nobody introduced (the system's Back key, a keyboard, `adb input`)
    /// is player 1; a core with one port gives everything to player 1; a pad without a seat plays nobody (`None`).
    pub fn player_of(&self, id: i32) -> Option<usize> {
        if !self.multi {
            return Some(0);
        }
        match self.slot(id) {
            Some(s) => self.seats.player_of(&s.controller.key),
            None => Some(0),
        }
    }

    /// Where this device has its A/B/X/Y. A device the roster doesn't have yet (the first roster comes a moment after
    /// the game: the handheld's own pad pressed at once) follows Game buttons as a pad of unknown make does.
    pub fn arrangement_of(&self, id: i32) -> Arrangement {
        self.slot(id).map_or(self.game_buttons.arrangement_of(0, 0), |s| s.arrangement)
    }

    /// A key of a pad that plays player 2 to 4.
    pub fn key(&mut self, id: i32, key: i32, down: bool) {
        let arrangement = self.arrangement_of(id);
        let Some(s) = self.slots.iter_mut().find(|s| s.device.id == id) else { return };
        if let Some(bit) = retro_bit_on(key, arrangement) {
            if down { s.keys |= 1 << bit } else { s.keys &= !(1 << bit) }
        }
    }

    /// The sticks, hat and analog triggers of a pad that plays player 2 to 4. `stick_dpad`: the left stick is also the
    /// D-pad (systems without an analog stick).
    pub fn motion(&mut self, id: i32, axes: [f32; 4], hat: [f32; 2], triggers: [f32; 2], stick_dpad: bool) {
        let Some(s) = self.slots.iter_mut().find(|s| s.device.id == id) else { return };
        for (latch, value) in s.triggers.iter_mut().zip(triggers) {
            latch.update(value);
        }
        s.sticks = axes.map(|v| (v.clamp(-1.0, 1.0) * 32767.0) as i16);
        let x = if hat[0].abs() > 0.5 { hat[0] } else { axes[0] };
        let y = if hat[1].abs() > 0.5 { hat[1] } else { axes[1] };
        let (x, y) = if stick_dpad { (x, y) } else { (hat[0], hat[1]) };
        // The D-pad bits, the triggers' bits: the same thresholds as player 1 (`PlayerActivity`'s `analog`).
        s.analog = (if x < -0.55 { 1 << 6 } else if x > 0.55 { 1 << 7 } else { 0 })
            | (if y < -0.55 { 1 << 4 } else if y > 0.55 { 1 << 5 } else { 0 })
            | (if s.triggers[0].down() { 1 << 12 } else { 0 })
            | (if s.triggers[1].down() { 1 << 13 } else { 0 });
    }

    /// Player `p`'s (1..3) buttons and sticks for the core.
    pub fn player(&self, p: usize) -> (u16, [i16; 4]) {
        let Some(c) = self.seats.get(p) else { return (0, [0; 4]) };
        self.slots.iter().find(|s| s.controller.key == c.key).map_or((0, [0; 4]), |s| (s.keys | s.analog, s.sticks))
    }

    /// Every button let go (a pause, a pad that went away): nothing stays held.
    pub fn release_all(&mut self) {
        for s in &mut self.slots {
            s.keys = 0;
            s.analog = 0;
            s.triggers = [Trigger::default(); 2];
            s.sticks = [0; 4];
        }
    }

    pub fn seats(&self) -> &Seats {
        &self.seats
    }

    /// Where each player's rumble goes (`rumble::set_targets`), as `players` does on Linux: the device of the player's
    /// seat (its `InputDevice` id; the Activity uses the handheld's motor for a built-in pad without a vibrator of its own),
    /// player 1 the handheld's motor while no pad is seated (touch), nobody for the others.
    pub fn rumble_targets(&self) -> [crate::rumble::Target; crate::rumble::PORTS] {
        std::array::from_fn(|p| {
            let seated = if self.multi || p == 0 { self.seats.get(p) } else { None };
            match seated.and_then(|c| self.slots.iter().find(|s| s.controller.key == c.key)) {
                // The handheld's own pad has no vibrator: its motor is the handheld's (on the Mini V2 the request for the
                // pad's device found none, 18.11.2026).
                // The handheld's own pad rumbles the handheld, as player 1; seated elsewhere (a Bluetooth pad came first) it
                // is nobody's motor to shake for another player.
                Some(slot) if crate::pad::android::is_handheld_pad(slot.device.vendor, slot.device.product) => if p == 0 { crate::rumble::Target::Motor } else { crate::rumble::Target::None },
                // Player 1's pad without a vibrator of its own: on a handheld that is its built-in pad, whatever id it
                // has (Retroid's and Anbernic's pads beside the Odin's and the Mini V2's, which Android may call external);
                // its motor is the handheld's. A clip-on pad on a phone gets the phone's.
                Some(slot) if p == 0 && slot.device.vibrator == Some(false) => crate::rumble::Target::Motor,
                // Players 2 to 4 on a pad without one: nothing (the handheld in player 1's hands is not theirs to shake).
                Some(slot) if slot.device.vibrator == Some(false) => crate::rumble::Target::None,
                Some(slot) => crate::rumble::Target::Node(slot.device.id.to_string()),
                None if p == 0 => crate::rumble::Target::Motor,
                None => crate::rumble::Target::None,
            }
        })
    }
}

/// What a finger's press on the running game does while a gamepad plays (the touch controls hidden).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HiddenTouch {
    /// On the DS's touch screen: the stylus, straight to the core.
    Stylus,
    /// The second tap of a double tap: the touch controls come back.
    Reveal,
    /// Nothing: the pad's held buttons stay held, the picture stays as it is.
    Nothing,
}

/// The touch controls come back only on purpose while a gamepad plays: a double tap (two presses within `DOUBLE_TAP`, no
/// further apart than `DOUBLE_TAP_REACH`, each with no other finger on the screen). A single stray touch on a handheld with
/// its own buttons (a palm, a thumb resting on the screen's edge, the DS stylus) used to bring them up and let go of every
/// held button (an Android analysis 02.12.2026). On the DS's touch screen a press is the stylus's and never counts
/// towards a double tap. Two fingers down together are no double tap: the controls coming up under a finger that is still
/// down could press a button it never pressed.
#[derive(Clone, Debug, Default)]
pub struct TouchReveal {
    last: Option<(std::time::Instant, f32, f32)>,
    /// The fingers on the screen now (Android's pointer ids), whatever they press: the player tells every press (`down`)
    /// and every lift (`lift`), with the controls shown, hidden or a menu open.
    down: Vec<i32>,
}

pub const DOUBLE_TAP: std::time::Duration = std::time::Duration::from_millis(400);
/// In the overlay's logical pixels (the player's 1080-line canvas): about a fingertip.
pub const DOUBLE_TAP_REACH: f32 = 90.0;

impl TouchReveal {
    /// Finger `id` went down (any press, before `press` decides about it).
    pub fn down(&mut self, id: i32) {
        if !self.down.contains(&id) {
            self.down.push(id);
        }
    }
    /// Finger `id` (already `down`) pressed at (x, y) while a gamepad plays; `on_ds_screen`: the DS's touch screen is under it.
    pub fn press(&mut self, now: std::time::Instant, id: i32, x: f32, y: f32, on_ds_screen: bool) -> HiddenTouch {
        self.down(id);
        let alone = self.down.iter().all(|&d| d == id);
        if on_ds_screen {
            self.last = None;
            return HiddenTouch::Stylus;
        }
        if !alone {
            self.last = None;
            return HiddenTouch::Nothing;
        }
        let second = self.last.take().is_some_and(|(at, lx, ly)| {
            now.saturating_duration_since(at) <= DOUBLE_TAP && (x - lx).abs().max((y - ly).abs()) <= DOUBLE_TAP_REACH
        });
        if second {
            HiddenTouch::Reveal
        } else {
            self.last = Some((now, x, y));
            HiddenTouch::Nothing
        }
    }
    /// Finger `id` lifted (wherever it went meanwhile).
    pub fn lift(&mut self, id: i32) {
        self.down.retain(|&d| d != id);
    }
    /// Android cancelled the touches: no finger is down, and what came before is no first tap.
    pub fn cancel(&mut self) {
        self.down.clear();
        self.last = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pad::android::{arrangement, button, retro_bit, retro_bit_on};
    use crate::pad::Button;

    fn dev(id: i32, descriptor: &str, name: &str, vendor: u16, product: u16) -> Device {
        Device { id, descriptor: descriptor.into(), name: name.into(), vendor, product, vibrator: None, external: None }
    }
    /// The Odin's own pad as its input service shows it (`Xbox Wireless Controller`, 2020:0112).
    fn odin(id: i32) -> Device {
        dev(id, "odin", "Xbox Wireless Controller", 0x2020, 0x0112)
    }
    fn blue(id: i32) -> Device {
        dev(id, "bt-a", "8BitDo Pro 2", 0x2dc8, 0x6003)
    }
    fn blue_b(id: i32) -> Device {
        dev(id, "bt-b", "DualSense Wireless Controller", 0x054c, 0x0ce6)
    }
    const SOUTH_BUTTON: i32 = 96;
    const EAST_BUTTON: i32 = 97;
    const R2_KEY: i32 = 105;

    #[test]
    fn every_device_of_the_launchers_keys_keeps_a_number_of_its_own() {
        /// As winit's id: told apart, nothing else.
        #[derive(PartialEq)]
        struct Id(i32);
        let mut s = Sources::default();
        assert_eq!([7, 12, 7, -1, 12].map(|id| s.of(Id(id))), [1, 2, 1, 3, 2]);
    }

    #[test]
    fn confirm_stays_confirm_whatever_the_pad_swaps() {
        // Menus take Android's A as the confirming button and B as back, on every pad: which physical button that is
        // is the device's own setting. Nothing about the face arrangement reaches the menus.
        assert_eq!(button(96), Some(Button::East));
        assert_eq!(button(97), Some(Button::South));
        assert_eq!(button(23), Some(Button::East), "the centre key confirms too");
    }

    #[test]
    fn in_the_game_a_button_keeps_its_place_like_the_original() {
        // libretro: B bottom (0), A right (8), Y left (1), X top (9). Xbox letters: A bottom, B right, X left, Y top.
        let xbox = |k| retro_bit_on(k, Arrangement::Xbox);
        assert_eq!((xbox(96), xbox(97), xbox(99), xbox(100)), (Some(0), Some(8), Some(1), Some(9)));
        // Nintendo letters: A right, B bottom, X top, Y left.
        let nin = |k| retro_bit_on(k, Arrangement::Nintendo);
        assert_eq!((nin(96), nin(97), nin(99), nin(100)), (Some(8), Some(0), Some(9), Some(1)));
        assert_eq!(retro_bit(96), Some(0), "an unknown pad is read as Android's own convention");
        // The same place gives the same console button, whichever letters the pad prints there.
        assert_eq!(xbox(96), nin(97), "bottom");
        assert_eq!(xbox(97), nin(96), "right");
        assert_eq!(xbox(99), nin(100), "left");
        assert_eq!(xbox(100), nin(99), "top");
    }

    /// In a game every face button keeps the place the original console gives it (libretro A right, B bottom), on the
    /// Odin in both Controller styles and on other pads, from the keys as Android hands them over (`recorded`).
    #[test]
    fn in_the_game_the_right_button_is_the_consoles_a_in_both_odin_styles_and_on_every_pad() {
        use crate::pad::android::recorded::{ODIN, OTHERS};
        for p in ODIN.iter().chain(OTHERS.iter()) {
            let bit = retro_bit_on(p.key, arrangement(p.vendor, p.product));
            let want = if p.place == "right" { 8 } else { 0 };
            assert_eq!(bit, Some(want), "{} ({:04x}:{:04x}) {} button, key {}", p.pad, p.vendor, p.product, p.place, p.key);
        }
    }

    #[test]
    fn the_odin_is_read_by_its_controller_style_device_and_other_pads_by_make() {
        // The Odin's style switch shows another device: 0112 "Xbox Wireless Controller" is Xbox style (flip_button_layout 1),
        // 0111 "Odin Controller" the Odin style (0), which sends BUTTON_A from the right button.
        assert_eq!(arrangement(0x2020, 0x0112), Arrangement::Xbox);
        assert_eq!(arrangement(0x2020, 0x0111), Arrangement::Nintendo);
        // A Switch Pro Controller (057e:2009) has A on the right.
        assert_eq!(arrangement(0x057e, 0x2009), Arrangement::Nintendo);
        assert_eq!(arrangement(0x045e, 0x028e), Arrangement::Xbox);
        assert_eq!(arrangement(0x054c, 0x0ce6), Arrangement::Xbox);
    }

    #[test]
    fn switching_the_odins_controller_style_mid_game_keeps_player_one() {
        // Seen on the Odin 2 Mini (11.11.2026): the style switch removes "Xbox Wireless Controller" and adds "Odin
        // Controller"; the new device took player 2 and the game stopped hearing the pad.
        let odin_style = dev(10, "odin2", "Odin Controller", 0x2020, 0x0111);
        let mut pads = Pads::default();
        pads.set_multiplayer(true);
        pads.roster(vec![odin(8)]);
        assert_eq!(pads.player_of(8), Some(0));
        pads.roster(vec![odin_style.clone()]);
        assert_eq!(pads.player_of(10), Some(0), "still player 1");
        assert_eq!(pads.arrangement_of(10), Arrangement::Nintendo);
        pads.roster(vec![odin(11)]);
        assert_eq!(pads.player_of(11), Some(0));
        assert_eq!(pads.arrangement_of(11), Arrangement::Xbox);
        // And while a second pad plays along it keeps player 2.
        pads.roster(vec![odin(11), blue(12)]);
        pads.roster(vec![blue(12), odin_style]);
        assert_eq!((pads.player_of(10), pads.player_of(12)), (Some(0), Some(1)));
    }

    #[test]
    fn a_pad_keeps_its_seat_when_android_gives_it_another_descriptor() {
        // Android adds a counter to a descriptor that is in use: the same Switch Pro came back as another "device".
        let mut pads = Pads::default();
        pads.set_multiplayer(true);
        pads.roster(vec![odin(3), dev(9, "abc", "Pro Controller", 0x057e, 0x2009)]);
        pads.roster(vec![odin(3), dev(9, "abc-1", "Pro Controller", 0x057e, 0x2009)]);
        assert_eq!(pads.player_of(9), Some(1));
    }

    #[test]
    fn a_second_pad_is_player_two_and_the_handhelds_own_stays_player_one() {
        let mut pads = Pads::default();
        pads.set_multiplayer(true);
        // A Bluetooth pad that Android listed before the Odin's own still does not take player 1.
        pads.roster(vec![blue(9), odin(3)]);
        assert_eq!(pads.player_of(3), Some(0), "the Pocket first");
        assert_eq!(pads.player_of(9), Some(1));
        pads.key(9, SOUTH_BUTTON, true);
        assert_eq!(pads.player(1).0, 1 << 0, "player 2's south button (libretro B)");
        pads.key(9, SOUTH_BUTTON, false);
        assert_eq!(pads.player(1).0, 0);
    }

    #[test]
    fn an_empty_first_roster_is_not_the_first_look() {
        // The game can start before Android has listed any pad: the pads that come after are seated together, the
        // handheld's own first, and are not announced one by one.
        let mut pads = Pads::default();
        pads.set_multiplayer(true);
        assert!(pads.roster(vec![]).is_empty());
        let notes = pads.roster(vec![blue(2), odin(3)]);
        assert!(notes.is_empty());
        assert_eq!((pads.player_of(3), pads.player_of(2)), (Some(0), Some(1)));
    }

    #[test]
    fn a_pad_alone_is_player_one() {
        // A phone with a Bluetooth pad, or a handheld whose own pad is off ("Disconnect" controller style).
        let mut pads = Pads::default();
        pads.set_multiplayer(true);
        pads.roster(vec![blue(7)]);
        assert_eq!(pads.player_of(7), Some(0));
    }

    #[test]
    fn a_game_with_one_port_hears_every_pad_as_player_one() {
        let mut pads = Pads::default();
        pads.set_multiplayer(false);
        pads.roster(vec![odin(3), blue(9)]);
        assert_eq!((pads.player_of(3), pads.player_of(9)), (Some(0), Some(0)));
    }

    #[test]
    fn a_device_nobody_introduced_is_player_one() {
        // The system's Back key, `adb shell input`, a keyboard.
        let mut pads = Pads::default();
        pads.set_multiplayer(true);
        pads.roster(vec![odin(3), blue(9)]);
        assert_eq!(pads.player_of(-1), Some(0));
        assert_eq!(pads.arrangement_of(-1), Arrangement::Xbox);
    }

    #[test]
    fn a_pad_that_goes_and_comes_back_mid_game_is_the_same_player() {
        let mut pads = Pads::default();
        pads.set_multiplayer(true);
        assert!(pads.roster(vec![odin(3), blue(9)]).is_empty(), "the first look is silent");
        pads.key(9, EAST_BUTTON, true);
        assert_eq!(pads.player(1).0, 1 << 8);
        // It is switched off while a button is down: that player has nothing, and a button stays up when it returns.
        let notes = pads.roster(vec![odin(3)]);
        assert_eq!(notes, vec!["8BitDo Pro 2 disconnected (Player 2)".to_string()]);
        pads.release_all();
        assert_eq!(pads.player(1), (0, [0; 4]));
        // A second pad appears meanwhile: it takes the seat nobody had in this game, not the absent pad's.
        let notes = pads.roster(vec![odin(3), blue_b(12)]);
        assert_eq!(notes, vec!["DualSense connected (Player 3)".to_string()]);
        assert_eq!(pads.player_of(12), Some(2));
        // The first one comes back with another device id: Player 2 again.
        let notes = pads.roster(vec![odin(3), blue_b(12), blue(15)]);
        assert_eq!(notes, vec!["8BitDo Pro 2 connected (Player 2)".to_string()]);
        assert_eq!(pads.player_of(15), Some(1));
        assert_eq!(pads.player_of(12), Some(2));
    }

    #[test]
    fn the_pad_a_player_was_holding_is_not_held_by_the_next_one() {
        let mut pads = Pads::default();
        pads.set_multiplayer(true);
        pads.roster(vec![odin(3), blue(9)]);
        pads.key(9, SOUTH_BUTTON, true);
        pads.roster(vec![odin(3)]);
        pads.roster(vec![odin(3), blue_b(12)]);
        assert_eq!(pads.player(1), (0, [0; 4]), "Player 2 has no pad");
        assert_eq!(pads.player(2).0, 0);
        pads.roster(vec![odin(3), blue_b(12), blue(14)]);
        assert_eq!(pads.player(1).0, 0, "the returning pad starts at rest");
    }

    #[test]
    fn a_pad_set_to_nintendo_letters_keeps_its_places_as_player_two() {
        let mut pads = Pads::default();
        pads.set_multiplayer(true);
        let pro = dev(5, "pro", "Pro Controller", 0x057e, 0x2009);
        pads.roster(vec![odin(3), pro]);
        assert_eq!(pads.arrangement_of(5), Arrangement::Nintendo);
        pads.key(5, SOUTH_BUTTON, true);
        assert_eq!(pads.player(1).0, 1 << 8, "BUTTON_A is the right-hand button on this pad: the console's A");
    }

    #[test]
    fn analog_triggers_of_a_second_pad_press_and_let_go_like_the_first() {
        let mut pads = Pads::default();
        pads.set_multiplayer(true);
        pads.roster(vec![odin(3), blue(9)]);
        pads.motion(9, [0.0; 4], [0.0; 2], [0.43, 0.9], false);
        assert_eq!(pads.player(1).0, 1 << 13, "R2 pressed, L2 resting part way in is not");
        pads.motion(9, [0.0; 4], [0.0; 2], [0.0, 0.6], false);
        assert_eq!(pads.player(1).0, 1 << 13, "easing off keeps it held");
        pads.motion(9, [0.0; 4], [0.0; 2], [0.0, 0.2], false);
        assert_eq!(pads.player(1).0, 0);
    }

    #[test]
    fn a_digital_and_an_analog_trigger_together_let_go_when_both_do() {
        // The Odin's "L2/R2 mode: both" sends the key and the axis.
        let mut pads = Pads::default();
        pads.set_multiplayer(true);
        pads.roster(vec![odin(3), blue(9)]);
        pads.key(9, R2_KEY, true);
        pads.motion(9, [0.0; 4], [0.0; 2], [0.0, 1.0], false);
        pads.key(9, R2_KEY, false);
        assert_eq!(pads.player(1).0, 1 << 13, "the axis still holds it");
        pads.motion(9, [0.0; 4], [0.0; 2], [0.0, 0.0], false);
        assert_eq!(pads.player(1).0, 0);
    }

    #[test]
    fn the_hat_is_the_d_pad_and_the_stick_goes_to_the_core() {
        let mut pads = Pads::default();
        pads.set_multiplayer(true);
        pads.roster(vec![odin(3), blue(9)]);
        pads.motion(9, [0.5, -1.0, 0.0, 0.0], [1.0, 0.0], [0.0; 2], false);
        let (bits, sticks) = pads.player(1);
        assert_eq!(bits, 1 << 7, "a console with an analog stick keeps the stick analog: only the hat presses");
        assert_eq!(sticks[1], -32767);
        pads.motion(9, [0.0, -1.0, 0.0, 0.0], [0.0, 0.0], [0.0; 2], true);
        assert_eq!(pads.player(1).0, 1 << 4, "on a console without one the stick is the D-pad");
    }

    #[test]
    fn two_pads_that_look_alike_are_two_players() {
        let mut pads = Pads::default();
        pads.set_multiplayer(true);
        pads.roster(vec![blue(4), blue(6)]);
        assert_eq!((pads.player_of(4), pads.player_of(6)), (Some(0), Some(1)));
    }

    #[test]
    fn a_fifth_pad_waits_and_plays_nobody() {
        let mut pads = Pads::default();
        pads.set_multiplayer(true);
        let list: Vec<Device> = (0..5).map(|i| dev(10 + i, &format!("d{i}"), "Pad", 1, 1)).collect();
        pads.roster(list);
        assert_eq!(pads.player_of(14), None);
        pads.key(14, SOUTH_BUTTON, true);
        assert_eq!((1..4).map(|p| pads.player(p).0).sum::<u16>(), 0);
    }

    #[test]
    fn the_roster_line_from_java_is_read() {
        let d = Device::parse("8\tabc123\tXbox Wireless Controller\t8224\t274").unwrap();
        assert_eq!((d.id, d.vendor, d.product, d.name.as_str()), (8, 0x2020, 0x0112, "Xbox Wireless Controller"));
        assert!(Device::parse("8\tabc").is_none());
        assert_eq!(d.vibrator, None, "a line without the vibrator field");
        assert_eq!(Device::parse("8\tabc\tretrogame_joypad\t1\t1\t0").unwrap().vibrator, Some(false));
        assert_eq!(Device::parse("8\tabc\tDualSense\t1356\t3302\t1").unwrap().vibrator, Some(true));
    }

    /// Settings › Controls › Buttons › Game buttons: a handheld whose own switch makes its right button send Android's A
    /// (Retroid's, Anbernic's "Nintendo") played SNES with A and B swapped: every pad but the Odin and Nintendo's was taken
    /// as Xbox-lettered (an Android analysis 02.12.2026). With Nintendo chosen the right button is the console's A, an Xbox
    /// or PlayStation pad beside it keeps its places, and a change reaches the pads already connected.
    #[test]
    fn game_buttons_put_a_handheld_pad_s_a_where_its_switch_says() {
        // Android's BUTTON_A on a pad whose maker's id says nothing (an Anbernic's retrogame_joypad, a Retroid's own pad).
        let anbernic = dev(4, "rg", "retrogame_joypad", 0x0001, 0x0001);
        let xbox = dev(9, "xb", "Xbox Wireless Controller", 0x045e, 0x0b13);
        let pressed = |pads: &Pads, id: i32| retro_bit_on(96, pads.arrangement_of(id));
        let mut pads = Pads::default();
        pads.roster(vec![anbernic.clone(), xbox.clone()]);
        assert_eq!(pressed(&pads, 4), Some(0), "Auto: Android's A is the bottom button, the console's B");
        pads.set_game_buttons(GameButtons::Nintendo);
        assert_eq!(pressed(&pads, 4), Some(8), "Nintendo: Android's A is the right button, the console's A");
        assert_eq!(pressed(&pads, 9), Some(0), "an Xbox pad keeps its places");
        // A roster that changes later keeps the choice.
        pads.roster(vec![anbernic.clone(), xbox.clone(), dev(12, "ps", "DualSense", 0x054c, 0x0ce6)]);
        assert_eq!(pressed(&pads, 4), Some(8));
        assert_eq!(pressed(&pads, 12), Some(0), "a PlayStation pad keeps its places");
        // Xbox chosen on an Odin in Odin style (its id says Nintendo): the choice wins.
        let mut odin_style = Pads::default();
        odin_style.set_game_buttons(GameButtons::Xbox);
        odin_style.roster(vec![dev(10, "odin2", "Odin Controller", 0x2020, 0x0111)]);
        assert_eq!(odin_style.arrangement_of(10), Arrangement::Xbox);
        // A press before the first roster (the handheld's own pad at the game's start) follows the choice too.
        let mut early = Pads::default();
        early.set_game_buttons(GameButtons::Nintendo);
        assert_eq!(retro_bit_on(96, early.arrangement_of(4)), Some(8), "no roster yet: the choice");
        assert_eq!(Pads::default().arrangement_of(4), Arrangement::Xbox, "Auto, no roster: Xbox as before");
        // A player 2 holding A while the choice changes: the face buttons are let go, nothing stays held.
        let mut two = Pads::default();
        two.set_multiplayer(true);
        two.roster(vec![dev(1, "own", "retrogame_joypad", 0x0001, 0x0001), dev(2, "p2", "Gamepad", 0x2dc8, 0x3106)]);
        two.key(2, 96, true);
        assert_ne!(two.player(1).0, 0, "held");
        two.set_game_buttons(GameButtons::Nintendo);
        assert_eq!(two.player(1).0, 0, "let go on the change");
        two.key(2, 96, false);
        assert_eq!(two.player(1).0, 0);
        // settings.json without the key, or with one it doesn't know: Auto.
        assert_eq!(serde_json::from_str::<crate::settings::Settings>("{}").unwrap().game_buttons, GameButtons::Auto);
        assert_eq!(serde_json::from_str::<crate::settings::Settings>(r#"{"game_buttons":"sideways"}"#).unwrap().game_buttons, GameButtons::Auto);
        // The row's values go round both ways; settings.json's spelling.
        assert_eq!(GameButtons::Auto.step(true), GameButtons::Xbox);
        assert_eq!(GameButtons::Auto.step(false), GameButtons::Nintendo);
        assert_eq!(serde_json::to_string(&GameButtons::Nintendo).unwrap(), "\"nintendo\"");
        assert_eq!(serde_json::from_str::<GameButtons>("\"xbox\"").unwrap(), GameButtons::Xbox);
    }

    /// Each player's rumble goes to their own pad, as Linux's `players` seats it: player 1 to the seated pad (the
    /// handheld's motor while no pad is there: touch), the others to theirs in a game for several, nobody without one.
    #[test]
    fn every_player_rumbles_their_own_pad() {
        use crate::rumble::Target;
        let mut pads = Pads::default();
        assert_eq!(pads.rumble_targets(), [Target::Motor, Target::None, Target::None, Target::None], "touch: the handheld's motor");
        pads.set_multiplayer(true);
        pads.roster(vec![odin(8), dev(21, "bt", "Pro Controller", 0x057e, 0x2009)]);
        assert_eq!(pads.rumble_targets(), [Target::Motor, Target::Node("21".into()), Target::None, Target::None], "the Odin's pad: the handheld's motor");
        // The Mini V2's own pad (2022:3002, an "external" USB device to Android) has no vibrator: the handheld's motor.
        let mut mini = Pads::default();
        mini.roster(vec![dev(8, "mini", "Xbox Wireless Controller", 0x2022, 0x3002)]);
        assert_eq!(mini.rumble_targets()[0], Target::Motor, "the Mini V2's pad");
        pads.set_multiplayer(false);
        assert_eq!(pads.rumble_targets()[1], Target::None, "one port: only player 1 rumbles");
        // Any other handheld's own pad (an Anbernic's, a Retroid's other than the Mini V2): no vibrator of its own, so
        // player 1's rumble goes to the handheld's motor. It got none before (an Android analysis 02.12.2026).
        let mut rg = Pads::default();
        rg.set_multiplayer(true);
        let own = Device { vibrator: Some(false), ..dev(4, "rg", "retrogame_joypad", 0x0001, 0x0001) };
        let ds = Device { vibrator: Some(true), ..dev(12, "ps", "DualSense", 0x054c, 0x0ce6) };
        let plain = Device { vibrator: Some(false), ..dev(14, "bt", "Gamepad", 0x2dc8, 0x3106) };
        rg.roster(vec![own.clone(), ds.clone(), plain]);
        assert_eq!(rg.rumble_targets()[..3], [Target::Motor, Target::Node("12".into()), Target::None], "player 2: their pad; player 3's has no vibrator");
        // A Bluetooth pad seated first, the Odin's own pad second: player 2 doesn't shake the handheld in player 1's hands.
        let mut bt_first = Pads::default();
        bt_first.set_multiplayer(true);
        bt_first.roster(vec![Device { vibrator: Some(true), ..dev(2, "ds", "DualSense", 0x054c, 0x0ce6) }]);
        bt_first.roster(vec![Device { vibrator: Some(true), ..dev(2, "ds", "DualSense", 0x054c, 0x0ce6) }, odin(8)]);
        assert_eq!(bt_first.rumble_targets()[..2], [Target::Node("2".into()), Target::None], "{:?}", bt_first.rumble_targets());
        let mut pad_first = Pads::default();
        pad_first.roster(vec![ds]);
        assert_eq!(pad_first.rumble_targets()[0], Target::Node("12".into()), "a pad with a vibrator rumbles itself");
    }

    /// A gamepad plays (the touch controls hidden): a single touch does nothing, a double tap brings the controls back, a
    /// press on the DS's touch screen is the stylus's and never half of a double tap.
    #[test]
    fn with_a_gamepad_only_a_double_tap_brings_the_touch_controls_back() {
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        // One finger's tap: down, then up.
        let tap = |r: &mut TouchReveal, ms: u64, x: f32, y: f32, ds: bool| {
            let out = r.press(at(ms), 0, x, y, ds);
            r.lift(0);
            out
        };
        let mut reveal = TouchReveal::default();
        assert_eq!(tap(&mut reveal, 0, 500.0, 500.0, false), HiddenTouch::Nothing, "a single stray touch");
        assert_eq!(tap(&mut reveal, 250, 520.0, 490.0, false), HiddenTouch::Reveal, "a double tap");
        // Too slow, too far apart: two single touches.
        assert_eq!(tap(&mut reveal, 1000, 500.0, 500.0, false), HiddenTouch::Nothing);
        assert_eq!(tap(&mut reveal, 1500, 500.0, 500.0, false), HiddenTouch::Nothing, "500 ms later");
        assert_eq!(tap(&mut reveal, 1600, 900.0, 500.0, false), HiddenTouch::Nothing, "a hand's width away");
        // A third tap after a reveal starts over.
        let mut reveal = TouchReveal::default();
        tap(&mut reveal, 0, 10.0, 10.0, false);
        assert_eq!(tap(&mut reveal, 100, 10.0, 10.0, false), HiddenTouch::Reveal);
        assert_eq!(tap(&mut reveal, 200, 10.0, 10.0, false), HiddenTouch::Nothing);
        // The DS stylus taps away and never reveals, however fast.
        let mut ds = TouchReveal::default();
        for i in 0..6 {
            assert_eq!(tap(&mut ds, i * 80, 700.0, 800.0, true), HiddenTouch::Stylus);
        }
        tap(&mut ds, 1000, 700.0, 200.0, false);
        assert_eq!(tap(&mut ds, 1100, 700.0, 800.0, true), HiddenTouch::Stylus, "a tap off the touch screen then a stylus tap");
        assert_eq!(tap(&mut ds, 1200, 700.0, 200.0, false), HiddenTouch::Nothing);
        // Two fingers down together (a palm, a grip) are no double tap, nor is a second finger while the first rests,
        // also one that went down while the controls were still shown (`down` without `press`).
        let mut resting = TouchReveal::default();
        resting.down(7);
        assert_eq!(tap(&mut resting, 0, 500.0, 500.0, false), HiddenTouch::Nothing);
        assert_eq!(tap(&mut resting, 100, 500.0, 500.0, false), HiddenTouch::Nothing, "finger 7 rests on the screen");
        resting.lift(7);
        tap(&mut resting, 200, 500.0, 500.0, false);
        assert_eq!(tap(&mut resting, 300, 500.0, 500.0, false), HiddenTouch::Reveal, "alone again");
        let mut two = TouchReveal::default();
        assert_eq!(two.press(at(0), 1, 500.0, 500.0, false), HiddenTouch::Nothing);
        assert_eq!(two.press(at(100), 2, 510.0, 500.0, false), HiddenTouch::Nothing, "the first finger is still down");
        two.lift(2);
        assert_eq!(two.press(at(200), 3, 505.0, 500.0, false), HiddenTouch::Nothing, "finger 1 still rests");
        two.lift(1);
        two.lift(3);
        // A cancelled touch is no first tap.
        let mut cancelled = TouchReveal::default();
        cancelled.press(at(0), 1, 500.0, 500.0, false);
        cancelled.cancel();
        assert_eq!(tap(&mut cancelled, 100, 500.0, 500.0, false), HiddenTouch::Nothing);
    }

    /// The player (`android/player/src/player.rs`) holds to it: with the touch controls hidden a press asks `TouchReveal`, and only
    /// its Reveal changes the input mode; the DS's stylus is reached without the controls coming up; bringing the touch
    /// controls back (or Android cancelling the touches) never lets go of the gamepad's held buttons. On 0.8.2 any touch
    /// called `input_mode(true)`, which cleared `buttons`, `held` and the sticks and swallowed the DS stylus's first tap.
    #[test]
    fn a_touch_never_lets_go_of_the_gamepads_held_buttons() {
        let player = include_str!("../android/player/src/player.rs");
        let body = |start: &str| {
            let at = player.find(start).unwrap_or_else(|| panic!("{start}"));
            let rest = &player[at..];
            rest[..rest.find("\n    }\n").expect("its end")].to_string()
        };
        let touch = body("    fn touch(&mut self, id: i32, x: f32, y: f32, phase: i32) -> bool {");
        let hidden = touch.find("if phase == 0 && !self.touch_visible").expect("the hidden-controls branch");
        let branch = &touch[hidden..];
        let branch = &branch[..branch.find("\n        }\n").unwrap()];
        assert!(branch.contains(".touch_reveal.press("), "a press with hidden controls asks TouchReveal:\n{branch}");
        // Every lift and cancel reaches TouchReveal before anything can return (a swallowed finger's lift too).
        // Every press, lift and cancel reaches TouchReveal before anything can return (shown controls and menus too).
        let first_return = touch.find("return").unwrap();
        for counted in ["self.touch_reveal.down(id)", "self.touch_reveal.lift(id)"] {
            assert!(touch.find(counted).expect(counted) < first_return, "{counted} before the first return");
        }
        assert!(touch[touch.find("if phase == 3 {").unwrap()..].contains("self.touch_reveal.cancel()"));
        assert_eq!(branch.matches("self.input_mode(true)").count(), 1, "only the Reveal shows the controls:\n{branch}");
        let reveal = branch.find("HiddenTouch::Reveal").unwrap();
        assert!(branch[reveal..].find("self.input_mode(true)").unwrap() < branch[reveal..].find("HiddenTouch::Nothing").unwrap(), "inside Reveal's arm");
        assert!(branch.contains("HiddenTouch::Stylus => {}"), "the DS stylus goes on to the stylus below");
        assert!(touch[hidden..].find("self.stylus.event(").is_some(), "the stylus comes after the hidden-controls branch");
        // Hidden controls press nothing, whatever their last paint left in `controls` and `dpad`.
        assert!(touch.contains("let control_bits = if self.touch_visible { self.bits_at(x, y) } else { 0 };"));
        // What a touch path clears: the fingers' state, never the pad's.
        let pad_state = ["self.buttons = 0", "self.stick_buttons = 0", "self.held = Default::default()", "self.pulses = 0"];
        let release = body("    fn release_touch(&mut self) {");
        let cancel = &touch[touch.find("if phase == 3 {").unwrap()..];
        let cancel = &cancel[..cancel.find("return ").unwrap()];
        for state in pad_state {
            assert!(!release.contains(state), "release_touch clears {state}");
            assert!(!cancel.contains(state), "a cancelled touch clears {state}");
        }
        let mode = body("    fn input_mode(&mut self, touch: bool) {");
        let to_pad = &mode[mode.find("if !touch {").expect("pad state cleared only when the pad takes over")..];
        for state in pad_state {
            assert!(to_pad.contains(state), "the pad taking over starts from nothing held ({state})");
            assert_eq!(mode.matches(state).count(), 1, "{state} cleared only when the pad takes over");
        }
    }

    /// The player says "a gamepad plays" only for a real one: a virtual device (the system's key injector) would hide the
    /// touch controls on a phone without buttons.
    #[test]
    fn the_player_counts_no_virtual_device_as_a_gamepad() {
        let java = include_str!("../android/java/xyz/pocketui/app/PlayerActivity.java");
        let has = &java[java.find("public String hasGamepad(){").expect("hasGamepad")..];
        let has = &has[..has.find("return \"false\";").unwrap()];
        assert!(has.contains("device.isVirtual()"), "hasGamepad skips virtual devices:\n{has}");
    }

    /// The player sends the rumble the Linux way (`rumble::environment` for the cores, the strength from Rumble's row, the
    /// players' targets), and the Activity has a vibrator to send it to.
    #[test]
    fn the_player_rumbles_through_linux_s_rumble() {
        let player = include_str!("../android/player/src/player.rs");
        for wired in ["pocket_ui::rumble::set_strength(", "pocket_ui::rumble::set_targets(p.pads.rumble_targets())", "pocket_ui::rumble::stop()"] {
            assert!(player.contains(wired), "player.rs lacks {wired}");
        }
        assert!(include_str!("../android/java/xyz/pocketui/app/PlayerActivity.java").contains("public String rumble(String target,String magnitude,String ms)"));
        assert!(include_str!("../android/AndroidManifest.xml").contains("android.permission.VIBRATE"));
        assert!(include_str!("android_modules.rs").contains("pub mod rumble;"), "Linux's rumble, not a stub");
    }

    #[test]
    fn android_dock_mode_promotes_external_controller_to_p1_with_zero_lockout_fallback() {
        // Parse column 7 (`external`: 1 or 0).
        let parsed_builtin = Device::parse("4\trg\tretrogame_joypad\t1\t1\t0\t0").unwrap();
        assert_eq!(parsed_builtin.external, Some(false));
        assert!(parsed_builtin.is_builtin_pad());
        let parsed_ext = Device::parse("12\tds\tDualSense Wireless Controller\t1356\t3302\t1\t1").unwrap();
        assert_eq!(parsed_ext.external, Some(true));
        assert!(!parsed_ext.is_builtin_pad());
        // Retroid Pocket Mini V2 internal USB pad (2022:3002) stays built-in even when Android flags external=1.
        let mini_v2 = Device::parse("8\tmini\tXbox Wireless Controller\t8226\t12290\t0\t1").unwrap();
        assert!(mini_v2.is_builtin_pad());

        // Start docked with ONLY built-in pad -> built-in MUST stay P1 (Zero-Lockout!).
        let mut pads = Pads::default();
        pads.set_multiplayer(true);
        pads.set_dock_external_p1(true);
        pads.roster(vec![parsed_builtin.clone()]);
        assert_eq!(pads.player_of(4), Some(0), "Zero-Lockout: built-in stays P1 when no external pad is connected");

        // Turn on BT DualSense while docked -> immediately promoted to P1, built-in moves to P2!
        let notes = pads.roster(vec![parsed_builtin.clone(), parsed_ext.clone()]);
        assert_eq!(pads.player_of(12), Some(0), "external BT pad takes P1 while docked");
        assert_eq!(pads.player_of(4), Some(1), "built-in pad moves behind external pad");
        assert_eq!(notes, vec!["DualSense is now Player 1 (TV mode)".to_string()]);

        // Connect a second external pad -> external pads hold P1 & P2, built-in moves to P3.
        let ext2 = Device { external: Some(true), ..blue(15) };
        pads.roster(vec![parsed_builtin.clone(), parsed_ext.clone(), ext2.clone()]);
        assert_eq!((pads.player_of(12), pads.player_of(15), pads.player_of(4)), (Some(0), Some(1), Some(2)));

        // Both BT pads turn off -> built-in IMMEDIATELY recovers P1 (Zero-Lockout!).
        pads.roster(vec![parsed_builtin.clone()]);
        assert_eq!(pads.player_of(4), Some(0), "Zero-Lockout recovery when external pads disconnect");

        // Reconnect DualSense, then undock (`set_dock_external_p1(false)`) -> built-in returns to P1!
        pads.roster(vec![odin(3), parsed_ext.clone()]);
        assert_eq!(pads.player_of(12), Some(0));
        pads.set_dock_external_p1(false);
        assert_eq!(pads.player_of(3), Some(0), "undock restores handheld built-in as P1");
        assert_eq!(pads.player_of(12), Some(1));
    }
}
