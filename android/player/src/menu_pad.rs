//! The D-pad in the pause menu, per pad. Some pads report one press twice, as keys (`KEYCODE_DPAD_*`) and as hat axes
//! (`AXIS_HAT_*`): whichever comes first makes the step, the other stays quiet until it lets go. A pad with only a hat or
//! stick is steered by it as ever, and a second pad at rest never lets go of the direction the first one holds. The game
//! itself needs none of this: there both only hold the same button. Tested on the host (at the end of `player_speed.rs`).
use std::collections::HashMap;

/// Android's `KEYCODE_DPAD_UP`, `_DOWN`, `_LEFT` and `_RIGHT`.
const DPAD: std::ops::RangeInclusive<i32> = 19..=22;

#[derive(Default)]
struct Pad {
    /// The D-pad keys down, and those of them whose step the axes had made already (bits, from Up).
    keys: u8,
    quiet: u8,
    /// The direction the hat or stick stands in (a D-pad key code, 0 for none), and whether it steers the menu.
    axis: i32,
    steers: bool,
}

/// What a movement of a hat or stick means for the menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Steer {
    /// Nothing new: a held direction repeats on.
    Same,
    /// This direction now (0: let go).
    To(i32),
}

#[derive(Default)]
pub struct MenuPad {
    pads: HashMap<i32, Pad>,
    /// The pad whose hat or stick repeats in the menu.
    steering: Option<i32>,
}

fn bit(key: i32) -> u8 {
    1 << (key - DPAD.start())
}

impl MenuPad {
    /// A key of `device` (Android's own repeats included): whether the menu takes it.
    pub fn key(&mut self, device: i32, key: i32, down: bool) -> bool {
        if !DPAD.contains(&key) {
            return true;
        }
        let pad = self.pads.entry(device).or_default();
        let bit = bit(key);
        if down {
            if pad.keys & bit == 0 && pad.steers && pad.axis == key {
                pad.quiet |= bit;
            }
            pad.keys |= bit;
            return pad.quiet & bit == 0;
        }
        let quiet = pad.quiet & bit != 0;
        pad.keys &= !bit;
        pad.quiet &= !bit;
        !quiet
    }
    /// The hat or stick of `device` stands in `direction` now.
    pub fn axis(&mut self, device: i32, direction: i32) -> Steer {
        let pad = self.pads.entry(device).or_default();
        if pad.axis == direction {
            return Steer::Same;
        }
        pad.axis = direction;
        pad.steers = DPAD.contains(&direction) && pad.keys & bit(direction) == 0;
        if pad.steers {
            self.steering = Some(device);
            Steer::To(direction)
        } else if self.steering == Some(device) {
            self.steering = None;
            Steer::To(0)
        } else {
            Steer::Same
        }
    }
    /// The menu opened or closed: a direction held from before is no step in it until it is let go.
    pub fn turned(&mut self) {
        self.steering = None;
        for pad in self.pads.values_mut() {
            pad.steers = false;
            pad.quiet |= pad.keys;
        }
    }
    /// The focus or a pad went away: releases may be missing, so nothing is held any more.
    pub fn clear(&mut self) {
        *self = MenuPad::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pocket_ui::pad::android::{direction_of, DirectionRepeat};

    const UP: i32 = 19;
    const DOWN: i32 = 20;
    const RIGHT: i32 = 22;

    /// The pause menu's way from an event to a step, as `Player::key_of` and `Player::analog_of` go it.
    #[derive(Default)]
    struct Menu {
        pad: MenuPad,
        repeat: DirectionRepeat,
        steps: Vec<i32>,
        now: u64,
    }
    impl Menu {
        fn key(&mut self, device: i32, key: i32, down: bool) {
            if self.pad.key(device, key, down) && down {
                self.steps.push(key);
            }
        }
        fn hat(&mut self, device: i32, x: f32, y: f32) {
            let step = match self.pad.axis(device, direction_of(x, y)) {
                Steer::To(direction) => self.repeat.set(direction, self.now),
                Steer::Same => self.repeat.due(self.now),
            };
            self.steps.extend(step);
        }
        fn wait(&mut self, ms: u64) {
            self.now += ms;
            self.steps.extend(self.repeat.due(self.now));
        }
        fn took(&mut self) -> Vec<i32> {
            std::mem::take(&mut self.steps)
        }
    }

    #[test]
    fn a_d_pad_that_comes_as_keys_and_as_a_hat_is_one_step() {
        for key_first in [true, false] {
            let mut m = Menu::default();
            for tap in 0..3 {
                if key_first { m.key(3, RIGHT, true); m.hat(3, 1.0, 0.0); } else { m.hat(3, 1.0, 0.0); m.key(3, RIGHT, true); }
                m.wait(40);
                // The hat's other axes report again while it is held.
                m.hat(3, 1.0, 0.1);
                if key_first { m.key(3, RIGHT, false); m.hat(3, 1.0, 0.0); m.hat(3, 0.0, 0.0); } else { m.hat(3, 0.0, 0.0); m.key(3, RIGHT, false); }
                m.wait(40);
                assert_eq!(m.took(), [RIGHT], "key first: {key_first}, tap {tap}");
            }
        }
    }

    #[test]
    fn a_held_d_pad_repeats_one_way_only() {
        // The keys came first: Android's own repeats move on, the hat adds none.
        let mut m = Menu::default();
        m.key(3, DOWN, true);
        m.hat(3, 0.0, 1.0);
        m.wait(500);
        assert_eq!(m.took(), [DOWN], "the hat repeats nothing");
        m.key(3, DOWN, true);
        assert_eq!(m.took(), [DOWN], "Android's repeat of the key");
        // The hat came first: its own repeat moves on, Android's repeats of the key add none.
        let mut m = Menu::default();
        m.hat(3, 0.0, 1.0);
        m.key(3, DOWN, true);
        m.key(3, DOWN, true);
        assert_eq!(m.took(), [DOWN]);
        m.wait(500);
        assert_eq!(m.took(), [DOWN], "the hat's repeat");
    }

    #[test]
    fn rolling_over_to_another_direction_steps_once_there_too() {
        let mut m = Menu::default();
        m.key(3, RIGHT, true);
        m.hat(3, 1.0, 0.0);
        m.key(3, DOWN, true);
        m.hat(3, 1.0, 1.0);
        m.key(3, RIGHT, false);
        m.hat(3, 0.0, 1.0);
        m.key(3, DOWN, false);
        m.hat(3, 0.0, 0.0);
        assert_eq!(m.took(), [RIGHT, DOWN]);
    }

    #[test]
    fn a_pad_with_only_a_hat_or_stick_works_beside_it() {
        let mut m = Menu::default();
        m.key(3, RIGHT, true);
        m.hat(3, 1.0, 0.0);
        assert_eq!(m.took(), [RIGHT]);
        m.hat(7, 1.0, 0.0);
        assert_eq!(m.took(), [RIGHT], "the other pad's hat is its own press");
        m.wait(DirectionRepeat::DELAY);
        assert_eq!(m.took(), [RIGHT], "and repeats");
        // The first pad lets go, and a third at rest jitters: pad 7 still holds its direction, without a new step.
        m.key(3, RIGHT, false);
        m.hat(3, 0.0, 0.0);
        m.hat(9, 0.1, -0.1);
        m.hat(7, 1.0, 0.0);
        assert!(m.took().is_empty());
        m.wait(DirectionRepeat::EVERY);
        assert_eq!(m.took(), [RIGHT]);
        m.hat(7, 0.0, 0.0);
        m.wait(500);
        assert!(m.took().is_empty(), "let go, it rests");
        // The keys' pad steers with its stick too.
        m.hat(3, 0.0, -1.0);
        assert_eq!(m.took(), [UP]);
    }

    #[test]
    fn a_menu_opened_with_a_held_direction_waits_and_a_lost_focus_forgets() {
        let mut m = Menu::default();
        m.pad.axis(3, RIGHT);
        m.pad.turned();
        m.hat(3, 1.0, 0.0);
        assert!(m.took().is_empty(), "held from the game");
        m.key(3, RIGHT, true);
        assert_eq!(m.took(), [RIGHT], "the D-pad pressed beside it counts");
        // Focus lost with key and hat down: their releases never came, the next presses count, once each.
        m.pad.clear();
        m.repeat = DirectionRepeat::default();
        m.hat(3, 1.0, 0.0);
        m.key(3, RIGHT, true);
        assert_eq!(m.took(), [RIGHT]);
        m.hat(3, 0.0, 0.0);
        m.key(3, RIGHT, false);
        m.hat(3, 1.0, 0.0);
        assert_eq!(m.took(), [RIGHT]);
    }

    #[test]
    fn a_menu_opened_with_a_held_key_waits_until_release() {
        let mut m = Menu::default();
        assert!(m.pad.key(3, RIGHT, true));
        m.pad.turned();
        // Android repeats of a key held from gameplay stay quiet until released.
        m.key(3, RIGHT, true);
        m.key(3, RIGHT, true);
        assert!(m.took().is_empty(), "held key from the game stays quiet");
        m.key(3, RIGHT, false);
        m.key(3, RIGHT, true);
        assert_eq!(m.took(), [RIGHT], "a fresh press after release counts");
    }
}
