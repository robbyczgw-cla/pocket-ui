//! `pocket-core --media`: the process of its own a film or some music plays in.
//!
//! Its first thread has the window, the film's session and the sound. Another one hears the app and starts the jailed engines, so an
//! order is heard while the film waits for its decoder, and "quiet" is carried out at once. A third writes the places to the card.
//! The app saw that the engine may start (`addons::install::Session::worker`) right before it sent a film. Both are checked here once
//! more, the card's list of blocked versions right before each start, and the proof by the jailed process again.

use super::engine::{self, Engine, Live};
use super::screen::{self, NoScreen, Shown};
use super::seek::Tracks;
use super::session::{self, Command, Event, Listener, MediaDecoder, Screen, Session};
use super::wire::{self, Cut, Order, Packet, Packets, Phase, Said, ToApp, Why, Word};
use super::{clock, overlay, quiet};
use crate::addons::channel::Refusal;
use crate::addons::install::{self, Fail};
use crate::audio::media::{Hush, MediaAudio};
use crate::pocket_media::desk::{self, Look};
use crate::pocket_media::identity::Media;
use crate::pocket_media::journal::{self, Note};
use crate::pocket_media::{playlist, progress, srt::Srt};
use crate::pocket_media_worker::seal::{read_proof, verify_sealed_fd};
use crate::pocket_media_worker::worker::{self, MediaWorker};
use crate::pocket_media_worker::{EngineProofRef, Role, SealedMemfd, Start};
use crate::signed_data::sha256_hex;
use crate::type_scale;
use std::cell::Cell;
use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The first argument of a program started as this process.
pub const HOST_ARG: &str = "--media";

/// Told to end, the film's thread gets this long before the engine it may wait for is ended,
const PATIENCE: Duration = Duration::from_millis(700);
/// and this long before the process ends without it.
const LAST_WAIT: Duration = Duration::from_millis(2500);
/// A place is saved this often while the film plays.
const SAVE_EVERY: Duration = Duration::from_secs(10);
/// The card gets this long for the last place.
const CARD_WAIT: Duration = Duration::from_secs(4);
/// The app hears where the film is this often while it shows it, and otherwise only so often.
const TELLS: Duration = Duration::from_millis(250);
const TELLS_SELDOM: Duration = Duration::from_secs(5);
/// The film's text is saved as this when there is none on purpose.
pub const NO_SUBTITLES: &str = "off";

/// What this program does as a host: which engines it knows and how it starts one.
#[derive(Clone, Copy)]
pub struct Program {
    pub vouch: fn(&[u8], &[u8]) -> Option<EngineProofRef>,
    /// Whether the engine with this manifest may still start, asked right before each start. A list that came since the film was sent may
    /// have blocked it.
    pub may_start: fn(&Path, &str) -> Result<(), Why>,
    pub start: fn(&Start) -> Result<MediaWorker, worker::Error>,
    pub screen: fn(Shown, Box<dyn FnOnce()>) -> Result<Box<dyn Screen<Engine>>, String>,
}

/// pocket-core's: only engines signed by us, and the whole jail.
pub const PRODUCT: Program = Program {
    vouch: |manifest, sig| crate::addons::loader::vouch(manifest, sig, &crate::signed_data::PUBLIC_KEY),
    may_start: |data, manifest| {
        install::may_start(data, &crate::signed_data::PUBLIC_KEY, manifest).map_err(|e| {
            eprintln!("pocket media: the engine may not start: {e:?}");
            if matches!(e, Fail::Refused(Refusal::Blocked)) { Why::Blocked } else { Why::Repair }
        })
    },
    start: MediaWorker::start,
    screen: screen::open,
};

/// The whole life of the process. Returns its exit code.
pub fn run(program: Program) -> i32 {
    let played = wire::inherited().map_err(|e| format!("no app: {e}")).and_then(|packets| play(program, packets));
    match played {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("pocket media: {e}");
            1
        }
    }
}

/// The sealed engine this process may start, with what vouches for it.
struct Sealed {
    engine: SealedMemfd,
    proof: SealedMemfd,
    /// The hash of its manifest.
    version: String,
    library_path: Option<OsString>,
}

impl Sealed {
    fn take(files: Vec<OwnedFd>, manifest: &str, vouch: fn(&[u8], &[u8]) -> Option<EngineProofRef>) -> Result<Sealed, String> {
        let Ok([engine, proof]) = <[OwnedFd; 2]>::try_from(files) else { return Err("no engine".into()) };
        let bad = |what: &'static str| move |e| format!("{what}: {e:?}");
        let (engine, proof) = (SealedMemfd::received(engine).map_err(bad("engine"))?, SealedMemfd::received(proof).map_err(bad("proof"))?);
        let (raw, sig) = read_proof(proof.as_fd()).map_err(bad("proof"))?;
        let known = vouch(&raw, &sig).filter(|_| sha256_hex(&raw) == manifest).ok_or("this engine isn't the one that may start")?;
        verify_sealed_fd(engine.as_fd(), known.size, &known.sha256).map_err(bad("engine"))?;
        Ok(Sealed { engine, proof, version: manifest.to_string(), library_path: std::env::var_os("LD_LIBRARY_PATH") })
    }
}

/// Says something to the app. It reads all the time; one that doesn't is gone, and what it missed doesn't matter.
#[derive(Clone)]
struct Tell {
    packets: Arc<Packets>,
    sid: u64,
}

impl Tell {
    fn say(&self, item: u64, gen: u64, n: u64, word: Word) {
        if let Err(e) = self.packets.send(&ToApp { v: wire::VERSION, sid: self.sid, item, gen, n, word }, &[]) {
            if e.kind() != io::ErrorKind::BrokenPipe {
                eprintln!("pocket media: a message to the app is lost: {e}");
            }
        }
    }
}

/// A place (None: the last one once more), why it is saved now, and who wants to hear whether it is on the card for certain.
type Entry = (Option<Note>, journal::Why, Option<Box<dyn FnOnce(bool) + Send>>);

/// The thread that writes the places. The film never waits for the card.
struct Keeper {
    notes: Mutex<Option<Sender<Entry>>>,
    done: Mutex<mpsc::Receiver<bool>>,
}

impl Keeper {
    fn new(data: PathBuf, quit: Arc<AtomicBool>) -> Keeper {
        let (notes, rx) = mpsc::channel::<Entry>();
        let (end, done) = mpsc::channel();
        let _ = std::thread::Builder::new().name("media-places".into()).spawn(move || {
            let (mut last, mut why, mut tell) = loop {
                match rx.recv() {
                    Ok((Some(note), why, tell)) => break (note, why, tell),
                    // Nothing was played: there is nothing to save.
                    Ok((None, _, tell)) => {
                        if let Some(tell) = tell {
                            tell(true);
                        }
                    }
                    Err(_) => {
                        let _ = end.send(true);
                        return;
                    }
                }
            };
            let since = Instant::now();
            let mut session = match progress::Store::new(&data).begin(|| quit.load(Ordering::Relaxed) && since.elapsed() > CARD_WAIT / 2) {
                Ok(session) => session,
                Err(e) => {
                    eprintln!("pocket media: places can't be saved: {e}");
                    // Until the last one, so that the answer comes at the end.
                    if let Some(tell) = tell {
                        tell(false);
                    }
                    while let Ok((_, _, tell)) = rx.recv() {
                        if let Some(tell) = tell {
                            tell(false);
                        }
                    }
                    let _ = end.send(false);
                    return;
                }
            };
            let mut named = true;
            loop {
                let stored = session.store(last.clone(), why, Instant::now());
                named &= stored.is_ok();
                if let Some(tell) = tell {
                    tell(stored.is_ok_and(|s| s.durable));
                }
                (last, why, tell) = loop {
                    match rx.recv_timeout(Duration::from_secs(1)) {
                        Ok((note, why, tell)) => break (note.unwrap_or(last), why, tell),
                        Err(RecvTimeoutError::Timeout) => session.tick(Instant::now()),
                        Err(RecvTimeoutError::Disconnected) => {
                            let _ = end.send(session.finish(Instant::now()) && named);
                            return;
                        }
                    }
                };
            }
        });
        Keeper { notes: Mutex::new(Some(notes)), done: Mutex::new(done) }
    }

    fn keep(&self, note: Note, why: journal::Why) {
        if let Some(notes) = self.notes.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let _ = notes.send((Some(note), why, None));
        }
    }

    /// Before sleep: at once, and `tell` hears how it went with everything so far. No note: the title at hand hasn't played yet.
    fn keep_now(&self, note: Option<Note>, tell: impl FnOnce(bool) + Send + 'static) {
        let notes = self.notes.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(notes) = notes.as_ref() {
            // Without the thread the answer is dropped, and nobody waits for longer than `quiet::SAVES_WITHIN`.
            let _ = notes.send((note, journal::Why::Sleep, Some(Box::new(tell))));
        }
    }

    /// The last place, and whether everything is on the card for certain. Only the first who asks gets an answer.
    fn finish(&self, last: Option<Note>) -> Option<bool> {
        let notes = self.notes.lock().unwrap_or_else(|e| e.into_inner()).take()?;
        if let Some(note) = last {
            let _ = notes.send((Some(note), journal::Why::End, None));
        }
        drop(notes);
        Some(self.done.lock().unwrap_or_else(|e| e.into_inner()).recv_timeout(CARD_WAIT).unwrap_or(false))
    }
}

/// Where the title at hand really was heard or seen last.
#[derive(Clone, Debug)]
struct Place {
    media: Media,
    pos_us: i64,
    dur_us: Option<i64>,
    /// It played to its end.
    ended: bool,
    sub: String,
}

impl Place {
    fn note(&self) -> Note {
        let ms = |us: i64| u64::try_from(us / 1000).unwrap_or(0);
        let dur_ms = self.dur_us.map_or(0, ms);
        let pos_ms = if self.ended { dur_ms.max(ms(self.pos_us)) } else { ms(self.pos_us) };
        let done = self.ended || playlist::is_done(pos_ms, dur_ms);
        let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        Note { item: self.media.clone(), pos_ms, dur_ms, done, audio: String::new(), sub: self.sub.clone(), at }
    }
}

type Here = Arc<Mutex<Option<Place>>>;

/// Hears the film's session: tells the app and has the places saved.
struct Ear {
    tell: Tell,
    keeper: Arc<Keeper>,
    here: Here,
    /// The app shows the time.
    desk: Arc<AtomicBool>,
    n: u64,
    item: u64,
    gen: u64,
    said: Option<Said>,
    said_at: Instant,
    saved_at: Instant,
    /// The title has arrived once.
    ready: bool,
    playing: bool,
    ended: bool,
    failed: bool,
    /// A jump arrived: its place is saved with the next look.
    jumped: bool,
}

impl Ear {
    fn keep(&mut self, why: journal::Why) {
        if let Some(place) = self.here.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            self.keeper.keep(place.note(), why);
        }
        self.saved_at = Instant::now();
    }

    /// What is told from here on is about `item`. The place of the title before is saved first, as its own.
    fn new_title(&mut self, item: u64) {
        if self.item != item {
            if self.item != 0 {
                self.keep(journal::Why::Switch);
                *self.here.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
            (self.item, self.ready, self.ended, self.failed, self.jumped) = (item, false, false, false, false);
            self.said = None;
        }
    }
}

/// What is played, for the place that is saved and for what the app hears.
trait Plays: MediaDecoder {
    fn media(&self) -> &Media;
    fn has_srt(&self) -> bool;
}

impl Plays for Engine {
    fn media(&self) -> &Media {
        &self.media
    }

    fn has_srt(&self) -> bool {
        Engine::has_srt(self)
    }
}

impl<D: Plays> Listener<D> for Ear {
    fn event(&mut self, event: Event) {
        self.hears(event);
    }

    fn look(&mut self, session: &Session<D>, at_us: i64) {
        self.looks(session, at_us);
    }
}

impl Ear {
    fn hears(&mut self, event: Event) {
        let (mut n, mut item) = (self.n, self.item);
        let word = match event {
            Event::Settled { n: of, item: i, pos_us, .. } => {
                self.new_title(i);
                (n, item, self.n) = (of, i, self.n.max(of));
                (self.jumped, self.ended) = (self.ready, false);
                // The bar goes to the new place at once, also where nothing else changed and the app hears of the time only seldom.
                self.said = None;
                if !self.ready {
                    self.ready = true;
                    self.tell.say(item, self.gen, n, Word::Ready);
                }
                Word::Settled { pos_us }
            }
            Event::Superseded { n: of } => {
                n = of;
                Word::Superseded
            }
            Event::Stalled { n: of, item: i, .. } => {
                (n, item) = (of.max(self.n), i);
                Word::Stalled
            }
            Event::NeedsNewHost { item: i, pos_us, .. } => {
                item = i;
                Word::NeedsNewHost { pos_us }
            }
            Event::NoJumps { n: of } => {
                n = of;
                Word::NoJumps
            }
            Event::AudioLost => Word::AudioLost,
            Event::NoTexts => Word::NoTexts,
            Event::Chapters(page) => {
                (n, item) = (page.n, page.item);
                Word::Chapters { from: page.from, list: page.list, next: page.next }
            }
            Event::Ended { item: i } => {
                self.new_title(i);
                (item, self.ended) = (i, true);
                if let Some(place) = self.here.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                    place.ended = true;
                }
                self.keep(journal::Why::End);
                Word::Ended
            }
            Event::Failed { item: i, cause, why } => {
                eprintln!("pocket media: the film ends: {why}");
                self.new_title(i);
                (item, self.failed) = (i, true);
                Word::Failed { why: cause }
            }
            Event::ScreenLost { item: i } => {
                eprintln!("pocket media: the screen confirms nothing any more");
                self.new_title(i);
                (item, self.failed) = (i, true);
                Word::Failed { why: Why::Screen }
            }
        };
        self.tell.say(item, self.gen, n, word);
    }

    fn looks<D: Plays>(&mut self, session: &Session<D>, at_us: i64) {
        let Some((item, gen)) = session.now() else { return };
        self.new_title(item);
        self.gen = gen;
        let (Some(info), Some(engine)) = (session.info(), session.decoder()) else { return };
        let tracks = session.tracks();
        if let Some(pos_us) = session.reached(at_us).filter(|_| !self.ended && self.ready) {
            let sub = if tracks.text.is_none() && info.text_tracks > 0 { NO_SUBTITLES.into() } else { String::new() };
            *self.here.lock().unwrap_or_else(|e| e.into_inner()) =
                Some(Place { media: engine.media().clone(), pos_us, dur_us: info.dur_us, ended: false, sub });
        }
        let playing = session.playing();
        if std::mem::take(&mut self.jumped) {
            self.keep(journal::Why::Seek);
        } else if self.playing && !playing && !self.ended {
            self.keep(journal::Why::Pause);
        } else if playing && self.saved_at.elapsed() >= SAVE_EVERY {
            self.keep(journal::Why::Tick);
        }
        self.playing = playing;

        let phase = match () {
            _ if self.failed => Phase::Failed,
            _ if self.ended => Phase::Ended,
            _ if !self.ready => Phase::Opening,
            _ if session.waits() => Phase::Buffering,
            _ if playing => Phase::Playing,
            _ => Phase::Paused,
        };
        let (chapters, chapter) = session.chapter(at_us);
        let now = Said {
            phase,
            pos_us: session.position(at_us),
            at_mono_ns: desk::now_ns(),
            dur_us: info.dur_us,
            audio: info.audio_tracks,
            audio_now: tracks.audio,
            subs: info.text_tracks,
            sub_now: tracks.text,
            srt: engine.has_srt(),
            chapters,
            chapter,
        };
        let every = if self.desk.load(Ordering::Relaxed) { TELLS } else { TELLS_SELDOM };
        let news = self.said.as_ref().is_none_or(|s| Said { pos_us: 0, at_mono_ns: 0, ..s.clone() } != Said { pos_us: 0, at_mono_ns: 0, ..now.clone() });
        // While nothing moves only a change is news.
        let moved = self.said.as_ref().is_none_or(|s| s.pos_us != now.pos_us);
        if news || moved && self.said_at.elapsed() >= every {
            self.tell.say(item, gen, self.n, Word::State(now.clone()));
            (self.said, self.said_at) = (Some(now), Instant::now());
        }
    }
}

/// The thread that hears the app. The engines are started here: the kernel ties their life to this thread, and it stays.
struct Orders {
    packets: Cut,
    program: Program,
    sealed: Sealed,
    tell: Tell,
    film: Sender<Command<Engine>>,
    hush: Hush,
    live: Live,
    shown: Shown,
    desk: Arc<AtomicBool>,
    quit: Arc<AtomicBool>,
    keeper: Arc<Keeper>,
    here: Here,
    /// The app's folder, which says what may start.
    data: PathBuf,
    /// The last silence. A wish to play from before it doesn't count.
    silence: Cell<u64>,
}

impl Orders {
    fn run(&mut self) {
        loop {
            let (bytes, files) = match self.packets.0.recv() {
                Ok(Packet::Message(bytes, files)) => (bytes, files),
                Ok(Packet::End) => return,
                Err(e) => {
                    eprintln!("pocket media: the app can't be heard: {e}");
                    return;
                }
            };
            let Some(m) = wire::read_order(&bytes, &files, Some(self.tell.sid)) else {
                eprintln!("pocket media: an order that doesn't read");
                return;
            };
            if m.order == Order::Quit {
                return;
            }
            self.obey(m.n, m.order, files);
        }
    }

    fn obey(&self, n: u64, order: Order, files: Vec<OwnedFd>) {
        let send = |c: Command<Engine>| {
            let _ = self.film.send(c);
        };
        let track = |id: i64| u32::try_from(id).ok();
        match order {
            Order::Load { item, media, at_us, sub, look, after, silence, .. } => {
                self.silence.set(self.silence.get().max(silence));
                // The title before stays silent as well if this one may not be heard.
                let play = after >= self.silence.get();
                self.hush.set(!play);
                *self.shown.lock().unwrap_or_else(|e| e.into_inner()) = Look::from_id(&look);
                let mut files = files.into_iter().map(File::from);
                let Some(film) = files.next() else { return };
                let srt = files.next().and_then(|f| Srt::read(f).map_err(|e| eprintln!("pocket media: no subtitles: {e:?}")).ok());
                let start = Start { library_path: self.sealed.library_path.as_deref(), ..Start::new(Role::Play, Path::new("/proc/self/exe"), &self.sealed.engine, &self.sealed.proof, &film) };
                if let Err(why) = (self.program.may_start)(&self.data, &self.sealed.version) {
                    return self.tell.say(item, 0, n, Word::Failed { why });
                }
                match (self.program.start)(&start) {
                    Ok(worker) => {
                        let pid = worker.pid();
                        if let Some(began) = wire::began(pid) {
                            self.tell.say(item, 0, n, Word::Worker { pid, began });
                        }
                        let tracks = Tracks { audio: Some(0), text: (srt.is_some() && sub != NO_SUBTITLES).then_some(0) };
                        send(Command::Load { n, item, decoder: Engine::new(worker, media, srt, self.live.clone(), crate::device::current().decodes_large_hevc()), at_us, tracks, play });
                    }
                    Err(e) => {
                        eprintln!("pocket media: no engine: {e:?}");
                        self.tell.say(item, 0, n, Word::Failed { why: engine::cause(&e) });
                    }
                }
            }
            Order::Play { after } if after < self.silence.get() => {}
            Order::Play { .. } => {
                self.hush.set(false);
                send(Command::Play);
            }
            Order::Pause => {
                self.hush.set(true);
                send(Command::Pause);
            }
            Order::SeekTo { us } => send(Command::Seek { n, to_us: us }),
            Order::SeekBy { us } => send(Command::SeekBy { n, by_us: us }),
            Order::Audio { id } => send(Command::Sound { n, track: track(id) }),
            Order::Subtitles { id } => send(Command::Subtitles { n, track: id.and_then(track) }),
            Order::SubtitlesLater { ms } => send(Command::TextsLater(i64::from(ms) * 1000)),
            Order::Look { look } => *self.shown.lock().unwrap_or_else(|e| e.into_inner()) = Look::from_id(&look),
            Order::Hush { tok } => {
                self.hush.set(true);
                self.silence.set(self.silence.get().max(tok));
                send(Command::Pause);
                let place = self.here.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(Place::note);
                let tell = self.tell.clone();
                self.keeper.keep_now(place, move |durable| tell.say(0, 0, n, Word::Stored { tok, durable }));
                // Said only when it is true. An output that hangs in its driver gets no word, and the app ends this process.
                let Some(rest) = self.hush.rest(quiet::ANSWERS_WITHIN) else { return };
                if !rest.is_zero() {
                    // The driver is well and only has to play what it was given: the app waits for that.
                    self.tell.say(0, 0, n, Word::Fades { us: rest.as_micros() as u64 });
                }
                if self.hush.proven(rest.min(quiet::FADES_WITHIN) + quiet::ANSWERS_WITHIN) {
                    self.tell.say(0, 0, n, Word::Quiet { tok });
                    // A driver may take its time to close. The next order doesn't wait for that, only sleep does.
                    let (hush, tell) = (self.hush.clone(), self.tell.clone());
                    let _ = std::thread::Builder::new().name("media-closes".into()).spawn(move || {
                        if hush.closed(quiet::SAVES_WITHIN) {
                            tell.say(0, 0, n, Word::Closed { tok });
                        }
                    });
                }
            }
            Order::Dark { on } => send(Command::Dark(on)),
            Order::Chapters { item, from } => send(Command::Chapters { n, item, from }),
            Order::Desk { desk } => {
                self.desk.store(desk.is_some(), Ordering::Relaxed);
                send(Command::BarAt(desk.as_ref().and_then(|d| d.at_us)));
                send(Command::Bar(desk.map(|d| overlay::Bar { volume: d.volume, note: d.note, ..overlay::Bar::default() })));
            }
            Order::Start { .. } | Order::Quit => {}
        }
    }
}

fn play(program: Program, packets: Packets) -> Result<(), String> {
    // SAFETY: a plain system call with a valid name.
    unsafe { libc::prctl(libc::PR_SET_NAME, c"pocket-media".as_ptr()) };
    clock::now_us();
    let first = match packets.recv() {
        Ok(Packet::Message(bytes, files)) => wire::read_order(&bytes, &files, None).map(|m| (m, files)),
        _ => None,
    };
    let Some((wire::ToHost { sid, order: Order::Start { data, manifest, window, large }, .. }, files)) = first else { return Err("no start".into()) };
    let data = PathBuf::from(data);
    let sealed = Sealed::take(files, &manifest, program.vouch)?;
    let looks = crate::settings::LaunchConfig::load(&data);
    crate::i18n::set(looks.language);
    crate::font_style::set(looks.font);
    crate::retro::set_colours(looks.colours);
    crate::font_style::set_retro_letters(looks.retro_letters);
    // This thread has the session and the screen, and the size belongs to a thread.
    type_scale::set(if large { type_scale::TextSize::Large } else { type_scale::TextSize::Normal });

    let ends = |what| move |e: io::Error| format!("{what}: {e}");
    let tell = Tell { packets: Arc::new(packets.try_clone().map_err(ends("socket"))?), sid };
    let (film, commands) = mpsc::channel();
    let (quit, live, shown, desk, here) = (Arc::<AtomicBool>::default(), Live::default(), Shown::default(), Arc::<AtomicBool>::default(), Here::default());
    let keeper = Arc::new(Keeper::new(data.clone(), quit.clone()));
    let audio = MediaAudio::open();
    let hush = audio.hush();
    let over = Arc::<AtomicBool>::default();

    let mut orders = Orders { packets: Cut(packets), program, sealed, tell: tell.clone(), film: film.clone(), hush: hush.clone(), live: live.clone(), shown: shown.clone(), desk: desk.clone(), quit: quit.clone(),
        keeper: keeper.clone(), here: here.clone(), data, silence: Cell::new(0) };
    {
        let (over, keeper, here, tell) = (over.clone(), keeper.clone(), here.clone(), tell.clone());
        std::thread::Builder::new().name("media-orders".into()).spawn(move || {
            orders.run();
            // "Quit", or the app is gone: quiet at once, whatever the film's thread waits for.
            orders.hush.set(true);
            orders.quit.store(true, Ordering::Relaxed);
            let _ = orders.film.send(Command::Quit);
            let since = Instant::now();
            let mut killed = false;
            while !over.load(Ordering::Acquire) {
                if !killed && since.elapsed() >= PATIENCE {
                    killed = true;
                    orders.live.kill();
                }
                if since.elapsed() >= LAST_WAIT {
                    // The window or the sound hangs in its driver. What is known is saved, and the end of the process closes the rest.
                    let last = here.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(Place::note);
                    if let Some(durable) = keeper.finish(last) {
                        tell.say(0, 0, 0, Word::Bye { durable });
                        eprintln!("pocket media: the film's thread doesn't end");
                        // SAFETY: ends the process.
                        unsafe { libc::_exit(2) };
                    }
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            // The engines were started on this thread and would end with it.
            loop {
                std::thread::park();
            }
        }).map_err(ends("thread"))?;
    }

    let mut screen: Box<dyn Screen<Engine>> = if window {
        let film = film.clone();
        let close = Box::new(move || {
            let _ = film.send(Command::Quit);
        });
        match (program.screen)(shown, close) {
            Ok(screen) => screen,
            Err(e) => {
                tell.say(0, 0, 0, Word::Failed { why: Why::Screen });
                over.store(true, Ordering::Release);
                tell.say(0, 0, 0, Word::Bye { durable: keeper.finish(None).unwrap_or(true) });
                return Err(e);
            }
        }
    } else {
        Box::new(NoScreen)
    };
    drop(film);
    let session = Session::<Engine>::new(audio, Role::Play.slots(), screen.width());
    let now = Instant::now();
    let mut ear = Ear {
        tell: tell.clone(), keeper: keeper.clone(), here: here.clone(), desk, n: 0, item: 0, gen: 0, said: None, said_at: now, saved_at: now, ready: false, playing: false,
        ended: false, failed: false, jumped: false,
    };
    let closed = session::run(session, &commands, &mut screen, &mut ear);
    let last = here.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(Place::note);
    let durable = keeper.finish(last);
    over.store(true, Ordering::Release);
    if let Some(durable) = durable {
        tell.say(0, 0, 0, Word::Bye { durable });
    }
    if !closed {
        eprintln!("pocket media: the sound hangs in its driver");
        // SAFETY: ends the process, and with it the output nobody can close.
        unsafe { libc::_exit(2) };
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::media::tests::{wait_for, Desk};
    use crate::pocket_media::identity::Kind;
    use crate::pocket_media_worker::seal::{seal_file_to_memfd, seal_proof_memfd};
    use super::super::session::{Cue, Info, Picture, Sound, Step};
    use std::collections::VecDeque;
    use std::io::Write;
    use std::os::unix::process::CommandExt;

    std::thread_local! {
        /// What the card says about the engine, and how many were started on this thread.
        static MAY: Cell<Option<Why>> = const { Cell::new(None) };
        static STARTED: Cell<u32> = const { Cell::new(0) };
    }

    /// What a test waits for may take this long: a machine busy with other work is slow with its threads and its card.
    const AT_MOST: Duration = Duration::from_secs(20);

    /// The engine itself never starts: what is told and heard until then is what counts.
    const PROGRAM: Program = Program {
        vouch: |_, _| None,
        may_start: |_, _| MAY.get().map_or(Ok(()), Err),
        start: |_| {
            STARTED.set(STARTED.get() + 1);
            Err(worker::Error::Gone)
        },
        screen: |_, _| Err("none".into()),
    };

    /// The parts of the process that don't need a film, with the app at the other end.
    struct Rig {
        orders: Orders,
        audio: MediaAudio,
        words: mpsc::Receiver<(u64, Word)>,
        _film: mpsc::Receiver<Command<Engine>>,
        dir: tempfile::TempDir,
    }

    fn file(bytes: &[u8]) -> File {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(bytes).unwrap();
        file
    }

    impl Rig {
        fn new(desk: &Desk) -> Rig {
            let (ours, theirs) = Packets::pair().unwrap();
            let (say, words) = mpsc::channel();
            std::thread::spawn(move || {
                let theirs = Packets::from(theirs);
                while let Ok(Packet::Message(bytes, files)) = theirs.recv() {
                    let m = wire::read_word(&bytes, &files, 7).expect("reads");
                    let _ = say.send((m.item, m.word));
                }
            });
            let dir = tempfile::tempdir().unwrap();
            let tell = Tell { packets: Arc::new(ours.try_clone().unwrap()), sid: 7 };
            let sealed = Sealed {
                engine: seal_file_to_memfd(&file(b"an engine"), 9, &sha256_hex(b"an engine")).unwrap(),
                proof: seal_proof_memfd(b"{}", b"signature").unwrap(),
                version: "a version".into(),
                library_path: None,
            };
            let (film, commands) = mpsc::channel();
            let audio = desk.audio();
            let quit = Arc::<AtomicBool>::default();
            let orders = Orders {
                packets: Cut(ours), program: PROGRAM, sealed, tell, film, hush: audio.hush(), live: Live::default(), shown: Shown::default(), desk: Arc::default(), quit: quit.clone(),
                keeper: Arc::new(Keeper::new(dir.path().into(), quit)), here: Here::default(), data: dir.path().into(), silence: Cell::new(0),
            };
            Rig { orders, audio, words, _film: commands, dir }
        }

        fn ear(&self, item: u64) -> Ear {
            let (tell, keeper, here, desk) = (self.orders.tell.clone(), self.orders.keeper.clone(), self.orders.here.clone(), self.orders.desk.clone());
            let now = Instant::now();
            Ear { tell, keeper, here, desk, n: 0, item, gen: 0, said: None, said_at: now, saved_at: now, ready: true, playing: true, ended: false, failed: false, jumped: false }
        }

        fn at(&self, name: &str, pos_us: i64) {
            *self.orders.here.lock().unwrap() = Some(Place { media: media(name), pos_us, dur_us: Some(3_600_000_000), ended: false, sub: String::new() });
        }

        fn loads(&self, after: u64, silence: u64) {
            let order = Order::Load { item: 3, media: media("c"), at_us: 0, audio: String::new(), sub: String::new(), look: String::new(), srt: false, after, silence };
            self.orders.obey(1, order, vec![file(b"a film").into()]);
        }

        /// Everything that is said until `wait` is over and all of `due` is among it. What is due may take `AT_MOST`.
        fn said(&self, wait: Duration, due: &[Word]) -> Vec<Word> {
            let began = Instant::now();
            let mut said = Vec::new();
            loop {
                let until = began + if due.iter().all(|word| said.contains(word)) { wait } else { AT_MOST };
                match self.words.recv_timeout(until.saturating_duration_since(Instant::now())) {
                    Ok((_, word)) => said.push(word),
                    Err(_) => return said,
                }
            }
        }

        /// The places on the card, by album and in milliseconds.
        fn saved(&self) -> Vec<(String, u64)> {
            let view = progress::Store::new(self.dir.path()).adopt().unwrap();
            let mut all: Vec<_> = view.items.iter().map(|i| (i.media.key().rel, i.pos_ms)).collect();
            all.sort();
            all
        }
    }

    /// A song of the album `name`: an album has one place.
    fn media(name: &str) -> Media {
        Media { kind: Kind::Music, root: "card".into(), rel: format!("{name}/1.mp3"), size: 9, mtime: 1, mark: name.repeat(64) }
    }

    fn plays(desk: &Desk, audio: &MediaAudio, gen: u64) {
        audio.flush(gen, 0);
        audio.push(gen, &[1_000; 9_600 * 2]);
        audio.play(true);
        let was = desk.card().heard.len();
        wait_for("sound", || desk.card().heard.len() > was + 1_000);
    }

    /// The app ends a process that doesn't say "quiet" in time, so it must not say it while the output hangs in its driver.
    #[test]
    fn quiet_is_said_only_when_it_is_and_the_place_goes_to_the_card_meanwhile() {
        let desk = Desk::default();
        desk.change(|c| (c.most, c.paced, c.delay_us) = (Some(48), true, Some(0)));
        let rig = Rig::new(&desk);
        plays(&desk, &rig.audio, 1);
        rig.at("a", 90_000_000);
        rig.orders.obey(1, Order::Hush { tok: 1 }, Vec::new());
        let heard = desk.card().heard.len();
        let due = [Word::Quiet { tok: 1 }, Word::Stored { tok: 1, durable: true }];
        let said = rig.said(Duration::from_secs(1), &due);
        assert!(due.iter().all(|word| said.contains(word)), "{said:?}");
        assert_eq!(desk.card().heard.len(), heard, "nothing was written after the word");
        assert_eq!(rig.saved(), [("a".into(), 90_000)]);

        rig.orders.obey(2, Order::Play { after: 1 }, Vec::new());
        plays(&desk, &rig.audio, 2);
        desk.change(|c| c.hangs = true);
        wait_for("the writer in the driver", || desk.card().hanging);
        rig.at("a", 95_000_000);
        rig.orders.obey(3, Order::Hush { tok: 2 }, Vec::new());
        let stored = [Word::Stored { tok: 2, durable: true }];
        assert_eq!(rig.said(Duration::from_millis(500), &stored), stored);
        assert_eq!(rig.saved(), [("a".into(), 95_000)]);
        desk.change(|c| c.hangs = false);
    }

    /// No output of ours stays open while the device sleeps: a driver that slept with one may never take sound into it again.
    #[test]
    fn asleep_no_output_is_open_and_music_plays_on_after_it() {
        let desk = Desk::default();
        desk.change(|c| c.ring = 3_072);
        let q: &'static quiet::Quiet = Box::leak(Box::new(quiet::Quiet::new()));
        let Rig { orders, audio, words, _film, dir: _dir } = Rig::new(&desk);
        let mut process = std::process::Command::new("sleep").arg("60").process_group(0).spawn().unwrap();
        let (ours, theirs) = Packets::pair().unwrap();
        let (ours, theirs) = (Arc::new(ours), Packets::from(theirs));
        q.began((7, 1), ours.clone(), process.id() as i32);
        std::thread::spawn(move || words.iter().for_each(|(_, word)| q.word((7, 1), &word)));
        plays(&desk, &audio, 1);
        std::thread::spawn(move || {
            while let Ok(Packet::Message(bytes, files)) = theirs.recv() {
                let m = wire::read_order(&bytes, &files, Some(7)).expect("reads");
                orders.obey(m.n, m.order, files);
            }
        });
        q.now("the lid");
        q.now("sleep");
        assert!(q.saved(), "its place is on the card");
        let (open, heard) = {
            let mut card = desk.card();
            card.slept_through = card.opened;
            (card.opened - card.closed, card.heard.len())
        };
        // The lid is open again, and A.
        ours.send(&wire::ToHost { v: wire::VERSION, sid: 7, n: 9, order: Order::Play { after: 2 } }, &[]).unwrap();
        audio.play(true);
        let until = Instant::now() + AT_MOST;
        while Instant::now() < until && desk.card().heard.len() < heard + 2_000 {
            std::thread::sleep(Duration::from_millis(5));
        }
        let more = desk.card().heard.len().saturating_sub(heard);
        let alive = process.try_wait().unwrap().is_none();
        // Before anything is said, so that nobody waits for good.
        desk.change(|c| c.slept_through = 0);
        q.ended((7, 1));
        let _ = process.kill();
        let _ = process.wait();
        assert_eq!((open, more >= 2_000, alive), (0, true, true), "(outputs open in its sleep, sound after it, the player lives)");
    }

    /// The lid closes, and right after it the device goes to sleep, with the film's process at the other end of the app's own watch.
    #[test]
    fn a_healthy_player_outlives_the_lid_however_late_headphones_are_and_one_that_hangs_in_its_driver_is_ended() {
        const MS: fn(u64) -> Duration = Duration::from_millis;
        // (what the driver still has to play, it hangs, when the process is ended)
        let cases = [(400, false, None), (5_000, false, Some(MS(1_250)..MS(2_200))), (400, true, Some(MS(250)..MS(900)))];
        for (i, (rest_ms, hangs, ended)) in cases.into_iter().enumerate() {
            let q: &'static quiet::Quiet = Box::leak(Box::new(quiet::Quiet::new()));
            let desk = Desk::default();
            desk.change(|c| (c.most, c.paced, c.delay_us) = (Some(48), true, Some(rest_ms * 1_000)));
            let Rig { orders, audio, words, _film, dir: _dir } = Rig::new(&desk);
            let mut process = std::process::Command::new("sleep").arg("60").process_group(0).spawn().unwrap();
            let (ours, theirs) = Packets::pair().unwrap();
            let host = (7, i as u64);
            q.began(host, Arc::new(ours), process.id() as i32);
            std::thread::spawn(move || words.iter().for_each(|(_, word)| q.word(host, &word)));
            plays(&desk, &audio, 1);
            if hangs {
                desk.change(|c| c.hangs = true);
                wait_for("the writer in the driver", || desk.card().hanging);
            }
            std::thread::spawn(move || {
                let theirs = Packets::from(theirs);
                while let Ok(Packet::Message(bytes, files)) = theirs.recv() {
                    let m = wire::read_order(&bytes, &files, Some(7)).expect("reads");
                    orders.obey(m.n, m.order, files);
                }
            });
            let began = Instant::now();
            q.now("the lid");
            std::thread::sleep(MS(100));
            q.now("sleep");
            match ended {
                None => {
                    assert!(q.saved(), "its place is on the card");
                    assert!(began.elapsed() >= MS(300), "silent only once the headphones are: {:?}", began.elapsed());
                    std::thread::sleep(MS(900));
                    assert!(process.try_wait().unwrap().is_none(), "it is well");
                    process.kill().unwrap();
                    process.wait().unwrap();
                }
                Some(when) => {
                    process.wait().unwrap();
                    assert!(when.contains(&began.elapsed()), "case {i}: {:?}", began.elapsed());
                }
            }
            q.ended(host);
            desk.change(|c| c.hangs = false);
        }
    }

    /// A song read from memory: its sound is there as fast as it is asked for, and so is every jump.
    struct Song {
        media: Media,
        at_us: i64,
        ready: VecDeque<i64>,
    }

    const SONG_US: i64 = 200_000_000;
    const BLOCK_US: i64 = 20_000;

    impl MediaDecoder for Song {
        type Error = ();

        fn open(&mut self, _: u32, _: u32) -> Result<(), ()> {
            Ok(())
        }
        fn info(&mut self) -> Result<Info, ()> {
            Ok(Info { dur_us: Some(SONG_US), audio_tracks: 1, ..Info::default() })
        }
        fn chapter(&mut self, _: u32) -> Result<Cue, ()> {
            Err(())
        }
        fn pump(&mut self) -> Result<Step<()>, ()> {
            if self.at_us >= SONG_US {
                return Ok(Step::End);
            }
            if self.ready.len() >= 8 {
                return Ok(Step::Full);
            }
            self.ready.push_back(self.at_us);
            self.at_us += BLOCK_US;
            Ok(Step::Got(()))
        }
        fn video(&mut self, _: u32, _: u32) -> Result<Step<Picture>, ()> {
            Ok(Step::End)
        }
        fn audio(&mut self, _: u32, out: &mut Sound) -> Result<Step<()>, ()> {
            let Some(pts_us) = self.ready.pop_front() else { return Ok(if self.at_us >= SONG_US { Step::End } else { Step::Again }) };
            (out.pts_us, out.samples) = (Some(pts_us), vec![1_000; 960 * 2]);
            Ok(Step::Got(()))
        }
        fn text(&mut self) -> Result<Step<Cue>, ()> {
            Ok(Step::End)
        }
        fn seek(&mut self, to_us: i64) -> Result<(), ()> {
            self.ready.clear();
            self.at_us = to_us;
            Ok(())
        }
        fn select(&mut self, _: Option<u32>, _: Option<u32>) -> Result<(), ()> {
            Ok(())
        }
        fn load(&mut self, _: u32) -> Result<(), ()> {
            Ok(())
        }
        fn close(self) -> Result<(), ()> {
            Ok(())
        }
        fn refused(_: &()) -> bool {
            true
        }
    }

    impl Plays for Song {
        fn media(&self) -> &Media {
            &self.media
        }
        fn has_srt(&self) -> bool {
            false
        }
    }

    /// Music has no window, so the bar on the app's page is all there is to see of a jump. It must not stand where the song was before.
    #[test]
    fn the_app_hears_at_once_where_a_jump_in_a_song_went() {
        let desk = Desk::default();
        desk.change(|c| c.ring = 3_072);
        let rig = Rig::new(&desk);
        let mut ear = rig.ear(1);
        let Rig { orders: _orders, audio, words, _film, dir: _dir } = rig;
        let (film, commands) = mpsc::channel();
        let plays = std::thread::spawn(move || session::run(Session::new(audio, 4, 0), &commands, &mut screen::NoScreen, &mut ear));
        let tracks = Tracks { audio: Some(0), text: None };
        film.send(Command::Load { n: 1, item: 1, decoder: Song { media: media("a"), at_us: 0, ready: VecDeque::new() }, at_us: 30_000_000, tracks, play: true }).unwrap();
        // What the app was told last, `wait` after it heard that the order was done, and only once it was told something since.
        let shown = |wait: Duration| {
            let (mut settled, mut shown, mut since) = (None, None, false);
            loop {
                let left = match settled {
                    None => AT_MOST,
                    Some(at) => (if since { wait } else { AT_MOST }).saturating_sub(Instant::elapsed(&at)),
                };
                match words.recv_timeout(left) {
                    Ok((_, Word::Settled { .. })) => (settled, since) = (Some(Instant::now()), false),
                    Ok((_, Word::State(said))) => (shown, since) = (Some((said.phase, said.pos_us)), settled.is_some()),
                    Ok(_) => {}
                    Err(_) => break (settled.is_some(), shown),
                }
            }
        };
        let wait = Duration::from_millis(300);
        assert!(shown(wait).0, "it plays");
        let jumps = [(Command::Seek { n: 2, to_us: 90_000_000 }, 90), (Command::Seek { n: 3, to_us: 150_000_000 }, 150), (Command::Seek { n: 4, to_us: 20_000_000 }, 20), (Command::SeekBy { n: 5, by_us: 10_000_000 }, 30)];
        for (jump, to_s) in jumps {
            film.send(jump).unwrap();
            let (settled, shown) = shown(wait);
            assert!(settled, "it arrives at {to_s} s");
            let there = |(phase, pos_us): (Phase, i64)| phase == Phase::Playing && (to_s * 1_000_000..(to_s + 2) * 1_000_000).contains(&pos_us);
            assert!(shown.is_some_and(there), "after the jump to {to_s} s the app was told {shown:?}");
        }
        film.send(Command::Quit).unwrap();
        plays.join().unwrap();
    }

    /// The next song is there at once: its arrival is heard before anybody looks at how far the one before got.
    #[test]
    fn the_place_of_the_title_before_is_saved_however_fast_the_next_one_comes() {
        let rig = Rig::new(&Desk::default());
        let mut ear = rig.ear(1);
        rig.at("a", 42_000_000);
        ear.hears(Event::Settled { n: 2, item: 2, pos_us: 0, tracks: Tracks::default() });
        assert!(rig.orders.here.lock().unwrap().is_none(), "the next one hasn't been anywhere yet");
        // A silence right now is confirmed with what was saved so far, not with nothing.
        rig.orders.obey(1, Order::Hush { tok: 1 }, Vec::new());
        let stored = Word::Stored { tok: 1, durable: true };
        assert!(rig.said(Duration::from_secs(1), std::slice::from_ref(&stored)).contains(&stored));
        assert_eq!(rig.saved(), [("a".into(), 42_000)]);
        // Nor does one that doesn't open take it along.
        rig.at("b", 7_000_000);
        ear.hears(Event::Failed { item: 3, cause: Why::File, why: "a test".into() });
        assert_eq!(rig.orders.keeper.finish(None), Some(true));
        assert_eq!(rig.saved(), [("a".into(), 42_000), ("b".into(), 7_000)]);
    }

    #[test]
    fn a_title_wished_for_before_a_silence_stays_silent_until_somebody_presses_play() {
        // Sound that is due may take `AT_MOST`; that there is none is looked at after a moment.
        let sounds = |desk: &Desk, audio: &MediaAudio, gen: u64, due: bool| {
            let was = desk.card().heard.len();
            audio.flush(gen, 0);
            audio.push(gen, &[1_000; 9_600 * 2]);
            audio.play(true);
            let until = Instant::now() + if due { AT_MOST } else { Duration::from_millis(150) };
            while Instant::now() < until && desk.card().heard.len() == was {
                std::thread::sleep(Duration::from_millis(5));
            }
            desk.card().heard.len() > was
        };
        // (the wish, the last silence when the title was sent, silences told since)
        for (after, silence, told, play) in [(4, 4, None, true), (4, 5, None, false), (4, 4, Some(5), false), (5, 5, Some(5), true)] {
            let desk = Desk::default();
            desk.change(|c| (c.paced, c.delay_us) = (true, Some(0)));
            let rig = Rig::new(&desk);
            if let Some(tok) = told {
                rig.orders.obey(1, Order::Hush { tok }, Vec::new());
            }
            rig.loads(after, silence);
            assert_eq!(sounds(&desk, &rig.audio, 1, play), play, "{after} {silence} {told:?}");
            rig.orders.obey(2, Order::Play { after: 4 }, Vec::new());
            assert_eq!(sounds(&desk, &rig.audio, 2, play), play, "an old wish changes nothing");
            rig.orders.obey(3, Order::Play { after: 5 }, Vec::new());
            assert!(sounds(&desk, &rig.audio, 3, true), "a new one does");
        }
    }

    /// From the app's first order to the letters: the size is there on the very thread that paints them.
    #[test]
    fn subtitles_have_the_text_size_the_app_says_when_it_starts_the_process() {
        use super::super::overlay::{subtitle_raster, Texts};
        static SEEN: Mutex<Vec<(i32, bool)>> = Mutex::new(Vec::new());
        const WORDS: &str = "Where is the harbour?";
        let high = || subtitle_raster(&mut crate::text::Text::new(), WORDS, (720, 720)).h;
        let program = Program {
            vouch: |_, _| Some(EngineProofRef { size: 9, sha256: sha256_hex(b"an engine"), abi: 1, target: String::new() }),
            screen: |_, _| {
                let high = subtitle_raster(&mut crate::text::Text::new(), WORDS, (720, 720)).h;
                SEEN.lock().unwrap().push((high, Texts::new(WORDS.into(), String::new()).large));
                Err("that was all".into())
            },
            ..PROGRAM
        };
        for large in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let (ours, theirs) = Packets::pair().unwrap();
            let engine = seal_file_to_memfd(&file(b"an engine"), 9, &sha256_hex(b"an engine")).unwrap();
            let proof = seal_proof_memfd(b"{}", b"signature").unwrap();
            let order = Order::Start { data: dir.path().to_str().unwrap().into(), manifest: sha256_hex(b"{}"), window: true, large };
            ours.send(&wire::ToHost { v: wire::VERSION, sid: 7, n: 0, order }, &[engine.as_fd(), proof.as_fd()]).unwrap();
            let played = std::thread::spawn(move || {
                let _lang = crate::i18n::for_this_thread(crate::i18n::Lang::En);
                let _style = crate::font_style::for_this_thread(Default::default(), Default::default());
                play(program, Packets::from(theirs))
            });
            assert_eq!(played.join().unwrap(), Err("that was all".into()));
        }
        let normal = high();
        type_scale::set(type_scale::TextSize::Large);
        let large = high();
        type_scale::set(type_scale::TextSize::Normal);
        assert!(large > normal);
        assert_eq!(*SEEN.lock().unwrap(), [(normal, false), (large, true)]);
    }

    /// The list that blocks the engine may come between the app's look at the card and the start here.
    #[test]
    fn a_version_blocked_in_the_meantime_starts_no_engine() {
        let rig = Rig::new(&Desk::default());
        for why in [Why::Blocked, Why::Repair] {
            MAY.set(Some(why));
            rig.loads(0, 0);
            let failed = vec![Word::Failed { why }];
            assert_eq!((rig.said(Duration::from_millis(200), &failed), STARTED.get()), (failed, 0));
        }
        MAY.set(None);
        rig.loads(0, 0);
        assert_eq!(STARTED.get(), 1);
        // The real question, to a card without the add-on.
        assert_eq!((PRODUCT.may_start)(rig.dir.path(), "a version"), Err(Why::Repair));
    }
}
