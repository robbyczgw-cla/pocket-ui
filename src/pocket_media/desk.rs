//! The desk: the page with the bar and the buttons over a film or an album, and what both players and every page agree on.
//!
//! A player ([`Player`]) takes [`Command`]s and tells its [`State`]; it is the host on Linux and the media activity on
//! Android. The desk itself knows neither: [`Desk`] turns keys and fingers into [`Act`]s. A finger or a held key moves only
//! the preview on the bar, and letting go sends one seek.

use super::identity::Kind;
use crate::pad::Button;
use crate::touch::Area;

const CONFIRM: Button = Button::East;
const CANCEL: Button = Button::South;

/// A finger on the lower screen. The app's own touch follows one finger and knows no cancel, Android's window tells both.
/// The desk's keys that stay where not all of them fit: what X opens (shuffle, repeat, sound, subtitles) is found nowhere else.
pub const LEAD: &[&str] = &["A", "B", "X"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finger {
    Down,
    Move,
    Up,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Opening,
    Buffering,
    Playing,
    Paused,
    Ended,
    Failed,
}

/// A sound or subtitle track, with its language as the file has it (`ja`), or empty.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Track {
    pub id: i64,
    pub lang: String,
    pub name: String,
}

/// What the player last said. The bar goes on by itself between two of these.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct State {
    /// The number the title was loaded with: what is said of an earlier one doesn't count.
    pub item: u64,
    pub phase: Phase,
    pub pos_us: u64,
    /// When that was, on the monotonic clock in nanoseconds.
    pub at_mono_ns: u64,
    /// Unknown while opening, and for good in a file that doesn't say.
    pub dur_us: Option<u64>,
    pub audio: Vec<Track>,
    pub subs: Vec<Track>,
    /// The ids of the ones chosen.
    pub audio_now: Option<i64>,
    pub sub_now: Option<i64>,
}

impl State {
    /// Where the title is at `now_ns`.
    pub fn pos_at(&self, now_ns: u64) -> u64 {
        let on = if self.phase == Phase::Playing { now_ns.saturating_sub(self.at_mono_ns) / 1000 } else { 0 };
        let pos = self.pos_us.saturating_add(on);
        self.dur_us.map_or(pos, |d| pos.min(d))
    }
}

/// How a film fills the screen (Y).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Look {
    #[default]
    Whole,
    /// The middle of a wide film, 4:3.
    Cut43,
    Crt,
    /// An old wide film inside a 4:3 picture.
    Tv43,
}

impl Look {
    pub fn next(self) -> Look {
        match self {
            Look::Whole => Look::Cut43,
            Look::Cut43 => Look::Crt,
            Look::Crt => Look::Tv43,
            Look::Tv43 => Look::Whole,
        }
    }

    /// The name [`progress::Series::look`](super::progress::Series::look) keeps.
    pub fn id(self) -> &'static str {
        match self {
            Look::Whole => "",
            Look::Cut43 => "cut43",
            Look::Crt => "crt",
            Look::Tv43 => "tv43",
        }
    }

    /// An unknown name, from a later version, is the whole picture.
    pub fn from_id(id: &str) -> Look {
        [Look::Cut43, Look::Crt, Look::Tv43].into_iter().find(|l| l.id() == id).unwrap_or_default()
    }
}

/// What the player can be asked for. Of several seeks the latest counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Play,
    Pause,
    SeekTo(u64),
    SeekBy(i64),
    Audio(i64),
    /// None: no subtitles.
    Subtitles(Option<i64>),
    /// Subtitles earlier (negative) or later.
    SubtitleOffsetMs(i32),
    Look(Look),
    /// The picture off, the sound on.
    Dark(bool),
    /// The chapters of a title from this one on, answered with [`Signal::Chapters`](super::backend::Signal::Chapters).
    Chapters { item: u64, from: u32 },
    /// Save the place and end.
    Quit,
}

/// A title to play, opened by the app. The name goes along only as the label its place is saved under.
pub struct Load {
    pub item: u64,
    pub media: super::identity::Media,
    pub file: super::backend::Span,
    pub subtitles: Option<super::backend::Span>,
    pub at_ms: u64,
    pub audio: String,
    pub sub: String,
    pub look: Look,
}

/// Whoever plays: the host on Linux, the media activity on Android. Nothing here waits.
pub trait Player {
    fn load(&mut self, load: Load) -> std::io::Result<()>;
    /// `wish`: what this side's player counts up to know whether the title was wished for before the device went silent. Then it is
    /// opened and stays paused. A player that is told of the silence in another way needs no number.
    fn load_wished(&mut self, load: Load, _wish: u64) -> std::io::Result<()> {
        self.load(load)
    }
    fn send(&mut self, command: Command);
    /// What it last said; None before the first word and after its end.
    fn state(&self) -> Option<State>;
}

/// What a key or a finger on the desk means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Send(Command),
    /// The next or the previous title.
    Step(bool),
    /// "Next episode?": L1 or R1 was pressed once.
    AskStep(bool),
    /// Sound and subtitles of a film, shuffle and repeat of an album (X).
    Menu,
    /// The album's tracks.
    Titles,
    /// Save and go back.
    Back,
}

/// How long a first L1 or R1 waits for the second.
pub const CONFIRM_MS: u64 = 3000;
/// How long the desk stays over a film that plays.
pub const SHOWN_MS: u64 = 5000;
/// Without a key or finger, the lower screen's desk goes dim.
pub const DIM_MS: u64 = 10_000;
const STEP_US: i64 = 10_000_000;
const LEAP_US: i64 = 60_000_000;

/// The bar under a finger or a held key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Drag {
    finger: Option<u64>,
    /// What the bar belonged to when it was taken: another title or another layout ends the gesture.
    item: u64,
    layout: u64,
    to_us: u64,
    /// The key was only tapped so far: this far from where the title is, whatever jump is still on its way.
    tap: Option<i64>,
}

#[derive(Clone, Debug, Default)]
pub struct Desk {
    drag: Option<Drag>,
    asked: Option<(bool, u64)>,
    look: Look,
    touched_ms: u64,
    /// START put the desk away or up; None: it comes with a key and goes by itself.
    pinned: Option<bool>,
}

impl Desk {
    pub fn new(look: Look, now_ms: u64) -> Desk {
        Desk { look, touched_ms: now_ms, ..Desk::default() }
    }

    /// Whether the desk is on the screen: always over music and while nothing moves.
    pub fn shown(&self, kind: Kind, state: &State, now_ms: u64) -> bool {
        self.drag.is_some() || kind == Kind::Music || state.phase != Phase::Playing || self.pinned.unwrap_or(now_ms.saturating_sub(self.touched_ms) < SHOWN_MS)
    }

    pub fn dim(&self, now_ms: u64) -> bool {
        self.drag.is_none() && now_ms.saturating_sub(self.touched_ms) >= DIM_MS
    }

    /// The bar is under a finger.
    pub fn dragged(&self) -> bool {
        self.drag.is_some_and(|d| d.finger.is_some())
    }

    /// Someone is there: a desk that was gone or dim is there again.
    pub fn wake(&mut self, now_ms: u64) {
        self.touched_ms = now_ms;
    }

    pub fn look(&self) -> Look {
        self.look
    }

    /// The place the bar shows: under the finger, or where the title is.
    pub fn bar_us(&self, state: &State, now_ns: u64) -> u64 {
        self.drag.filter(|d| d.item == state.item).map_or_else(|| state.pos_at(now_ns), |d| d.to_us)
    }

    /// A key went down, or repeats while it is `held`. Left and right take the bar, and the one seek comes with [`Self::released`].
    pub fn key(&mut self, b: Button, held: bool, kind: Kind, state: &State, now_ms: u64, now_ns: u64) -> Option<Act> {
        let shown = self.shown(kind, state, now_ms);
        self.touched_ms = now_ms;
        let asked = self.asked.take().filter(|(_, at)| now_ms.saturating_sub(*at) < CONFIRM_MS);
        let seek = |by: i64| Some(Act::Send(Command::SeekBy(by)));
        let along = match b {
            Button::Left => Some(-STEP_US),
            Button::Right => Some(STEP_US),
            _ => None,
        };
        if let (Some(by), Some(dur)) = (along, state.dur_us) {
            let tap = (!held && self.drag.is_none()).then_some(by);
            let to = self.bar_us(state, now_ns).saturating_add_signed(by);
            self.drag = Some(Drag { finger: None, item: state.item, layout: 0, to_us: to.min(dur), tap });
            return None;
        }
        // Nothing else repeats.
        if held {
            return None;
        }
        let video = kind == Kind::Video;
        match b {
            CONFIRM => Some(Act::Send(if state.phase == Phase::Playing { Command::Pause } else { Command::Play })),
            CANCEL => Some(Act::Back),
            // Without a length there is no bar to take.
            Button::Left | Button::Right => along.and_then(seek),
            Button::Down if video => seek(-LEAP_US),
            Button::Up if video => seek(LEAP_US),
            Button::Up | Button::Down => Some(Act::Titles),
            Button::L1 | Button::R1 => {
                let forward = b == Button::R1;
                if !video || asked.is_some_and(|(f, _)| f == forward) {
                    return Some(Act::Step(forward));
                }
                self.asked = Some((forward, now_ms));
                Some(Act::AskStep(forward))
            }
            Button::North => Some(Act::Menu),
            Button::West if video => {
                self.look = self.look.next();
                Some(Act::Send(Command::Look(self.look)))
            }
            Button::Select if !video => Some(Act::Send(Command::Dark(true))),
            Button::Start => {
                self.pinned = Some(!shown);
                None
            }
            _ => None,
        }
    }

    /// A key went up: the bar is let go.
    pub fn released(&mut self, state: &State) -> Option<Act> {
        self.let_go(None, state)
    }

    /// A finger on the bar. `layout` changes with everything that moves the bar.
    #[allow(clippy::too_many_arguments)]
    pub fn finger(&mut self, id: u64, phase: Finger, x: f32, y: f32, bar: Area, layout: u64, state: &State, now_ms: u64) -> Option<Act> {
        let asleep = self.dim(now_ms);
        self.touched_ms = now_ms;
        let place = |dur: u64| (((x - bar.x as f32) / bar.w.max(1) as f32).clamp(0.0, 1.0) as f64 * dur as f64) as u64;
        match (phase, self.drag) {
            // The first touch of a dimmed desk only wakes it.
            (Finger::Down, None) if !asleep && bar.contains(x, y) => {
                self.drag = state.dur_us.map(|d| Drag { finger: Some(id), item: state.item, layout, to_us: place(d), tap: None });
            }
            // A second finger ends the gesture.
            (Finger::Down, _) => self.drag = None,
            (Finger::Move, Some(d)) if d.finger == Some(id) => {
                let still = d.item == state.item && d.layout == layout;
                self.drag = state.dur_us.filter(|_| still).map(|dur| Drag { to_us: place(dur), ..d });
            }
            (Finger::Up, Some(d)) if d.finger == Some(id) && d.layout == layout => return self.let_go(Some(id), state),
            (Finger::Up | Finger::Cancel, _) => self.drag = None,
            _ => {}
        }
        None
    }

    fn let_go(&mut self, finger: Option<u64>, state: &State) -> Option<Act> {
        let d = self.drag.filter(|d| d.finger == finger)?;
        self.drag = None;
        (d.item == state.item).then_some(Act::Send(d.tap.map_or(Command::SeekTo(d.to_us), Command::SeekBy)))
    }
}

/// The monotonic clock [`State::at_mono_ns`] is told on.
pub fn now_ns() -> u64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: t is a valid timespec for the call to fill.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
}

pub fn now_ms() -> u64 {
    now_ns() / 1_000_000
}

/// `1:02:03`, `12:31`.
pub fn clock(us: u64) -> String {
    let s = us / 1_000_000;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: u64 = 60_000_000;
    const BAR: Area = Area { x: 100, y: 400, w: 1000, h: 40 };

    fn state(phase: Phase) -> State {
        State { item: 1, phase, pos_us: 10 * MIN, at_mono_ns: 0, dur_us: Some(100 * MIN), audio: vec![], subs: vec![], audio_now: None, sub_now: None }
    }

    fn press(d: &mut Desk, b: Button, kind: Kind, s: &State, ms: u64) -> Option<Act> {
        d.key(b, false, kind, s, ms, 0)
    }

    #[test]
    fn the_keys_of_a_film_and_of_an_album() {
        let (playing, paused) = (state(Phase::Playing), state(Phase::Paused));
        let mut d = Desk::default();
        let by = |s: i64| Some(Act::Send(Command::SeekBy(s * 1_000_000)));
        for (b, film, album) in [
            (CONFIRM, Some(Act::Send(Command::Pause)), Some(Act::Send(Command::Pause))),
            (CANCEL, Some(Act::Back), Some(Act::Back)),
            (Button::Down, by(-60), Some(Act::Titles)),
            (Button::Up, by(60), Some(Act::Titles)),
            (Button::North, Some(Act::Menu), Some(Act::Menu)),
            (Button::West, Some(Act::Send(Command::Look(Look::Cut43))), None),
            (Button::Select, None, Some(Act::Send(Command::Dark(true)))),
            (Button::R1, Some(Act::AskStep(true)), Some(Act::Step(true))),
        ] {
            assert_eq!((press(&mut d, b, Kind::Video, &playing, 0), press(&mut d, b, Kind::Music, &playing, 0)), (film, album), "{b:?}");
        }
        assert_eq!(press(&mut d, CONFIRM, Kind::Video, &paused, 0), Some(Act::Send(Command::Play)));
    }

    #[test]
    fn left_and_right_seek_once_however_long_they_are_held() {
        let s = state(Phase::Playing);
        for (b, by) in [(Button::Left, -STEP_US), (Button::Right, STEP_US)] {
            for repeats in [0, 1, 5] {
                let mut d = Desk::default();
                let mut acts: Vec<Act> = (0..=repeats).filter_map(|i| d.key(b, i > 0, Kind::Video, &s, 0, 0)).collect();
                assert_eq!(d.bar_us(&s, 0), (10 * MIN).saturating_add_signed(by * (repeats + 1)), "the bar shows where it goes");
                acts.extend(d.released(&s));
                acts.extend(d.released(&s));
                // A tap counts from where the title is going, so that three quick ones are 30 s.
                let to = (10 * MIN).saturating_add_signed(by * (repeats + 1));
                assert_eq!(acts, [Act::Send(if repeats == 0 { Command::SeekBy(by) } else { Command::SeekTo(to) })], "{b:?}, {repeats} repeats");
            }
            // Without a length there is no bar, and the key itself is the jump.
            let (mut d, endless) = (Desk::default(), State { dur_us: None, ..s.clone() });
            assert_eq!((press(&mut d, b, Kind::Music, &endless, 0), d.released(&endless)), (Some(Act::Send(Command::SeekBy(by))), None));
        }
    }

    #[test]
    fn another_episode_takes_the_same_button_twice() {
        let (s, mut d) = (state(Phase::Playing), Desk::default());
        let mut at = |b, ms| press(&mut d, b, Kind::Video, &s, ms);
        assert_eq!((at(Button::R1, 0), at(Button::R1, 1000)), (Some(Act::AskStep(true)), Some(Act::Step(true))));
        assert_eq!((at(Button::R1, 2000), at(Button::L1, 2100)), (Some(Act::AskStep(true)), Some(Act::AskStep(false))), "the other way asks again");
        assert_eq!(at(Button::L1, 2100 + CONFIRM_MS), Some(Act::AskStep(false)), "too late");
        at(CONFIRM, 6000);
        assert_eq!(at(Button::L1, 6100), Some(Act::AskStep(false)), "another key in between");
    }

    #[test]
    fn a_held_key_and_a_finger_seek_once_when_let_go() {
        let s = state(Phase::Paused);
        let mut d = Desk::default();
        for _ in 0..30 {
            assert_eq!(d.key(Button::Right, true, Kind::Video, &s, 0, 0), None);
        }
        assert_eq!(d.bar_us(&s, 0), 15 * MIN);
        assert_eq!((d.released(&s), d.released(&s)), (Some(Act::Send(Command::SeekTo(15 * MIN))), None));

        let mut touch = |id, phase, x| d.finger(id, phase, x, 420.0, BAR, 7, &s, 0);
        assert_eq!((touch(1, Finger::Down, 200.0), touch(1, Finger::Move, 400.0), touch(1, Finger::Move, 600.0)), (None, None, None));
        assert_eq!((touch(1, Finger::Up, 600.0), touch(1, Finger::Up, 600.0)), (Some(Act::Send(Command::SeekTo(50 * MIN))), None));
        assert_eq!((touch(2, Finger::Down, 100.0), touch(2, Finger::Move, 9999.0)), (None, None));
        assert_eq!(touch(2, Finger::Up, 9999.0), Some(Act::Send(Command::SeekTo(100 * MIN))), "past the end is the end");
    }

    #[test]
    fn a_gesture_ends_with_a_second_finger_another_title_or_another_layout() {
        let s = state(Phase::Playing);
        let next = State { item: 2, ..s.clone() };
        let up = |d: &mut Desk, layout, s: &State| d.finger(1, Finger::Up, 600.0, 420.0, BAR, layout, s, 0);
        let taken = || {
            let mut d = Desk::default();
            d.finger(1, Finger::Down, 600.0, 420.0, BAR, 7, &s, 0);
            d
        };
        assert!(up(&mut taken(), 7, &s).is_some());
        assert_eq!((up(&mut taken(), 7, &next), up(&mut taken(), 8, &s)), (None, None));
        for (id, phase) in [(2, Finger::Down), (1, Finger::Cancel)] {
            let mut d = taken();
            d.finger(id, phase, 300.0, 420.0, BAR, 7, &s, 0);
            assert_eq!(up(&mut d, 7, &s), None, "{phase:?}");
        }
        // Dimmed: the first touch wakes the desk and nothing else.
        let mut d = Desk::default();
        d.finger(1, Finger::Down, 600.0, 420.0, BAR, 7, &s, DIM_MS);
        assert_eq!((d.finger(1, Finger::Up, 600.0, 420.0, BAR, 7, &s, DIM_MS), d.dim(DIM_MS)), (None, false));
    }

    #[test]
    fn the_bar_goes_on_between_two_words_and_only_while_it_plays() {
        let second = 1_000_000_000;
        let s = state(Phase::Playing);
        assert_eq!(s.pos_at(5 * second), 10 * MIN + 5_000_000);
        assert_eq!(s.pos_at(9000 * second), 100 * MIN, "not past the end");
        assert_eq!(state(Phase::Buffering).pos_at(5 * second), 10 * MIN);
        assert_eq!(["0:07", "12:31", "1:02:03"], [clock(7_900_000), clock(751_000_000), clock(3_723_000_000)]);
    }

    #[test]
    fn the_desk_leaves_a_film_that_plays_and_stays_over_everything_else() {
        let (playing, paused) = (state(Phase::Playing), state(Phase::Paused));
        let mut d = Desk::new(Look::Whole, 0);
        assert!(d.shown(Kind::Video, &playing, SHOWN_MS - 1) && !d.shown(Kind::Video, &playing, SHOWN_MS));
        assert!(d.shown(Kind::Video, &paused, 99_999) && d.shown(Kind::Music, &playing, 99_999));
        for shown in [true, false, true] {
            press(&mut d, Button::Start, Kind::Video, &playing, 50_000);
            assert_eq!(d.shown(Kind::Video, &playing, 90_000), shown);
        }
        assert!([Look::Whole, Look::Cut43, Look::Crt, Look::Tv43].iter().all(|l| Look::from_id(l.id()) == *l));
        assert_eq!(Look::from_id("hologram"), Look::Whole);
    }
}
