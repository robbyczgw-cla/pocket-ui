//! DS actions shared by the Linux and Android players. Action ids are menu targets,
//! never RetroPad bits. The resulting right stick, R2 touch and R3 layout button
//! are the input contract of the shipped melonDS DS core.
//! The layout button: a short press swaps the two screens (`swap_options`), held it
//! presses R3 and the core shows its next layout.
use std::time::{Duration, Instant};
use crate::controls::Mapping;

pub const STYLUS: u8 = 16;
pub const LAYOUT: u8 = 17;
/// Both players already translate this RetroPad target, including remaps.
pub const MIC: u8 = 14;
pub const ACTIONS: [(u8, &str, &str); 3] = [
    (MIC, "l3", "Blow into mic"),
    (STYLUS, "ds_stylus", "Stylus mode"),
    (LAYOUT, "ds_layout", "Screen layout"),
];
const DPAD: u16 = 0xf0;
/// Held this long, the layout button is the old "next layout"; let go earlier, it swaps the screens.
pub const LAYOUT_HOLD: Duration = Duration::from_millis(400);
/// melonDS DS reads up to this many `melonds_screen_layoutN` options.
const MELONDS_LAYOUTS: usize = 8;

/// Replace a core's raw L3 description and fill in missing actions on both platforms.
pub fn add_targets(targets: &mut Vec<crate::controls::Target>) {
    for (id, _, label) in ACTIONS {
        if let Some(t) = targets.iter_mut().find(|t| t.id == id) {
            t.label = label.into();
        } else {
            targets.push(crate::controls::Target { id, label: label.into() });
        }
    }
}

pub fn name(id: u8) -> Option<&'static str> {
    ACTIONS.iter().find(|a| a.0 == id).map(|a| a.2)
}

#[derive(Default, Clone, Copy, Debug)]
pub struct Pad {
    pub stylus: bool,
    previous: u16,
    blocked: u16,
    /// When the layout button went down (a fresh press, not one held over from a menu).
    layout_down: Option<Instant>,
    /// R3 went to the core during this hold of the layout button.
    cycled: bool,
    /// Frames R3 is still owed: a hold whose last frame came before `LAYOUT_HOLD` and whose release came after it
    /// had no frame to send R3 in (`apply_at`).
    owed: u8,
}

/// Frames a late R3 is held for: the core sees a press only in a frame it emulates.
const LATE_R3_FRAMES: u8 = 2;

/// Which button the Controls page names for each target (`controls::physical_label`), for [`layout_help`].
pub fn layout_help(mapping: &Mapping, label: impl Fn(u8) -> &'static str) -> String {
    layout_help_for(mapping, label, false)
}

/// Honest Screen layout help for single-screen DS (`split == false`) or dual-screen split (`split == true`).
/// While split across two displays, R3 and held layout cycling are disabled (`ds_dual::SplitButtons`), so neither
/// holding nor R3 is ever promised there.
pub fn layout_help_for(mapping: &Mapping, label: impl Fn(u8) -> &'static str, split: bool) -> String {
    let bound: Vec<&str> = mapping.target.iter().enumerate().filter(|(_, t)| **t == Some(LAYOUT)).map(|(i, _)| label(i as u8)).collect();
    if split {
        return if bound.is_empty() {
            "Screen layout has no button. Use Swap screens in the pause menu, or assign Screen layout to a button.".into()
        } else {
            format!("Screen layout is on {}: tap to swap the two displays, or use Swap screens in the pause menu.", bound.join(" + "))
        };
    }
    if bound.is_empty() {
        // Handhelds with sticks: R3 goes to the core, whose next layout it shows.
        let r3 = mapping.target.iter().position(|t| *t == Some(15)).map(|i| label(i as u8));
        match r3 {
            Some(r3) => format!("Screen layout has no button: {r3} shows the next layout. Give a button Screen layout to swap the screens with a tap."),
            None => "Screen layout has no button. Give a button Screen layout to swap the screens with a tap.".into(),
        }
    } else {
        format!("Screen layout is on {}: tap to swap the screens, hold to show the next layout.", bound.join(" + "))
    }
}

pub struct Frame {
    pub raw: u16,
    pub buttons: u16,
    pub axes: [i16; 4],
    pub changed: Option<bool>,
    /// The layout button was tapped: swap the screens (`swap_options`).
    pub swap: bool,
}

impl Frame {
    /// The buttons as they are, no DS action (other systems, a held HOME, the pause menu).
    pub fn plain(raw: u16, axes: [i16; 4]) -> Frame {
        Frame { raw, buttons: 0, axes, changed: None, swap: false }
    }
}

/// The same layout with the two screens the other way round; `None` where there is no such twin.
fn swapped(layout: &str) -> Option<&'static str> {
    Some(match layout {
        "top-bottom" => "bottom-top",
        "bottom-top" => "top-bottom",
        "left-right" => "right-left",
        "right-left" => "left-right",
        "top" => "bottom",
        "bottom" => "top",
        "hybrid-top" => "hybrid-bottom",
        "hybrid-bottom" => "hybrid-top",
        _ => return None,
    })
}

/// The core options that swap the two DS screens, for the core's current `option` values. DSperate keeps its
/// current layout in `dsperate_screen_layout` (it writes it there when R3 cycles); melonDS DS keeps only an index
/// into `melonds_screen_layout1..N`, so every entry is turned round and the index then shows the swapped twin.
/// Cycling with a held button afterwards goes through the swapped arrangements.
pub fn swap_options(option: impl Fn(&str) -> Option<String>) -> Vec<(String, &'static str)> {
    let keys = std::iter::once("dsperate_screen_layout".to_string())
        .chain((1..=MELONDS_LAYOUTS).map(|i| format!("melonds_screen_layout{i}")));
    keys.filter_map(|k| { let to = swapped(&option(&k)?)?; Some((k, to)) }).collect()
}

impl Pad {
    /// A shortcut/pause must not turn a held menu button into a fresh DS action.
    pub fn suppress(&mut self, raw: u16) {
        self.previous = raw;
        self.blocked |= raw;
        // A layout press that went into a menu neither swaps nor cycles when it is let go there.
        self.layout_down = None;
        self.owed = 0;
    }

    pub fn apply(&mut self, system: &str, mapping: &Mapping, raw: u16, axes: [i16; 4]) -> Frame {
        self.apply_at_in(system, mapping, raw, axes, Instant::now(), false)
    }

    pub fn apply_in(&mut self, system: &str, mapping: &Mapping, raw: u16, axes: [i16; 4], split: bool) -> Frame {
        self.apply_at_in(system, mapping, raw, axes, Instant::now(), split)
    }

    pub fn apply_at(&mut self, system: &str, mapping: &Mapping, raw: u16, axes: [i16; 4], now: Instant) -> Frame {
        self.apply_at_in(system, mapping, raw, axes, now, false)
    }

    /// Processes DS actions (`STYLUS`, `LAYOUT`). On one display (`split == false`), tapping `LAYOUT` swaps the
    /// screens and holding past `LAYOUT_HOLD` emits `R3` to cycle layouts. While split over two displays
    /// (`split == true`), there is no core layout cycle and no `R3`: any fresh press of `LAYOUT` swaps once cleanly.
    pub fn apply_at_in(&mut self, system: &str, mapping: &Mapping, raw: u16, axes: [i16; 4], now: Instant, split: bool) -> Frame {
        let mut f = Frame::plain(raw, axes);
        if system != "nds" { return f; }
        let sources = |target| mapping.target.iter().enumerate().fold(0u16, |mask, (i, t)|
            mask | if *t == Some(target) { 1 << i } else { 0 });
        self.blocked &= raw;
        let edge = raw & !self.previous & !self.blocked;
        self.previous = raw;
        let tap = sources(8);
        if edge & sources(STYLUS) != 0 {
            self.stylus = !self.stylus;
            f.changed = Some(self.stylus);
            // Require release in both directions: neither moving nor touching the
            // stylus, nor walking in the game, starts with an already held button.
            self.blocked |= raw & (DPAD | tap);
        }
        if split {
            self.layout_down = None;
            self.cycled = false;
            self.owed = 0;
            if edge & sources(LAYOUT) != 0 {
                f.swap = true;
            }
        } else {
            // Tapped: the player swaps the screens. Held: R3 from LAYOUT_HOLD until it is
            // let go, so the core detects the press, just as for a physical R3; a display
            // tick without an emulated frame must not consume it.
            let layout = raw & !self.blocked & sources(LAYOUT) != 0;
            if self.owed > 0 {
                self.owed -= 1;
                f.buttons |= 1 << 15;
            }
            match self.layout_down {
                None if layout => (self.layout_down, self.cycled) = (Some(now), false),
                Some(down) if layout => if now.duration_since(down) >= LAYOUT_HOLD {
                    f.buttons |= 1 << 15;
                    self.cycled = true;
                },
                Some(down) => {
                    let held = now.duration_since(down) >= LAYOUT_HOLD;
                    f.swap = !held;
                    // Held past LAYOUT_HOLD, but its last frame came just before it and the release just after: R3 now,
                    // for a few frames, so the hold still shows the next layout instead of doing nothing.
                    if held && !self.cycled {
                        f.buttons |= 1 << 15;
                        self.owed = LATE_R3_FRAMES - 1;
                    }
                    self.layout_down = None;
                }
                None => {}
            }
        }
        f.raw &= !self.blocked;
        if self.stylus {
            let held = f.raw;
            f.raw &= !(DPAD | tap);
            let x = ((held >> 7) & 1) as i32 - ((held >> 6) & 1) as i32;
            let y = ((held >> 5) & 1) as i32 - ((held >> 4) & 1) as i32;
            if x != 0 || y != 0 {
                let size = if x != 0 && y != 0 { 23170 } else { 32767 };
                f.axes[2] = (x * size) as i16;
                f.axes[3] = (y * size) as i16;
            }
            if held & tap != 0 { f.buttons |= 1 << 13; }
        }
        f
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn frame(p: &mut Pad, m: &Mapping, raw: u16) -> Frame { p.apply("nds", m, raw, [0; 4]) }

    #[test]
    fn ds_actions_are_edges_and_stylus_never_walks_or_presses_a() {
        let m = Mapping::defaults_on("nds", false);
        let mut p = Pad::default();
        assert_eq!(frame(&mut p, &m, 1 << 12).changed, Some(true));
        assert_eq!(frame(&mut p, &m, 1 << 12).changed, None);
        frame(&mut p, &m, 0);
        let f = frame(&mut p, &m, (1 << 7) | (1 << 8));
        assert_eq!(m.translate(f.raw) | f.buttons, 1 << 13);
        assert_eq!(f.axes, [0, 0, 32767, 0]);
        let t = Instant::now();
        assert_eq!(p.apply_at("nds", &m, 1 << 13, [0; 4], t).buttons, 0);
        let f = p.apply_at("nds", &m, 1 << 13, [0; 4], t + LAYOUT_HOLD);
        assert_eq!(f.buttons, 1 << 15);
        assert_eq!(p.apply_at("nds", &m, 1 << 13, [0; 4], t + 2 * LAYOUT_HOLD).buttons, 1 << 15);
        let f = p.apply_at("nds", &m, 0, [0; 4], t + 2 * LAYOUT_HOLD);
        assert_eq!((f.buttons, f.swap), (0, false));
        frame(&mut p, &m, 0);
        assert_eq!(frame(&mut p, &m, 1 << 12).changed, Some(false));
        let f = frame(&mut p, &m, 1 << 8);
        assert_eq!(m.translate(f.raw), 1 << 8);
    }

    #[test]
    fn switching_requires_release_and_remapped_actions_and_a_work() {
        let mut m = Mapping::defaults_on("nds", false);
        m.assign(2, Some(STYLUS));
        m.assign(9, Some(LAYOUT));
        m.assign(0, Some(8));
        let mut p = Pad::default();
        let f = frame(&mut p, &m, (1 << 2) | (1 << 7) | 1);
        assert_eq!(f.changed, Some(true));
        assert_eq!((f.raw & ((1 << 7) | 1), f.buttons, f.axes), (0, 0, [0; 4]));
        frame(&mut p, &m, 0);
        assert_eq!(frame(&mut p, &m, 1).buttons, 1 << 13);
        let t = Instant::now();
        p.apply_at("nds", &m, 1 << 9, [0; 4], t);
        assert_eq!(p.apply_at("nds", &m, 1 << 9, [0; 4], t + LAYOUT_HOLD).buttons, 1 << 15);
        assert!(!p.apply_at("nds", &m, 0, [0; 4], t + LAYOUT_HOLD).swap);
        p.suppress(1 << 2);
        assert_eq!(frame(&mut p, &m, 1 << 2).changed, None);
    }

    #[test]
    fn a_tap_on_layout_swaps_the_screens_and_a_hold_shows_the_next_layout() {
        let m = Mapping::defaults_on("nds", false);
        let r2 = 1 << 13;
        let mut p = Pad::default();
        let t = Instant::now();
        let ms = |n: u64| t + Duration::from_millis(n);
        // A tap: no R3 for the core, the player swaps once, on the release.
        for (raw, at) in [(r2, 0), (r2, 150)] {
            let f = p.apply_at("nds", &m, raw, [0; 4], ms(at));
            assert_eq!((f.buttons, f.swap), (0, false));
        }
        let f = p.apply_at("nds", &m, 0, [0; 4], ms(200));
        assert_eq!((f.buttons, f.swap), (0, true));
        assert!(!p.apply_at("nds", &m, 0, [0; 4], ms(210)).swap, "one tap swaps once");
        // Android's press too short for a frame (one tick held) is a tap too.
        p.apply_at("nds", &m, r2, [0; 4], ms(300));
        assert!(p.apply_at("nds", &m, 0, [0; 4], ms(316)).swap);
        // Held: R3 from LAYOUT_HOLD until let go (the core's own edge cycles once), no swap.
        p.apply_at("nds", &m, r2, [0; 4], ms(1000));
        assert_eq!(p.apply_at("nds", &m, r2, [0; 4], ms(1399)).buttons, 0);
        assert_eq!(p.apply_at("nds", &m, r2, [0; 4], ms(1400)).buttons, 1 << 15);
        let f = p.apply_at("nds", &m, 0, [0; 4], ms(1600));
        assert_eq!((f.buttons, f.swap), (0, false));
        // A press that went into the pause menu does nothing when it is let go after it.
        p.apply_at("nds", &m, r2, [0; 4], ms(2000));
        p.suppress(r2);
        assert!(!p.apply_at("nds", &m, 0, [0; 4], ms(2100)).swap);
        // Remapped: the action swaps, R2 no longer does.
        let mut m2 = m;
        m2.assign(13, None);
        m2.assign(9, Some(LAYOUT));
        p.apply_at("nds", &m2, r2, [0; 4], ms(3000));
        assert!(!p.apply_at("nds", &m2, 0, [0; 4], ms(3050)).swap);
        p.apply_at("nds", &m2, 1 << 9, [0; 4], ms(3100));
        assert!(p.apply_at("nds", &m2, 0, [0; 4], ms(3150)).swap);
        // Other systems never swap.
        p.apply_at("snes", &m, r2, [0; 4], ms(4000));
        assert!(!p.apply_at("snes", &m, 0, [0; 4], ms(4050)).swap);
    }

    #[test]
    fn swapping_turns_round_the_current_layout_of_both_cores() {
        use std::collections::HashMap;
        let opts = |pairs: &[(&str, &str)]| -> HashMap<String, String> { pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect() };
        let swap = |o: &HashMap<String, String>| swap_options(|k| o.get(k).cloned());
        // DSperate: its one current layout, both ways, and the single screens.
        for (from, to) in [("top-bottom", "bottom-top"), ("bottom-top", "top-bottom"), ("left-right", "right-left"),
                           ("right-left", "left-right"), ("top", "bottom"), ("bottom", "top")] {
            assert_eq!(swap(&opts(&[("dsperate_screen_layout", from)])), vec![("dsperate_screen_layout".to_string(), to)]);
        }
        // melonDS DS (pocket-ui's four layouts): every entry, so the core's index shows the twin.
        let melon = opts(&[("melonds_number_of_screen_layouts", "4"), ("melonds_screen_layout1", "top-bottom"),
                           ("melonds_screen_layout2", "left-right"), ("melonds_screen_layout3", "top"), ("melonds_screen_layout4", "bottom")]);
        let got = swap(&melon);
        assert_eq!(got, vec![("melonds_screen_layout1".to_string(), "bottom-top"), ("melonds_screen_layout2".to_string(), "right-left"),
                             ("melonds_screen_layout3".to_string(), "bottom"), ("melonds_screen_layout4".to_string(), "top")]);
        // Swapped twice is the start again; touch still finds the bottom screen of the swapped layout.
        let mut once = melon.clone();
        for (k, v) in &got { once.insert(k.clone(), v.to_string()); }
        let mut twice = once.clone();
        for (k, v) in swap(&once) { twice.insert(k, v.to_string()); }
        assert_eq!(twice, melon);
        let layouts: Vec<&str> = (1..=4).map(|i| once[&format!("melonds_screen_layout{i}")].as_str()).collect();
        assert!(matches!(crate::touch::nds_bottom(256, 384, &layouts), crate::touch::Bottom::Screen(p) if p.y == 0.0));
        // A layout without a twin (rotated) and a core without these options: nothing changes.
        assert!(swap(&opts(&[("melonds_screen_layout1", "rotate-left")])).is_empty());
        assert!(swap(&opts(&[("snes9x_overclock", "on")])).is_empty());
    }

    #[test]
    fn other_systems_and_real_analog_sticks_are_unchanged() {
        let m = Mapping::defaults_on("snes", false);
        let mut p = Pad::default();
        let f = p.apply("snes", &m, 0xffff, [1, 2, 3, 4]);
        assert_eq!((f.raw, f.buttons, f.axes, f.changed), (0xffff, 0, [1, 2, 3, 4], None));
        let m = Mapping::defaults_on("nds", true);
        assert_eq!(frame(&mut p, &m, 1 << 12).changed, None, "a pad with sticks keeps its old L2");
    }
    #[test]
    fn ds_mic_is_remappable_even_when_the_core_does_not_name_it() {
        use crate::controls::{ControlsPage, Described, targets_for, MENU_ORDER};
        for desc in [vec![Described { id: 8, label: "A".into() }], vec![Described { id: 14, label: "Microphone".into() }]] {
            let linux = targets_for("nds", &desc);
            let android = crate::controls_card::console_targets("nds", &crate::controls::targets_from(&desc));
            for targets in [linux, android] {
                assert_eq!(targets.iter().filter(|t| t.id == MIC).count(), 1);
                let mut page = ControlsPage { system: "nds".into(), mapping: Mapping::defaults_on("nds", true), targets, browse: None };
                let row = page.stick_rows() + MENU_ORDER.iter().position(|&id| id == 12).unwrap();
                for _ in 0..24 {
                    page.step(row, 1);
                    if page.rows()[row].1 == "Blow into mic" { break; }
                }
                assert_eq!(page.rows()[row].1, "Blow into mic");
                let loaded = Mapping::from_file(&page.mapping.to_file(vec![]));
                assert_eq!(loaded.translate(1 << 12), 1 << 14);
            }
            for other in ["gba", "3ds", "snes"] {
                assert!(targets_for(other, &desc).iter().all(|t| t.label != "Blow into mic"));
            }
        }
    }

    #[test]
    fn ds_actions_are_reachable_in_controls_and_round_trip_through_settings() {
        use crate::controls::{ControlsPage, ControlsChange, MENU_ORDER, KEY_PREFIX};
        let mut page = ControlsPage { system: "nds".into(), mapping: Mapping::defaults_on("nds", false), targets: Vec::new(), browse: None };
        assert!(page.rows().iter().any(|r| r.0 == "L2" && r.1 == "Stylus mode"));
        assert!(page.rows().iter().any(|r| r.0 == "R2" && r.1 == "Screen layout"));
        let select = page.stick_rows() + MENU_ORDER.iter().position(|i| *i == 2).unwrap();
        let mut values = std::collections::BTreeMap::new();
        for _ in 0..20 {
            if let ControlsChange::Set(entries) = page.step(select, 1) {
                for (key, value, _) in entries { values.insert(format!("{KEY_PREFIX}{key}"), value); }
            }
            if page.mapping.target[2] == Some(STYLUS) { break; }
        }
        assert_eq!(page.mapping.target[2], Some(STYLUS));
        // Both the pause menu and Android persist these same ctl.* values.
        let mut loaded = Mapping::defaults_on("nds", false);
        for (k, v) in values { loaded.set(k.strip_prefix(KEY_PREFIX).unwrap(), &v); }
        assert_eq!(loaded, page.mapping);
        assert_eq!(Mapping::from_file(&loaded.to_file(Vec::new())), loaded);
        // The same hold predicate serves Android's older options list: actions
        // can be assigned to a button, but never latched as a console button.
        assert!(crate::controls::targets_for("nds", &[]).iter().filter(|t| crate::controls::can_hold(t.id)).all(|t| t.id < STYLUS));
        loaded.hold_toggle = Some(STYLUS);
        assert_eq!(loaded.hold_value(), "none");

    }


    /// Brick Pro and DS: the last frame of a hold just before `LAYOUT_HOLD` and the release just
    /// after it gave neither a swap nor R3: the press did nothing. Now R3 goes to the core on the release and the next
    /// frame, and still never with a swap.
    #[test]
    fn a_hold_let_go_just_after_the_hold_time_still_shows_the_next_layout() {
        let m = Mapping::defaults_on("nds", false);
        let mut p = Pad::default();
        let t = Instant::now();
        let ms = |n: u64| t + Duration::from_millis(n);
        assert_eq!(p.apply_at("nds", &m, 1 << 13, [0; 4], t).buttons, 0);
        assert_eq!(p.apply_at("nds", &m, 1 << 13, [0; 4], ms(380)).buttons, 0, "not yet held long enough");
        let f = p.apply_at("nds", &m, 0, [0; 4], ms(420));
        assert_eq!((f.buttons, f.swap), (1 << 15, false), "the release after LAYOUT_HOLD cycles");
        assert_eq!(p.apply_at("nds", &m, 0, [0; 4], ms(437)).buttons, 1 << 15, "for one more frame");
        assert_eq!(p.apply_at("nds", &m, 0, [0; 4], ms(454)).buttons, 0, "then it is let go");
        // A hold that already sent R3 owes nothing on its release; a tap still only swaps.
        p.apply_at("nds", &m, 1 << 13, [0; 4], ms(1000));
        assert_eq!(p.apply_at("nds", &m, 1 << 13, [0; 4], ms(1400)).buttons, 1 << 15);
        assert_eq!(p.apply_at("nds", &m, 0, [0; 4], ms(1417)).buttons, 0);
        p.apply_at("nds", &m, 1 << 13, [0; 4], ms(2000));
        let f = p.apply_at("nds", &m, 0, [0; 4], ms(2100));
        assert_eq!((f.buttons, f.swap), (0, true));
        // The pause menu taking the press owes no R3 either.
        p.apply_at("nds", &m, 1 << 13, [0; 4], ms(3000));
        p.suppress(1 << 13);
        assert_eq!(p.apply_at("nds", &m, 0, [0; 4], ms(3500)).buttons, 0);
    }

    /// The Controls page says where Screen layout is now: R2 on a handheld without sticks, R3's next layout on one with
    /// sticks (Brick Pro), and the button the player gave it.
    #[test]
    fn the_ds_help_names_the_button_the_screen_layout_is_on() {
        let label = crate::controls::physical_label;
        let stickless = Mapping::defaults_on("nds", false);
        assert_eq!(layout_help(&stickless, label), "Screen layout is on R2: tap to swap the screens, hold to show the next layout.");
        let mut pro = Mapping::defaults_on("nds", true);
        assert_eq!(
            layout_help(&pro, label),
            "Screen layout has no button: R3 shows the next layout. Give a button Screen layout to swap the screens with a tap."
        );
        let _ = pro.assign(9, Some(LAYOUT));
        assert_eq!(layout_help(&pro, label), format!("Screen layout is on {}: tap to swap the screens, hold to show the next layout.", label(9)));
        let page = crate::controls::ControlsPage { system: "nds".into(), mapping: pro, targets: Vec::new(), browse: None };
        assert!(page.rows()[0].2.starts_with("Screen layout is on "), "{}", page.rows()[0].2);
    }

    #[test]
    fn split_mode_swaps_once_per_tap_and_never_emits_r3_or_hold_promises() {
        let m = Mapping::defaults_on("nds", false);
        let r2 = 1 << 13;
        let mut p = Pad::default();
        let t = Instant::now();
        let ms = |n: u64| t + Duration::from_millis(n);

        // Fresh press in split swaps immediately once and never sends R3 even when held past LAYOUT_HOLD.
        let f0 = p.apply_at_in("nds", &m, r2, [0; 4], ms(0), true);
        assert_eq!((f0.buttons, f0.swap), (0, true), "first frame swaps once");
        for at in [100, 400, 600, 1200] {
            let held = p.apply_at_in("nds", &m, r2, [0; 4], ms(at), true);
            assert_eq!((held.buttons, held.swap), (0, false), "holding in split must never emit R3 or repeat swap ({at}ms)");
        }
        let rel = p.apply_at_in("nds", &m, 0, [0; 4], ms(1300), true);
        assert_eq!((rel.buttons, rel.swap), (0, false), "release after hold emits neither R3 nor a second swap");

        // Fresh tap swaps back once; suppressed press does not swap.
        assert_eq!(p.apply_at_in("nds", &m, r2, [0; 4], ms(1400), true).swap, true);
        assert_eq!(p.apply_at_in("nds", &m, 0, [0; 4], ms(1450), true).swap, false);
        p.suppress(r2);
        assert_eq!(p.apply_at_in("nds", &m, r2, [0; 4], ms(1500), true).swap, false);
        assert_eq!(p.apply_at_in("nds", &m, 0, [0; 4], ms(1550), true).swap, false);
        assert_eq!(p.apply_at_in("nds", &m, r2, [0; 4], ms(1600), true).swap, true);

        // Help lines in split never promise hold-to-cycle or R3, mapped or unmapped.
        let label = crate::controls::physical_label;
        for mapping in [Mapping::defaults_on("nds", false), Mapping::defaults_on("nds", true)] {
            let help = layout_help_for(&mapping, label, true);
            assert!(help.contains("Swap screens"), "{help}");
            assert!(!help.to_lowercase().contains("hold"), "no hold promise in split: {help}");
            assert!(!help.contains("next layout"), "no next layout promise in split: {help}");
            assert!(!help.contains("R3"), "no R3 promise in split: {help}");
        }
    }
}
