//! Pocket Media on Android: the system's own player behind the shared contract (`pocket_media::backend`).
//!
//! Two processes share this file. In the library's (`:handheld`) it is the [`Backend`]: folders chosen in Android's picker,
//! small pictures from an isolated service, and [`Link`], which passes a title to the player and its words back. In the
//! player's (`:media`, `MediaActivity.java`) it is the page over the film and the journal: `MediaCore.java` says what plays,
//! [`Page`] with its [`Model`] (`media_page.rs`) knows what a key means there, what comes next and what is written on the screen. Neither side counts on anything
//! the other one has in memory.

use super::media_gl;
use super::media_page::{self, tracks, About, Model, Op, View, NOTHING, NO_SUBTITLES, QUIT};
use base64::Engine;
use jni::objects::{JClass, JFloatArray, JObject, JString};
use pocket_ui::gfx::Canvas;
use pocket_ui::pad::Button;
use pocket_ui::pocket_media::backend::{self, Action, Backend, Fault, Files, Mode, Notify, Paths, Playback, Ports, Queue, Scan, Signal, Span, Tag};
use pocket_ui::pocket_media::desk::{self, Command, Load, Look, Phase, State, Track};
use pocket_ui::pocket_media::identity::{self, Kind, Media, Resume};
use pocket_ui::pocket_media::journal::{Note, Why};
use pocket_ui::pocket_media::library::{Listing, Root, Shape};
use pocket_ui::pocket_media::pictures::{Ask, Cache, Key, Picture, Source};
use pocket_ui::pocket_media::playlist;
use pocket_ui::pocket_media::progress::{Series, Store};
use pocket_ui::pocket_media::srt::Srt;
use pocket_ui::platform::android::strings;
use pocket_ui::text::{Face, Text};
use pocket_ui::{retro, type_scale};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs::File;
use std::io;
use std::os::fd::{FromRawFd, IntoRawFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(|p| p.into_inner())
}

/// What makes the small pictures. A new name lets files that had none try again.
const ENGINE: &str = "android-1";

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Video => "video",
        Kind::Music => "music",
    }
}

/// A fault as the Java side names it.
fn fault(name: &str) -> Fault {
    match name {
        "Gone" => Fault::Gone,
        "Permission" => Fault::Permission,
        "NoPicker" => Fault::NoPicker,
        "BadRange" => Fault::BadRange,
        "TimedOut" => Fault::TimedOut,
        "Busy" => Fault::Busy,
        "Playback" => Fault::Playback,
        "Save" => Fault::Save,
        _ => Fault::Unreadable,
    }
}

fn fault_name(fault: Fault) -> String {
    format!("{fault:?}")
}

// ---- the library's process ---------------------------------------------------------------------------------------------

/// Once per process, before the app's window.
pub(super) fn register() {
    if backend::register(Arc::new(Android)).is_err() {
        log::warn!("media: registered already");
    }
}

struct Android;

/// The picker on the screen: whose question it answers.
static PICKER: Mutex<Option<(u64, Kind, Notify)>> = Mutex::new(None);

impl Backend for Android {
    fn mode(&self) -> Mode {
        Mode::BuiltIn
    }

    fn available(&self) -> bool {
        true
    }

    fn configure(&self, request: u64, action: Action, notify: Notify) -> Result<(), Fault> {
        match action {
            Action::Enable(on) => {
                let asked = move || {
                    // Without a picker there is no folder, and nothing to switch on.
                    let result = if !on || strings("mediaCanPick", &[]).is_ok_and(|s| s == "true") { Ok(true) } else { Err(Fault::NoPicker) };
                    notify(Signal::Configured { request, action, result });
                };
                std::thread::Builder::new().name("media-setup".into()).spawn(asked).map(drop).map_err(|_| Fault::Busy)
            }
            Action::Pick(kind) => {
                {
                    let mut picker = lock(&PICKER);
                    if picker.is_some() {
                        return Err(Fault::Busy);
                    }
                    *picker = Some((request, kind, notify));
                }
                strings("mediaPick", &[&request.to_string(), kind_name(kind)]).map(drop).map_err(|e| {
                    log::warn!("media: picker: {e}");
                    lock(&PICKER).take();
                    Fault::NoPicker
                })
            }
        }
    }

    fn enter(&self, paths: Paths, _: &dyn Fn() -> bool) -> Result<Ports, Fault> {
        let files: Arc<dyn Files> = Arc::new(Folders);
        Ok(Ports { files: files.clone(), source: Arc::new(Probe), playback: Arc::new(System { data: paths.data, files }) })
    }
}

fn picked(request: u64, outcome: &str) {
    let mut picker = lock(&PICKER);
    let Some((_, kind, notify)) = picker.take_if(|p| p.0 == request) else { return };
    drop(picker);
    let result = match outcome {
        "yes" => Ok(true),
        "no" => Ok(false),
        other => Err(fault(other)),
    };
    log::info!("media: folder for {}: {outcome}", kind_name(kind));
    notify(Signal::Configured { request, action: Action::Pick(kind), result });
}

/// Waits for a job of the Java side in small steps, so that whoever left the page isn't waited for.
fn job(number: Result<String, String>, take: &str, drop: &str, stop: &dyn Fn() -> bool) -> Result<String, Fault> {
    let number = number.map_err(|_| Fault::Unreadable)?;
    if number == "-1" {
        return Err(Fault::Busy);
    }
    loop {
        if stop() {
            let _ = strings(drop, &[&number]);
            return Err(Fault::Busy);
        }
        let Ok(said) = strings(take, &[&number, "100"]) else {
            // Nobody will fetch it now: what it opened has to be closed.
            let _ = strings(drop, &[&number]);
            return Err(Fault::Unreadable);
        };
        if let Some(answer) = said.strip_prefix('=') {
            return Ok(answer.to_string());
        }
        if let Some(name) = said.strip_prefix('!') {
            return Err(fault(name));
        }
    }
}

/// The folders chosen in Android's picker.
struct Folders;

#[derive(Deserialize, Default)]
#[serde(default)]
struct Read {
    id: String,
    cut: bool,
    unread: usize,
    files: Vec<(String, u64)>,
}

fn listing(kind: Kind, read: &Read) -> Listing {
    let mut out = Listing::new(identity::split_document_id(&read.id).0.to_string(), PathBuf::new());
    (out.cut, out.unread) = (read.cut, read.unread);
    let _ = read.files.iter().all(|(rel, size)| out.file(kind, rel, *size));
    out
}

impl Files for Folders {
    fn may_read(&self, kind: Kind) -> bool {
        // Only a clear no counts: a bridge that fails says nothing about the folder.
        strings("mediaMayRead", &[kind_name(kind)]).map_or(true, |s| s != "false")
    }

    fn list(&self, kind: Kind, _: Option<&str>, stop: &dyn Fn() -> bool) -> Result<Scan, Fault> {
        let answer = job(strings("mediaList", &[kind_name(kind)]), "mediaTake", "mediaDrop", stop)?;
        let read: Read = serde_json::from_str(&answer).map_err(|_| Fault::Unreadable)?;
        if read.id.is_empty() {
            return Ok(Scan::ChooseFolder);
        }
        Ok(Scan::Found(vec![listing(kind, &read)]))
    }

    fn open(&self, kind: Kind, root: &Root, rel: &str, stop: &dyn Fn() -> bool) -> Result<Span, Fault> {
        let answer = job(strings("mediaOpen", &[kind_name(kind), &root.id, rel]), "mediaTake", "mediaDrop", stop)?;
        let mut parts = answer.split(',');
        let fd = parts.next().and_then(|n| n.parse::<i32>().ok()).filter(|n| *n >= 0).ok_or(Fault::Unreadable)?;
        // SAFETY: Android's side let go of this descriptor for us, once with every answer.
        let file = unsafe { File::from_raw_fd(fd) };
        let mut next = || parts.next().and_then(|n| n.parse::<u64>().ok()).ok_or(Fault::BadRange);
        let (offset, len) = (next()?, next()?);
        Span::part(file, offset, len)
    }
}

/// Pictures of posters and covers. A film's own picture is made by the player when it is paused.
struct Probe;

impl Source for Probe {
    fn engine(&self) -> String {
        ENGINE.into()
    }

    fn picture(&self, ask: Ask, stop: &dyn Fn() -> bool) -> io::Result<Option<Picture>> {
        if !ask.poster {
            return Ok(None);
        }
        let (offset, len) = (ask.file.offset.to_string(), ask.file.len.to_string());
        let fd = ask.file.file.into_raw_fd().to_string();
        match job(strings("mediaPicture", &[&fd, &offset, &len]), "mediaPictureTake", "mediaPictureDrop", stop) {
            Ok(answer) => Ok(small(&answer)),
            // A decoder hangs in it: it would again.
            Err(Fault::TimedOut) => Ok(None),
            Err(f) => Err(io::Error::other(fault_name(f))),
        }
    }
}

/// `width,height,pixels`, believed only as far as it adds up.
fn small(answer: &str) -> Option<Picture> {
    let mut parts = answer.splitn(3, ',');
    let mut side = || parts.next()?.parse::<u16>().ok();
    let (w, h) = (side()?, side()?);
    let bytes = base64::engine::general_purpose::STANDARD.decode(parts.next()?).ok()?;
    if bytes.len() % 2 != 0 {
        return None;
    }
    Picture::new(w, h, bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect())
}

/// Android's own player, in its process.
struct System {
    data: PathBuf,
    files: Arc<dyn Files>,
}

/// The player that is there, from its making until its end was told.
static LINK: Mutex<Option<Arc<Link>>> = Mutex::new(None);

impl Playback for System {
    fn player(&self, sid: u64, queue: Queue, notify: Notify) -> Result<Box<dyn desk::Player>, Fault> {
        let mut now = lock(&LINK);
        if now.is_some() {
            return Err(Fault::Busy);
        }
        let link = Arc::new(Link { sid, queue, notify, data: self.data.clone(), files: self.files.clone(), said: Mutex::default(), wanted: AtomicU64::new(0), began: AtomicBool::new(false) });
        *now = Some(link.clone());
        Ok(Box::new(Proxy(link)))
    }
}

#[derive(Default)]
struct Said {
    /// The title it was about last.
    item: u64,
    /// The highest number a title was given.
    items: u64,
    words: u64,
    state: Option<State>,
    audio: Vec<Track>,
    subs: Vec<Track>,
}

struct Link {
    sid: u64,
    queue: Queue,
    notify: Notify,
    data: PathBuf,
    files: Arc<dyn Files>,
    said: Mutex<Said>,
    /// The number of the player's last wish for another title.
    wanted: AtomicU64,
    began: AtomicBool,
}

/// What `desk::Player` is on this side: it hands on and remembers, and waits for nobody.
struct Proxy(Arc<Link>);

fn numbers(file: Option<Span>) -> [String; 3] {
    match file {
        Some(s) => [s.file.into_raw_fd().to_string(), s.offset.to_string(), s.len.to_string()],
        None => ["-1".into(), "0".into(), "0".into()],
    }
}

impl Link {
    fn about(&self, media: &Media, file: &Span) -> About {
        let index = self.queue.title.parts.iter().position(|p| p.rel == media.rel).unwrap_or(self.queue.first);
        About {
            media: media.clone(), offset: file.offset, name: self.queue.title.parts.get(index).map_or_else(String::new, |p| p.title.clone()),
            count: self.queue.title.parts.len(), index, series: (self.queue.title.shape == Shape::Series).then(|| self.queue.title.rel.clone()),
            audio: String::new(), sub: String::new(), look: String::new(), resume: self.queue.resume_after_sleep,
        }
    }

    /// Hands a title over; `call` and its first arguments say how.
    fn hand(&self, call: &str, first: &[String], item: u64, about: &About, at_ms: u64, file: Span, beside: Option<Span>) -> Result<String, String> {
        let json = serde_json::to_string(about).map_err(|e| e.to_string())?;
        let mut args = first.to_vec();
        args.extend([item.to_string(), about.index.to_string(), kind_name(about.media.kind).into(), at_ms.to_string(), json]);
        args.extend(numbers(Some(file)));
        args.extend(numbers(beside));
        strings(call, &args.iter().map(String::as_str).collect::<Vec<_>>())
    }

    /// The player wants the part `index`: opened anew, on a thread, and only for the wish it was asked with.
    fn part(self: Arc<Self>, n: u64, index: usize) {
        self.wanted.store(n, Ordering::Relaxed);
        let link = self.clone();
        let opened = std::thread::Builder::new().name("media-part".into()).spawn(move || {
            if let Err(f) = link.open(n, index) {
                log::warn!("media: part {index}: {f:?}");
                let _ = strings("mediaNoTitle", &[&link.sid.to_string(), &n.to_string(), &fault_name(f)]);
            }
        });
        if opened.is_err() {
            let _ = strings("mediaNoTitle", &[&self.sid.to_string(), &n.to_string(), "Busy"]);
        }
    }

    fn open(&self, n: u64, index: usize) -> Result<(), Fault> {
        let (kind, root) = (self.queue.kind, &self.queue.root);
        let part = self.queue.title.parts.get(index).ok_or(Fault::Gone)?;
        let stop = || self.wanted.load(Ordering::Relaxed) != n;
        let file = self.files.open(kind, root, &part.rel, &stop)?;
        let media = backend::identify(kind, root, &part.rel, &file).map_err(|_| Fault::Unreadable)?;
        let beside = part.subs.iter().find_map(|s| self.files.open(kind, root, s, &stop).ok());
        // A song starts at its start. An episode goes on where it stopped, when that is sure and it wasn't watched to its end.
        let at_ms = if kind == Kind::Video { self.place(&media) } else { 0 };
        let item = {
            let mut said = lock(&self.said);
            said.items += 1;
            said.items
        };
        let about = self.about(&media, &file);
        self.hand("mediaTitle", &[self.sid.to_string(), n.to_string()], item, &about, at_ms, file, beside).map(drop).map_err(|_| Fault::Busy)
    }

    fn place(&self, media: &Media) -> u64 {
        let Ok(view) = Store::new(&self.data).look() else { return 0 };
        match identity::resume(media, view.items.iter().map(|i| (&i.media, i.number()))) {
            Resume::Continue(i) => view.items.get(i).filter(|i| !i.done).map_or(0, |i| i.pos_ms),
            _ => 0,
        }
    }

    /// A line of `MediaCore`: the word, the title it is about, and what belongs to it.
    fn hear(&self, line: &str) {
        let mut parts = line.splitn(3, '|');
        let (word, item, rest) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
        if word == "closed" {
            return self.close(item == "1");
        }
        let mut said = lock(&self.said);
        let item = item.parse::<u64>().ok().filter(|n| *n > 0).unwrap_or(said.item);
        said.words += 1;
        // A title that fails while it opens was never the one the library shows: told of that one, or nobody would hear it.
        let item = if word == "failed" { said.item } else { item };
        let tag = Tag { sid: self.sid, item, gen: 0, n: said.words };
        let signal = match word {
            "ready" => {
                if said.item != item {
                    (said.audio, said.subs) = (vec![], vec![]);
                }
                said.item = item;
                Signal::Ready(tag)
            }
            "tracks" => {
                (said.audio, said.subs) = tracks(rest);
                return;
            }
            "state" => {
                let Some(state) = heard_state(item, rest, &said) else { return };
                said.state = Some(state.clone());
                Signal::State { tag, state, chapters: 0, current: None }
            }
            "settled" => Signal::Settled { tag, pos_us: rest.parse::<i64>().unwrap_or(0) * 1000 },
            "stalled" => Signal::Stalled(tag),
            "nojumps" => Signal::NoJumps(tag),
            "audiolost" => Signal::AudioLost(tag),
            "ended" => Signal::Ended(tag),
            "failed" => Signal::Failed(tag, fault(rest)),
            _ => return,
        };
        drop(said);
        (self.notify)(signal);
    }

    /// The one end there is, whoever says it first.
    fn close(&self, durable: bool) {
        if lock(&LINK).take_if(|l| l.sid == self.sid).is_none() {
            return;
        }
        self.wanted.store(u64::MAX, Ordering::Relaxed);
        lock(&self.said).state = None;
        (self.notify)(Signal::Closed { sid: self.sid, durable });
    }
}

fn phase(number: i64) -> Phase {
    [Phase::Opening, Phase::Buffering, Phase::Playing, Phase::Paused, Phase::Ended, Phase::Failed].get(number.max(0) as usize).copied().unwrap_or(Phase::Failed)
}

/// `phase|pos ms|at ns|length ms|sound|subtitles`
fn heard_state(item: u64, rest: &str, said: &Said) -> Option<State> {
    let n: Vec<i64> = rest.split('|').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    let [now, pos, at, dur, audio, sub] = n[..] else { return None };
    let us = |ms: i64| ms.max(0) as u64 * 1000;
    Some(State {
        item, phase: phase(now), pos_us: us(pos), at_mono_ns: at.max(0) as u64, dur_us: (dur > 0).then(|| us(dur)), audio: said.audio.clone(), subs: said.subs.clone(),
        audio_now: (audio >= 0).then_some(audio), sub_now: (sub >= 0).then_some(sub),
    })
}

impl desk::Player for Proxy {
    fn load(&mut self, load: Load) -> io::Result<()> {
        let link = &self.0;
        // Only the first title comes from here: the player asks for the others itself.
        if link.began.swap(true, Ordering::Relaxed) {
            return Err(io::Error::other("the player goes on by itself"));
        }
        {
            let mut said = lock(&link.said);
            (said.item, said.items) = (load.item, load.item);
        }
        let mut about = link.about(&load.media, &load.file);
        (about.audio, about.sub, about.look) = (load.audio, load.sub, load.look.id().into());
        match link.hand("mediaStart", &[link.sid.to_string()], load.item, &about, load.at_ms, load.file, load.subtitles) {
            Ok(yes) if yes == "true" => Ok(()),
            other => {
                lock(&LINK).take_if(|l| l.sid == link.sid);
                Err(io::Error::other(other.err().unwrap_or_else(|| "another player is still there".into())))
            }
        }
    }

    fn send(&mut self, command: Command) {
        let word = match command {
            Command::Play => "play",
            Command::Pause => "pause",
            Command::Quit => "quit",
            // Everything else is asked for on the player's own page.
            _ => return,
        };
        let _ = strings("mediaCommand", &[&self.0.sid.to_string(), word]);
    }

    fn state(&self) -> Option<State> {
        lock(&self.0.said).state.clone()
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        // Made, but never given a title: nothing will ever say that it ended.
        if !self.0.began.load(Ordering::Relaxed) {
            lock(&LINK).take_if(|l| l.sid == self.0.sid);
        }
    }
}

fn link(sid: i64) -> Option<Arc<Link>> {
    lock(&LINK).clone().filter(|l| l.sid as i64 == sid)
}

fn text_of<'local>(env: &mut jni::EnvUnowned<'local>, s: &JString<'local>) -> String {
    env.with_env(|env| Ok::<_, jni::errors::Error>(s.try_to_string(env).unwrap_or_default())).resolve::<jni::errors::LogErrorAndDefault>()
}

#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_HandheldActivity_nativeMediaTell<'local>(mut env: jni::EnvUnowned<'local>, _: JObject<'local>, sid: i64, what: JString<'local>) {
    let what = text_of(&mut env, &what);
    if let Some(link) = link(sid) {
        link.hear(&what);
    }
}

#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_HandheldActivity_nativeMediaPart(_: *mut jni::sys::JNIEnv, _: jni::sys::jobject, sid: i64, n: i64, index: i32) {
    if let (Some(link), Ok(n), Ok(index)) = (link(sid), u64::try_from(n), usize::try_from(index)) {
        link.part(n, index);
    }
}

#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_HandheldActivity_nativeMediaGone(_: *mut jni::sys::JNIEnv, _: jni::sys::jobject, sid: i64) {
    if let Some(link) = link(sid) {
        log::warn!("media: the player is gone without a word");
        link.close(false);
    }
}

#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_HandheldActivity_nativeMediaPicked<'local>(mut env: jni::EnvUnowned<'local>, _: JObject<'local>, request: JString<'local>, outcome: JString<'local>) {
    let (request, outcome) = (text_of(&mut env, &request), text_of(&mut env, &outcome));
    if let Ok(request) = request.parse() {
        picked(request, &outcome);
    }
}

// ---- the player's process ----------------------------------------------------------------------------------------------

// ---- the journal ----

enum Write {
    Place(Note, Why),
    Series(Series),
    End,
}

/// One player's page and its journal, known to the Java side by a number: a word that comes after the end finds nobody.
struct Page {
    model: Mutex<Model>,
    journal: mpsc::Sender<Write>,
    writer: Mutex<Option<std::thread::JoinHandle<bool>>>,
    leaving: Arc<AtomicBool>,
    /// The title whose subtitles are still wanted; none once the player leaves.
    reading: Arc<AtomicU64>,
}

/// An open file with subtitles, and the part of it that is meant.
struct Words {
    file: File,
    offset: u64,
    len: u64,
}

/// Whether a title is still the one whose subtitles are read.
struct Wanted {
    item: u64,
    now: Arc<AtomicU64>,
}

impl Wanted {
    fn still(&self) -> bool {
        self.now.load(Ordering::Relaxed) == self.item
    }
}

/// Stops reading for a title nobody watches any more.
struct Watched<'a, R> {
    from: R,
    wanted: &'a Wanted,
}

impl<R: io::Read> io::Read for Watched<'_, R> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        if !self.wanted.still() {
            return Err(io::Error::other("no longer wanted"));
        }
        self.from.read(into)
    }
}

static PAGES: Mutex<BTreeMap<i64, Arc<Page>>> = Mutex::new(BTreeMap::new());

fn page(number: i64) -> Option<Arc<Page>> {
    lock(&PAGES).get(&number).cloned()
}

fn data() -> PathBuf {
    pocket_ui::platform::android::data_dir().join("handheld")
}

/// Everything that is written, on a thread of its own: the film never waits for the card. True: all of it is there for certain.
fn write(data: &Path, heard: mpsc::Receiver<Write>, leaving: &AtomicBool, trouble: impl Fn(bool)) -> bool {
    let store = Store::new(data);
    let mut session = match store.begin(|| leaving.load(Ordering::Relaxed)) {
        Ok(session) => Some(session),
        Err(e) => {
            log::warn!("media: no journal: {e:?}");
            trouble(true);
            None
        }
    };
    let (mut lost, mut told) = (session.is_none(), session.is_none());
    loop {
        match heard.recv_timeout(Duration::from_secs(1)) {
            Ok(Write::Place(note, why)) => {
                if let Some(s) = session.as_mut() {
                    lost |= s.store(note, why, Instant::now()).is_err();
                }
            }
            Ok(Write::Series(series)) => {
                if let Err(e) = store.set_series(series) {
                    log::warn!("media: the series isn't kept: {e:?}");
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(s) = session.as_mut() {
                    s.tick(Instant::now());
                }
            }
            Ok(Write::End) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        let now = lost || session.as_ref().is_some_and(|s| s.in_trouble(Instant::now()));
        if now != told {
            told = now;
            trouble(now);
        }
    }
    session.is_some_and(|s| s.finish(Instant::now())) && !lost
}

impl Page {
    fn open(data: PathBuf) -> i64 {
        static LAST: AtomicI64 = AtomicI64::new(0);
        let number = LAST.fetch_add(1, Ordering::Relaxed) + 1;
        let (journal, heard) = mpsc::channel();
        let leaving = Arc::new(AtomicBool::new(false));
        let given_up = leaving.clone();
        let trouble = move |on| {
            if let Some(page) = page(number) {
                lock(&page.model).unsaved = on;
            }
        };
        let writer = std::thread::Builder::new().name("media-journal".into()).spawn(move || write(&data, heard, &given_up, trouble));
        let mut model = Model::new();
        model.unsaved = writer.is_err();
        lock(&PAGES).insert(number, Arc::new(Page { model: Mutex::new(model), journal, writer: Mutex::new(writer.ok()), leaving, reading: Arc::default() }));
        number
    }

    /// A title comes. Its subtitles are read on a thread of their own: a card that hangs holds up neither BACK nor the film.
    fn take(self: &Arc<Self>, item: u64, about: About, beside: Option<Words>) {
        self.reading.store(item, Ordering::Relaxed);
        lock(&self.model).take(item, about);
        if let Some(words) = beside {
            self.read_beside(item, move |wanted| {
                let span = Span::part(words.file, words.offset, words.len).map_err(|f| log::warn!("media: subtitles: {f:?}")).ok()?;
                Srt::read(Watched { from: span.reader(), wanted }).map_err(|e| log::warn!("media: subtitles: {e:?}")).ok()
            });
        }
    }

    fn read_beside(self: &Arc<Self>, item: u64, read: impl FnOnce(&Wanted) -> Option<Srt> + Send + 'static) {
        let page = Arc::downgrade(self);
        let wanted = Wanted { item, now: self.reading.clone() };
        let work = move || {
            let Some(srt) = read(&wanted) else { return };
            if let Some(page) = page.upgrade().filter(|_| wanted.still()) {
                lock(&page.model).beside(item, srt);
            }
        };
        if std::thread::Builder::new().name("media-words".into()).spawn(work).is_err() {
            log::warn!("media: subtitles: no thread");
        }
    }

    fn store(&self, item: u64, pos_ms: i64, dur_ms: i64, why: i32) {
        let note = {
            let model = lock(&self.model);
            let Some(about) = model.titles.get(&item) else { return };
            let (pos_ms, dur_ms) = (pos_ms.max(0) as u64, dur_ms.max(0) as u64);
            let sub = if model.state.sub_now.is_none() && !model.state.subs.is_empty() { NO_SUBTITLES.into() } else { Model::lang(&model.state.subs, model.state.sub_now) };
            let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |t| t.as_secs() as i64);
            Note { item: about.media.clone(), pos_ms, dur_ms, done: playlist::is_done(pos_ms, dur_ms), audio: Model::lang(&model.state.audio, model.state.audio_now), sub, at }
        };
        let why = [Why::Tick, Why::Pause, Why::Seek, Why::Switch, Why::Sleep, Why::End].get(why.max(0) as usize).copied().unwrap_or(Why::Other);
        let _ = self.journal.send(Write::Place(note, why));
    }

    /// Waits for the card.
    fn finish(&self) -> bool {
        self.reading.store(0, Ordering::Relaxed);
        let Some(writer) = lock(&self.writer).take() else { return false };
        self.leaving.store(true, Ordering::Relaxed);
        let _ = self.journal.send(Write::End);
        writer.join().unwrap_or(false)
    }

    fn done(&self, (op, keep): (Op, bool)) -> Op {
        if keep {
            if let Some(series) = lock(&self.model).series() {
                let _ = self.journal.send(Write::Series(series));
            }
        }
        op
    }

    /// The film as it stands becomes its small picture in the library, also where it was known to have none.
    fn still(&self, (w, h, px): (u16, u16, Vec<u16>)) {
        let Some(about) = lock(&self.model).about.clone() else { return };
        let (Some(picture), Ok(any)) = (Picture::new(w, h, px), File::open("/dev/null")) else { return };
        // The name is made of numbers only; nothing is read from the file here.
        let span = Span { file: any, offset: about.offset, len: about.media.size, mtime: about.media.mtime };
        let root = Root { id: about.media.root.clone(), dir: PathBuf::new() };
        let key = Key::new(about.media.kind, &root, &about.media.rel, &span, ENGINE);
        if let Err(e) = Cache::new(&data()).store(&key, Some(&picture)) {
            log::warn!("media: the picture isn't kept: {e}");
        }
    }
}

// ---- painting ----

/// What the drawing thread has: the context's things and the page as pixels.
struct Drawing {
    page: i64,
    screen: media_gl::Screen,
    text: Text,
    scaler: pocket_ui::scaled_layout::ScaledFrame,
    pixels: Vec<u32>,
    painted: Option<(View, (u32, u32))>,
    /// The rows of the page above and below the film.
    bands: (i32, i32),
    words: Option<(String, (u32, u32))>,
}

thread_local! {
    static DRAWING: std::cell::RefCell<Option<Drawing>> = const { std::cell::RefCell::new(None) };
}

/// The app's looks as the library's process has them, for the thread that paints.
fn settle_look() {
    let data = data();
    let settings = pocket_ui::settings::Settings::load(&data);
    pocket_ui::button_prompts::set(settings.prompts);
    pocket_ui::font_style::set(settings.font);
    pocket_ui::font_style::set_retro_letters(settings.retro_letters);
    pocket_ui::palette::set_colours(settings.colours);
    let theme = settings.custom_theme.as_deref().and_then(|slug| pocket_ui::custom_theme::load_theme(&pocket_ui::custom_theme::current_dirs(&data), slug));
    pocket_ui::palette::set_custom_theme(theme);
    pocket_ui::i18n::set(settings.language.unwrap_or_else(pocket_ui::i18n::Lang::system_default));
    type_scale::set(settings.text_size);
    read_display();
}

fn read_display() -> bool {
    type_scale::refresh_android_display(|| strings("displayDensity", &[]).unwrap_or_default())
}

impl Drawing {
    fn frame(&mut self, page: &Page, view: (u32, u32), matrix: Option<[f32; 16]>, film: (u32, u32)) -> bool {
        let mut model = lock(&page.model);
        if std::mem::take(&mut model.fresh) {
            self.screen.forget();
        }
        let before = self.screen.seen() && matrix.is_none();
        let shows = self.screen.film(matrix, film, view);
        let fresh = !before && self.screen.seen();
        let now = model.view(desk::now_ms(), desk::now_ns(), self.screen.seen());
        model.painted = Some(now.clone());
        drop(model);
        self.screen.show(Look::from_id(now.look), view, now.dark || now.music);
        // A driver that refused the picture says so only here.
        let shows = shows && (!fresh || self.screen.sound());
        if !shows {
            self.screen.forget();
        }
        if now.dark {
            return shows;
        }
        if now.shown {
            let same = View { words: String::new(), ..now.clone() };
            if self.painted.as_ref().is_none_or(|(v, size)| *v != same || *size != view) {
                self.paint(page, &now, view);
                self.painted = Some((same, view));
            }
        }
        let bottom = if now.shown && !now.full { self.bands.1 } else { view.1 as i32 };
        if !now.words.is_empty() && !(now.shown && now.full) {
            if self.words.as_ref().is_none_or(|(w, size)| *w != now.words || *size != view) {
                let (w, h, px) = subtitle(&mut self.text, &now.words, view);
                self.screen.set_words(&px, (w, h));
                self.words = Some((now.words.clone(), view));
            }
            self.screen.show_words(bottom - margin(view), view);
        }
        if now.shown {
            if now.full {
                self.screen.show_page(0, view.1 as i32);
            } else {
                self.screen.show_page(0, self.bands.0);
                self.screen.show_page(self.bands.1, view.1 as i32);
            }
        }
        shows
    }

    fn paint(&mut self, page: &Page, now: &View, view: (u32, u32)) {
        self.pixels.resize(view.0 as usize * view.1 as usize, 0);
        let at = media_page::painted(&mut self.scaler, &mut self.pixels, &mut self.text, now, view);
        self.bands = at.bands;
        self.screen.set_page(&self.pixels, (view.0 as i32, view.1 as i32));
        let mut model = lock(&page.model);
        (model.bar, model.hits) = (at.bar, at.hits);
    }
}

fn margin(view: (u32, u32)) -> i32 {
    (view.0.min(view.1) / 30) as i32
}

/// How dark the ground under the subtitles is, of 255; the letters themselves are solid.
const GROUND_ALPHA: u32 = 0xd0;
const GROUND: u32 = 0x101014;
const SUBTITLE_LINES: usize = 4;

/// The subtitles in the screen's own pixels, coverage in the top byte. The film's words are never translated.
fn subtitle(text: &mut Text, words: &str, view: (u32, u32)) -> (i32, i32, Vec<u32>) {
    let px = (view.1 / 18).min(view.0 / 22).clamp(20, 96);
    let px = if retro::on() { (px + 4) / 8 * 8 } else { px };
    // Sizes here are the screen's pixels, whatever the page around them is laid out on.
    pocket_ui::scaled_layout::with_step(view, view, || {
        let tall = type_scale::px(px) as i32;
        let (pad_x, pad_y, step) = (tall * 2 / 3, tall / 3, tall * 5 / 4);
        let max = view.0 as i32 - 2 * margin(view) - 2 * pad_x;
        text.literal(|text| {
            let mut lines: Vec<String> = Vec::new();
            for line in words.lines() {
                let room = SUBTITLE_LINES.saturating_sub(lines.len());
                if room > 0 {
                    lines.extend(text.wrap_prose_at_most(Face::Body, px, line, max, room));
                }
            }
            let widths: Vec<i32> = lines.iter().map(|l| text.width(Face::Body, px, l)).collect();
            let w = widths.iter().max().copied().unwrap_or(0).min(max) + 2 * pad_x;
            let h = tall + (lines.len() as i32 - 1).max(0) * step + 2 * pad_y;
            let mut buf = vec![0xff00_0000 | GROUND; (w * h) as usize];
            let mut c = Canvas::new(&mut buf, w as u32, h as u32);
            for (i, (line, width)) in lines.iter().zip(&widths).enumerate() {
                text.draw(&mut c, Face::Body, px, (w - width) / 2, pad_y + tall * 4 / 5 + i as i32 * step, 0xffffff, line);
            }
            for p in buf.iter_mut() {
                let alpha = if *p & 0xffffff == GROUND { GROUND_ALPHA } else { 0xff };
                *p = *p & 0xffffff | alpha << 24;
            }
            (w, h, buf)
        })
    })
}

// ---- called by MediaActivity ----

fn ops<'local>(env: &mut jni::EnvUnowned<'local>, op: Op) -> jni::sys::jlongArray {
    env.with_env(|env| {
        let out = env.new_long_array(2)?;
        out.set_region(env, 0, &op)?;
        Ok::<_, jni::errors::Error>(out.into_raw())
    })
    .resolve::<jni::errors::LogErrorAndDefault>()
}

#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_MediaActivity_nativeSetup<'local>(mut env: jni::EnvUnowned<'local>, _: JClass<'local>, place: JObject<'local>, language: JString<'local>, television: bool) {
    android_logger::init_once(android_logger::Config::default().with_tag("PocketMedia").with_max_level(log::LevelFilter::Info));
    super::stdio_to_log();
    let language = text_of(&mut env, &language);
    env.with_env(|env| {
        let vm = env.get_java_vm()?;
        // SAFETY: both belong to the call that is running; `initialize` takes a reference of its own.
        if let Err(e) = unsafe { pocket_ui::platform::android::initialize(vm.get_raw(), place.as_raw()) } {
            log::error!("media: bridge: {e}");
        }
        Ok::<_, jni::errors::Error>(())
    })
    .resolve::<jni::errors::LogErrorAndDefault>();
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let data = data();
        std::env::set_var("LANG", language);
        std::env::set_var("POCKETUI_DATA", &data);
        std::env::set_var("HOME", &data);
        pocket_ui::tv_mode::set(television);
    });
}

#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_MediaActivity_nativeOpen(_: *mut jni::sys::JNIEnv, _: jni::sys::jclass) -> i64 {
    Page::open(data())
}

#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_MediaActivity_nativeClose(_: *mut jni::sys::JNIEnv, _: jni::sys::jclass, number: i64) {
    lock(&PAGES).remove(&number);
}

#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_MediaActivity_nativeTake<'local>(
    mut env: jni::EnvUnowned<'local>, _: JClass<'local>, number: i64, item: i64, about: JString<'local>, beside: i32, offset: i64, length: i64,
) {
    // SAFETY: Java let go of the descriptor for this call.
    let beside = (beside >= 0).then(|| unsafe { File::from_raw_fd(beside) });
    let about = text_of(&mut env, &about);
    let (Some(page), Ok(about)) = (page(number), serde_json::from_str::<About>(&about)) else { return };
    let words = beside.and_then(|file| Some(Words { file, offset: u64::try_from(offset).ok()?, len: u64::try_from(length).ok()? }));
    page.take(item.max(0) as u64, about, words);
}

#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_MediaActivity_nativeResumes(_: *mut jni::sys::JNIEnv, _: jni::sys::jclass, number: i64) -> bool {
    page(number).is_some_and(|page| lock(&page.model).about.as_ref().is_some_and(|about| about.resume))
}

#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_MediaActivity_nativeState(
    _: *mut jni::sys::JNIEnv, _: jni::sys::jclass, number: i64, now: i32, pos_ms: i64, at_ns: i64, dur_ms: i64, audio: i32, _sub: i32,
) {
    let Some(page) = page(number) else { return };
    let mut model = lock(&page.model);
    let us = |ms: i64| ms.max(0) as u64 * 1000;
    let s = &mut model.state;
    (s.phase, s.pos_us, s.at_mono_ns, s.dur_us) = (phase(now.into()), us(pos_ms), at_ns.max(0) as u64, (dur_ms > 0).then(|| us(dur_ms)));
    if audio >= 0 {
        s.audio_now = Some(audio.into());
    }
}

#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_MediaActivity_nativeTracks<'local>(mut env: jni::EnvUnowned<'local>, _: JClass<'local>, number: i64, lines: JString<'local>, audio: i32) -> jni::sys::jlongArray {
    let lines = text_of(&mut env, &lines);
    let op = page(number).map_or(NOTHING, |p| lock(&p.model).tracks(&lines, audio.into()));
    ops(&mut env, op)
}

#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_MediaActivity_nativeWords<'local>(mut env: jni::EnvUnowned<'local>, _: JClass<'local>, number: i64, shown: JString<'local>) {
    let shown = text_of(&mut env, &shown);
    if let Some(page) = page(number) {
        lock(&page.model).inside = shown;
    }
}

#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_MediaActivity_nativeNote(_: *mut jni::sys::JNIEnv, _: jni::sys::jclass, number: i64, what: i32) {
    if let Some(page) = page(number) {
        let mut model = lock(&page.model);
        model.note = what;
        if what != 0 {
            model.desk.wake(desk::now_ms());
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_MediaActivity_nativeEnded<'local>(mut env: jni::EnvUnowned<'local>, _: JClass<'local>, number: i64) -> jni::sys::jlongArray {
    let op = page(number).map_or(QUIT, |p| lock(&p.model).ended());
    ops(&mut env, op)
}

#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_MediaActivity_nativeTick<'local>(mut env: jni::EnvUnowned<'local>, _: JClass<'local>, number: i64, ms: i64) -> jni::sys::jlongArray {
    let op = page(number).map_or(NOTHING, |p| lock(&p.model).tick(ms.max(0) as u64));
    ops(&mut env, op)
}

#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_MediaActivity_nativeKey<'local>(mut env: jni::EnvUnowned<'local>, _: JClass<'local>, number: i64, code: i32, action: i32) -> jni::sys::jlongArray {
    // A keyboard's and a headset's keys beside the pad's.
    let button = pocket_ui::pad::android::button(code).or(match code {
        66 | 62 | 79 | 85 | 126 | 127 => Some(Button::East),
        111 => Some(Button::South),
        87 => Some(Button::R1),
        88 => Some(Button::L1),
        _ => None,
    });
    let op = match (page(number), button) {
        (Some(page), Some(button)) => {
            let done = {
                let mut model = lock(&page.model);
                match action {
                    0 => {
                        let state = model.state.clone();
                        model.desk.released(&state).map_or((NOTHING, false), |act| model.act(act))
                    }
                    _ => model.key(button, action == 2),
                }
            };
            page.done(done)
        }
        _ => NOTHING,
    };
    ops(&mut env, op)
}

#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_MediaActivity_nativeTouch<'local>(mut env: jni::EnvUnowned<'local>, _: JClass<'local>, number: i64, action: i32, finger: i32, x: f32, y: f32) -> jni::sys::jlongArray {
    let op = page(number).map_or(NOTHING, |page| {
        let done = lock(&page.model).touch(action, finger, x, y);
        page.done(done)
    });
    ops(&mut env, op)
}

/// Whether the screen would say something else by now.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_MediaActivity_nativeChanged(_: *mut jni::sys::JNIEnv, _: jni::sys::jclass, number: i64) -> bool {
    page(number).is_some_and(|page| {
        let model = lock(&page.model);
        let Some(painted) = &model.painted else { return true };
        let now = model.view(desk::now_ms(), desk::now_ns(), true);
        // Whether the page covers the film is the drawing thread's to know.
        View { full: painted.full, ..now } != *painted
    })
}

#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_MediaActivity_nativeStore(_: *mut jni::sys::JNIEnv, _: jni::sys::jclass, number: i64, item: i64, pos_ms: i64, dur_ms: i64, why: i32) {
    if let Some(page) = page(number) {
        page.store(item.max(0) as u64, pos_ms, dur_ms, why);
    }
}

#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_MediaActivity_nativeFinish(_: *mut jni::sys::JNIEnv, _: jni::sys::jclass, number: i64) -> bool {
    page(number).is_some_and(|page| page.finish())
}

#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_MediaActivity_nativeDisplay(_: *mut jni::sys::JNIEnv, _: jni::sys::jclass) {
    read_display();
}

#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_MediaActivity_nativeGlMade(_: *mut jni::sys::JNIEnv, _: jni::sys::jclass, number: i64) {
    settle_look();
    let drawing = media_gl::Screen::new().map_err(|e| log::error!("media: screen: {e}")).ok().map(|screen| Drawing {
        page: number, screen, text: Text::new(), scaler: Default::default(), pixels: vec![], painted: None, bands: (0, 0), words: None,
    });
    DRAWING.with(|d| *d.borrow_mut() = drawing);
}

fn drawing<R>(number: i64, with: impl FnOnce(&mut Drawing) -> R) -> Option<R> {
    DRAWING.with(|d| d.borrow_mut().as_mut().filter(|d| d.page == number).map(with))
}

#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_MediaActivity_nativeGlTexture(_: *mut jni::sys::JNIEnv, _: jni::sys::jclass, number: i64) -> i32 {
    drawing(number, |d| d.screen.texture() as i32).unwrap_or(0)
}

#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_MediaActivity_nativeGlUntexture(_: *mut jni::sys::JNIEnv, _: jni::sys::jclass, number: i64, name: i32) {
    drawing(number, |d| d.screen.untexture(name as u32));
}

#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_MediaActivity_nativeGlDraw<'local>(
    mut env: jni::EnvUnowned<'local>, _: JClass<'local>, number: i64, w: i32, h: i32, matrix: JFloatArray<'local>, film_w: i32, film_h: i32,
) -> bool {
    let matrix = if matrix.is_null() {
        None
    } else {
        env.with_env(|env| {
            let mut m = [0f32; 16];
            matrix.get_region(env, 0, &mut m)?;
            Ok::<_, jni::errors::Error>(Some(m))
        })
        .resolve::<jni::errors::LogErrorAndDefault>()
    };
    let size = |w: i32, h: i32| (w.max(0) as u32, h.max(0) as u32);
    let Some(page) = page(number) else { return true };
    drawing(number, |d| d.frame(&page, (w.max(1) as u32, h.max(1) as u32), matrix, size(film_w, film_h))).unwrap_or(false)
}

#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_MediaActivity_nativeGlStill(_: *mut jni::sys::JNIEnv, _: jni::sys::jclass, number: i64) {
    if let (Some(page), Some(Some(still))) = (page(number), drawing(number, |d| d.screen.still())) {
        page.still(still);
    }
}
