//! The page of Android's Pocket Media player, without Android: what a key or a finger means there, what comes next, and the
//! page as pixels with the places a finger finds on it. `media.rs` brings the title, the state and the screen. Tested on the
//! host (`src/android_pocket_media_tests.rs`).

use pocket_ui::gfx::Canvas;
use pocket_ui::pad::Button;
use pocket_ui::palette::pal;
use pocket_ui::pocket_media::desk::{self, Act, Command, Desk, Finger, Look, Phase, State, Track};
use pocket_ui::pocket_media::identity::{Kind, Media};
use pocket_ui::pocket_media::playlist::{self, Between, NextEpisode, Playlist, Repeat};
use pocket_ui::pocket_media::progress::Series;
use pocket_ui::pocket_media::srt::Srt;
use pocket_ui::scaled_layout::ScaledFrame;
use pocket_ui::text::{Face, Text};
use pocket_ui::touch::Area;
use pocket_ui::{kit, retro, type_scale};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A title on its way to the player: what the page and the journal there need to know of it.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct About {
    pub(super) media: Media,
    /// For the name of its small picture.
    pub(super) offset: u64,
    pub(super) name: String,
    pub(super) count: usize,
    pub(super) index: usize,
    /// The series it belongs to, whose look, sound and subtitles are kept.
    pub(super) series: Option<String>,
    pub(super) audio: String,
    pub(super) sub: String,
    pub(super) look: String,
    /// What plays goes on by itself after sleep, as set.
    pub(super) resume: bool,
}

/// A line for each track: `a` for sound or `t` for text, its number and its language.
pub(super) fn tracks(lines: &str) -> (Vec<Track>, Vec<Track>) {
    let (mut audio, mut subs) = (vec![], vec![]);
    for line in lines.lines() {
        let mut parts = line.split('\t');
        let (Some(what), Some(Ok(id))) = (parts.next(), parts.next().map(str::parse::<i64>)) else { continue };
        let track = Track { id, lang: parts.next().unwrap_or_default().to_string(), name: String::new() };
        if what == "a" { audio.push(track) } else { subs.push(track) }
    }
    (audio, subs)
}

/// `MediaCore`'s names for what a key means.
pub(super) type Op = [i64; 2];
pub(super) const NOTHING: Op = [0, 0];
pub(super) const QUIT: Op = [8, 0];

pub(super) fn play() -> Op { [1, 0] }
pub(super) fn stop() -> Op { [2, 0] }
pub(super) fn seek_to(ms: u64) -> Op { [3, ms as i64] }
pub(super) fn seek_by(ms: i64) -> Op { [4, ms] }
pub(super) fn audio(track: i64) -> Op { [5, track] }
pub(super) fn text(track: Option<i64>) -> Op { [6, track.unwrap_or(-1)] }
pub(super) fn go(index: usize) -> Op { [7, index as i64] }

/// `MediaCore.BESIDE`
pub(super) const BESIDE: i64 = 1000;
/// The name a series without subtitles is kept under, as the library writes it.
pub(super) const NO_SUBTITLES: &str = "off";
/// Subtitles go by half a second, up to ten either way.
pub(super) const TIMING_MS: i32 = 500;
pub(super) const TIMING_MOST_MS: i32 = 10_000;
/// The bar is thin and a finger isn't.
pub(super) const BAR_ROOM: i32 = 40;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Knob { Sound, Subtitles, Timing, Shuffle, Repeat }

/// What the screen says. Two that are equal are the same picture.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub(super) struct View {
    pub(super) music: bool,
    pub(super) dark: bool,
    /// The page is there, and whether it covers the film.
    pub(super) shown: bool,
    pub(super) full: bool,
    pub(super) name: String,
    pub(super) said: String,
    pub(super) alert: bool,
    pub(super) at: String,
    pub(super) dur: String,
    /// Of a thousand; None: nobody knows how long it is.
    pub(super) share: Option<u32>,
    pub(super) hints: Vec<(&'static str, &'static str)>,
    /// The chosen row, and each with its value and whether that is a word of ours.
    pub(super) menu: Option<(usize, Vec<(&'static str, String, bool)>)>,
    pub(super) words: String,
    pub(super) look: &'static str,
}

pub(super) struct Model {
    pub(super) about: Option<About>,
    pub(super) desk: Desk,
    pub(super) list: Option<Playlist>,
    pub(super) next: NextEpisode,
    pub(super) between: Option<Between>,
    pub(super) shuffled: bool,
    /// A film's look, and the languages of the last choice.
    pub(super) audio_lang: String,
    pub(super) sub_lang: String,
    pub(super) state: State,
    /// The subtitles beside the film, and those the player reads from inside it.
    pub(super) srt: Option<Srt>,
    pub(super) subs_ms: i32,
    pub(super) inside: String,
    pub(super) menu: Option<usize>,
    pub(super) asked: Option<(bool, u64)>,
    pub(super) note: i32,
    /// Nothing can be saved: said until it can.
    pub(super) unsaved: bool,
    pub(super) dark: bool,
    /// The first tracks of a title choose, later ones keep; `asked_subs`: a person chose the subtitles.
    pub(super) chosen: bool,
    pub(super) asked_subs: bool,
    /// Where the page last painted what a finger can touch, in the screen's pixels.
    pub(super) bar: Area,
    pub(super) hits: Vec<(Area, Button)>,
    pub(super) tap: Option<Button>,
    /// Titles by their number, as far as a place of theirs can still be saved.
    pub(super) titles: BTreeMap<u64, About>,
    pub(super) painted: Option<View>,
    /// A title came: the picture of the one before is not its own.
    pub(super) fresh: bool,
}

pub(super) fn no_state() -> State {
    State { item: 0, phase: Phase::Opening, pos_us: 0, at_mono_ns: 0, dur_us: None, audio: vec![], subs: vec![], audio_now: None, sub_now: None }
}

impl Model {
    pub(super) fn new() -> Model {
        Model {
            about: None, desk: Desk::new(Look::Whole, desk::now_ms()), list: None, next: NextEpisode::default(), between: None, shuffled: false, audio_lang: String::new(),
            sub_lang: String::new(), state: no_state(), srt: None, subs_ms: 0, inside: String::new(), menu: None, asked: None, note: 0, unsaved: false, dark: false, chosen: false, asked_subs: false,
            bar: Area::new(0, 0, 0, 0), hits: vec![], tap: None, titles: BTreeMap::new(), painted: None, fresh: true,
        }
    }

    pub(super) fn kind(&self) -> Kind {
        self.about.as_ref().map_or(Kind::Video, |a| a.media.kind)
    }

    pub(super) fn take(&mut self, item: u64, about: About) {
        if self.list.is_none() {
            self.list = Playlist::new(about.count, about.index);
            (self.audio_lang, self.sub_lang) = (about.audio.clone(), about.sub.clone());
            self.desk = Desk::new(Look::from_id(&about.look), desk::now_ms());
        }
        self.desk.wake(desk::now_ms());
        (self.srt, self.subs_ms, self.inside, self.menu, self.asked, self.between) = (None, 0, String::new(), None, None, None);
        (self.state, self.chosen, self.asked_subs, self.fresh) = (State { item, ..no_state() }, false, false, true);
        self.titles.insert(item, about.clone());
        while self.titles.len() > 2 {
            self.titles.pop_first();
        }
        self.about = Some(about);
    }

    /// The subtitles beside the film were read, sooner or later than its tracks. They count for the title they came with.
    pub(super) fn beside(&mut self, item: u64, srt: Srt) {
        if self.state.item != item {
            return;
        }
        self.srt = Some(srt);
        if self.chosen {
            self.state.subs.insert(0, Track { id: BESIDE, ..Track::default() });
            if self.state.sub_now.is_none() && !self.asked_subs && self.sub_lang != NO_SUBTITLES {
                self.state.sub_now = Some(BESIDE);
            }
        }
    }

    pub(super) fn tracks(&mut self, lines: &str, now: i64) -> Op {
        let (heard, mut read) = tracks(lines);
        if self.srt.is_some() {
            read.insert(0, Track { id: BESIDE, ..Track::default() });
        }
        (self.state.audio, self.state.subs) = (heard, read);
        self.state.audio_now = (now >= 0).then_some(now);
        if self.chosen {
            return text(self.state.sub_now);
        }
        self.chosen = true;
        let spoken = |of: &[Track], lang: &str| of.iter().find(|t| !lang.is_empty() && t.lang == lang).map(|t| t.id);
        self.state.sub_now = match self.sub_lang.as_str() {
            NO_SUBTITLES => None,
            lang => spoken(&self.state.subs, lang).or(self.srt.as_ref().map(|_| BESIDE)),
        };
        let already = self.state.audio.iter().any(|t| Some(t.id) == self.state.audio_now && t.lang == self.audio_lang);
        match spoken(&self.state.audio, &self.audio_lang).filter(|_| !already) {
            Some(id) => audio(id),
            None => text(self.state.sub_now),
        }
    }

    pub(super) fn lang(of: &[Track], id: Option<i64>) -> String {
        of.iter().find(|t| Some(t.id) == id).map_or_else(String::new, |t| t.lang.clone())
    }

    /// How the series is kept: only when a person changed something.
    pub(super) fn series(&self) -> Option<Series> {
        let about = self.about.as_ref()?;
        Some(Series {
            kind: about.media.kind, root: about.media.root.clone(), rel: about.series.clone()?, look: self.desk.look().id().into(), audio: self.audio_lang.clone(), sub: self.sub_lang.clone(),
        })
    }

    pub(super) fn knobs(&self) -> Vec<Knob> {
        if self.kind() == Kind::Music {
            return vec![Knob::Shuffle, Knob::Repeat];
        }
        let s = &self.state;
        let rows = [(s.audio.len() > 1, Knob::Sound), (!s.subs.is_empty(), Knob::Subtitles), (s.sub_now == Some(BESIDE), Knob::Timing)];
        rows.into_iter().filter(|r| r.0).map(|r| r.1).collect()
    }

    /// Whether the page is on the screen, for the eye and for a finger: an open menu keeps it there.
    fn shown(&self, ms: u64) -> bool {
        !self.dark && (self.desk.shown(self.kind(), &self.state, ms) || self.menu.is_some())
    }

    /// What a key means, and whether the series is to be kept anew.
    pub(super) fn key(&mut self, b: Button, held: bool) -> (Op, bool) {
        self.key_at(b, held, desk::now_ms())
    }

    fn key_at(&mut self, b: Button, held: bool, ms: u64) -> (Op, bool) {
        let ns = desk::now_ns();
        self.next.touched();
        if self.dark {
            self.dark = false;
            self.desk.wake(ms);
            return (NOTHING, false);
        }
        self.asked = self.asked.filter(|_| held);
        if self.menu.is_some() {
            self.desk.wake(ms);
            return self.knob(b);
        }
        if self.between.is_some() && b == Button::East && !held {
            return (self.step(true).unwrap_or(QUIT), false);
        }
        let (kind, state) = (self.kind(), self.state.clone());
        let Some(act) = self.desk.key(b, held, kind, &state, ms, ns) else { return (NOTHING, false) };
        self.act(act)
    }

    pub(super) fn act(&mut self, act: Act) -> (Op, bool) {
        let op = match act {
            Act::Send(Command::Play) => play(),
            Act::Send(Command::Pause) => stop(),
            Act::Send(Command::SeekTo(us)) => seek_to(us / 1000),
            Act::Send(Command::SeekBy(us)) => seek_by(us / 1000),
            Act::Send(Command::Look(_)) => return (NOTHING, true),
            Act::Send(Command::Dark(on)) => {
                self.dark = on;
                NOTHING
            }
            Act::Send(_) => NOTHING,
            Act::Step(forward) => self.step(forward).unwrap_or(if forward { NOTHING } else { seek_to(0) }),
            Act::AskStep(forward) => {
                let there = self.list.as_ref().is_some_and(|l| if forward { l.next() } else { l.previous() }.is_some());
                self.asked = there.then(|| (forward, desk::now_ms() + desk::CONFIRM_MS));
                NOTHING
            }
            Act::Menu => {
                self.menu = Some(0);
                NOTHING
            }
            // The list of titles is the library's, right behind this page.
            Act::Titles | Act::Back => QUIT,
        };
        (op, false)
    }

    /// Another title of the list. None at its end.
    pub(super) fn step(&mut self, forward: bool) -> Option<Op> {
        let list = self.list.as_mut()?;
        if !list.step(forward) {
            return None;
        }
        self.between = None;
        Some(go(list.now()))
    }

    /// Up and down choose a row of the menu, left and right change it.
    pub(super) fn knob(&mut self, b: Button) -> (Op, bool) {
        let rows = self.knobs();
        let row = self.menu.unwrap_or(0).min(rows.len().saturating_sub(1));
        match b {
            Button::Up => self.menu = Some(row.saturating_sub(1)),
            Button::Down => self.menu = Some((row + 1).min(rows.len().saturating_sub(1))),
            Button::South | Button::North => self.menu = None,
            Button::Left | Button::Right | Button::East => {
                if let Some(knob) = rows.get(row) {
                    return self.turn(*knob, b != Button::Left);
                }
            }
            _ => {}
        }
        (NOTHING, false)
    }

    pub(super) fn turn(&mut self, knob: Knob, forward: bool) -> (Op, bool) {
        let around = |ids: Vec<Option<i64>>, now: Option<i64>| {
            let (n, at) = (ids.len().max(1), ids.iter().position(|i| *i == now).unwrap_or(0));
            ids.get(if forward { (at + 1) % n } else { (at + n - 1) % n }).copied().flatten()
        };
        let ids = |of: &[Track]| of.iter().map(|t| Some(t.id)).collect::<Vec<_>>();
        match knob {
            Knob::Sound => {
                let Some(to) = around(ids(&self.state.audio), self.state.audio_now) else { return (NOTHING, false) };
                self.audio_lang = Self::lang(&self.state.audio, Some(to));
                (audio(to), true)
            }
            Knob::Subtitles => {
                let to = around([vec![None], ids(&self.state.subs)].concat(), self.state.sub_now);
                self.state.sub_now = to;
                self.asked_subs = true;
                self.sub_lang = if to.is_none() { NO_SUBTITLES.into() } else { Self::lang(&self.state.subs, to) };
                (text(to), true)
            }
            Knob::Timing => {
                self.subs_ms = (self.subs_ms + if forward { TIMING_MS } else { -TIMING_MS }).clamp(-TIMING_MOST_MS, TIMING_MOST_MS);
                (NOTHING, false)
            }
            Knob::Shuffle => {
                self.shuffled = !self.shuffled;
                if let Some(list) = self.list.as_mut() {
                    list.shuffle(self.shuffled, desk::now_ns());
                }
                (NOTHING, false)
            }
            Knob::Repeat => {
                if let Some(list) = self.list.as_mut() {
                    let all = [Repeat::Off, Repeat::All, Repeat::One];
                    let at = all.iter().position(|r| *r == list.repeat).unwrap_or(0);
                    list.repeat = all[if forward { (at + 1) % 3 } else { (at + 2) % 3 }];
                }
                (NOTHING, false)
            }
        }
    }

    pub(super) fn touch(&mut self, action: i32, finger: i32, x: f32, y: f32) -> (Op, bool) {
        self.touch_at(action, finger, x, y, desk::now_ms())
    }

    pub(super) fn touch_at(&mut self, action: i32, finger: i32, x: f32, y: f32, ms: u64) -> (Op, bool) {
        let state = self.state.clone();
        self.next.touched();
        if self.dark {
            self.dark = action != 0;
            self.desk.wake(ms);
            return (NOTHING, false);
        }
        let shown = self.shown(ms);
        let bar = Area::new(self.bar.x, self.bar.y - BAR_ROOM, self.bar.w, self.bar.h + 2 * BAR_ROOM);
        let phase = [Finger::Down, Finger::Move, Finger::Up, Finger::Cancel][action.clamp(0, 3) as usize];
        let hit = self.hits.iter().find(|(a, _)| a.contains(x, y)).map(|(_, b)| *b);
        if phase == Finger::Down && !self.desk.dragged() {
            self.tap = hit.filter(|_| shown);
            if !shown || hit.is_some() || self.menu.is_some() || !bar.contains(x, y) {
                self.desk.wake(ms);
                return (NOTHING, false);
            }
        }
        if !self.desk.dragged() && phase != Finger::Down {
            self.desk.wake(ms);
            let tap = self.tap;
            if phase != Finger::Move {
                self.tap = None;
            }
            return match tap.filter(|t| phase == Finger::Up && hit == Some(*t)) {
                Some(b) => self.key_at(b, false, ms),
                None => (NOTHING, false),
            };
        }
        // The bar only moves with the screen's size, which its width tells.
        match self.desk.finger(finger as u64, phase, x, y, bar, bar.w as u64, &state, ms) {
            Some(act) => self.act(act),
            None => (NOTHING, false),
        }
    }

    /// The title is over: what now?
    pub(super) fn ended(&mut self) -> Op {
        let kind = self.kind();
        let Some(list) = self.list.as_mut() else { return QUIT };
        if kind == Kind::Music {
            return list.ended().map_or(QUIT, go);
        }
        if list.next().is_none() {
            return QUIT;
        }
        self.next.ended();
        self.between = Some(Between::Counting(playlist::COUNTDOWN_MS));
        NOTHING
    }

    pub(super) fn tick(&mut self, ms: u64) -> Op {
        if self.between.is_none() {
            return NOTHING;
        }
        match self.next.tick(ms) {
            Between::Start => self.step(true).unwrap_or(QUIT),
            other => {
                self.between = Some(other);
                NOTHING
            }
        }
    }

    /// What is spoken now, in the words of whichever subtitles are chosen.
    pub(super) fn words(&self, now_ns: u64) -> String {
        match (self.state.sub_now, &self.srt) {
            (Some(BESIDE), Some(srt)) if self.state.phase != Phase::Opening => {
                // Later subtitles are the ones from earlier in the file.
                let ms = (self.state.pos_at(now_ns) / 1000) as i64 - i64::from(self.subs_ms);
                let lines: Vec<&str> = u64::try_from(ms).map(|ms| srt.at(ms).map(|c| c.text.as_str()).collect()).unwrap_or_default();
                lines.join("\n")
            }
            (Some(id), _) if id != BESIDE => self.inside.clone(),
            _ => String::new(),
        }
    }

    pub(super) fn view(&self, now_ms: u64, now_ns: u64, picture: bool) -> View {
        let Some(about) = &self.about else { return View { shown: true, full: true, said: "Opening…".into(), hints: vec![("B", "Back")], ..View::default() } };
        let (kind, s) = (about.media.kind, &self.state);
        let music = kind == Kind::Music;
        let words = if self.dark { String::new() } else { self.words(now_ns) };
        let shown = self.shown(now_ms);
        let look = self.desk.look().id();
        if !shown {
            return View { music, dark: self.dark, words, look, ..View::default() };
        }
        let at = self.desk.bar_us(s, now_ns);
        let note = match self.note {
            1 => Some("This takes longer than usual…"),
            2 => Some("This one can't jump to another place."),
            3 => Some("The sound is gone. Press A to try again."),
            4 => Some("The picture can't be shown."),
            _ => None,
        };
        let said = match (self.between, self.asked.filter(|(_, until)| now_ms < *until)) {
            (Some(Between::Ask), _) => "Still watching?".to_string(),
            (Some(Between::Counting(ms)), _) => format!("Next episode in {} s", ms.div_ceil(1000)),
            (_, Some((true, _))) => "Press R1 again for the next episode.".into(),
            (_, Some((false, _))) => "Press L1 again for the episode before.".into(),
            _ if note.is_some() => note.unwrap_or_default().into(),
            _ if self.unsaved => "Your place isn't saved this time.".into(),
            _ => match s.phase {
                Phase::Opening | Phase::Buffering => "Opening…",
                Phase::Playing => "Playing",
                Phase::Paused => "Paused",
                Phase::Ended => "The end",
                Phase::Failed => "This file can't be read.",
            }
            .into(),
        };
        let play = if s.phase == Phase::Playing { "Pause" } else { "Play" };
        let hints = match (self.menu.is_some(), self.between, music) {
            (true, ..) => vec![("< >", "Change"), ("B", "Back")],
            (_, Some(_), _) => vec![("A", "Next episode"), ("B", "Back")],
            (_, _, false) if about.count > 1 => vec![("A", play), ("B", "Back"), ("L1/R1", "Episode"), ("Y", "Picture"), ("X", "More")],
            (_, _, false) => vec![("A", play), ("B", "Back"), ("Y", "Picture"), ("X", "More")],
            (_, _, true) => vec![("A", play), ("B", "Back"), ("L1/R1", "Track"), ("SELECT", "Screen off"), ("X", "More")],
        };
        View {
            music, dark: false, shown, full: music || self.menu.is_some() || !picture, name: about.name.clone(), said, alert: s.phase == Phase::Failed, at: desk::clock(at),
            dur: s.dur_us.map_or_else(String::new, desk::clock), share: s.dur_us.filter(|d| *d > 0).map(|d| (at.min(d) * 1000 / d) as u32), hints,
            menu: self.menu.map(|row| (row, self.rows())), words, look,
        }
    }

    pub(super) fn rows(&self) -> Vec<(&'static str, String, bool)> {
        let named = |of: &[Track], id: Option<i64>| {
            of.iter().position(|t| Some(t.id) == id).map(|i| if of[i].lang.is_empty() { (i + 1).to_string() } else { of[i].lang.to_uppercase() })
        };
        let s = &self.state;
        let row = |knob| match knob {
            Knob::Sound => ("Sound", named(&s.audio, s.audio_now).unwrap_or_default(), false),
            Knob::Subtitles => ("Subtitles", named(&s.subs, s.sub_now).unwrap_or_else(|| "Off".into()), s.sub_now.is_none()),
            Knob::Timing => ("Subtitle timing", format!("{:+.1} s", self.subs_ms as f32 / 1000.0), false),
            Knob::Shuffle => ("Shuffle", if self.shuffled { "On" } else { "Off" }.into(), true),
            Knob::Repeat => {
                let value = match self.list.as_ref().map(|l| l.repeat) {
                    Some(Repeat::All) => "All",
                    Some(Repeat::One) => "This song",
                    _ => "Off",
                };
                ("Repeat", value.into(), true)
            }
        };
        self.knobs().into_iter().map(row).collect()
    }
}

// ---- painting ----

/// Where things stand on a painted page, in the screen's pixels.
pub(super) struct Painted {
    pub(super) hits: Vec<(Area, Button)>,
    pub(super) bar: Area,
    /// The rows of the page above and below the film.
    pub(super) bands: (i32, i32),
}

/// The whole page in the screen's own pixels.
pub(super) fn painted(scaler: &mut ScaledFrame, pixels: &mut [u32], text: &mut Text, now: &View, view: (u32, u32)) -> Painted {
    let (mut hits, mut bar, mut bands, mut size) = (vec![], Area::new(0, 0, 0, 0), (0, 0), (1, 1));
    scaler.render(pixels, view, &mut |c| {
        size = (c.w.max(1), c.h.max(1));
        (hits, bar, bands) = paint_page(c, text, now);
    });
    let by = |v: i32, to: u32, of: i32| (i64::from(v) * i64::from(to) / i64::from(of)) as i32;
    let on = |a: Area| Area::new(by(a.x, view.0, size.0), by(a.y, view.1, size.1), by(a.w, view.0, size.0), by(a.h, view.1, size.1));
    Painted { hits: hits.into_iter().map(|(a, b)| (on(a), b)).collect(), bar: on(bar), bands: (by(bands.0, view.1, size.1), by(bands.1, view.1, size.1)) }
}

/// The page: what can be tapped, the bar, and where the film may be seen between the two bands.
fn paint_page(c: &mut Canvas, text: &mut Text, now: &View) -> (Vec<(Area, Button)>, Area, (i32, i32)) {
    c.clear(pal().void);
    let (left, right) = (kit::PAD + kit::BTN_PAD, c.w - kit::PAD - kit::BTN_PAD);
    let name = text.fit_name(Face::Title, 50, &now.name, right - left);
    text.draw_name(c, Face::Title, 50, left, kit::header_title(c.h), pal().chalk, &name);
    let y = kit::hint_bar_top(c.h) - 60 - type_scale::line(36, 10);
    let bar = Area::new(left, y, right - left, 16);
    retro::pill(c, bar.x, bar.y, bar.w, bar.h, 8, pal().keycap);
    if let Some(share) = now.share {
        let w = (i64::from(bar.w) * i64::from(share) / 1000) as i32;
        retro::pill(c, bar.x, bar.y, w.clamp(16, bar.w), bar.h, 8, pal().label);
    }
    let times = y + 16 + type_scale::line(36, 10);
    text.draw_right(c, Face::Body, 36, right, times, pal().dust, &now.dur);
    text.draw(c, Face::Body, 36, left, times, pal().chalk, &now.at);
    let said = text.fit(Face::Title, 37, &now.said, right - left);
    text.draw(c, Face::Title, 37, left, y - 30, if now.alert { pal().alert } else { pal().dust }, &said);
    let (top, bottom) = (kit::header_bottom(c.h) + 12, y - 30 - type_scale::line(37, 16));
    match &now.menu {
        Some((row, rows)) => paint_menu(c, text, rows, *row, (left, right), (top, bottom)),
        None if now.music => {
            let r = (bottom - top).min(right - left) * 2 / 5;
            let (x, y) = (c.w / 2, (top + bottom) / 2);
            for (size, colour) in [(r, pal().keycap), (r * 2 / 5, pal().amber), (r / 8, pal().void)] {
                retro::disc(c, x, y, size.max(1), colour);
            }
        }
        None => {}
    }
    let _lead = kit::lead_ranks(desk::LEAD);
    let hits = kit::page_hints(c, text, &now.hints);
    (hits, bar, (kit::header_bottom(c.h), bottom))
}

fn paint_menu(c: &mut Canvas, text: &mut Text, rows: &[(&'static str, String, bool)], row: usize, (left, right): (i32, i32), (top, bottom): (i32, i32)) {
    if rows.is_empty() {
        let line = text.fit(Face::Body, 36, "Nothing to change in this one.", right - left);
        text.draw(c, Face::Body, 36, left, top + type_scale::line(36, 10), pal().dust, &line);
        return;
    }
    let (h, gap) = (kit::chrome(type_scale::row(66, 36), c.h), kit::chrome(8, c.h));
    let visible = ((bottom - top + gap) / (h + gap)).max(1) as usize;
    let sel = row.min(rows.len() - 1);
    let first = (sel + 1).saturating_sub(visible);
    for (i, (label, value, ours)) in rows.iter().enumerate().skip(first).take(visible) {
        let y = top + (i - first) as i32 * (h + gap);
        if i == sel {
            kit::selection(c, left, y, right - left, h);
        }
        let (ink, quiet) = if i == sel { (pal().ink, pal().label_dust) } else { (pal().text, pal().dust) };
        let (base, half, end) = (y + h / 2 + type_scale::mid(36), (right - left) / 2 - 2 * kit::BTN_PAD, right - kit::BTN_PAD);
        let label = text.fit(Face::Body, 36, label, half);
        text.draw(c, Face::Body, 36, left + kit::BTN_PAD, base, ink, &label);
        // A language's letters are the file's own word; ours are translated.
        let mut put = |text: &mut Text| {
            let value = text.fit(Face::Body, 36, value, half);
            text.draw_right(c, Face::Body, 36, end, base, quiet, &value);
        };
        if *ours { put(text) } else { text.literal(put) }
    }
}
