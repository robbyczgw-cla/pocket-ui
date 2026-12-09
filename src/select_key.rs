//! SELECT on the shelf: a tap opens the game search, a hold opens Recent games (the game switcher).
//!
//! The tap counts on release, the hold as soon as SELECT has been down for `HOLD` without another button, so the
//! switcher comes up under the finger without waiting for the release. Any other button pressed while SELECT is down
//! (START for the SELECT + START dialog, Vol for the colour warmth) makes it neither: SELECT was a modifier then.

use std::time::{Duration, Instant};

use crate::pad::Button;

/// How long SELECT is held before it counts as a hold: longer than a quick tap, short enough not to feel like a wait.
pub const HOLD: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gesture {
    /// Pressed and let go alone, before `HOLD`.
    Tap,
    /// Held alone for `HOLD`; its release does nothing more.
    Hold,
}

#[derive(Default, Debug)]
pub struct SelectKey {
    /// When SELECT went down, while it still counts as alone and has not become a hold.
    since: Option<Instant>,
}

impl SelectKey {
    /// A button went down on the shelf. `alone`: no other button is held with it (START already down for the SELECT +
    /// START dialog makes SELECT a modifier from the start).
    pub fn pressed(&mut self, b: Button, alone: bool, now: Instant) {
        self.since = (b == Button::Select && alone).then_some(now);
    }

    /// A button went up on the shelf: `Tap` when that was SELECT alone, let go before `HOLD`; `Hold` when it was let go
    /// after it, before the loop came round to `due` (a busy frame): the hold is not lost to a tap.
    pub fn released(&mut self, b: Button, now: Instant) -> Option<Gesture> {
        if b != Button::Select {
            return None;
        }
        let at = self.since.take()?;
        Some(if now.duration_since(at) < HOLD { Gesture::Tap } else { Gesture::Hold })
    }

    /// `Hold` once SELECT has been down alone for `HOLD` (once per press).
    pub fn due(&mut self, now: Instant) -> Option<Gesture> {
        let at = self.since?;
        if now.duration_since(at) < HOLD {
            return None;
        }
        self.since = None;
        Some(Gesture::Hold)
    }

    /// When `due` will have something, for the loop's wake-up.
    pub fn wake(&self) -> Option<Instant> {
        self.since.map(|at| at + HOLD)
    }

    /// Something else used SELECT (the quick settings, a page that came up over the shelf): no tap and no hold.
    pub fn disarm(&mut self) {
        self.since = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quick_press_is_a_tap_and_a_long_one_a_hold_that_its_release_does_not_repeat() {
        let t0 = Instant::now();
        let mut k = SelectKey::default();
        k.pressed(Button::Select, true, t0);
        assert_eq!(k.due(t0 + HOLD / 2), None);
        assert_eq!(k.released(Button::Select, t0 + HOLD / 2), Some(Gesture::Tap));
        assert_eq!(k.released(Button::Select, t0 + HOLD / 2), None, "one release, one tap");

        k.pressed(Button::Select, true, t0);
        assert_eq!(k.wake(), Some(t0 + HOLD));
        assert_eq!(k.due(t0 + HOLD), Some(Gesture::Hold), "the switcher comes while SELECT is still down");
        assert_eq!(k.due(t0 + HOLD * 3), None, "once per press");
        assert_eq!(k.released(Button::Select, t0 + HOLD * 3), None, "letting go after the hold opens nothing more");
        assert_eq!(k.wake(), None);

        // Let go after HOLD before the loop looked: still the hold, not a tap.
        k.pressed(Button::Select, true, t0);
        assert_eq!(k.released(Button::Select, t0 + HOLD), Some(Gesture::Hold));
        assert_eq!(k.due(t0 + HOLD * 2), None);
    }

    #[test]
    fn select_as_a_modifier_is_neither_tap_nor_hold() {
        let t0 = Instant::now();
        // SELECT + START (the leave dialog), SELECT + Vol (colour warmth), SELECT then a direction.
        for other in [Button::Start, Button::VolUp, Button::VolDown, Button::Down, Button::East, Button::Power] {
            let mut k = SelectKey::default();
            k.pressed(Button::Select, true, t0);
            k.pressed(other, false, t0 + Duration::from_millis(100));
            assert_eq!(k.due(t0 + HOLD * 2), None, "{other:?}");
            assert_eq!(k.released(other, t0 + HOLD), None, "{other:?}");
            assert_eq!(k.released(Button::Select, t0 + HOLD), None, "{other:?}");
            // The other way round: START (or Vol) already down when SELECT comes.
            let mut k = SelectKey::default();
            k.pressed(Button::Select, false, t0);
            assert_eq!(k.due(t0 + HOLD * 2), None, "{other:?} first");
            assert_eq!(k.released(Button::Select, t0 + Duration::from_millis(100)), None, "{other:?} first");
        }
        let mut k = SelectKey::default();
        k.pressed(Button::Select, true, t0);
        k.disarm();
        assert_eq!((k.due(t0 + HOLD), k.released(Button::Select, t0)), (None, None), "the quick settings used it");
        assert_eq!(k.released(Button::Select, t0), None, "a release without a press is nothing");
    }
}
