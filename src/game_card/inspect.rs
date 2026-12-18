//! Game details › Manual & media › Spin the box: the game's case as a solid box in the hand on the whole screen, on every
//! handheld (the two-screen handhelds' Lower screen: Game box, on the main screen). The turn is `box_spin::Spin`, the same
//! one a finger turns on the lower screen; the pictures and the page are painted by the app (`app_box_spin`).
//!
//! Buttons: left and right held turn it all the way round and let go it runs out softly; up and down held tilt it to see
//! its top or its foot; L1 and R1 step to the side before or after (Front, Spine, Back); A shows its back, or its front
//! again when it is turned away; B goes back to the Manual & media row it was opened from. A finger turns it as on the lower
//! screen (`Inspect::touch`).

use std::time::Instant;

use super::*;
use crate::box_spin::{Side, Spin, Tap};

/// The open box: its turn, the buttons held and the row it was opened from.
#[derive(Clone, Debug)]
pub struct Inspect {
    pub spin: Spin,
    /// Left, right, up and down as held now (a release ends only its own).
    held: [bool; 4],
    /// A finger came down on the box (not on the hint bar): its moves and lift are the box's.
    pub finger: bool,
    /// The Manual & media row it was opened from (B goes back to it).
    from: (Section, usize),
}

const DIRS: [Button; 4] = [Button::Left, Button::Right, Button::Up, Button::Down];

impl Inspect {
    pub(super) fn new(from: (Section, usize)) -> Inspect {
        Inspect { spin: Spin::default(), held: [false; 4], finger: false, from }
    }

    fn keys(&mut self, now: Instant) {
        let [l, r, u, d] = self.held.map(|h| h as i8);
        self.spin.keys(r - l, u - d, now);
    }

    /// The side after (`forward`) or before the one in view, round at the ends.
    fn step(&mut self, forward: bool, now: Instant) {
        let at = Side::ALL.iter().position(|s| *s == self.spin.nearest()).unwrap_or(0);
        let n = Side::ALL.len();
        let next = Side::ALL[(at + if forward { 1 } else { n - 1 }) % n];
        self.spin.turn_to(next, now);
    }

    /// A on the box: its back while the front is in view, else its front again.
    fn turn_over(&mut self, now: Instant) {
        let to = if self.spin.nearest() == Side::Front { Side::Back } else { Side::Front };
        self.spin.turn_to(to, now);
    }

    /// A touch on the box at `(x, y)` on a page `w` x `h` (the same units), the Front, Spine and Back buttons at
    /// `buttons`: as on the lower screen, a drag turns it, a tap on a button turns it to that side, a double tap elsewhere
    /// back to its front. The side a tap turned to, if any.
    pub fn touch(&mut self, phase: crate::touch::Phase, (x, y): (f32, f32), (w, h): (f32, f32), buttons: Option<[(i32, i32, i32, i32); 3]>, now: Instant) -> Option<Side> {
        // A finger takes over from the buttons.
        if phase == crate::touch::Phase::Down && self.held.iter().any(|h| *h) {
            self.held = [false; 4];
            self.keys(now);
        }
        let Tap { double, .. } = self.spin.touch(phase, (x, y), (w, h), now)?;
        let hit = buttons.and_then(|b| {
            Side::ALL.into_iter().zip(b).find(|(_, (bx, by, bw, bh))| x >= *bx as f32 && x < (bx + bw) as f32 && y >= *by as f32 && y < (by + bh) as f32)
        });
        match hit {
            Some((side, _)) => {
                self.spin.turn_to(side, now);
                Some(side)
            }
            None if double => {
                self.spin.turn_to(Side::Front, now);
                Some(Side::Front)
            }
            None => None,
        }
    }
}

impl Card {
    /// A on Manual & media's Spin the box: the box on the whole screen, front on.
    pub(super) fn open_inspect(&mut self, section: Section, sel: usize) -> Out {
        self.mode = Mode::Inspect(Box::new(Inspect::new((section, sel))));
        Out::Inspect
    }

    /// The open box, if it is in front.
    pub fn inspect(&self) -> Option<&Inspect> {
        match &self.mode {
            Mode::Inspect(i) => Some(i),
            _ => None,
        }
    }

    pub fn inspect_mut(&mut self) -> Option<&mut Inspect> {
        match &mut self.mode {
            Mode::Inspect(i) => Some(i),
            _ => None,
        }
    }

    /// A button pressed while the box is open: every one is its own (None: the box is not open).
    pub(super) fn inspect_input(&mut self, b: Button, now: Instant) -> Option<Out> {
        let Mode::Inspect(insp) = &mut self.mode else { return None };
        if let Some(i) = DIRS.iter().position(|d| *d == b) {
            insp.held[i] = true;
            // The opposite way let go: the last pressed wins (a rocking thumb on a worn D-pad).
            insp.held[i ^ 1] = false;
            insp.keys(now);
            return Some(Out::None);
        }
        match b {
            Button::L1 | Button::R1 => insp.step(b == Button::R1, now),
            Button::East => insp.turn_over(now),
            Button::South => {
                let (section, sel) = insp.from;
                self.open_section_at(section, sel);
            }
            _ => {}
        }
        Some(Out::None)
    }

    /// A button let go: a held turn runs out, a held tilt comes back level.
    pub fn release(&mut self, b: Button, now: Instant) {
        if let Mode::Inspect(insp) = &mut self.mode {
            if let Some(i) = DIRS.iter().position(|d| *d == b) {
                if insp.held[i] {
                    insp.held[i] = false;
                    insp.keys(now);
                }
            }
        }
    }

    /// Every button let go at once (the window lost the keys): nothing stays held.
    pub fn release_all(&mut self, now: Instant) {
        for b in DIRS {
            self.release(b, now);
        }
    }

    /// Entering or waking from sleep: clears held spin buttons, active finger drags, and residual motion so a
    /// release lost during light or deep sleep never leaves the box spinning.
    pub fn cancel_inspect_for_sleep(&mut self) {
        if let Mode::Inspect(insp) = &mut self.mode {
            insp.held = [false; 4];
            insp.finger = false;
            insp.spin.stop_for_sleep();
        }
    }

    /// The hint bar over the open box (its keys can be tapped as every bar's).
    pub fn paint_inspect_hints(&self, c: &mut Canvas, text: &mut Text) {
        self.paint_hints(c, text);
    }

    pub(super) fn inspect_hints(&self) -> Vec<(&'static str, &'static str)> {
        let a = match self.inspect().map(|i| i.spin.nearest()) {
            Some(Side::Front) | None => "Show back",
            _ => "Show front",
        };
        // Up and down tilt it only while held (it comes back level): a press shows nothing that stays, so the bar leaves
        // them to the manual and names what a press does.
        vec![("B", "Back"), ("< >", "Turn"), ("L1 R1", "Side"), ("A", a)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::{FRAC_PI_2, PI};
    use std::time::Duration;

    fn card_on_spin() -> Card {
        let mut card = Card::new(crate::game_card_model::CardData { title: "Test".into(), ..Default::default() });
        card.show_details();
        card.open_section_at(Section::Media, 0);
        let Mode::Section { actions, .. } = &card.mode else { panic!("a section") };
        let at = actions.iter().position(|a| *a == Action::Inspect).expect("Spin the box under Manual & media");
        card.open_section_at(Section::Media, at);
        card
    }

    fn run(card: &mut Card, from: Instant, ms: u64) -> Instant {
        let mut t = from;
        for _ in 0..ms / 16 {
            t += Duration::from_millis(16);
            if let Some(i) = card.inspect_mut() {
                i.spin.tick(t);
            }
        }
        t
    }

    fn yaw(card: &Card) -> f32 {
        card.inspect().map_or(f32::NAN, |i| i.spin.yaw())
    }

    #[test]
    fn manual_and_media_opens_the_box_and_b_comes_back_to_its_row() {
        let mut card = card_on_spin();
        let Mode::Section { sel, .. } = card.mode else { panic!() };
        let t0 = Instant::now();
        assert_eq!(card.press_at(Button::East, t0), Out::Inspect);
        assert!(card.inspect().is_some(), "the box is open");
        assert_eq!(card.inspect().unwrap().spin.nearest(), Side::Front, "front on");
        assert!(!card.allows_repeat(Button::Right), "a held button turns it, no repeats");
        assert_eq!(card.press_at(Button::South, t0), Out::None);
        assert!(matches!(card.mode, Mode::Section { section: Section::Media, sel: s, .. } if s == sel), "back on its row: {:?}", card.mode_mark());
    }

    #[test]
    fn right_held_turns_it_round_and_let_go_it_runs_out_softly() {
        let mut card = card_on_spin();
        let t0 = Instant::now();
        card.press_at(Button::East, t0);
        card.press_at(Button::Right, t0);
        let t = run(&mut card, t0, 1000);
        let held = yaw(&card);
        // About KEY_SPEED for a second, less its start.
        assert!(held > 2.0 && held < 3.2, "a second held turns it about half way round: {held}");
        card.release(Button::Right, t);
        let t = run(&mut card, t, 64);
        let mid = yaw(&card) - held;
        assert!(mid > 0.05, "let go, it runs on: {mid}");
        let t = run(&mut card, t, 3000);
        let spin = &card.inspect().unwrap().spin;
        assert!(!spin.moving() && spin.wake(t).is_none(), "then it rests and asks for no frames");
        let rest = spin.yaw();
        assert!(rest - held < 1.0, "a soft run-out, not a flick: {held} -> {rest}");
        // Left turns the other way.
        card.press_at(Button::Left, t);
        let t2 = run(&mut card, t, 300);
        card.release(Button::Left, t2);
        run(&mut card, t2, 2000);
        assert!(yaw(&card) < rest, "left turns it back");
    }

    #[test]
    fn a_short_press_turns_it_visibly() {
        let mut card = card_on_spin();
        let t0 = Instant::now();
        card.press_at(Button::East, t0);
        card.press_at(Button::Right, t0);
        card.release(Button::Right, t0 + Duration::from_millis(40));
        run(&mut card, t0, 2000);
        let deg = yaw(&card).to_degrees();
        assert!(deg > 20.0 && deg < 60.0, "a tap of the D-pad turns it a little and it stays: {deg}");
    }

    #[test]
    fn up_and_down_tilt_it_while_held_and_it_comes_back_level() {
        let mut card = card_on_spin();
        let t0 = Instant::now();
        card.press_at(Button::East, t0);
        card.press_at(Button::Up, t0);
        let t = run(&mut card, t0, 800);
        let p = card.inspect().unwrap().spin.pitch();
        assert!((p - crate::box_spin::PITCH_MAX).abs() < 0.01, "up held: its top toward you {p}");
        assert!(!card.inspect().unwrap().spin.moving(), "held still at the limit: no frames");
        card.release(Button::Up, t);
        card.press_at(Button::Down, t);
        let t = run(&mut card, t, 800);
        assert!(card.inspect().unwrap().spin.pitch() < -0.2, "down: its foot");
        card.release_all(t);
        run(&mut card, t, 1000);
        assert_eq!(card.inspect().unwrap().spin.pitch(), 0.0, "let go: level again");
        assert_eq!(yaw(&card), 0.0, "a tilt turns nothing");
    }

    #[test]
    fn l1_and_r1_step_through_the_sides_and_a_shows_the_back_and_the_front() {
        let mut card = card_on_spin();
        let t0 = Instant::now();
        card.press_at(Button::East, t0);
        let side = |c: &Card| c.inspect().unwrap().spin.nearest();
        card.press_at(Button::R1, t0);
        let t = run(&mut card, t0, 1000);
        assert!((yaw(&card) - FRAC_PI_2).abs() < 1e-3 && side(&card) == Side::Spine, "R1: the spine {}", yaw(&card));
        card.press_at(Button::R1, t);
        let t = run(&mut card, t, 1000);
        assert!((yaw(&card) - PI).abs() < 1e-3 && side(&card) == Side::Back, "R1 again: the back");
        assert!(card.hints().contains(&("A", "Show front")));
        card.press_at(Button::L1, t);
        let t = run(&mut card, t, 1000);
        assert_eq!(side(&card), Side::Spine, "L1: back to the spine");
        card.press_at(Button::East, t);
        let t = run(&mut card, t, 1000);
        assert_eq!(side(&card), Side::Front, "A away from the front: the front");
        assert!(card.hints().contains(&("A", "Show back")));
        card.press_at(Button::East, t);
        run(&mut card, t, 1000);
        assert_eq!(side(&card), Side::Back, "A on the front: the back");
        // L1 from the front goes round to the back.
        card.press_at(Button::East, t);
        let t = run(&mut card, t, 2000);
        card.press_at(Button::L1, t);
        run(&mut card, t, 1000);
        assert_eq!(side(&card), Side::Back);
    }

    #[test]
    fn a_finger_turns_it_and_taps_its_side_buttons() {
        use crate::touch::Phase;
        let mut card = card_on_spin();
        let t0 = Instant::now();
        card.press_at(Button::East, t0);
        let (w, h) = (1280.0, 720.0);
        let buttons = Some([(100, 600, 200, 80), (400, 600, 200, 80), (700, 600, 200, 80)]);
        let insp = card.inspect_mut().unwrap();
        insp.touch(Phase::Down, (300.0, 300.0), (w, h), buttons, t0);
        for i in 1..=8u64 {
            insp.touch(Phase::Move, (300.0 + 30.0 * i as f32, 300.0), (w, h), buttons, t0 + Duration::from_millis(16 * i));
        }
        insp.touch(Phase::Up, (540.0, 300.0), (w, h), buttons, t0 + Duration::from_millis(400));
        assert!(yaw(&card) > 0.5, "a drag turns it: {}", yaw(&card));
        let insp = card.inspect_mut().unwrap();
        let t = t0 + Duration::from_millis(1000);
        insp.touch(Phase::Down, (790.0, 640.0), (w, h), buttons, t);
        let side = insp.touch(Phase::Up, (790.0, 640.0), (w, h), buttons, t + Duration::from_millis(50));
        assert_eq!(side, Some(Side::Back), "a tap on Back");
        run(&mut card, t, 1500);
        assert!((yaw(&card).rem_euclid(std::f32::consts::TAU) - PI).abs() < 1e-3);
    }

    #[test]
    fn sleep_stops_held_spin_and_active_drag_so_box_never_keeps_turning() {
        let mut card = card_on_spin();
        let t0 = Instant::now();
        card.press_at(Button::East, t0);
        card.press_at(Button::Right, t0);
        card.press_at(Button::Up, t0);
        let t1 = run(&mut card, t0, 400);
        let yaw_at_sleep = yaw(&card);
        assert!(yaw_at_sleep > 0.5, "box turned while Right was held");
        assert_eq!(card.inspect().unwrap().spin.held(), (1, 1));

        // Simulate sleep starting while Right/Up are held (release lost during suspend).
        card.cancel_inspect_for_sleep();
        let spin = &card.inspect().unwrap().spin;
        assert_eq!(spin.held(), (0, 0), "sleep clears held turn and tilt");
        assert!(!spin.moving() && !spin.dragging(), "sleep halts motion and drag");
        assert_eq!(spin.wake(t1), None, "sleeping/woken box schedules no frames");

        // Advancing time after wake must keep the box completely still at its angle.
        let t2 = run(&mut card, t1, 1000);
        assert!((yaw(&card) - yaw_at_sleep).abs() < 1e-5, "box must not keep turning after sleep");
        assert_eq!(card.inspect().unwrap().spin.wake(t2), None);
    }
}
