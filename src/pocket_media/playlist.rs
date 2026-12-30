//! What plays, and what plays after it: the episodes of a series or the tracks of an album, shuffle and repeat, when a
//! film counts as watched, and when the next episode starts on its own.

/// What happens at the end of a title.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

/// The titles of one folder in the order they play. It knows places, not files: the caller keeps those.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Playlist {
    /// Every title once, in playing order.
    order: Vec<usize>,
    at: usize,
    pub repeat: Repeat,
}

impl Playlist {
    /// `count` titles, starting with `first`. None when there is nothing to play.
    pub fn new(count: usize, first: usize) -> Option<Playlist> {
        (count > 0).then(|| Playlist { order: (0..count).collect(), at: first.min(count - 1), repeat: Repeat::Off })
    }

    /// The title that plays.
    pub fn now(&self) -> usize {
        self.order[self.at]
    }

    /// The title after this one, as L1 and R1 go: `Repeat::One` holds a title only at its end, not against a button.
    pub fn next(&self) -> Option<usize> {
        self.place(true).map(|p| self.order[p])
    }

    pub fn previous(&self) -> Option<usize> {
        self.place(false).map(|p| self.order[p])
    }

    fn place(&self, forward: bool) -> Option<usize> {
        let last = self.order.len() - 1;
        match (forward, self.at) {
            (true, at) if at < last => Some(at + 1),
            (false, at) if at > 0 => Some(at - 1),
            _ if self.repeat != Repeat::All => None,
            (true, _) => Some(0),
            (false, _) => Some(last),
        }
    }

    /// Goes on to the next or previous title. False at the end of the list, and nothing changes.
    pub fn step(&mut self, forward: bool) -> bool {
        let to = self.place(forward);
        self.at = to.unwrap_or(self.at);
        to.is_some()
    }

    /// The title ended by itself. None: that was the last one.
    pub fn ended(&mut self) -> Option<usize> {
        (self.repeat == Repeat::One || self.step(true)).then(|| self.now())
    }

    /// Mixes the titles, or puts them back in order. The one that plays goes on, and each of the others still comes once.
    pub fn shuffle(&mut self, on: bool, mut seed: u64) {
        let now = self.now();
        self.order.sort_unstable();
        self.at = now;
        if on {
            self.order.swap(0, now);
            self.at = 0;
            for left in (2..self.order.len()).rev() {
                // SplitMix64: any seed will do, zero too.
                seed = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
                let mut z = (seed ^ (seed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
                self.order.swap(left, 1 + ((z ^ (z >> 31)) % left as u64) as usize);
            }
        }
    }
}

/// Watched: 95 % of it, or less than a minute to go. A clip of up to ten minutes only at its very end.
pub fn is_done(pos_ms: u64, dur_ms: u64) -> bool {
    if dur_ms <= 10 * 60_000 {
        return dur_ms > 0 && pos_ms >= dur_ms;
    }
    pos_ms >= dur_ms - dur_ms / 20 || dur_ms.saturating_sub(pos_ms) < 60_000
}

/// Seconds between the end of an episode and the next one.
pub const COUNTDOWN_MS: u64 = 10_000;
/// Episodes that start on their own before the player is asked whether anyone is still there.
pub const UNATTENDED: u32 = 3;

/// What to do between two episodes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Between {
    /// "Next episode" in so many milliseconds.
    Counting(u64),
    Start,
    /// Nobody pressed a button for three episodes: wait for one.
    Ask,
}

/// Counts from the real end of an episode to the next. It is fed the time that passed while awake, so sleep stops it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NextEpisode {
    unattended: u32,
    waited_ms: u64,
}

impl NextEpisode {
    /// Someone pressed a button.
    pub fn touched(&mut self) {
        self.unattended = 0;
    }

    /// The episode is over; the count begins.
    pub fn ended(&mut self) {
        self.waited_ms = 0;
    }

    pub fn tick(&mut self, awake_ms: u64) -> Between {
        if self.unattended >= UNATTENDED {
            return Between::Ask;
        }
        self.waited_ms = self.waited_ms.saturating_add(awake_ms);
        if self.waited_ms < COUNTDOWN_MS {
            return Between::Counting(COUNTDOWN_MS - self.waited_ms);
        }
        self.unattended += 1;
        self.waited_ms = 0;
        Between::Start
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_goes_on_ends_and_repeats() {
        assert_eq!(Playlist::new(0, 0), None);
        let mut p = Playlist::new(3, 1).unwrap();
        assert_eq!((p.now(), p.previous(), p.next()), (1, Some(0), Some(2)));
        assert_eq!((p.ended(), p.ended(), p.now()), (Some(2), None, 2), "the last one stays where it is");
        assert_eq!((p.step(true), p.next(), p.now()), (false, None, 2));
        p.repeat = Repeat::All;
        assert_eq!((p.next(), p.ended(), p.previous()), (Some(0), Some(0), Some(2)));
        p.repeat = Repeat::One;
        assert_eq!((p.ended(), p.next()), (Some(0), Some(1)), "it repeats at its end, a button still goes on");
        assert_eq!(Playlist::new(2, 9).unwrap().now(), 1);
    }

    #[test]
    fn a_shuffled_list_plays_every_title_once_and_the_current_one_goes_on() {
        for count in 1..12 {
            for seed in 0..20 {
                let mut p = Playlist::new(count, count / 2).unwrap();
                p.shuffle(true, seed);
                assert_eq!(p.now(), count / 2);
                let mut heard = vec![p.now()];
                heard.extend(std::iter::from_fn(|| p.ended()));
                let last = *heard.last().unwrap();
                heard.sort_unstable();
                assert_eq!(heard, (0..count).collect::<Vec<_>>());
                p.shuffle(false, seed);
                assert_eq!((p.now(), p.previous()), (last, last.checked_sub(1)), "back in order");
            }
        }
        let orders: std::collections::BTreeSet<Vec<usize>> = (0..20)
            .map(|seed| {
                let mut p = Playlist::new(8, 0).unwrap();
                p.shuffle(true, seed);
                p.order
            })
            .collect();
        assert!(orders.len() > 10, "{} orders from 20 seeds", orders.len());
    }

    #[test]
    fn watched_is_near_the_end_of_a_film_and_the_very_end_of_a_clip() {
        const MIN: u64 = 60_000;
        for (pos, dur, done) in [
            (0, 0, false),
            (94 * MIN, 100 * MIN, false),
            (95 * MIN, 100 * MIN, true),
            (10 * MIN + 1, 11 * MIN, true),
            (10 * MIN, 11 * MIN, false),
            (9 * MIN + 59_000, 10 * MIN, false),
            (10 * MIN, 10 * MIN, true),
            (200 * MIN, 100 * MIN, true),
        ] {
            assert_eq!(is_done(pos, dur), done, "{pos} of {dur}");
        }
    }

    #[test]
    fn the_next_episode_counts_down_and_asks_after_three() {
        let mut n = NextEpisode::default();
        for _ in 0..UNATTENDED {
            n.ended();
            assert_eq!(n.tick(4000), Between::Counting(6000));
            // Asleep: no time is fed, nothing goes on.
            assert_eq!(n.tick(0), Between::Counting(6000));
            assert_eq!(n.tick(6000), Between::Start);
        }
        n.ended();
        assert_eq!(n.tick(60_000), Between::Ask);
        n.touched();
        assert_eq!(n.tick(1000), Between::Counting(9000));
    }
}
