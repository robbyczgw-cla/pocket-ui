//! X and R3 on a game on the shelf: a short X opens the game's details, X held for `HOLD` opens its 3D box at once, and
//! R3 (the right stick's click) opens the box without any wait. Handhelds without sticks (the Brick, the Plus) reach the
//! box with the hold. On a console, a series or a shelf's own options X stays a press as before (`pressed` says so).

use std::time::{Duration, Instant};

use crate::pad::{Button, PadEvent};

/// How long X stays down before it opens the box instead of the details.
pub const HOLD: Duration = Duration::from_millis(300);

/// What a press, release or hold on a game asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Open {
    /// The game's card with its sections (X let go before `HOLD`).
    Details,
    /// The game's 3D box (X held, or R3).
    Box,
}

/// What the App does with a press on the shelf.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    /// Not ours: the press goes on as before (X on a console, any other button).
    Pass,
    /// X went down on a game: nothing yet, its release or its hold decides.
    Wait,
    /// Open this now (R3 on a game).
    Now(Open),
}

#[derive(Default, Debug)]
pub struct BoxKey {
    /// When X went down on a game and which game it targeted, while it has not become a hold.
    armed: Option<(Instant, u64)>,
}

impl BoxKey {
    /// `b` went down on the shelf; `target` identifies the selected game (None when not on a game).
    pub fn pressed(&mut self, b: Button, target: Option<u64>, now: Instant) -> Press {
        match b {
            Button::North => match target {
                Some(id) => {
                    self.armed = Some((now, id));
                    Press::Wait
                }
                None => {
                    self.armed = None;
                    Press::Pass
                }
            },
            Button::R3 if target.is_some() => {
                self.armed = None;
                Press::Now(Open::Box)
            }
            // Another button meanwhile: X down with it is no gesture of its own any more.
            _ => {
                self.armed = None;
                Press::Pass
            }
        }
    }

    /// Any other pad input while X is held cancels the pending hold immediately: another button
    /// press, a stick or trigger moved past the activity threshold, or a controller disconnect.
    pub fn cancel_on_pad(&mut self, ev: &PadEvent) {
        if self.armed.is_none() {
            return;
        }
        let cancels = match ev {
            PadEvent::Button { button, pressed: true, .. } => *button != Button::North,
            PadEvent::Axis { .. } => crate::pad::counts_as_input(ev),
            PadEvent::Disconnected { .. } => true,
            _ => false,
        };
        if cancels {
            self.armed = None;
        }
    }

    /// `b` went up on the shelf: the details when X was let go before `HOLD`, the box when after it (a busy frame came
    /// late to `due`: the hold is not lost to a tap). Only fires if the same game is still selected.
    pub fn released(&mut self, b: Button, target: Option<u64>, now: Instant) -> Option<Open> {
        if b != Button::North {
            return None;
        }
        let (at, armed_target) = self.armed.take()?;
        if target != Some(armed_target) {
            return None;
        }
        Some(if now.saturating_duration_since(at) < HOLD { Open::Details } else { Open::Box })
    }

    /// The box once X has been down for `HOLD` on the same game, while it is still held (once per press).
    pub fn due(&mut self, target: Option<u64>, now: Instant) -> Option<Open> {
        let (at, armed_target) = self.armed?;
        if target != Some(armed_target) {
            self.armed = None;
            return None;
        }
        if now.saturating_duration_since(at) < HOLD {
            return None;
        }
        self.armed = None;
        Some(Open::Box)
    }

    /// When `due` will have something, for the loop's wake-up.
    pub fn wake(&self) -> Option<Instant> {
        self.armed.map(|(at, _)| at + HOLD)
    }

    /// The page, selection or focus changed under the held X: neither details nor box.
    pub fn disarm(&mut self) {
        self.armed = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pad::Axis;

    const GAME_A: u64 = 1;
    const GAME_B: u64 = 2;

    #[test]
    fn a_short_x_opens_the_details_and_a_held_x_the_box_once() {
        let t0 = Instant::now();
        let mut k = BoxKey::default();
        assert_eq!(k.pressed(Button::North, Some(GAME_A), t0), Press::Wait);
        assert_eq!(k.due(Some(GAME_A), t0 + Duration::from_millis(120)), None, "a quick press is no hold yet");
        assert_eq!(k.released(Button::North, Some(GAME_A), t0 + Duration::from_millis(120)), Some(Open::Details));
        assert_eq!(k.released(Button::North, Some(GAME_A), t0 + Duration::from_millis(130)), None, "one release, one card");

        assert_eq!(k.pressed(Button::North, Some(GAME_A), t0), Press::Wait);
        assert_eq!(k.wake(), Some(t0 + HOLD));
        assert_eq!(k.due(Some(GAME_A), t0 + HOLD), Some(Open::Box), "the box comes while X is still down");
        assert_eq!(k.due(Some(GAME_A), t0 + HOLD * 2), None, "once per press");
        assert_eq!(k.released(Button::North, Some(GAME_A), t0 + HOLD * 2), None, "letting go after the hold opens nothing more");

        // Let go after HOLD before the loop looked: still the box.
        k.pressed(Button::North, Some(GAME_A), t0);
        assert_eq!(k.released(Button::North, Some(GAME_A), t0 + HOLD), Some(Open::Box));
    }

    #[test]
    fn r3_opens_the_box_at_once_and_x_elsewhere_stays_a_plain_press() {
        let t0 = Instant::now();
        let mut k = BoxKey::default();
        assert_eq!(k.pressed(Button::R3, Some(GAME_A), t0), Press::Now(Open::Box));
        assert_eq!(k.wake(), None, "no wait behind R3");
        assert_eq!(k.pressed(Button::R3, None, t0), Press::Pass, "R3 on a console does nothing new");
        assert_eq!(k.pressed(Button::North, None, t0), Press::Pass, "X on a console opens its page at once");
        assert_eq!(k.wake(), None);
        assert_eq!(k.released(Button::North, None, t0 + HOLD), None);

        // Another button while X is down, or a page change: neither details nor box.
        k.pressed(Button::North, Some(GAME_A), t0);
        assert_eq!(k.pressed(Button::Down, Some(GAME_A), t0 + Duration::from_millis(50)), Press::Pass);
        assert_eq!((k.due(Some(GAME_A), t0 + HOLD), k.released(Button::North, Some(GAME_A), t0 + HOLD)), (None, None));
        k.pressed(Button::North, Some(GAME_A), t0);
        k.disarm();
        assert_eq!((k.due(Some(GAME_A), t0 + HOLD), k.released(Button::North, Some(GAME_A), t0 + HOLD)), (None, None));
    }

    #[test]
    fn x_hold_cancels_on_other_input_focus_change_and_suspend() {
        let t0 = Instant::now();
        // Any other button press cancels a pending X hold immediately via cancel_on_pad.
        for other in [Button::Up, Button::Down, Button::Left, Button::Right, Button::East, Button::South, Button::West, Button::Select, Button::Start, Button::L1, Button::R1] {
            let mut k = BoxKey::default();
            assert_eq!(k.pressed(Button::North, Some(GAME_A), t0), Press::Wait);
            k.cancel_on_pad(&PadEvent::Button { source: 0, button: other, pressed: true });
            assert_eq!(k.wake(), None, "{other:?} press must disarm X hold immediately");
            assert_eq!(k.due(Some(GAME_A), t0 + HOLD), None, "{other:?} press must cancel due");
            assert_eq!(k.released(Button::North, Some(GAME_A), t0 + HOLD), None, "{other:?} press must cancel release");
        }

        // Stick or trigger input past activity threshold cancels the hold, while resting stick drift does not.
        let mut k = BoxKey::default();
        k.pressed(Button::North, Some(GAME_A), t0);
        k.cancel_on_pad(&PadEvent::Axis { source: 0, axis: Axis::LeftX, value: 0.12 });
        assert!(k.wake().is_some(), "resting stick drift must not cancel X hold");
        k.cancel_on_pad(&PadEvent::Axis { source: 0, axis: Axis::LeftX, value: 0.8 });
        assert_eq!(k.wake(), None, "stick push must cancel X hold");
        assert_eq!(k.due(Some(GAME_A), t0 + HOLD), None);

        // Moving focus to another game can never open the second game's box or details.
        let mut k = BoxKey::default();
        k.pressed(Button::North, Some(GAME_A), t0);
        assert_eq!(k.due(Some(GAME_B), t0 + HOLD), None, "moving to game B must cancel game A's hold");
        assert_eq!(k.wake(), None, "target mismatch must disarm");
        assert_eq!(k.released(Button::North, Some(GAME_B), t0 + HOLD), None);

        let mut k = BoxKey::default();
        k.pressed(Button::North, Some(GAME_A), t0);
        assert_eq!(k.released(Button::North, Some(GAME_B), t0 + Duration::from_millis(100)), None, "releasing on game B must not open details");

        // Controller disconnect cancels the hold; suspend/launch (target = None or disarm) cancels the hold.
        let mut k = BoxKey::default();
        k.pressed(Button::North, Some(GAME_A), t0);
        k.cancel_on_pad(&PadEvent::Disconnected { source: 0 });
        assert_eq!(k.wake(), None);
        assert_eq!(k.due(Some(GAME_A), t0 + HOLD), None);

        let mut k = BoxKey::default();
        k.pressed(Button::North, Some(GAME_A), t0);
        assert_eq!(k.due(None, t0 + HOLD), None, "launch or overlay clears target and disarms");
        assert_eq!(k.wake(), None);
    }
}
