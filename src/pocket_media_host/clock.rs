//! What time it is in a film: the moment of it that is heard right now.
//!
//! The sound card is the only clock. The writer counts the frames the driver took and asks it from time to time how many of them it has
//! not played yet; in between, sound passes at its own rate. Nothing here follows the screen: 800 frames for each picture of a
//! 59.94 Hz panel would be 600 ms short after ten minutes.
//!
//! Times are microseconds: `at` on this process's own clock ([`now_us`]), `pts` in the film.

use std::collections::VecDeque;
use std::sync::OnceLock;
use std::time::Instant;

/// After this long without word from the driver the time counts as a guess (`Heard::sure`).
pub const UNSURE_AFTER_US: i64 = 500_000;
/// The file's own times may be off by this much (Matroska rounds them to whole milliseconds) before silence is put in or sound cut.
const SLACK_US: i64 = 20_000;
/// The file's time jumped, forwards or backwards: such a step is no gap to fill.
const JUMP_AHEAD_US: i64 = 5_000_000;
const JUMP_BACK_US: i64 = 500_000;

/// Microseconds since the first call in this process.
pub fn now_us() -> i64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_micros() as i64
}

pub fn frames_to_us(frames: i64, rate: u32) -> i64 {
    frames * 1_000_000 / i64::from(rate.max(1))
}

pub fn us_to_frames(us: i64, rate: u32) -> i64 {
    us * i64::from(rate.max(1)) / 1_000_000
}

/// A frame of the output and a moment that belong together.
#[derive(Clone, Copy, Debug)]
struct At {
    at_us: i64,
    frame: i64,
}

/// From this frame of the output on, the film is at `pts_us`, and goes on from there or stands still.
#[derive(Clone, Copy, Debug)]
struct Mark {
    frame: i64,
    pts_us: i64,
    runs: bool,
}

impl Mark {
    fn time(&self, frame: i64, rate: u32) -> i64 {
        self.pts_us + if self.runs { frames_to_us(frame - self.frame, rate) } else { 0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Heard {
    pub pts_us: i64,
    /// Everything the driver took has been played.
    pub all: bool,
    /// The driver has said lately how far it is.
    pub sure: bool,
}

/// The clock of one stream of sound, kept by its writer.
#[derive(Clone, Debug)]
pub struct AudioClock {
    rate: u32,
    /// Frames the driver took.
    written: i64,
    marks: VecDeque<Mark>,
    /// The time shown until sound is heard.
    held_us: i64,
    /// When sound started (again), and the frame heard then.
    started: Option<At>,
    /// The driver's last word since then.
    known: Option<At>,
    /// The next frame starts the sound anew.
    idle: bool,
    /// The frames written last belong to the film: the next ones need no mark.
    timed: bool,
    /// Never back behind this frame.
    floor: i64,
}

impl AudioClock {
    pub fn new(rate: u32) -> AudioClock {
        AudioClock { rate, written: 0, marks: VecDeque::new(), held_us: 0, started: None, known: None, idle: true, timed: false, floor: 0 }
    }

    /// Other sound from here on, which starts at `pts_us`: a jump, another track, another film, or an output opened anew.
    pub fn restart(&mut self, pts_us: i64) {
        *self = AudioClock { held_us: pts_us, ..AudioClock::new(self.rate) };
    }

    /// The writer has nothing to write (a pause, or the film doesn't keep up). What the driver has is still heard.
    pub fn idle(&mut self) {
        self.idle = true;
    }

    /// The driver took `frames`; the first of them belongs to `pts_us`.
    pub fn accepted(&mut self, pts_us: i64, frames: usize, at_us: i64) {
        if frames == 0 {
            return;
        }
        self.start(at_us);
        if !self.timed {
            self.marks.push_back(Mark { frame: self.written, pts_us, runs: true });
            self.timed = true;
        }
        self.written += frames as i64;
    }

    /// The driver took `frames` of silence that have no time in the film: it stands still while they are heard.
    pub fn silence(&mut self, frames: usize, at_us: i64) {
        if frames == 0 {
            return;
        }
        self.start(at_us);
        if self.marks.back().is_none_or(|m| m.runs) {
            let pts_us = self.marks.back().map_or(self.held_us, |m| m.time(self.written, self.rate));
            self.marks.push_back(Mark { frame: self.written, pts_us, runs: false });
            self.timed = false;
        }
        self.written += frames as i64;
    }

    fn start(&mut self, at_us: i64) {
        if self.idle {
            // The time doesn't move until the driver says how far it is.
            let frame = self.frame(at_us);
            self.floor = frame;
            self.started = Some(At { at_us, frame });
            (self.known, self.idle, self.timed) = (None, false, false);
        }
    }

    /// The driver has taken nothing since `restart`.
    pub fn is_empty(&self) -> bool {
        self.written == 0
    }

    /// Whether the driver has to be asked now: nothing is known since the sound started.
    pub fn wants_delay(&self) -> bool {
        self.known.is_none()
    }

    /// How long after `at_us` the next frame written will be heard. None: the driver hasn't said yet.
    pub fn ahead_us(&self, at_us: i64) -> Option<i64> {
        // Headphones may be further behind than anything written so far, and `frame` never goes back behind the first one.
        self.known.map(|known| frames_to_us((self.written - self.run(known, at_us)).max(0), self.rate))
    }

    /// The driver has still `delay_us` to play. None, when it doesn't say: then its last word goes on counting.
    pub fn delay(&mut self, delay_us: Option<u64>, at_us: i64) {
        let Some(delay) = delay_us else { return };
        self.floor = self.frame(at_us);
        let delay = us_to_frames(i64::try_from(delay).unwrap_or(i64::MAX / 1_000_000).min(60_000_000), self.rate);
        self.known = Some(At { at_us, frame: self.written - delay });
        while self.marks.get(1).is_some_and(|m| m.frame <= self.floor) {
            self.marks.pop_front();
        }
    }

    fn run(&self, from: At, at_us: i64) -> i64 {
        from.frame + us_to_frames(at_us - from.at_us, self.rate)
    }

    /// The frame heard at `at_us`.
    fn frame(&self, at_us: i64) -> i64 {
        let frame = match (self.known, self.started) {
            (Some(known), _) => self.run(known, at_us),
            // Nobody knows when the first of it is heard. A guess would jump, now or with the driver's first word.
            (None, Some(start)) => start.frame,
            (None, None) => 0,
        };
        frame.clamp(self.floor, self.written.max(self.floor))
    }

    pub fn heard(&self, at_us: i64) -> Heard {
        let frame = self.frame(at_us);
        let pts_us = self.mark(frame).map_or(self.held_us, |m| m.time(frame, self.rate));
        let sure = self.known.is_some_and(|k| at_us - k.at_us < UNSURE_AFTER_US);
        Heard { pts_us, all: frame >= self.written, sure }
    }

    fn mark(&self, frame: i64) -> Option<&Mark> {
        self.marks.iter().rev().find(|m| m.frame <= frame)
    }

    /// The film's sound is heard, not the silence before it.
    pub fn sounds(&self, at_us: i64) -> bool {
        self.known.is_some() && self.mark(self.frame(at_us)).is_some_and(|m| m.runs)
    }

    /// Frames the driver took that nobody has heard: lost when it closes now.
    pub fn unheard(&self, at_us: i64) -> usize {
        (self.written - self.frame(at_us)) as usize
    }
}

/// The time where no sound gives it: a film without any, and after the last of it.
#[derive(Clone, Copy, Debug, Default)]
pub struct WallClock {
    base_us: i64,
    since: Option<i64>,
}

impl WallClock {
    pub fn set(&mut self, pts_us: i64, runs: bool, at_us: i64) {
        *self = WallClock { base_us: pts_us, since: runs.then_some(at_us) };
    }

    pub fn time(&self, at_us: i64) -> i64 {
        self.base_us + self.since.map_or(0, |since| at_us - since)
    }
}

/// What to do with a block of sound before it is written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Place {
    /// Frames of silence to put before it.
    pub silence: usize,
    /// Frames to leave out at its start.
    pub skip: usize,
}

/// Makes the file's sound one piece without gaps, so that counting frames is counting time.
#[derive(Clone, Copy, Debug)]
pub struct Timeline {
    rate: u32,
    start_us: Option<i64>,
    frames: i64,
    /// Added to the file's times since they jumped.
    shift_us: i64,
    /// No sound of the file has come yet.
    fresh: bool,
}

impl Timeline {
    /// `start_us`: the sound begins exactly there. None: with the first block, but never before 0.
    pub fn new(rate: u32, start_us: Option<i64>) -> Timeline {
        Timeline { rate, start_us, frames: 0, shift_us: 0, fresh: true }
    }

    /// The time of the next frame; None before the first block of a film that starts wherever it starts.
    pub fn next_us(&self) -> Option<i64> {
        self.start_us.map(|start| start + frames_to_us(self.frames, self.rate))
    }

    pub fn shift_us(&self) -> i64 {
        self.shift_us
    }

    /// Where the file's block of `frames` from `pts_us` belongs; one without a time follows the one before, or is the first. It counts
    /// as written.
    pub fn place(&mut self, pts_us: Option<i64>, frames: usize) -> Place {
        let next = match self.next_us() {
            Some(next) => next,
            None => *self.start_us.insert(pts_us.unwrap_or(0).max(0)),
        };
        let pts_us = pts_us.unwrap_or(next - self.shift_us);
        let mut off = pts_us + self.shift_us - next;
        if !self.fresh && !(-JUMP_BACK_US..=JUMP_AHEAD_US).contains(&off) {
            self.shift_us -= off;
            off = 0;
        }
        if !self.fresh && off.abs() <= SLACK_US {
            off = 0;
        }
        let silence = us_to_frames(off.max(0), self.rate) as usize;
        let skip = (us_to_frames((-off).max(0), self.rate) as usize).min(frames);
        self.fresh &= skip == frames;
        self.frames += (silence + frames - skip) as i64;
        Place { silence, skip }
    }

    /// Silence instead of sound that doesn't come, up to `pts_us`: its frames, which count as written.
    pub fn silence_until(&mut self, pts_us: i64) -> usize {
        let from = self.next_us().unwrap_or(pts_us);
        self.start_us.get_or_insert(pts_us);
        let frames = us_to_frames((pts_us - from).max(0), self.rate);
        self.frames += frames;
        frames as usize
    }
}

/// The picture to show: the newest that belongs before the middle of the time it will be seen. `pts` are the times of the pictures at
/// hand, in order, `time_us` the film's when the screen shows it, `tick_us` how long the screen shows it.
pub fn pick(pts: impl IntoIterator<Item = i64>, time_us: i64, tick_us: i64) -> Option<usize> {
    pts.into_iter().take_while(|pts| *pts <= time_us + tick_us / 2).enumerate().last().map(|(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    /// A sound card with a buffer of `ring` frames that plays at exactly its rate, and a writer that keeps it full in blocks of 256.
    struct Card {
        clock: AudioClock,
        ring: i64,
        written: i64,
        blocks: u64,
        /// The driver's word, given the true delay: a test makes it fail or lie.
        says: fn(i64, u64) -> Option<u64>,
    }

    impl Card {
        fn new(says: fn(i64, u64) -> Option<u64>) -> Card {
            let mut clock = AudioClock::new(RATE);
            clock.restart(0);
            Card { clock, ring: 3072, written: 0, blocks: 0, says }
        }

        /// Everything the writer does up to `at_us`; the card starts at 0.
        fn run_to(&mut self, at_us: i64) {
            while self.written + 256 - self.ring <= us_to_frames(at_us, RATE) {
                let played = (self.written + 256 - self.ring).max(0);
                let at = frames_to_us(played, RATE);
                self.clock.accepted(frames_to_us(self.written, RATE), 256, at);
                self.written += 256;
                self.blocks += 1;
                if self.clock.wants_delay() || self.blocks % 8 == 0 {
                    self.clock.delay((self.says)(frames_to_us(self.written - played, RATE), self.blocks), at);
                }
            }
        }
    }

    #[test]
    fn t19_ten_minutes_on_a_59_94_hz_panel_stay_with_the_sound() {
        let mut card = Card::new(|delay, _| Some(delay as u64));
        let mut last = 0;
        for vsync in 0..35_964i64 {
            let at = vsync * 1_001_000_000 / 60_000;
            card.run_to(at);
            let heard = card.clock.heard(at).pts_us;
            assert!((heard - at).abs() <= 1_000, "after {at} us the film is at {heard}");
            assert!(heard >= last, "never backwards");
            last = heard;
        }
        assert!(last > 599_900_000, "{last}");
    }

    #[test]
    fn t20_a_driver_that_does_not_say_its_delay_for_300_ms_moves_nothing() {
        let mut card = Card::new(|delay, block| (!(400..460).contains(&block)).then_some(delay as u64));
        let (from, to) = (frames_to_us(400 * 256, RATE), frames_to_us(460 * 256, RATE));
        assert!(to - from > 300_000);
        let mut last = 0;
        for at in (0..4_000_000).step_by(5_000) {
            card.run_to(at);
            let heard = card.clock.heard(at);
            assert!((heard.pts_us - at).abs() <= 1_000 && heard.pts_us >= last, "{at}: {heard:?}");
            assert!(heard.sure, "{at}: less than half a second without word");
            last = heard.pts_us;
        }
    }

    #[test]
    fn t20_before_the_drivers_first_word_the_time_stands_and_then_it_is_right() {
        // The word comes just before and after half a second, and much later: `from` is the first write that gets one.
        for from in [1, 80, 93, 94, 95, 140] {
            let mut card = Card::new(|_, _| None);
            let mut last = 0;
            for at in (0..1_500_000).step_by(1_000) {
                while card.written + 256 - card.ring <= us_to_frames(at, RATE) {
                    let played = (card.written + 256 - card.ring).max(0);
                    let now = frames_to_us(played, RATE);
                    // Now and then the driver takes a block in two parts.
                    let parts = if card.blocks % 5 == 0 { [100, 156] } else { [256, 0] };
                    for part in parts {
                        card.clock.accepted(frames_to_us(card.written, RATE), part, now);
                        card.written += part as i64;
                    }
                    card.blocks += 1;
                    if card.blocks >= from && (card.clock.wants_delay() || card.blocks % 8 == 0) {
                        card.clock.delay(Some(frames_to_us(card.written - played, RATE) as u64), now);
                    }
                }
                let known = card.blocks >= from;
                let heard = card.clock.heard(at);
                assert_eq!(!card.clock.wants_delay(), known, "{from}: {at}");
                assert!((heard.pts_us - if known { at } else { 0 }).abs() <= 1_000 && heard.pts_us >= last, "{from}: at {at} the film is at {heard:?}");
                assert_eq!(heard.sure, known);
                last = heard.pts_us;
            }
        }
        let mut lost = Card::new(|delay, block| (block < 400).then_some(delay as u64));
        lost.run_to(3_000_000);
        assert!(!lost.clock.heard(3_000_000).sure, "a guess since its last word");
        assert!((lost.clock.heard(3_000_000).pts_us - 3_000_000).abs() < 1_000);
    }

    #[test]
    fn silence_that_is_not_the_films_moves_no_time() {
        let mut clock = AudioClock::new(RATE);
        clock.restart(3_000_000);
        clock.silence(4_800, 0);
        assert_eq!((clock.ahead_us(0), clock.sounds(0)), (None, false));
        clock.delay(Some(100_000), 0);
        assert_eq!(clock.ahead_us(40_000), Some(60_000));
        clock.accepted(3_000_000, 4_800, 50_000);
        assert_eq!([99_000, 100_000, 150_000].map(|at| (clock.heard(at).pts_us, clock.sounds(at))), [(3_000_000, false), (3_000_000, true), (3_050_000, true)]);
        // It runs dry at 3.1 s and starts again after some more silence.
        clock.idle();
        clock.silence(480, 300_000);
        clock.accepted(3_100_000, 4_800, 300_000);
        clock.delay(Some(110_000), 300_000);
        assert_eq!([300_000, 309_000, 330_000].map(|at| clock.heard(at).pts_us), [3_100_000, 3_100_000, 3_120_000]);
    }

    /// Headphones that are behind by more than there is so far: the time stands still, and the rest is as long as the driver says.
    #[test]
    fn a_rest_longer_than_everything_written_is_named_in_full() {
        let mut clock = AudioClock::new(RATE);
        clock.restart(7_000_000);
        clock.accepted(7_000_000, 960, 0);
        clock.delay(Some(400_000), 0);
        assert_eq!((clock.ahead_us(0), clock.ahead_us(150_000), clock.ahead_us(900_000)), (Some(400_000), Some(250_000), Some(0)));
        assert_eq!((clock.heard(150_000).pts_us, clock.heard(390_000).pts_us), (7_000_000, 7_010_000));
    }

    #[test]
    fn a_pause_holds_the_time_and_the_sound_after_it_starts_where_it_stopped() {
        let mut clock = AudioClock::new(RATE);
        clock.restart(10_000_000);
        assert_eq!(clock.heard(0).pts_us, 10_000_000);
        clock.accepted(10_000_000, 4_800, 0);
        clock.delay(Some(100_000), 0);
        clock.idle();
        assert_eq!(clock.heard(50_000).pts_us, 10_050_000, "the rest is still heard");
        assert_eq!(clock.heard(9_000_000), Heard { pts_us: 10_100_000, all: true, sure: false });
        clock.accepted(10_100_000, 480, 9_000_000);
        assert_eq!(clock.heard(9_300_000).pts_us, 10_100_000, "no word from the driver yet");
        clock.delay(Some(10_000), 9_300_000);
        assert_eq!(clock.heard(9_304_000).pts_us, 10_104_000);
        assert_eq!(clock.unheard(9_304_000), 288);
    }

    /// The pictures a panel shows: for every refresh the number of the picture.
    fn shown(pts: &[i64], hz: f64, seconds: f64) -> Vec<usize> {
        let tick = 1e6 / hz;
        let mut at = 0;
        (0..(seconds * hz) as usize)
            .map(|vsync| {
                at += pick(pts[at..].iter().copied(), (vsync as f64 * tick) as i64, tick as i64).unwrap_or(0);
                at
            })
            .collect()
    }

    #[test]
    fn t21_every_frame_rate_shows_the_pictures_of_the_ideal_list() {
        for (num, den) in [(24_000, 1001), (24, 1), (25, 1), (30_000, 1001), (30, 1), (50, 1), (60_000, 1001), (60, 1)] {
            for hz in [60.0, 60_000.0 / 1001.0] {
                let seconds = 60.0;
                let fps = f64::from(num) / f64::from(den);
                let pts: Vec<i64> = (0..(seconds * fps) as i64 + 2).map(|i| i * 1_000_000 * i64::from(den) / i64::from(num)).collect();
                let got = shown(&pts, hz, seconds);
                for (vsync, picture) in got.iter().enumerate() {
                    let ideal = (vsync as f64 / hz + 0.5 / hz) * fps;
                    // Exactly between two pictures either is right.
                    let near_edge = (ideal - ideal.round()).abs() < 1e-3;
                    assert!(*picture == ideal as usize || near_edge && picture.abs_diff(ideal.round() as usize) <= 1, "{fps} on {hz}, refresh {vsync}: {picture}, not {ideal}");
                }
                let mut runs: Vec<usize> = got.chunk_by(|a, b| a == b).map(<[usize]>::len).collect();
                (runs.remove(0), runs.pop());
                let (least, most) = (runs.iter().min().unwrap(), runs.iter().max().unwrap());
                assert!(most - least <= 1, "{fps} on {hz}: pictures stay {least} to {most} refreshes");
            }
        }
        // 25 on 60: 2 and 3 refreshes in an even mix, 12 in every 5 pictures.
        let pts: Vec<i64> = (0..200).map(|i| i * 40_000).collect();
        let runs: Vec<usize> = shown(&pts, 60.0, 4.0).chunk_by(|a, b| a == b).map(<[usize]>::len).collect();
        assert!(runs[1..90].windows(5).all(|w| w.iter().sum::<usize>() == 12), "{runs:?}");
    }

    #[test]
    fn t21_pictures_at_uneven_times_are_shown_at_theirs() {
        let pts = [0, 40_000, 500_000, 516_000, 533_000, 2_000_000];
        let got = shown(&pts, 60.0, 2.5);
        for (vsync, picture) in got.iter().enumerate() {
            let middle = ((vsync as f64 + 0.5) * 1e6 / 60.0) as i64;
            let ideal = pts.iter().rposition(|p| *p <= middle).unwrap();
            assert!(*picture == ideal || (pts[ideal] - middle).abs() < 5, "refresh {vsync}: {picture}, not {ideal}");
        }
    }

    #[test]
    fn sound_becomes_one_piece_that_starts_at_the_target() {
        let mut t = Timeline::new(RATE, Some(12_000_000));
        assert_eq!(t.place(Some(11_990_000), 960), Place { silence: 0, skip: 480 }, "cut at the target");
        assert_eq!(t.place(Some(12_011_000), 480), Place::default(), "a rounded time is no gap");
        assert_eq!(t.place(Some(12_120_000), 480), Place { silence: 4_800, skip: 0 });
        assert_eq!(t.place(Some(12_080_000), 4_800), Place { silence: 0, skip: 2_400 }, "an overlap");
        assert_eq!(t.next_us(), Some(12_180_000));
        // The file's clock starts again at 0: the film goes on, and so do the pictures with the same step.
        assert_eq!(t.place(Some(0), 480), Place::default());
        assert_eq!((t.shift_us(), t.next_us()), (12_180_000, Some(12_190_000)));
        assert_eq!(t.place(Some(10_000), 480), Place::default());

        let mut late = Timeline::new(RATE, Some(0));
        assert_eq!(late.place(Some(7_000_000), 480), Place { silence: 336_000, skip: 0 }, "sound that starts late is no jump");
        let mut early = Timeline::new(RATE, None);
        assert_eq!(early.place(Some(-20_000), 1_440), Place { silence: 0, skip: 960 }, "nothing before 0");
        let mut unnamed = Timeline::new(RATE, Some(2_000_000));
        assert_eq!([None, Some(2_010_000), None].map(|pts| unnamed.place(pts, 480)), [Place::default(); 3], "sound without a time follows on");
        assert_eq!(unnamed.next_us(), Some(2_030_000));
        let mut none = Timeline::new(RATE, Some(1_000_000));
        assert_eq!(none.silence_until(1_100_000), 4_800);
        assert_eq!(none.silence_until(1_100_000), 0);
    }
}
