//! When rewind takes a state of the running game, and when it had better not.
//!
//! `retro_serialize` has to run on the game's thread and no part of it can be put off, so a state costs its whole time in
//! one refresh. Taking fewer of them lowers the average, never that peak: a state that does not fit into what the game
//! leaves of a refresh costs a picture every time. So two rules decide:
//!
//! - **The peak.** The refresh's other work and the slowest of the last states fit into `PEAK` of a refresh, or this
//!   refresh goes without one. If most of the states taken broke that, rewind is too slow for the game here and stops.
//! - **The average.** States take `SHARE` of the time at most: every `stride`-th refresh gets one, up to `STRIDE_MAX`.
//!   Slower at once, denser only after `CALM_MS` without a reason against it.
//!
//! Only a game that has shown a picture is asked about (`rewind_recorder`): a core that is still starting says nothing
//! about either.
//!
//! Everything is measured: no clock, no thread and no list of emulators in here, so Linux and Android decide alike.

/// Most memory a state may take. Two of them (the newest one and the buffer the next is written into) leave
/// `DELTA_ROOM` of `play_speed::REWIND_BYTES` for the differences.
pub const MAX_STATE: usize = (crate::play_speed::REWIND_BYTES - DELTA_ROOM) / 2;
const DELTA_ROOM: usize = 8 << 20;

/// The sparsest a history gets: every sixth refresh, ten states a second.
pub const STRIDE_MAX: u32 = 6;
/// The share of a refresh the game's work and a state may fill together.
const PEAK: f32 = 0.9;
/// The share of the time states may take on average.
const SHARE: f32 = 0.15;
/// States looked at together, and judged for the first time.
const SAMPLES: usize = 5;
/// That many of `SAMPLES` past the peak: too slow.
const TOO_MANY: usize = 3;
/// A denser history has to look affordable for this long.
const CALM_MS: f32 = 10_000.0;
/// One slow state (another program had the CPU) must not end the history: after this many refreshes without a state
/// it is tried again if the usual one fits.
const RETRY: u32 = 30;
/// Without a single state for as long as the history reaches, there is nothing left to go back to: too slow.
const STARVED: u32 = crate::play_speed::REWIND_FRAMES as u32;

/// Why rewind stopped for this game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Off {
    TooSlow,
    TooLarge,
}

/// One refresh in which the game ran.
#[derive(Clone, Copy, Debug)]
pub struct Load {
    /// What it cost the game's thread besides the state, waiting for the display left out.
    pub work_ms: f32,
    /// Time from one of the game's pictures to the next (`frame_ms`).
    pub period_ms: f32,
    pub fast_forward: bool,
}

impl Load {
    /// What a state may take now.
    fn room(&self) -> f32 {
        self.period_ms * PEAK - self.work_ms
    }
}

/// Time between two of the game's pictures: a game locked to every second refresh of a 120 Hz panel has both for its
/// work, one that goes by time (50 fps on 60 Hz) only the refresh it is in.
pub fn frame_ms(pacer: &crate::core_pacing::Pacer, refresh_ms: f32) -> f32 {
    refresh_ms * pacer.refreshes_per_frame().unwrap_or(1) as f32
}

/// The last few of a measurement.
#[derive(Clone, Default)]
struct Recent<T>(std::collections::VecDeque<T>);

impl<T: Copy> Recent<T> {
    fn add(&mut self, v: T) {
        if self.0.len() == SAMPLES {
            self.0.pop_front();
        }
        self.0.push_back(v);
    }
}

#[derive(Clone)]
pub struct Pace {
    stride: u32,
    /// Refreshes since the last state, or since the last try.
    waited: u32,
    /// The first state is not judged: its buffers are new and the caches cold.
    first_done: bool,
    judged: bool,
    serialize_ms: Recent<f32>,
    past_peak: Recent<bool>,
    calm_ms: f32,
    /// Refreshes in a row that had no room for the state that was due.
    heavy: u32,
    off: Option<Off>,
}

impl Default for Pace {
    fn default() -> Self {
        Pace {
            stride: STRIDE_MAX,
            waited: 0,
            first_done: false,
            judged: false,
            serialize_ms: Recent::default(),
            past_peak: Recent::default(),
            calm_ms: 0.0,
            heavy: 0,
            off: None,
        }
    }
}

impl Pace {
    /// Rewind stopped for this game, until `Pace` starts anew.
    pub fn off(&self) -> Option<Off> {
        self.off
    }

    /// Every how many refreshes a state is taken now.
    pub fn stride(&self) -> u32 {
        self.stride
    }

    /// The due state is waiting for a lighter moment.
    pub fn waiting(&self) -> bool {
        self.heavy > 0
    }

    /// Asked once in every refresh the game ran: whether to take a state in it.
    pub fn due(&mut self, load: Load) -> bool {
        if self.off.is_some() {
            return false;
        }
        self.waited = self.waited.saturating_add(1);
        self.calm_ms += load.period_ms;
        if self.waited < if load.fast_forward { STRIDE_MAX } else { self.stride } {
            return false;
        }
        let fits = if self.judged {
            self.slowest() <= load.room() || (self.heavy >= RETRY && self.usual() <= load.room())
        } else if load.fast_forward {
            // Several frames in one refresh say nothing about ordinary play: the first look waits for that.
            return false;
        } else {
            load.room() > 0.0
        };
        if fits {
            return true;
        }
        self.calm_ms = 0.0;
        if !load.fast_forward {
            self.heavy += 1;
            if self.heavy >= STARVED {
                self.off = Some(Off::TooSlow);
            }
        }
        false
    }

    /// A state was taken in a refresh `due` said yes to; `ms`: its time on the game's thread.
    pub fn took(&mut self, ms: f32, load: Load) {
        self.waited = 0;
        self.heavy = 0;
        if !std::mem::replace(&mut self.first_done, true) {
            return;
        }
        self.serialize_ms.add(ms);
        if !load.fast_forward {
            self.past_peak.add(ms > load.room());
        }
        if self.past_peak.0.iter().filter(|p| **p).count() >= TOO_MANY {
            self.off = Some(Off::TooSlow);
            return;
        }
        if self.serialize_ms.0.len() < SAMPLES {
            return;
        }
        let wanted = self.wanted_stride(load.period_ms);
        if !std::mem::replace(&mut self.judged, true) || wanted >= self.stride || self.calm_ms >= CALM_MS {
            self.stride = wanted;
            self.calm_ms = 0.0;
        }
    }

    /// The core gave no state this time: asked again at the usual distance.
    pub fn refused(&mut self) {
        self.waited = 0;
    }

    /// The core asked for more than `MAX_STATE`.
    pub fn too_large(&mut self) {
        self.off = Some(Off::TooLarge);
    }

    fn wanted_stride(&self, period_ms: f32) -> u32 {
        let s = &self.serialize_ms.0;
        let mean = s.iter().sum::<f32>() / s.len().max(1) as f32;
        ((mean / (period_ms * SHARE) - 1e-3).ceil().max(1.0) as u32).min(STRIDE_MAX)
    }

    fn slowest(&self) -> f32 {
        self.serialize_ms.0.iter().copied().fold(0.0, f32::max)
    }

    /// The middle one of the last states.
    fn usual(&self) -> f32 {
        let mut s: Vec<f32> = self.serialize_ms.0.iter().copied().collect();
        s.sort_by(f32::total_cmp);
        s.get(s.len() / 2).copied().unwrap_or(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: f32 = 1000.0 / 60.0;

    fn load(work_ms: f32) -> Load {
        Load { work_ms, period_ms: P, fast_forward: false }
    }

    /// Plays `refreshes` with `work` ms each, a state costing `cost`; returns how many states were taken.
    fn play(p: &mut Pace, refreshes: u32, cost: f32, load: Load) -> u32 {
        (0..refreshes)
            .filter(|_| {
                let yes = p.due(load);
                if yes {
                    p.took(cost, load);
                }
                yes
            })
            .count() as u32
    }

    /// Past the first look: six states at every sixth refresh.
    fn settled(cost: f32, work: f32) -> Pace {
        let mut p = Pace::default();
        assert_eq!(play(&mut p, 36, cost, load(work)), 6);
        p
    }

    #[test]
    fn the_cost_of_a_state_sets_the_distance() {
        // (state ms, the game's own ms, distance; None: stopped as too slow)
        for (cost, work, want) in [
            (0.3, 4.0, Some(1)),
            (2.4, 6.0, Some(1)),
            (2.6, 6.0, Some(2)),
            (6.0, 8.0, Some(3)),
            (9.0, 5.0, Some(4)),
            (14.0, 0.5, Some(6)),
            (6.0, 9.5, None),
            (25.0, 8.0, None),
            (50.0, 1.0, None),
        ] {
            let mut p = Pace::default();
            play(&mut p, 36, cost, load(work));
            assert_eq!((p.off().is_none()).then_some(p.stride()), want, "{cost} ms on top of {work} ms");
            assert_eq!(p.off().is_some(), p.off() == Some(Off::TooSlow));
        }
    }

    #[test]
    fn a_slow_core_costs_at_most_a_handful_of_pictures() {
        let mut p = Pace::default();
        let taken = play(&mut p, 3600, 25.0, load(8.0));
        assert!(taken <= 5, "{taken} states of 25 ms before it stopped");
        assert_eq!(p.off(), Some(Off::TooSlow));
        assert_eq!(play(&mut p, 3600, 0.1, load(1.0)), 0, "stopped stays stopped");
    }

    #[test]
    fn a_heavy_scene_goes_without_states_and_the_history_goes_on_after_it() {
        let mut p = settled(6.0, 7.0);
        assert_eq!(play(&mut p, 300, 6.0, load(7.0)), 100);
        assert_eq!(play(&mut p, 600, 6.0, load(13.0)), 0, "13 + 6 ms are more than a refresh");
        assert!(p.waiting() && p.off().is_none());
        assert_eq!(play(&mut p, 300, 6.0, load(7.0)), 100, "at once, and as dense as before");
    }

    #[test]
    fn a_minute_without_a_single_state_is_too_slow() {
        let mut p = settled(6.0, 7.0);
        play(&mut p, STARVED - 1, 6.0, load(13.0));
        assert_eq!(p.off(), None);
        play(&mut p, 10, 6.0, load(13.0));
        assert_eq!(p.off(), Some(Off::TooSlow), "the player hears why nothing comes back");
        // A game that never has any room at all gets the same answer.
        let mut p = Pace::default();
        assert_eq!(play(&mut p, STARVED + 10, 6.0, load(20.0)), 0);
        assert_eq!(p.off(), Some(Off::TooSlow));
    }

    #[test]
    fn sparser_at_once_denser_only_after_ten_calm_seconds() {
        let mut p = settled(1.0, 5.0);
        assert_eq!(p.stride(), 1);
        play(&mut p, 12, 6.0, load(5.0));
        assert_eq!(p.stride(), 3, "a fifth of a second later");
        play(&mut p, 590, 1.0, load(5.0));
        assert_eq!(p.stride(), 3, "not yet 10 s of cheap states");
        play(&mut p, 40, 1.0, load(5.0));
        assert_eq!(p.stride(), 1, "over 10 s of them");
    }

    #[test]
    fn a_heavy_moment_starts_the_calm_over() {
        let mut p = settled(6.0, 5.0);
        play(&mut p, 550, 1.0, load(5.0));
        play(&mut p, 6, 1.0, load(16.0));
        play(&mut p, 590, 1.0, load(5.0));
        assert_eq!(p.stride(), 3);
        play(&mut p, 40, 1.0, load(5.0));
        assert_eq!(p.stride(), 1);
    }

    #[test]
    fn one_slow_state_does_not_end_the_history() {
        let mut p = settled(1.0, 8.0);
        assert!(p.due(load(8.0)));
        p.took(40.0, load(8.0));
        assert!(p.off().is_none());
        let taken = play(&mut p, 600, 1.0, load(8.0));
        assert!(taken > 100, "{taken} states in the 10 s after it");
    }

    #[test]
    fn fast_forward_keeps_to_every_sixth_refresh_and_judges_nothing() {
        let fast = Load { fast_forward: true, ..load(12.0) };
        let mut p = settled(1.0, 4.0);
        assert_eq!(play(&mut p, 60, 1.0, fast), 10);
        assert_eq!(play(&mut p, 60, 1.0, load(4.0)), 60, "ordinary play is as dense as before");
        // No room beside the extra frames: no state, and no verdict from it either.
        let mut p = settled(6.0, 4.0);
        assert_eq!(play(&mut p, STARVED * 2, 6.0, fast), 0);
        assert_eq!(p.off(), None);
        // Fast-forward from the first second on: the first look waits for ordinary play.
        let mut p = Pace::default();
        assert_eq!(play(&mut p, 600, 6.0, fast), 0);
        play(&mut p, 36, 6.0, load(8.0));
        assert_eq!((p.stride(), p.off()), (3, None));
    }

    #[test]
    fn twenty_mebibytes_are_the_limit() {
        assert_eq!(MAX_STATE, 20 << 20);
        assert!(2 * MAX_STATE + (8 << 20) <= 48 << 20 && 2 * (MAX_STATE + 1) + (8 << 20) > 48 << 20);
    }

    #[test]
    fn a_state_too_large_stops_for_good() {
        let mut p = Pace::default();
        assert!((0..STRIDE_MAX).any(|_| p.due(load(2.0))));
        p.too_large();
        assert_eq!(p.off(), Some(Off::TooLarge));
        assert_eq!(play(&mut p, 600, 1.0, load(2.0)), 0);
    }

    #[test]
    fn a_fast_panel_gives_a_60_fps_game_both_its_refreshes() {
        use crate::core_pacing::Pacer;
        let ms = |fps: f64, hz: f64| frame_ms(&Pacer::new(fps, hz), (1000.0 / hz) as f32);
        assert!((ms(60.0, 120.0) - P).abs() < 0.01);
        assert!((ms(59.94, 60.0) - P).abs() < 0.01);
        assert!((ms(50.0, 60.0) - P).abs() < 0.01, "by time: the next refresh may be a frame's again");
        // The same game and costs on either panel: the same decision.
        for hz in [60.0, 120.0] {
            let l = Load { work_ms: 7.0, period_ms: ms(60.0, hz), fast_forward: false };
            let mut p = Pace::default();
            play(&mut p, 36, 6.0, l);
            assert_eq!((p.stride(), p.off()), (3, None), "{hz} Hz");
        }
    }
}
