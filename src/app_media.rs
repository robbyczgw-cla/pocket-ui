//! Part of the pocket-ui binary: Pocket Media, the player's own films and music (`pocket_ui::pocket_media`).
//!
//! It opens from its tile on Home and from the starter screen of a card without games, never from Settings, and not at all
//! in Kids Mode (`media_open`, the one way in). Nothing is read before it opens: whether there is a tile comes from
//! settings.json, the folders and the saved places are read on a thread then. The page is [`Page`], which knows no files;
//! what it asks for ([`Out`]) the App does.
//!
//! What a platform brings is a [`Backend`]: the add-on on Linux, the system's own player on Android. Without one there is no
//! Pocket Media. [`MediaUi`] holds a visit together and knows no window: threads and the player answer with [`Event`]s.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use pocket_ui::gfx::Canvas;
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::pocket_media::backend::{self, Action, Backend, Chapter, Fault, Files, Mode, Notify, Paths, Playback, Ports, Queue, Scan, Signal, Span, Tag};
use pocket_ui::pocket_media::desk::{self, Act, Command, Desk, Finger, Load, Look, Phase, Player, State};
use pocket_ui::audio_route::RouteKind;
use pocket_ui::pocket_media::identity::{self, Key, Kind, Media, Resume};
use pocket_ui::pocket_media::library::{Library, Part, Shape, Title};
use pocket_ui::pocket_media::local::Local;
use pocket_ui::pocket_media::pictures::{self, Cache, Picture, Source, Want};
use pocket_ui::pocket_media::playlist::{Between, NextEpisode, Playlist, Repeat};
use pocket_ui::pocket_media::progress::{Copy as Kept, Item, Repair, Series, Store, Trouble, View};
use pocket_ui::settings::MediaSettings;
use pocket_ui::text::Face;
use pocket_ui::touch::{self, Area};
use pocket_ui::type_scale;

use super::{App, SettingsPage, UserEvent, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD, NU_SMALL};

pub(crate) const NAME: &str = "Pocket Media";
pub(crate) const LINE: &str = "Your own films and music";
/// Shows Pocket Media where the settings have it on, whatever its backend says of this device: for tests.
const TEST_SWITCH: &str = "POCKETUI_POCKET_MEDIA_TEST";

/// [`Series::sub`] and [`Load::sub`] when the player switched the subtitles off.
const NO_SUBTITLES: &str = "off";

const TILE: (i32, i32) = (128, 72);
/// The longest side of a kept square picture: a cover is painted no larger than this.
/// The cover on the desk stands this much of the screen's height tall, in eighths.
const COVER: i32 = 3;
const STRIPE: i32 = 10;
/// How far over and under the bar a finger still takes it.
const BAR_ROOM: i32 = 28;

/// Settings → System → Pocket Media.
pub(crate) const SETTINGS_LINE: &str = "Your own films and music, from folders you choose.";
const SETUP_ROWS: [&str; 3] = [NAME, "Videos folder", "Music folder"];
const SETUP_LINE: &str = "Pocket Media only reads these folders. It never changes or deletes a file.";
/// The X menu's setting for both platforms: whether what played goes on by itself after the lid or sleep.
const RESUME_ROW: &str = "Play on after waking up";

/// A film or a song is played in another sense than a game, and many languages have another word for it. The mark at the end, which
/// nobody sees, keeps this one apart from a game's "Play"; "Playing" and "Paused" have it as well.
const PLAY: &str = "Play\u{200b}";

/// What a fault means to the player.
fn fault_words(f: Fault) -> &'static str {
    match f {
        Fault::Unavailable => "Pocket Media can't play on this device yet.",
        Fault::NotInstalled => "Pocket Media isn't installed.",
        Fault::Blocked => "This version of Pocket Media can't be used any more. Please update it.",
        Fault::Repair => "Pocket Media needs a repair. Please install it again.",
        Fault::NoPicker => "This device can't choose folders, so Pocket Media can't be used.",
        Fault::Permission => "Pocket Media may not read this folder any more. Please choose it again.",
        Fault::Gone => "This file is gone.",
        Fault::BadRange | Fault::Unreadable => "This file can't be read.",
        Fault::TimedOut => "That took too long. Please try again.",
        Fault::Busy => "Something is still busy. Please try again in a moment.",
        Fault::Playback => "This file can't be played.",
        Fault::VideoCodec => "Pocket Media can't play AV1 video. Try an H.264 version.",
        Fault::NoHevc => "This Pocket Media add-on can't play H.265 (HEVC) video. Try an H.264 version.",
        Fault::TooLarge => "This video is too large for this device. Try a 720p version, or one in H.264 up to 1080p.",
        Fault::SoundCodec => "Pocket Media can't play DTS audio. Try a version with AAC, MP3 or AC3 sound.",
        Fault::Limit => "This video may be too large or use 10-bit colour. Try 8-bit H.264 video at 1080p or lower.",
        Fault::Unknown => "This file may be damaged or in an unknown format. Try another copy or format.",
        Fault::Display => "The picture stopped. Please try again.",
        Fault::Audio => "The sound stopped. Please try again.",
        Fault::Save => "Your place couldn't be saved.",
    }
}

/// What a media folder turned out to be.
#[derive(Debug, Default)]
pub(crate) enum Shelf {
    #[default]
    Reading,
    Here(Library),
    NoCard,
    /// It can't be read, or nothing can be played here at all.
    Fault(Fault),
    /// Two spellings of the folder side by side.
    Two(Vec<String>),
    /// None was chosen yet.
    Choose,
}

impl Shelf {
    fn of(kind: Kind, found: Result<Scan, Fault>) -> Shelf {
        match found {
            Ok(Scan::Found(listings)) => Shelf::Here(Library::of(kind, listings)),
            Ok(Scan::Two(names)) => Shelf::Two(names),
            Ok(Scan::NoCard) => Shelf::NoCard,
            Ok(Scan::ChooseFolder) => Shelf::Choose,
            Err(fault) => Shelf::Fault(fault),
        }
    }
}

#[derive(Debug)]
pub(crate) enum Event {
    /// The backend was entered, or why not.
    Entered(u64, Result<Ports, Fault>),
    Read(u64, Kind, Box<Shelf>),
    /// The system took back the right to read this folder.
    Revoked(u64, Kind),
    /// The saved places after the job of this number.
    Places(u64, Places),
    /// A file was opened to play, or why not; the second number is the opening it answers (`MediaUi::opens`).
    Opened(u64, u64, Result<Box<Opened>, Fault>),
    /// "Clear watch history" or a repair ended.
    HistoryChanged(u64, bool, Places),
    /// The small picture of a card or an episode; None: it keeps the painted one.
    Picture(u64, Spot, Option<Picture>),
    /// The player, or the backend's answer to a request.
    Backend(Signal),
}

/// A card, or a part of one.
type Spot = (Kind, usize, Option<usize>);

/// The small pictures on the page. Without a [`Source`] every card keeps its painted one and no file is looked at.
#[derive(Default)]
struct Pictures {
    source: Option<Arc<dyn Source>>,
    /// The latest last; no more than [`pictures::IN_MEMORY`].
    shown: Vec<(Spot, Option<pocket_ui::image::Image>)>,
    /// What the page wants now, and whether a thread is at it. A new list takes the place of the old one.
    wanted: Arc<Mutex<(Vec<(Spot, Want)>, bool)>>,
    stop: Arc<AtomicBool>,
    /// The cover as it stands on the desk, and what it was made of: it is painted four times a second.
    large: Option<(Spot, pocket_ui::image::Image)>,
}

impl Pictures {
    fn get(&mut self, spot: Spot) -> Option<&Option<pocket_ui::image::Image>> {
        // An album's own card stays with its songs, however many of them have covers: it stands in for the ones that have none.
        for at in [(spot.0, spot.1, None), spot] {
            if let Some(i) = self.shown.iter().position(|s| s.0 == at) {
                self.shown[i..].rotate_left(1);
            }
        }
        self.shown.last().filter(|s| s.0 == spot).map(|s| &s.1)
    }

    /// The cover for the song that plays: its own, else its album's. Only what the list has shown already, since nothing is
    /// decoded while something plays.
    fn cover(&self, title: usize, part: usize) -> Option<(Spot, &pocket_ui::image::Image)> {
        let at = |part| self.shown.iter().find(|s| s.0 == (Kind::Music, title, part)).and_then(|s| Some((s.0, s.1.as_ref()?)));
        at(Some(part)).or_else(|| at(None))
    }

    /// `cover`, as large as it fits into a square with sides of `most`.
    fn large_cover(&mut self, title: usize, part: usize, most: i32) -> Option<&pocket_ui::image::Image> {
        let (spot, image) = self.cover(title, part)?;
        let (w, h) = image.fit(most, most);
        if !self.large.as_ref().is_some_and(|(of, l)| *of == spot && (l.w as i32, l.h as i32) == (w, h)) {
            self.large = Some((spot, if w > image.w as i32 { enlarged(image, w, h) } else { image.resized(w, h) }));
        }
        self.large.as_ref().map(|l| &l.1)
    }

    fn arrived(&mut self, spot: Spot, picture: Option<pocket_ui::image::Image>) {
        self.large = None;
        self.shown.retain(|s| s.0 != spot);
        self.shown.push((spot, picture));
        let over = self.shown.len().saturating_sub(pictures::IN_MEMORY);
        self.shown.drain(..over);
    }

    /// Nothing more is decoded, before a film or a game starts and when the page goes.
    fn halt(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.stop = Arc::default();
        // The thread that still ends keeps its own list; the next one starts with a new list.
        self.wanted = Arc::default();
    }

    /// The library is read anew or the page goes: the numbers of its titles mean others from now on.
    fn forget(&mut self) {
        self.halt();
        self.shown.clear();
        self.large = None;
    }
}

/// Smooth between its pixels: a cover is a photo or a painting, and no whole multiple of the kept picture.
fn enlarged(image: &pocket_ui::image::Image, w: i32, h: i32) -> pocket_ui::image::Image {
    let mut solid = pocket_ui::cabinet_art::Pic::new(image.w as i32, image.h as i32, 0);
    solid.px = image.px.iter().map(|p| p | 0xff00_0000).collect();
    pocket_ui::image::Image { w: w as u32, h: h as u32, px: solid.scaled_smooth(w, h).px.into_iter().map(|p| p & 0xff_ffff).collect() }
}

/// What the picture of a card may be made of: the poster beside it, else the film itself. An album's cover is in its songs.
fn wants(l: &Library, kind: Kind, title: usize, part: Option<usize>) -> Option<Want> {
    let t = l.titles.get(title)?;
    let own = t.parts.get(part.unwrap_or(0))?.rel.clone();
    let poster = t.cover.clone().filter(|_| part.is_none() || t.shape == Shape::Album);
    Some(Want { kind, root: l.roots[t.on].clone(), files: poster.map(|p| (p, true)).into_iter().chain([(own, false)]).collect() })
}

/// Where a file starts.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Begin {
    New,
    At(u64),
    /// "Continue at 12:31?", and whose place that is.
    Ask(u64, Key),
}

impl Begin {
    fn of(view: &View, file: &Media) -> Begin {
        let place = |i: usize| view.items.get(i).filter(|i| !i.done && i.pos_ms > 0);
        match identity::resume(file, view.items.iter().map(|i| (&i.media, i.number()))) {
            Resume::Continue(i) => place(i).map_or(Begin::New, |i| Begin::At(i.pos_ms)),
            Resume::Ask(i) => place(i).map_or(Begin::New, |i| Begin::Ask(i.pos_ms, i.media.key())),
            Resume::Start => Begin::New,
        }
    }
}

#[derive(Debug)]
pub(crate) struct Opened {
    kind: Kind,
    title: usize,
    part: usize,
    file: Span,
    subtitles: Option<Span>,
    media: Media,
    begin: Begin,
}

/// The saved places, or what is wrong with them.
#[derive(Clone, Debug)]
pub(crate) enum Places {
    Here(View),
    /// "Your watch history needs a repair.", with the copies there are and the day of each one's latest entry.
    Unclear(Vec<(Kept, i64)>),
    /// Written by a later version, or the card refused: films play, nothing is saved.
    Closed,
    /// The player still runs: a clear or repair changed nothing.
    Playing,
}

impl Places {
    fn of(found: Result<View, Trouble>) -> Places {
        match found {
            Ok(view) => Places::Here(view),
            Err(e) => {
                eprintln!("pocket media: {e}");
                match e {
                    Trouble::Unclear(_, copies) => Places::Unclear(copies),
                    Trouble::Playing => Places::Playing,
                    _ => Places::Closed,
                }
            }
        }
    }
}

/// A row of the X menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Again,
    /// Another folder, where folders are chosen.
    Folder,
    Clear,
    Repair(Repair, i64),
    /// Titles watched to the end, taken out to make room.
    ForgetWatched,
    /// Whether what played goes on by itself after the lid or sleep.
    Resume,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Where {
    #[default]
    Titles,
    /// The episodes or tracks of the title selected.
    Parts,
    Menu,
    /// "Continue at 12:31?"
    Ask,
}

/// What a press asks the App for.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Out {
    None,
    Close,
    Read,
    /// The player wants to choose a folder.
    Pick(Kind),
    /// The folder of this name is the one.
    Choose(Kind, String),
    Play { title: usize, part: usize },
    /// The answer to "Continue at 12:31?".
    From(bool),
    /// Going on after sleep, switched over.
    Resume,
    Settle(Choice),
}

#[derive(Default)]
struct Page {
    tab: Tab,
    videos: Shelf,
    music: Shelf,
    places: Option<Places>,
    at: Where,
    /// What B on the menu goes back to: the titles, or the parts of one.
    under_menu: Where,
    /// The card selected in each tab, and the part of the one that is open.
    sel: [usize; 2],
    part: usize,
    row: usize,
    /// "Clear watch history" waits for a second A.
    armed: bool,
    message: Option<(String, bool)>,
    /// "Continue at 12:31?"
    ask_ms: u64,
    /// A title was chosen and starts when the saved places are there.
    wait: bool,
    /// The player is part of the system: folders are chosen, and it goes through the parts by itself.
    built_in: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Videos,
    Music,
}

impl Tab {
    fn kind(self) -> Kind {
        match self {
            Tab::Videos => Kind::Video,
            Tab::Music => Kind::Music,
        }
    }
}

impl Page {
    fn shelf(&self) -> &Shelf {
        match self.tab {
            Tab::Videos => &self.videos,
            Tab::Music => &self.music,
        }
    }

    fn library(&self) -> Option<&Library> {
        match self.shelf() {
            Shelf::Here(l) => Some(l),
            _ => None,
        }
    }

    fn view(&self) -> Option<&View> {
        match &self.places {
            Some(Places::Here(v)) => Some(v),
            _ => None,
        }
    }

    fn sel(&self) -> usize {
        self.sel[self.tab as usize]
    }

    fn title(&self) -> Option<&Title> {
        self.library()?.titles.get(self.sel())
    }

    fn choices(&self) -> Vec<Choice> {
        let mut all = vec![Choice::Again];
        if self.built_in {
            all.push(Choice::Folder);
        }
        match &self.places {
            Some(Places::Unclear(copies)) => {
                all.extend(copies.iter().map(|(c, at)| Choice::Repair(Repair::Use(*c), *at)));
                all.push(Choice::Repair(Repair::Fresh, 0));
            }
            Some(Places::Here(v)) if !v.items.is_empty() => {
                if v.full && v.items.iter().any(|i| i.done) {
                    all.push(Choice::ForgetWatched);
                }
                all.push(Choice::Clear);
            }
            _ => {}
        }
        all.push(Choice::Resume);
        all
    }

    /// How many rows the cursor walks on what is shown.
    fn rows(&self) -> usize {
        match self.at {
            Where::Titles => match self.shelf() {
                Shelf::Here(l) => l.titles.len(),
                Shelf::Two(names) => names.len(),
                _ => 0,
            },
            Where::Parts => self.title().map_or(0, |t| t.parts.len()),
            Where::Menu => self.choices().len(),
            Where::Ask => 2,
        }
    }

    fn cursor(&mut self) -> &mut usize {
        match self.at {
            Where::Titles => &mut self.sel[self.tab as usize],
            Where::Parts => &mut self.part,
            Where::Menu | Where::Ask => &mut self.row,
        }
    }

    fn at_row(&self) -> usize {
        match self.at {
            Where::Titles => self.sel(),
            Where::Parts => self.part,
            Where::Menu | Where::Ask => self.row,
        }
    }

    /// Where opening a title puts the cursor: the album's saved track, the episode after the last one watched.
    fn first_part(&self) -> usize {
        let (Some(l), Some(v), Some(t)) = (self.library(), self.view(), self.title()) else { return 0 };
        if t.shape == Shape::Album {
            return l.album_place(v, t).and_then(|i| t.parts.iter().position(|p| p.rel == i.media.rel)).unwrap_or(0);
        }
        let last = t.parts.iter().enumerate().filter_map(|(n, p)| l.place(v, t, p).map(|i| (i.number(), n, i.done))).max();
        last.map_or(0, |(_, n, done)| if done { (n + 1).min(t.parts.len() - 1) } else { n })
    }

    /// The part of the open title that was played last.
    fn last_part(&self) -> Option<usize> {
        let (l, v, t) = (self.library()?, self.view()?, self.title()?);
        if t.shape == Shape::Album {
            return l.album_place(v, t).and_then(|i| t.parts.iter().position(|p| p.rel == i.media.rel));
        }
        t.parts.iter().enumerate().filter_map(|(n, p)| l.place(v, t, p).map(|i| (i.number(), n))).max().map(|(_, n)| n)
    }

    fn press(&mut self, b: Button) -> Out {
        if !matches!(b, Button::Up | Button::Down) {
            self.message = None;
        }
        let armed = std::mem::take(&mut self.armed);
        let rows = self.rows();
        match b {
            Button::Up | Button::Down if rows > 0 => {
                let at = self.cursor();
                *at = if b == Button::Up { (*at + rows - 1) % rows } else { (*at + 1) % rows };
            }
            Button::L2 | Button::R2 if rows > 0 => {
                let at = self.cursor();
                *at = if b == Button::L2 { at.saturating_sub(10) } else { (*at + 10).min(rows - 1) };
            }
            Button::L1 | Button::R1 | Button::Left | Button::Right if self.at == Where::Titles => {
                self.tab = if self.tab == Tab::Videos { Tab::Music } else { Tab::Videos };
            }
            Button::North if matches!(self.at, Where::Titles | Where::Parts) => (self.under_menu, self.at, self.row) = (self.at, Where::Menu, 0),
            b if b == CANCEL => match self.at {
                Where::Titles => return Out::Close,
                Where::Parts => self.at = Where::Titles,
                Where::Menu => self.at = self.under_menu,
                Where::Ask => self.at = if self.title().is_some_and(|t| t.parts.len() > 1) { Where::Parts } else { Where::Titles },
            },
            b if b == CONFIRM => return self.confirm(armed),
            _ => {}
        }
        Out::None
    }

    fn confirm(&mut self, armed: bool) -> Out {
        match self.at {
            Where::Titles => match self.shelf() {
                Shelf::Here(l) => {
                    let title = self.sel();
                    match l.titles.get(title).map(|t| t.shape) {
                        Some(Shape::Film) => return Out::Play { title, part: 0 },
                        Some(_) => (self.part, self.at) = (self.first_part(), Where::Parts),
                        None => {}
                    }
                }
                Shelf::Two(names) => return names.get(self.sel()).map_or(Out::None, |n| Out::Choose(self.tab.kind(), n.clone())),
                Shelf::Choose => return Out::Pick(self.tab.kind()),
                Shelf::Fault(Fault::Permission) if self.built_in => return Out::Pick(self.tab.kind()),
                Shelf::NoCard | Shelf::Fault(_) => return Out::Read,
                Shelf::Reading => {}
            },
            Where::Parts => return Out::Play { title: self.sel(), part: self.part },
            Where::Ask => {
                self.press(CANCEL);
                return Out::From(self.row == 0);
            }
            Where::Menu => match self.choices().get(self.row) {
                Some(Choice::Again) => {
                    self.at = Where::Titles;
                    return Out::Read;
                }
                Some(Choice::Folder) => {
                    self.at = Where::Titles;
                    return Out::Pick(self.tab.kind());
                }
                Some(Choice::Resume) => return Out::Resume,
                // What can't be taken back asks once more.
                Some(_) if !armed => self.armed = true,
                Some(c) => return Out::Settle(*c),
                None => {}
            },
        }
        Out::None
    }

    /// A library was read again: the cursor stays inside it.
    fn arrived(&mut self, kind: Kind, shelf: Shelf) {
        match kind {
            Kind::Video => self.videos = shelf,
            Kind::Music => self.music = shelf,
        }
        if self.tab.kind() == kind {
            if self.at == Where::Parts {
                self.at = Where::Titles;
            }
            self.under_menu = Where::Titles;
            let rows = if self.at == Where::Titles { self.rows() } else { self.library().map_or(0, |l| l.titles.len()) };
            self.sel[self.tab as usize] = self.sel().min(rows.saturating_sub(1));
        }
    }

    /// The heading and the words of a tab with nothing in it. None: there is something.
    fn empty(&self) -> Option<(&'static str, &'static str)> {
        let video = self.tab == Tab::Videos;
        Some(match self.shelf() {
            Shelf::Reading => ("Looking at your card…", ""),
            Shelf::NoCard => ("Your games card is not there.", "Put it back in, then press A."),
            Shelf::Fault(Fault::Unreadable) => ("Your card can't be read right now.", "Press A to try again."),
            Shelf::Fault(fault) => (fault_words(*fault), if *fault == Fault::Permission && self.built_in { "Press A to choose a folder." } else { "Press A to try again." }),
            Shelf::Choose if video => ("Where are your videos?", "Press A to choose a folder."),
            Shelf::Choose => ("Where is your music?", "Press A to choose a folder."),
            Shelf::Here(l) if l.is_empty() && self.built_in => (if video { "No videos yet" } else { "No music yet" }, "There are none in this folder. Press X to choose another one."),
            Shelf::Here(l) if l.is_empty() && video => ("No videos yet", "Put them in Roms/Videos on your card."),
            Shelf::Here(l) if l.is_empty() => ("No music yet", "Put albums in Roms/Music."),
            Shelf::Here(_) | Shelf::Two(_) => return None,
        })
    }

    /// The line at the bottom: what just happened, what is wrong, or what the selected row is.
    fn foot(&self) -> (String, bool) {
        if self.armed {
            return ("Press A again to do this. It can't be undone.".into(), true);
        }
        if self.wait {
            return ("One moment…".into(), false);
        }
        if let Some(m) = &self.message {
            return m.clone();
        }
        if self.at == Where::Titles {
            match &self.places {
                Some(Places::Unclear(_)) => return ("Your watch history needs a repair. Press X.".into(), true),
                Some(Places::Here(v)) if v.full => return ("Your watch history is full. Press X to make room.".into(), true),
                Some(Places::Closed) => return ("Your place can't be saved right now.".into(), true),
                _ => {}
            }
            if let Some(l) = self.library() {
                if l.cut {
                    return ("There is more on your card than fits here.".into(), false);
                }
                if l.unread > 0 {
                    return ("Some folders can't be read.".into(), true);
                }
                if l.odd > 0 {
                    return (if l.odd == 1 { "1 file has a name that can't be shown.".into() } else { format!("{} files have names that can't be shown.", l.odd) }, false);
                }
            }
        }
        (String::new(), false)
    }

    /// The second line of a card.
    fn about(&self, t: &Title) -> String {
        match (t.shape, t.parts.len()) {
            (Shape::Film, _) => self.library().zip(self.view()).and_then(|(l, v)| l.place(v, t, &t.parts[0])).map_or_else(|| "Film".to_string(), stopped_at),
            (Shape::Series, n) => format!("{n} episodes"),
            (Shape::Album, 1) => "1 song".into(),
            (Shape::Album, n) => format!("{n} songs"),
        }
    }

    /// How much of a part was seen, 0 to 1, and what to say about it.
    fn seen(&self, t: &Title, p: &Part) -> Option<(f32, String)> {
        let (l, v) = (self.library()?, self.view()?);
        let item = if t.shape == Shape::Album { l.album_place(v, t).filter(|i| i.media.rel == p.rel)? } else { l.place(v, t, p)? };
        let share = if item.done { 1.0 } else { item.pos_ms as f32 / item.dur_ms.max(1) as f32 };
        Some((share.clamp(0.0, 1.0), stopped_at(item)))
    }
}

fn stopped_at(i: &Item) -> String {
    if i.done {
        return "Watched".into();
    }
    format!("{} of {}", desk::clock(i.pos_ms * 1000), desk::clock(i.dur_ms * 1000))
}

/// This far into a chapter, the way back leads to the one before.
const CHAPTER_BEGAN_US: u64 = 3_000_000;

/// What plays now.
struct Now {
    kind: Kind,
    name: String,
    item: u64,
    desk: Desk,
    /// Where the bar was painted last.
    bar: Area,
    /// It played to its end.
    ended: bool,
    /// Its place isn't saved: the history needs a repair, or the card refuses.
    unsaved: bool,
    /// What doesn't work with this one.
    note: Option<&'static str>,
    /// The chapters told so far, in their order, and the number from which on more were asked for.
    chapters: Vec<Chapter>,
    chapters_from: Option<u32>,
}

impl Now {
    /// Which chapter `at_us` is in.
    fn chapter(&self, at_us: u64) -> Option<usize> {
        self.chapters.iter().rposition(|c| u64::try_from(c.at_us).unwrap_or(0) <= at_us)
    }

    /// Where the next chapter begins. Back: where this one does, or the one before while this one has only just begun.
    fn chapter_step(&self, at_us: u64, forward: bool) -> Option<u64> {
        let here = self.chapter(at_us);
        let start = |i: usize| self.chapters.get(i).map(|c| u64::try_from(c.at_us).unwrap_or(0));
        match here {
            _ if forward => start(here.map_or(0, |i| i + 1)),
            Some(i) if start(i)? + CHAPTER_BEGAN_US > at_us && i > 0 => start(i - 1),
            Some(i) => start(i),
            None => None,
        }
    }
}

/// The episodes or tracks that play one after the other, from the first one opened until the desk is left.
struct Run {
    title: usize,
    list: Playlist,
    next: NextEpisode,
    /// The end of this one was seen, and when it was looked at last.
    ended: Option<u64>,
    between: Option<Between>,
    /// The next file is being opened: neither a key nor the end asks for another one.
    opening: bool,
    menu: Option<usize>,
    shuffled: bool,
    subs_ms: i32,
    /// The next L1 or R1 goes on: which way it was asked, and until when that counts.
    asked: Option<(bool, u64)>,
}

impl Run {
    fn new(title: usize, parts: usize, part: usize) -> Option<Run> {
        Some(Run { title, list: Playlist::new(parts, part)?, next: NextEpisode::default(), ended: None, between: None, opening: true, menu: None, shuffled: false, subs_ms: 0, asked: None })
    }

    /// The player said that the title is over. What to do now, at `now_ms` on the clock that stands still in sleep.
    fn over(&mut self, kind: Kind, now_ms: u64) -> After {
        if self.opening {
            return After::Wait;
        }
        if kind == Kind::Music {
            return self.list.ended().map_or(After::Leave, After::Play);
        }
        if self.list.next().is_none() {
            return After::Leave;
        }
        let last = *self.ended.get_or_insert_with(|| {
            self.next.ended();
            now_ms
        });
        self.ended = Some(now_ms);
        self.between = Some(self.next.tick(now_ms.saturating_sub(last)));
        match self.between {
            Some(Between::Start) => self.go(true).map_or(After::Leave, After::Play),
            _ => After::Wait,
        }
    }

    /// On to the next or the previous one. None: there is none.
    fn go(&mut self, forward: bool) -> Option<usize> {
        (!self.opening && self.list.step(forward)).then(|| self.list.now())
    }
}

/// What the end of a title leads to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum After {
    Wait,
    Play(usize),
    /// Back to the library.
    Leave,
}

/// A row of the desk's X menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Knob {
    /// Left and right go to the chapter before or after.
    Chapter,
    Sound,
    Subtitles,
    /// Subtitles earlier or later.
    Timing,
    Shuffle,
    Repeat,
}

/// The rows there are for what plays: only what can be changed.
fn knobs(kind: Kind, s: &State) -> Vec<Knob> {
    if kind == Kind::Music {
        return vec![Knob::Shuffle, Knob::Repeat];
    }
    let rows = [(s.audio.len() > 1, Knob::Sound), (!s.subs.is_empty(), Knob::Subtitles), (s.sub_now.is_some(), Knob::Timing)];
    rows.into_iter().filter(|r| r.0).map(|r| r.1).collect()
}

/// The track after or before `now` in `ids`; `none` counts as one of them.
fn track_step(ids: &[i64], now: Option<i64>, none: bool, forward: bool) -> Option<i64> {
    let all: Vec<Option<i64>> = none.then_some(None).into_iter().chain(ids.iter().copied().map(Some)).collect();
    let at = all.iter().position(|i| *i == now).unwrap_or(0);
    let n = all.len().max(1);
    all.get(if forward { (at + 1) % n } else { (at + n - 1) % n }).copied().flatten()
}

/// So long a film that is being read keeps the screen on, and music the device awake.
const LOADS_MOST: Duration = Duration::from_secs(30);

/// Subtitles go by half a second, up to ten either way.
const TIMING_MS: i32 = 500;
const TIMING_MOST_MS: i32 = 10_000;

/// Tells the App what a thread or the player has to say.
type Tell = Arc<dyn Fn(Event) + Send + Sync>;
/// Something to do with the saved places, on their thread.
type Job = Box<dyn FnOnce(&Store) -> Event + Send>;

/// The player from its first title until [`Signal::Closed`].
struct Session {
    sid: u64,
    /// The player has a window: its first title was a film.
    #[cfg_attr(any(feature = "brick", not(target_os = "linux")), allow(dead_code))]
    video: bool,
    /// It was told to end. Until it has, nothing else starts and no saved place is read.
    closing: bool,
}

#[derive(Default)]
pub(crate) struct MediaUi {
    pub(crate) settings: MediaSettings,
    /// The settings changed and are to be saved.
    save: bool,
    page: Page,
    backend: Option<Arc<dyn Backend>>,
    link: Option<(Paths, Tell)>,
    /// What the backend gave for this visit.
    ports: Option<Ports>,
    /// The reading that counts; an answer of an earlier one is thrown away.
    read: u64,
    /// The opening that counts: the answer to one before it, or to one given up since, starts nothing.
    opens: u64,
    stop: Arc<AtomicBool>,
    /// Ends the opening on its way.
    let_go: Arc<AtomicBool>,
    /// Waits for the answer to "Continue at 12:31?".
    asked: Option<Box<Opened>>,
    /// The last title chosen while the saved places were still being read: it starts when they are there.
    waits: Option<(usize, usize)>,
    player: Option<Box<dyn Player>>,
    session: Option<Session>,
    sids: u64,
    now: Option<Now>,
    run: Option<Run>,
    items: u64,
    pictures: Pictures,
    /// The thread of the saved places. One after the other, so that the last answer is the latest.
    jobs: Option<mpsc::Sender<Job>>,
    /// The jobs given, the last one answered, and the one that has to be in before a title starts.
    job: u64,
    job_done: u64,
    job_needed: u64,
    /// The request to the backend that is out: only its answer counts.
    pending: Option<(u64, Action)>,
    requests: u64,
    /// Settings → System → Pocket Media: the row, and what happened last.
    setup_row: usize,
    setup_said: Option<&'static str>,
    /// The page is open; a snapshot may show it without the rest.
    open: bool,
    /// What plays is being read since then.
    loads_since: Option<Instant>,
    /// SELECT: the screen goes off and the music goes on.
    dark_asked: bool,
    /// The player was told that the screen is off.
    dark: bool,
    /// Which window lies in front while a film has one.
    #[cfg(all(target_os = "linux", not(feature = "brick")))]
    stack: super::control::FilmStack,
    /// The last silence there was when a key last asked for something to play. What is opened meanwhile, or follows by itself, plays only
    /// if none came after it.
    wish: u64,
    /// For going on after sleep. The output it was heard on; None: not heard yet, paused by hand since, or the wish to go
    /// on has lapsed. And whether the last wish was a pause.
    ran: Option<(RouteKind, String)>,
    paused: bool,
    /// For going on after sleep: the silence that is waited out, and since when the device has been up after it.
    up_since: Option<(u64, u64)>,
}

/// So long the device is up before something goes on by itself: headphones that went away during sleep are noticed in this
/// time.
const UP_MS: u64 = 1500;
/// So long after waking the wish to go on lasts; then nothing starts by itself.
const LAPSES_MS: u64 = 10_000;

/// The last silence for headphones that went away.
fn headphones_gone() -> u64 {
    #[cfg(target_os = "linux")]
    return super::app_media_linux::headphones_gone();
    #[cfg(not(target_os = "linux"))]
    0
}

/// The last silence there was (a closed lid, headphones that went away): a number that only grows.
fn silence() -> u64 {
    #[cfg(target_os = "linux")]
    return super::app_media_linux::wish();
    // Android tells its player itself.
    #[cfg(not(target_os = "linux"))]
    0
}

impl MediaUi {
    pub(crate) fn new(settings: MediaSettings) -> MediaUi {
        let mut ui = MediaUi::default();
        ui.settings = settings;
        ui
    }

    /// A film or music has a player: from its first title until that has ended. It waits for the sound chip's clock as a
    /// game does (`h700_volume::game_running`).
    pub(crate) fn has_player(&self) -> bool {
        self.session.is_some()
    }

    fn connect(&mut self, backend: Arc<dyn Backend>, paths: Paths, tell: Tell) {
        self.page.built_in = backend.mode() == Mode::BuiltIn;
        (self.backend, self.link) = (Some(backend), Some((paths, tell)));
    }

    /// The page opens: the last tab and card, everything else read anew.
    fn enter(&mut self, backend: Arc<dyn Backend>, paths: Paths, tell: Tell) {
        self.page = Page { tab: self.page.tab, sel: self.page.sel, ..Page::default() };
        self.connect(backend, paths, tell);
        (self.open, self.ports) = (true, None);
        // A player that still ends has the last word: its places are read when it is gone.
        if self.session.is_none() {
            self.adopt();
        }
        self.look();
    }

    /// Reads both folders on a thread. The first time of a visit the backend is entered before.
    fn look(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.stop = Arc::default();
        self.read += 1;
        self.give_up();
        self.pictures.forget();
        (self.page.videos, self.page.music) = (Shelf::Reading, Shelf::Reading);
        let (Some(backend), Some((paths, tell))) = (self.backend.clone(), self.link.clone()) else { return };
        let (read, stop, chosen, first) = (self.read, self.stop.clone(), self.settings.clone(), self.page.tab);
        let files = self.ports.as_ref().map(|p| p.files.clone());
        let started = std::thread::Builder::new().name("media-read".into()).spawn(move || {
            let stop = || stop.load(Ordering::Relaxed);
            let files = match files {
                Some(files) => files,
                None => {
                    let entered = backend.enter(paths, &stop);
                    let files = entered.as_ref().map(|p| p.files.clone()).ok();
                    tell(Event::Entered(read, entered));
                    let Some(files) = files else { return };
                    files
                }
            };
            for kind in if first == Tab::Videos { [Kind::Video, Kind::Music] } else { [Kind::Music, Kind::Video] } {
                if stop() {
                    return;
                }
                tell(Event::Read(read, kind, Box::new(Shelf::of(kind, files.list(kind, chosen.folder(kind), &stop)))));
            }
        });
        if started.is_err() {
            (self.page.videos, self.page.music) = (Shelf::Fault(Fault::Busy), Shelf::Fault(Fault::Busy));
        }
    }

    /// The app is in front again, maybe from the settings where a folder's right is taken back. Only the right is asked for: a
    /// library that may still be read stays as it is, with its cursor.
    fn front(&mut self) {
        if !self.open || !self.page.built_in {
            return;
        }
        let (Some(ports), Some((_, tell))) = (&self.ports, self.link.clone()) else { return };
        let (files, read) = (ports.files.clone(), self.read);
        let shown: Vec<Kind> = [(Kind::Video, &self.page.videos), (Kind::Music, &self.page.music)].into_iter().filter(|s| matches!(s.1, Shelf::Here(_))).map(|s| s.0).collect();
        if shown.is_empty() {
            return;
        }
        let asked = std::thread::Builder::new().name("media-right".into()).spawn(move || {
            for kind in shown.into_iter().filter(|k| !files.may_read(*k)) {
                tell(Event::Revoked(read, kind));
            }
        });
        if let Err(e) = asked {
            eprintln!("pocket media: nobody asks whether the folders may be read: {e}");
        }
    }

    /// The folder may not be read any more: its titles go at once, and the page asks for a folder.
    fn revoked(&mut self, kind: Kind) {
        if !self.page.built_in {
            return;
        }
        if self.page.tab.kind() == kind {
            self.give_up();
            // The empty page says it already.
            (self.page.at, self.page.message, self.page.armed) = (Where::Titles, None, false);
        }
        self.pictures.forget();
        self.page.arrived(kind, Shelf::Fault(Fault::Permission));
    }

    /// Whether an answer still counts.
    fn takes(&self, e: &Event) -> bool {
        self.open
            && match e {
                Event::Opened(read, opens, _) => *opens == self.opens && *read == self.read,
                Event::Entered(r, _) | Event::Read(r, ..) | Event::Revoked(r, _) | Event::Picture(r, ..) => *r == self.read,
                Event::Places(n, _) | Event::HistoryChanged(n, ..) => *n > self.job_done,
                Event::Backend(_) => true,
            }
    }

    /// Takes an answer.
    fn event(&mut self, e: Event) {
        let e = match e {
            Event::Backend(signal) => return self.signal(signal),
            e if self.takes(&e) => e,
            _ => return,
        };
        match e {
            Event::Entered(_, Ok(ports)) => {
                self.pictures.source = Some(ports.source.clone());
                self.ports = Some(ports);
            }
            Event::Entered(_, Err(fault)) => (self.page.videos, self.page.music) = (Shelf::Fault(fault), Shelf::Fault(fault)),
            Event::Read(_, kind, shelf) => self.page.arrived(kind, *shelf),
            Event::Revoked(_, kind) => self.revoked(kind),
            Event::Places(n, places) => {
                (self.job_done, self.page.places) = (n, Some(places));
                self.back_to_last();
            }
            Event::HistoryChanged(n, done, places) => {
                self.job_done = n;
                let said = match (done, &places) {
                    (true, _) => ("Done.", false),
                    (false, Places::Playing) => ("Stop the music first, then try again.", true),
                    (false, _) => ("That didn't work. Please try again.", true),
                };
                self.say(said.0, said.1);
                if !matches!(places, Places::Playing) {
                    self.page.places = Some(places);
                }
                self.page.row = 0;
            }
            Event::Picture(_, spot, picture) => self.pictures.arrived(spot, picture.map(|p| p.image())),
            Event::Opened(_, _, Ok(opened)) => self.opened(opened),
            Event::Opened(_, _, Err(fault)) => {
                self.say(fault_words(fault), true);
                // The next episode is gone: back to the library, which says so.
                self.end();
                if fault == Fault::Permission {
                    self.revoked(self.page.tab.kind());
                }
            }
            Event::Backend(_) => {}
        }
        if self.waits.is_some() && self.ready() {
            if let Some((title, part)) = self.waits.take() {
                self.play(title, part);
            }
        }
    }

    /// What the player or the backend says, also when the page was left.
    fn signal(&mut self, s: Signal) {
        match s {
            Signal::Configured { request, action, result } => self.configured(request, action, result),
            Signal::Closed { sid, durable } => self.closed(sid, durable),
            // A built-in player went on to the next part by itself.
            Signal::Ready(t) if self.page.built_in && self.hears(t.sid) => {
                if let Some(now) = self.now.as_mut().filter(|now| now.item != t.item) {
                    (now.item, now.ended, now.note) = (t.item, false, None);
                    self.items = self.items.max(t.item);
                }
            }
            Signal::Ended(t) if self.plays(&t) => {
                if let Some(now) = self.now.as_mut() {
                    now.ended = true;
                }
            }
            Signal::Failed(t, fault) if self.plays(&t) => {
                let kind = self.now.as_ref().map(|now| now.kind);
                // The words for a limit are about a video.
                self.say(fault_words(if fault == Fault::Limit && kind == Some(Kind::Music) { Fault::Unknown } else { fault }), true);
                self.end();
                if let Some(kind) = kind.filter(|_| fault == Fault::Permission) {
                    self.revoked(kind);
                }
            }
            Signal::NoJumps(t) => {
                self.note(&t, "This one can't jump to another place.");
                if let Some(now) = self.now.as_mut().filter(|now| now.item == t.item) {
                    now.desk.stays();
                }
            }
            Signal::NoTexts(t) => self.note(&t, "Subtitles can't be shown here."),
            Signal::AudioLost(t) => self.note(&t, "The sound is gone. Press A to try again."),
            Signal::Stalled(t) => self.note(&t, "This takes longer than usual…"),
            Signal::State { tag, chapters, .. } if chapters > 0 && self.plays(&tag) => {
                if self.now.as_ref().is_some_and(|now| now.chapters.is_empty() && now.chapters_from.is_none()) {
                    self.ask_chapters(tag.item, 0);
                }
            }
            Signal::Chapters { tag, from, list, next } if self.plays(&tag) => {
                // They come in pages. One that wasn't asked for last is an old answer.
                let Some(now) = self.now.as_mut().filter(|now| now.chapters_from == Some(from)) else { return };
                now.chapters.extend(list);
                if let Some(next) = next.filter(|n| *n > from) {
                    self.ask_chapters(tag.item, next);
                }
            }
            Signal::Settled { tag, .. } => {
                // The jump that took so long has arrived.
                if let Some(now) = self.now.as_mut().filter(|now| now.item == tag.item) {
                    now.note = None;
                }
            }
            _ => {}
        }
    }

    fn ask_chapters(&mut self, item: u64, from: u32) {
        if let (Some(now), Some(p)) = (self.now.as_mut(), self.player.as_mut()) {
            now.chapters_from = Some(from);
            p.send(Command::Chapters { item, from });
        }
    }

    /// Whether this is the player that plays, and not one that ends.
    fn hears(&self, sid: u64) -> bool {
        self.session.as_ref().is_some_and(|s| s.sid == sid && !s.closing)
    }

    fn plays(&self, t: &Tag) -> bool {
        self.hears(t.sid) && self.now.as_ref().is_some_and(|now| now.item == t.item)
    }

    fn note(&mut self, t: &Tag, words: &'static str) {
        if self.plays(t) {
            if let Some(now) = self.now.as_mut() {
                now.note = Some(words);
            }
        }
    }

    fn say(&mut self, words: &str, bad: bool) {
        self.page.message = Some((words.into(), bad));
    }

    /// The player is gone: its sound, its files and its writing. Only now are the places it saved read.
    fn closed(&mut self, sid: u64, durable: bool) {
        if self.session.as_ref().is_none_or(|s| s.sid != sid) {
            return;
        }
        (self.session, self.player) = (None, None);
        #[cfg(target_os = "linux")]
        super::app_media_linux::closed();
        pocket_ui::ui_sound::hold(false);
        if self.now.take().is_some() {
            self.give_up();
            self.run = None;
            if !self.page.built_in && self.page.message.is_none() {
                self.say("Playing stopped. Please try again.", true);
            }
        }
        if !durable && self.page.message.is_none() {
            self.say(fault_words(Fault::Save), true);
        }
        if self.open {
            self.adopt();
        }
    }

    /// After a built-in player went through the parts by itself: the cursor stands on the one that played last.
    fn back_to_last(&mut self) {
        if !self.page.built_in || self.page.at != Where::Parts || self.now.is_some() {
            return;
        }
        if let Some(part) = self.page.last_part() {
            self.page.part = part;
        }
    }

    /// Asks the backend for something that only it can do.
    fn configure(&mut self, action: Action) {
        let (Some(backend), Some((_, tell))) = (self.backend.clone(), self.link.clone()) else { return };
        self.requests += 1;
        (self.pending, self.setup_said) = (Some((self.requests, action)), None);
        if let Err(fault) = backend.configure(self.requests, action, Arc::new(move |s| tell(Event::Backend(s)))) {
            self.configured(self.requests, action, Err(fault));
        }
    }

    fn configured(&mut self, request: u64, action: Action, result: Result<bool, Fault>) {
        if self.pending != Some((request, action)) {
            return;
        }
        self.pending = None;
        let was = self.settings.on;
        match (action, result) {
            (Action::Enable(on), Ok(true)) => self.settings.on = on,
            (Action::Pick(_), Ok(true)) if self.open => self.look(),
            (_, Ok(_)) => {}
            (_, Err(fault)) => {
                // Without a way to choose a folder there is nothing to play.
                self.settings.on &= fault != Fault::NoPicker;
                self.setup_said = Some(fault_words(fault));
                self.say(fault_words(fault), true);
            }
        }
        self.save |= self.settings.on != was;
    }

    /// Does something with the saved places on their thread. `needed`: no title starts before its answer is in.
    fn job(&mut self, needed: bool, job: impl FnOnce(u64, &Store) -> Event + Send + 'static) {
        let Some((paths, tell)) = self.link.clone() else { return };
        self.job += 1;
        let n = self.job;
        if needed {
            self.job_needed = n;
        }
        let jobs = self.jobs.get_or_insert_with(|| {
            let (tx, rx) = mpsc::channel::<Job>();
            let _ = std::thread::Builder::new().name("media-places".into()).spawn(move || {
                let store = Store::new(&paths.data);
                for job in rx {
                    tell(job(&store));
                }
            });
            tx
        });
        if jobs.send(Box::new(move |store| job(n, store))).is_err() {
            // No thread: films play, nothing is saved.
            (self.jobs, self.job_done, self.page.places) = (None, n, Some(Places::Closed));
        }
    }

    fn store(&mut self, needed: bool, change: impl FnOnce(&Store) -> Result<View, Trouble> + Send + 'static) {
        self.job(needed, move |n, store| Event::Places(n, Places::of(change(store))));
    }

    /// Takes over what the last player saved.
    fn adopt(&mut self) {
        self.store(true, |store| store.adopt());
    }

    /// Whether a title can start: no player is left, and it is known where everything stopped.
    fn ready(&self) -> bool {
        self.session.is_none() && self.ports.is_some() && self.page.places.is_some() && self.job_done >= self.job_needed
    }

    /// Nothing that is still on its way starts any more.
    fn give_up(&mut self) {
        self.opens += 1;
        self.let_go.store(true, Ordering::Relaxed);
        self.let_go = Arc::default();
        (self.asked, self.waits, self.page.wait) = (None, None, false);
    }

    /// A file is about to be opened: what its answer has to carry.
    fn opening(&mut self) -> u64 {
        self.give_up();
        self.opens
    }

    /// What plays ends, and so does everything on its way to playing. Whether something played.
    fn end(&mut self) -> bool {
        self.give_up();
        self.run = None;
        let played = self.now.take().is_some();
        if played {
            if let Some(s) = self.session.as_mut() {
                s.closing = true;
            }
            if let Some(p) = self.player.as_mut() {
                p.send(Command::Quit);
            }
        }
        played
    }

    /// The page is left; what plays is saved and ends.
    fn close(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.open = false;
        self.end();
        self.pictures.forget();
        (self.pictures.source, self.ports, self.jobs) = (None, None, None);
        // A large library is not kept for the next time.
        (self.page.videos, self.page.music, self.page.places) = Default::default();
    }

    /// A key on the page. B, or a step to another list, also gives up a file that is still being opened.
    fn press(&mut self, b: Button) -> Out {
        let before = (self.page.tab, self.page.at);
        let out = self.page.press(b);
        if !matches!(out, Out::From(_)) && (b == CANCEL || (self.page.tab, self.page.at) != before) {
            self.end();
        }
        out
    }

    /// A key on the page or the desk. False: the page is to be closed.
    fn input(&mut self, b: Button) -> bool {
        if self.now.is_some() {
            self.desk_key(b, false);
            return true;
        }
        match self.press(b) {
            Out::None => {}
            Out::Close => return false,
            Out::Choose(kind, name) => {
                self.settings.choose(kind, name);
                self.save = true;
                self.look();
            }
            Out::Read => self.look(),
            Out::Pick(kind) => self.configure(Action::Pick(kind)),
            Out::Play { title, part } => {
                self.wish = silence();
                self.play(title, part);
            }
            Out::From(saved) => {
                self.wish = silence();
                if let Some(opened) = self.asked.take() {
                    match &opened.begin {
                        Begin::Ask(at, was) if saved => {
                            let (at, was, media) = (*at, was.clone(), opened.media.clone());
                            self.store(false, move |store| store.same_film(&was, &media));
                            self.load(opened, at);
                        }
                        _ => self.load(opened, 0),
                    }
                }
            }
            Out::Settle(choice) => self.settle(choice),
            Out::Resume => {
                self.settings.resume_after_sleep = !self.settings.resume_after_sleep;
                self.save = true;
            }
        }
        true
    }

    /// What played when the lid or sleep silenced it goes on after it, if the player set it so and the sound goes to the
    /// same `output` as then. It starts once the device has been `up` for a moment; a few seconds later it stays paused for
    /// good. What never played or somebody paused stays as it is. `now_ms` stands still in sleep.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn go_on(&mut self, up: bool, output: (RouteKind, String), now_ms: u64) {
        let silence = silence();
        if silence == self.wish && !self.paused && self.state().is_some_and(|s| s.phase == Phase::Playing) {
            self.ran = Some(output.clone());
        }
        let due = self.settings.resume_after_sleep && self.ran.is_some() && self.now.is_some() && silence > self.wish && headphones_gone() <= self.wish;
        if !(due && up) {
            self.up_since = None;
            return;
        }
        let since = match self.up_since {
            Some((of, since)) if of == silence => since,
            _ => now_ms,
        };
        self.up_since = Some((silence, since));
        let waited = now_ms.saturating_sub(since);
        // PaperPlaneOS may still name a Bluetooth headset after sleep that it can't open, and then plays on the speaker.
        let unsure = output.0 == RouteKind::BluetoothHeadphones && pocket_ui::paperplane::host();
        if waited >= LAPSES_MS {
            self.ran = None;
        } else if waited >= UP_MS && !unsure && self.ran.as_ref() == Some(&output) && self.state().is_some_and(|s| s.phase == Phase::Paused) {
            self.act(Act::Send(Command::Play));
        }
    }

    /// Looks after what plays: a bar let go, the end of a title, the count to the next one. False: nothing plays.
    /// `held`: a key still moves the bar.
    fn tick(&mut self, held: bool) -> bool {
        self.loads_since = if self.loads() { self.loads_since.or_else(|| Some(Instant::now())) } else { None };
        let Some(now) = self.now.as_ref() else { return false };
        let (kind, ended) = (now.kind, now.ended);
        if let Some(state) = self.state().filter(|_| !held) {
            if let Some(act) = self.now.as_mut().and_then(|n| n.desk.released(&state)) {
                self.act(act);
            }
        }
        // A built-in player goes on by itself.
        if ended && !self.page.built_in && self.now.is_some() {
            match self.run.as_mut().map_or(After::Leave, |r| r.over(kind, desk::now_ms())) {
                After::Wait => {}
                After::Play(part) => self.part(part),
                After::Leave => {
                    self.end();
                }
            }
        }
        self.now.is_some()
    }

    /// Opens another part of the title that plays.
    fn part(&mut self, part: usize) {
        let Some(run) = self.run.as_mut() else { return };
        (run.opening, run.ended, run.between, run.asked) = (true, None, None, None);
        let title = run.title;
        self.page.part = part;
        self.open_file(title, part);
    }

    /// Opens a film, an episode or a track, as soon as it is known where it stopped.
    fn play(&mut self, title: usize, part: usize) {
        if !self.ready() {
            self.give_up();
            (self.waits, self.page.wait) = (Some((title, part)), true);
            return;
        }
        let parts = self.page.library().and_then(|l| l.titles.get(title)).map_or(0, |t| t.parts.len());
        self.run = Run::new(title, parts, part);
        self.open_file(title, part);
    }

    /// On a thread: the card may be slow.
    fn open_file(&mut self, title: usize, part: usize) {
        self.pictures.halt();
        let opens = self.opening();
        let (Some(ports), Some((_, tell))) = (&self.ports, self.link.clone()) else { return };
        let (files, kind, read, let_go) = (ports.files.clone(), self.page.tab.kind(), self.read, self.let_go.clone());
        let view = self.page.view().cloned().unwrap_or_default();
        let Some(lib) = self.page.library() else { return };
        let Some((root, p)) = lib.titles.get(title).and_then(|t| Some((lib.roots.get(t.on)?.clone(), t.parts.get(part)?.clone()))) else { return };
        let started = std::thread::Builder::new().name("media-open".into()).spawn(move || {
            let stop = || let_go.load(Ordering::Relaxed);
            let open = |rel: &str| files.open(kind, &root, rel, &stop);
            let opened = open(&p.rel).and_then(|file| {
                let media = backend::identify(kind, &root, &p.rel, &file).map_err(|e| {
                    eprintln!("pocket media: can't read a file: {e}");
                    Fault::Unreadable
                })?;
                let subtitles = p.subs.iter().find_map(|s| open(s).ok());
                Ok(Box::new(Opened { kind, title, part, file, subtitles, begin: Begin::of(&view, &media), media }))
            });
            tell(Event::Opened(read, opens, opened));
        });
        if started.is_err() {
            self.end();
            self.say(fault_words(Fault::Busy), true);
        }
    }

    fn opened(&mut self, opened: Box<Opened>) {
        match opened.begin {
            Begin::At(at) => self.load(opened, at),
            // On the way from one episode to the next nobody is asked: where it isn't sure, it starts at the beginning.
            Begin::Ask(at, _) if self.now.is_none() => {
                (self.page.at, self.page.row, self.page.ask_ms) = (Where::Ask, 0, at);
                self.asked = Some(opened);
            }
            _ => self.load(opened, 0),
        }
    }

    fn load(&mut self, o: Box<Opened>, at_ms: u64) {
        let Some((root, t)) = self.page.library().and_then(|l| l.titles.get(o.title).and_then(|t| Some((l.roots.get(t.on)?, t)))) else { return };
        let Some(p) = t.parts.get(o.part) else { return };
        if !self.open || self.run.is_none() {
            return;
        }
        let name = p.title.clone();
        // A series is played as it was the last time.
        let kept = self.page.view().filter(|_| t.shape == Shape::Series).and_then(|v| v.series.iter().find(|s| s.kind == o.kind && s.root == o.media.root && s.rel == t.rel)).cloned();
        let (look, audio, sub) = kept.map_or_else(Default::default, |s| (Look::from_id(&s.look), s.audio, s.sub));
        let queue = Queue { kind: o.kind, root: root.clone(), title: t.clone(), first: o.part, resume_after_sleep: self.settings.resume_after_sleep };
        // The first title of a session makes its player; the ones after it go to the same one.
        let first = self.session.is_none();
        if first {
            let (Some(ports), Some((_, tell))) = (&self.ports, self.link.clone()) else { return };
            self.sids += 1;
            match ports.playback.player(self.sids, queue, Arc::new(move |s| tell(Event::Backend(s)))) {
                Ok(p) => (self.player, self.session, self.dark) = (Some(p), Some(Session { sid: self.sids, video: o.kind == Kind::Video, closing: false }), false),
                Err(fault) => {
                    self.say(fault_words(fault), true);
                    self.run = None;
                    return;
                }
            }
            pocket_ui::ui_sound::hold(true);
        }
        self.items += 1;
        let item = self.items;
        let load = Load { item, media: o.media, file: o.file, subtitles: o.subtitles, at_ms, audio, sub, look };
        let wish = self.wish;
        let loaded = self.player.as_mut().map_or(Ok(()), |p| p.load_wished(load, wish));
        if let Some(run) = self.run.as_mut() {
            (run.opening, run.menu, run.subs_ms) = (false, None, 0);
        }
        match loaded {
            Ok(()) => {
                // A title that follows one that was heard counts as running; the first one of a visit only once it is.
                self.paused = false;
                if first {
                    self.ran = None;
                }
                let unsaved = self.page.view().is_none();
                self.now = Some(Now { kind: o.kind, name, item, desk: Desk::new(look, desk::now_ms()), bar: Area::new(0, 0, 0, 0), ended: false, unsaved, note: None, chapters: Vec::new(), chapters_from: None });
            }
            Err(e) => {
                eprintln!("pocket media: the player took no title: {e}");
                self.say(fault_words(Fault::Unreadable), true);
                self.end();
                if first {
                    // It never played: nothing of it is left to wait for.
                    (self.session, self.player) = (None, None);
                    pocket_ui::ui_sound::hold(false);
                }
            }
        }
    }

    /// Keeps how a series is played: picture, sound and subtitles.
    fn keep_series(&mut self) {
        let (Some(run), Some(now), Some(state)) = (&self.run, &self.now, self.state()) else { return };
        let Some((l, t)) = self.page.library().and_then(|l| Some((l, l.titles.get(run.title)?))) else { return };
        if t.shape != Shape::Series {
            return;
        }
        let lang = |of: &[desk::Track], id: Option<i64>| of.iter().find(|t| Some(t.id) == id).map_or_else(String::new, |t| t.lang.clone());
        let sub = if state.sub_now.is_none() && !state.subs.is_empty() { NO_SUBTITLES.into() } else { lang(&state.subs, state.sub_now) };
        let series = Series { kind: now.kind, root: l.roots[t.on].id.clone(), rel: t.rel.clone(), look: now.desk.look().id().into(), audio: lang(&state.audio, state.audio_now), sub };
        self.store(false, move |store| store.set_series(series));
    }

    /// Something is to play and isn't there yet.
    fn loads(&self) -> bool {
        self.now.is_some() && self.state().is_none_or(|s| matches!(s.phase, Phase::Opening | Phase::Buffering | Phase::Ended))
    }

    /// It plays, or will in a moment.
    fn goes_on(&self) -> bool {
        self.state().is_some_and(|s| s.phase == Phase::Playing) || self.loads() && self.loads_since.is_none_or(|t| t.elapsed() < LOADS_MOST)
    }

    /// A film's window is on the screen, or about to be: from the player's first title until its process has ended.
    #[cfg(any(test, all(target_os = "linux", not(feature = "brick"))))]
    fn film_window(&self) -> bool {
        self.session.as_ref().is_some_and(|s| s.video)
    }

    /// A film keeps the screen on while it plays.
    pub(crate) fn holds(&self) -> bool {
        self.now.as_ref().is_some_and(|now| now.kind == Kind::Video) && self.goes_on()
    }

    /// Something plays or is paused.
    pub(crate) fn there(&self) -> bool {
        self.now.is_some()
    }

    /// Music is there, and whether it plays.
    pub(crate) fn music(&self) -> Option<bool> {
        self.now.as_ref().filter(|now| now.kind == Kind::Music).map(|_| self.goes_on())
    }

    /// The screen went off or came back: music needs no pictures behind a dark one.
    fn darken(&mut self, dark: bool) {
        if self.dark != dark && self.music().is_some() {
            if let Some(p) = self.player.as_mut() {
                self.dark = dark;
                p.send(Command::Dark(dark));
            }
        }
    }

    /// A shoulder key while music plays behind the dark screen: another track, or play and pause.
    fn dark_key(&mut self, b: Button) {
        if let Some(run) = self.run.as_mut() {
            run.menu = None;
        }
        if matches!(b, Button::L1 | Button::R1) {
            return self.desk_key(b, false);
        }
        let plays = self.state().is_some_and(|s| s.phase == Phase::Playing);
        self.act(Act::Send(if plays { Command::Pause } else { Command::Play }));
    }

    fn state(&self) -> Option<State> {
        let now = self.now.as_ref()?;
        self.player.as_ref()?.state().filter(|s| s.item == now.item)
    }

    /// The desk's line: a question first, then what is wrong, then what the title does.
    fn said(&self, state: &State) -> String {
        let (between, asked) = self.run.as_ref().map_or((None, None), |r| (r.between, r.asked));
        match (between, asked.filter(|(_, until)| desk::now_ms() < *until)) {
            (Some(Between::Ask), _) => "Still watching?".into(),
            (Some(Between::Counting(ms)), _) => format!("Next episode in {} s", ms.div_ceil(1000)),
            (_, Some((true, _))) => "Press R1 again for the next episode.".into(),
            (_, Some((false, _))) => "Press L1 again for the episode before.".into(),
            _ => match self.now.as_ref() {
                Some(Now { note: Some(note), .. }) => (*note).into(),
                Some(now) if now.unsaved && state.phase != Phase::Failed => "Your place isn't saved this time.".into(),
                _ => match state.phase {
                    Phase::Opening | Phase::Buffering => "Opening…",
                    Phase::Playing => "Playing\u{200b}",
                    Phase::Paused => "Paused\u{200b}",
                    Phase::Ended => "The end",
                    Phase::Failed => "This file can't be read.",
                }.into(),
            },
        }
    }

    /// What a film's own window has to show of the desk, which it covers. None: nothing, only the film.
    #[cfg(target_os = "linux")]
    fn over(&self, volume: Option<u8>) -> Option<pocket_ui::pocket_media_host::wire::Shown> {
        let (now, state) = (self.now.as_ref()?, self.state()?);
        let menu = self.run.as_ref().and_then(|r| r.menu);
        let desk = menu.is_some() || now.desk.shown(now.kind, &state, desk::now_ms());
        if now.kind != Kind::Video || !desk && volume.is_none() {
            return None;
        }
        let rows = self.knobs(&state);
        let note = match menu.and_then(|m| rows.get(m.min(rows.len().saturating_sub(1)))) {
            Some(knob) => {
                let (label, value, ours) = self.knob(*knob, &state);
                format!("{}: {}", pocket_ui::i18n::tr(label), if ours { pocket_ui::i18n::tr(&value) } else { value })
            }
            None if menu.is_some() => pocket_ui::i18n::tr("Nothing to change in this one."),
            None if !desk => String::new(),
            None => pocket_ui::i18n::tr(&self.said(&state)),
        };
        // A held key or a finger has the bar somewhere else than the film is.
        let ns = desk::now_ns();
        let held = Some(now.desk.bar_us(&state, ns)).filter(|at| *at != state.pos_at(ns));
        Some(pocket_ui::pocket_media_host::wire::Shown { volume, note, at_us: held.and_then(|us| i64::try_from(us).ok()) })
    }

    /// The rows of the X menu for what plays.
    fn knobs(&self, state: &State) -> Vec<Knob> {
        let Some(now) = &self.now else { return Vec::new() };
        let chapters = now.kind == Kind::Video && now.chapters.len() > 1;
        chapters.then_some(Knob::Chapter).into_iter().chain(knobs(now.kind, state)).collect()
    }

    /// A row of the X menu: its name, its value, and whether that value is a word of ours. The names of tracks are the file's own.
    fn knob(&self, knob: Knob, state: &State) -> (&'static str, String, bool) {
        let named = |of: &[desk::Track], id: Option<i64>| {
            of.iter().position(|t| Some(t.id) == id).map(|i| {
                let t = &of[i];
                if !t.name.is_empty() { t.name.clone() } else if !t.lang.is_empty() { t.lang.to_uppercase() } else { (i + 1).to_string() }
            })
        };
        let (shuffled, repeat, subs_ms) = self.run.as_ref().map_or((false, Repeat::Off, 0), |r| (r.shuffled, r.list.repeat, r.subs_ms));
        match knob {
            Knob::Chapter => {
                let at = state.pos_at(desk::now_ns());
                let here = self.now.as_ref().and_then(|n| Some((n.chapter(at)?, n)));
                let value = here.map_or_else(String::new, |(i, n)| match n.chapters[i].title.trim() {
                    "" => (i + 1).to_string(),
                    title => format!("{} {title}", i + 1),
                });
                ("Chapter", value, false)
            }
            Knob::Sound => ("Sound", named(&state.audio, state.audio_now).unwrap_or_default(), false),
            Knob::Subtitles => ("Subtitles", named(&state.subs, state.sub_now).unwrap_or_else(|| "Off".into()), state.sub_now.is_none()),
            Knob::Timing => ("Subtitle timing", format!("{:+.1} s", subs_ms as f32 / 1000.0), false),
            Knob::Shuffle => ("Shuffle", if shuffled { "On" } else { "Off" }.into(), true),
            Knob::Repeat => ("Repeat", match repeat { Repeat::Off => "Off", Repeat::All => "All", Repeat::One => "This song" }.into(), true),
        }
    }

    fn desk_key(&mut self, b: Button, held: bool) {
        let opening = State { item: 0, phase: Phase::Opening, pos_us: 0, at_mono_ns: 0, dur_us: None, audio: vec![], subs: vec![], audio_now: None, sub_now: None };
        let state = self.state().unwrap_or(opening);
        let ui = &mut *self;
        let (Some(now), Some(run)) = (ui.now.as_mut(), ui.run.as_mut()) else { return };
        run.next.touched();
        run.asked = None;
        if run.menu.is_some() {
            return self.knob_key(b, &state);
        }
        if run.between.is_some() && b == CONFIRM {
            return match run.go(true) {
                Some(part) => {
                    self.wish = silence();
                    self.part(part);
                }
                None => {
                    self.end();
                }
            };
        }
        // The desk itself knows no chapters.
        if let Some(to) = Some(b).filter(|b| !held && now.kind == Kind::Video && matches!(b, Button::L2 | Button::R2)).and_then(|b| now.chapter_step(state.pos_at(desk::now_ns()), b == Button::R2)) {
            now.desk.wake(desk::now_ms());
            now.desk.stays();
            return self.act(Act::Send(Command::SeekTo(to)));
        }
        if let Some(act) = now.desk.key(b, held, now.kind, &state, desk::now_ms(), desk::now_ns()) {
            self.act(act);
        }
    }

    /// A finger while something plays: it brings the desk back, or takes the bar. False: it is a tap for the hint bar.
    fn touch(&mut self, phase: touch::Phase, (x, y): (f32, f32)) -> bool {
        let Some(state) = self.state() else { return false };
        let ui = &mut *self;
        let (Some(now), Some(run)) = (ui.now.as_mut(), ui.run.as_mut()) else { return false };
        let ms = desk::now_ms();
        run.next.touched();
        let shown = now.desk.shown(now.kind, &state, ms);
        now.desk.wake(ms);
        // The bar is thin and a finger isn't.
        let bar = Area::new(now.bar.x, now.bar.y - BAR_ROOM, now.bar.w, now.bar.h + 2 * BAR_ROOM);
        let phase = match phase {
            touch::Phase::Down if !shown => return true,
            touch::Phase::Down if run.menu.is_some() || !bar.contains(x, y) => return false,
            touch::Phase::Down => Finger::Down,
            _ if !now.desk.dragged() => return false,
            touch::Phase::Move => Finger::Move,
            touch::Phase::Up => Finger::Up,
        };
        // The bar only moves with the screen's size, which its width tells.
        if let Some(act) = now.desk.finger(0, phase, x, y, bar, bar.w as u64, &state, ms) {
            self.act(act);
        }
        true
    }

    fn act(&mut self, act: Act) {
        match act {
            #[cfg(target_os = "linux")]
            Act::Send(Command::Dark(on)) => self.dark_asked = on,
            Act::Send(c) => {
                if c == Command::Play {
                    self.wish = silence();
                }
                if matches!(c, Command::Play | Command::Pause) {
                    self.paused = c == Command::Pause;
                    if self.paused {
                        self.ran = None;
                    }
                }
                if let Some(p) = self.player.as_mut() {
                    p.send(c);
                }
                if matches!(c, Command::Look(_)) {
                    self.keep_series();
                }
            }
            Act::Back | Act::Titles => {
                self.end();
            }
            Act::Step(forward) => {
                if let Some(part) = self.run.as_mut().and_then(|r| r.go(forward)) {
                    self.wish = silence();
                    self.part(part);
                }
            }
            Act::AskStep(forward) => {
                if let Some(run) = self.run.as_mut() {
                    let there = if forward { run.list.next() } else { run.list.previous() };
                    run.asked = there.map(|_| (forward, desk::now_ms() + desk::CONFIRM_MS));
                }
            }
            Act::Menu => {
                if let Some(run) = self.run.as_mut() {
                    run.menu = Some(0);
                }
            }
        }
    }

    /// A key while the desk's X menu is open.
    fn knob_key(&mut self, b: Button, state: &State) {
        let rows = self.knobs(state);
        let ui = &mut *self;
        let (Some(now), Some(run)) = (ui.now.as_ref(), ui.run.as_mut()) else { return };
        let row = run.menu.unwrap_or(0).min(rows.len().saturating_sub(1));
        let forward = b != Button::Left;
        match b {
            Button::Up | Button::Down if !rows.is_empty() => run.menu = Some(if b == Button::Up { (row + rows.len() - 1) % rows.len() } else { (row + 1) % rows.len() }),
            b if b == CONFIRM || matches!(b, Button::Left | Button::Right) => {
                let ids = |of: &[desk::Track]| of.iter().map(|t| t.id).collect::<Vec<_>>();
                let send = match rows.get(row) {
                    Some(Knob::Chapter) => now.chapter_step(state.pos_at(desk::now_ns()), forward).map(Command::SeekTo),
                    Some(Knob::Sound) => track_step(&ids(&state.audio), state.audio_now, false, forward).map(Command::Audio),
                    Some(Knob::Subtitles) => Some(Command::Subtitles(track_step(&ids(&state.subs), state.sub_now, true, forward))),
                    Some(Knob::Timing) => {
                        run.subs_ms = (run.subs_ms + if forward { TIMING_MS } else { -TIMING_MS }).clamp(-TIMING_MOST_MS, TIMING_MOST_MS);
                        Some(Command::SubtitleOffsetMs(run.subs_ms))
                    }
                    Some(Knob::Shuffle) => {
                        run.shuffled = !run.shuffled;
                        run.list.shuffle(run.shuffled, desk::now_ns());
                        None
                    }
                    Some(Knob::Repeat) => {
                        let order = [Repeat::Off, Repeat::All, Repeat::One];
                        let at = order.iter().position(|r| *r == run.list.repeat).unwrap_or(0);
                        run.list.repeat = order[(at + if forward { 1 } else { 2 }) % 3];
                        None
                    }
                    None => None,
                };
                if let (Some(Command::SeekTo(_)), Some(now)) = (send, ui.now.as_mut()) {
                    now.desk.stays();
                }
                if let (Some(c), Some(p)) = (send, ui.player.as_mut()) {
                    p.send(c);
                }
            }
            b if b == CANCEL || b == Button::North => {
                run.menu = None;
                self.keep_series();
            }
            _ => {}
        }
    }

    /// Asks for the pictures of the rows on the screen and one more, on a thread that ends when all are there.
    fn ask_pictures(&mut self, asked: Vec<(Spot, Want)>) {
        let ui = &self.pictures;
        let (Some(source), Some(ports), Some((paths, tell)), true) = (ui.source.clone(), &self.ports, self.link.clone(), self.open) else { return };
        let mut wanted = ui.wanted.lock().unwrap_or_else(|e| e.into_inner());
        wanted.0 = asked;
        if wanted.1 || wanted.0.is_empty() {
            return;
        }
        wanted.1 = true;
        let (list, stop, files, read, cache) = (ui.wanted.clone(), ui.stop.clone(), ports.files.clone(), self.read, Cache::new(&paths.data));
        let started = std::thread::Builder::new().name("media-pictures".into()).spawn(move || {
            #[cfg(any(target_os = "linux", target_os = "android"))]
            // SAFETY: only this thread's own priority.
            unsafe {
                libc::setpriority(libc::PRIO_PROCESS, libc::syscall(libc::SYS_gettid) as libc::id_t, 19);
            }
            loop {
                let (spot, want) = {
                    let mut l = list.lock().unwrap_or_else(|e| e.into_inner());
                    if l.0.is_empty() || stop.load(Ordering::Relaxed) {
                        l.1 = false;
                        return;
                    }
                    l.0.remove(0)
                };
                match pictures::fetch(&cache, files.as_ref(), source.as_ref(), &want, &|| stop.load(Ordering::Relaxed)) {
                    Ok(p) => tell(Event::Picture(read, spot, p)),
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    // Not asked again until the page is opened anew: a card that is gone would be asked for ever.
                    Err(e) => {
                        if e.kind() != std::io::ErrorKind::Unsupported {
                            eprintln!("pocket media: no picture: {e}");
                        }
                        tell(Event::Picture(read, spot, None));
                    }
                }
            }
        });
        if started.is_err() {
            wanted.1 = false;
        }
    }


    /// "Clear watch history", a repair or making room.
    fn settle(&mut self, choice: Choice) {
        let watched: Vec<_> = self.page.view().map(|v| v.items.iter().filter(|i| i.done).map(|i| i.media.key()).collect()).unwrap_or_default();
        self.job(true, move |n, store| {
            let done = match choice {
                Choice::Again | Choice::Folder | Choice::Resume => Ok(()),
                Choice::ForgetWatched => store.forget(&watched).map(|_| ()),
                Choice::Clear => store.stopped(|| ()).and_then(|s| s.clear()),
                Choice::Repair(how, _) => store.stopped(|| ()).and_then(|s| s.repair(how)),
            };
            let (ok, places) = match done {
                Ok(()) => (true, Places::of(store.look())),
                Err(Trouble::Playing) => (false, Places::Playing),
                Err(e) => {
                    eprintln!("pocket media: {e}");
                    (false, Places::of(store.look()))
                }
            };
            Event::HistoryChanged(n, ok, places)
        });
    }

    // ---- Settings → System → Pocket Media ------------------------------------------------------------------------

    /// A key on the settings page. False: B.
    fn setup_input(&mut self, b: Button) -> bool {
        match b {
            Button::Up | Button::Down => self.setup_row = if b == Button::Up { (self.setup_row + SETUP_ROWS.len() - 1) % SETUP_ROWS.len() } else { (self.setup_row + 1) % SETUP_ROWS.len() },
            b if b == CANCEL => return false,
            Button::Left | Button::Right if self.setup_row == 0 => self.configure(Action::Enable(!self.settings.on)),
            b if b == CONFIRM => self.configure(match self.setup_row {
                0 => Action::Enable(!self.settings.on),
                1 => Action::Pick(Kind::Video),
                _ => Action::Pick(Kind::Music),
            }),
            _ => {}
        }
        true
    }
}

impl Drop for MediaUi {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.let_go.store(true, Ordering::Relaxed);
    }
}

/// "1": Pocket Media shows before it is released here. "library": only its library, without anything that plays.
fn test_switch(is: &str) -> bool {
    std::env::var_os(TEST_SWITCH).is_some_and(|v| v == is)
}

/// What Pocket Media runs on here. None: there is none, and nothing of it shows.
fn media_backend() -> Option<Arc<dyn Backend>> {
    match backend::current() {
        _ if test_switch("library") => Some(Arc::new(Folders)),
        Some(b) => (b.available() || test_switch("1")).then_some(b),
        None => test_switch("1").then(|| Arc::new(Folders) as Arc<dyn Backend>),
    }
}

/// Whether anything of Pocket Media shows on this device.
pub(crate) fn offered() -> bool {
    media_backend().is_some()
}

/// Whether Pocket Media is part of the system and only switched on: then Settings has its row.
pub(crate) fn built_in() -> bool {
    backend::current().is_some_and(|b| b.mode() == Mode::BuiltIn && b.available())
}

/// Whether Pocket Media can be added to this system: then Settings has its Add-ons page.
pub(crate) fn add_on() -> bool {
    cfg!(target_os = "linux") && backend::current().is_some_and(|b| b.mode() == Mode::Addon && (b.available() || test_switch("1")))
}

/// The library alone, for tests: the folders beside the games, no pictures and no player.
struct Folders;

impl Backend for Folders {
    fn mode(&self) -> Mode {
        Mode::Addon
    }
    fn available(&self) -> bool {
        false
    }
    fn configure(&self, _: u64, _: Action, _: Notify) -> Result<(), Fault> {
        Err(Fault::Unavailable)
    }
    fn enter(&self, paths: Paths, _: &dyn Fn() -> bool) -> Result<Ports, Fault> {
        Ok(Ports { files: Arc::new(Local::new(&paths.es_systems)), source: Arc::new(Folders), playback: Arc::new(Folders) })
    }
}

impl Source for Folders {
    fn engine(&self) -> String {
        String::new()
    }
    fn picture(&self, _: pictures::Ask, _: &dyn Fn() -> bool) -> std::io::Result<Option<Picture>> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

impl Playback for Folders {
    fn player(&self, _: u64, _: Queue, _: Notify) -> Result<Box<dyn Player>, Fault> {
        Err(Fault::Unavailable)
    }
}

impl App {
    /// Whether Pocket Media is there at all: from the settings already read, no file is looked at.
    pub(crate) fn media_there(&self) -> bool {
        self.media.settings.on && !self.kids_live() && media_backend().is_some()
    }

    fn media_link(&self) -> (Paths, Tell) {
        // One thread at a time may use the proxy.
        let proxy = Mutex::new(self.proxy.clone());
        let tell: Tell = Arc::new(move |e| {
            let _ = proxy.lock().unwrap_or_else(|e| e.into_inner()).send_event(UserEvent::Media(e));
        });
        (Paths { data: self.data_dir.clone(), es_systems: self.es_systems.clone() }, tell)
    }

    /// The one way in, from every tile and page: Kids Mode is asked here, not where the tile is drawn.
    pub(crate) fn media_open(&mut self) {
        let Some(backend) = media_backend().filter(|_| self.media_there()) else { return };
        let (paths, tell) = self.media_link();
        self.media.enter(backend, paths, tell);
        self.settings_page = Some(SettingsPage::Media);
    }

    pub(crate) fn media_event(&mut self, e: Event) {
        // The page may be left already, before `media_tick` has seen it. The player's own word counts all the same.
        if !matches!(e, Event::Backend(_)) && self.settings_page != Some(SettingsPage::Media) {
            return;
        }
        self.media.event(e);
        self.media_save();
        self.media_over();
        self.request_redraw();
    }

    /// Android put the view in front again.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub(crate) fn media_front(&mut self) {
        self.media.front();
    }

    /// The desk's words go to the film's window as well.
    fn media_over(&self) {
        #[cfg(target_os = "linux")]
        super::app_media_linux::show(self.media.over(self.sys.volume_shown(Instant::now())));
    }

    fn media_save(&mut self) {
        if std::mem::take(&mut self.media.save) {
            self.save_settings();
        }
    }

    pub(crate) fn media_input(&mut self, b: Button) -> Option<SettingsPage> {
        if !self.media.input(b) {
            self.media_close();
            return None;
        }
        self.media_save();
        self.media_over();
        if std::mem::take(&mut self.media.dark_asked) {
            let ctx = self.sleep_ctx();
            self.sleep.screen_off_now(ctx);
        }
        Some(SettingsPage::Media)
    }

    /// A key for the music behind the dark screen.
    pub(crate) fn media_dark_key(&mut self, b: Button) {
        self.media.dark_key(b);
    }

    /// Leaves Pocket Media, also when Kids Mode or a game takes over: what plays is saved and ends.
    pub(crate) fn media_close(&mut self) {
        self.media.close();
    }

    /// A game starts or Kids Mode begins: Pocket Media ends and its page goes.
    pub(crate) fn media_leave(&mut self) {
        if self.media.open {
            self.media_close();
        }
        if self.settings_page == Some(SettingsPage::Media) {
            self.settings_page = None;
        }
    }

    /// Under sway the film's window lies over pocket-ui's as a second full screen: pocket-ui steps in front for the menus
    /// it shows itself, and takes the screen back after the film (`control::FilmStack`). `pocket-fb` lays the screen
    /// out itself. When to look again.
    #[cfg(all(target_os = "linux", not(feature = "brick")))]
    fn media_stack(&mut self) -> Option<Instant> {
        // A game that has started keeps the screen.
        if self.running.is_some() {
            self.media.stack = Default::default();
            return None;
        }
        let menu = self.sys.is_open() || self.sleep.overlay().is_some();
        let film = self.media.film_window();
        let (raised, again) = self.media.stack.settle(film, menu);
        if raised {
            self.raised();
        }
        // Behind a dark screen nothing is waiting to be seen: the next event looks again.
        again.filter(|_| menu || self.sleep.state() == pocket_ui::sleep::State::Awake)
    }

    /// Looks after what plays and which window is in front. When to look again.
    pub(crate) fn media_tick(&mut self, now: Instant) -> Option<Instant> {
        #[cfg(all(target_os = "linux", not(feature = "brick")))]
        let stack = self.media_stack();
        #[cfg(not(all(target_os = "linux", not(feature = "brick"))))]
        let stack = None;
        [stack, self.media_player_tick(now)].into_iter().flatten().min()
    }

    /// Looks after what plays. When to look again.
    fn media_player_tick(&mut self, now: Instant) -> Option<Instant> {
        if !self.media.open {
            return None;
        }
        // The page went another way than B (HOME, Kids Mode, the switch turned off): what plays doesn't go on unseen.
        if self.settings_page != Some(SettingsPage::Media) || !self.media_there() {
            self.media_leave();
            return None;
        }
        let played = self.media.now.is_some();
        let plays = self.media.tick(matches!(self.held, Some((Button::Left | Button::Right, _))));
        // Behind a dark screen there is nothing to show; the end of a track comes as an event.
        let dark = self.sleep.state() != pocket_ui::sleep::State::Awake;
        // Android's player sees its own screen.
        if cfg!(target_os = "linux") {
            self.media.darken(dark);
            #[cfg(target_os = "linux")]
            self.media.go_on(!dark && !self.sleep.lid_is_closed(), super::app_media_linux::output(), desk::now_ms());
        }
        if played && !dark {
            self.media_over();
            self.request_redraw();
        }
        plays.then(|| now + if dark { Duration::from_secs(5) } else { Duration::from_millis(250) })
    }

    /// A held key's repeat: on the desk the bar moves, on the page the cursor.
    pub(crate) fn media_repeat(&mut self, b: Button) {
        if self.media.now.is_some() {
            self.media.desk_key(b, true);
            self.media_over();
        } else {
            self.settings_input(b);
        }
    }

    /// Which held keys repeat: a list's, and on the desk the bar's.
    pub(crate) fn media_repeats(&self, b: Button) -> bool {
        match b {
            Button::Left | Button::Right => self.media.now.is_some() && self.media.run.as_ref().is_some_and(|r| r.menu.is_none() && r.between.is_none()),
            Button::Up | Button::Down => self.media.now.is_none(),
            _ => false,
        }
    }

    pub(crate) fn media_touch(&mut self, phase: touch::Phase, at: (f32, f32)) -> bool {
        let took = self.media.touch(phase, at);
        self.media_over();
        took
    }

    /// Settings → System → Pocket Media, where it is part of the system.
    pub(crate) fn open_media_setup(&mut self) -> Option<SettingsPage> {
        let (paths, tell) = self.media_link();
        self.media.connect(media_backend()?, paths, tell);
        (self.media.setup_row, self.media.setup_said) = (0, None);
        Some(SettingsPage::MediaSetup)
    }

    pub(crate) fn media_setup_input(&mut self, b: Button) -> Option<SettingsPage> {
        if !self.media.setup_input(b) {
            return Some(super::settings_back(NAME));
        }
        self.media_save();
        Some(SettingsPage::MediaSetup)
    }

    /// What moves on both pages: a change is what the menu sounds answer.
    pub(crate) fn media_mark(&self) -> impl std::hash::Hash {
        let (page, ui) = (&self.media.page, &self.media);
        ((page.tab as u8, page.at as u8, page.sel, page.part, page.row, page.armed), ui.setup_row, ui.settings.on, ui.settings.resume_after_sleep)
    }

    pub(crate) fn paint_media_setup(&mut self, c: &mut Canvas) {
        c.clear(pal().void);
        let (left, right) = (NU_PAD + NU_BTN_PAD, c.w - NU_PAD - NU_BTN_PAD);
        self.media_header(c, NAME, false);
        let (h, gap) = (pocket_ui::kit::chrome(type_scale::row(66, 36), c.h), pocket_ui::kit::chrome(8, c.h));
        let (sel, on, pending) = (self.media.setup_row, self.media.settings.on, self.media.pending);
        let mut y = pocket_ui::kit::header_bottom(c.h) + 12;
        for (i, name) in SETUP_ROWS.iter().enumerate() {
            if i == sel {
                pocket_ui::kit::selection(c, left, y, right - left, h);
            }
            let (ink, quiet) = if i == sel { (pal().ink, pal().label_dust) } else { (pal().text, pal().dust) };
            let base = y + h / 2 + type_scale::mid(36);
            let value = match (i, pending) {
                (0, Some((_, Action::Enable(_)))) | (1, Some((_, Action::Pick(Kind::Video)))) | (2, Some((_, Action::Pick(Kind::Music)))) => "…",
                (0, _) => if on { "On" } else { "Off" },
                _ => "Choose",
            };
            let room = right - left - 2 * NU_BTN_PAD;
            let value = self.text.fit(Face::Body, 36, value, room / 2);
            self.text.draw_right(c, Face::Body, 36, right - NU_BTN_PAD, base, quiet, &value);
            let used = self.text.width(Face::Body, 36, &value);
            let name = self.text.fit(Face::Body, 36, name, room - used - 24);
            self.text.draw(c, Face::Body, 36, left + NU_BTN_PAD, base, ink, &name);
            self.hits.row(Area::new(left, y, right - left, h), i);
            y += h + gap;
        }
        self.hits.list(sel, SETUP_ROWS.len(), 0.0, (h + gap) as f32);
        let (line, bad) = self.media.setup_said.map_or((SETUP_LINE, false), |said| (said, true));
        for l in self.text.wrap_prose(Face::Body, NU_SMALL, line, right - left) {
            y += type_scale::line(NU_SMALL, 8);
            if y < pocket_ui::kit::hint_bar_top(c.h) - 12 {
                self.text.draw(c, Face::Body, NU_SMALL, left, y, if bad { pal().alert } else { pal().dust }, &l);
            }
        }
        self.nu_hints(c, if sel == 0 { &[("< >", "Change"), ("B", "Back")] } else { &[("A", "Choose"), ("B", "Back")] });
    }

    /// `--snapshot media[:music][:<row>][:open|:menu][:codec|:sound|:limit|:unknown]` (the last ones: a file that didn't play): the page with what the card's own folders hold, read as when it opens.
    pub(crate) fn media_snapshot(&mut self, state: &str) -> bool {
        let Some(rest) = state.strip_prefix("media").filter(|r| r.is_empty() || r.starts_with(':')) else { return false };
        let files = Local::new(&self.es_systems);
        let page = &mut self.media.page;
        *page = Page::default();
        for kind in [Kind::Video, Kind::Music] {
            page.arrived(kind, Shelf::of(kind, files.list(kind, self.media.settings.folder(kind), &|| false)));
        }
        page.places = Some(Places::of(Store::new(&self.data_dir).look()));
        let mut plays = false;
        for part in rest.split(':').filter(|p| !p.is_empty()) {
            match part {
                "plays" => plays = true,
                "codec" => page.message = Some((fault_words(Fault::VideoCodec).into(), true)),
                "sound" => page.message = Some((fault_words(Fault::SoundCodec).into(), true)),
                "limit" => page.message = Some((fault_words(Fault::Limit).into(), true)),
                "large" => page.message = Some((fault_words(Fault::TooLarge).into(), true)),
                "unknown" => page.message = Some((fault_words(Fault::Unknown).into(), true)),
                "music" => page.tab = Tab::Music,
                "open" => {
                    page.press(CONFIRM);
                }
                "menu" => {
                    page.press(Button::North);
                }
                n => *page.cursor() = n.parse().unwrap_or(0),
            }
        }
        if plays {
            let (kind, name) = (page.tab.kind(), if page.tab == Tab::Music { "Rain on the Window" } else { "Harbour Lights" }.to_string());
            let desk = Desk::new(Look::default(), desk::now_ms());
            self.media.run = Run::new(0, 3, 1);
            self.media.now = Some(Now { kind, name, item: 1, desk, bar: Area::new(0, 0, 0, 0), ended: false, unsaved: false, note: None, chapters: Vec::new(), chapters_from: None });
            self.media.player = Some(Box::new(Still));
        }
        self.media.open = true;
        self.settings_page = Some(SettingsPage::Media);
        true
    }

    // ---- painting -----------------------------------------------------------------------------------------------

    pub(crate) fn paint_media(&mut self, c: &mut Canvas) {
        c.clear(pal().void);
        if self.media.now.is_some() {
            return self.paint_media_desk(c);
        }
        let page = std::mem::take(&mut self.media.page);
        self.paint_media_page(c, &page);
        self.media.page = page;
    }

    fn paint_media_page(&mut self, c: &mut Canvas, page: &Page) {
        let (left, right) = (NU_PAD + NU_BTN_PAD, c.w - NU_PAD - NU_BTN_PAD);
        match page.at {
            Where::Parts => {
                let name = page.title().map_or_else(String::new, album_name);
                self.media_header(c, &name, !page.title().is_some_and(|t| t.name.is_empty()));
            }
            _ => {
                self.media_header(c, NAME, false);
            }
        }
        let mut top = pocket_ui::kit::header_bottom(c.h) + 12;
        let bottom = pocket_ui::kit::hint_bar_top(c.h) - 16;
        let (foot, bad) = page.foot();
        // The line gets its own place over the hint bar, so that it never covers a row.
        let line_h = type_scale::line(NU_SMALL, 8);
        let lines = if foot.is_empty() { Vec::new() } else { self.text.wrap_prose_at_most(Face::Body, NU_SMALL, &foot, right - left, 2) };
        let rows_end = bottom - if lines.is_empty() { 0 } else { line_h * lines.len() as i32 + 8 };
        for (i, l) in lines.iter().enumerate() {
            let y = rows_end + 8 + line_h * i as i32 + line_h / 2 + type_scale::mid(NU_SMALL);
            self.text.draw(c, Face::Body, NU_SMALL, left, y, if bad { pal().alert } else { pal().dust }, l);
        }
        if page.at == Where::Titles {
            top = self.paint_media_tabs(c, page, (left, right), top);
            if let Some((head, line)) = page.empty() {
                let base = top + 60 + type_scale::grow(37);
                pocket_ui::kit::empty_state(c, &mut self.text, None, (left, right - left), top + 8, base, rows_end, head, line);
                let retry = matches!(page.shelf(), Shelf::NoCard | Shelf::Fault(_));
                let hints: &[(&str, &str)] = if matches!(page.shelf(), Shelf::Choose) || page.built_in && matches!(page.shelf(), Shelf::Fault(Fault::Permission)) { &[("A", "Choose"), ("B", "Back"), ("L1/R1", "Videos or music")] } else if retry { &[("A", "Try again"), ("B", "Back"), ("L1/R1", "Videos or music")] } else { &[("B", "Back"), ("L1/R1", "Videos or music"), ("X", "More")] };
                self.nu_hints(c, hints);
                return;
            }
        }
        let question = match page.at {
            Where::Titles if matches!(page.shelf(), Shelf::Two(_)) => Some(if page.tab == Tab::Videos { "Two folders on your card are for videos. Which one should be used?" } else { "Two folders on your card are for music. Which one should be used?" }.to_string()),
            Where::Ask => Some(format!("Continue at {}?", desk::clock(page.ask_ms * 1000))),
            _ => None,
        };
        if let Some(q) = question {
            for l in self.text.wrap_prose_at_most(Face::Title, 37, &q, right - left, 3) {
                top += type_scale::line(37, 12);
                self.text.draw(c, Face::Title, 37, left, top - 12, pal().chalk, &l);
            }
            top += 12;
        }
        let tall = matches!(page.at, Where::Parts) || (page.at == Where::Titles && page.library().is_some());
        let scale = |px| pocket_ui::kit::chrome(px, c.h);
        let (row_h, gap) = (scale(if tall { type_scale::row(92, 37) + type_scale::grow(28) } else { type_scale::row(66, 36) }), scale(8));
        let (rows, sel) = (page.rows(), page.at_row());
        let visible = ((rows_end - top + gap) / (row_h + gap)).max(1) as usize;
        let first = super::window_start(sel, visible, rows);
        if tall {
            let spots = (first..rows.min(first + visible + 1)).map(|i| if page.at == Where::Parts { (page.tab.kind(), page.sel(), Some(i)) } else { (page.tab.kind(), i, None) });
            let asked = spots.filter(|s| !self.media.pictures.shown.iter().any(|(at, _)| at == s)).filter_map(|s| Some((s, wants(page.library()?, s.0, s.1, s.2)?))).collect();
            self.media.ask_pictures(asked);
        }
        for i in first..rows.min(first + visible) {
            let at = (left, top + (i - first) as i32 * (row_h + gap), right - left, row_h);
            self.paint_media_row(c, page, i, at, i == sel);
            self.hits.row(Area::new(at.0, at.1, at.2, at.3), i);
        }
        self.hits.list(sel, rows, 0.0, (row_h + gap) as f32);
        pocket_ui::kit::scrollbar(c, top, rows_end - top, first, visible, rows);
        let hints: &[(&str, &str)] = match page.at {
            Where::Titles if page.library().is_none() => &[("A", "Choose"), ("B", "Back"), ("L1/R1", "Videos or music")],
            Where::Titles if page.title().is_some_and(|t| t.shape == Shape::Film) => &[("A", PLAY), ("B", "Back"), ("L1/R1", "Videos or music"), ("X", "More")],
            Where::Titles => &[("A", "Open"), ("B", "Back"), ("L1/R1", "Videos or music"), ("X", "More")],
            Where::Parts => &[("A", PLAY), ("B", "Back"), ("X", "More")],
            Where::Menu if page.choices().get(page.row) == Some(&Choice::Resume) => &[("A", "Change"), ("B", "Back")],
            Where::Menu | Where::Ask => &[("A", "Choose"), ("B", "Back")],
        };
        self.nu_hints(c, hints);
    }

    /// The page's title: ours is translated, a folder's name never.
    fn media_header(&mut self, c: &mut Canvas, title: &str, name: bool) {
        if !name {
            self.sheet_header(c, title);
            return;
        }
        let left = NU_PAD + NU_BTN_PAD;
        let room = self.status_pill(c) - 24 - left;
        let title = self.text.fit_name(Face::Title, 50, title, room);
        self.text.draw_name(c, Face::Title, 50, left, pocket_ui::kit::header_title(c.h), pal().chalk, &title);
    }

    fn paint_media_tabs(&mut self, c: &mut Canvas, page: &Page, (left, right): (i32, i32), top: i32) -> i32 {
        let h = pocket_ui::kit::chrome(type_scale::row(60, 36), c.h);
        let mut x = left;
        for (tab, name) in [(Tab::Videos, "Videos"), (Tab::Music, "Music")] {
            let w = (self.text.width(Face::Body, 36, name) + 2 * NU_BTN_PAD).min((right - left) / 2);
            let on = tab == page.tab;
            if on {
                pocket_ui::retro::pill(c, x, top, w, h, h / 2, pal().select);
            }
            self.text.draw(c, Face::Body, 36, x + NU_BTN_PAD, top + h / 2 + type_scale::mid(36), if on { pal().ink } else { pal().dust }, name);
            if !on {
                self.hits.button(Area::new(x, top, w, h), if tab == Tab::Videos { Button::L1 } else { Button::R1 });
            }
            x += w + 12;
        }
        top + h + 16
    }

    fn paint_media_row(&mut self, c: &mut Canvas, page: &Page, i: usize, (x, y, w, h): (i32, i32, i32, i32), selected: bool) {
        pocket_ui::kit::shelf_row(c, x, y, w, h, selected);
        let (fg, dim) = if selected { (pal().ink, pal().label_dust) } else { (pal().chalk, pal().dust) };
        let one = |ui: &mut App, c: &mut Canvas, label: &str, name: bool| {
            let (at, room, base) = (x + NU_BTN_PAD, w - 2 * NU_BTN_PAD, y + h / 2 + type_scale::mid(36));
            if name {
                let label = ui.text.fit_name(Face::Body, 36, label, room);
                ui.text.draw_name(c, Face::Body, 36, at, base, fg, &label);
            } else {
                let label = ui.text.fit(Face::Body, 36, label, room);
                ui.text.draw(c, Face::Body, 36, at, base, fg, &label);
            }
        };
        let (title, part) = match (page.at, page.shelf()) {
            (Where::Titles, Shelf::Two(names)) => return one(self, c, &names[i], true),
            (Where::Titles, Shelf::Here(l)) => (&l.titles[i], None),
            (Where::Parts, Shelf::Here(l)) => (&l.titles[page.sel()], l.titles[page.sel()].parts.get(i)),
            (Where::Menu, _) => {
                let label = match page.choices()[i] {
                    Choice::Resume => {
                        let (room, base) = (w - 2 * NU_BTN_PAD, y + h / 2 + type_scale::mid(36));
                        let value = if self.media.settings.resume_after_sleep { "On" } else { "Off" };
                        let value = self.text.fit(Face::Body, 36, value, room / 2);
                        self.text.draw_right(c, Face::Body, 36, x + w - NU_BTN_PAD, base, dim, &value);
                        let room = room - self.text.width(Face::Body, 36, &value) - 24;
                        let label = self.text.fit(Face::Body, 36, RESUME_ROW, room);
                        self.text.draw(c, Face::Body, 36, x + NU_BTN_PAD, base, fg, &label);
                        return;
                    }
                    Choice::Again => "Look at the card again".to_string(),
                    Choice::Folder => "Choose another folder".into(),
                    Choice::Clear => "Clear watch history".into(),
                    Choice::ForgetWatched => "Remove what you have watched".into(),
                    Choice::Repair(Repair::Fresh, _) => "Start fresh".into(),
                    Choice::Repair(Repair::Use(_), at) => {
                        let day = pocket_ui::civil_date::civil(at.div_euclid(86_400));
                        format!("Use the copy from {}", pocket_ui::gallery::day_label(day, (0, 1, 1)))
                    }
                };
                return one(self, c, &label, false);
            }
            (Where::Ask, _) => return one(self, c, if i == 0 { "Continue" } else { "From the start" }, false),
            _ => return,
        };
        let music = title.shape == Shape::Album;
        let (name, line, seen) = match part {
            None => (album_name(title), page.about(title), page.seen(title, &title.parts[0]).filter(|_| title.shape == Shape::Film)),
            Some(p) => {
                let seen = page.seen(title, p);
                let said = seen.as_ref().map(|s| s.1.clone());
                (p.title.clone(), [p.season.clone(), said].into_iter().flatten().next_back().unwrap_or_default(), seen)
            }
        };
        c.rect(x, y, STRIPE, h, if selected { pal().amber } else { pocket_ui::gfx::mix(pal().amber, pal().spine, 150) });
        let (tw, th) = (pocket_ui::kit::chrome(TILE.0, c.h), pocket_ui::kit::chrome(TILE.1, c.h));
        let (tx, ty) = (x + STRIPE + 16, y + (h - th) / 2);
        let spot = (page.tab.kind(), if part.is_some() { page.sel() } else { i }, part.map(|_| i));
        let ui = &mut self.media.pictures;
        let own = ui.get(spot).is_some_and(Option::is_some);
        let image = if own || !music || part.is_none() { ui.get(spot).and_then(Option::as_ref) } else { ui.cover(page.sel(), i).map(|c| c.1) };
        match image {
            Some(image) => {
                c.rect(tx, ty, tw, th, pal().void);
                let (pw, ph) = image.fit(tw, th);
                c.blit_scaled(&image.resized(pw, ph), tx + (tw - pw) / 2, ty + (th - ph) / 2, pw, ph);
            }
            _ => paint_tile(c, (tx, ty, tw, th), music),
        }
        if let Some((share, _)) = seen {
            c.rect(tx, ty + th - 6, tw, 6, pal().keycap);
            c.rect(tx, ty + th - 6, ((tw as f32 * share) as i32).max(3), 6, pal().amber);
        }
        let (text_x, room) = (tx + tw + 20, x + w - 24 - (tx + tw + 20));
        let base = if line.is_empty() {
            y + h / 2 + type_scale::base(13, 37)
        } else {
            let top = y + (h - (type_scale::px(37) + 6 + type_scale::px(28)) as i32) / 2;
            let line = self.text.fit(Face::Body, 28, &line, room);
            self.text.draw(c, Face::Body, 28, text_x, top + type_scale::px(37) as i32 + 6 + type_scale::px(28) as i32 * 4 / 5, dim, &line);
            top + type_scale::px(37) as i32 * 4 / 5
        };
        if title.name.is_empty() && part.is_none() {
            let name = self.text.fit(Face::Title, 37, &name, room);
            self.text.draw(c, Face::Title, 37, text_x, base, fg, &name);
        } else {
            let name = self.text.fit_name(Face::Title, 37, &name, room);
            self.text.draw_name(c, Face::Title, 37, text_x, base, fg, &name);
        }
    }

    fn paint_media_desk(&mut self, c: &mut Canvas) {
        let Some(state) = self.media.state() else {
            self.media_header(c, NAME, false);
            let y = pocket_ui::kit::header_bottom(c.h) + 60 + type_scale::grow(37);
            self.text.draw(c, Face::Title, 37, NU_PAD + NU_BTN_PAD, y, pal().dust, "Opening…");
            self.nu_hints(c, &[("B", "Back")]);
            return;
        };
        let Some(now) = self.media.now.as_ref() else { return };
        let (name, kind, at) = (now.name.clone(), now.kind, now.desk.bar_us(&state, desk::now_ns()));
        self.media_header(c, &name, true);
        let (left, right) = (NU_PAD + NU_BTN_PAD, c.w - NU_PAD - NU_BTN_PAD);
        let y = pocket_ui::kit::hint_bar_top(c.h) - 60 - type_scale::line(36, 10);
        let bar = Area::new(left, y, right - left, 16);
        if let Some(now) = self.media.now.as_mut() {
            now.bar = bar;
        }
        pocket_ui::retro::pill(c, bar.x, bar.y, bar.w, bar.h, 8, pal().keycap);
        if let Some(dur) = state.dur_us.filter(|d| *d > 0) {
            let w = (bar.w as f64 * at as f64 / dur as f64) as i32;
            pocket_ui::retro::pill(c, bar.x, bar.y, w.clamp(16, bar.w), bar.h, 8, pal().label);
            self.text.draw_right(c, Face::Body, 36, right, y + 16 + type_scale::line(36, 10), pal().dust, &desk::clock(dur));
        }
        self.text.draw(c, Face::Body, 36, left, y + 16 + type_scale::line(36, 10), pal().chalk, &desk::clock(at));
        let (between, menu) = self.media.run.as_ref().map_or((None, None), |r| (r.between, r.menu));
        let said = self.text.fit(Face::Title, 37, &self.media.said(&state), right - left);
        self.text.draw(c, Face::Title, 37, left, y - 30, if state.phase == Phase::Failed { pal().alert } else { pal().dust }, &said);
        if let Some(row) = menu {
            self.paint_media_knobs(c, &state, row, (left, right), y - 30 - type_scale::line(37, 16));
            self.nu_hints(c, &[("< >", "Change"), ("B", "Back")]);
            return;
        }
        if kind == Kind::Music {
            let top = pocket_ui::kit::header_bottom(c.h);
            let room = (left, top, right - left, y - 30 - type_scale::line(37, 16) - top);
            if let Some(run) = &self.media.run {
                paint_cover(c, &mut self.media.pictures, (run.title, run.list.now()), room);
            }
        }
        let _lead = pocket_ui::kit::lead_ranks(desk::LEAD);
        if between.is_some() {
            self.nu_hints(c, &[("A", "Next episode"), ("B", "Back")]);
        } else {
            self.nu_hints(c, &desk_hints(kind, state.phase == Phase::Playing));
        }
    }

    /// The desk's X menu: a row for each thing that can be changed, with its value.
    fn paint_media_knobs(&mut self, c: &mut Canvas, state: &State, row: usize, (left, right): (i32, i32), bottom: i32) {
        let rows = self.media.knobs(state);
        let top = pocket_ui::kit::header_bottom(c.h) + 12;
        if rows.is_empty() {
            let line = self.text.fit(Face::Body, 36, "Nothing to change in this one.", right - left);
            self.text.draw(c, Face::Body, 36, left, top + type_scale::line(36, 10), pal().dust, &line);
            return;
        }
        let (h, gap) = (pocket_ui::kit::chrome(type_scale::row(66, 36), c.h), pocket_ui::kit::chrome(8, c.h));
        let visible = ((bottom - top + gap) / (h + gap)).max(1) as usize;
        let sel = row.min(rows.len() - 1);
        let first = super::window_start(sel, visible, rows.len());
        for (i, knob) in rows.iter().enumerate().skip(first).take(visible) {
            let (label, value, ours) = self.media.knob(*knob, state);
            let (y, chosen) = (top + (i - first) as i32 * (h + gap), i == sel);
            if chosen {
                pocket_ui::kit::selection(c, left, y, right - left, h);
            }
            let (ink, quiet) = if chosen { (pal().ink, pal().label_dust) } else { (pal().text, pal().dust) };
            let base = y + h / 2 + type_scale::mid(36);
            let half = (right - left) / 2 - 2 * NU_BTN_PAD;
            let label = self.text.fit(Face::Body, 36, label, half);
            self.text.draw(c, Face::Body, 36, left + NU_BTN_PAD, base, ink, &label);
            let end = right - NU_BTN_PAD;
            if ours {
                let value = self.text.fit(Face::Body, 36, &value, half);
                self.text.draw_right(c, Face::Body, 36, end, base, quiet, &value);
            } else {
                self.text.literal(|text| {
                    let value = text.fit(Face::Body, 36, &value, half);
                    text.draw_right(c, Face::Body, 36, end, base, quiet, &value);
                });
            }
        }
    }
}

/// The player of a snapshot: a title stopped at one place.
struct Still;

impl Player for Still {
    fn load(&mut self, _: Load) -> std::io::Result<()> {
        Ok(())
    }
    fn send(&mut self, _: Command) {}
    fn state(&self) -> Option<State> {
        let (pos_us, dur_us) = (83_000_000, Some(214_000_000));
        Some(State { item: 1, phase: Phase::Paused, pos_us, at_mono_ns: 0, dur_us, audio: vec![], subs: vec![], audio_now: None, sub_now: None })
    }
}

fn desk_hints(kind: Kind, plays: bool) -> [(&'static str, &'static str); 5] {
    let play = if plays { "Pause" } else { PLAY };
    match kind {
        Kind::Video => [("A", play), ("B", "Back"), ("L1/R1", "Episode"), ("Y", "Picture"), ("X", "More")],
        Kind::Music => [("A", play), ("B", "Back"), ("L1/R1", "Track"), ("SELECT", "Screen off"), ("X", "More")],
    }
}

/// The cover of the song in the middle of `area`, or the painted record.
fn paint_cover(c: &mut Canvas, pictures: &mut Pictures, (title, part): (usize, usize), (x, y, w, h): (i32, i32, i32, i32)) {
    let most = (c.h * COVER / 8).min(h - 2 * pocket_ui::kit::chrome(16, c.h)).min(w);
    if most < c.h / 16 {
        return;
    }
    let middle = |pw: i32, ph: i32| (x + (w - pw) / 2, y + (h - ph) / 2, pw, ph);
    let Some(image) = pictures.large_cover(title, part, most) else { return paint_tile(c, middle(most, most), true) };
    let (px, py, pw, ph) = middle(image.w as i32, image.h as i32);
    c.blit_scaled(image, px, py, pw, ph);
}

/// The songs that lie in no folder have no album's name.
fn album_name(t: &Title) -> String {
    if t.name.is_empty() { "Songs without an album".into() } else { t.name.clone() }
}

/// The picture of a title that has none: a frame of film, or a record.
fn paint_tile(c: &mut Canvas, (x, y, w, h): (i32, i32, i32, i32), music: bool) {
    c.rect(x, y, w, h, pal().void);
    if music {
        let (cx, cy, r) = (x + w / 2, y + h / 2, h * 2 / 5);
        pocket_ui::retro::disc(c, cx, cy, r, pal().keycap);
        pocket_ui::retro::disc(c, cx, cy, (r * 2 / 5).max(2), pal().amber);
        pocket_ui::retro::disc(c, cx, cy, (r / 8).max(1), pal().void);
        return;
    }
    let hole = (h / 9).max(2);
    // As many holes as fit with a gap at both ends, the strip in the middle.
    let holes = (w - hole) / (2 * hole);
    let first = x + (w - (2 * holes - 1) * hole) / 2;
    for at in (0..holes).map(|n| first + 2 * n * hole) {
        c.rect(at, y + hole / 2, hole, hole, pal().keycap);
        c.rect(at, y + h - hole / 2 - hole, hole, hole, pal().keycap);
    }
    let s = h / 5;
    let rows: Vec<_> = (-s..=s).map(|dy| (x + w / 2 - s / 2, y + h / 2 + dy, (2 * (s - dy.abs())).max(1), 1)).collect();
    c.fill_rects(&rows, pal().amber);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(rel: &str) -> Part {
        Part { rel: rel.into(), title: rel.into(), size: 1, season: None, subs: vec![] }
    }

    fn title(shape: Shape, name: &str, parts: &[&str]) -> Title {
        Title { shape, on: 0, rel: name.into(), name: name.into(), cover: None, parts: parts.iter().map(|p| part(p)).collect() }
    }

    fn page() -> Page {
        let mut p = Page::default();
        let films = vec![title(Shape::Film, "Boats", &["Boats.mkv"]), title(Shape::Series, "Trains", &["1", "2", "3"])];
        p.arrived(Kind::Video, Shelf::Here(Library { titles: films, ..Library::default() }));
        p.arrived(Kind::Music, Shelf::Here(Library { titles: vec![title(Shape::Album, "Rain", &["a", "b"])], ..Library::default() }));
        p
    }

    fn state(phase: Phase) -> State {
        State { item: 1, phase, pos_us: 0, at_mono_ns: 0, dur_us: Some(1), audio: vec![], subs: vec![], audio_now: None, sub_now: None }
    }

    #[test]
    fn a_film_plays_and_a_series_opens_and_b_goes_back_one_step() {
        let mut p = page();
        assert_eq!(p.press(CONFIRM), Out::Play { title: 0, part: 0 });
        p.press(Button::Down);
        assert_eq!((p.press(CONFIRM), p.at), (Out::None, Where::Parts));
        p.press(Button::Down);
        assert_eq!(p.press(CONFIRM), Out::Play { title: 1, part: 1 });
        p.press(Button::North);
        assert_eq!((p.press(CANCEL), p.at, p.part), (Out::None, Where::Parts, 1), "the menu goes back to the episodes");
        assert_eq!((p.press(CANCEL), p.at), (Out::None, Where::Titles));
        p.press(Button::R1);
        assert_eq!((p.tab, p.rows()), (Tab::Music, 1));
        assert_eq!(p.press(CANCEL), Out::Close);
    }

    #[test]
    fn every_state_of_a_folder_says_something() {
        for shelf in [Shelf::Reading, Shelf::NoCard, Shelf::Fault(Fault::Unreadable), Shelf::Fault(Fault::Repair), Shelf::Here(Library::default())] {
            for (tab, kind) in [(Tab::Videos, Kind::Video), (Tab::Music, Kind::Music)] {
                let mut p = Page { tab, ..Page::default() };
                let again = matches!(shelf, Shelf::NoCard | Shelf::Fault(_));
                let copy = match &shelf {
                    Shelf::Reading => Shelf::Reading,
                    Shelf::NoCard => Shelf::NoCard,
                    Shelf::Fault(f) => Shelf::Fault(*f),
                    _ => Shelf::Here(Library::default()),
                };
                p.arrived(kind, copy);
                assert!(p.empty().is_some_and(|(head, _)| !head.is_empty()), "{shelf:?}");
                assert_eq!(p.press(CONFIRM), if again { Out::Read } else { Out::None }, "{shelf:?}");
                assert_eq!(p.press(Button::Down), Out::None);
            }
        }
        let mut two = page();
        two.arrived(Kind::Video, Shelf::Two(vec!["Videos".into(), "videos".into()]));
        two.press(Button::Down);
        assert_eq!((two.empty(), two.press(CONFIRM)), (None, Out::Choose(Kind::Video, "videos".into())));
    }

    #[test]
    fn a_smaller_library_keeps_the_cursor_inside() {
        let mut p = page();
        p.press(Button::Down);
        p.press(CONFIRM);
        p.arrived(Kind::Video, Shelf::Here(Library { titles: vec![title(Shape::Film, "Boats", &["Boats.mkv"])], ..Library::default() }));
        assert_eq!((p.at, p.sel(), p.press(CONFIRM)), (Where::Titles, 0, Out::Play { title: 0, part: 0 }));
    }

    #[test]
    fn what_cannot_be_undone_asks_twice() {
        let mut p = page();
        p.places = Some(Places::Unclear(vec![]));
        assert!(p.foot().1, "a history that needs a repair says so");
        p.press(Button::North);
        p.press(Button::Down);
        assert_eq!((p.press(CONFIRM), p.armed), (Out::None, true));
        p.press(Button::Up);
        p.press(Button::Down);
        assert_eq!(p.press(CONFIRM), Out::None, "another key takes it back");
        assert_eq!(p.press(CONFIRM), Out::Settle(Choice::Repair(Repair::Fresh, 0)));
    }

    #[test]
    fn the_next_episode_counts_down_starts_once_and_asks_after_three() {
        let mut r = Run::new(0, 6, 0).unwrap();
        assert_eq!(r.over(Kind::Video, 0), After::Wait, "still opening");
        let mut now = 1_000;
        for part in 1..=3 {
            r.opening = false;
            (r.ended, r.between) = (None, None);
            assert_eq!(r.over(Kind::Video, now), After::Wait);
            assert_eq!(r.over(Kind::Video, now + 9_999), After::Wait);
            assert_eq!(r.over(Kind::Video, now + 10_000), After::Play(part));
            r.opening = true;
            assert_eq!(r.over(Kind::Video, now + 30_000), After::Wait, "asked for once");
            now += 60_000;
        }
        r.opening = false;
        (r.ended, r.between) = (None, None);
        assert_eq!((r.over(Kind::Video, now), r.over(Kind::Video, now + 600_000)), (After::Wait, After::Wait));
        assert_eq!((r.between, r.go(true)), (Some(Between::Ask), Some(4)), "a key goes on");
    }

    /// B, or a step to another list, gives up a file that is still being opened. The cursor may move meanwhile.
    #[test]
    fn leaving_gives_up_an_opening() {
        let mut ui = MediaUi::default();
        let answer = |opens| Event::Opened(0, opens, Err(Fault::Unreadable));
        for leave in [CANCEL, Button::R1, Button::North] {
            (ui.open, ui.page) = (true, page());
            assert!(matches!(ui.press(CONFIRM), Out::Play { title: 0, part: 0 }));
            ui.run = Run::new(0, 1, 0);
            let late = ui.opening();
            ui.press(Button::Down);
            assert!(ui.takes(&answer(late)) && ui.run.is_some());
            ui.press(leave);
            assert!(!ui.takes(&answer(late)) && ui.run.is_none(), "{leave:?}");
        }
    }

    /// The answer to "Continue at 12:31?" still finds its file; B there lets go of it.
    #[test]
    fn the_question_where_to_start_keeps_its_file_until_b() {
        for (key, there) in [(CONFIRM, true), (CANCEL, false)] {
            let mut ui = MediaUi::default();
            (ui.open, ui.page, ui.run) = (true, page(), Run::new(0, 1, 0));
            ui.page.at = Where::Ask;
            let out = ui.press(key);
            assert_eq!(matches!(out, Out::From(true)), there);
            assert_eq!(ui.run.is_some(), there);
        }
    }

    #[test]
    fn chapters_go_by_l2_and_r2_and_a_second_into_one_means_the_one_before() {
        let chapter = |i, at_us, title: &str| Chapter { i, at_us, title: title.into() };
        let mut now = Now { kind: Kind::Video, name: "Night".into(), item: 1, desk: Desk::new(Look::Whole, 0), bar: Area::new(0, 0, 0, 0), ended: false, unsaved: false, note: None, chapters: vec![chapter(0, 0, "a"), chapter(1, 15_000_000, "b"), chapter(2, 30_000_000, "c")], chapters_from: None };
        let s = |s: f64| (s * 1e6) as u64;
        assert_eq!([now.chapter(s(0.0)), now.chapter(s(15.0)), now.chapter(s(44.0))], [Some(0), Some(1), Some(2)]);
        assert_eq!([now.chapter_step(s(3.0), true), now.chapter_step(s(31.0), true)], [Some(s(15.0)), None], "after the last there is none");
        assert_eq!([now.chapter_step(s(22.0), false), now.chapter_step(s(16.0), false), now.chapter_step(s(1.0), false)], [Some(s(15.0)), Some(0), Some(0)]);
        now.chapters.clear();
        assert_eq!([now.chapter_step(s(3.0), true), now.chapter_step(s(3.0), false)], [None, None]);
    }

    #[test]
    fn a_film_and_the_last_track_end_in_the_library() {
        let mut film = Run { opening: false, ..Run::new(0, 1, 0).unwrap() };
        assert_eq!(film.over(Kind::Video, 0), After::Leave);
        let mut album = Run { opening: false, ..Run::new(0, 2, 0).unwrap() };
        assert_eq!((album.over(Kind::Music, 0), album.over(Kind::Music, 0)), (After::Play(1), After::Leave));
        album.list.repeat = Repeat::All;
        assert_eq!(album.over(Kind::Music, 0), After::Play(0));
    }

    #[test]
    fn the_pictures_in_memory_stay_few_and_the_ones_seen_stay() {
        let mut p = Pictures::default();
        for i in 0..pictures::IN_MEMORY {
            p.arrived((Kind::Video, i, None), None);
        }
        assert!(p.get((Kind::Video, 0, None)).is_some());
        p.arrived((Kind::Music, 0, None), None);
        assert_eq!((p.shown.len(), p.get((Kind::Video, 0, None)).is_some(), p.get((Kind::Video, 1, None)).is_some()), (pictures::IN_MEMORY, true, false));
    }

    #[test]
    fn a_song_without_a_cover_of_its_own_shows_the_albums() {
        let picture = |w| Some(pocket_ui::image::Image { w, h: 1, px: vec![0; w as usize] });
        let mut p = Pictures::default();
        p.arrived((Kind::Music, 0, None), picture(3));
        p.arrived((Kind::Music, 0, Some(1)), picture(5));
        p.arrived((Kind::Music, 0, Some(2)), None);
        p.arrived((Kind::Video, 1, None), picture(7));
        let wide = |title, part| p.cover(title, part).map(|c| c.1.w);
        assert_eq!((wide(0, 1), wide(0, 2), wide(0, 9), wide(1, 0)), (Some(5), Some(3), Some(3), None));
    }

    #[test]
    fn a_poster_is_the_cards_and_an_episode_shows_itself() {
        let mut show = title(Shape::Series, "Show", &["Show/1.mkv", "Show/2.mkv"]);
        show.cover = Some("Show/poster.jpg".into());
        let mut album = title(Shape::Album, "Rain", &["Rain/1.mp3"]);
        album.cover = Some("Rain/cover.jpg".into());
        let l = Library { roots: vec![pocket_ui::pocket_media::library::Root::default()], titles: vec![show, album], ..Library::default() };
        let of = |t, p| wants(&l, Kind::Video, t, p).unwrap().files;
        let file = |rel: &str, poster| (rel.to_string(), poster);
        assert_eq!(of(0, None), [file("Show/poster.jpg", true), file("Show/1.mkv", false)]);
        assert_eq!(of(0, Some(1)), [file("Show/2.mkv", false)]);
        assert_eq!(of(1, Some(0)), [file("Rain/cover.jpg", true), file("Rain/1.mp3", false)]);
        assert_eq!(wants(&l, Kind::Video, 5, None), None);
    }

    /// Both styles, both sizes, all languages, on every handheld's screen: the way to shuffle, repeat, sound and subtitles stays.
    #[test]
    fn the_desk_always_shows_the_way_to_its_menu() {
        use pocket_ui::font_style::{self, FontStyle, RetroLetters};
        let _lead = pocket_ui::kit::lead_ranks(desk::LEAD);
        let (mut missing, mut few) = (Vec::new(), Vec::new());
        for panel in [(640, 480), (720, 720), (1024, 768), (1240, 1080), (1280, 720), (1920, 1080)] {
            let logical = pocket_ui::scaled_layout::logical_size_for(panel, false);
            pocket_ui::scaled_layout::set_step(logical, panel);
            for (style, letters) in [(FontStyle::Barlow, RetroLetters::Departure), (FontStyle::Retro, RetroLetters::Departure), (FontStyle::Retro, RetroLetters::Pixelify)] {
                let _style = font_style::for_this_thread(style, letters);
                let mut text = pocket_ui::text::Text::new();
                for size in [type_scale::TextSize::Normal, type_scale::TextSize::Large] {
                    type_scale::set(size);
                    for lang in pocket_ui::i18n::Lang::ALL {
                        let _lang = pocket_ui::i18n::for_this_thread(lang);
                        for (kind, plays) in [(Kind::Music, true), (Kind::Music, false), (Kind::Video, true), (Kind::Video, false)] {
                            let shown = pocket_ui::kit::shown_hints(&mut text, (logical.0 as i32, logical.1 as i32), &desk_hints(kind, plays));
                            let case = format!("{panel:?} {style:?} {letters:?} {size:?} {lang:?} {kind:?}: {shown:?}");
                            if !["A", "B", "X"].iter().all(|k| shown.iter().any(|h| h.0 == *k)) {
                                missing.push(case);
                            } else if shown.len() < 4 {
                                few.push(case);
                            }
                        }
                    }
                }
            }
        }
        type_scale::set(type_scale::TextSize::Normal);
        assert!(missing.is_empty(), "{}", missing.join("\n"));
        println!("three only:\n{}", few.join("\n"));
    }

    /// A cover is a square of well over the size it is kept in on every screen, with nothing cut off, and stands there again when the
    /// screen comes back.
    #[test]
    fn the_cover_is_large_and_still_there_after_the_dark() {
        let image = pocket_ui::image::Image { w: 240, h: 240, px: (0..240 * 240).map(|i| 0x40_0000 + (i % 240) * 0x100 + i / 240).collect() };
        for panel in [(640, 480), (720, 720), (1024, 768), (1240, 1080), (1280, 720), (1920, 1080)] {
            let (w, h) = pocket_ui::scaled_layout::logical_size_for(panel, false);
            let mut p = Pictures::default();
            p.arrived((Kind::Music, 0, Some(1)), Some(image.clone()));
            let room = (40, h as i32 / 8, w as i32 - 80, h as i32 / 2);
            let painted = |p: &mut Pictures, part| {
                let mut px = vec![0; (w * h) as usize];
                paint_cover(&mut Canvas::new(&mut px, w, h), p, (0, part), room);
                px
            };
            let first = painted(&mut p, 1);
            let at: Vec<(i32, i32)> = first.iter().enumerate().filter(|(_, p)| **p & 0xff_0000 == 0x40_0000).map(|(i, _)| (i as i32 % w as i32, i as i32 / w as i32)).collect();
            let (left, right) = (at.iter().map(|a| a.0).min().unwrap(), at.iter().map(|a| a.0).max().unwrap());
            let (top, bottom) = (at[0].1, at[at.len() - 1].1);
            let side = right - left + 1;
            assert!((bottom - top + 1 - side).abs() <= 1 && side >= h as i32 * 36 / 100, "{panel:?}: {side} of {h}");
            assert!(top >= room.1 && bottom < room.1 + room.3, "{panel:?}: {top} to {bottom}");
            // No steps: neighbours in the picture are neighbours on the screen.
            let row = &first[((top + side / 2) * w as i32) as usize..][left as usize..=right as usize];
            assert!(row.windows(2).all(|n| (n[1] >> 8 & 0xff).wrapping_sub(n[0] >> 8 & 0xff) <= (240 / side as u32) + 2), "{panel:?}");
            assert!(painted(&mut p, 2) != first, "a song without one of its own shows the record");
            assert!(painted(&mut p, 1) == first, "{panel:?}");
        }
    }

    #[test]
    fn the_album_stands_in_for_a_song_without_a_cover_however_many_were_looked_at() {
        let one = |w| Some(pocket_ui::image::Image { w, h: 1, px: vec![0; w as usize] });
        let mut p = Pictures::default();
        p.arrived((Kind::Music, 0, None), one(9));
        for song in 0..2 * pictures::IN_MEMORY {
            p.arrived((Kind::Music, 0, Some(song)), one(1));
            p.get((Kind::Music, 0, Some(song)));
        }
        assert_eq!(p.cover(0, 99).map(|c| c.1.w), Some(9));
        assert_eq!(p.shown.len(), pictures::IN_MEMORY);
    }

    #[test]
    fn the_desks_menu_has_only_what_can_be_changed() {
        let mut s = state(Phase::Playing);
        assert_eq!((knobs(Kind::Video, &s), knobs(Kind::Music, &s)), (vec![], vec![Knob::Shuffle, Knob::Repeat]));
        let track = |id| desk::Track { id, ..Default::default() };
        (s.audio, s.subs) = (vec![track(1), track(2)], vec![track(7)]);
        assert_eq!(knobs(Kind::Video, &s), [Knob::Sound, Knob::Subtitles]);
        s.sub_now = Some(7);
        assert_eq!(knobs(Kind::Video, &s).last(), Some(&Knob::Timing));
        assert_eq!((track_step(&[1, 2], Some(2), false, true), track_step(&[1, 2], Some(1), false, false)), (Some(1), Some(2)));
        assert_eq!((track_step(&[7], None, true, true), track_step(&[7], Some(7), true, true)), (Some(7), None), "off is one of them");
        assert_eq!(track_step(&[], None, false, true), None);
    }

    // ---- a visit with a backend of its own -----------------------------------------------------------------------

    /// The sessions take the menus' sounds away for the whole process: one test at a time.
    static ONE: Mutex<()> = Mutex::new(());

    /// What the backend was asked and given.
    #[derive(Default)]
    struct Log {
        /// Each title: the player, what `Load` said, and the bytes the player can read of it.
        loads: Vec<(u64, u64, u64, Vec<u8>, Option<Vec<u8>>)>,
        queues: Vec<Queue>,
        sent: Vec<(u64, Command)>,
        pictures: Vec<(bool, Vec<u8>)>,
        configured: Vec<(u64, Action)>,
        entered: u32,
        /// How often the films were read.
        lists: u32,
        dropped: u32,
        refuse: bool,
        /// The system took the folder back.
        revoked: bool,
        /// The silence each title came after.
        wishes: Vec<u64>,
        /// The player stands still.
        paused: bool,
        /// A title is still being opened.
        opening: bool,
    }

    /// Every file is a part of one larger one, as Android may grant it.
    struct Bits {
        dir: std::path::PathBuf,
        parts: Vec<(&'static str, u64, u64)>,
        log: Arc<Mutex<Log>>,
        mode: Mode,
    }

    const FILES: [(&str, &str); 6] = [("Boats.mkv", "a film about boats"), ("Boats.srt", "1\n00:00:04,000 --> 00:00:05,000\nGrüße\n"), ("Boats.jpg", "a poster"), ("Trains/E1.mkv", "the first train"), ("Trains/E2.mkv", "the second train"), ("Zoo.mkv", "animals")];

    fn bytes(s: &Span) -> Vec<u8> {
        let mut out = Vec::new();
        std::io::Read::read_to_end(&mut s.reader(), &mut out).unwrap();
        out
    }

    impl Files for Bits {
        fn may_read(&self, kind: Kind) -> bool {
            kind == Kind::Music || !self.log.lock().unwrap().revoked
        }
        fn list(&self, kind: Kind, _: Option<&str>, _: &dyn Fn() -> bool) -> Result<Scan, Fault> {
            let mut l = pocket_ui::pocket_media::library::Listing::new("card".into(), self.dir.clone());
            if kind == Kind::Music {
                return Ok(Scan::ChooseFolder);
            }
            self.log.lock().unwrap().lists += 1;
            for (rel, _, len) in &self.parts {
                l.file(kind, rel, *len);
            }
            Ok(Scan::Found(vec![l]))
        }
        fn open(&self, _: Kind, _: &pocket_ui::pocket_media::library::Root, rel: &str, _: &dyn Fn() -> bool) -> Result<Span, Fault> {
            if self.log.lock().unwrap().revoked {
                return Err(Fault::Permission);
            }
            let (_, at, len) = self.parts.iter().find(|p| p.0 == rel).ok_or(Fault::Gone)?;
            Span::part(std::fs::File::open(self.dir.join("all")).unwrap(), *at, *len)
        }
    }

    struct Seen(Arc<Mutex<Log>>);

    impl Source for Seen {
        fn engine(&self) -> String {
            "test".into()
        }
        fn picture(&self, ask: pictures::Ask, _: &dyn Fn() -> bool) -> std::io::Result<Option<Picture>> {
            self.0.lock().unwrap().pictures.push((ask.poster, bytes(&ask.file)));
            Ok(None)
        }
    }

    struct Plays(u64, Arc<Mutex<Log>>, Option<u64>);

    impl Player for Plays {
        fn load(&mut self, l: Load) -> std::io::Result<()> {
            let mut log = self.1.lock().unwrap();
            if log.refuse {
                return Err(std::io::ErrorKind::Other.into());
            }
            log.loads.push((self.0, l.item, l.at_ms, bytes(&l.file), l.subtitles.as_ref().map(bytes)));
            log.paused = false;
            self.2 = Some(l.item);
            Ok(())
        }
        fn load_wished(&mut self, l: Load, wish: u64) -> std::io::Result<()> {
            self.1.lock().unwrap().wishes.push(wish);
            self.load(l)
        }
        fn send(&mut self, c: Command) {
            let mut log = self.1.lock().unwrap();
            log.paused = c == Command::Pause || c != Command::Play && log.paused;
            log.sent.push((self.0, c));
        }
        fn state(&self) -> Option<State> {
            let log = self.1.lock().unwrap();
            let phase = if log.opening { Phase::Opening } else if log.paused { Phase::Paused } else { Phase::Playing };
            drop(log);
            self.2.map(|item| State { item, ..state(phase) })
        }
    }

    impl Drop for Plays {
        fn drop(&mut self) {
            self.1.lock().unwrap().dropped += 1;
        }
    }

    impl Playback for Seen {
        fn player(&self, sid: u64, queue: Queue, _: Notify) -> Result<Box<dyn Player>, Fault> {
            self.0.lock().unwrap().queues.push(queue);
            Ok(Box::new(Plays(sid, self.0.clone(), None)))
        }
    }

    impl Backend for Bits {
        fn mode(&self) -> Mode {
            self.mode
        }
        fn available(&self) -> bool {
            true
        }
        fn configure(&self, request: u64, action: Action, _: Notify) -> Result<(), Fault> {
            self.log.lock().unwrap().configured.push((request, action));
            Ok(())
        }
        fn enter(&self, _: Paths, _: &dyn Fn() -> bool) -> Result<Ports, Fault> {
            self.log.lock().unwrap().entered += 1;
            let files = Bits { dir: self.dir.clone(), parts: self.parts.clone(), log: self.log.clone(), mode: self.mode };
            Ok(Ports { files: Arc::new(files), source: Arc::new(Seen(self.log.clone())), playback: Arc::new(Seen(self.log.clone())) })
        }
    }

    struct Visit {
        ui: MediaUi,
        rx: mpsc::Receiver<Event>,
        tx: mpsc::Sender<Event>,
        log: Arc<Mutex<Log>>,
        backend: Arc<Bits>,
        dir: tempfile::TempDir,
        _one: std::sync::MutexGuard<'static, ()>,
    }

    impl Visit {
        fn new(mode: Mode) -> Visit {
            let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
            let dir = tempfile::tempdir().unwrap();
            let (mut all, mut parts) = (b"something else".to_vec(), Vec::new());
            for (rel, text) in FILES {
                parts.push((rel, all.len() as u64, text.len() as u64));
                all.extend(text.as_bytes());
                all.extend(b"####");
            }
            std::fs::write(dir.path().join("all"), all).unwrap();
            let log = Arc::new(Mutex::new(Log::default()));
            let backend = Arc::new(Bits { dir: dir.path().into(), parts, log: log.clone(), mode });
            let (tx, rx) = mpsc::channel();
            Visit { ui: MediaUi::default(), rx, tx, log, backend, dir, _one: one }
        }

        fn enter(&mut self) {
            let tx = Mutex::new(self.tx.clone());
            let paths = Paths { data: self.dir.path().into(), es_systems: "none".into() };
            self.ui.enter(self.backend.clone(), paths, Arc::new(move |e| drop(tx.lock().unwrap().send(e))));
        }

        fn until(&mut self, what: &str, done: impl Fn(&MediaUi) -> bool) {
            while !done(&self.ui) {
                let e = self.rx.recv_timeout(Duration::from_secs(20)).unwrap_or_else(|_| panic!("never: {what}"));
                self.ui.event(e);
            }
        }

        fn library(&mut self) {
            self.enter();
            self.until("the films", |ui| ui.page.library().is_some());
        }

        /// The place of a film, as the player's side writes it. Its session has ended.
        fn saved(&self, rel: &str, pos_ms: u64) {
            let root = pocket_ui::pocket_media::library::Root { id: "card".into(), dir: self.dir.path().into() };
            let span = Files::open(&*self.backend, Kind::Video, &root, rel, &|| false).unwrap();
            let item = backend::identify(Kind::Video, &root, rel, &span).unwrap();
            let mut s = Store::new(self.dir.path()).begin(|| false).unwrap();
            let note = pocket_ui::pocket_media::journal::Note { item, pos_ms, dur_ms: 45_000, done: false, audio: String::new(), sub: String::new(), at: 0 };
            s.store(note, pocket_ui::pocket_media::journal::Why::End, Instant::now()).unwrap();
            assert!(s.finish(Instant::now()));
        }

        fn signal(&mut self, s: Signal) {
            self.ui.event(Event::Backend(s));
        }

        fn tag(&self) -> Tag {
            Tag { sid: self.ui.sids, item: self.ui.items, gen: 1, n: 1 }
        }

        fn quits(&self) -> Vec<u64> {
            self.log.lock().unwrap().sent.iter().filter(|s| s.1 == Command::Quit).map(|s| s.0).collect()
        }
    }

    /// A film plays on `output` with the setting as `on`, and then the lid closes on it.
    #[cfg(target_os = "linux")]
    fn asleep(on: bool, output: (RouteKind, &str), case: &str, before_lid: impl FnOnce(&mut Visit)) -> Visit {
        let mut v = Visit::new(Mode::Addon);
        v.library();
        v.until("the places", |ui| ui.ready());
        if on {
            // The menu's last row.
            for b in [Button::North, Button::Up, CONFIRM, CANCEL] {
                v.ui.input(b);
            }
            assert!(v.ui.settings.resume_after_sleep && v.ui.save, "{case}: kept for the next time");
        }
        v.log.lock().unwrap().opening = case == "still opening";
        v.ui.input(CONFIRM);
        v.until("the film", |ui| ui.now.is_some());
        v.ui.go_on(true, (output.0, output.1.into()), 0);
        before_lid(&mut v);
        // The lid, and what the film's process does about it.
        pocket_ui::pocket_media_host::quiet::now("a test");
        {
            let mut log = v.log.lock().unwrap();
            (log.paused, log.opening) = (true, false);
        }
        v
    }

    /// How often it was asked to go on, after the device has been up on `output` from `from` for `ms`.
    #[cfg(target_os = "linux")]
    fn up_for(v: &mut Visit, output: (RouteKind, &str), from: u64, ms: u64) -> usize {
        v.ui.go_on(true, (output.0, output.1.into()), from);
        v.ui.go_on(true, (output.0, output.1.into()), from + ms);
        v.log.lock().unwrap().sent.iter().filter(|s| s.1 == Command::Play).count()
    }

    /// The lid closes on what plays. Set in the X menu, it goes on once the device has been up for a moment. Without the
    /// setting, after a pause of one's own, before it was ever heard, or after its headphones were pulled, it stays.
    #[test]
    #[cfg(target_os = "linux")]
    fn what_played_goes_on_after_sleep_only_where_that_is_wanted() {
        let speaker = (RouteKind::Speaker, "speaker");
        for (case, goes_on) in [("it played", true), ("the setting is off", false), ("paused by hand", false), ("still opening", false), ("the headphones were pulled and put back", false)] {
            let mut v = asleep(case != "the setting is off", speaker, case, |v| match case {
                "paused by hand" => v.ui.act(Act::Send(Command::Pause)),
                "the headphones were pulled and put back" => pocket_ui::pocket_media_host::quiet::headphones_gone(),
                _ => {}
            });
            v.ui.go_on(false, (speaker.0, speaker.1.into()), 0);
            v.ui.go_on(false, (speaker.0, speaker.1.into()), 60_000);
            assert_eq!(up_for(&mut v, speaker, 60_000, UP_MS - 1), 0, "{case}: not with the lid closed, nor right as it opens");
            assert_eq!(up_for(&mut v, speaker, 60_000, UP_MS), usize::from(goes_on), "{case}");
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn it_goes_on_only_on_the_output_it_went_to_sleep_with() {
        use RouteKind::{BluetoothHeadphones as Bt, ExternalDisplay as Tv, Speaker, WiredHeadphones as Wired};
        for (before, after, goes_on) in [
            ((Wired, "jack"), (Wired, "jack"), true),
            ((Bt, "headset"), (Bt, "headset"), !pocket_ui::paperplane::host()),
            ((Bt, "headset"), (Bt, "a speaker"), false),
            ((Bt, "headset"), (Tv, "tv"), false),
            ((Speaker, "speaker"), (Wired, "jack"), false),
            ((Wired, "jack"), (Speaker, "speaker"), false),
        ] {
            let mut v = asleep(true, before, "", |_| {});
            assert_eq!(up_for(&mut v, after, 0, UP_MS), usize::from(goes_on), "{before:?} to {after:?}");
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn the_wish_to_go_on_lapses_a_few_seconds_after_waking() {
        let (headset, speaker) = ((RouteKind::BluetoothHeadphones, "headset"), (RouteKind::Speaker, "speaker"));
        let mut v = asleep(true, speaker, "", |_| {});
        assert_eq!(up_for(&mut v, headset, 0, LAPSES_MS), 0);
        assert_eq!(up_for(&mut v, speaker, LAPSES_MS, UP_MS), 0, "the same output again, but too late");
        // Within the time the output may take a moment to come back.
        drop(v);
        let mut v = asleep(true, speaker, "", |_| {});
        assert_eq!(up_for(&mut v, headset, 0, UP_MS), 0);
        assert_eq!(up_for(&mut v, speaker, 0, LAPSES_MS - 1), 1);
    }

    /// A film inside a larger file: what tells it apart, the picture and the player see its bytes and no others, the
    /// subtitles are its own, and it starts where it stopped, also when that takes longer to read than A to press.
    #[test]
    fn the_same_bytes_reach_the_picture_and_the_player_and_the_place_is_waited_for() {
        let mut v = Visit::new(Mode::Addon);
        v.saved("Boats.mkv", 23_000);
        let held = Store::new(v.dir.path()).stopped(|| ()).unwrap();
        v.library();
        let want = wants(v.ui.page.library().unwrap(), Kind::Video, 0, None).unwrap();
        v.ui.ask_pictures(vec![((Kind::Video, 0, None), want)]);
        v.until("the picture", |ui| !ui.pictures.shown.is_empty());
        assert_eq!(v.log.lock().unwrap().pictures, [(true, b"a poster".to_vec()), (false, b"a film about boats".to_vec())]);
        v.ui.input(CONFIRM);
        assert_eq!((v.ui.waits, v.ui.page.foot().0.as_str()), (Some((0, 0)), "One moment…"));
        assert!(v.log.lock().unwrap().queues.is_empty(), "no player before it is certain");
        drop(held);
        v.until("the film", |ui| ui.now.is_some());
        let log = v.log.lock().unwrap();
        assert_eq!(log.loads, [(1, 1, 23_000, FILES[0].1.into(), Some(FILES[1].1.into()))]);
        assert_eq!((log.queues[0].first, log.queues[0].title.rel.as_str(), log.queues[0].root.id.as_str(), log.entered), (0, "Boats.mkv", "card", 1));
        assert!(v.ui.now.as_ref().is_some_and(|n| !n.unsaved));
    }

    #[test]
    fn a_film_has_a_window_until_its_player_has_ended() {
        let mut v = Visit::new(Mode::Addon);
        v.library();
        v.until("the places", |ui| ui.ready());
        assert!(!v.ui.film_window());
        v.ui.input(CONFIRM);
        v.until("the film", |ui| ui.now.is_some());
        assert!(v.ui.film_window());
        v.ui.input(CANCEL);
        assert!(v.ui.now.is_none() && v.ui.film_window(), "it still ends");
        v.signal(Signal::Closed { sid: 1, durable: true });
        assert!(!v.ui.film_window());
    }

    /// Two titles chosen one after the other: only the second plays. B ends it, and the next start waits until the player
    /// is really gone, then goes on at the place that one saved. Its late last word counts after the page was left too.
    #[test]
    fn a_player_that_ends_is_waited_for_and_its_last_place_is_the_one_offered() {
        let mut v = Visit::new(Mode::Addon);
        v.library();
        v.until("the places", |ui| ui.ready());
        v.ui.input(CONFIRM);
        let first = v.ui.let_go.clone();
        v.ui.input(Button::Up);
        v.ui.input(CONFIRM);
        assert!(first.load(Ordering::Relaxed), "the first opening is told to stop");
        v.until("the zoo", |ui| ui.now.is_some());
        while let Ok(e) = v.rx.recv_timeout(Duration::from_millis(200)) {
            v.ui.event(e);
        }
        assert_eq!(v.log.lock().unwrap().loads.iter().map(|l| (l.0, l.3.clone())).collect::<Vec<_>>(), [(1, b"animals".to_vec())]);
        assert!(!pocket_ui::ui_sound::play_over_game(pocket_ui::ui_sound::Sound::Shutter, Default::default()), "no sound of ours over the film");
        v.ui.input(CANCEL);
        assert_eq!((v.quits(), v.ui.now.is_none(), v.ui.player.is_some()), (vec![1], true, true));
        v.ui.input(CONFIRM);
        assert!(v.ui.waits.is_some() && v.log.lock().unwrap().queues.len() == 1, "the first player still ends");
        // The page is left and opened again before the player is gone.
        v.ui.close();
        v.library();
        v.ui.input(CONFIRM);
        assert_eq!(v.log.lock().unwrap().queues.len(), 1);
        v.saved("Zoo.mkv", 31_000);
        v.signal(Signal::Closed { sid: 7, durable: true });
        assert!(v.ui.session.is_some(), "another one's end is not its end");
        v.signal(Signal::Closed { sid: 1, durable: true });
        assert_eq!((v.ui.session.is_none(), v.log.lock().unwrap().dropped), (true, 1));
        v.until("the zoo again", |ui| ui.now.is_some());
        assert_eq!(v.log.lock().unwrap().loads.last().map(|l| (l.0, l.2)), Some((2, 31_000)));
        // Whatever is still said of the first one doesn't touch the second.
        for s in [Signal::Closed { sid: 1, durable: false }, Signal::Failed(Tag { sid: 1, ..v.tag() }, Fault::Playback), Signal::Ended(Tag { sid: 1, ..v.tag() }), Signal::Ended(Tag { item: 1, ..v.tag() })] {
            v.signal(s);
        }
        assert!(v.ui.now.as_ref().is_some_and(|n| !n.ended) && v.ui.page.message.is_none());
        // Left while it plays, and gone after that.
        v.ui.close();
        assert_eq!(v.quits(), [1, 2]);
        v.signal(Signal::Closed { sid: 2, durable: true });
        assert!(v.ui.session.is_none() && v.ui.player.is_none());
    }

    /// The question where to start is about the film it was asked for, and "From the start" is the start.
    #[test]
    fn the_question_keeps_its_own_place() {
        for (down, at) in [(false, 12_000), (true, 0)] {
            let mut v = Visit::new(Mode::Addon);
            v.saved("Boats.mkv", 12_000);
            // The file was touched since: it isn't certain.
            std::fs::File::options().write(true).open(v.dir.path().join("all")).unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
            v.library();
            v.ui.input(CONFIRM);
            v.until("the question", |ui| ui.page.at == Where::Ask);
            assert!(v.log.lock().unwrap().queues.is_empty());
            // What is known changes under it.
            v.ui.page.places = Some(Places::Here(View::default()));
            if down {
                v.ui.input(Button::Down);
            }
            v.ui.input(CONFIRM);
            assert_eq!(v.log.lock().unwrap().loads[0].2, at);
        }
    }

    /// The end of an episode leads on to the next one; a failure never does, and says what is wrong. Without saved places
    /// the film plays from its start and the desk says that nothing is saved.
    #[test]
    fn only_an_end_leads_on() {
        for fails in [false, true] {
            let mut v = Visit::new(Mode::Addon);
            v.library();
            v.until("the places", |ui| ui.ready());
            v.ui.page.places = Some(Places::Closed);
            v.ui.input(Button::Down);
            v.ui.input(CONFIRM);
            v.ui.input(CONFIRM);
            v.until("an episode", |ui| ui.now.is_some());
            assert!(v.ui.now.as_ref().is_some_and(|n| n.unsaved));
            let tag = v.tag();
            if fails {
                v.signal(Signal::Failed(tag, Fault::Display));
                assert_eq!((v.ui.now.is_none(), v.quits(), v.ui.page.foot()), (true, vec![1], ("The picture stopped. Please try again.".into(), true)));
                continue;
            }
            v.ui.tick(false);
            assert!(v.ui.run.as_ref().is_some_and(|r| r.between.is_none()));
            v.signal(Signal::Ended(tag));
            v.ui.tick(false);
            assert!(matches!(v.ui.run.as_ref().and_then(|r| r.between), Some(Between::Counting(_))));
            v.ui.input(CONFIRM);
            v.until("the next episode", |ui| ui.now.as_ref().is_some_and(|n| n.item == 2));
            let log = v.log.lock().unwrap();
            assert_eq!((log.queues.len(), log.loads[1].0, log.loads[1].3.as_slice()), (1, 1, FILES[4].1.as_bytes()), "the same player");
        }
    }

    /// The lid closes while the next song is being opened, or right before one follows by itself: it isn't what somebody wished for
    /// after that, and the player hears so. A key pressed later is a new wish.
    #[cfg(target_os = "linux")]
    #[test]
    fn what_was_wished_for_before_a_silence_says_so_however_late_it_is_opened() {
        use pocket_ui::pocket_media_host::quiet;
        let mut v = Visit::new(Mode::Addon);
        v.library();
        v.until("the places", |ui| ui.ready());
        v.ui.input(Button::Down);
        v.ui.input(CONFIRM);
        let before = quiet::last();
        v.ui.input(CONFIRM);
        v.until("the first one", |ui| ui.now.is_some());
        let wishes = |v: &Visit| v.log.lock().unwrap().wishes.clone();
        assert!(wishes(&v)[0] >= before);
        // R1 twice: the next one, and the lid while its file is being opened.
        v.ui.input(Button::R1);
        v.ui.input(Button::R1);
        quiet::now("a test");
        let silence = quiet::last();
        v.until("the second one", |ui| ui.now.as_ref().is_some_and(|n| n.item == 2));
        assert!(wishes(&v)[1] < silence, "{:?} and {silence}", wishes(&v));
        // It ends, and what follows by itself was not wished for either.
        let tag = v.tag();
        v.signal(Signal::Ended(tag));
        v.ui.part(0);
        v.until("the third one", |ui| ui.now.as_ref().is_some_and(|n| n.item == 3));
        assert!(wishes(&v)[2] < silence);
        // Play is a wish, and holds for what follows it.
        v.ui.act(Act::Send(Command::Play));
        v.ui.part(1);
        v.until("the fourth one", |ui| ui.now.as_ref().is_some_and(|n| n.item == 4));
        assert!(wishes(&v)[3] >= silence);
    }

    /// The player is told once that the screen went off and once that it is back, and only while music plays.
    #[test]
    fn music_hears_of_the_dark_screen_and_a_film_does_not() {
        let mut v = Visit::new(Mode::Addon);
        v.library();
        v.until("the places", |ui| ui.ready());
        v.ui.input(CONFIRM);
        v.until("a film", |ui| ui.now.is_some());
        let told = |v: &Visit| v.log.lock().unwrap().sent.iter().filter_map(|(_, c)| if let Command::Dark(on) = c { Some(*on) } else { None }).collect::<Vec<_>>();
        v.ui.darken(true);
        v.ui.darken(false);
        assert!(told(&v).is_empty(), "a film pauses behind a dark screen");
        v.ui.now.as_mut().unwrap().kind = Kind::Music;
        for on in [true, true, false, false, true] {
            v.ui.darken(on);
        }
        assert_eq!(told(&v), [true, false, true]);
    }

    /// A player that takes no title is let go at once, and nothing waits for its end.
    #[test]
    fn a_refused_first_title_leaves_no_player() {
        let mut v = Visit::new(Mode::Addon);
        v.log.lock().unwrap().refuse = true;
        v.library();
        v.ui.input(CONFIRM);
        v.until("the refusal", |ui| ui.page.message.is_some());
        assert!(v.ui.now.is_none() && v.ui.session.is_none() && v.log.lock().unwrap().dropped == 1);
        v.log.lock().unwrap().refuse = false;
        v.ui.input(CONFIRM);
        v.until("the film", |ui| ui.now.is_some());
    }

    /// A player of the system goes on by itself: the app follows its titles, starts no second one, and after its end the
    /// cursor stands on the episode played last.
    #[test]
    fn a_built_in_player_goes_on_alone() {
        let mut v = Visit::new(Mode::BuiltIn);
        v.library();
        v.until("the places", |ui| ui.ready());
        v.ui.input(Button::Down);
        v.ui.input(CONFIRM);
        v.ui.input(CONFIRM);
        v.until("an episode", |ui| ui.now.is_some());
        let tag = v.tag();
        v.signal(Signal::Ended(tag));
        v.ui.tick(false);
        assert!(v.ui.run.as_ref().is_some_and(|r| r.between.is_none() && r.list.now() == 0), "the app counts nothing down");
        v.signal(Signal::Ready(Tag { item: 9, ..tag }));
        assert!(v.ui.now.as_ref().is_some_and(|n| n.item == 9 && !n.ended));
        v.saved("Trains/E2.mkv", 5_000);
        v.signal(Signal::Closed { sid: 1, durable: true });
        assert!(v.ui.now.is_none() && v.ui.page.message.is_none(), "its own end is no fault");
        v.until("the places", |ui| ui.ready());
        assert_eq!((v.ui.page.at, v.ui.page.part, v.log.lock().unwrap().loads.len()), (Where::Parts, 1, 1));
    }

    /// The switch and the folders change with the backend's yes, never with the press, and only for the last request.
    #[test]
    fn a_switch_moves_when_the_backend_says_so() {
        let mut v = Visit::new(Mode::BuiltIn);
        v.library();
        let on = Action::Enable(true);
        v.ui.setup_input(CONFIRM);
        v.ui.setup_input(CONFIRM);
        assert_eq!((v.log.lock().unwrap().configured.clone(), v.ui.settings.on), (vec![(1, on), (2, on)], false));
        let answer = |v: &mut Visit, request, action, result| {
            v.signal(Signal::Configured { request, action, result });
            (v.ui.settings.on, std::mem::take(&mut v.ui.save))
        };
        assert_eq!(answer(&mut v, 1, on, Ok(true)), (false, false), "an earlier request");
        assert_eq!(answer(&mut v, 2, on, Ok(true)), (true, true));
        // Called off: everything stays.
        v.ui.setup_input(CONFIRM);
        assert_eq!(answer(&mut v, 3, Action::Enable(false), Ok(false)), (true, false));
        // The music tab has no folder yet: A asks for one, and a yes reads the folders again.
        v.ui.input(Button::R1);
        v.until("the music tab", |ui| ui.page.empty().is_some_and(|e| e.0 == "Where is your music?"));
        v.ui.input(CONFIRM);
        let read = v.ui.read;
        assert_eq!((answer(&mut v, 4, Action::Pick(Kind::Music), Ok(true)), v.ui.read), ((true, false), read + 1));
        assert_eq!(v.log.lock().unwrap().entered, 1, "once per visit");
        // No way to choose a folder: off again, and it says why.
        v.ui.setup_input(Button::Down);
        v.ui.setup_input(CONFIRM);
        assert_eq!(answer(&mut v, 5, Action::Pick(Kind::Video), Err(Fault::NoPicker)), (false, true));
        assert_eq!(v.ui.setup_said, Some(fault_words(Fault::NoPicker)));
    }

    const FOLDER_ASKED: Option<(&str, &str)> = Some(("Pocket Media may not read this folder any more. Please choose it again.", "Press A to choose a folder."));

    /// Android's settings take the folder back while the app is behind them: back in front, the films are gone at once and A
    /// chooses a folder. As long as it may be read, coming back reads nothing anew and the cursor stays.
    #[test]
    fn a_folder_taken_back_is_asked_for_as_soon_as_the_app_is_in_front() {
        let mut v = Visit::new(Mode::BuiltIn);
        v.library();
        v.until("the places", |ui| ui.ready());
        v.until("the music tab's answer", |ui| matches!(ui.page.music, Shelf::Choose));
        v.ui.input(Button::Down);
        v.ui.input(CONFIRM);
        let before = (v.ui.page.at, v.ui.page.sel());
        assert_eq!(before, (Where::Parts, 1), "in the series");
        v.ui.front();
        assert!(v.rx.recv_timeout(Duration::from_millis(300)).is_err(), "nothing to say");
        assert_eq!(((v.ui.page.at, v.ui.page.sel()), v.log.lock().unwrap().lists), (before, 1), "read once");
        v.log.lock().unwrap().revoked = true;
        v.ui.front();
        v.until("the folder's page", |ui| ui.page.library().is_none());
        assert_eq!((v.ui.page.at, v.ui.page.empty(), v.ui.page.message.is_none()), (Where::Titles, FOLDER_ASKED, true));
        v.ui.input(CONFIRM);
        assert_eq!(v.log.lock().unwrap().configured, [(1, Action::Pick(Kind::Video))]);
        // Chosen anew: the films are there again.
        v.log.lock().unwrap().revoked = false;
        v.signal(Signal::Configured { request: 1, action: Action::Pick(Kind::Video), result: Ok(true) });
        v.until("the films again", |ui| ui.page.library().is_some());
    }

    /// A film isn't played in the words of a game: "Spielen", and while it plays "Im Spiel".
    #[test]
    fn a_film_plays_in_other_words_than_a_game() {
        for lang in pocket_ui::i18n::Lang::ALL.into_iter().filter(|l| *l != pocket_ui::i18n::Lang::En) {
            let _lang = pocket_ui::i18n::for_this_thread(lang);
            let desk = |plays| desk_hints(Kind::Music, plays)[0].1;
            assert_ne!(pocket_ui::i18n::tr(desk(false)), pocket_ui::i18n::tr("Play"), "{lang:?}");
            assert_eq!(pocket_ui::i18n::tr(desk(true)), pocket_ui::i18n::tr("Pause"), "{lang:?}");
        }
    }

    /// Each reason a file isn't played for has words of its own, and what they say about a video isn't said about a song.
    #[test]
    fn a_file_that_does_not_play_says_what_is_missing() {
        let says = |music: bool, fault: Fault| {
            let mut v = Visit::new(Mode::BuiltIn);
            v.library();
            v.until("the places", |ui| ui.ready());
            v.ui.input(CONFIRM);
            v.until("the film", |ui| ui.now.is_some());
            if music {
                v.ui.now.as_mut().unwrap().kind = Kind::Music;
            }
            let tag = v.tag();
            v.signal(Signal::Failed(tag, fault));
            v.ui.page.message.clone().expect("it says something").0
        };
        let words = [
            (Fault::VideoCodec, "AV1"), (Fault::NoHevc, "add-on"), (Fault::TooLarge, "too large for this device"), (Fault::SoundCodec, "DTS"),
            (Fault::Limit, "10-bit"), (Fault::Unknown, "damaged"),
        ];
        for (fault, word) in words {
            assert!(says(false, fault).contains(word), "{fault:?}");
        }
        assert_eq!(says(true, Fault::Limit), says(true, Fault::Unknown));
    }

    /// Taken back with the app in front: the press that can't open the film, and the player that has to stop, lead there too.
    #[test]
    fn a_film_that_may_not_be_read_leads_to_the_folder() {
        let mut v = Visit::new(Mode::BuiltIn);
        v.library();
        v.until("the places", |ui| ui.ready());
        v.log.lock().unwrap().revoked = true;
        v.ui.input(CONFIRM);
        v.until("the folder's page", |ui| ui.page.library().is_none());
        assert_eq!((v.ui.page.empty(), v.ui.page.message.is_none(), v.ui.now.is_none()), (FOLDER_ASKED, true, true));
        drop(v);

        let mut v = Visit::new(Mode::BuiltIn);
        v.library();
        v.until("the places", |ui| ui.ready());
        v.ui.input(CONFIRM);
        v.until("the film", |ui| ui.now.is_some());
        let tag = v.tag();
        v.signal(Signal::Failed(tag, Fault::Permission));
        assert_eq!((v.ui.page.empty(), v.ui.now.is_none()), (FOLDER_ASKED, true));
        v.signal(Signal::Closed { sid: tag.sid, durable: true });
        assert_eq!((v.ui.page.empty(), v.ui.page.message.is_none()), (FOLDER_ASKED, true));
    }

    #[test]
    fn a_player_is_there_from_the_first_title_until_it_has_ended() {
        let mut v = Visit::new(Mode::Addon);
        v.library();
        v.until("the places", |ui| ui.ready());
        assert!(!v.ui.has_player());
        v.ui.input(CONFIRM);
        v.until("the film", |ui| ui.now.is_some());
        assert!(v.ui.has_player());
        v.ui.input(CANCEL);
        assert!(v.ui.now.is_none() && v.ui.has_player(), "it still ends");
        v.signal(Signal::Closed { sid: 1, durable: true });
        assert!(!v.ui.has_player());
    }
}
