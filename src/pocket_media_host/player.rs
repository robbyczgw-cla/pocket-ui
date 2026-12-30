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
use std::collections::BTreeMap;
use std::fs::File;
use std::io;
use std::os::fd::AsFd;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The process saves the last place and ends in this time, or it is ended.
const ENDS_WITHIN: Duration = Duration::from_secs(8);
/// Between two looks at a process that should be gone.
const LOOK_EVERY: Duration = Duration::from_millis(5);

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
        let (orders, rx) = mpsc::channel();
        let state = Arc::<Mutex<Option<State>>>::default();
        let life = Life { gate, data, sid, window: kind == Kind::Video, large: type_scale::get() == TextSize::Large, notify, state: state.clone(), orders: orders.clone(), n: 0, item: 0, last: None, subs_ms: 0, wish: 0, dark: false, hosts: 0, host: None, durable: true };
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
}

#[derive(Default)]
struct Heard {
    workers: BTreeMap<i32, u64>,
    bye: Option<bool>,
}

struct Life {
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
/// No other name goes along; `LD_LIBRARY_PATH` is the one the engine was checked with.
fn wanted(name: &str) -> bool {
    const NAMES: [&str; 9] = ["PATH", "HOME", "LANG", "TZ", "XDG_RUNTIME_DIR", "WAYLAND_DISPLAY", "SWAYSOCK", "DBUS_SESSION_BUS_ADDRESS", "XDG_CACHE_HOME"];
    const STARTS: [&str; 11] = ["POCKETUI_", "POCKET_", "PULSE_", "PIPEWIRE_", "ALSA_", "MESA_", "EGL_", "egl_wayland_", "GALLIUM_", "LIBGL_", "__EGL_"];
    NAMES.contains(&name) || STARTS.iter().any(|s| name.starts_with(s))
}

impl Life {
    fn run(mut self, rx: Receiver<Do>) {
        for order in rx {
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
                    self.end();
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

    fn tag(&self) -> Tag {
        Tag { sid: self.sid, item: self.item, gen: 0, n: self.n }
    }

    fn order(&mut self, order: Order) {
        self.n += 1;
        if let Some(host) = &self.host {
            // One that is gone is told by the thread that hears it.
            let _ = host.packets.send(&ToHost { v: wire::VERSION, sid: self.sid, n: self.n, order }, &[]);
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
        let Some(host) = &self.host else { return Err(Fault::Busy) };
        self.n += 1;
        let order = Order::Load {
            item: load.item, media: load.media.clone(), at_us: i64::try_from(load.at_ms).unwrap_or(i64::MAX).saturating_mul(1000), audio: load.audio.clone(), sub: load.sub.clone(),
            look: load.look.id().into(), srt: load.subtitles.is_some(), after, silence: quiet::last(),
        };
        let files: Vec<_> = [Some(&load.file), load.subtitles.as_ref()].into_iter().flatten().map(|s| s.file.as_fd()).collect();
        host.packets.send(&ToHost { v: wire::VERSION, sid: self.sid, n: self.n, order }, &files).map_err(|e| {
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
        let mut host = Host { id: (self.sid, self.hosts), child, packets: packets.clone(), heard: heard.clone(), ear: None };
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

    /// Ends the process, if there is one, and waits until nothing of it is left.
    fn end(&mut self) {
        if let Some(host) = &self.host {
            let _ = host.packets.send(&ToHost { v: wire::VERSION, sid: self.sid, n: self.n + 1, order: Order::Quit }, &[]);
        }
        if let Some(host) = self.host.take() {
            self.durable &= host.gone();
        }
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

impl Host {
    /// Waits for the end of the process and of every engine it started, and helps where it takes too long. Whether every place is on
    /// the card, as it said itself.
    fn gone(mut self) -> bool {
        let until = Instant::now() + ENDS_WITHIN;
        let mut killed = false;
        while !over(self.child.id()) {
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
        let _ = self.child.wait();
        // Nothing comes any more once the last end of the socket is closed; the one that hears has it all then.
        self.packets.shut();
        if let Some(ear) = self.ear.take() {
            let _ = ear.join();
        }
        let heard = std::mem::take(&mut *self.heard.lock().unwrap_or_else(|e| e.into_inner()));
        for (pid, began) in heard.workers {
            // The kernel ends them with the thread that started them.
            while wire::began(pid) == Some(began) {
                // SAFETY: this number still belongs to the engine that began then, which leads a group of its own.
                unsafe { libc::kill(-pid, libc::SIGKILL) };
                std::thread::sleep(LOOK_EVERY);
            }
        }
        let durable = heard.bye.unwrap_or(false);
        quiet::closed(id, durable);
        durable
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
            Word::Fades { .. } | Word::Quiet { .. } | Word::Stored { .. } => return quiet::word((self.sid, self.host), &word),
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
        Why::File | Why::Engine => Fault::Playback,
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
import json, socket, sys
app = socket.socket(fileno=0)
with open(sys.argv[0] + ".said", "a") as said:
    while True:
        order = json.loads(app.recv(1 << 14) or '{"op": "quit"}')
        if order["op"] == "hush":
            for word in ({"is": "quiet"}, {"is": "stored", "durable": True}):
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
        let card = Card {
            program,
            engine: seal_file_to_memfd(&file(b"an engine"), 9, &sha256_hex(b"an engine")).unwrap(),
            proof: seal_proof_memfd(b"{}", b"signature").unwrap(),
        };
        let (tell, told) = mpsc::channel();
        let tell = Mutex::new(tell);
        let notify: Notify = Arc::new(move |s| drop(tell.lock().unwrap().send(s)));
        (HostPlayer::new(Arc::new(card), dir.into(), 7, Kind::Video, notify).unwrap(), told)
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
}
