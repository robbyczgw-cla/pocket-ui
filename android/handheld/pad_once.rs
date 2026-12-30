//! One press of a pad is one step on the shelf. Some pads report the D-pad twice, as keys (`KEYCODE_DPAD_*`) and as hat axes
//! (`AXIS_HAT_*`), and their triggers as `BUTTON_L2`/`R2` and as axes. winit makes both the same key event of the same
//! device, so the second one is known by the first still being down. Tested on the host (at the end of `player_speed.rs`).
use pocket_ui::pad::Button;
use std::time::{Duration, Instant};

/// Both reports of one press come together. A second press later than this is a new one: the first one's release got lost.
const TOGETHER: Duration = Duration::from_secs(1);

struct Held {
    source: usize,
    button: Button,
    since: Instant,
    /// Reported the second way too: the button is up only when both ways let go.
    twice: bool,
}

/// What the pads hold of the buttons that can come both ways, by the pad's number (`android_pads::Sources`).
pub struct PadOnce {
    held: Vec<Held>,
}

impl PadOnce {
    pub const fn new() -> PadOnce {
        PadOnce { held: Vec::new() }
    }
    /// A button of pad `source` went down or up: whether the shelf hears of it.
    pub fn hears(&mut self, source: usize, button: Button, pressed: bool, now: Instant) -> bool {
        if !matches!(button, Button::Up | Button::Down | Button::Left | Button::Right | Button::L2 | Button::R2) {
            return true;
        }
        let at = self.held.iter().position(|h| h.source == source && h.button == button);
        match (at, pressed) {
            (None, true) => self.held.push(Held { source, button, since: now, twice: false }),
            (None, false) => {}
            (Some(i), true) if now.duration_since(self.held[i].since) < TOGETHER => {
                self.held[i].twice = true;
                return false;
            }
            (Some(i), true) => self.held[i] = Held { source, button, since: now, twice: false },
            (Some(i), false) if self.held[i].twice => {
                self.held[i].twice = false;
                return false;
            }
            (Some(i), false) => {
                self.held.swap_remove(i);
            }
        }
        true
    }
    /// The view lost the focus or a pad went away: nothing is held any more. What was, for its release.
    pub fn let_go(&mut self) -> Vec<(usize, Button)> {
        self.held.drain(..).map(|h| (h.source, h.button)).collect()
    }
}

/// The view lost the focus or went to the background: both the duplicate filter and the shared pad state forget what was
/// held, so a controller disconnecting while unfocused can never leave a direction stuck for another pad.
pub fn clear_held(once: &mut PadOnce, pad: &mut pocket_ui::pad::PadState) {
    once.let_go();
    pad.let_go();
}

/// Two more files of the view that need no Android: the host's tests reach them through this one.
#[cfg(test)]
#[allow(dead_code)]
#[path = "launch_attempt.rs"]
mod launch_attempt;
#[cfg(test)]
#[path = "brief_settle.rs"]
mod brief_settle;

#[cfg(test)]
mod tests {
    use super::*;

    /// The presses and releases the shelf hears of `(ms, pad, button, pressed)`.
    fn heard(once: &mut PadOnce, start: Instant, events: &[(u64, usize, Button, bool)]) -> Vec<(usize, Button, bool)> {
        events.iter().filter(|(ms, pad, b, down)| once.hears(*pad, *b, *down, start + Duration::from_millis(*ms))).map(|(_, pad, b, down)| (*pad, *b, *down)).collect()
    }

    #[test]
    fn a_d_pad_that_comes_as_keys_and_as_a_hat_is_one_step() {
        let start = Instant::now();
        for button in [Button::Up, Button::Down, Button::Left, Button::Right, Button::L2, Button::R2] {
            // Key and hat, in either order of their releases, twice in a row: one step each.
            let mut once = PadOnce::new();
            let taps = [(0, 1, button, true), (2, 1, button, true), (60, 1, button, false), (62, 1, button, false)];
            assert_eq!(heard(&mut once, start, &taps), [(1, button, true), (1, button, false)], "{button:?}");
            let again = taps.map(|(ms, p, b, d)| (ms + 120, p, b, d));
            assert_eq!(heard(&mut once, start, &again), [(1, button, true), (1, button, false)], "{button:?} again");
        }
    }

    #[test]
    fn rolling_over_to_another_direction_steps_once_there_too() {
        use Button::{Down, Right};
        let mut once = PadOnce::new();
        let roll = [(0, 1, Right, true), (1, 1, Right, true), (50, 1, Right, false), (50, 1, Down, true), (51, 1, Right, false), (51, 1, Down, true), (90, 1, Down, false), (91, 1, Down, false)];
        assert_eq!(heard(&mut once, Instant::now(), &roll), [(1, Right, true), (1, Down, true), (1, Right, false), (1, Down, false)]);
    }

    #[test]
    fn a_pad_with_only_a_hat_or_stick_keeps_every_step_beside_it() {
        use Button::Right;
        let mut once = PadOnce::new();
        // Pad 1 holds Right both ways; pad 2 has only a hat: each of its taps counts.
        let events = [(0, 1, Right, true), (1, 1, Right, true), (10, 2, Right, true), (40, 2, Right, false), (80, 2, Right, true), (110, 2, Right, false), (200, 1, Right, false), (201, 1, Right, false)];
        assert_eq!(heard(&mut once, Instant::now(), &events), [(1, Right, true), (2, Right, true), (2, Right, false), (2, Right, true), (2, Right, false), (1, Right, false)]);
        // The face buttons come one way only and are not looked at.
        assert!(once.hears(1, Button::East, true, Instant::now()) && once.hears(1, Button::East, true, Instant::now()));
    }

    #[test]
    fn a_lost_focus_a_gone_pad_or_a_lost_release_never_eats_a_later_press() {
        use Button::Left;
        let start = Instant::now();
        let mut once = PadOnce::new();
        assert_eq!(heard(&mut once, start, &[(0, 1, Left, true), (1, 1, Left, true)]).len(), 1);
        assert_eq!(once.let_go(), [(1, Left)], "what was held is let go once");
        assert_eq!(once.let_go(), []);
        assert_eq!(heard(&mut once, start, &[(5, 1, Left, true), (9, 1, Left, false)]).len(), 2, "the next press is a press");
        // A press whose release never came (an on-screen keyboard took it): the press after it counts.
        assert_eq!(heard(&mut once, start, &[(100, 1, Left, true), (3000, 1, Left, true), (3040, 1, Left, false), (3100, 1, Left, true)]).len(), 4);
    }

    #[test]
    fn focus_loss_then_pad_gone_still_lets_another_pad_step() {
        use pocket_ui::pad::{PadEvent, PadState};
        use Button::Right;
        let start = Instant::now();
        let mut once = PadOnce::new();
        let mut pad = PadState::new(Vec::new());
        let step = |once: &mut PadOnce, pad: &mut PadState, ms: u64, source: usize, button: Button, pressed: bool| -> Vec<(usize, Button, bool)> {
            if once.hears(source, button, pressed, start + Duration::from_millis(ms)) {
                pad.merge(PadEvent::Button { source, button, pressed })
                    .into_iter()
                    .filter_map(|e| match e {
                        PadEvent::Button { source, button, pressed } => Some((source, button, pressed)),
                        _ => None,
                    })
                    .collect()
            } else {
                Vec::new()
            }
        };
        // Pad 1 holds Right (both key and hat): one visible press reaches the shelf.
        assert_eq!(step(&mut once, &mut pad, 0, 1, Right, true), [(1, Right, true)]);
        assert_eq!(step(&mut once, &mut pad, 1, 1, Right, true), []);
        // Focus is lost without suspend, then pad 1 disconnects without a release.
        clear_held(&mut once, &mut pad);
        assert_eq!(once.let_go(), [], "nativePadGone sees nothing left after focus loss");
        // Pad 2 presses and releases Right: both edges must still reach the shelf.
        assert_eq!(step(&mut once, &mut pad, 50, 2, Right, true), [(2, Right, true)]);
        assert_eq!(step(&mut once, &mut pad, 90, 2, Right, false), [(2, Right, false)]);
    }
}
