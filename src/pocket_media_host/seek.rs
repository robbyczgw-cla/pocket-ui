//! Jumps, changes of track and other films: one order at a time, and the newest wins.
//!
//! Each order that is begun gets the next `gen`. Everything decoded or written for an earlier one is worthless from that moment on. An
//! order is settled once the old sound is proven gone, the first picture and sound at the target are there and the screen shows nothing
//! older. Without the proof that the sound is gone nothing plays: the order stays stalled, keeps its target, and Play tries again.

/// How long the proof may take before the order counts as stalled.
pub const STALLED_AFTER_US: i64 = 750_000;
/// A jump that takes longer to decode shows the pictures on its way.
pub const SHOWS_WAY_AFTER_US: i64 = 1_500_000;

/// The sound and text track, counted from 0. None: none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tracks {
    pub audio: Option<u32>,
    pub text: Option<u32>,
}

/// What an order wants to change; the rest stays.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Order {
    pub to_us: Option<i64>,
    pub tracks: Option<Tracks>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Job {
    /// The number its sender gave it, for the answer.
    pub n: u64,
    pub gen: u64,
    pub target_us: i64,
    pub tracks: Tracks,
    pub since_us: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// Nothing to do.
    Rest,
    /// Asked for, not begun.
    Asked(Job),
    Running(Job),
    Stalled(Job),
}

/// What an order has reached.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reached {
    /// The old sound can't be heard any more.
    pub silent: bool,
    pub picture: bool,
    pub sound: bool,
    /// The screen has confirmed that it shows no picture and no subtitle of before.
    pub screen: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Settled(Job),
    Stalled(Job),
}

#[derive(Debug)]
pub struct Seeks {
    gen: u64,
    phase: Phase,
}

impl Default for Seeks {
    fn default() -> Seeks {
        Seeks { gen: 0, phase: Phase::Rest }
    }
}

impl Seeks {
    /// The order not settled yet.
    pub fn job(&self) -> Option<Job> {
        match self.phase {
            Phase::Rest => None,
            Phase::Asked(job) | Phase::Running(job) | Phase::Stalled(job) => Some(job),
        }
    }

    /// The order being carried out.
    pub fn running(&self) -> Option<Job> {
        if let Phase::Running(job) = self.phase { Some(job) } else { None }
    }

    pub fn stalled(&self) -> Option<Job> {
        if let Phase::Stalled(job) = self.phase { Some(job) } else { None }
    }

    /// The `gen` of everything that counts now.
    pub fn gen(&self) -> u64 {
        self.gen
    }

    /// A new order. What an unsettled one wanted and this one leaves open still holds: a change of track during a jump ends at the
    /// jump's target, with one answer. `here_us` and `now` are the film's time and tracks without one. Returns the number of the order
    /// this one replaces, if it had no answer yet.
    pub fn ask(&mut self, n: u64, order: Order, here_us: i64, now: Tracks) -> Option<u64> {
        let (old, stalled) = (self.job(), self.stalled().is_some());
        let target_us = order.to_us.or(old.map(|j| j.target_us)).unwrap_or(here_us).max(0);
        let tracks = order.tracks.or(old.map(|j| j.tracks)).unwrap_or(now);
        self.phase = Phase::Asked(Job { n, gen: 0, target_us, tracks, since_us: 0 });
        old.filter(|_| !stalled).map(|j| j.n)
    }

    /// The order to begin now, with its `gen`.
    pub fn begin(&mut self, at_us: i64) -> Option<Job> {
        let Phase::Asked(job) = self.phase else { return None };
        self.gen += 1;
        let job = Job { gen: self.gen, since_us: at_us, ..job };
        self.phase = Phase::Running(job);
        Some(job)
    }

    /// The running order turns out to get other tracks or another place than it wanted.
    pub fn change(&mut self, change: impl FnOnce(&mut Job)) {
        if let Phase::Running(job) = &mut self.phase {
            change(job);
        }
    }

    pub fn check(&mut self, reached: Reached, at_us: i64) -> Option<Outcome> {
        let job = self.running()?;
        if reached.silent && reached.picture && reached.sound && reached.screen {
            self.phase = Phase::Rest;
            return Some(Outcome::Settled(job));
        }
        // Slow decoding is no stall, and nor is a driver that is still in time.
        if reached.silent || at_us - job.since_us < STALLED_AFTER_US {
            return None;
        }
        self.phase = Phase::Stalled(job);
        Some(Outcome::Stalled(job))
    }

    /// The order at hand is given up: it is never settled, and nothing decoded for it counts.
    pub fn give_up(&mut self) {
        self.gen += 1;
        self.phase = Phase::Rest;
    }

    /// Play on a stalled order: it begins anew if the old sound is gone by now. False: it isn't.
    pub fn again(&mut self, silent: bool) -> bool {
        if let (Phase::Stalled(job), true) = (self.phase, silent) {
            self.phase = Phase::Asked(job);
        }
        self.stalled().is_none()
    }

    /// The film's sound hangs while it plays: it stops where it is, as an order that is stalled there.
    pub fn stall(&mut self, here_us: i64, tracks: Tracks, at_us: i64) -> Job {
        self.gen += 1;
        let job = Job { n: 0, gen: self.gen, target_us: here_us, tracks, since_us: at_us };
        self.phase = Phase::Stalled(job);
        job
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Reached = Reached { silent: true, picture: true, sound: true, screen: true };
    const FRENCH: Tracks = Tracks { audio: Some(1), text: Some(0) };

    fn to(to_us: i64) -> Order {
        Order { to_us: Some(to_us), tracks: None }
    }

    #[test]
    fn t24_a_change_of_track_during_a_jump_keeps_its_target_and_one_answer_comes() {
        let mut s = Seeks::default();
        assert_eq!(s.ask(1, to(60_000_000), 5_000_000, Tracks::default()), None);
        assert_eq!(s.begin(0).unwrap().gen, 1);
        assert_eq!(s.ask(2, Order { to_us: None, tracks: Some(FRENCH) }, 5_000_000, Tracks::default()), Some(1));
        assert_eq!(s.check(ALL, 0), None, "what the first one has reached says nothing about the second");
        let job = s.begin(10).unwrap();
        assert_eq!((job.gen, job.target_us, job.tracks), (2, 60_000_000, FRENCH));
        assert_eq!(s.check(ALL, 20), Some(Outcome::Settled(job)));
        assert_eq!((s.check(ALL, 30), s.job()), (None, None));
        // The other way round: a jump keeps the track asked for.
        s.ask(3, Order { to_us: None, tracks: Some(FRENCH) }, 7_000_000, Tracks::default());
        assert_eq!(s.ask(4, to(1), 7_000_000, Tracks::default()), Some(3));
        assert_eq!(s.job().map(|j| (j.target_us, j.tracks)), Some((1, FRENCH)));
    }

    #[test]
    fn t96_without_proof_that_the_old_sound_is_gone_an_order_stalls_and_play_tries_again() {
        let mut s = Seeks::default();
        s.ask(1, to(9_000_000), 0, Tracks::default());
        let job = s.begin(1_000).unwrap();
        let unproven = Reached { silent: false, ..ALL };
        assert_eq!(s.check(unproven, 750_000), None);
        assert_eq!(s.check(unproven, 751_000), Some(Outcome::Stalled(job)));
        assert_eq!(s.check(ALL, 2_000_000), None, "nothing goes on by itself");
        assert!(!s.again(false));
        assert_eq!(s.stalled(), Some(job), "target and tracks are kept");
        assert!(s.again(true));
        let again = s.begin(4_000_000).unwrap();
        assert_eq!((again.n, again.gen, again.target_us), (1, 2, 9_000_000));
        assert_eq!(s.check(ALL, 4_000_001), Some(Outcome::Settled(again)));
    }

    #[test]
    fn slow_decoding_is_no_stall() {
        let mut s = Seeks::default();
        s.ask(1, to(0), 0, Tracks::default());
        s.begin(0);
        assert_eq!(s.check(Reached { picture: false, ..ALL }, 20_000_000), None);
        assert_eq!(s.check(Reached { screen: false, ..ALL }, 20_000_000), None, "the old picture is still there");
    }
}
