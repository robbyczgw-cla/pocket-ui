//! What one press of the power button is: a short press or a long one (held for `LONG_PRESS`). Pure state machine
//! (no clock of its own, no side effects), so the rules are unit-tested; `sleep.rs` feeds it the key events and does
//! what Settings → System → Sleep & power says (`sleep_settings`: a short press sleeps or turns the screen off, a long
//! one opens the power menu or sleeps).
//!
//! The decision for a short press can only be made when the key goes up (before that it might still
//! become a long one), so it acts at the release, typically 80 to 150 ms after the press.
//! A long press is told while the key is still held (`poll`, from the event loop's timer: the power menu opens then),
//! and its release once more (`LongEnd`: a long press that sleeps sleeps then, so the key is up before the suspend);
//! a long press never also counts as a short one.
//!
//! **In the open power menu** the key is the menu's own way through it, for when the pad is gone (RG556 29.11.2026: the
//! D-pad came through InputPlumber, which hung on a stuck PMIC, while the power key, straight from gpio-keys, still
//! worked; there was no way to Restart). A short press moves to the next entry (`MenuNext`); held for `LONG_PRESS` it
//! says so while held (`MenuHeld`, the menu shows "Let go to confirm") and runs the selected entry when the key goes up
//! (`MenuRun`), so no release arrives while the system suspends or shuts down. The press that opened the menu stays a
//! long press (`LongEnd`): holding on after the menu appears runs nothing.

use std::time::{Duration, Instant};

/// How long the power button must be held to open the power menu.
pub const LONG_PRESS: Duration = Duration::from_millis(800);

/// What the caller does about a power key event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Not ours (logind or the menu handles it): let the event go on.
    Pass,
    /// Consumed; nothing to do yet.
    Swallow,
    /// A short press ended.
    Short,
    /// A long press, while the key is held (or at its release, when the timer didn't catch it before).
    Long,
    /// The key went up after `Long` was told while it was held.
    LongEnd,
    /// A short press in the open power menu: the next entry.
    MenuNext,
    /// A press in the open power menu has been held for `LONG_PRESS`, the key is still down.
    MenuHeld,
    /// A press in the open power menu that was held for `LONG_PRESS` ended: run the selected entry.
    MenuRun,
    /// The same, but the key went up before `MenuHeld` could be told (a busy event loop): run what is selected now.
    MenuRunLate,
}

/// What the power key did in the open power menu, for the menu (`Sleep::take_menu_key`, `quick::Sys::power_key`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuKey {
    /// A short press: the next entry.
    Next,
    /// Held long enough: letting go now runs the selected entry.
    Held,
    /// Let go after "Let go to confirm" showed: run the selected entry, if it still shows (`PowerMenu::armed`).
    Run,
    /// Let go after holding long enough, before "Let go to confirm" could show: run the selected entry.
    RunLate,
}

/// What the caller knows when a press arrives.
#[derive(Clone, Copy, Debug, Default)]
pub struct Gate {
    /// pocket-ui handles the key (the logind inhibitor is held); otherwise logind suspends by itself.
    pub ours: bool,
    /// The press is the one that just woke the device (or its bounce).
    pub guarded: bool,
    /// The power menu is open: a press steps through it (`MenuNext`, `MenuRun`).
    pub menu_open: bool,
}

#[derive(Debug, Default)]
pub struct PowerKey {
    down: Option<Instant>,
    fired: bool,
    /// The press began while the power menu was open: it is the menu's.
    menu: bool,
    /// The input devices (`PadEvent`'s source) that have the key down now.
    holding: Vec<usize>,
}

impl PowerKey {
    /// The key went down on input device `source`. A second report of the same press (two input devices) keeps the first
    /// one's time.
    pub fn press(&mut self, source: usize, now: Instant, gate: Gate) -> Step {
        if !gate.ours {
            return Step::Pass;
        }
        if gate.guarded {
            return Step::Swallow;
        }
        if self.down.is_none() {
            self.down = Some(now);
            self.fired = false;
            self.menu = gate.menu_open;
            self.holding.clear();
        }
        if !self.holding.contains(&source) {
            self.holding.push(source);
        }
        Step::Swallow
    }

    /// The key went up on `source`: `Short` for a short press, `Long` for a long one the timer hadn't caught yet,
    /// `LongEnd` for one `poll` told already, `Pass` for a release whose press was not ours. While another device still
    /// holds the key the press goes on (`Swallow`): a second device that reports the key down and up at once (an echo)
    /// made a held key a short press, which sleeps instead of opening the power menu (R36S hand test 20.11.2026 #16, one
    /// way it can happen; not seen on the device yet).
    pub fn release(&mut self, source: usize, now: Instant) -> Step {
        if self.down.is_none() {
            return Step::Pass;
        }
        self.holding.retain(|s| *s != source);
        if !self.holding.is_empty() {
            return Step::Swallow;
        }
        let Some(since) = self.down.take() else { return Step::Pass };
        let fired = std::mem::take(&mut self.fired);
        let long = now.duration_since(since) >= LONG_PRESS;
        match (std::mem::take(&mut self.menu), fired, long) {
            (true, true, _) => Step::MenuRun,
            (true, false, true) => Step::MenuRunLate,
            (true, false, false) => Step::MenuNext,
            (false, true, _) => Step::LongEnd,
            (false, false, true) => Step::Long,
            (false, false, false) => Step::Short,
        }
    }

    /// Call from the timer: `Long` once, as soon as the key has been held for `LONG_PRESS`.
    pub fn poll(&mut self, now: Instant) -> Step {
        match self.down {
            Some(since) if !self.fired && now.duration_since(since) >= LONG_PRESS => {
                self.fired = true;
                if self.menu { Step::MenuHeld } else { Step::Long }
            }
            _ => Step::Pass,
        }
    }

    /// When `poll` will have something to say, for the event loop's timer.
    pub fn deadline(&self) -> Option<Instant> {
        self.down.filter(|_| !self.fired).map(|since| since + LONG_PRESS)
    }

    /// How long the key has been down (None: it isn't), for the log.
    pub fn held_for(&self, now: Instant) -> Option<Duration> {
        self.down.map(|since| now.saturating_duration_since(since))
    }

    pub fn is_down(&self) -> bool {
        self.down.is_some()
    }

    /// The power menu closed: a press that began in it is forgotten, so its release can't step or run anything in a menu
    /// opened later (Sol review 29.11.2026). A press that opened the menu is left alone.
    pub fn forget_menu_press(&mut self) {
        if self.menu {
            self.cancel();
        }
    }

    /// Forget the key (the device went to sleep or woke up meanwhile).
    pub fn cancel(&mut self) {
        self.down = None;
        self.fired = false;
        self.menu = false;
        self.holding.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OURS: Gate = Gate {
        ours: true,
        guarded: false,
        menu_open: false,
    };

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn a_short_press_is_told_when_the_key_goes_up() {
        let (mut k, t0) = (PowerKey::default(), Instant::now());
        assert_eq!(k.press(0, t0, OURS), Step::Swallow);
        assert_eq!(k.poll(t0 + ms(100)), Step::Pass, "nothing yet while it may still become a long press");
        assert_eq!(k.release(0, t0 + ms(120)), Step::Short);
        assert!(!k.is_down());
        // The next press starts from scratch.
        assert_eq!(k.press(0, t0 + ms(2000), OURS), Step::Swallow);
        assert_eq!(k.release(0, t0 + ms(2100)), Step::Short);
    }

    #[test]
    fn a_long_press_is_told_while_held_and_its_release_once_more() {
        let (mut k, t0) = (PowerKey::default(), Instant::now());
        k.press(0, t0, OURS);
        assert_eq!(k.poll(t0 + LONG_PRESS - ms(1)), Step::Pass);
        assert_eq!(k.poll(t0 + LONG_PRESS), Step::Long);
        assert_eq!(k.poll(t0 + LONG_PRESS + ms(500)), Step::Pass, "only once");
        assert_eq!(k.release(0, t0 + LONG_PRESS + ms(900)), Step::LongEnd, "never a short press after a long one");
        assert!(!k.is_down());
    }

    #[test]
    fn a_release_after_the_threshold_that_the_timer_missed_is_still_a_long_press() {
        let (mut k, t0) = (PowerKey::default(), Instant::now());
        k.press(0, t0, OURS);
        assert_eq!(k.release(0, t0 + LONG_PRESS + ms(50)), Step::Long);
        assert_eq!(k.release(0, t0 + LONG_PRESS + ms(60)), Step::Pass, "a second release has no press");
    }

    #[test]
    fn the_deadline_is_the_threshold_while_the_key_is_down_and_unfired() {
        let (mut k, t0) = (PowerKey::default(), Instant::now());
        assert_eq!(k.deadline(), None);
        k.press(0, t0, OURS);
        assert_eq!(k.deadline(), Some(t0 + LONG_PRESS));
        k.poll(t0 + LONG_PRESS);
        assert_eq!(k.deadline(), None, "fired");
        k.release(0, t0 + ms(2000));
        k.press(0, t0 + ms(3000), OURS);
        k.release(0, t0 + ms(3050));
        assert_eq!(k.deadline(), None, "released");
    }

    #[test]
    fn a_second_device_reporting_the_same_press_does_not_restart_the_clock() {
        let (mut k, t0) = (PowerKey::default(), Instant::now());
        k.press(0, t0, OURS);
        assert_eq!(k.press(0, t0 + ms(500), OURS), Step::Swallow);
        assert_eq!(k.poll(t0 + LONG_PRESS), Step::Long);
    }

    /// R36S hand test 20.11.2026 #16: held, the power key slept instead of opening the menu. If a second device reports the
    /// press and its release at once, the release of that one must not end the press the real key still holds.
    #[test]
    fn an_echo_from_a_second_device_does_not_cut_a_held_press_short() {
        let (mut k, t0) = (PowerKey::default(), Instant::now());
        k.press(1, t0, OURS);
        assert_eq!(k.press(2, t0 + ms(2), OURS), Step::Swallow);
        assert_eq!(k.release(2, t0 + ms(3)), Step::Swallow, "the echo's release: the real key is still down");
        assert_eq!(k.poll(t0 + LONG_PRESS), Step::Long, "held: the power menu");
        assert_eq!(k.release(1, t0 + ms(1500)), Step::LongEnd);
        // A short press on both still is a short press, once.
        k.press(1, t0 + ms(3000), OURS);
        k.press(2, t0 + ms(3001), OURS);
        assert_eq!(k.release(2, t0 + ms(3002)), Step::Swallow);
        assert_eq!(k.release(1, t0 + ms(3120)), Step::Short);
        assert_eq!(k.release(2, t0 + ms(3130)), Step::Pass, "no second short press");
    }

    /// What can't be told apart here: a driver that sends the press and the release together only when the key goes up.
    /// Then pocket-ui never sees the key held, and every press is a short one (the next hand test's log says so: `sleep:
    /// power key down` and `up after N ms`).
    #[test]
    fn a_press_and_release_in_the_same_moment_is_a_short_press() {
        let (mut k, t0) = (PowerKey::default(), Instant::now());
        k.press(1, t0 + ms(1500), OURS);
        assert_eq!(k.release(1, t0 + ms(1500)), Step::Short);
    }

    #[test]
    fn a_release_without_a_press_is_not_ours() {
        let (mut k, t0) = (PowerKey::default(), Instant::now());
        assert_eq!(k.release(0, t0), Step::Pass, "the release of the press that woke the device");
    }

    #[test]
    fn presses_that_are_not_ours_are_not_tracked() {
        let (mut k, t0) = (PowerKey::default(), Instant::now());
        // logind handles the key (no inhibitor): the event goes on, nothing sleeps or opens.
        assert_eq!(k.press(0, t0, Gate { ours: false, ..OURS }), Step::Pass);
        assert_eq!(k.poll(t0 + LONG_PRESS), Step::Pass);
        assert_eq!(k.release(0, t0 + ms(900)), Step::Pass);
        // The press that woke the device: swallowed, and its release neither sleeps nor opens the menu.
        assert_eq!(k.press(0, t0 + ms(1000), Gate { guarded: true, ..OURS }), Step::Swallow);
        assert_eq!(k.poll(t0 + ms(3000)), Step::Pass);
        assert_eq!(k.release(0, t0 + ms(3100)), Step::Pass);
    }

    /// RG556 29.11.2026: the pad was gone (InputPlumber behind a hung PMIC), the power key still came. With the menu open
    /// it steps through it: short = next entry, held = run it at the release. It never sleeps or opens the menu again.
    #[test]
    fn with_the_menu_open_a_short_press_is_next_and_a_held_one_runs_at_the_release() {
        let (mut k, t0) = (PowerKey::default(), Instant::now());
        let open = Gate { menu_open: true, ..OURS };
        assert_eq!(k.press(0, t0, open), Step::Swallow);
        assert_eq!(k.poll(t0 + ms(100)), Step::Pass);
        assert_eq!(k.release(0, t0 + ms(120)), Step::MenuNext, "a short press: the next entry");
        assert_eq!(k.press(0, t0 + ms(1000), open), Step::Swallow);
        assert_eq!(k.poll(t0 + ms(1000) + LONG_PRESS), Step::MenuHeld, "held: told while still down");
        assert_eq!(k.poll(t0 + ms(1000) + LONG_PRESS + ms(300)), Step::Pass, "only once");
        assert_eq!(k.release(0, t0 + ms(2500), ), Step::MenuRun, "runs when the key goes up");
        // Held past the threshold without the timer seeing it: a late run, never a short press.
        k.press(0, t0 + ms(4000), open);
        assert_eq!(k.release(0, t0 + ms(4000) + LONG_PRESS + ms(10)), Step::MenuRunLate);
        // An echo from a second device doesn't cut a held press in the menu short either.
        k.press(1, t0 + ms(6000), open);
        k.press(2, t0 + ms(6001), open);
        assert_eq!(k.release(2, t0 + ms(6002)), Step::Swallow);
        assert_eq!(k.poll(t0 + ms(6000) + LONG_PRESS), Step::MenuHeld);
        assert_eq!(k.release(1, t0 + ms(7500)), Step::MenuRun);
    }

    /// The press that opened the menu (held until it appeared) stays the menu's opener: letting go runs nothing.
    #[test]
    fn the_press_that_opened_the_menu_runs_nothing_when_it_ends() {
        let (mut k, t0) = (PowerKey::default(), Instant::now());
        k.press(0, t0, OURS);
        assert_eq!(k.poll(t0 + LONG_PRESS), Step::Long, "the menu opens");
        // The menu is open now; this is still the same press (a second device's report of it too).
        assert_eq!(k.press(1, t0 + LONG_PRESS + ms(5), Gate { menu_open: true, ..OURS }), Step::Swallow);
        assert_eq!(k.release(1, t0 + LONG_PRESS + ms(6)), Step::Swallow);
        assert_eq!(k.release(0, t0 + ms(2000)), Step::LongEnd, "not a run, not a next");
    }

    /// Where the key is not ours (logind's, NextUI's), the menu keeps the key as before: the event goes on.
    #[test]
    fn with_the_menu_open_a_key_that_is_not_ours_goes_on() {
        let (mut k, t0) = (PowerKey::default(), Instant::now());
        let open = Gate { menu_open: true, ours: false, guarded: false };
        assert_eq!(k.press(0, t0, open), Step::Pass);
        assert_eq!(k.poll(t0 + LONG_PRESS), Step::Pass);
        assert_eq!(k.release(0, t0 + ms(100)), Step::Pass);
    }

    /// Sol review 29.11.2026: a held press in a menu that closed (B, a game ending) must not run an entry later.
    #[test]
    fn a_closed_menu_forgets_the_press() {
        let (mut k, t0) = (PowerKey::default(), Instant::now());
        let open = Gate { menu_open: true, ..OURS };
        k.press(0, t0, open);
        assert_eq!(k.poll(t0 + LONG_PRESS), Step::MenuHeld);
        k.forget_menu_press();
        assert_eq!(k.release(0, t0 + ms(2000)), Step::Pass, "the menu closed: nothing to run");
        // The opener is no menu press: closing the menu leaves it (its release stays LongEnd).
        k.press(0, t0 + ms(3000), OURS);
        k.forget_menu_press();
        assert_eq!(k.release(0, t0 + ms(3000) + LONG_PRESS), Step::Long);
    }

    #[test]
    fn cancel_forgets_a_key_that_was_down() {
        let (mut k, t0) = (PowerKey::default(), Instant::now());
        k.press(0, t0, OURS);
        k.cancel();
        assert_eq!(k.poll(t0 + LONG_PRESS), Step::Pass);
        assert_eq!(k.release(0, t0 + ms(2000)), Step::Pass);
    }
}
