//! The app's end of a film: starts the film's process, gives it orders and says what comes back ([`desk::Player`]).
//!
//! One thread gives the orders and looks after the process, another hears it. Every title is allowed anew right before it is sent
//! ([`Gate::start`]). The player counts as closed only when the process, and every engine it started, is really gone.

use super::host::HOST_ARG;
use super::quiet;
use super::wire::{self, Order, Packet, Packets, Phase, Said, Shown, ToHost, Why, Word};
use crate::pocket_media::backend::{Chapter, Fault, Notify, Signal, Tag};
use crate::pocket_media::desk::{self, Command, Load, Player, State, Track};
use crate::pocket_media::identity::{Kind, Media};
use crate::pocket_media_worker::{Role, Start};
use crate::type_scale::{self, TextSize};
use std::collections::{BTreeMap, VecDeque};
use std::fs::File;
use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The process saves the last place and ends in this time, or it is ended.
const ENDS_WITHIN: Duration = Duration::from_secs(8);
/// So long after that the kernel gets to do it. A process that hangs in a driver may never be gone: then the player goes on without it.
const KILLED_WITHIN: Duration = Duration::from_secs(2);
/// Between two looks at a process that should be gone, or has no room for an order.
const LOOK_EVERY: Duration = Duration::from_millis(5);
/// So many orders wait for room at most: with more the process counts as hung. What a held key repeats takes one place.
const MOST_WAITING: usize = 32;

/// Who says which engine may run.
pub trait Gate: Send + Sync {
    /// Asked right before each start. The answer counts for this one only.
    fn start<'a>(&'a self, role: Role, media: &'a File) -> Result<Start<'a>, Fault>;
    /// The hash of the engine's manifest.
    fn version(&self) -> String;
    /// It has played for so long, heard or seen. Told more than once.
    fn played(self: Arc<Self>, _time: Duration) {}
    /// The engine died over this file.
    fn died(&self, _over: &Media) {}
}

enum Do {
    Load(Box<Load>, u64),
    Send(Command),
    /// With the last silence there was when somebody wanted it.
    Play { after: u64 },
    Desk(Option<Shown>),
    /// The sound of the process with this number hangs: another one goes on from here.
    Again(u64, i64),
    Played(Duration),
    /// The engine died over the title with this number.
    Died(u64),
    /// The process with this number is gone by itself.
    Gone(u64),
    Quit,
}

/// Puts the desk's bar over the film.
#[derive(Clone)]
pub struct Bar(Sender<Do>);

impl Bar {
    pub fn show(&self, desk: Option<Shown>) {
        let _ = self.0.send(Do::Desk(desk));
    }
}

pub struct HostPlayer {
    orders: Sender<Do>,
    state: Arc<Mutex<Option<State>>>,
}

impl HostPlayer {
    /// Starts nothing yet: the process comes with the first title.
    ///
    /// On the app's own thread: subtitles get the text size it paints with.
    pub fn new(gate: Arc<dyn Gate>, data: PathBuf, sid: u64, kind: Kind, notify: Notify) -> io::Result<HostPlayer> {
        HostPlayer::watching(over, gate, data, sid, kind, notify)
    }

    /// `over`: whether a process has ended.
    fn watching(over: fn(u32) -> bool, gate: Arc<dyn Gate>, data: PathBuf, sid: u64, kind: Kind, notify: Notify) -> io::Result<HostPlayer> {
        let (orders, rx) = mpsc::channel();
        let state = Arc::<Mutex<Option<State>>>::default();
        let life = Life { over, gate, data, sid, window: kind == Kind::Video, large: type_scale::get() == TextSize::Large, notify, state: state.clone(), orders: orders.clone(), n: 0, item: 0, last: None, subs_ms: 0, wish: 0, dark: false, hosts: 0, host: None, durable: true };
        std::thread::Builder::new().name("media-player".into()).spawn(move || life.run(rx))?;
        Ok(HostPlayer { orders, state })
    }

    /// [`Player::load`] for a title that was wished for after silence `after`. If there was one since, it is opened and stays paused.
    pub fn load_after(&mut self, load: Load, after: u64) -> io::Result<()> {
        self.orders.send(Do::Load(Box::new(load), after)).map_err(|_| io::ErrorKind::BrokenPipe.into())
    }

    pub fn bar(&self) -> Bar {
        Bar(self.orders.clone())
    }
}

impl Drop for HostPlayer {
    fn drop(&mut self) {
        let _ = self.orders.send(Do::Quit);
    }
}

impl Player for HostPlayer {
    fn load(&mut self, load: Load) -> io::Result<()> {
        self.load_after(load, quiet::last())
    }

    fn send(&mut self, command: Command) {
        let _ = self.orders.send(match command {
            Command::Quit => Do::Quit,
            Command::Play => Do::Play { after: quiet::last() },
            other => Do::Send(other),
        });
    }

    fn state(&self) -> Option<State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// A film's process, from its start to the proof of its end.
struct Host {
    /// The session, and which of its processes.
    id: (u64, u64),
    child: Child,
    packets: Arc<Packets>,
    heard: Arc<Mutex<Heard>>,
    ear: Option<std::thread::JoinHandle<()>>,
    /// Orders the socket had no room for yet, with their files, in the order they are due.
    waiting: VecDeque<(ToHost, Vec<OwnedFd>)>,
    over: fn(u32) -> bool,
}

#[derive(Default)]
struct Heard {
    workers: BTreeMap<i32, u64>,
    bye: Option<bool>,
}

struct Life {
    over: fn(u32) -> bool,
    gate: Arc<dyn Gate>,
    data: PathBuf,
    sid: u64,
    window: bool,
    large: bool,
    notify: Notify,
    state: Arc<Mutex<Option<State>>>,
    orders: Sender<Do>,
    n: u64,
    item: u64,
    /// The title at hand, to go on with in another process.
    last: Option<Box<Load>>,
    /// How much later its subtitles come, for that process too.
    subs_ms: i32,
    /// The last silence there was when somebody last wished to hear something.
    wish: u64,
    /// The screen is off.
    dark: bool,
    /// How many there were, and the one there is.
    hosts: u64,
    host: Option<Host>,
    /// Every place of every process so far is on the card.
    durable: bool,
}

/// What a film's process needs of the app's own surroundings: its screen with the graphics driver, its sound and pocket-ui's switches.
/// No other name goes along; `LD_LIBRARY_PATH` is the one the engine was checked with. `BRICK_RUN` and `BRICK_STATE` are a
/// card's run and settings folders: the headset's route file and PaperPlaneOS's TV level are there.
fn wanted(name: &str) -> bool {
    const NAMES: [&str; 11] = ["PATH", "HOME", "LANG", "TZ", "XDG_RUNTIME_DIR", "WAYLAND_DISPLAY", "SWAYSOCK", "DBUS_SESSION_BUS_ADDRESS", "XDG_CACHE_HOME", "BRICK_RUN", "BRICK_STATE"];
    const STARTS: [&str; 11] = ["POCKETUI_", "POCKET_", "PULSE_", "PIPEWIRE_", "ALSA_", "MESA_", "EGL_", "egl_wayland_", "GALLIUM_", "LIBGL_", "__EGL_"];
    NAMES.contains(&name) || STARTS.iter().any(|s| name.starts_with(s))
}

impl Life {
    fn run(mut self, rx: Receiver<Do>) {
        loop {
            let next = if self.sends_what_waits() { rx.recv_timeout(LOOK_EVERY) } else { rx.recv().map_err(RecvTimeoutError::from) };
            let order = match next {
                Ok(order) => order,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
            };
            match order {
                Do::Load(load, after) => {
                    self.subs_ms = 0;
                    self.load(load, after);
                }
                Do::Play { after } => {
                    self.wish = after;
                    self.order(Order::Play { after });
                }
                Do::Send(command) => self.send(command),
                Do::Desk(desk) => self.order(Order::Desk { desk }),
                Do::Again(host, pos_us) if host == self.hosts => {
                    if !self.end() {
                        // It still has the sound output, and another process would hang there as well.
                        self.n += 1;
                        (self.notify)(Signal::Failed(self.tag(), Fault::Audio));
                        break;
                    }
                    if let Some(mut load) = self.last.take() {
                        load.at_ms = u64::try_from(pos_us / 1000).unwrap_or(0);
                        // For the wish that found the sound hanging, not for a new one.
                        self.load(load, self.wish);
                        if self.subs_ms != 0 {
                            self.order(Order::SubtitlesLater { ms: self.subs_ms });
                        }
                    }
                }
                Do::Played(time) => self.gate.clone().played(time),
                Do::Died(item) => {
                    if let Some(load) = self.last.as_ref().filter(|l| l.item == item) {
                        self.gate.died(&load.media);
                    }
                }
                Do::Gone(host) if host == self.hosts => break,
                // Of one that was ended here.
                Do::Again(..) | Do::Gone(_) => {}
                Do::Quit => break,
            }
        }
        self.end();
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) = None;
        (self.notify)(Signal::Closed { sid: self.sid, durable: self.durable });
    }

    /// Whether an order still waits for room after this. A process for which too many wait is ended.
    fn sends_what_waits(&mut self) -> bool {
        let Some(host) = &mut self.host else { return false };
        // One that is gone is told by the thread that hears it.
        let _ = host.flush();
        let waiting = host.waiting.len();
        if waiting > MOST_WAITING {
            eprintln!("pocket media: the film's process takes no orders any more");
            self.n += 1;
            (self.notify)(Signal::Failed(self.tag(), Fault::TimedOut));
            self.end();
            return false;
        }
        waiting > 0
    }

    fn tag(&self) -> Tag {
        Tag { sid: self.sid, item: self.item, gen: 0, n: self.n }
    }

    fn order(&mut self, order: Order) {
        self.n += 1;
        if let Some(host) = &mut self.host {
            // One that is gone is told by the thread that hears it.
            let _ = host.tell(ToHost { v: wire::VERSION, sid: self.sid, n: self.n, order }, Vec::new());
        }
    }

    fn load(&mut self, load: Box<Load>, after: u64) {
        (self.item, self.wish) = (load.item, after);
        if let Err(fault) = self.begin(&load, after) {
            self.n += 1;
            (self.notify)(Signal::Failed(self.tag(), fault));
        }
        self.last = Some(load);
    }

    fn begin(&mut self, load: &Load, after: u64) -> Result<(), Fault> {
        let gate = self.gate.clone();
        let start = gate.start(Role::Play, &load.file.file)?;
        if self.host.is_none() {
            self.hosts += 1;
            let host = self.spawn(&start).map_err(|e| {
                eprintln!("pocket media: the film's process doesn't start: {e}");
                Fault::Busy
            })?;
            self.host = Some(host);
            if self.dark {
                self.order(Order::Dark { on: true });
            }
        }
        let Some(host) = &mut self.host else { return Err(Fault::Busy) };
        self.n += 1;
        let order = Order::Load {
            item: load.item, media: load.media.clone(), at_us: i64::try_from(load.at_ms).unwrap_or(i64::MAX).saturating_mul(1000), audio: load.audio.clone(), sub: load.sub.clone(),
            look: load.look.id().into(), srt: load.subtitles.is_some(), after, silence: quiet::last(),
        };
        let files = [Some(&load.file), load.subtitles.as_ref()].into_iter().flatten().map(|s| s.file.try_clone().map(OwnedFd::from));
        files.collect::<io::Result<Vec<_>>>().and_then(|files| host.tell(ToHost { v: wire::VERSION, sid: self.sid, n: self.n, order }, files)).map_err(|e| {
            eprintln!("pocket media: the film's process takes no title: {e}");
            Fault::Playback
        })
    }

    fn spawn(&self, start: &Start) -> io::Result<Host> {
        let data = self.data.to_str().ok_or(io::ErrorKind::InvalidInput)?.to_string();
        let (ours, theirs) = Packets::pair()?;
        // The program is a sealed file in memory, named by a descriptor of this process.
        let program = match start.program.strip_prefix("/proc/self") {
            Ok(rest) => PathBuf::from(format!("/proc/{}", std::process::id())).join(rest),
            Err(_) => start.program.to_path_buf(),
        };
        let mut command = std::process::Command::new(program);
        command.arg0("pocket-media").arg(HOST_ARG).env_clear().envs(std::env::vars_os().filter(|(k, _)| k.to_str().is_some_and(wanted)));
        if let Some(path) = start.library_path {
            command.env("LD_LIBRARY_PATH", path);
        }
        let child = command.stdin(Stdio::from(theirs)).process_group(0).spawn()?;
        // With this the last copy of its end of the socket here is closed.
        drop(command);
        let (packets, heard) = (Arc::new(ours), Arc::<Mutex<Heard>>::default());
        let mut host = Host { id: (self.sid, self.hosts), child, packets: packets.clone(), heard: heard.clone(), ear: None, waiting: VecDeque::new(), over: self.over };
        let first = Order::Start { data, manifest: self.gate.version(), window: self.window, large: self.large };
        let ear = Ear {
            packets, heard, host: self.hosts, sid: self.sid, notify: self.notify.clone(), state: self.state.clone(), orders: self.orders.clone(), played: Duration::ZERO, last: None,
        };
        let began = host.packets.send(&ToHost { v: wire::VERSION, sid: self.sid, n: 0, order: first }, &[start.engine.as_fd(), start.proof.as_fd()])
            .and_then(|()| std::thread::Builder::new().name("media-hears".into()).spawn(move || ear.run()));
        // From here on it is told of every silence; of those before, the first title tells.
        quiet::began(host.id, host.packets.clone(), host.child.id() as i32);
        match began {
            Ok(ear) => {
                host.ear = Some(ear);
                Ok(host)
            }
            Err(e) => {
                host.gone();
                Err(e)
            }
        }
    }

    fn send(&mut self, command: Command) {
        let us = |us: u64| i64::try_from(us).unwrap_or(i64::MAX);
        let order = match command {
            Command::Play => Order::Play { after: self.wish },
            Command::Pause => Order::Pause,
            Command::SeekTo(to) => Order::SeekTo { us: us(to) },
            Command::SeekBy(by) => Order::SeekBy { us: by },
            Command::Audio(id) => Order::Audio { id },
            Command::Subtitles(id) => Order::Subtitles { id },
            Command::SubtitleOffsetMs(ms) => {
                self.subs_ms = ms;
                Order::SubtitlesLater { ms }
            }
            Command::Look(look) => {
                if let Some(last) = &mut self.last {
                    last.look = look;
                }
                Order::Look { look: look.id().into() }
            }
            Command::Dark(on) => {
                self.dark = on;
                Order::Dark { on }
            }
            Command::Chapters { item, from } => Order::Chapters { item, from },
            Command::Quit => Order::Quit,
        };
        self.order(order);
    }

    /// Ends the process, if there is one, and waits until nothing of it is left. False: it can't be ended.
    fn end(&mut self) -> bool {
        if let Some(mut host) = self.host.take() {
            let _ = host.tell(ToHost { v: wire::VERSION, sid: self.sid, n: self.n + 1, order: Order::Quit }, Vec::new());
            let (all, durable) = host.gone();
            self.durable &= durable;
            return all;
        }
        true
    }
}

/// Whether this child has ended, without collecting it.
fn over(pid: u32) -> bool {
    // SAFETY: only zeroes, for the call to fill.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    // SAFETY: the pointer is good for the call.
    let rc = unsafe { libc::waitid(libc::P_PID, pid, &mut info, libc::WEXITED | libc::WNOHANG | libc::WNOWAIT) };
    // No such child: somebody else has collected it.
    // SAFETY: the kernel has filled it in for a child, or left the zeroes.
    if rc < 0 { io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD) } else { unsafe { info.si_pid() != 0 } }
}

/// Orders a held key repeats: of those nobody has been sent yet, the newest says all that counts.
fn newest_counts(order: &Order) -> bool {
    matches!(order, Order::SeekTo { .. } | Order::SeekBy { .. } | Order::Desk { .. } | Order::Look { .. } | Order::SubtitlesLater { .. } | Order::Dark { .. })
}

/// Whether `new` says all that the earlier `old` said. Steps add up to one.
fn says_again(new: &mut Order, old: &Order) -> bool {
    match (new, old) {
        (Order::SeekTo { .. }, Order::SeekTo { .. } | Order::SeekBy { .. }) => true,
        (Order::SeekBy { us }, Order::SeekBy { us: before }) => {
            *us = us.saturating_add(*before);
            true
        }
        (new, old) => std::mem::discriminant(new) == std::mem::discriminant(old),
    }
}

impl Host {
    /// Sends `order`, behind what waits already, or lets it wait for room in the socket. Never waits itself.
    fn tell(&mut self, mut order: ToHost, files: Vec<OwnedFd>) -> io::Result<()> {
        if newest_counts(&order.order) {
            // Back to the last order that counts by itself, which keeps its place before all that follows.
            let mut at = self.waiting.len();
            while at > 0 && newest_counts(&self.waiting[at - 1].0.order) {
                at -= 1;
                if says_again(&mut order.order, &self.waiting[at].0.order) {
                    self.waiting.remove(at);
                }
            }
        }
        self.waiting.push_back((order, files));
        self.flush()
    }

    /// Sends what waits, as far as the socket has room. Err: nothing can be sent any more.
    fn flush(&mut self) -> io::Result<()> {
        while let Some((order, files)) = self.waiting.front() {
            let files: Vec<_> = files.iter().map(|f| f.as_fd()).collect();
            match self.packets.send(order, &files) {
                Ok(()) => drop(self.waiting.pop_front()),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => {
                    self.waiting.clear();
                    return Err(e);
                }
            }
        }
        Ok(())
    }

    /// Waits for the end of the process and of every engine it started, and helps where it takes too long. Whether nothing of it is
    /// left, and whether every place is on the card, as it said itself.
    fn gone(mut self) -> (bool, bool) {
        let until = Instant::now() + ENDS_WITHIN;
        let (mut killed, mut all) = (false, true);
        while !(self.over)(self.child.id()) {
            if killed && Instant::now() >= until + KILLED_WITHIN {
                eprintln!("pocket media: the film's process hangs in a driver and is left behind");
                all = false;
                break;
            }
            // What still waits goes out as the process makes room, the order to quit last.
            let _ = self.flush();
            if !killed && Instant::now() >= until {
                eprintln!("pocket media: the film's process doesn't end by itself");
                killed = true;
                // SAFETY: the child isn't collected yet, so its number and its group's still belong to it.
                unsafe { libc::kill(-(self.child.id() as i32), libc::SIGKILL) };
            }
            std::thread::sleep(LOOK_EVERY);
        }
        // Now its number may go to somebody else.
        let id = self.id;
        quiet::ended(id);
        if all {
            let _ = self.child.wait();
        } else {
            // Whenever it ends after all, it is collected.
            let mut child = self.child;
            let _ = std::thread::Builder::new().name("media-left".into()).spawn(move || child.wait());
        }
        // Nothing comes any more once the last end of the socket is closed; the one that hears has it all then.
        self.packets.shut();
        if let Some(ear) = self.ear.take() {
            let _ = ear.join();
        }
        let heard = std::mem::take(&mut *self.heard.lock().unwrap_or_else(|e| e.into_inner()));
        let until = Instant::now() + KILLED_WITHIN;
        for (pid, began) in heard.workers {
            // The kernel ends them with the thread that started them.
            while wire::began(pid) == Some(began) {
                if Instant::now() >= until {
                    all = false;
                    break;
                }
                // SAFETY: this number still belongs to the engine that began then, which leads a group of its own.
                unsafe { libc::kill(-pid, libc::SIGKILL) };
                std::thread::sleep(LOOK_EVERY);
            }
        }
        let durable = heard.bye.unwrap_or(false);
        quiet::closed(id, durable);
        (all, durable)
    }
}

/// Hears one process until it is gone.
struct Ear {
    packets: Arc<Packets>,
    heard: Arc<Mutex<Heard>>,
    host: u64,
    sid: u64,
    notify: Notify,
    state: Arc<Mutex<Option<State>>>,
    orders: Sender<Do>,
    /// How long it has really played, and the state that was counted last.
    played: Duration,
    last: Option<(u64, Said)>,
}

impl Ear {
    fn run(mut self) {
        loop {
            match self.packets.recv() {
                Ok(Packet::Message(bytes, files)) => match wire::read_word(&bytes, &files, self.sid) {
                    Some(m) => self.word(Tag { sid: m.sid, item: m.item, gen: m.gen, n: m.n }, m.word),
                    None => {
                        eprintln!("pocket media: the film's process says something that doesn't read");
                        self.packets.shut();
                        break;
                    }
                },
                Ok(Packet::End) => break,
                Err(e) => {
                    eprintln!("pocket media: the film's process can't be heard: {e}");
                    self.packets.shut();
                    break;
                }
            }
        }
        let _ = self.orders.send(Do::Gone(self.host));
    }

    fn heard(&self) -> std::sync::MutexGuard<'_, Heard> {
        self.heard.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn word(&mut self, tag: Tag, word: Word) {
        let signal = match word {
            Word::Worker { pid, began } => {
                self.heard().workers.insert(pid, began);
                return;
            }
            Word::Fades { .. } | Word::Quiet { .. } | Word::Stored { .. } | Word::Closed { .. } => return quiet::word((self.sid, self.host), &word),
            Word::Bye { durable } => {
                self.heard().bye = Some(durable);
                return;
            }
            Word::NeedsNewHost { pos_us } => {
                let _ = self.orders.send(Do::Again(self.host, pos_us));
                Signal::Stalled(tag)
            }
            Word::State(said) => {
                self.count(tag.item, &said);
                let (chapters, current) = (said.chapters, said.chapter);
                let state = state(tag.item, said);
                *self.state.lock().unwrap_or_else(|e| e.into_inner()) = Some(state.clone());
                Signal::State { tag, state, chapters, current }
            }
            Word::Ready => Signal::Ready(tag),
            Word::Chapters { from, list, next } => {
                let list = list.into_iter().map(|c| Chapter { i: c.i, at_us: c.at_us, title: c.title }).collect();
                Signal::Chapters { tag, from, list, next }
            }
            Word::Settled { pos_us } => Signal::Settled { tag, pos_us },
            Word::Superseded => Signal::Superseded(tag),
            Word::Stalled => Signal::Stalled(tag),
            Word::NoJumps => Signal::NoJumps(tag),
            Word::NoTexts => Signal::NoTexts(tag),
            Word::AudioLost => Signal::AudioLost(tag),
            Word::Ended => Signal::Ended(tag),
            Word::Failed { why } => {
                if why == Why::Engine {
                    let _ = self.orders.send(Do::Died(tag.item));
                }
                Signal::Failed(tag, fault(why))
            }
        };
        (self.notify)(signal);
    }

    /// Adds up what was really heard or seen, from one state to the next.
    fn count(&mut self, item: u64, said: &Said) {
        if let Some((_, before)) = self.last.as_ref().filter(|(i, b)| *i == item && b.phase == Phase::Playing) {
            let clock = said.at_mono_ns.saturating_sub(before.at_mono_ns) / 1000;
            let film = u64::try_from(said.pos_us - before.pos_us).unwrap_or(0);
            // A jump moves the film and not the clock, a pause the other way round.
            self.played += Duration::from_micros(clock.min(film));
            let _ = self.orders.send(Do::Played(self.played));
        }
        self.last = Some((item, said.clone()));
    }
}

fn fault(why: Why) -> Fault {
    match why {
        Why::Engine => Fault::Playback,
        Why::File => Fault::Unknown,
        Why::VideoCodec => Fault::VideoCodec,
        Why::NoHevc => Fault::NoHevc,
        Why::TooLarge => Fault::TooLarge,
        Why::SoundCodec => Fault::SoundCodec,
        Why::Limit => Fault::Limit,
        Why::TimedOut => Fault::TimedOut,
        Why::Screen => Fault::Display,
        Why::Blocked => Fault::Blocked,
        Why::Repair => Fault::Repair,
    }
}

fn state(item: u64, said: Said) -> State {
    let tracks = |n: u32| (0..n).map(|i| Track { id: i.into(), ..Track::default() }).collect();
    let us = |us: i64| u64::try_from(us).unwrap_or(0);
    State {
        item,
        phase: match said.phase {
            Phase::Opening => desk::Phase::Opening,
            Phase::Buffering => desk::Phase::Buffering,
            Phase::Playing => desk::Phase::Playing,
            Phase::Paused => desk::Phase::Paused,
            Phase::Ended => desk::Phase::Ended,
            Phase::Failed => desk::Phase::Failed,
        },
        pos_us: us(said.pos_us),
        at_mono_ns: said.at_mono_ns,
        dur_us: said.dur_us.map(us),
        audio: tracks(said.audio),
        subs: tracks(said.subs),
        audio_now: said.audio_now.map(i64::from),
        sub_now: said.sub_now.map(i64::from),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pocket_media::backend::Span;
    use crate::pocket_media_worker::seal::{seal_file_to_memfd, seal_proof_memfd};
    use crate::pocket_media_worker::SealedMemfd;
    use crate::signed_data::sha256_hex;
    use std::io::Write;
    use std::path::Path;

    /// Stands in for the film's process: writes down every order and ends with "quit". A silence, which another test may call for, is
    /// confirmed at once.
    const HOST: &str = r#"#!/usr/bin/env python3
import json, os, socket, sys
with open(sys.argv[0] + ".env", "w") as env:
    json.dump(dict(os.environ), env)
app = socket.socket(fileno=0)
with open(sys.argv[0] + ".said", "a") as said:
    while True:
        order = json.loads(app.recv(1 << 14) or '{"op": "quit"}')
        if order["op"] == "hush":
            for word in ({"is": "quiet"}, {"is": "stored", "durable": True}, {"is": "closed"}):
                app.send(json.dumps({"v": order["v"], "sid": order["sid"], "item": 0, "gen": 0, "n": 0, "tok": order["tok"], **word}).encode())
            continue
        print(json.dumps(order), file=said, flush=True)
        if order["op"] == "quit":
            break
"#;

    struct Card {
        program: PathBuf,
        engine: SealedMemfd,
        proof: SealedMemfd,
    }

    impl Gate for Card {
        fn start<'a>(&'a self, role: Role, media: &'a File) -> Result<Start<'a>, Fault> {
            Ok(Start::new(role, &self.program, &self.engine, &self.proof, media))
        }

        fn version(&self) -> String {
            "a version".into()
        }
    }

    fn file(bytes: &[u8]) -> File {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(bytes).unwrap();
        file
    }

    fn film(item: u64) -> Load {
        let media = Media { kind: Kind::Video, root: "card".into(), rel: format!("{item}.mkv"), size: 6, mtime: 1, mark: "a".repeat(64) };
        Load { item, media, file: Span::whole(file(b"a film")).unwrap(), subtitles: None, at_ms: 0, audio: String::new(), sub: String::new(), look: desk::Look::Whole }
    }

    fn player(dir: &Path) -> (HostPlayer, Receiver<Signal>) {
        let program = dir.join("host");
        crate::testutil::write_executable(&program, HOST);
        player_of(program, dir)
    }

    /// A player whose film's process is `program`.
    fn player_of(program: PathBuf, dir: &Path) -> (HostPlayer, Receiver<Signal>) {
        player_watching(over, program, dir)
    }

    fn player_watching(over: fn(u32) -> bool, program: PathBuf, dir: &Path) -> (HostPlayer, Receiver<Signal>) {
        let card = Card {
            program,
            engine: seal_file_to_memfd(&file(b"an engine"), 9, &sha256_hex(b"an engine")).unwrap(),
            proof: seal_proof_memfd(b"{}", b"signature").unwrap(),
        };
        let (tell, told) = mpsc::channel();
        let tell = Mutex::new(tell);
        let notify: Notify = Arc::new(move |s| drop(tell.lock().unwrap().send(s)));
        (HostPlayer::watching(over, Arc::new(card), dir.into(), 7, Kind::Video, notify).unwrap(), told)
    }

    /// Every order the processes got, one after another, in short.
    fn said(dir: &Path) -> Vec<String> {
        let orders = std::fs::read_to_string(dir.join("host.said")).unwrap();
        orders.lines().map(|l| {
            let o: serde_json::Value = serde_json::from_str(l).unwrap();
            match o["op"].as_str().unwrap() {
                "start" => format!("start large={}", o["large"]),
                "load" => format!("load {} at {}", o["item"], o["at_us"]),
                "subtitles_later" => format!("later {}", o["ms"]),
                op => op.to_string(),
            }
        }).collect()
    }

    #[test]
    fn another_process_goes_on_with_the_same_text_size_and_subtitle_timing_and_the_next_film_has_none() {
        let dir = tempfile::tempdir().unwrap();
        type_scale::set(TextSize::Large);
        let (mut player, told) = player(dir.path());
        type_scale::set(TextSize::Normal);
        player.load(film(1)).unwrap();
        player.send(Command::SubtitleOffsetMs(1_500));
        player.orders.send(Do::Again(1, 5_000_000)).unwrap();
        player.load(film(2)).unwrap();
        player.orders.send(Do::Again(2, 6_000_000)).unwrap();
        drop(player);
        let closed = |s: &Signal| matches!(s, Signal::Closed { .. });
        while !closed(&told.recv_timeout(Duration::from_secs(20)).expect("it closes")) {}
        assert_eq!(said(dir.path()), [
            "start large=true", "load 1 at 0", "later 1500", "quit",
            "start large=true", "load 1 at 5000000", "later 1500", "load 2 at 0", "quit",
            "start large=true", "load 2 at 6000000", "quit",
        ]);
    }

    /// Its sound hangs in a driver that lets go of nothing: not even the kernel can end the process. The player says so and closes, and
    /// no other process starts beside it.
    #[test]
    fn a_process_that_cannot_be_ended_is_given_up_and_the_player_closes() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("host");
        crate::testutil::write_executable(&program, HOST);
        let (mut player, told) = player_watching(|_| false, program, dir.path());
        player.load(film(1)).unwrap();
        player.orders.send(Do::Again(1, 5_000_000)).unwrap();
        let (mut failed, until) = (None, Instant::now() + ENDS_WITHIN + Duration::from_secs(6));
        loop {
            match told.recv_timeout(until.saturating_duration_since(Instant::now())).expect("it closes") {
                Signal::Failed(_, fault) => failed = Some(fault),
                Signal::Closed { durable, .. } => break assert!(!durable, "nobody knows"),
                _ => {}
            }
        }
        assert_eq!(failed, Some(Fault::Audio));
        assert_eq!(said(dir.path()).iter().filter(|o| o.starts_with("start")).count(), 1);
    }

    /// Reads its first two orders, then nothing for `STALL` seconds, then all that is left, and writes each one down.
    const DEAF: &str = r#"#!/usr/bin/env python3
import json, socket, sys, time
app = socket.socket(fileno=0)
app.recv(1 << 14)
app.recv(1 << 14)
time.sleep(STALL)
with open(sys.argv[0] + ".read", "w") as out:
    while True:
        order = json.loads(app.recv(1 << 14) or '{"op": "end"}')
        print(order["op"], order.get("us", ""), file=out, flush=True)
        if order["op"] in ("quit", "end"):
            break
"#;

    /// Runs `test` in a process of its own: a silence another test calls for would end a process that doesn't read.
    fn alone(test: impl FnOnce()) {
        alone_with(&[], test);
    }

    /// [`alone`], with `env` added to its environment.
    fn alone_with(env: &[(&str, &str)], test: impl FnOnce()) {
        const ALONE: &str = "POCKETUI_TEST_ALONE";
        if std::env::var_os(ALONE).is_some() {
            return test();
        }
        let name = std::thread::current().name().unwrap().to_string();
        let out = std::process::Command::new(std::env::current_exe().unwrap()).args([&name, "--exact", "--nocapture"]).envs(env.iter().copied()).env(ALONE, "1").output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && said.contains("1 passed"), "{said}{}", String::from_utf8_lossy(&out.stderr));
    }

    /// Loads a film into a [`DEAF`] process.
    fn deaf(dir: &Path, stall: &str) -> (HostPlayer, Receiver<Signal>) {
        let program = dir.join("host");
        crate::testutil::write_executable(&program, DEAF.replace("STALL", stall));
        let (mut player, told) = player_of(program, dir);
        player.load(film(1)).unwrap();
        (player, told)
    }

    /// The orders it read, without the desk's bar.
    fn read_by(dir: &Path) -> Vec<String> {
        let read = std::fs::read_to_string(dir.join("host.read")).unwrap_or_default();
        read.lines().map(str::trim_end).filter(|l| !l.starts_with("desk")).map(String::from).collect()
    }

    /// Waits for the player to close. How long that took.
    fn closes(told: &Receiver<Signal>) -> Duration {
        let began = Instant::now();
        let closed = |s: &Signal| matches!(s, Signal::Closed { .. });
        while !closed(&told.recv_timeout(Duration::from_secs(20)).expect("it closes")) {}
        began.elapsed()
    }

    /// A direction held for long, let go, then A, while the process is busy: where it ends up and the pause arrive.
    #[test]
    fn what_counts_by_itself_arrives_in_its_order_although_the_socket_was_full() {
        alone(|| {
            let dir = tempfile::tempdir().unwrap();
            let (mut player, told) = deaf(dir.path(), "1.5");
            let bar = player.bar();
            player.send(Command::SeekBy(10_000_000));
            for step in 2..=400 {
                player.send(Command::SeekTo(step * 10_000_000));
                bar.show(Some(Shown { at_us: i64::try_from(step).ok(), ..Shown::default() }));
            }
            player.send(Command::SeekTo(4_010_000_000));
            player.send(Command::Pause);
            player.send(Command::Chapters { item: 1, from: 0 });
            drop(player);
            assert!(closes(&told) < ENDS_WITHIN);
            let read = read_by(dir.path());
            assert!(read.len() < 390, "the socket was never full: {}", read.len());
            assert_eq!(read[read.len() - 4..], ["seek_to 4010000000", "pause", "chapters", "quit"], "{read:?}");
        });
    }

    #[test]
    fn a_process_for_which_too_many_orders_wait_counts_as_hung() {
        alone(|| {
            let dir = tempfile::tempdir().unwrap();
            let (mut player, told) = deaf(dir.path(), "60");
            for _ in 0..2_000 {
                player.send(Command::Pause);
            }
            while !matches!(told.recv_timeout(Duration::from_secs(5)).expect("it says so"), Signal::Failed(_, Fault::TimedOut)) {}
            drop(player);
            assert!(closes(&told) < ENDS_WITHIN + Duration::from_secs(5) && read_by(dir.path()).is_empty());
        });
    }

    /// Holds a jump for far longer than the socket holds and leaves. How long until the player closed, and what the
    /// process read.
    fn hold_a_jump_and_leave(stall: &str) -> (Duration, Vec<String>) {
        let dir = tempfile::tempdir().unwrap();
        let (mut player, told) = deaf(dir.path(), stall);
        for _ in 0..20_000 {
            player.send(Command::SeekBy(10_000_000));
        }
        drop(player);
        (closes(&told), read_by(dir.path()))
    }

    #[test]
    fn a_process_that_reads_no_orders_any_more_is_still_ended() {
        alone(|| {
            let (took, read) = hold_a_jump_and_leave("60");
            assert!(read.is_empty() && took >= ENDS_WITHIN && took < ENDS_WITHIN + Duration::from_secs(5), "{took:?} {read:?}");
        });
    }

    /// The order to quit waits for room then, behind what the steps add up to.
    #[test]
    fn a_process_that_only_stalls_still_gets_the_order_to_quit() {
        alone(|| {
            let (took, read) = hold_a_jump_and_leave("2");
            assert!(took < ENDS_WITHIN && read.len() < 20_000 && read.last().is_some_and(|l| l == "quit"), "{took:?} {}", read.len());
            let steps: u64 = read.iter().filter_map(|l| l.strip_prefix("seek_by ")?.parse::<u64>().ok()).sum();
            assert_eq!(steps, 200_000_000_000, "no step is lost");
        });
    }

    /// What the film's picture and sound are found by under sway and PipeWire (ROCKNIX) reaches its process, and nothing
    /// else does.
    #[cfg(not(feature = "brick"))]
    #[test]
    fn the_film_s_process_gets_the_session_s_screen_and_sound() {
        const SET: [(&str, &str); 6] = [("WAYLAND_DISPLAY", "wayland-1"), ("SWAYSOCK", "/nonexistent/sway.sock"), ("XDG_RUNTIME_DIR", "/var/run/0-runtime-dir"),
            ("PULSE_SERVER", "unix:/run/pulse/native"), ("PIPEWIRE_LATENCY", "1024/48000"), ("GCONV_PATH", "/else")];
        alone_with(&SET, || {
            let dir = tempfile::tempdir().unwrap();
            let (mut player, told) = player(dir.path());
            player.load(film(1)).unwrap();
            drop(player);
            closes(&told);
            let got: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.path().join("host.env")).unwrap()).unwrap();
            for (name, value) in &SET[..5] {
                assert_eq!(got[*name], *value, "{name}");
            }
            assert!(got.get("GCONV_PATH").is_none());
        });
    }

    /// What the film's picture and sound need from the card's start script reaches its process, on every system of the
    /// cards' build, and nothing else from there does. The headset's route file is in `BRICK_RUN`.
    #[cfg(feature = "brick")]
    #[test]
    fn the_film_s_process_gets_the_card_s_screen_and_sound() {
        const SET: [(&str, &str); 5] = [("BRICK_RUN", "/card/run"), ("BRICK_STATE", "/card/state"), ("WAYLAND_DISPLAY", "/card/wayland"), ("HOME", "/card/home"), ("GCONV_PATH", "/card/else")];
        crate::paperplane::check_hosts_with(|cmd, _| { cmd.envs(SET); }, |host| {
            let dir = tempfile::tempdir().unwrap();
            let (mut player, told) = player(dir.path());
            player.load(film(1)).unwrap();
            drop(player);
            let closed = |s: &Signal| matches!(s, Signal::Closed { .. });
            while !closed(&told.recv_timeout(Duration::from_secs(20)).expect("it closes")) {}
            let got: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.path().join("host.env")).unwrap()).unwrap();
            for (name, value) in &SET[..4] {
                assert_eq!(got[*name], *value, "{host}: {name}");
            }
            assert!(got.get("GCONV_PATH").is_none(), "{host}");
            assert_eq!(got["SWAYSOCK"], "/nonexistent/paperplane-test.sock", "{host}");
            assert_eq!(got.get("POCKETUI_BRICK_STANDALONE").is_some(), host == "brick-card", "{host}");
        });
    }

    /// PaperPlaneOS starts games through a script its start script writes, which runs the player with settings from that
    /// script's environment. The film's process gets none of it, so it is started from the program behind the script.
    #[cfg(feature = "brick")]
    #[test]
    fn on_paperplane_the_film_s_process_is_started_from_the_program_behind_the_games_script() {
        use std::os::fd::AsRawFd;
        const START: &str = include_str!("../../deploy/paperplane/frontend/overlay/frontend/pocket-ui/start.sh");
        let bundle = tempfile::tempdir().unwrap();
        crate::paperplane::check_hosts_with(
            |cmd, _| { cmd.env("PAPERPLANE_PLAYER", bundle.path().join("pocket-core")).env("PAPERPLANE_SHADERS", "/card/shaders"); },
            |host| {
                let real = PathBuf::from(std::env::var_os("PAPERPLANE_PLAYER").unwrap());
                let dir = real.parent().unwrap();
                let script = dir.join("games");
                let behind = crate::addons::loader::player_program(script.to_str().unwrap());
                if host != "paperplane" {
                    assert_eq!(behind, script, "{host}: only PaperPlaneOS has such a script");
                    return;
                }
                let (_, rest) = START.split_once("install_script \"$player\" '").expect("the start script writes the script");
                crate::testutil::write_executable(&script, rest.split_once("' || fatal").expect("and ends it").0);
                crate::testutil::write_executable(&real, &HOST.replace("sys.argv[0]", &format!("{:?}", dir.join("host").to_str().unwrap())));
                // As a game is started: the script runs the program, with its settings.
                std::process::Command::new(&script).stdin(std::process::Stdio::null()).output().unwrap();
                let env = std::fs::read_to_string(dir.join("host.env")).unwrap();
                assert!(env.contains(r#""MESA_SHADER_CACHE_DIR": "/card/shaders""#), "{env}");
                // As the add-on starts the film's process: from a copy of `program` in memory, with its own environment.
                let takes_orders = |program: &Path| {
                    let copy = crate::showcase::program_in_memory(program, c"pocket-media").unwrap();
                    let (mut player, told) = player_of(format!("/proc/self/fd/{}", copy.as_raw_fd()).into(), dir);
                    player.load(film(1)).unwrap();
                    drop(player);
                    let closed = |s: &Signal| matches!(s, Signal::Closed { .. });
                    while !closed(&told.recv_timeout(Duration::from_secs(20)).expect("it closes")) {}
                    dir.join("host.said").exists()
                };
                assert!(!takes_orders(&script), "the script runs nothing without the start script's environment");
                assert!(takes_orders(&behind));
                assert!(said(dir).contains(&"load 1 at 0".to_string()), "{:?}", said(dir));
            });
    }
}
