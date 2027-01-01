//! One film or piece of music after another: takes the decoder's pictures, sound and subtitles, keeps them together and answers orders.
//!
//! [`Session::step`] does a bounded amount of work and never waits for the sound; the decoder's answers are the only thing it waits for.
//! [`run`] is the loop around it, for a [`Screen`].
//!
//! The time comes from the sound. Where the file has none it runs by itself: without a sound track, after the last of it, and until the
//! first of it is heard ([`Lead`]).

use super::clock::{frames_to_us, now_us, pick, Timeline, WallClock};
use super::overlay::{self, Bar, Texts};
use super::wire::Why;
use super::seek::{Order, Outcome, Reached, Seeks, Tracks, SHOWS_WAY_AFTER_US, STALLED_AFTER_US};
use crate::audio::media::{MediaAudio, View};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fmt::Debug;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

/// Sound asked of the decoder at once.
const SOUND_FRAMES: u32 = 1024;
/// Packets read in one step, so that orders are heard during a long way to a target.
const PACKETS: usize = 32;
/// So many refusals in a row and the rest of the file is given up.
const REFUSALS: u32 = 64;
/// With less sound than this waiting, and the decoder full of pictures, silence keeps the film going.
const DRY_US: i64 = 100_000;
/// Something is wanted of the decoder, and for this long nothing comes that can be shown or heard: the title is given up. What else it
/// answers meanwhile doesn't count.
const NOTHING_COMES_US: i64 = 5_000_000;
/// Orders are heard again after this much decoding.
const TURN_US: i64 = 100_000;
/// With the screen off only the sound has to be fed, and `STOCK_US` of it is ready.
const DARK_TURN_US: u64 = 100_000;
/// Pictures shown this late, this often in a row: the decoder leaves out what others don't need.
const LATE_US: i64 = 100_000;
const LATE_PICTURES: u32 = 10;
/// The writer has had nothing for this long although the decoder is full of pictures: one of them goes, and it reads on to the sound.
const STARVED_US: i64 = 20_000;
/// Pictures go until the writer has this much; from then on they go in time, with less than half of it.
const FED_US: i64 = 40_000;
/// So much sound is kept aside while the first picture after a jump is still in the decoder (one with several threads gives it late).
/// Without one by then the file has none here.
const SPARE_US: i64 = 500_000;

/// The screen may leave a picture or a text unconfirmed for this long. Then the film ends: nobody can tell what is shown.
pub const SCREEN_LOST_US: i64 = 5_000_000;
/// Asked again after a longer pause than this, the screen gets the whole time anew.
const SCREEN_ASKED_US: i64 = 1_000_000;

/// More chapters than this are left out.
const MAX_CHAPTERS: u32 = 512;
/// Chapters read in one step.
const CHAPTERS_AT_ONCE: usize = 16;
/// The longest title of a chapter, in characters.
pub const MAX_TITLE: usize = 120;
/// The longest list of a [`ChapterPage`] as JSON, in bytes. With what is around it a message stays below 16 KiB.
pub const MAX_CHAPTER_LIST: usize = 15 * 1024;

/// What a call to the decoder brought (`pocket_media_worker::worker::Step`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step<T> {
    Got(T),
    /// No more of the file fits in before something is taken out.
    Full,
    /// Nothing yet: read on first.
    Again,
    End,
}

/// A picture in one of the decoder's slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Picture {
    pub slot: u32,
    /// -1: the file doesn't say.
    pub pts_us: i64,
    pub dur_us: i64,
    pub w: u32,
    pub h: u32,
    pub pitch: u32,
    pub sar: (u32, u32),
}

/// Stereo sound at the output's rate.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sound {
    /// None: the file doesn't say; it follows the block before.
    pub pts_us: Option<i64>,
    pub samples: Vec<i16>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cue {
    pub from_us: i64,
    pub to_us: i64,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Info {
    /// None: the file doesn't say.
    pub dur_us: Option<i64>,
    pub audio_tracks: u32,
    pub text_tracks: u32,
    pub chapters: u32,
    /// There are moving pictures.
    pub video: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chapter {
    /// Counted from 0.
    pub i: u32,
    pub at_us: i64,
    /// At most [`MAX_TITLE`] characters, on one line. Empty: it has none.
    pub title: String,
}

/// Some of a film's chapters, from the one asked for on: as many as fit into one message, and at least one if there is one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ChapterPage {
    pub n: u64,
    /// The film they belong to. Who asked for another one meanwhile throws them away.
    pub item: u64,
    pub from: u32,
    pub list: Vec<Chapter>,
    /// Where the next page starts; None: this was the last.
    pub next: Option<u32>,
}

/// One open file, as `pocket_media_worker::MediaWorker` gives it: the same calls with the same meaning. A slot is written by `video`
/// and free again when the session passes it the next time.
pub trait MediaDecoder {
    type Error: Debug;
    fn open(&mut self, out_rate: u32, threads: u32) -> Result<(), Self::Error>;
    fn info(&mut self) -> Result<Info, Self::Error>;
    /// Chapter `i` of `Info::chapters`: its title and where it starts.
    fn chapter(&mut self, i: u32) -> Result<Cue, Self::Error>;
    /// Reads one packet of the file.
    fn pump(&mut self) -> Result<Step<()>, Self::Error>;
    fn video(&mut self, slot: u32, max_w: u32) -> Result<Step<Picture>, Self::Error>;
    fn audio(&mut self, max_frames: u32, out: &mut Sound) -> Result<Step<()>, Self::Error>;
    fn text(&mut self) -> Result<Step<Cue>, Self::Error>;
    /// To the last entry point before `to_us`: what lies between may still come.
    fn seek(&mut self, to_us: i64) -> Result<(), Self::Error>;
    fn select(&mut self, audio: Option<u32>, text: Option<u32>) -> Result<(), Self::Error>;
    /// 0: every picture, 1: only those others are built on, 2: none.
    fn load(&mut self, level: u32) -> Result<(), Self::Error>;
    fn close(self) -> Result<(), Self::Error>;
    /// The decoder said no to this one call and takes the next.
    fn refused(error: &Self::Error) -> bool;
    fn cause(_error: &Self::Error) -> Why {
        Why::File
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The order is done; the film is at `pos_us` with these tracks.
    Settled { n: u64, item: u64, pos_us: i64, tracks: Tracks },
    /// A newer order took its place.
    Superseded { n: u64 },
    /// The old sound hangs in the driver. The film is paused and keeps the order's target.
    Stalled { n: u64, item: u64, pos_us: i64 },
    /// Play, and the sound still hangs: only a new process can go on from here, once this one is gone.
    NeedsNewHost { item: u64, pos_us: i64, tracks: Tracks },
    /// No sound output opens. The film is paused.
    AudioLost,
    /// The file can't be jumped in; the film goes on where it was.
    NoJumps { n: u64 },
    Ended { item: u64 },
    Failed { item: u64, cause: Why, why: String },
    /// The screen has confirmed nothing for [`SCREEN_LOST_US`]. The film is over, silent, and where it was last seen.
    ScreenLost { item: u64 },
    /// This screen can't draw texts over the picture, subtitles for one.
    NoTexts,
    /// The answer to `Session::chapters`.
    Chapters(ChapterPage),
}

/// Pictures by what became of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub shown: u64,
    pub skipped: u64,
    pub late: u64,
}

struct File<D> {
    decoder: D,
    item: u64,
    info: Info,
    tracks: Tracks,
    /// The decoder was told these tracks. Until then it has its own choice, and stops when nobody takes that.
    told: bool,
    /// The chapters read so far, and the next to read; one that can't be read is left out.
    chapters: Vec<Chapter>,
    next_chapter: u32,
}

/// What `MediaDecoder::load` calls this.
const NO_PICTURES: u32 = 2;

impl<D> File<D> {
    /// How much the decoder has to do at first.
    fn level(&self, dark: bool) -> u32 {
        if dark && self.tracks.audio.is_some() { NO_PICTURES } else { 0 }
    }

    fn has_all_chapters(&self) -> bool {
        self.next_chapter >= self.info.chapters
    }
}

/// Since when the screen owes an answer. Asking for something newer meanwhile gives it no more time; only a yes does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Owed(Option<(i64, i64)>);

impl Owed {
    /// True: it has taken too long.
    fn heard(&mut self, answered: bool, at_us: i64, within_us: i64) -> bool {
        let since = self.0.filter(|(_, last)| at_us - last < SCREEN_ASKED_US).map_or(at_us, |(since, _)| since);
        self.0 = (!answered).then_some((since, at_us));
        !answered && at_us - since >= within_us
    }
}

/// How the film's time gets to its first sound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lead {
    /// The sound has the time.
    No,
    /// The decoder is full of pictures and has no sound for them yet: the time runs by itself.
    Waits,
    /// The first sound is at hand and belongs to this time. The film's own time runs up to there until it is heard.
    Comes(i64),
}

/// The picture on the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shows {
    Nothing,
    /// One of this `gen`.
    Picture(u64),
}

pub struct Session<D: MediaDecoder> {
    audio: MediaAudio,
    file: Option<File<D>>,
    seeks: Seeks,
    playing: bool,
    max_w: u32,
    slots: u32,
    free: Vec<u32>,
    /// Decoded and not shown yet, in order.
    ahead: VecDeque<Picture>,
    /// Everything before is on the way to a target and not shown.
    from_us: i64,
    /// The next picture shows whatever its time: the first after a jump.
    fresh: bool,
    last_picture_us: Option<i64>,
    video_shift_us: i64,
    video_end_us: i64,
    video_done: bool,
    timeline: Timeline,
    sound: Sound,
    /// What follows it, taken out early.
    spare: VecDeque<Sound>,
    /// Of `sound`: samples already passed on, and frames of silence to write before the rest.
    sound_at: usize,
    silence: usize,
    audio_done: bool,
    wall: WallClock,
    /// The time comes from `wall`: there is no sound, or it is over.
    by_wall: bool,
    lead: Lead,
    /// Some sound of the file has come since the last jump.
    sound_came: bool,
    /// Silence stands in for sound the file doesn't have here.
    bridges: bool,
    /// Since when the writer has had nothing, and whether that was too long: then pictures go until it has enough again.
    dry_since: Option<i64>,
    starved: bool,
    /// It has happened before since the last jump: next time it is seen to before the writer has nothing.
    starves: bool,
    /// The sound at hand is all before the first picture.
    picture_later: bool,
    /// The running order needs nothing more than the screen, and is at this time.
    arrived: Option<i64>,
    shows: Shows,
    /// What the screen has written over the picture. None: it didn't confirm the last change.
    texts_shown: Option<Texts>,
    texts_work: bool,
    picture_owed: Owed,
    texts_owed: Owed,
    screen_lost_us: i64,
    chapters_asked: VecDeque<(u64, u64, u32)>,
    cues: VecDeque<Cue>,
    refusals: u32,
    /// Pictures and sound taken so far, and since when some are wanted and none came.
    came: u64,
    nothing_since: Option<i64>,
    late_in_row: u32,
    load: u32,
    /// Only the sound is wanted.
    dark: bool,
    counts: Counts,
    events: VecDeque<Event>,
    /// Shown over the picture until the caller takes it away; its time and state are filled in here.
    pub bar: Option<Bar>,
    /// Later (positive) or earlier than the sound clock says, for an output with a delay it doesn't tell.
    pub offset_us: i64,
    /// Where a held key or a finger has the bar.
    pub bar_at_us: Option<i64>,
    /// Subtitles later (positive) or earlier than the file says.
    pub texts_later_us: i64,
}

impl<D: MediaDecoder> Session<D> {
    /// `slots` pictures fit into the decoder's memory; one much wider than `max_w` comes shrunk.
    pub fn new(audio: MediaAudio, slots: u32, max_w: u32) -> Session<D> {
        let rate = audio.rate();
        Session {
            audio, file: None, seeks: Seeks::default(), playing: false, max_w, slots, free: Vec::new(), ahead: VecDeque::new(), from_us: 0,
            fresh: false, last_picture_us: None, video_shift_us: 0, video_end_us: 0, video_done: true, timeline: Timeline::new(rate, None),
            sound: Sound::default(), spare: VecDeque::new(), sound_at: 0, silence: 0, audio_done: true, wall: WallClock::default(), by_wall: true, lead: Lead::No,
            sound_came: false, bridges: false, dry_since: None, starved: false, starves: false, picture_later: false, arrived: None, shows: Shows::Nothing, texts_shown: Some(Texts::default()),
            texts_work: true, picture_owed: Owed::default(), texts_owed: Owed::default(), screen_lost_us: SCREEN_LOST_US, chapters_asked: VecDeque::new(), cues: VecDeque::new(),
            refusals: 0, came: 0, nothing_since: None, late_in_row: 0, load: 0, dark: false, counts: Counts::default(), events: VecDeque::new(), bar: None, offset_us: 0, bar_at_us: None, texts_later_us: 0,
        }
    }

    pub fn event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    pub fn counts(&self) -> Counts {
        self.counts
    }

    pub fn playing(&self) -> bool {
        self.playing
    }

    pub fn decoder(&self) -> Option<&D> {
        self.file.as_ref().map(|f| &f.decoder)
    }

    pub fn info(&self) -> Option<&Info> {
        self.file.as_ref().map(|f| &f.info)
    }

    /// Another film (or the first), at `at_us`. Tracks it doesn't have are left out. The one before ends here.
    pub fn load(&mut self, n: u64, item: u64, mut decoder: D, at_us: i64, tracks: Tracks, play: bool) {
        // It belonged to the subtitles of the one before.
        self.texts_later_us = 0;
        self.audio.play(false);
        self.file = None;
        self.forget_decoded();
        let mut info = match decoder.open(self.audio.rate(), 0).and_then(|()| decoder.info()) {
            Ok(info) => info,
            Err(e) => {
                // Nothing of the film before goes on over this message.
                self.playing = false;
                self.ask(n, Order { to_us: Some(0), tracks: Some(Tracks::default()) }, 0);
                self.events.push_back(Event::Failed { item, cause: D::cause(&e), why: format!("{e:?}") });
                return;
            }
        };
        let tracks = Tracks { audio: tracks.audio.filter(|t| *t < info.audio_tracks), text: tracks.text.filter(|t| *t < info.text_tracks) };
        info.chapters = info.chapters.min(MAX_CHAPTERS);
        self.file = Some(File { decoder, item, info, tracks: Tracks::default(), told: false, chapters: Vec::new(), next_chapter: 0 });
        self.playing = play;
        self.load = 0;
        self.ask(n, Order { to_us: Some(at_us), tracks: Some(tracks) }, 0);
    }

    pub fn seek(&mut self, n: u64, to_us: i64, at_us: i64) {
        // Not to the very end: there is no picture there.
        let end = self.info().and_then(|i| i.dur_us).map_or(i64::MAX, |d| (d - 1).max(0));
        self.ask(n, Order { to_us: Some(to_us.clamp(0, end)), tracks: None }, at_us);
    }

    /// From the place shown, which during a jump is its target: three times +10 s is +30 s.
    pub fn seek_by(&mut self, n: u64, by_us: i64, at_us: i64) {
        self.seek(n, self.position(at_us).saturating_add(by_us), at_us);
    }

    pub fn select(&mut self, n: u64, tracks: Tracks, at_us: i64) {
        self.ask(n, Order { to_us: None, tracks: Some(tracks) }, at_us);
    }

    /// The tracks there are, or are on their way.
    fn wanted(&self) -> Tracks {
        self.seeks.job().map_or(self.tracks(), |job| job.tracks)
    }

    fn ask(&mut self, n: u64, order: Order, at_us: i64) {
        let now = self.file.as_ref().map_or(Tracks::default(), |f| f.tracks);
        if let Some(n) = self.seeks.ask(n, order, self.position(at_us), now) {
            self.events.push_back(Event::Superseded { n });
        }
    }

    pub fn play(&mut self, at_us: i64) {
        if let Some(job) = self.seeks.stalled() {
            if !self.seeks.again(self.audio.view(at_us).silent) {
                let item = self.file.as_ref().map_or(0, |f| f.item);
                self.events.push_back(Event::NeedsNewHost { item, pos_us: job.target_us, tracks: job.tracks });
                return;
            }
        }
        self.set_playing(true, at_us);
    }

    pub fn pause(&mut self, at_us: i64) {
        self.set_playing(false, at_us);
    }

    fn set_playing(&mut self, on: bool, at_us: i64) {
        self.playing = on && self.file.is_some();
        if self.seeks.job().is_none() {
            self.wall.set(self.wall_time(at_us), self.playing, at_us);
            self.start_sound(at_us);
        }
    }

    fn start_sound(&self, at_us: i64) {
        if self.playing && self.lead != Lead::No {
            self.audio.lead(self.wall_time(at_us) + self.offset_us, at_us);
        }
        self.audio.play(self.playing);
    }

    fn wall_time(&self, at_us: i64) -> i64 {
        let time = self.wall.time(at_us);
        if let Lead::Comes(first_us) = self.lead { time.min(first_us) } else { time }
    }

    /// The right sound output is another one now.
    pub fn reopen_sound(&self) {
        self.audio.reopen();
    }

    /// Where the film is: what is heard, or the target of a jump.
    pub fn position(&self, at_us: i64) -> i64 {
        if let Some(job) = self.seeks.job() {
            return job.target_us;
        }
        if self.by_wall { self.wall_time(at_us) } else { (self.audio.view(at_us).heard.pts_us - self.offset_us).max(0) }
    }

    /// Where the film is for certain, so not during a jump: the place to save.
    pub fn reached(&self, at_us: i64) -> Option<i64> {
        (self.file.is_some() && self.seeks.job().is_none()).then(|| self.position(at_us))
    }

    /// An order is under way, and nothing hangs.
    pub fn waits(&self) -> bool {
        self.seeks.job().is_some() && self.seeks.stalled().is_none()
    }

    /// The film loaded last and the `gen` of its decoding.
    pub fn now(&self) -> Option<(u64, u64)> {
        self.file.as_ref().map(|f| (f.item, self.seeks.gen()))
    }

    pub fn tracks(&self) -> Tracks {
        self.file.as_ref().map_or(Tracks::default(), |f| f.tracks)
    }

    fn forget_decoded(&mut self) {
        self.free = (0..self.slots).collect();
        self.ahead.clear();
        self.cues.clear();
        self.sound.samples.clear();
        self.spare.clear();
        (self.sound_at, self.silence) = (0, 0);
        (self.lead, self.sound_came, self.bridges, self.arrived) = (Lead::No, false, false, None);
        (self.dry_since, self.starved, self.starves, self.picture_later) = (None, false, false, false);
    }

    /// Does what there is to do now. True: more could be done at once.
    pub fn step(&mut self, at_us: i64) -> bool {
        self.begin(at_us);
        let view = self.audio.view(at_us);
        if self.playing && self.seeks.job().is_none() {
            if view.stuck_us >= STALLED_AFTER_US {
                self.stall(at_us);
            } else if view.lost {
                self.set_playing(false, at_us);
                self.events.push_back(Event::AudioLost);
            }
        }
        self.hand_over(at_us);
        let came = self.came;
        let more = match self.fill(at_us) {
            Ok(_) if self.nothing_comes(self.came > came, at_us) => {
                self.fails(Why::TimedOut, format!("no picture and no sound for {} s", NOTHING_COMES_US / 1_000_000), at_us);
                false
            }
            Ok(more) => more,
            Err(e) => {
                self.fails(D::cause(&e), format!("{e:?}"), at_us);
                false
            }
        };
        self.settle(at_us);
        self.finish(at_us);
        self.read_chapters() || more
    }

    /// Nothing more comes of the title.
    fn fails(&mut self, cause: Why, why: String, at_us: i64) {
        let item = self.file.take().map_or(0, |f| f.item);
        self.set_playing(false, at_us);
        self.ahead.clear();
        (self.video_done, self.audio_done, self.nothing_since) = (true, true, None);
        self.events.push_back(Event::Failed { item, cause, why });
    }

    /// Whether pictures or sound are owed for too long. `came`: just now there were some.
    fn nothing_comes(&mut self, came: bool, at_us: i64) -> bool {
        let view = self.audio.view(at_us);
        let owed = self.file.is_some() && match self.seeks.running() {
            // An old sound that hangs has a limit of its own, and so has the screen.
            Some(_) => self.arrived.is_none() && view.silent,
            None if !self.playing || self.seeks.job().is_some() || self.video_done && self.audio_done => false,
            // By itself the film gets on as long as something is at hand.
            None if self.by_wall => self.ahead.is_empty() && view.queued == 0 && self.sound_left() == 0,
            // By its sound it stands still without it, or with a rest too short to begin with, whatever pictures wait.
            None => !self.audio_done && view.starved,
        };
        if !owed || came {
            self.nothing_since = None;
        }
        owed && at_us - *self.nothing_since.get_or_insert(at_us) >= NOTHING_COMES_US
    }

    /// The screen is off, or on again. With a sound track no pictures are decoded meanwhile.
    pub fn dark(&mut self, on: bool) {
        self.dark = on;
        let Some(file) = &mut self.file else { return };
        let level = file.level(on);
        if file.told && self.load != level {
            self.load = level;
            let _ = file.decoder.load(level);
        }
        if level == NO_PICTURES {
            self.video_done = true;
            while self.drop_first().is_some() {}
        }
    }

    /// The first sound is heard: from now on it has the time.
    fn hand_over(&mut self, at_us: i64) {
        if !matches!(self.lead, Lead::Comes(_)) || self.seeks.job().is_some() {
            return;
        }
        let view = self.audio.view(at_us);
        if view.sounds {
            (self.lead, self.by_wall) = (Lead::No, false);
        } else if self.audio_done && self.sound_left() == 0 && view.queued == 0 && view.heard.all {
            // All of it belonged before the place the film had reached.
            self.wall.set(self.wall_time(at_us), self.playing, at_us);
            self.lead = Lead::No;
        }
    }

    fn begin(&mut self, at_us: i64) {
        let Some(mut job) = self.seeks.begin(at_us) else { return };
        // The sound first: from here on nothing old is written.
        self.audio.flush(job.gen, job.target_us);
        self.forget_decoded();
        (self.from_us, self.fresh) = (job.target_us, true);
        (self.last_picture_us, self.video_shift_us, self.video_end_us) = (None, 0, job.target_us);
        (self.refusals, self.late_in_row) = (0, 0);
        self.timeline = Timeline::new(self.audio.rate(), Some(job.target_us));
        let Some(file) = &mut self.file else {
            (self.video_done, self.audio_done, self.by_wall) = (true, true, true);
            return;
        };
        let result = (|| {
            if job.tracks != file.tracks || !file.told {
                // One that can't be decoded: the old ones stay, or a new file goes without it, and the answer says so.
                let Tracks { audio, text } = job.tracks;
                let others = if file.told { vec![file.tracks] } else { vec![Tracks { audio, text: None }, Tracks { audio: None, text }, Tracks::default()] };
                let mut result = file.decoder.select(audio, text);
                for other in others {
                    if !result.as_ref().is_err_and(D::refused) {
                        break;
                    }
                    job.tracks = other;
                    result = file.decoder.select(other.audio, other.text);
                }
                result?;
                (file.tracks, file.told) = (job.tracks, true);
            }
            let level = file.level(self.dark);
            if self.load != level {
                self.load = level;
                file.decoder.load(level)?;
            }
            match file.decoder.seek(job.target_us) {
                Err(e) if D::refused(&e) => Ok(false),
                other => other.map(|()| true),
            }
        })();
        (self.video_done, self.audio_done) = (!file.info.video || file.level(self.dark) == NO_PICTURES, file.tracks.audio.is_none());
        self.by_wall = file.tracks.audio.is_none();
        match result {
            Ok(true) => {}
            Ok(false) => {
                // It goes on with whatever comes next.
                self.from_us = i64::MIN;
                self.timeline = Timeline::new(self.audio.rate(), None);
                self.events.push_back(Event::NoJumps { n: job.n });
            }
            Err(e) => {
                let item = file.item;
                self.file = None;
                self.playing = false;
                (self.video_done, self.audio_done) = (true, true);
                self.events.push_back(Event::Failed { item, cause: D::cause(&e), why: format!("{e:?}") });
            }
        }
        self.seeks.change(|j| *j = job);
    }

    /// The sound hangs in the driver while the film plays.
    fn stall(&mut self, at_us: i64) {
        let Some(file) = &self.file else { return };
        let (item, tracks) = (file.item, file.tracks);
        let job = self.seeks.stall(self.position(at_us), tracks, at_us);
        self.audio.flush(job.gen, job.target_us);
        self.forget_decoded();
        self.playing = false;
        self.events.push_back(Event::Stalled { n: job.n, item, pos_us: job.target_us });
    }

    /// Takes decoded pictures, sound and texts and reads on until enough of each is there.
    fn fill(&mut self, at_us: i64) -> Result<bool, D::Error> {
        if self.file.is_none() || self.seeks.stalled().is_some() {
            return Ok(false);
        }
        let (mut ends, began) = (0, now_us());
        for _ in 0..PACKETS {
            let mut took = self.take_sound(at_us)?;
            took |= self.take_picture()?;
            self.take_text()?;
            let needs_sound = !self.audio_done && self.sound_left() == 0 && self.audio.view(at_us).room > 0;
            let needs_picture = !self.video_done && !self.free.is_empty();
            if !needs_sound && !needs_picture {
                return Ok(false);
            }
            let Some(file) = &mut self.file else { return Ok(false) };
            match file.decoder.pump() {
                Ok(Step::Got(()) | Step::Again) => self.refusals = 0,
                Ok(Step::Full) => {
                    if !took && !self.without_room(at_us) {
                        return Ok(false);
                    }
                }
                // What the decoder still holds comes out above, and then both streams say themselves that they are over. One that never
                // does is over too.
                Ok(Step::End) if ends == 0 || took => ends += 1,
                Ok(Step::End) => {
                    self.video_done = true;
                    self.sound_ends();
                }
                Err(e) => self.refuse(e)?,
            }
            if now_us() - began >= TURN_US {
                break;
            }
        }
        Ok(true)
    }

    /// A single refusal is a damaged spot of the file. Too many of them are its end.
    fn refuse(&mut self, e: D::Error) -> Result<(), D::Error> {
        self.refusals += 1;
        if D::refused(&e) && self.refusals < REFUSALS { Ok(()) } else { Err(e) }
    }

    fn sound_ends(&mut self) {
        self.audio_done = true;
        if self.lead == Lead::Waits {
            // None came: the film runs by itself to its end.
            self.lead = Lead::No;
        }
        self.audio.end();
    }

    /// Frames of the block at hand still to be passed on.
    fn sound_left(&self) -> usize {
        self.silence + (self.sound.samples.len() - self.sound_at) / 2
    }

    fn push_sound(&mut self) {
        const SILENCE: [i16; 1024] = [0; 1024];
        let gen = self.seeks.gen();
        while self.silence > 0 {
            let pushed = self.audio.push(gen, &SILENCE[..(self.silence * 2).min(SILENCE.len())]);
            if pushed == 0 {
                return;
            }
            self.silence -= pushed;
        }
        self.sound_at += 2 * self.audio.push(gen, &self.sound.samples[self.sound_at..]);
    }

    fn take_sound(&mut self, at_us: i64) -> Result<bool, D::Error> {
        let mut took = false;
        loop {
            self.push_sound();
            if self.sound_left() > 0 || self.audio_done {
                return Ok(took);
            }
            let Some(file) = &mut self.file else { return Ok(took) };
            let got = match self.spare.pop_front() {
                Some(sound) => {
                    self.sound = sound;
                    Ok(Step::Got(()))
                }
                None => file.decoder.audio(SOUND_FRAMES, &mut self.sound),
            };
            match got {
                Ok(Step::Got(())) => {
                    (self.sound_came, self.bridges) = (true, false);
                    if self.lead == Lead::Waits {
                        self.first_sound(at_us);
                    } else if self.timeline.next_us().is_none() {
                        // Where a file that can't be jumped in goes on.
                        self.audio.flush(self.seeks.gen(), self.sound.pts_us.unwrap_or(0).max(0));
                    }
                    let place = self.timeline.place(self.sound.pts_us, self.sound.samples.len() / 2);
                    (self.silence, self.sound_at) = (place.silence, place.skip * 2);
                    self.came += u64::from(!self.sound.samples.is_empty());
                    took = true;
                }
                Ok(Step::End) => {
                    self.sound.samples.clear();
                    self.sound_at = 0;
                    self.sound_ends();
                }
                Ok(Step::Again | Step::Full) => {
                    self.sound.samples.clear();
                    self.sound_at = 0;
                    return Ok(took);
                }
                Err(e) => {
                    self.sound.samples.clear();
                    self.sound_at = 0;
                    self.refuse(e)?;
                    return Ok(took);
                }
            }
        }
    }

    fn take_picture(&mut self) -> Result<bool, D::Error> {
        let mut took = false;
        while !self.video_done {
            let (Some(file), Some(&slot)) = (&mut self.file, self.free.last()) else { break };
            match file.decoder.video(slot, self.max_w) {
                Ok(Step::Got(picture)) => {
                    self.free.pop();
                    let before = self.last_picture_us;
                    self.keep(picture);
                    // The same moment again and again is no progress.
                    self.came += u64::from(self.last_picture_us > before);
                    took = true;
                }
                Ok(Step::End) => self.video_done = true,
                Ok(Step::Again | Step::Full) => break,
                Err(e) => {
                    self.refuse(e)?;
                    break;
                }
            }
        }
        Ok(took)
    }

    fn keep(&mut self, mut picture: Picture) {
        let after = self.last_picture_us.map(|last| last + self.ahead.back().map_or(0, |p| p.dur_us));
        picture.pts_us = match (picture.pts_us, after) {
            (-1, after) => after.unwrap_or(self.from_us.max(0)),
            (pts, last) => {
                // The file's time jumped, and the sound went on without a step: the pictures go with it.
                let (old, new) = (self.video_shift_us, self.timeline.shift_us());
                let off = |shift: i64| last.map_or(0, |last| (pts + shift - last).abs());
                if off(new) < off(old) {
                    self.video_shift_us = new;
                }
                pts + self.video_shift_us
            }
        };
        self.last_picture_us = Some(picture.pts_us);
        self.video_end_us = self.video_end_us.max(picture.pts_us + picture.dur_us);
        self.ahead.push_back(picture);
        // On the way to a target only the newest picture before it can be the one shown there.
        while self.ahead.get(1).is_some_and(|p| p.pts_us <= self.from_us) {
            self.drop_first();
        }
    }

    fn drop_first(&mut self) -> Option<Picture> {
        let picture = self.ahead.pop_front()?;
        self.free.push(picture.slot);
        Some(picture)
    }

    /// The first picture is the one that belongs to the target, not one on the way there.
    fn at_target(&self) -> bool {
        self.video_done || self.picture_later || self.ahead.len() > 1 || self.ahead.front().is_some_and(|p| p.pts_us.max(p.pts_us + p.dur_us - 1) >= self.from_us)
    }

    fn take_text(&mut self) -> Result<(), D::Error> {
        while let Some(file) = self.file.as_mut().filter(|f| f.tracks.text.is_some()) {
            match file.decoder.text() {
                Ok(Step::Got(mut cue)) => {
                    let shift = self.timeline.shift_us();
                    (cue.from_us, cue.to_us) = (cue.from_us + shift, cue.to_us + shift);
                    self.cues.push_back(cue);
                }
                Ok(_) => break,
                Err(e) => return self.refuse(e),
            }
        }
        Ok(())
    }

    /// The film has run by itself up to here: its first sound is written so that it is heard at its own time, and no silence of the
    /// file is counted a second time. What belongs before the place reached is left out.
    fn first_sound(&mut self, at_us: i64) {
        if self.seeks.job().is_some() {
            // Nothing has run yet.
            (self.lead, self.by_wall) = (Lead::No, false);
            return;
        }
        let here = self.position(at_us) + self.offset_us;
        let first = self.sound.pts_us.map_or(here, |pts| pts.max(here));
        self.timeline = Timeline::new(self.audio.rate(), Some(first));
        self.audio.starts_at(self.seeks.gen(), first);
        self.lead = Lead::Comes(first - self.offset_us);
    }

    /// The decoder takes no more, and nothing could be taken out of it. Time has to pass now, or nobody would ever take the pictures: the
    /// sound starts with what there is. True: there is room again.
    fn without_room(&mut self, at_us: i64) -> bool {
        if self.audio_done {
            return false;
        }
        let Some(last) = self.ahead.back() else {
            if !self.sound_came || !self.fresh || self.arrived.is_some() {
                return false;
            }
            let spare: usize = self.spare.iter().map(|s| s.samples.len() / 2).sum();
            if frames_to_us(spare as i64, self.audio.rate()) < SPARE_US {
                let mut sound = Sound::default();
                if let Some(Ok(Step::Got(()))) = self.file.as_mut().map(|f| f.decoder.audio(SOUND_FRAMES, &mut sound)) {
                    self.spare.push_back(sound);
                    return true;
                }
            }
            // The first picture comes at its own time, and the screen is black until then.
            (self.picture_later, self.fresh) = (true, false);
            return false;
        };
        if !self.sound_came {
            if self.lead == Lead::No {
                (self.lead, self.by_wall) = (Lead::Waits, true);
            }
            return false;
        }
        let end = last.pts_us + last.dur_us.max(1_000);
        let queued = self.audio.view(at_us).queued;
        let queued_us = frames_to_us(queued as i64, self.audio.rate());
        let little = queued_us < DRY_US;
        let missing = self.timeline.next_us().map_or(0, |next| end - next);
        if self.sound_left() == 0 && little && (self.bridges || missing >= DRY_US) {
            // The file has no sound here.
            self.bridges = true;
            self.silence = self.timeline.silence_until(end);
            self.push_sound();
        }
        self.audio.go();
        // An output that plays far behind what it is given (Bluetooth), or sound that comes late in the file: the pictures at hand don't
        // reach as far as the sound it needs. The sound never waits for them.
        let runs = self.playing && self.seeks.job().is_none() && !self.bridges;
        if !runs || queued > 0 || self.sound_left() > 0 {
            self.dry_since = None;
        } else {
            self.starved |= at_us - *self.dry_since.get_or_insert(at_us) >= STARVED_US;
        }
        self.starved = runs && queued_us < FED_US && (self.starved || self.starves && queued_us < FED_US / 2);
        self.starves |= self.starved;
        self.starved && self.thin_out()
    }

    /// Leaves out the waiting picture that is missed least, never the next or the last one.
    fn thin_out(&mut self) -> bool {
        let gap = |i: &usize| self.ahead[i + 1].pts_us - self.ahead[i - 1].pts_us;
        let Some(at) = (1..self.ahead.len().saturating_sub(1)).min_by_key(gap) else { return false };
        let Some(picture) = self.ahead.remove(at) else { return false };
        self.free.push(picture.slot);
        self.counts.skipped += 1;
        true
    }

    fn settle(&mut self, at_us: i64) {
        let Some(gen) = self.seeks.running().map(|job| job.gen) else { return };
        let view = self.audio.view(at_us);
        let sound = self.audio_done || view.queued > 0 || self.lead == Lead::Waits;
        if self.arrived.is_none() && view.silent && sound && self.at_target() {
            self.arrived = Some(if self.from_us == i64::MIN {
                self.ahead.front().filter(|_| self.by_wall).map_or(view.heard.pts_us, |p| p.pts_us)
            } else {
                self.position(at_us)
            });
        }
        let there = self.arrived.is_some();
        // `texts` has no subtitle until the order is settled.
        let texts = !self.texts_work || self.texts_shown.as_ref().is_some_and(|t| t.sub.is_empty());
        // A film begins with a picture that is really seen. Nothing on the screen is right only where nothing comes to it.
        let none = self.ahead.is_empty() || self.picture_later;
        let screen = texts && (self.shows == Shows::Picture(gen) || none && self.shows == Shows::Nothing);
        let reached = Reached { silent: view.silent, picture: there, sound: there, screen };
        let item = self.file.as_ref().map_or(0, |f| f.item);
        match self.seeks.check(reached, at_us) {
            Some(Outcome::Settled(job)) => {
                let pos_us = self.arrived.unwrap_or(job.target_us);
                if self.audio_done && view.queued == 0 {
                    self.by_wall = true;
                }
                self.wall.set(pos_us, self.playing, at_us);
                self.start_sound(at_us);
                if self.file.is_some() {
                    self.events.push_back(Event::Settled { n: job.n, item, pos_us, tracks: job.tracks });
                }
            }
            Some(Outcome::Stalled(job)) => {
                self.playing = false;
                self.events.push_back(Event::Stalled { n: job.n, item, pos_us: job.target_us });
            }
            None => {}
        }
    }

    /// The end of the sound, which hands the time over, and of the film.
    fn finish(&mut self, at_us: i64) {
        if self.seeks.job().is_some() || !self.playing || self.lead != Lead::No {
            return;
        }
        let View { heard, queued, .. } = self.audio.view(at_us);
        if !self.by_wall && self.audio_done && self.sound_left() == 0 && queued == 0 && heard.all {
            self.by_wall = true;
            self.wall.set((heard.pts_us - self.offset_us).max(0), true, at_us);
        }
        if self.by_wall && self.audio_done && self.video_done && self.ahead.is_empty() && self.wall.time(at_us) >= self.video_end_us {
            self.set_playing(false, at_us);
            let item = self.file.as_ref().map_or(0, |f| f.item);
            self.events.push_back(Event::Ended { item });
        }
    }

    /// The picture for the refresh at `shows_us`, which stays for `tick_us`; None: the one on the screen is still right. `drew` has to
    /// say what became of it, before the next `step`.
    pub fn picture(&mut self, shows_us: i64, tick_us: i64) -> Option<Picture> {
        if let Some(job) = self.seeks.job() {
            self.seeks.running()?;
            // The first one at the target replaces the last of the time before. A long way there shows where it is.
            let first = self.arrived.is_some() && self.shows != Shows::Picture(job.gen);
            let way = self.arrived.is_none() && shows_us - job.since_us >= SHOWS_WAY_AFTER_US;
            return if first || way { self.ahead.front().copied() } else { None };
        }
        let time = self.position(shows_us);
        let first = if self.fresh && !self.ahead.is_empty() { Some(0) } else { None };
        let at = pick(self.ahead.iter().map(|p| p.pts_us), time, tick_us).or(first)?;
        for _ in 0..at {
            self.drop_first();
        }
        self.counts.skipped += at as u64;
        let picture = *self.ahead.front()?;
        self.watch_load(time - picture.pts_us - picture.dur_us > LATE_US && self.ahead.len() == 1);
        Some(picture)
    }

    /// A picture of the time before is on the screen, and nothing comes to replace it (music, a spot without pictures, a file that
    /// doesn't open): it has to be taken away.
    pub fn clears(&self) -> bool {
        let old = |gen| matches!(self.shows, Shows::Picture(shown) if shown != gen);
        self.arrived.is_some() && self.ahead.is_empty() && self.seeks.running().is_some_and(|job| old(job.gen))
    }

    /// The screen shows what `picture` gave, copied out of its slot, or nothing after `clears`. False: not now, and it is asked again.
    pub fn drew(&mut self, drawn: bool) {
        if !drawn {
            return;
        }
        if self.ahead.is_empty() {
            self.shows = Shows::Nothing;
            return;
        }
        self.shows = Shows::Picture(self.seeks.gen());
        if self.seeks.job().is_none() || self.arrived.is_some() {
            self.drop_first();
            self.fresh = false;
            self.counts.shown += 1;
        }
    }

    /// The sound never waits for the pictures: a decoder that doesn't keep up leaves some out.
    fn watch_load(&mut self, late: bool) {
        self.late_in_row = if late { self.late_in_row + 1 } else { 0 };
        self.counts.late += u64::from(late);
        if self.late_in_row >= LATE_PICTURES && self.load == 0 {
            self.load = 1;
            if let Some(file) = &mut self.file {
                // Refused: it stays as slow as it is, and a dead decoder is found by the next `step`.
                let _ = file.decoder.load(1);
            }
        }
    }

    /// What is written over the picture now.
    pub fn texts(&mut self, at_us: i64) -> Texts {
        let pos_us = self.position(at_us);
        let said_us = pos_us - self.texts_later_us;
        while self.cues.front().is_some_and(|c| c.to_us <= said_us) {
            self.cues.pop_front();
        }
        let sub = if self.seeks.job().is_some() { String::new() } else { overlay::subtitle(&self.cues, said_us) };
        let state = match (self.seeks.job(), self.playing) {
            (Some(_), _) if self.seeks.stalled().is_none() => overlay::State::Waits,
            (_, true) => overlay::State::Plays,
            (_, false) => overlay::State::Paused,
        };
        let dur_us = self.info().and_then(|i| i.dur_us);
        let seek = self.bar.as_ref().map_or(String::new(), |bar| Bar { pos_us: self.bar_at_us.unwrap_or(pos_us), dur_us, state, ..bar.clone() }.to_wire());
        Texts::new(sub, seek)
    }

    /// The texts the screen has to change to; None: they are there already, or can't be shown at all. `wrote` has to say what became of them.
    pub fn new_texts(&mut self, at_us: i64) -> Option<Texts> {
        let texts = self.texts(at_us);
        (self.texts_work && self.texts_shown.as_ref() != Some(&texts)).then_some(texts)
    }

    pub fn wrote(&mut self, texts: Texts, drawn: Drawn) {
        // Without an answer it may show the old ones or the new ones.
        self.texts_shown = (drawn == Drawn::Yes).then_some(texts);
        if drawn == Drawn::No {
            self.texts_work = false;
            self.events.push_back(Event::NoTexts);
        }
    }

    /// What became of the picture and the texts the screen was given just now (None: nothing was asked). A screen that owes an answer
    /// for too long ends the film, and a yes that comes later changes nothing any more.
    fn screen_said(&mut self, picture: Option<bool>, texts: Option<bool>, at_us: i64) {
        let picture = picture.is_some_and(|drawn| self.picture_owed.heard(drawn, at_us, self.screen_lost_us));
        let texts = texts.is_some_and(|drawn| self.texts_owed.heard(drawn, at_us, self.screen_lost_us));
        if !(picture || texts) || self.file.is_none() {
            return;
        }
        self.audio.play(false);
        let item = self.file.take().map_or(0, |f| f.item);
        self.playing = false;
        self.seeks.give_up();
        self.audio.flush(self.seeks.gen(), 0);
        self.forget_decoded();
        (self.video_done, self.audio_done, self.by_wall) = (true, true, true);
        self.wall.set(0, false, at_us);
        self.events.push_back(Event::ScreenLost { item });
    }

    /// Asks for the chapters of `item` from number `from` on. The answer is one `Event::Chapters`; it is empty when that film is gone.
    pub fn chapters(&mut self, n: u64, item: u64, from: u32) {
        self.chapters_asked.push_back((n, item, from));
    }

    /// How many chapters the film has, and the number of the one it is in, once they are known. The titles come with `chapters` alone.
    pub fn chapter(&self, at_us: i64) -> (u32, Option<u32>) {
        let Some(file) = &self.file else { return (0, None) };
        let pos_us = self.position(at_us);
        let now = file.chapters.iter().filter(|c| file.has_all_chapters() && c.at_us <= pos_us).max_by_key(|c| (c.at_us, c.i));
        (file.info.chapters, now.map(|c| c.i))
    }

    /// Reads some chapters and answers who asked. Nothing that goes wrong here is said or ends the film: then some are missing. A decoder
    /// that is gone is found by the next `step`. True: there are more.
    fn read_chapters(&mut self) -> bool {
        if self.seeks.running().is_some() {
            return false;
        }
        if let Some(file) = &mut self.file {
            for _ in 0..CHAPTERS_AT_ONCE {
                if file.has_all_chapters() {
                    break;
                }
                let i = file.next_chapter;
                match file.decoder.chapter(i) {
                    Ok(cue) => file.chapters.push(Chapter { i, at_us: cue.from_us.max(0), title: title(&cue.text) }),
                    Err(e) if D::refused(&e) => {}
                    Err(_) => file.next_chapter = file.info.chapters,
                }
                file.next_chapter += 1;
            }
        }
        while let Some(&(n, item, from)) = self.chapters_asked.front() {
            let page = match self.file.as_ref().filter(|f| f.item == item) {
                Some(file) => match page(n, item, from, &file.chapters, file.has_all_chapters()) {
                    Some(page) => page,
                    None => return true,
                },
                None => ChapterPage { n, item, from, list: Vec::new(), next: None },
            };
            self.chapters_asked.pop_front();
            self.events.push_back(Event::Chapters(page));
        }
        false
    }

    /// Ends the film. False: the sound hangs in the driver, and only the end of this process closes it.
    pub fn close(self) -> bool {
        // Silent first: a decoder that hangs may take its time.
        self.audio.play(false);
        if let Some(file) = self.file {
            let _ = file.decoder.close();
        }
        self.audio.close()
    }
}

/// A chapter's title on one line, at most [`MAX_TITLE`] characters.
fn title(text: &str) -> String {
    let words: Vec<&str> = text.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()).collect();
    words.join(" ").chars().take(MAX_TITLE).collect::<String>().trim_end().to_string()
}

/// The chapters from number `from` on that fit into one message. None: more of them have to be read first (`all` are not at hand).
fn page(n: u64, item: u64, from: u32, chapters: &[Chapter], all: bool) -> Option<ChapterPage> {
    let start = chapters.partition_point(|c| c.i < from);
    let (mut bytes, mut end) = (2, start);
    while let Some(chapter) = chapters.get(end) {
        // With the comma after it.
        bytes += serde_json::to_string(chapter).map_or(MAX_CHAPTER_LIST, |json| json.len() + 1);
        if bytes > MAX_CHAPTER_LIST && end > start {
            break;
        }
        end += 1;
    }
    let next = chapters.get(end).map(|c| c.i);
    (all || next.is_some()).then(|| ChapterPage { n, item, from, list: chapters[start..end].to_vec(), next })
}

/// Whether a text could be shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drawn {
    Yes,
    /// Not now; it comes again.
    Later,
    /// Never on this screen.
    No,
}

impl<D, S: Screen<D> + ?Sized> Screen<D> for Box<S> {
    fn width(&self) -> u32 {
        (**self).width()
    }
    fn next(&mut self) -> (i64, i64) {
        (**self).next()
    }
    fn show(&mut self, decoder: &D, picture: &Picture) -> bool {
        (**self).show(decoder, picture)
    }
    fn clear(&mut self) -> bool {
        (**self).clear()
    }
    fn texts(&mut self, texts: &Texts) -> Drawn {
        (**self).texts(texts)
    }
}

/// Where the film is shown. Nothing here may wait for longer than a refresh: the film's pictures wait with it.
pub trait Screen<D> {
    /// The widest picture it can show whole, in its own pixels; 0: any.
    fn width(&self) -> u32 {
        0
    }
    /// When the next refresh is seen, and how long it stays.
    fn next(&mut self) -> (i64, i64);
    /// Takes the picture out of the decoder's memory. True: from the next refresh on it is on the screen, and the one before is gone.
    /// False: not now; this one or a newer one comes again.
    fn show(&mut self, decoder: &D, picture: &Picture) -> bool;
    /// Takes away the last picture, and black stays. True and false as for `show`.
    fn clear(&mut self) -> bool;
    /// `Yes` only when these texts, and none of before, are over the picture.
    fn texts(&mut self, texts: &Texts) -> Drawn;
}

pub enum Command<D> {
    Load { n: u64, item: u64, decoder: D, at_us: i64, tracks: Tracks, play: bool },
    Play,
    Pause,
    Seek { n: u64, to_us: i64 },
    SeekBy { n: u64, by_us: i64 },
    Select { n: u64, tracks: Tracks },
    /// One of the two; the other stays.
    Sound { n: u64, track: Option<u32> },
    Subtitles { n: u64, track: Option<u32> },
    Bar(Option<Bar>),
    /// The place the bar shows instead of the film's own, while someone moves it.
    BarAt(Option<i64>),
    /// Subtitles later or earlier, in µs.
    TextsLater(i64),
    /// The screen is off (or on again) and only the sound goes on.
    Dark(bool),
    Chapters { n: u64, item: u64, from: u32 },
    ReopenSound,
    Quit,
}

impl<D: MediaDecoder> Session<D> {
    fn obey(&mut self, command: Command<D>, at_us: i64) -> bool {
        match command {
            Command::Load { n, item, decoder, at_us, tracks, play } => self.load(n, item, decoder, at_us, tracks, play),
            Command::Play => self.play(at_us),
            Command::Pause => self.pause(at_us),
            Command::Seek { n, to_us } => self.seek(n, to_us, at_us),
            Command::SeekBy { n, by_us } => self.seek_by(n, by_us, at_us),
            Command::Select { n, tracks } => self.select(n, tracks, at_us),
            Command::Sound { n, track } => self.select(n, Tracks { audio: track, ..self.wanted() }, at_us),
            Command::Subtitles { n, track } => self.select(n, Tracks { text: track, ..self.wanted() }, at_us),
            Command::Bar(bar) => self.bar = bar,
            Command::BarAt(at) => self.bar_at_us = at,
            Command::TextsLater(us) => self.texts_later_us = us,
            Command::Dark(on) => self.dark(on),
            Command::Chapters { n, item, from } => self.chapters(n, item, from),
            Command::ReopenSound => self.reopen_sound(),
            Command::Quit => return false,
        }
        true
    }
}

/// Who hears what the film does. Neither may wait: the film waits with them.
pub trait Listener<D: MediaDecoder> {
    fn event(&mut self, event: Event);
    /// After every step, with the film as it is at `at_us`.
    fn look(&mut self, _session: &Session<D>, _at_us: i64) {}
}

impl<D: MediaDecoder, F: FnMut(Event)> Listener<D> for F {
    fn event(&mut self, event: Event) {
        self(event)
    }
}

/// Plays until `Quit` or until nobody is there to send commands. Returns what `Session::close` says.
pub fn run<D: MediaDecoder>(mut session: Session<D>, commands: &Receiver<Command<D>>, screen: &mut impl Screen<D>, listener: &mut impl Listener<D>) -> bool {
    let now = now_us;
    let mut wait = Duration::ZERO;
    loop {
        // All orders at hand before any work: of many jumps only the last is begun.
        let mut next = commands.recv_timeout(wait);
        loop {
            match next {
                Ok(command) => {
                    if !session.obey(command, now()) {
                        return session.close();
                    }
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return session.close(),
            }
            next = commands.recv_timeout(Duration::ZERO);
        }
        let more = session.step(now());
        let (shows_us, tick_us) = screen.next();
        let (mut picture_there, mut texts_there) = (None, None);
        if let Some(picture) = session.picture(shows_us, tick_us) {
            let drawn = session.decoder().is_some_and(|decoder| screen.show(decoder, &picture));
            session.drew(drawn);
            picture_there = Some(drawn);
        } else if session.clears() {
            let drawn = screen.clear();
            session.drew(drawn);
            picture_there = Some(drawn);
        }
        if let Some(texts) = session.new_texts(shows_us) {
            let drawn = screen.texts(&texts);
            session.wrote(texts, drawn);
            texts_there = Some(drawn != Drawn::Later);
        }
        session.screen_said(picture_there, texts_there, now());
        // What the screen has just confirmed may have been the last thing missing.
        session.settle(now());
        while let Some(event) = session.event() {
            listener.event(event);
        }
        listener.look(&session, now());
        // Until this refresh is over; a paused film has time.
        let moving = session.playing || session.seeks.job().is_some_and(|_| session.seeks.stalled().is_none());
        let left = if session.dark && session.seeks.job().is_none() { DARK_TURN_US } else { (shows_us - now()).clamp(1_000, 20_000) as u64 };
        wait = if more { Duration::ZERO } else { Duration::from_micros(if moving { left } else { 100_000 }) };
    }
}

#[cfg(test)]
mod tests {
    use super::super::clock::us_to_frames;
    use super::*;
    use crate::audio::media::tests::{wait_for, Desk};
    use std::sync::{Arc, Mutex};

    /// What the tests want to know of a decoder afterwards.
    #[derive(Default)]
    struct Log {
        seeks: Vec<i64>,
        selects: Vec<Tracks>,
        /// The decoder answers and gives nothing more, by turns "full", "read" and "read on". Counts its answers.
        stuck: Option<u32>,
        /// So many blocks of sound come all the same, 40 ms each.
        drips: u32,
        /// It never says "full": then the film would go on over silence up to the next picture.
        roomy: bool,
        load: u32,
        closed: bool,
    }

    /// A film with a picture every 40 ms. Every sample of its sound says when it belongs, in units of 10 ms, and of which track it is
    /// (10000 each). After a jump it starts at the key picture before the target, like a decoder that cuts nothing.
    struct Film {
        dur_us: i64,
        keys: Vec<i64>,
        info: Info,
        /// There is sound only from here on.
        sound_from_us: i64,
        jumps: bool,
        /// A chapter's title, or none that can be read.
        title: fn(u32) -> Option<String>,
        tracks: Tracks,
        at_us: i64,
        pictures: VecDeque<i64>,
        sounds: VecDeque<i64>,
        cues: VecDeque<Cue>,
        log: Arc<Mutex<Log>>,
    }

    const STEP_US: i64 = 40_000;
    const S: i64 = 1_000_000;

    #[derive(Debug, PartialEq)]
    enum No {
        Refused,
    }

    impl Film {
        fn new(dur_us: i64) -> Film {
            let info = Info { dur_us: Some(dur_us), audio_tracks: 3, text_tracks: 1, chapters: 0, video: true };
            Film {
                dur_us, keys: vec![0, 20 * S], info, sound_from_us: 0, jumps: true, title: |_| None, tracks: Tracks { audio: Some(0), text: None }, at_us: 0,
                pictures: VecDeque::new(), sounds: VecDeque::new(), cues: VecDeque::new(), log: Arc::default(),
            }
        }
    }

    fn sample(track: u32, us: i64) -> i16 {
        (track as i64 * 10_000 + us / 10_000 % 10_000) as i16
    }

    impl MediaDecoder for Film {
        type Error = No;

        fn open(&mut self, out_rate: u32, _threads: u32) -> Result<(), No> {
            assert_eq!(out_rate, 48_000);
            Ok(())
        }

        fn info(&mut self) -> Result<Info, No> {
            Ok(self.info.clone())
        }

        fn chapter(&mut self, i: u32) -> Result<Cue, No> {
            let text = (self.title)(i).ok_or(No::Refused)?;
            Ok(Cue { from_us: i64::from(i) * S / 10, to_us: i64::from(i) * S / 10, text })
        }

        fn pump(&mut self) -> Result<Step<()>, No> {
            let mut log = self.log.lock().unwrap();
            let roomy = log.roomy;
            if let Some(answers) = &mut log.stuck {
                *answers += 1;
                if roomy {
                    return Ok(Step::Again);
                }
                return Ok([Step::Full, Step::Got(()), Step::Again][*answers as usize % 3]);
            }
            drop(log);
            if self.at_us >= self.dur_us {
                return Ok(Step::End);
            }
            if self.pictures.len() >= 4 || self.sounds.len() >= 16 {
                return Ok(Step::Full);
            }
            if self.info.video && self.log.lock().unwrap().load != NO_PICTURES {
                self.pictures.push_back(self.at_us);
            }
            // Like a real one, it starts with a track of its own choice. Sound of no track is thrown away.
            if self.tracks.audio.is_some() && self.at_us >= self.sound_from_us {
                self.sounds.push_back(self.at_us);
            }
            if self.at_us % S == 0 {
                self.cues.push_back(Cue { from_us: self.at_us, to_us: self.at_us + S / 2, text: format!("At {}", self.at_us / S) });
            }
            self.at_us += STEP_US;
            Ok(Step::Got(()))
        }

        fn video(&mut self, slot: u32, _max_w: u32) -> Result<Step<Picture>, No> {
            Ok(match self.pictures.pop_front() {
                Some(pts_us) => Step::Got(Picture { slot, pts_us, dur_us: STEP_US, w: 320, h: 240, pitch: 1280, sar: (1, 1) }),
                None if self.at_us >= self.dur_us => Step::End,
                None => Step::Again,
            })
        }

        fn audio(&mut self, _max_frames: u32, out: &mut Sound) -> Result<Step<()>, No> {
            let Some(track) = self.tracks.audio else { return Err(No::Refused) };
            {
                let mut log = self.log.lock().unwrap();
                if self.sounds.is_empty() && log.drips > 0 {
                    log.drips -= 1;
                    self.sounds.push_back(self.at_us);
                    self.at_us += STEP_US;
                }
            }
            Ok(match self.sounds.pop_front() {
                Some(pts_us) => {
                    out.pts_us = Some(pts_us);
                    out.samples = (0..us_to_frames(STEP_US, 48_000)).flat_map(|i| [sample(track, pts_us + frames_to_us(i, 48_000)); 2]).collect();
                    Step::Got(())
                }
                None if self.at_us >= self.dur_us => Step::End,
                None => Step::Again,
            })
        }

        fn text(&mut self) -> Result<Step<Cue>, No> {
            Ok(self.cues.pop_front().map_or(Step::Again, Step::Got))
        }

        fn seek(&mut self, to_us: i64) -> Result<(), No> {
            self.log.lock().unwrap().seeks.push(to_us);
            if !self.jumps {
                return Err(No::Refused);
            }
            self.at_us = *self.keys.iter().rfind(|k| **k <= to_us).unwrap();
            self.pictures.clear();
            self.sounds.clear();
            self.cues.clear();
            Ok(())
        }

        fn select(&mut self, audio: Option<u32>, text: Option<u32>) -> Result<(), No> {
            let tracks = Tracks { audio, text };
            self.log.lock().unwrap().selects.push(tracks);
            // The third track is announced and can't be decoded.
            if audio == Some(2) {
                return Err(No::Refused);
            }
            self.tracks = tracks;
            Ok(())
        }

        fn load(&mut self, level: u32) -> Result<(), No> {
            self.log.lock().unwrap().load = level;
            if level == NO_PICTURES {
                self.pictures.clear();
            }
            Ok(())
        }

        fn close(self) -> Result<(), No> {
            self.log.lock().unwrap().closed = true;
            Ok(())
        }

        fn refused(_: &No) -> bool {
            true
        }
    }

    const FIRST: Tracks = Tracks { audio: Some(0), text: None };

    /// A sound card that says how much it still has to play, and takes real time.
    fn desk() -> Desk {
        let desk = Desk::default();
        desk.change(|c| (c.paced, c.delay_us) = (true, Some(0)));
        desk
    }

    fn session<D: MediaDecoder>(desk: &Desk) -> Session<D> {
        Session::new(desk.audio(), 4, 640)
    }

    fn events<D: MediaDecoder>(s: &mut Session<D>) -> Vec<Event> {
        std::iter::from_fn(|| s.event()).collect()
    }

    /// A screen that shows all it gets at once. The picture that is new on it.
    fn look<D: MediaDecoder>(s: &mut Session<D>, shows_us: i64, tick_us: i64) -> Option<Picture> {
        let picture = s.picture(shows_us, tick_us);
        s.drew(picture.is_some() || s.clears());
        if let Some(texts) = s.new_texts(shows_us) {
            s.wrote(texts, Drawn::Yes);
        }
        picture
    }

    /// Steps until an event comes that `is` one of the wanted. All of them until then, and the time of the last picture shown.
    fn until_seen<D: MediaDecoder>(s: &mut Session<D>, is: impl Fn(&Event) -> bool) -> (Vec<Event>, Option<i64>) {
        let (mut all, mut seen) = (Vec::new(), None);
        let picture = |s: &mut Session<D>| look(s, now_us(), 16_667).map(|p| p.pts_us);
        wait_for("the event", || {
            s.step(now_us());
            all.extend(events(s));
            let done = all.iter().any(&is);
            if !done || seen.is_none() {
                seen = picture(s).or(seen);
            }
            done
        });
        (all, seen)
    }

    fn until<D: MediaDecoder>(s: &mut Session<D>, is: impl Fn(&Event) -> bool) -> Vec<Event> {
        until_seen(s, is).0
    }

    fn settled(n: u64) -> impl Fn(&Event) -> bool {
        move |e| matches!(e, Event::Settled { n: got, .. } if *got == n)
    }

    /// The times of the sound that was written, without silence and what a fade made quieter.
    fn heard_ms(desk: &Desk, track: u32) -> Vec<i64> {
        let own = |s: &i16| (track as i64 * 10_000..(track as i64 + 1) * 10_000).contains(&i64::from(*s));
        desk.card().heard.chunks(2).skip(480).map(|f| f[0]).filter(own).map(|s| (i64::from(s) - track as i64 * 10_000) * 10).collect()
    }

    #[test]
    fn t22_a_jump_lands_on_its_target_and_not_on_a_key_picture() {
        for (from, by, want) in [(2 * S, 10 * S, 12 * S), (15 * S, -10 * S, 5 * S)] {
            let desk = desk();
            let mut s = session(&desk);
            s.load(1, 7, Film::new(40 * S), from, FIRST, true);
            assert_eq!(until_seen(&mut s, settled(1)).1, Some(from));
            // The jump is relative to what is shown.
            s.pause(now_us());
            let here = s.position(now_us());
            desk.change(|c| c.heard.clear());
            s.seek_by(2, by, now_us());
            let target = here + by;
            assert!((target - want).abs() < S / 2, "{here}");
            s.step(now_us());
            assert!(s.picture(now_us(), 16_667).is_none_or(|p| p.pts_us + STEP_US > target), "nothing of the time before");
            let (all, first) = until_seen(&mut s, settled(2));
            assert!(all.contains(&Event::Settled { n: 2, item: 7, pos_us: target, tracks: FIRST }), "{all:?}");
            let first = first.unwrap();
            assert!(first <= target && target < first + STEP_US, "{first} for {target}");
            desk.change(|c| c.heard.clear());
            s.play(now_us());
            wait_for("sound", || {
                s.step(now_us());
                desk.card().heard.len() > 4_000
            });
            let heard = heard_ms(&desk, 0);
            assert!(heard.iter().all(|ms| (target / 1000 - 10..target / 1000 + 1_000).contains(ms)), "the sound starts there too: {:?}", heard.first());
        }
    }

    #[test]
    fn t23_of_a_hundred_jumps_and_another_film_only_the_last_counts() {
        let desk = desk();
        let mut s = session(&desk);
        let film = Film::new(90 * S);
        let log = film.log.clone();
        s.load(1, 1, film, 0, FIRST, true);
        until(&mut s, settled(1));
        let mut all = Vec::new();
        for n in 2..102 {
            s.seek(n, (n as i64 * 7 % 60) * S, now_us());
            if n % 3 == 0 {
                s.step(now_us());
            }
            all.extend(events(&mut s));
        }
        assert!(log.lock().unwrap().seeks.len() < 40, "orders at hand together are one jump");
        let next = Film { keys: vec![0], ..Film::new(90 * S) };
        desk.change(|c| c.heard.clear());
        s.load(200, 2, next, 30 * S, Tracks { audio: Some(1), text: None }, true);
        all.extend(until(&mut s, settled(200)));
        let answered = |all: &[Event], n: u64| all.iter().filter(|e| matches!(e, Event::Settled { n: g, .. } | Event::Superseded { n: g } if *g == n)).count();
        assert!((2..102).chain([200]).all(|n| answered(&all, n) == 1), "every order has one answer");
        assert_eq!(all.iter().filter(|e| matches!(e, Event::Settled { .. })).last(), Some(&Event::Settled { n: 200, item: 2, pos_us: 30 * S, tracks: Tracks { audio: Some(1), text: None } }));
        let mut last = 0;
        for _ in 0..60 {
            s.step(now_us());
            if let Some(p) = look(&mut s, now_us(), 16_667) {
                assert!(p.pts_us >= 30 * S && p.pts_us >= last, "{}", p.pts_us);
                last = p.pts_us;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(last > 30 * S);
        assert!(heard_ms(&desk, 0).is_empty(), "no sound of the film before");
        assert!(heard_ms(&desk, 1).iter().all(|ms| *ms >= 29_990));
    }

    #[test]
    fn t24_another_track_during_a_jump_keeps_the_time_and_one_answer_comes() {
        let desk = desk();
        let mut s = session(&desk);
        s.load(1, 1, Film::new(60 * S), 0, FIRST, true);
        until(&mut s, settled(1));
        s.seek(2, 33 * S, now_us());
        s.step(now_us());
        let want = Tracks { audio: Some(1), text: Some(0) };
        s.select(3, want, now_us());
        let mut all = events(&mut s);
        desk.change(|c| c.heard.clear());
        all.extend(until(&mut s, settled(3)));
        for _ in 0..20 {
            s.step(now_us());
            std::thread::sleep(Duration::from_millis(5));
        }
        all.extend(events(&mut s));
        let answers: Vec<_> = all.iter().filter(|e| !matches!(e, Event::Settled { n: 2, .. })).collect();
        // The jump may have been done before the other order came; then it has its own answer, else it was replaced.
        assert_eq!(answers.last(), Some(&&Event::Settled { n: 3, item: 1, pos_us: s.from_us, tracks: want }), "{all:?}");
        assert!(s.from_us >= 33 * S && s.from_us < 34 * S, "{}", s.from_us);
        assert!(heard_ms(&desk, 1).iter().all(|ms| *ms >= 32_990));
        assert_eq!(s.texts(now_us()).sub, "At 33");

        // A track that can't be decoded: the one before stays, and the answer says so.
        s.select(4, Tracks { audio: Some(2), text: None }, now_us());
        let all = until(&mut s, settled(4));
        assert!(matches!(all.last(), Some(Event::Settled { n: 4, tracks, .. }) if *tracks == want), "{all:?}");
        // In a new film there is none before: it goes on without that one, and keeps the subtitles.
        s.load(5, 2, Film::new(60 * S), 0, Tracks { audio: Some(2), text: Some(0) }, true);
        let all = until(&mut s, settled(5));
        assert!(matches!(all.last(), Some(Event::Settled { tracks: Tracks { audio: None, text: Some(0) }, .. })), "{all:?}");
    }

    #[test]
    fn t96_a_sound_that_hangs_gives_no_answer_that_it_is_done_and_no_second_stream() {
        let desk = desk();
        let mut s = session(&desk);
        s.load(1, 1, Film::new(60 * S), 0, FIRST, true);
        until(&mut s, settled(1));
        desk.change(|c| c.hangs = true);
        wait_for("the writer in the driver", || {
            s.step(now_us());
            desk.card().hanging
        });
        s.seek(2, 30 * S, now_us());
        let began = now_us();
        for ms in (0..750).step_by(50) {
            s.step(began + ms * 1000);
        }
        assert_eq!(events(&mut s), [], "neither done nor given up");
        s.step(began + 751_000);
        assert_eq!(events(&mut s), [Event::Stalled { n: 2, item: 1, pos_us: 30 * S }]);
        assert!(!s.playing());
        assert_eq!(s.position(now_us()), 30 * S, "the target is kept");
        // Play while it still hangs: only another process can go on, and nothing opens beside the old stream.
        s.play(now_us());
        assert_eq!(events(&mut s), [Event::NeedsNewHost { item: 1, pos_us: 30 * S, tracks: FIRST }]);
        assert_eq!(desk.card().opened, 1);

        // The driver comes back ten seconds later: still paused, nothing more of the old sound, no late answer.
        let before = desk.card().heard.len();
        desk.change(|c| c.hangs = false);
        wait_for("the old sound gone", || s.audio.view(now_us()).silent);
        for ms in (10_000..10_500).step_by(50) {
            s.step(began + ms * 1000);
        }
        assert_eq!(events(&mut s), []);
        assert!(desk.card().heard.len() <= before + 2 * 480, "at most the block that was in the driver");
        desk.change(|c| c.heard.clear());
        s.play(now_us());
        until(&mut s, settled(2));
        wait_for("sound", || {
            s.step(now_us());
            desk.card().heard.len() > 4_000
        });
        assert!(heard_ms(&desk, 0).iter().all(|ms| *ms >= 29_990), "only sound from the target on");
        assert_eq!((desk.card().opened, s.playing()), (1, true));
    }

    /// A decoder that lives and answers and never gives a picture or a sound: while a title opens, and in the middle of one.
    #[test]
    fn a_decoder_that_answers_and_gives_nothing_for_five_seconds_ends_the_title() {
        let stuck = |log: &Arc<Mutex<Log>>, on: bool| log.lock().unwrap().stuck = on.then_some(0);
        let lost = |s: &mut Session<Film>| matches!(events(s)[..], [Event::Failed { item: 1, cause: Why::TimedOut, .. }]);
        // While it opens, far into the film. What comes in between, however little, is progress.
        let desk = desk();
        let mut s = session(&desk);
        let film = Film::new(60 * S);
        let log = film.log.clone();
        s.load(1, 1, film, 15 * S, FIRST, true);
        let t0 = now_us();
        s.step(t0);
        // The steps take no time here, the writer's word does.
        wait_for("silence", || s.audio.view(now_us()).silent);
        for (at, on) in [(100_000, true), (4 * S, true), (4 * S + 1, false), (4 * S + 2, true), (8 * S, true), (8 * S + 900_000, true)] {
            stuck(&log, on);
            s.step(t0 + at);
            assert_eq!(events(&mut s), [], "at {at}");
        }
        s.step(t0 + 9 * S + 100_000);
        assert!(lost(&mut s) && !s.playing());
        assert_eq!(Arc::strong_count(&log), 1, "the decoder is gone, and with it its process");

        // Music that plays, runs dry, and is paused in between: that time doesn't count.
        let mut s = session(&desk);
        let mut song = Film::new(60 * S);
        song.info.video = false;
        let log = song.log.clone();
        s.load(1, 1, song, 0, FIRST, true);
        until(&mut s, settled(1));
        stuck(&log, true);
        wait_for("the end of what there was", || {
            s.step(now_us());
            s.audio.view(now_us()).queued == 0
        });
        let t0 = now_us();
        s.step(t0 + 4 * S);
        s.pause(t0 + 4 * S);
        s.step(t0 + 60 * S);
        s.play(t0 + 60 * S);
        s.step(t0 + 60 * S);
        s.step(t0 + 64 * S);
        assert_eq!(events(&mut s), []);
        s.step(t0 + 65 * S + 100_000);
        assert!(lost(&mut s) && !s.playing());
    }

    /// The writer begins again only with 100 ms. A rest of 40 ms, and then nothing: the sound stands still, and the film with it, also
    /// where pictures wait.
    #[test]
    fn a_rest_of_sound_too_short_to_begin_with_holds_the_title_no_longer_than_nothing_at_all() {
        for video in [false, true] {
            let desk = desk();
            let mut s = session(&desk);
            let mut film = Film::new(60 * S);
            film.info.video = video;
            let log = film.log.clone();
            s.load(1, 1, film, 0, FIRST, true);
            until(&mut s, settled(1));
            {
                let mut log = log.lock().unwrap();
                (log.stuck, log.roomy) = (Some(0), video);
            }
            let runs = |s: &Session<Film>| s.audio.view(now_us()).running;
            wait_for("the end of what there was", || {
                s.step(now_us());
                look(&mut s, now_us(), 16_667);
                s.audio.view(now_us()).queued == 0 && !runs(&s)
            });
            if video {
                // The next picture is there, and its time never comes.
                s.ahead.push_back(Picture { slot: 0, pts_us: 50 * S, dur_us: STEP_US, w: 320, h: 240, pitch: 1280, sar: (1, 1) });
            }
            log.lock().unwrap().drips = 1;
            let t0 = now_us();
            s.step(t0);
            std::thread::sleep(Duration::from_millis(30));
            let view = s.audio.view(now_us());
            assert_eq!((view.queued, view.running, view.stuck_us), (1_920, false, 0), "40 ms wait, and that is no hang of the driver");
            s.step(t0 + 1);
            s.step(t0 + 4 * S);
            assert_eq!(events(&mut s), [], "video {video}");
            // With enough to go on it plays: that was no end.
            log.lock().unwrap().drips = 2;
            s.step(t0 + 4 * S + 1);
            wait_for("the sound again", || s.audio.view(now_us()).queued == 0 && !runs(&s));
            log.lock().unwrap().drips = 1;
            s.step(t0 + 6 * S);
            s.step(t0 + 6 * S + 1);
            s.step(t0 + 10 * S);
            assert_eq!(events(&mut s), [], "video {video}: the five seconds begin anew");
            s.step(t0 + 11 * S + 100_000);
            assert!(matches!(events(&mut s)[..], [Event::Failed { item: 1, cause: Why::TimedOut, .. }]) && !s.playing(), "video {video}");
            assert_eq!(Arc::strong_count(&log), 1, "the decoder is gone");
        }
    }

    #[test]
    fn the_next_film_has_its_subtitles_at_their_own_time() {
        let desk = desk();
        let mut s = session(&desk);
        let words = Tracks { audio: Some(0), text: Some(0) };
        // "At 1" is said from 1 s to 1.5 s.
        s.load(1, 1, Film::new(60 * S), 1_200_000, words, false);
        until(&mut s, settled(1));
        assert_eq!(s.texts(now_us()).sub, "At 1");
        assert!(s.obey(Command::TextsLater(S), now_us()));
        assert_eq!(s.texts(now_us()).sub, "", "a second later it is still to come");
        s.load(2, 2, Film::new(60 * S), 1_200_000, words, false);
        until(&mut s, settled(2));
        assert_eq!(s.texts(now_us()).sub, "At 1");
    }

    #[test]
    fn behind_a_dark_screen_only_the_sound_is_decoded_and_seldom_looked_after() {
        let desk = desk();
        let mut s = session(&desk);
        let song = |log: &Arc<Mutex<Log>>| Film { log: log.clone(), ..Film::new(60 * S) };
        let (first, second) = (Arc::<Mutex<Log>>::default(), Arc::<Mutex<Log>>::default());
        let load = |log: &Arc<Mutex<Log>>| log.lock().unwrap().load;
        s.load(1, 1, song(&first), 0, FIRST, true);
        until(&mut s, settled(1));
        s.dark(true);
        assert_eq!((load(&first), s.ahead.len()), (NO_PICTURES, 0));
        // Another place and the next song stay so.
        s.seek(2, 30 * S, now_us());
        until(&mut s, settled(2));
        assert_eq!(load(&first), NO_PICTURES);
        s.load(3, 2, song(&second), 0, FIRST, true);
        until(&mut s, settled(3));
        assert_eq!((load(&second), s.ahead.len()), (NO_PICTURES, 0));
        s.dark(false);
        assert_eq!(load(&second), 0);

        // The loop itself: how often it comes round in a second.
        struct Counts(u32);
        impl Screen<Film> for Counts {
            fn next(&mut self) -> (i64, i64) {
                self.0 += 1;
                (now_us() + 16_667, 16_667)
            }
            fn show(&mut self, _: &Film, _: &Picture) -> bool {
                true
            }
            fn clear(&mut self) -> bool {
                true
            }
            fn texts(&mut self, _: &Texts) -> Drawn {
                Drawn::Yes
            }
        }
        s.dark(true);
        let (tx, rx) = std::sync::mpsc::channel();
        let heard = desk.card().heard.len();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(1));
            tx.send(Command::Quit)
        });
        let mut screen = Counts(0);
        run(s, &rx, &mut screen, &mut |_: Event| {});
        assert!(screen.0 <= 20, "{} rounds", screen.0);
        assert!(desk.card().heard.len() - heard > 48_000 * 2 * 7 / 10, "and the music goes on without a hole");
    }

    #[test]
    fn t96_music_that_hangs_while_it_plays_is_paused_where_it_is() {
        let desk = desk();
        let mut s = session(&desk);
        let mut song = Film::new(60 * S);
        song.info.video = false;
        s.load(1, 5, song, 10 * S, FIRST, true);
        until(&mut s, settled(1));
        desk.change(|c| c.hangs = true);
        wait_for("the writer in the driver", || {
            s.step(now_us());
            desk.card().hanging
        });
        s.step(now_us() + 800_000);
        let all = events(&mut s);
        let [Event::Stalled { n: 0, item: 5, pos_us }] = all[..] else { panic!("{all:?}") };
        assert!((10 * S..12 * S).contains(&pos_us) && !s.playing());
        desk.change(|c| c.hangs = false);
        wait_for("the old sound gone", || s.audio.view(now_us()).silent);
        s.play(now_us());
        let all = until(&mut s, settled(0));
        assert_eq!(all, [Event::Settled { n: 0, item: 5, pos_us, tracks: FIRST }]);
    }

    /// At zero volume some codecs' clock stands (`codec-silent`) and nothing reads the sound: a film stayed on its
    /// first picture for good. It runs on without sound and has it at once when the volume comes up, also from the
    /// middle; a jump, a pause and a closing lid work meanwhile.
    #[test]
    fn a_silent_codec_holds_up_neither_film_nor_music_and_sounds_again_at_once() {
        for video in [true, false] {
            let desk = desk();
            // Music: the driver gives the waiting write up again and again, which is no lost output.
            desk.change(|c| (c.stands, c.gives_up) = (true, (!video).then(|| Duration::from_millis(150))));
            let mut s = session(&desk);
            let mut film = Film::new(60 * S);
            film.info.video = video;
            s.load(1, 1, film, 0, FIRST, true);
            until(&mut s, settled(1));
            // As the host asks: the picture for the refresh to come, the place for now.
            let turn = |s: &mut Session<Film>| {
                s.step(now_us());
                let shown = look(s, now_us() + 16_667, 16_667).map(|p| p.pts_us);
                s.reached(now_us());
                shown
            };
            // One second of real time is one second of film, however often and for whatever moment it is asked.
            let tempo = |s: &mut Session<Film>| {
                let (from, began) = (s.position(now_us()), now_us());
                while now_us() - began < S {
                    turn(s);
                    std::thread::sleep(Duration::from_millis(5));
                }
                let (went, took) = (s.position(now_us()) - from, now_us() - began);
                assert!((went - took).abs() < S / 5, "video {video}: {went} us of film in {took} us");
            };
            let play_on = |s: &mut Session<Film>, to: i64| {
                let mut shown = None;
                wait_for("the film to go on", || {
                    shown = turn(s).or(shown);
                    std::thread::sleep(Duration::from_millis(5));
                    let all = events(s);
                    assert!(all.is_empty(), "video {video}: {all:?}");
                    s.position(now_us()) >= to
                });
                assert!(!video || shown.is_some_and(|p| p >= to - S / 2), "the pictures too: {shown:?}");
            };
            play_on(&mut s, 3 * S / 2);
            tempo(&mut s);
            assert!(desk.card().heard.len() < 2 * 48_000, "nothing is heard");

            s.seek(2, 30 * S, now_us());
            until(&mut s, settled(2));
            play_on(&mut s, 31 * S);

            s.pause(now_us());
            let held = s.position(now_us());
            std::thread::sleep(Duration::from_millis(200));
            s.step(now_us());
            assert!((s.position(now_us()) - held).abs() < S / 10, "a pause holds");
            s.play(now_us());
            play_on(&mut s, held + S / 2);

            // The lid: the silence is certain at once, or the app ends this process as hung.
            let hush = s.audio.hush();
            hush.set(true);
            assert!(hush.proven(Duration::from_millis(300)), "video {video}");
            hush.set(false);

            // Louder: sound at once, from where the film is.
            let here = s.position(now_us());
            let up = now_us();
            desk.change(|c| {
                c.heard.clear();
                c.stands = false;
            });
            wait_for("sound", || {
                s.step(now_us());
                desk.card().heard.len() > 2 * 4_000
            });
            assert!(now_us() - up < S, "at once");
            // The newest of it: the driver may first take what was waiting when the clock stopped.
            let new = *heard_ms(&desk, 0).last().unwrap();
            assert!((here / 1000 - 200..here / 1000 + 700).contains(&new), "video {video}: {new} ms for a film at {} ms", here / 1000);
            play_on(&mut s, here + S);

            // And silent again while it plays.
            desk.change(|c| c.stands = true);
            let from = s.position(now_us());
            play_on(&mut s, from + S / 2);
            tempo(&mut s);
            desk.change(|c| c.stands = false);
            play_on(&mut s, from + 2 * S);

            // Closed while silent, the output isn't taken for a hung one.
            desk.change(|c| c.stands = true);
            let from = s.position(now_us());
            play_on(&mut s, from + S / 2);
            assert!(s.close(), "video {video}: taken for hung");
        }
    }

    #[test]
    fn a_file_without_sound_for_its_first_seconds_plays_from_the_start() {
        // The second time with a silent codec, whose clock stands.
        for silent in [false, true] {
            let desk = desk();
            desk.change(|c| c.stands = silent);
            let mut s = session(&desk);
            let film = Film { sound_from_us: 3 * S, keys: vec![0], ..Film::new(5 * S) };
            s.load(1, 1, film, 0, FIRST, true);
            until(&mut s, settled(1));
            let (from, began) = (s.position(now_us()), now_us());
            let mut shown = Vec::new();
            let mut play_to = |s: &mut Session<Film>, to: i64| {
                wait_for("the film to go on", || {
                    s.step(now_us());
                    shown.extend(look(s, now_us() + 16_667, 16_667).map(|p| p.pts_us));
                    std::thread::sleep(Duration::from_millis(2));
                    let all = events(s);
                    assert!(all.is_empty(), "silent {silent}: {all:?}");
                    shown.last().is_some_and(|p| *p >= to)
                });
                assert!(shown.is_sorted() && shown.len() as i64 >= to / S * 15, "silent {silent}: {shown:?}");
            };
            play_to(&mut s, S);
            assert!(desk.card().heard.iter().all(|s| *s == 0), "silence in between");
            // Past the place where its sound begins, and no faster than real time.
            play_to(&mut s, 4 * S);
            let (went, took) = (s.position(now_us()) - from, now_us() - began);
            assert!((went - took).abs() < S / 5, "silent {silent}: {went} us of film in {took} us");
        }
    }

    #[test]
    fn a_film_ends_once_after_its_last_picture_and_a_silent_one_runs_by_itself() {
        for sound in [true, false] {
            let desk = desk();
            let mut s = session(&desk);
            let film = Film { keys: vec![0], ..Film::new(S) };
            let log = film.log.clone();
            s.load(1, 3, film, S / 2, Tracks { audio: sound.then_some(0), text: None }, true);
            let mut shown = 0;
            let mut all = Vec::new();
            wait_for("the end", || {
                s.step(now_us());
                shown = look(&mut s, now_us(), 16_667).map_or(shown, |p| p.pts_us);
                all.extend(events(&mut s));
                std::thread::sleep(Duration::from_millis(1));
                all.contains(&Event::Ended { item: 3 })
            });
            assert_eq!((shown, all.len(), s.playing()), (S - STEP_US, 2, false), "{all:?}");
            assert_eq!(desk.card().heard.is_empty(), !sound);
            assert!(s.close() && log.lock().unwrap().closed);
        }
    }

    #[test]
    fn a_file_that_cannot_be_jumped_in_says_so_and_goes_on() {
        let desk = desk();
        let mut s = session(&desk);
        s.load(1, 1, Film { jumps: false, ..Film::new(60 * S) }, 30 * S, FIRST, true);
        let all = until(&mut s, settled(1));
        assert_eq!(all, [Event::NoJumps { n: 1 }, Event::Settled { n: 1, item: 1, pos_us: 0, tracks: FIRST }]);
    }

    #[test]
    fn pictures_that_come_too_late_make_the_decoder_leave_some_out() {
        let mut s = session(&desk());
        let film = Film { keys: vec![0], ..Film::new(60 * S) };
        let log = film.log.clone();
        s.load(1, 1, film, 0, Tracks::default(), true);
        until(&mut s, settled(1));
        // The film's clock is ahead of all there is.
        for _ in 0..LATE_PICTURES {
            assert_eq!(log.lock().unwrap().load, 0);
            s.step(now_us());
            look(&mut s, now_us() + 20 * S, 16_667).unwrap();
        }
        assert_eq!(log.lock().unwrap().load, 1);
        assert!(s.counts().late >= u64::from(LATE_PICTURES) && s.counts().skipped > 0);
    }

    #[test]
    fn the_loop_shows_pictures_and_texts_answers_orders_and_says_when_texts_cannot_be_shown() {
        struct Tv(Vec<i64>, Vec<Texts>, Drawn);
        impl Screen<Film> for Tv {
            fn next(&mut self) -> (i64, i64) {
                (now_us() + 5_000, 16_667)
            }
            fn show(&mut self, _: &Film, picture: &Picture) -> bool {
                self.0.push(picture.pts_us);
                true
            }
            fn clear(&mut self) -> bool {
                true
            }
            fn texts(&mut self, texts: &Texts) -> Drawn {
                self.1.push(texts.clone());
                self.2
            }
        }
        for drawn in [Drawn::Yes, Drawn::No] {
            let desk = desk();
            let (tx, rx) = std::sync::mpsc::channel();
            let mut tv = Tv(Vec::new(), Vec::new(), drawn);
            let tracks = Tracks { audio: Some(0), text: Some(0) };
            tx.send(Command::Load { n: 1, item: 1, decoder: Film::new(60 * S), at_us: 0, tracks, play: true }).unwrap();
            tx.send(Command::Bar(Some(Bar::default()))).unwrap();
            for n in 2..5 {
                tx.send(Command::SeekBy { n, by_us: 10 * S }).unwrap();
            }
            let mut all = Vec::new();
            let mut tx = Some(tx);
            assert!(run(session(&desk), &rx, &mut tv, &mut |event: Event| {
                if let Event::Settled { .. } = event {
                    // The first picture is on its way; the loop ends with its last sender.
                    let tx = tx.take().unwrap();
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(200));
                        tx.send(Command::Quit).unwrap();
                    });
                }
                all.push(event);
            }));
            assert_eq!(all.iter().filter(|e| matches!(e, Event::Settled { n: 4, pos_us, .. } if *pos_us == 30 * S)).count(), 1, "{all:?}");
            assert!(tv.0[0] == 30 * S && tv.0.is_sorted() && tv.0.len() > 1, "{:?}", tv.0);
            assert_eq!(all.contains(&Event::NoTexts), drawn == Drawn::No);
            if drawn == Drawn::Yes {
                assert!(tv.1.iter().any(|t| t.sub == "At 30" && t.seek.starts_with("30;60;play;")), "{:?}", tv.1);
            } else {
                assert_eq!(tv.1.len(), 1, "asked once");
            }
        }
    }

    /// A file read packet by packet, whose decoder keeps one picture beside those the session has taken: with that it takes no more, and
    /// what comes later in the file stays there. Every sample of its sound says its own time in ms, plus one.
    struct Reel {
        packets: Vec<Packet>,
        next: usize,
        pictures: VecDeque<(i64, i64)>,
        /// The decoder gives a picture out only when it has so many after it.
        behind: usize,
        sounds: VecDeque<(Option<i64>, i64)>,
        sound: bool,
        ends_us: i64,
    }

    #[derive(Clone, Copy)]
    enum Packet {
        Picture { pts_us: i64, dur_us: i64 },
        /// `BLOCK_US` of sound that belongs to `at_us`; the file says `pts_us`.
        Sound { pts_us: Option<i64>, at_us: i64 },
    }

    const BLOCK_US: i64 = 20_000;

    impl Reel {
        /// Pictures from `pictures_from` on that stay as long as `durs` say, in turn, and sound from `sound_from` on.
        fn new(pictures_from: i64, durs: &[i64], sound_from: i64, ends_us: i64) -> Reel {
            let mut packets = Vec::new();
            let mut pts_us = pictures_from;
            for dur_us in durs.iter().cycle() {
                if pts_us >= ends_us {
                    break;
                }
                packets.push((pts_us, Packet::Picture { pts_us, dur_us: *dur_us }));
                pts_us += dur_us;
            }
            packets.extend((sound_from..ends_us).step_by(BLOCK_US as usize).map(|at_us| (at_us, Packet::Sound { pts_us: Some(at_us), at_us })));
            packets.sort_by_key(|p| p.0);
            Reel { packets: packets.into_iter().map(|p| p.1).collect(), next: 0, pictures: VecDeque::new(), behind: 0, sounds: VecDeque::new(), sound: false, ends_us }
        }

        /// The same film with its sound a little further back in the file, as many programs write it.
        fn sound_later_in_file(mut self, by_us: i64) -> Reel {
            self.packets.sort_by_key(|p| match p {
                Packet::Picture { pts_us, .. } => *pts_us,
                Packet::Sound { at_us, .. } => at_us + by_us,
            });
            self
        }

        fn over(&self) -> bool {
            self.next == self.packets.len()
        }
    }

    impl MediaDecoder for Reel {
        type Error = No;

        fn open(&mut self, _: u32, _: u32) -> Result<(), No> {
            Ok(())
        }

        fn info(&mut self) -> Result<Info, No> {
            Ok(Info { dur_us: Some(self.ends_us), audio_tracks: 1, text_tracks: 0, chapters: 0, video: true })
        }

        fn chapter(&mut self, _: u32) -> Result<Cue, No> {
            Err(No::Refused)
        }

        fn pump(&mut self) -> Result<Step<()>, No> {
            match self.packets.get(self.next) {
                None => return Ok(Step::End),
                Some(Packet::Picture { .. }) if self.pictures.len() > self.behind => return Ok(Step::Full),
                Some(Packet::Sound { .. }) if self.sounds.len() >= 4 => return Ok(Step::Full),
                Some(Packet::Picture { pts_us, dur_us }) => self.pictures.push_back((*pts_us, *dur_us)),
                Some(Packet::Sound { pts_us, at_us }) => self.sounds.extend(self.sound.then_some((*pts_us, *at_us))),
            }
            self.next += 1;
            Ok(Step::Got(()))
        }

        fn video(&mut self, slot: u32, _: u32) -> Result<Step<Picture>, No> {
            let ready = self.pictures.len() > self.behind || self.over();
            Ok(match if ready { self.pictures.pop_front() } else { None } {
                Some((pts_us, dur_us)) => Step::Got(Picture { slot, pts_us, dur_us, w: 320, h: 240, pitch: 1280, sar: (1, 1) }),
                None if self.over() => Step::End,
                None => Step::Again,
            })
        }

        fn audio(&mut self, _: u32, out: &mut Sound) -> Result<Step<()>, No> {
            Ok(match self.sounds.pop_front() {
                Some((pts_us, at_us)) => {
                    out.pts_us = pts_us;
                    out.samples = (0..us_to_frames(BLOCK_US, 48_000)).flat_map(|i| [((at_us + frames_to_us(i, 48_000)) / 1000 + 1) as i16; 2]).collect();
                    Step::Got(())
                }
                None if self.over() => Step::End,
                None => Step::Again,
            })
        }

        fn text(&mut self) -> Result<Step<Cue>, No> {
            Ok(Step::End)
        }

        fn seek(&mut self, to_us: i64) -> Result<(), No> {
            let before = |p: &Packet| matches!(p, Packet::Picture { pts_us, .. } if *pts_us <= to_us);
            self.next = self.packets.iter().rposition(before).unwrap_or(0);
            self.pictures.clear();
            self.sounds.clear();
            Ok(())
        }

        fn select(&mut self, audio: Option<u32>, _: Option<u32>) -> Result<(), No> {
            self.sound = audio.is_some();
            Ok(())
        }

        fn load(&mut self, _: u32) -> Result<(), No> {
            Ok(())
        }

        fn close(self) -> Result<(), No> {
            Ok(())
        }

        fn refused(_: &No) -> bool {
            true
        }
    }

    /// What was seen and heard of a film, as (moment, time in the film).
    struct Played {
        pictures: Vec<(i64, i64)>,
        sound: Vec<(i64, i64)>,
        counts: Counts,
    }

    impl Played {
        /// How far the pictures are behind the sound, at most and at least, while both are there.
        fn off(&self) -> (i64, i64) {
            let mut sound = self.sound.iter().peekable();
            let mut offs = Vec::new();
            for (at, pts) in &self.pictures {
                while sound.next_if(|s| s.0 < *at).is_some() {}
                if let Some(heard) = sound.peek().filter(|s| s.0 - at < 1_000) {
                    offs.push(heard.1 - pts);
                }
            }
            assert!(offs.len() > 10, "{} pictures with sound", offs.len());
            (*offs.iter().min().unwrap(), *offs.iter().max().unwrap())
        }

        /// How much longer the film took than it is, between two of its times.
        fn lost(&self, from_us: i64, to_us: i64) -> i64 {
            let at = |us: i64| self.pictures.iter().find(|p| p.1 >= us).unwrap();
            let (a, b) = (at(from_us), at(to_us));
            (b.0 - a.0) - (b.1 - a.1)
        }
    }

    /// Plays `reel` from `from_us` to its end, on a 60 Hz screen and with a driver that has a buffer of 64 ms.
    fn play_all(reel: Reel, from_us: i64, later_us: i64) -> Played {
        play_with(reel, from_us, later_us, |_| {})
    }

    /// `act` does what the player does, before every refresh.
    fn play_with(reel: Reel, from_us: i64, later_us: i64, mut act: impl FnMut(&mut Session<Reel>)) -> Played {
        const TICK_US: i64 = 16_667;
        let desk = Desk::default();
        desk.change(|c| (c.ring, c.later_us) = (3_072, later_us));
        let mut s = session(&desk);
        s.load(1, 1, reel, from_us, FIRST, true);
        let (mut pictures, mut all) = (Vec::new(), Vec::new());
        wait_for("the end", || {
            act(&mut s);
            while s.step(now_us()) {}
            let shows_us = (now_us() / TICK_US + 1) * TICK_US;
            pictures.extend(look(&mut s, shows_us, TICK_US).map(|p| (shows_us, p.pts_us)));
            all.extend(events(&mut s));
            std::thread::sleep(Duration::from_micros((shows_us - now_us()).max(0) as u64));
            all.contains(&Event::Ended { item: 1 })
        });
        assert_eq!(all.len(), 2, "{all:?}");
        assert!(pictures.is_sorted_by_key(|p| p.1), "never backwards");
        // What a fade in made quieter says nothing.
        let mut loud = 0;
        let mut sound = desk.card().at_the_ear();
        sound.retain(|s| {
            loud = if s.1 == 0 { 0 } else { loud + 1 };
            loud > 480
        });
        let sound = sound.into_iter().map(|(at, ms)| (at, (i64::from(ms) - 1) * 1000)).collect();
        Played { pictures, sound, counts: s.counts() }
    }

    #[test]
    fn t21_t75_a_film_whose_sound_begins_after_three_seconds_plays_through_at_every_frame_rate() {
        let rates: [&[i64]; 3] = [&[16_667, 16_667, 16_666], &[16_683], &[8_000, 41_000, 16_000, 90_000, 25_000]];
        let films: Vec<_> = rates.map(|durs| std::thread::spawn(move || play_all(Reel::new(0, durs, 3 * S, 4 * S), 2 * S, 0))).into();
        for (film, durs) in films.into_iter().zip(rates) {
            let played = film.join().unwrap();
            let longest = durs.iter().max().unwrap();
            assert!(played.pictures[0].1 <= 2 * S + 40_000 && played.pictures.last().unwrap().1 + longest + 20_000 >= 4 * S, "{durs:?}: {:?}", played.pictures.last());
            // It neither waits for the sound nor counts the silence before it twice.
            let lost = played.lost(2 * S + 100_000, 3 * S + 800_000);
            assert!(lost.abs() < 60_000 + longest, "{durs:?}: {lost} us lost");
            // The first of the sound is there, after its fade in, and all that follows.
            let (first, last) = (played.sound[0].1, played.sound.last().unwrap().1);
            assert!((3 * S..3 * S + 12_000).contains(&first) && last >= 4 * S - 2_000, "{durs:?}: {first} to {last}");
            let (least, most) = played.off();
            assert!(least >= -20_000 - 8_334 && most <= 20_000 + longest, "{durs:?}: {least} to {most}");
        }
    }

    #[test]
    fn t75_sixty_pictures_a_second_play_with_sound_from_the_start_and_before_the_first_picture() {
        let durs = &[16_667, 16_667, 16_666];
        let both = std::thread::spawn(|| play_all(Reel::new(0, durs, 0, 2 * S).sound_later_in_file(40_000), 0, 0));
        let sound_first = play_all(Reel::new(S, durs, 0, 2 * S), 0, 0);
        for (played, from) in [(both.join().unwrap(), 0), (sound_first, S)] {
            assert!(played.lost(from + 100_000, 2 * S - 100_000).abs() < 60_000, "{}", played.lost(from + 100_000, 2 * S - 100_000));
            let breaks: Vec<_> = played.sound.windows(2).filter(|w| w[1].0 - w[0].0 > 1_000 || !(0..=1_000).contains(&(w[1].1 - w[0].1))).collect();
            assert!(played.sound[0].1 < 20_000 && breaks.len() <= 1, "from {from}: it starts at {:?} and breaks at {breaks:?}", played.sound[0]);
            assert!(played.counts.skipped < 12, "nearly every picture is shown: {:?}", played.counts);
            let later = Played { pictures: played.pictures[1..].to_vec(), ..played };
            let (least, most) = later.off();
            assert!(least >= -28_334 && most <= 36_667, "{least} to {most}");
        }
    }

    #[test]
    fn t75_a_pause_or_another_output_before_the_first_sound_and_a_gap_later_keep_the_time() {
        let late = || Reel::new(0, &[16_667, 16_667, 16_666], S, 2 * S);
        let paused = std::thread::spawn(move || {
            let mut since = None;
            play_with(late(), 0, 0, move |s| {
                let now = now_us();
                match since {
                    None if s.position(now) > 400_000 => {
                        s.pause(now);
                        since = Some((now, s.position(now)));
                    }
                    Some((at, pos_us)) if !s.playing() => {
                        assert_eq!(s.position(now), pos_us);
                        if now - at > 300_000 {
                            s.play(now);
                        }
                    }
                    _ => {}
                }
            })
        });
        let reopened = std::thread::spawn(move || {
            let mut done = false;
            play_with(late(), 0, 0, move |s| {
                if !done && s.position(now_us()) > 400_000 {
                    s.reopen_sound();
                    done = true;
                }
            })
        });
        let mut gap = late();
        gap.packets = Reel::new(0, &[16_667, 16_667, 16_666], 0, 2 * S).packets;
        gap.packets.retain(|p| !matches!(p, Packet::Sound { at_us, .. } if (500_000..S).contains(at_us)));
        for (what, played, lost_us) in [("pause", paused.join().unwrap(), 300_000), ("output", reopened.join().unwrap(), 0), ("gap", play_all(gap, 0, 0), 0)] {
            let lost = played.lost(200_000, 2 * S - 100_000) - lost_us;
            assert!(lost.abs() < 80_000, "{what}: {lost} us lost");
            let (least, most) = played.off();
            assert!(least >= -28_334 && most <= 36_667, "{what}: {least} to {most}");
            let second = played.sound.iter().find(|s| s.1 >= S).unwrap().1;
            assert!(second < S + 12_000 && played.sound.last().unwrap().1 >= 2 * S - 2_000, "{what}: the sound starts at {second}");
        }
    }

    #[test]
    fn t75_sound_that_is_heard_late_is_never_kept_waiting_by_pictures() {
        // Bluetooth: 200 ms on the way, and the pictures at hand reach only 80 ms ahead.
        let played = play_all(Reel::new(0, &[16_667, 16_667, 16_666], 0, 3 * S), 0, 200_000);
        let lost = played.lost(S, 3 * S - 200_000);
        assert!(lost < 100_000, "{lost} us lost: the film keeps its speed, {:?}", played.counts);
        // Four pictures have to reach over what is on the way, the driver's buffer and what waits for it: about ten a second.
        assert!(played.counts.skipped > 0 && played.pictures.len() >= 24, "some pictures are left out for it: {:?}", played.counts);
        let (least, most) = played.off();
        assert!(least >= -28_334 && most <= 150_000, "{least} to {most}");
    }

    #[test]
    fn t74_the_old_picture_stays_until_a_slow_decoder_gives_the_first_of_the_new_ones() {
        let desk = desk();
        let mut s = session(&desk);
        s.load(1, 1, Reel { behind: 9, ..Reel::new(0, &[41_708], 0, 20 * S) }, 0, FIRST, true);
        assert!(until_seen(&mut s, settled(1)).1.is_some_and(|p| p < 100_000));
        s.seek(2, 10 * S, now_us());
        let mut shown = None;
        wait_for("the jump", || {
            s.step(now_us());
            assert!(!s.clears(), "the screen never goes black on the way");
            shown = shown.or(look(&mut s, now_us(), 16_667).map(|p| p.pts_us));
            events(&mut s).iter().any(settled(2))
        });
        assert!(shown.is_some_and(|p| (10 * S - 41_708..=10 * S).contains(&p)), "{shown:?}");
    }

    #[test]
    fn t75_sound_without_a_time_or_from_before_the_start_belongs_where_it_follows() {
        let mut reel = Reel::new(0, &[40_000], 0, S);
        // The codec's first block lies before 0; then the file says no time at all, and later one again.
        reel.packets.insert(0, Packet::Sound { pts_us: Some(-BLOCK_US), at_us: 30 * S });
        for p in &mut reel.packets {
            if let Packet::Sound { pts_us, at_us } = p {
                *pts_us = pts_us.filter(|_| !(100_000..600_000).contains(at_us));
            }
        }
        let played = play_all(reel, 0, 0);
        assert!(played.sound.iter().all(|s| s.1 < S), "nothing of the block before the start");
        let (least, most) = played.off();
        assert!(least >= -28_334 && most <= 60_000, "{least} to {most}");
    }

    #[test]
    fn t20_a_driver_that_never_says_what_is_heard_holds_the_film_and_then_pauses_it() {
        let desk = desk();
        desk.change(|c| c.delay_us = None);
        let mut s = session(&desk);
        s.load(1, 1, Film::new(60 * S), 10 * S, FIRST, true);
        until(&mut s, settled(1));
        let mut all = Vec::new();
        wait_for("the pause", || {
            s.step(now_us());
            assert_eq!(s.position(now_us()), 10 * S);
            assert!(look(&mut s, now_us(), 16_667).is_none(), "the first picture stays");
            all.extend(events(&mut s));
            !all.is_empty()
        });
        assert_eq!(all, [Event::Stalled { n: 0, item: 1, pos_us: 10 * S }]);
        assert!(!s.playing());
        desk.change(|c| c.delay_us = Some(0));
        wait_for("the old sound gone", || s.audio.view(now_us()).silent);
        s.play(now_us());
        until(&mut s, settled(0));
        wait_for("the film", || {
            s.step(now_us());
            s.position(now_us()) > 10 * S + 100_000
        });
    }

    #[test]
    fn t96_an_output_that_hangs_while_it_opens_pauses_the_film_and_nothing_opens_beside_it() {
        #[derive(Clone, Copy, Debug, PartialEq)]
        enum When {
            Start,
            Reopened,
            Jump,
            OtherFilm,
            Music,
        }
        for when in [When::Start, When::Reopened, When::Jump, When::OtherFilm, When::Music] {
            let desk = desk();
            let mut s = session(&desk);
            let film = || {
                let mut film = Film::new(60 * S);
                film.info.video = when != When::Music;
                film
            };
            desk.change(|c| c.hangs_open = when != When::Reopened);
            s.load(1, 1, film(), 10 * S, FIRST, true);
            until(&mut s, settled(1));
            if when == When::Reopened {
                wait_for("sound", || {
                    s.step(now_us());
                    desk.card().heard.len() > 4_000
                });
                desk.change(|c| c.hangs_open = true);
                s.reopen_sound();
            }
            wait_for("the driver opens", || {
                s.step(now_us());
                desk.card().opening
            });
            let (opened, began) = (desk.card().opened, now_us());
            let (n, item, target) = match when {
                When::Jump => (2, 1, Some(30 * S)),
                When::OtherFilm => (2, 2, Some(20 * S)),
                _ => (0, 1, None),
            };
            match when {
                When::Jump => s.seek(2, 30 * S, began),
                When::OtherFilm => s.load(2, 2, film(), 20 * S, FIRST, true),
                _ => {}
            }
            s.step(began);
            s.step(began + 600_000);
            assert_eq!(events(&mut s), [], "{when:?}: neither done nor given up");
            s.step(began + 800_000);
            let all = events(&mut s);
            let [Event::Stalled { n: stalled, item: of, pos_us }] = all[..] else { panic!("{when:?}: {all:?}") };
            assert_eq!((stalled, of), (n, item), "{when:?}");
            assert!(target.map_or((10 * S..12 * S).contains(&pos_us), |t| t == pos_us), "{when:?}: {pos_us}");
            assert!(!s.playing());
            s.play(now_us());
            assert_eq!(events(&mut s), [Event::NeedsNewHost { item, pos_us, tracks: FIRST }], "{when:?}");
            assert_eq!(desk.card().opened, opened);

            desk.change(|c| c.hangs_open = false);
            wait_for("the driver back", || s.audio.view(now_us()).silent);
            s.step(began + 10 * S);
            assert_eq!((events(&mut s), s.playing()), (vec![], false), "{when:?}: it doesn't start by itself");
            desk.change(|c| c.heard.clear());
            s.play(now_us());
            until(&mut s, settled(n));
            wait_for("sound", || {
                s.step(now_us());
                desk.card().heard.len() > 4_000
            });
            assert!(heard_ms(&desk, 0).iter().all(|ms| *ms >= pos_us / 1000 - 10), "{when:?}: only sound from there on");
            let card = desk.card();
            assert!(card.opened - card.closed == 1, "{when:?}: one stream");
        }
    }

    /// What is on a screen that doesn't take everything at once.
    #[derive(Default)]
    struct Shown {
        picture: Option<i64>,
        sub: String,
        /// So many orders are not carried out now.
        refuses: u32,
        /// Texts come onto the screen, but the answer is lost.
        silent: bool,
    }

    impl Shown {
        fn refuses(&mut self) -> bool {
            let no = self.refuses > 0;
            self.refuses = self.refuses.saturating_sub(1);
            no
        }
    }

    struct Slow<'a> {
        on: &'a std::cell::RefCell<Shown>,
        first_sub: Option<Box<dyn FnOnce(&mut Shown) + 'a>>,
    }

    impl Screen<Film> for Slow<'_> {
        fn next(&mut self) -> (i64, i64) {
            (now_us() + 5_000, 16_667)
        }

        fn show(&mut self, _: &Film, picture: &Picture) -> bool {
            let mut on = self.on.borrow_mut();
            let no = on.refuses();
            if !no {
                on.picture = Some(picture.pts_us);
            }
            !no
        }

        fn clear(&mut self) -> bool {
            let mut on = self.on.borrow_mut();
            let no = on.refuses();
            if !no {
                on.picture = None;
            }
            !no
        }

        fn texts(&mut self, texts: &Texts) -> Drawn {
            let mut on = self.on.borrow_mut();
            if on.refuses() {
                return Drawn::Later;
            }
            on.sub.clone_from(&texts.sub);
            let answer = if on.silent { Drawn::Later } else { Drawn::Yes };
            if !texts.sub.is_empty() {
                if let Some(then) = self.first_sub.take() {
                    then(&mut on);
                }
            }
            answer
        }
    }

    #[test]
    fn t74_an_order_is_done_only_when_nothing_of_the_time_before_is_on_the_screen() {
        for silent in [false, true] {
            let desk = desk();
            let (tx, rx) = std::sync::mpsc::channel();
            let on = std::cell::RefCell::new(Shown { silent, ..Shown::default() });
            let tracks = Tracks { audio: Some(0), text: Some(0) };
            tx.send(Command::Load { n: 1, item: 1, decoder: Film::new(60 * S), at_us: 5 * S, tracks, play: true }).unwrap();
            let jump = tx.clone();
            // As soon as its subtitle is there: a jump to a place without one, and a screen that is busy.
            let first_sub = Box::new(move |on: &mut Shown| {
                (on.refuses, on.silent) = (3, false);
                jump.send(Command::Seek { n: 2, to_us: 30 * S + 700_000 }).unwrap();
            });
            let mut screen = Slow { on: &on, first_sub: Some(first_sub) };
            let mut done = Vec::new();
            run(session(&desk), &rx, &mut screen, &mut |event: Event| {
                let Event::Settled { n, .. } = event else { return };
                let mut on = on.borrow_mut();
                if n > 1 {
                    done.push((n, on.picture, on.sub.clone(), on.refuses));
                }
                if n == 2 {
                    on.refuses = 3;
                    // Music has no picture of its own.
                    let mut song = Film::new(60 * S);
                    song.info.video = false;
                    tx.send(Command::Load { n: 3, item: 2, decoder: song, at_us: 0, tracks: FIRST, play: true }).unwrap();
                } else if n == 3 {
                    tx.send(Command::Quit).unwrap();
                }
            });
            let want = [(2, Some(30 * S + 680_000), String::new(), 0), (3, None, String::new(), 0)];
            assert_eq!(done, want, "answers lost: {silent}");
        }
    }

    /// 2 KiB each, with everything JSON has to write in another way.
    /// The old subtitle or the old picture stays on the screen, and its answers are lost for good.
    #[test]
    fn t74_a_screen_that_never_confirms_ends_the_film_once_silent_and_without_done() {
        for music in [false, true] {
            let desk = desk();
            let (tx, rx) = std::sync::mpsc::channel();
            let on = std::cell::RefCell::new(Shown::default());
            let tracks = Tracks { audio: Some(0), text: Some(0) };
            tx.send(Command::Load { n: 1, item: 1, decoder: Film::new(60 * S), at_us: 5 * S, tracks, play: true }).unwrap();
            let order = tx.clone();
            let first_sub = Box::new(move |on: &mut Shown| {
                on.refuses = u32::MAX;
                order.send(if music {
                    let mut song = Film::new(60 * S);
                    song.info.video = false;
                    Command::Load { n: 2, item: 2, decoder: song, at_us: 0, tracks: FIRST, play: true }
                } else {
                    Command::Seek { n: 2, to_us: 30 * S + 700_000 }
                }).unwrap();
                std::thread::spawn(move || {
                    // Whoever moves the bar meanwhile gives the screen no more time.
                    for i in 0..70 {
                        let _ = order.send(Command::Bar(Some(Bar { note: i.to_string(), ..Bar::default() })));
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    let _ = order.send(Command::Quit);
                });
            });
            let mut s = session(&desk);
            assert_eq!(s.screen_lost_us, 5 * S);
            s.screen_lost_us = 600_000;
            let mut screen = Slow { on: &on, first_sub: Some(first_sub) };
            let (mut all, mut heard, began) = (Vec::new(), 0, now_us());
            run(s, &rx, &mut screen, &mut |event: Event| {
                if matches!(event, Event::ScreenLost { .. }) {
                    // From now on it would say yes again.
                    on.borrow_mut().refuses = 0;
                    heard = desk.card().heard.len();
                    all.push((event, now_us() - began));
                } else if !matches!(event, Event::Settled { n: 1, .. }) {
                    all.push((event, now_us() - began));
                }
            });
            let item = if music { 2 } else { 1 };
            let [(Event::ScreenLost { item: lost }, after)] = all[..] else { panic!("music {music}: {all:?}") };
            assert!(lost == item && (600_000..1_300_000).contains(&after), "music {music}: {lost} after {after}");
            // What the driver had already taken still sounds; no more comes.
            assert!(desk.card().heard.len() - heard < 48_000 / 4, "music {music}: {} more", desk.card().heard.len() - heard);
        }
    }

    /// A screen that can't be reached from the start: nothing is heard, the film isn't called begun, and it ends. Music has no picture
    /// to wait for.
    #[test]
    fn a_film_begins_only_when_its_first_picture_is_seen() {
        for music in [false, true] {
            let desk = desk();
            let (tx, rx) = std::sync::mpsc::channel();
            let on = std::cell::RefCell::new(Shown { refuses: u32::MAX, ..Shown::default() });
            let mut film = Film::new(60 * S);
            film.info.video = !music;
            tx.send(Command::Load { n: 1, item: 1, decoder: film, at_us: 0, tracks: FIRST, play: true }).unwrap();
            let mut s = session(&desk);
            s.screen_lost_us = 600_000;
            let mut all = Vec::new();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(1_500));
                tx.send(Command::Quit)
            });
            run(s, &rx, &mut Slow { on: &on, first_sub: None }, &mut |event: Event| all.push(event));
            if music {
                assert!(matches!(all[..], [Event::Settled { n: 1, .. }]), "{all:?}");
                assert!(!desk.card().heard.is_empty());
            } else {
                assert_eq!(all, [Event::ScreenLost { item: 1 }]);
                assert!(desk.card().heard.is_empty(), "sound without a picture");
            }
        }
    }

    fn long_title(i: u32) -> Option<String> {
        let mut title = format!("{i}: \"Où\\est\"\n\t字幕 🎬\u{7f}\u{1}");
        while title.len() < 2_000 {
            title.push_str(["\"", "\\", "/", "é", "字", "🎬"][title.chars().count() % 6]);
        }
        Some(title)
    }

    /// The answer to a request, as it goes over the control channel.
    fn ask_chapters(s: &mut Session<Film>, n: u64, item: u64, from: u32) -> (ChapterPage, String) {
        s.chapters(n, item, from);
        let all = until(s, |e| matches!(e, Event::Chapters(_)));
        let page = all.into_iter().find_map(|e| if let Event::Chapters(page) = e { Some(page) } else { None }).unwrap();
        let mut message = serde_json::to_value(&page).unwrap();
        (message["v"], message["sid"]) = (1.into(), u64::MAX.into());
        (page, message.to_string())
    }

    #[test]
    fn t73_all_of_512_long_chapters_arrive_in_messages_of_at_most_16_kib() {
        let desk = desk();
        let mut s = session(&desk);
        let mut film = Film::new(60 * S);
        (film.info.chapters, film.title) = (600, long_title);
        s.load(1, 7, film, 0, FIRST, true);
        until(&mut s, settled(1));
        let (mut got, mut from, mut pages) = (Vec::new(), 0, 0);
        loop {
            let (page, message) = ask_chapters(&mut s, 10 + pages, 7, from);
            assert_eq!((page.n, page.item, page.from), (10 + pages, 7, from));
            assert!(!page.list.is_empty() && message.len() <= 16 * 1024, "{} bytes", message.len());
            assert!(serde_json::to_string(&page.list).unwrap().len() <= MAX_CHAPTER_LIST);
            got.extend(page.list);
            pages += 1;
            match page.next {
                Some(next) => from = next,
                None => break,
            }
        }
        assert!(pages > 3 && got.len() == 512, "{pages} pages, {} chapters", got.len());
        for (i, c) in got.iter().enumerate() {
            assert_eq!((c.i, c.at_us), (i as u32, i as i64 * S / 10));
            assert!(c.title.starts_with(&format!("{i}: \"Où\\est\" 字幕 🎬")) && c.title.chars().count() == MAX_TITLE, "{}", c.title);
        }
        // What is said all the time has the number of chapters and the one it is in, and nothing more.
        s.seek(2, 20 * S + 50_000, now_us());
        s.pause(now_us());
        until(&mut s, settled(2));
        assert_eq!(s.chapter(now_us()), (512, Some(200)));
        assert_eq!(ask_chapters(&mut s, 99, 7, 5_000).0, ChapterPage { n: 99, item: 7, from: 5_000, list: vec![], next: None });
    }

    #[test]
    fn t73_another_film_in_between_gives_nothing_of_the_old_one_and_a_broken_chapter_ends_no_film() {
        let desk = desk();
        let mut s = session(&desk);
        let mut film = Film::new(60 * S);
        (film.info.chapters, film.title) = (512, long_title);
        s.load(1, 1, film, 0, FIRST, true);
        until(&mut s, settled(1));
        let (first, _) = ask_chapters(&mut s, 2, 1, 0);
        assert!(first.next.is_some());
        s.chapters(3, 1, 0);
        let mut next = Film::new(60 * S);
        // The second of its three can't be read.
        (next.info.chapters, next.title) = (3, |i| (i != 1).then(|| format!("Part {i}")));
        s.load(4, 2, next, 0, FIRST, true);
        let all = until(&mut s, settled(4));
        let old: Vec<_> = all.iter().filter_map(|e| if let Event::Chapters(page) = e { Some(page) } else { None }).collect();
        assert_eq!(old, [&ChapterPage { n: 3, item: 1, from: 0, list: vec![], next: None }], "one answer, for the film asked about");
        let (page, _) = ask_chapters(&mut s, 5, 2, 0);
        let chapter = |i: u32| Chapter { i, at_us: i64::from(i) * S / 10, title: format!("Part {i}") };
        assert_eq!((page.list, page.next), (vec![chapter(0), chapter(2)], None));
        assert!(s.playing() && s.info().is_some());
    }
}
