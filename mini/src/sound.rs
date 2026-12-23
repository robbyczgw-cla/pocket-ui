//! pocket-ui's own UI and case sounds on the mini (`pocket_ui::ui_sound`: the same samples, levels and moments), played
//! through the handheld's audio path. On the Miyoo Mini `/dev/dsp` is usually held by `audioserver`: newer firmware
//! (Mini Flip and Mini Plus, `audioserver_354`) exposes three named pipes under `/tmp/audio_fifo_*`, while older
//! firmware (Mini v4, `audioserver_283`) and OnionOS route `/dev/dsp` through a preloaded `libpadsp.so`.
//!
//! The device is never opened in pocket-mini itself. A small player process (`pocket-mini sound-player`, this same
//! program) opens it and plays what it is sent through a pipe: a sound that fails, or a preload that ends the process,
//! takes only the player with it. The player is tried in order ([`ways_for`]): direct `audioserver` FIFOs first when
//! `/tmp/audio_fifo_*` exist (no `LD_PRELOAD` needed), then `libpadsp.so` when present (with a `/dev/null` warm-up so
//! its lazy `dlsym(RTLD_NEXT, "open")` runs before `/dev/dsp`, and stdout isolated from the reply pipe), then plain
//! `/dev/dsp`. Each way starts with a silent probe sound and gets at most `PROBE_WAIT` to answer; a way whose probe
//! fails, that does not answer or whose player dies on a sound hands over to the next one (the sound that found it gone
//! is played there). One log line says which way plays the sounds, or why there are none; with no way left the sounds
//! stay off until the next start.
//!
//! One sleeping thread talks to the player: a sound is sent to it and the shell never waits. The player closes the
//! device after a second and a half of quiet; before a game starts (`close`) the player is ended, so the emulator has the
//! output to itself, and no further way is tried for the sounds of before. A held button does not pile up ticks: only
//! the newest of each sound waiting is played.
//! The volume is the system's (the device's own); `GAIN` keeps ours below the games'.

use std::io::{Read, Write};
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicI32, AtomicU32, AtomicU8, Ordering::Relaxed, Ordering::SeqCst};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

pub use pocket_ui::ui_sound::Sound;

/// Our share of full scale: the samples are made to -1.5 dBFS peaks; about -9 dB under that.
pub const GAIN: f32 = 0.35;
const RATE: u32 = 48_000;
/// How long the player may take to open the device and play the probe.
const PROBE_WAIT: Duration = Duration::from_secs(2);
/// The longest sound the player takes (a few seconds of 48 kHz stereo); more is a broken pipe, not a sound.
const MAX_SOUND: usize = 4 << 20;
/// The player's argument (`main`).
pub const PLAYER_ARG: &str = "sound-player";
/// The OSS shim of the Miyoo Mini's firmware for `/dev/dsp` (RetroArch's preload under Allium and OnionOS).
pub const PADSP: &str = "libpadsp.so";
/// Directory where `audioserver_354` creates its named pipes on the Mini Flip and Mini Plus.
pub const AUDIO_FIFO_DIR: &str = "/tmp";
const FIFO_DATA: &str = "audio_fifo_server";
const FIFO_IOCTL_REQ: &str = "audio_fifo_ioctl_req";
const FIFO_IOCTL_RES: &str = "audio_fifo_ioctl_res";
/// Explicit player target prefixes (`fifo:/path` or `plain:/dev/dsp`).
pub const FIFO_TARGET_PREFIX: &str = "fifo:";
pub const PLAIN_TARGET_PREFIX: &str = "plain:";
const FIFO_IOCTL_TIMEOUT: Duration = Duration::from_millis(500);
const FIFO_WRITE_TIMEOUT: Duration = Duration::from_millis(1000);
const SOUND_MODE_ENV: &str = "POCKET_MINI_SOUND_MODE";
const AUDIO_FIFO_DIR_ENV: &str = "POCKET_MINI_AUDIO_FIFO_DIR";

/// One way the player process is started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Way {
    /// Talk directly to `audioserver`'s three named pipes (`audio_fifo_*`) with no `LD_PRELOAD`.
    Fifo(PathBuf),
    /// Open `/dev/dsp` with an `LD_PRELOAD` shim (such as `libpadsp.so`).
    Preload(String),
    /// Open plain `/dev/dsp` with no preload and no FIFO redirect.
    Plain,
}

/// The ways the player is tried, in order. From `POCKET_MINI_SOUND_PRELOAD` (`config.sh`) and the device:
/// unset/empty: direct `audioserver` FIFOs first when present, then `libpadsp.so` when present, then plain `/dev/dsp`;
/// "0": only plain `/dev/dsp`; "1": `libpadsp.so`, then plain; another value: that library, then plain.
pub fn ways_for(setting: Option<&str>, has_fifo: bool, has_padsp: bool) -> Vec<Way> {
    match setting.map(str::trim) {
        Some("0") => vec![Way::Plain],
        Some("1") => vec![Way::Preload(PADSP.into()), Way::Plain],
        Some(lib) if !lib.is_empty() => vec![Way::Preload(lib.into()), Way::Plain],
        _ => {
            let mut ways = Vec::with_capacity(3);
            if has_fifo {
                ways.push(Way::Fifo(PathBuf::from(AUDIO_FIFO_DIR)));
            }
            if has_padsp {
                ways.push(Way::Preload(PADSP.into()));
            }
            ways.push(Way::Plain);
            ways
        }
    }
}

/// Whether `dir` holds all three named pipes of `audioserver_354`.
pub fn has_audio_fifo(dir: &Path) -> bool {
    [FIFO_DATA, FIFO_IOCTL_REQ, FIFO_IOCTL_RES]
        .iter()
        .all(|name| std::fs::symlink_metadata(dir.join(name)).map(|m| m.file_type().is_fifo()).unwrap_or(false))
}

/// Whether the device has libpadsp where the preload by name finds it: the firmware's `/customer/lib` (Allium's library
/// path), or `miyoo/lib` on the card (OnionOS keeps it there, on its library path).
pub fn has_padsp(sd: &Path) -> bool {
    Path::new("/customer/lib").join(PADSP).is_file() || sd.join("miyoo/lib").join(PADSP).is_file()
}

/// A way for the log: direct FIFOs, a preloaded library, or plain `/dev/dsp`.
fn way_name(way: &Way) -> String {
    match way {
        Way::Fifo(dir) => format!("audioserver fifo ({})", dir.display()),
        Way::Preload(lib) => format!("preload {lib}"),
        Way::Plain => "no preload".into(),
    }
}

enum Msg {
    Probe,
    Play(Sound, Duration),
    Close(mpsc::Sender<()>),
}

/// Where the sounds stand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// No player tried yet (sounds off, or nothing played since the start).
    Idle = 0,
    /// The player answered the probe.
    Up = 1,
    /// The probe failed or the player died: no sounds until the next start.
    Off = 2,
}

/// How the player is started: this program with [`PLAYER_ARG`] (tests: a stand-in).
#[derive(Clone, Debug)]
pub struct PlayerCmd {
    pub program: PathBuf,
    pub args: Vec<String>,
    /// The ways to try, in order ([`ways_for`]); none at all is one plain `/dev/dsp` way.
    pub ways: Vec<Way>,
    /// The variable a preloaded library goes in (`LD_PRELOAD`; tests: a plain one the stand-in reads).
    pub preload_var: &'static str,
    /// How long each way may take to answer the probe.
    pub probe_wait: Duration,
}

impl PlayerCmd {
    pub fn this_program(dsp: &str, ways: Vec<Way>) -> Option<PlayerCmd> {
        let program = std::env::current_exe().ok()?;
        Some(PlayerCmd { program, args: vec![PLAYER_ARG.into(), dsp.into()], ways, preload_var: "LD_PRELOAD", probe_wait: PROBE_WAIT })
    }
}

pub struct Sounds {
    tx: Option<mpsc::Sender<Msg>>,
    pub on: bool,
    /// The player's process id while there is one (0: none): `close` ends it even when the thread is stuck in a write.
    player: Arc<AtomicI32>,
    /// How many times `close` was asked: a way still starting when it changes is ended, and no next way is tried.
    closes: Arc<AtomicU32>,
    /// [`State`] as the thread last found it (read by the tests).
    #[cfg_attr(not(test), allow(dead_code))]
    state: Arc<AtomicU8>,
    /// The clip's sound track (`pocket-mini clip`): what was played and when (`now` set by the clip, its own clock),
    /// instead of the device.
    pub record: Option<std::cell::RefCell<Vec<(Sound, Duration)>>>,
    pub now: std::cell::Cell<Duration>,
}

impl Sounds {
    /// The thread, with the player started at once (the probe) when `on`; without a `cmd`, a silent one.
    pub fn start(on: bool, cmd: Option<PlayerCmd>) -> Sounds {
        let player = Arc::new(AtomicI32::new(0));
        let closes = Arc::new(AtomicU32::new(0));
        let state = Arc::new(AtomicU8::new(State::Idle as u8));
        let Some(mut cmd) = cmd else {
            crate::log("sound: no player program: no UI sounds");
            state.store(State::Off as u8, Relaxed);
            return Sounds { tx: None, on, player, closes, state, record: None, now: Default::default() };
        };
        if cmd.ways.is_empty() {
            cmd.ways.push(Way::Plain);
        }
        let (tx, rx) = mpsc::channel::<Msg>();
        let (pid, cl, st) = (player.clone(), closes.clone(), state.clone());
        let spawned = std::thread::Builder::new().name("sounds".into()).stack_size(128 * 1024).spawn(move || run(rx, cmd, pid, cl, st));
        if on {
            let _ = tx.send(Msg::Probe);
        }
        Sounds { tx: spawned.ok().map(|_| tx), on, player, closes, state, record: None, now: Default::default() }
    }

    /// No thread at all (snapshots, the bench, tests).
    pub fn none() -> Sounds {
        Sounds { tx: None, on: false, player: Default::default(), closes: Default::default(), state: Default::default(), record: None, now: Default::default() }
    }

    /// Records instead of playing (the clip's sound track).
    pub fn recording() -> Sounds {
        Sounds {
            tx: None,
            on: true,
            player: Default::default(),
            closes: Default::default(),
            state: Default::default(),
            record: Some(Default::default()),
            now: Default::default(),
        }
    }

    pub fn play(&self, s: Sound) {
        self.play_after(s, Duration::ZERO);
    }

    /// `s` once `after` has passed (the insert scene's hits, which fall on a moment of its picture).
    pub fn play_after(&self, s: Sound, after: Duration) {
        if let Some(r) = &self.record {
            r.borrow_mut().push((s, self.now.get() + after));
            return;
        }
        if self.on {
            if let Some(tx) = &self.tx {
                let _ = tx.send(Msg::Play(s, after));
            }
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn state(&self) -> State {
        match self.state.load(Relaxed) {
            1 => State::Up,
            2 => State::Off,
            _ => State::Idle,
        }
    }

    /// The player ended and the device free (at most about 300 ms): before a game or Allium's list takes over.
    pub fn close(&self) {
        // First, so a way that is still starting ends itself and no next way is tried for what was asked before.
        self.closes.fetch_add(1, SeqCst);
        if let Some(tx) = &self.tx {
            let (ack, done) = mpsc::channel();
            if tx.send(Msg::Close(ack)).is_ok() && done.recv_timeout(Duration::from_millis(300)).is_ok() {
                return;
            }
        }
        // The thread did not answer (stuck writing to a player that hangs): end the player from here.
        let pid = self.player.swap(0, SeqCst);
        if pid > 0 {
            // SAFETY: a signal to our own child.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    }
}

/// The running player: its pipe and the rate the device took.
struct Player {
    child: Child,
    stdin: ChildStdin,
    rate: u32,
}

impl Player {
    /// Started and probed: `Err` says why there are no sounds (the player is ended then).
    fn start(cmd: &PlayerCmd, way: &Way, pid: &AtomicI32) -> Result<Player, String> {
        let mut c = Command::new(&cmd.program);
        c.args(&cmd.args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit());
        match way {
            Way::Fifo(dir) => {
                c.env_remove(cmd.preload_var);
                c.env(SOUND_MODE_ENV, "fifo");
                c.env(AUDIO_FIFO_DIR_ENV, dir);
            }
            Way::Preload(lib) => {
                c.env(cmd.preload_var, lib);
                c.env(SOUND_MODE_ENV, "preload");
                c.env_remove(AUDIO_FIFO_DIR_ENV);
            }
            Way::Plain => {
                c.env_remove(cmd.preload_var);
                c.env(SOUND_MODE_ENV, "plain");
                c.env_remove(AUDIO_FIFO_DIR_ENV);
            }
        };
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::process::CommandExt;
            let parent = std::process::id();
            // SAFETY: only async-signal-safe syscalls between fork and exec. The
            // kernel binds this helper to its own spawning thread, never a PID file.
            unsafe {
                c.pre_exec(move || {
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if libc::getppid() as u32 != parent {
                        libc::_exit(1);
                    }
                    Ok(())
                });
            }
        }
        let mut child = c.spawn().map_err(|e| format!("could not start the player: {e}"))?;
        pid.store(child.id() as i32, SeqCst);
        let answer = read_line(child.stdout.as_mut().expect("piped"), cmd.probe_wait);
        let fail = |child: &mut Child, why: String| -> String {
            let _ = child.kill();
            let st = child.wait().map(|s| format!(", player {s}")).unwrap_or_default();
            pid.store(0, Relaxed);
            format!("{why}{st}")
        };
        match answer {
            Ok(line) if line.starts_with("ok ") => {
                let rate = line[3..].trim().parse::<u32>().unwrap_or(RATE).clamp(8000, 96_000);
                let stdin = child.stdin.take().expect("piped");
                Ok(Player { child, stdin, rate })
            }
            Ok(line) if line.starts_with("err ") => Err(fail(&mut child, line[4..].trim().to_string())),
            Ok(line) if line.is_empty() => Err(fail(&mut child, "the player ended before the probe".into())),
            Ok(line) => Err(fail(&mut child, format!("the player said {line:?}"))),
            Err(e) => Err(fail(&mut child, e)),
        }
    }

    /// One sound to the player: its length, then the bytes.
    fn send(&mut self, pcm: &[u8]) -> std::io::Result<()> {
        // A player that already ended (it died on the sound before, which still fit into the pipe) gets nothing: this
        // sound goes to the next way instead.
        if let Ok(Some(_)) = self.child.try_wait() {
            return Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "the player ended"));
        }
        self.stdin.write_all(&(pcm.len() as u32).to_le_bytes())?;
        self.stdin.write_all(pcm)
    }

    fn end(mut self, pid: &AtomicI32) {
        pid.store(0, Relaxed);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    /// Why the player is gone: its exit status, when it has one already.
    fn gone(mut self, pid: &AtomicI32, e: std::io::Error) -> String {
        pid.store(0, Relaxed);
        let t = Instant::now();
        let st = loop {
            match self.child.try_wait() {
                Ok(Some(s)) => break format!("{s}"),
                Ok(None) if t.elapsed() < Duration::from_millis(200) => std::thread::sleep(Duration::from_millis(10)),
                _ => {
                    let _ = self.child.kill();
                    break self.child.wait().map(|s| format!("{s} (ended by us)")).unwrap_or_else(|_| "?".into());
                }
            }
        };
        format!("{e}, player {st}")
    }
}

/// The player's first line, waiting at most `wait` (empty at the end of its output).
fn read_line(out: &mut std::process::ChildStdout, wait: Duration) -> Result<String, String> {
    use std::os::unix::io::AsRawFd;
    let fd = out.as_raw_fd();
    let until = Instant::now() + wait;
    let mut line = Vec::new();
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(format!("no answer from the player in {} ms", wait.as_millis()));
        }
        let mut p = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        // SAFETY: one pollfd of our own.
        let r = unsafe { libc::poll(&mut p, 1, left.as_millis().max(1) as libc::c_int) };
        if r < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(format!("poll: {e}"));
        }
        if r == 0 {
            continue;
        }
        let mut b = [0u8; 1];
        match out.read(&mut b) {
            Ok(0) => return Ok(String::from_utf8_lossy(&line).into_owned()),
            Ok(_) if b[0] == b'\n' => return Ok(String::from_utf8_lossy(&line).into_owned()),
            Ok(_) if line.len() < 256 => line.push(b[0]),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(format!("reading the player: {e}")),
        }
    }
}

/// What starting the player came to.
enum Start {
    Up(Player),
    /// `close` was asked meanwhile: nothing started, the way stays for the next sound.
    Closed,
    /// No way left: the sounds are off.
    NoWay,
}

/// The player in the next way that works, from `way` on (`way` is left at the one that came up). `before`: why the
/// ways before failed, for the one log line that says how it came out. `asked`: `closes` when the sounds were asked.
fn start_way(cmd: &PlayerCmd, way: &mut usize, pid: &AtomicI32, closes: &AtomicU32, asked: u32, before: &mut Vec<String>) -> Start {
    while *way < cmd.ways.len() {
        if closes.load(SeqCst) != asked {
            return Start::Closed;
        }
        let w = &cmd.ways[*way];
        let t = Instant::now();
        let r = Player::start(cmd, w, pid);
        if closes.load(SeqCst) != asked {
            // `close` came while it started: it may have ended this player already; this ends it in any case.
            match r {
                Ok(p) => p.end(pid),
                Err(_) => pid.store(0, Relaxed),
            }
            return Start::Closed;
        }
        match r {
            Ok(p) => {
                let earlier = if before.is_empty() { String::new() } else { format!("; before: {}", before.join("; ")) };
                crate::log(&format!(
                    "sound: player {} up with {}, probe played, 16-bit stereo {} Hz ({} ms){earlier}",
                    p.child.id(),
                    way_name(w),
                    p.rate,
                    t.elapsed().as_millis()
                ));
                before.clear();
                return Start::Up(p);
            }
            Err(e) => {
                before.push(format!("{}: {e}", way_name(w)));
                *way += 1;
            }
        }
    }
    crate::log(&format!("sound: no way works ({}): sounds off until the next start", before.join("; ")));
    Start::NoWay
}

fn run(rx: mpsc::Receiver<Msg>, cmd: PlayerCmd, pid: Arc<AtomicI32>, closes: Arc<AtomicU32>, state: Arc<AtomicU8>) {
    let mut player: Option<Player> = None;
    // The way tried next, or the one the player runs in.
    let mut way = 0;
    let mut before: Vec<String> = Vec::new();
    let mut failed = false;
    let mut made: Vec<(Sound, u32, Vec<u8>)> = Vec::new();
    let mut later: Vec<(Sound, Instant)> = Vec::new();
    loop {
        let wait = later.iter().map(|(_, at)| at.saturating_duration_since(Instant::now())).min().unwrap_or(Duration::from_secs(3600));
        let msg = rx.recv_timeout(wait);
        let mut now: Vec<Sound> = Vec::new();
        let mut probe = false;
        let mut close: Vec<mpsc::Sender<()>> = Vec::new();
        match msg {
            Ok(Msg::Probe) => probe = true,
            Ok(Msg::Play(s, after)) if after.is_zero() => now.push(s),
            Ok(Msg::Play(s, after)) => later.push((s, Instant::now() + after)),
            Ok(Msg::Close(ack)) => close.push(ack),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        // What else is waiting: the newest of each sound (a held button's ticks do not pile up).
        for m in rx.try_iter() {
            match m {
                Msg::Probe => probe = true,
                Msg::Play(s, after) if after.is_zero() => {
                    now.retain(|x| *x != s);
                    now.push(s);
                }
                Msg::Play(s, after) => later.push((s, Instant::now() + after)),
                Msg::Close(ack) => {
                    now.clear();
                    later.clear();
                    close.push(ack);
                }
            }
        }
        if !close.is_empty() {
            if let Some(p) = player.take() {
                p.end(&pid);
            }
            later.clear();
            for ack in close {
                let _ = ack.send(());
            }
            continue;
        }
        let t = Instant::now();
        later.retain(|(s, at)| {
            if *at <= t {
                now.push(*s);
                false
            } else {
                true
            }
        });
        if (now.is_empty() && !probe) || failed {
            continue;
        }
        let asked = closes.load(SeqCst);
        // The sounds in order; a player that dies on one hands over to the next way, which plays that one again.
        let mut next = 0;
        loop {
            if player.is_none() {
                match start_way(&cmd, &mut way, &pid, &closes, asked, &mut before) {
                    Start::Up(p) => {
                        player = Some(p);
                        state.store(State::Up as u8, Relaxed);
                    }
                    Start::Closed => break,
                    Start::NoWay => {
                        state.store(State::Off as u8, Relaxed);
                        failed = true;
                        break;
                    }
                }
            }
            let Some(p) = player.as_mut() else { break };
            let mut died = None;
            while next < now.len() {
                let s = now[next];
                if !made.iter().any(|(m, r, _)| *m == s && *r == p.rate) {
                    made.push((s, p.rate, stereo(&pocket_ui::ui_sound::synth_at(s, p.rate))));
                }
                if let Some((_, _, pcm)) = made.iter().find(|(m, r, _)| *m == s && *r == p.rate) {
                    if let Err(e) = p.send(pcm) {
                        died = Some(e);
                        break;
                    }
                }
                next += 1;
            }
            let Some(e) = died else { break };
            let why = player.take().map(|p| p.gone(&pid, e)).unwrap_or_default();
            before.push(format!("{} stopped on a sound ({why})", way_name(&cmd.ways[way])));
            // The next way's start (or that there is none) says it in the log, with this.
            way += 1;
        }
    }
    if let Some(p) = player.take() {
        p.end(&pid);
    }
}

/// The game's sound for the built-in player (`core`): the same player process and the same ways as the UI sounds
/// ([`ways_for`]: audioserver's pipes, libpadsp, plain `/dev/dsp`), tried once at the start, then fed a stream of
/// short pieces. The pipe to the player is kept small (16 KiB, under a tenth of a second) and written without waiting:
/// each piece is at most `PIPE_BUF` bytes, so it goes in whole or not at all, and a piece that does not fit is dropped
/// rather than holding the game up. [`Stream::fill`] says how full the pipe is, for the player's rate control.
pub struct Stream {
    player: Player,
    fd: libc::c_int,
    pub rate: u32,
    pub way: String,
    pipe: usize,
    piece: Vec<u8>,
}

/// The longest piece written at once: within `PIPE_BUF` (4096), so a write is never split.
const PIECE: usize = 4096 - 4;

impl Stream {
    /// The player up in the first way that works, or why none does.
    pub fn open(mut cmd: PlayerCmd) -> Result<Stream, String> {
        if cmd.ways.is_empty() {
            cmd.ways.push(Way::Plain);
        }
        let pid = AtomicI32::new(0);
        let closes = AtomicU32::new(0);
        let mut way = 0;
        let mut before = Vec::new();
        match start_way(&cmd, &mut way, &pid, &closes, 0, &mut before) {
            Start::Up(player) => {
                use std::os::unix::io::AsRawFd;
                let fd = player.stdin.as_raw_fd();
                // SAFETY: fcntl on our own pipe's write end.
                let pipe = unsafe {
                    #[cfg(target_os = "linux")]
                    libc::fcntl(fd, libc::F_SETPIPE_SZ, 16384 as libc::c_int);
                    let fl = libc::fcntl(fd, libc::F_GETFL);
                    libc::fcntl(fd, libc::F_SETFL, fl | libc::O_NONBLOCK);
                    #[cfg(target_os = "linux")]
                    let n = libc::fcntl(fd, libc::F_GETPIPE_SZ);
                    #[cfg(not(target_os = "linux"))]
                    let n = 16384;
                    n.max(4096) as usize
                };
                let rate = player.rate;
                Ok(Stream { player, fd, rate, way: way_name(&cmd.ways[way]), pipe, piece: Vec::with_capacity(4096) })
            }
            _ => Err(before.join("; ")),
        }
    }

    /// How full the pipe to the player is, 0.0 to 1.0.
    pub fn fill(&self) -> f32 {
        let mut n: libc::c_int = 0;
        // SAFETY: FIONREAD on our own pipe fills one int (Linux answers it on either end of a pipe).
        if unsafe { libc::ioctl(self.fd, libc::FIONREAD as _, &mut n) } < 0 {
            return 0.5;
        }
        (n as f32 / self.pipe as f32).clamp(0.0, 1.0)
    }

    /// 16-bit stereo samples (interleaved) to the player. `Err`: the helper is gone and the stream needs reopening;
    /// `Ok(false)`: the pipe was full and a piece was dropped.
    pub fn write(&mut self, pcm: &[i16]) -> std::io::Result<bool> {
        let mut all = true;
        for chunk in pcm.chunks(PIECE / 2 & !1) {
            self.piece.clear();
            self.piece.extend_from_slice(&((chunk.len() * 2) as u32).to_le_bytes());
            for s in chunk {
                self.piece.extend_from_slice(&s.to_le_bytes());
            }
            // SAFETY: writing our own buffer to our own pipe.
            let n = unsafe { libc::write(self.fd, self.piece.as_ptr().cast(), self.piece.len()) };
            if n < 0 {
                let e = std::io::Error::last_os_error();
                match e.kind() {
                    std::io::ErrorKind::WouldBlock => all = false,
                    std::io::ErrorKind::Interrupted => all = false,
                    _ => return Err(e),
                }
            }
        }
        Ok(all)
    }

    /// The player ended (the device free for whoever comes next).
    pub fn close(self) {
        let pid = AtomicI32::new(0);
        self.player.end(&pid);
    }
}

/// Duplicates `out_fd` to a private CLOEXEC reply descriptor and redirects `out_fd` to `redirect_fd`,
/// so stray C `printf` calls on stdout (such as Miyoo's `libpadsp.so` `pipe_resize`) land in the log
/// rather than corrupting the player's `"ok <rate>"` handshake.
fn isolate_reply_fd(out_fd: libc::c_int, redirect_fd: libc::c_int) -> Option<std::fs::File> {
    use std::os::unix::io::FromRawFd;
    // SAFETY: duplicating out_fd to a fresh CLOEXEC fd >= 3 and redirecting out_fd to redirect_fd.
    let reply_fd = unsafe { libc::fcntl(out_fd, libc::F_DUPFD_CLOEXEC, 3) };
    if reply_fd < 0 {
        return None;
    }
    // SAFETY: redirecting out_fd to redirect_fd; both are open descriptors owned by this process.
    if unsafe { libc::dup2(redirect_fd, out_fd) } < 0 {
        unsafe { libc::close(reply_fd) };
        return None;
    }
    // SAFETY: reply_fd is a freshly duplicated descriptor owned exclusively by this File.
    Some(unsafe { std::fs::File::from_raw_fd(reply_fd) })
}

/// Entry point when running as the dedicated `pocket-mini sound-player` child process.
/// Isolates stdout fd 1 to a private reply descriptor and redirects fd 1 to stderr before touching
/// any audio library, so C shims that `printf` on open (such as Miyoo's `libpadsp.so` `pipe_resize`)
/// cannot corrupt the `"ok <rate>"` handshake.
pub fn player_process(dsp: &str) -> i32 {
    if let Some(mut reply) = isolate_reply_fd(1, 2) {
        run_player(dsp, &mut reply)
    } else {
        let mut out = std::io::stdout();
        run_player(dsp, &mut out)
    }
}

/// `pocket-mini sound-player DSP`: the player loop writing its handshake to stdout (for direct callers/tests).
pub fn player_main(dsp: &str) -> i32 {
    let mut out = std::io::stdout();
    run_player(dsp, &mut out)
}

fn run_player(dsp: &str, reply: &mut dyn Write) -> i32 {
    use std::os::unix::io::FromRawFd;
    let mut answer = |s: String| {
        let _ = writeln!(reply, "{s}");
        let _ = reply.flush();
    };
    let d = match open_target(dsp) {
        Ok(d) => d,
        Err(e) => {
            answer(format!("err {dsp}: {e}"));
            return 1;
        }
    };
    let rate = d.rate();
    // The probe: 20 ms of silence through the whole path.
    if let Err(e) = d.write_all(&vec![0u8; (rate as usize / 50) * 4]) {
        answer(format!("err the probe sound: {e}"));
        return 1;
    }
    answer(format!("ok {rate}"));
    let mut dev = Some(d);
    // SAFETY: fd 0 is the pipe from pocket-mini; read unbuffered so `poll` sees what is left.
    let mut input = unsafe { std::fs::File::from_raw_fd(0) };
    loop {
        let mut p = libc::pollfd { fd: 0, events: libc::POLLIN, revents: 0 };
        let wait = if dev.is_some() { 1500 } else { -1 };
        // SAFETY: one pollfd of our own.
        let r = unsafe { libc::poll(&mut p, 1, wait) };
        if r == 0 {
            // Quiet: the device goes back to the system.
            dev = None;
            continue;
        }
        if r < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return 1;
        }
        let mut len = [0u8; 4];
        if input.read_exact(&mut len).is_err() {
            return 0;
        }
        let len = u32::from_le_bytes(len) as usize;
        if len > MAX_SOUND {
            return 1;
        }
        let mut pcm = vec![0u8; len];
        if input.read_exact(&mut pcm).is_err() {
            return 0;
        }
        if dev.is_none() {
            match open_target(dsp) {
                Ok(d) => dev = Some(d),
                Err(e) => {
                    eprintln!("sound player: {dsp}: {e}");
                    return 1;
                }
            }
        }
        if let Some(d) = &dev {
            if let Err(e) = d.write_all(&pcm) {
                eprintln!("sound player: {dsp}: {e}");
                return 1;
            }
        }
    }
}

/// An owned Unix file descriptor closed automatically on drop.
struct OwnedFd(libc::c_int);

impl Drop for OwnedFd {
    fn drop(&mut self) {
        if self.0 >= 0 {
            // SAFETY: our own descriptor, closed once.
            unsafe { libc::close(self.0) };
        }
    }
}

/// The open audio output, set to 16-bit stereo (`rate` as negotiated).
enum Dsp {
    /// Direct named-pipe connection to `audioserver_354` (no `LD_PRELOAD` required).
    Fifo { data: OwnedFd, _req: OwnedFd, _res: OwnedFd, rate: u32 },
    /// Standard OSS device descriptor (plain `/dev/dsp` or via an `LD_PRELOAD` shim).
    Oss { fd: OwnedFd, rate: u32 },
}

impl Dsp {
    fn rate(&self) -> u32 {
        match self {
            Dsp::Fifo { rate, .. } | Dsp::Oss { rate, .. } => *rate,
        }
    }

    fn write_all(&self, pcm: &[u8]) -> std::io::Result<()> {
        match self {
            Dsp::Fifo { data, .. } => write_all_timeout(data.0, pcm, FIFO_WRITE_TIMEOUT),
            Dsp::Oss { fd, .. } => write_all(fd.0, pcm),
        }
    }
}

// OSS ioctls (linux/soundcard.h): _IOWR('P', n, int).
const SNDCTL_DSP_SPEED: u32 = 0xC004_5002;
const SNDCTL_DSP_SETFMT: u32 = 0xC004_5005;
const SNDCTL_DSP_CHANNELS: u32 = 0xC004_5006;
const SNDCTL_DSP_SETFRAGMENT: u32 = 0xC004_500A;
const AFMT_S16_LE: libc::c_int = 0x10;

/// Opens the audio target requested by explicit prefix, player mode env, or CLI default.
fn open_target(target: &str) -> Result<Dsp, String> {
    if let Some(dir) = target.strip_prefix(FIFO_TARGET_PREFIX) {
        return open_fifo(Path::new(dir));
    }
    if let Some(path) = target.strip_prefix(PLAIN_TARGET_PREFIX) {
        return open(path);
    }
    match std::env::var(SOUND_MODE_ENV).ok().as_deref() {
        Some("fifo") => {
            let dir = std::env::var(AUDIO_FIFO_DIR_ENV).unwrap_or_else(|_| AUDIO_FIFO_DIR.into());
            open_fifo(Path::new(&dir))
        }
        Some("preload") => {
            warmup_preload_open();
            open(target)
        }
        Some("plain") => open(target),
        _ => {
            if std::env::var_os("LD_PRELOAD").is_some() {
                warmup_preload_open();
                return open(target);
            }
            let force_plain = std::env::var("POCKET_MINI_SOUND_PRELOAD").ok().as_deref().map(str::trim) == Some("0");
            if target == "/dev/dsp" && !force_plain && has_audio_fifo(Path::new(AUDIO_FIFO_DIR)) {
                if let Ok(d) = open_fifo(Path::new(AUDIO_FIFO_DIR)) {
                    return Ok(d);
                }
            }
            open(target)
        }
    }
}

/// Miyoo's `libpadsp.so` lazily resolves the real `open` symbol via `dlsym(RTLD_NEXT, "open")` only
/// on non-`/dev/dsp` paths, while its `/dev/dsp` branch jumps straight through that cached function
/// pointer without a NULL check. Opening `/dev/null` once first populates the pointer so opening
/// `/dev/dsp` never segfaults when `LD_PRELOAD=libpadsp.so` is used.
fn warmup_preload_open() {
    // SAFETY: static NUL-terminated path for a harmless read-only open/close.
    let fd = unsafe { libc::open(b"/dev/null\0".as_ptr() as *const libc::c_char, libc::O_RDONLY | libc::O_CLOEXEC) };
    if fd >= 0 {
        // SAFETY: closing the descriptor just opened.
        unsafe { libc::close(fd) };
    }
}

fn open_fifo_fd(path: &Path) -> Result<OwnedFd, String> {
    let s = path.to_str().ok_or_else(|| "invalid fifo path".to_string())?;
    let c = std::ffi::CString::new(s).map_err(|e| e.to_string())?;
    // O_RDWR avoids blocking if the server is restarting and wakes a server blocked in open(O_RDONLY);
    // O_NONBLOCK keeps every subsequent read/write bounded by our poll() deadlines.
    // SAFETY: plain open of a NUL-terminated path we own.
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDWR | libc::O_NONBLOCK | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(format!("{}: {}", path.display(), std::io::Error::last_os_error()));
    }
    Ok(OwnedFd(fd))
}

/// Connects directly to `audioserver_354`'s three named pipes (`audio_fifo_server`,
/// `audio_fifo_ioctl_req`, `audio_fifo_ioctl_res`) using its 24-byte request / 28-byte reply
/// OSS ioctl wire protocol.
fn open_fifo(dir: &Path) -> Result<Dsp, String> {
    if !has_audio_fifo(dir) {
        return Err(format!("no audioserver fifos in {}", dir.display()));
    }
    let data = open_fifo_fd(&dir.join(FIFO_DATA))?;
    // Match libpadsp's low-latency pipe sizing (kernel clamps to one page, 4096 bytes) without printf.
    #[cfg(target_os = "linux")]
    // SAFETY: optional Linux fcntl on our own pipe descriptor.
    let _ = unsafe { libc::fcntl(data.0, libc::F_SETPIPE_SZ, 4096 as libc::c_int) };
    let req = open_fifo_fd(&dir.join(FIFO_IOCTL_REQ))?;
    let res = open_fifo_fd(&dir.join(FIFO_IOCTL_RES))?;

    // Short pieces (4 x 2 KiB); propagate transport timeouts (stale FIFO) while tolerating an unsupported ioctl.
    match fifo_ioctl(req.0, res.0, SNDCTL_DSP_SETFRAGMENT, (4 << 16) | 11) {
        Ok(_) | Err(FifoIoctlErr::Rejected(_)) => {}
        Err(FifoIoctlErr::Transport(e)) => return Err(e),
    }
    if fifo_ioctl(req.0, res.0, SNDCTL_DSP_SETFMT, AFMT_S16_LE).map_err(FifoIoctlErr::into_string)? != AFMT_S16_LE {
        return Err("no 16-bit format".into());
    }
    if fifo_ioctl(req.0, res.0, SNDCTL_DSP_CHANNELS, 2).map_err(FifoIoctlErr::into_string)? != 2 {
        return Err("no stereo".into());
    }
    let rate = fifo_ioctl(req.0, res.0, SNDCTL_DSP_SPEED, RATE as libc::c_int).map_err(FifoIoctlErr::into_string)?;
    Ok(Dsp::Fifo { data, _req: req, _res: res, rate: rate.clamp(8000, 96_000) as u32 })
}

enum FifoIoctlErr {
    Transport(String),
    Rejected(String),
}

impl FifoIoctlErr {
    fn into_string(self) -> String {
        match self {
            FifoIoctlErr::Transport(s) | FifoIoctlErr::Rejected(s) => s,
        }
    }
}

/// Sends one 4-byte-argument OSS ioctl over `audio_fifo_ioctl_req` / `audio_fifo_ioctl_res`.
/// Wire format (little-endian):
/// - request (24 bytes): `cmd: u32`, `arg: [u8; 16]`, `size: u32`
/// - reply   (28 bytes): `ret: i32`, `err: i32`, `arg: [u8; 16]`, `pad: u32`
fn fifo_ioctl(req_fd: libc::c_int, res_fd: libc::c_int, cmd: u32, val: libc::c_int) -> Result<libc::c_int, FifoIoctlErr> {
    // Drain any stale unread bytes from an interrupted earlier client before sending our request.
    let mut junk = [0u8; 64];
    for _ in 0..16 {
        // SAFETY: non-blocking read into our own stack buffer.
        let n = unsafe { libc::read(res_fd, junk.as_mut_ptr() as *mut libc::c_void, junk.len()) };
        if n <= 0 {
            break;
        }
    }
    let mut req = [0u8; 24];
    req[0..4].copy_from_slice(&cmd.to_le_bytes());
    req[4..8].copy_from_slice(&(val as i32).to_le_bytes());
    req[20..24].copy_from_slice(&4u32.to_le_bytes());
    write_all_timeout(req_fd, &req, FIFO_IOCTL_TIMEOUT).map_err(|e| FifoIoctlErr::Transport(format!("ioctl req: {e}")))?;
    let mut res = [0u8; 28];
    read_exact_timeout(res_fd, &mut res, FIFO_IOCTL_TIMEOUT).map_err(|e| FifoIoctlErr::Transport(format!("ioctl res: {e}")))?;
    let ret = i32::from_le_bytes([res[0], res[1], res[2], res[3]]);
    let err = i32::from_le_bytes([res[4], res[5], res[6], res[7]]);
    let out = i32::from_le_bytes([res[8], res[9], res[10], res[11]]);
    if ret < 0 {
        let msg = if err != 0 { std::io::Error::from_raw_os_error(err).to_string() } else { format!("ioctl 0x{cmd:08x} failed ({ret})") };
        return Err(FifoIoctlErr::Rejected(msg));
    }
    Ok(out as libc::c_int)
}

fn open(path: &str) -> Result<Dsp, String> {
    let c = std::ffi::CString::new(path).map_err(|e| e.to_string())?;
    // SAFETY: a plain open of a path we own.
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let fd = OwnedFd(fd);
    let set = |req: u32, v: libc::c_int| -> Result<libc::c_int, String> {
        let mut v = v;
        // SAFETY: the OSS ioctls read and write one int.
        let r = unsafe { libc::ioctl(fd.0, req as _, &mut v as *mut libc::c_int) };
        if r < 0 {
            Err(std::io::Error::last_os_error().to_string())
        } else {
            Ok(v)
        }
    };
    // Short pieces (4 x 2 KiB): a tick comes out at once, not after a long buffer.
    let _ = set(SNDCTL_DSP_SETFRAGMENT, (4 << 16) | 11);
    if set(SNDCTL_DSP_SETFMT, AFMT_S16_LE)? != AFMT_S16_LE {
        return Err("no 16-bit format".into());
    }
    if set(SNDCTL_DSP_CHANNELS, 2)? != 2 {
        return Err("no stereo".into());
    }
    let rate = set(SNDCTL_DSP_SPEED, RATE as libc::c_int)?;
    Ok(Dsp::Oss { fd, rate: rate.clamp(8000, 96_000) as u32 })
}

/// Mono samples as 16-bit little-endian stereo bytes at `GAIN`.
pub fn stereo(mono: &[i16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(mono.len() * 4);
    for &s in mono {
        let v = ((s as f32) * GAIN).round().clamp(-32768.0, 32767.0) as i16;
        let b = v.to_le_bytes();
        out.extend_from_slice(&[b[0], b[1], b[0], b[1]]);
    }
    out
}

fn write_all(fd: libc::c_int, mut b: &[u8]) -> std::io::Result<()> {
    while !b.is_empty() {
        // SAFETY: writing our own buffer to our own descriptor.
        let n = unsafe { libc::write(fd, b.as_ptr() as *const libc::c_void, b.len()) };
        if n < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        if n == 0 {
            return Err(std::io::Error::other("the device took nothing"));
        }
        b = &b[n as usize..];
    }
    Ok(())
}

fn write_all_timeout(fd: libc::c_int, mut b: &[u8], timeout: Duration) -> std::io::Result<()> {
    let deadline = Instant::now() + timeout;
    while !b.is_empty() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "audioserver write timed out"));
        }
        let mut p = libc::pollfd { fd, events: libc::POLLOUT, revents: 0 };
        // SAFETY: one pollfd of our own.
        let r = unsafe { libc::poll(&mut p, 1, left.as_millis().max(1) as libc::c_int) };
        if r < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        if r == 0 {
            continue;
        }
        if (p.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL)) != 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "audioserver fifo closed"));
        }
        // SAFETY: writing our own buffer to our own non-blocking descriptor.
        let n = unsafe { libc::write(fd, b.as_ptr() as *const libc::c_void, b.len()) };
        if n < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::Interrupted || e.kind() == std::io::ErrorKind::WouldBlock {
                continue;
            }
            return Err(e);
        }
        if n == 0 {
            return Err(std::io::Error::other("the device took nothing"));
        }
        b = &b[n as usize..];
    }
    Ok(())
}

fn read_exact_timeout(fd: libc::c_int, mut b: &mut [u8], timeout: Duration) -> std::io::Result<()> {
    let deadline = Instant::now() + timeout;
    while !b.is_empty() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "audioserver did not answer"));
        }
        let mut p = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        // SAFETY: one pollfd of our own.
        let r = unsafe { libc::poll(&mut p, 1, left.as_millis().max(1) as libc::c_int) };
        if r < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        if r == 0 {
            continue;
        }
        if (p.revents & (libc::POLLERR | libc::POLLNVAL)) != 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "audioserver fifo error"));
        }
        // SAFETY: reading into our own buffer from our own non-blocking descriptor.
        let n = unsafe { libc::read(fd, b.as_mut_ptr() as *mut libc::c_void, b.len()) };
        if n < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::Interrupted || e.kind() == std::io::ErrorKind::WouldBlock {
                continue;
            }
            return Err(e);
        }
        if n == 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "audioserver closed ioctl fifo"));
        }
        let (_, rest) = b.split_at_mut(n as usize);
        b = rest;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn a_sound_is_stereo_and_softer_than_the_sample() {
        let pcm = stereo(&[10000, -10000]);
        assert_eq!(pcm.len(), 8);
        let l = i16::from_le_bytes([pcm[0], pcm[1]]);
        let r = i16::from_le_bytes([pcm[2], pcm[3]]);
        assert_eq!(l, r);
        assert_eq!(l, 3500);
    }

    /// The variable the stand-ins read their way from (a real `LD_PRELOAD` would be the host's loader's business).
    const WAY_VAR: &str = "POCKET_MINI_TEST_PRELOAD";

    /// A stand-in player: `sh -c SCRIPT`, one plain way.
    fn sh(script: &str, wait_ms: u64) -> PlayerCmd {
        sh_ways(script, vec![Way::Plain], wait_ms)
    }

    /// A stand-in player tried in `ways`; the script sees a way's library in `$POCKET_MINI_TEST_PRELOAD`
    /// and its mode in `$POCKET_MINI_SOUND_MODE`.
    fn sh_ways(script: &str, ways: Vec<Way>, wait_ms: u64) -> PlayerCmd {
        PlayerCmd { program: "/bin/sh".into(), args: vec!["-c".into(), script.into()], ways, preload_var: WAY_VAR, probe_wait: Duration::from_millis(wait_ms) }
    }

    /// Socket-based handheld ways (libpadsp, then plain `/dev/dsp`).
    fn padsp_then_plain(script: &str, wait_ms: u64) -> PlayerCmd {
        sh_ways(script, ways_for(None, false, true), wait_ms)
    }

    /// A scratch folder of the test's own.
    fn scratch(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("mini-sound-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A stand-in that does `padsp` with a preload and `plain` without one; each start leaves a line in `starts`.
    fn two_ways(d: &std::path::Path, padsp: &str, plain: &str) -> String {
        let starts = d.join("starts");
        format!(
            "if [ -n \"${WAY_VAR}\" ]; then echo \"padsp ${WAY_VAR}\" >>'{s}'; {padsp}; else echo plain >>'{s}'; {plain}; fi",
            s = starts.display()
        )
    }

    fn starts(d: &std::path::Path) -> Vec<String> {
        std::fs::read_to_string(d.join("starts")).unwrap_or_default().lines().map(str::to_string).collect()
    }

    /// Waits until `f` holds `len` bytes (at most 3 s).
    fn grows_to(f: &std::path::Path, len: usize) -> usize {
        let t = Instant::now();
        loop {
            let n = std::fs::metadata(f).map(|m| m.len() as usize).unwrap_or(0);
            if n >= len || t.elapsed() > Duration::from_secs(3) {
                return n;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn settles(s: &Sounds, want: State) -> bool {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(5) {
            if s.state() == want {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    fn close_is_quick(s: &Sounds) {
        let t = Instant::now();
        s.close();
        assert!(t.elapsed() < Duration::from_millis(400), "close took {:?}", t.elapsed());
    }

    // On the Mini Flip the first sound once ended pocket-mini without a line (libpadsp in our own process). Now a player
    // that dies on a sound takes only itself: the sounds go off, the log says so, nothing waits.
    #[test]
    fn a_player_that_dies_on_its_first_sound_only_turns_the_sounds_off() {
        let s = Sounds::start(true, Some(sh("echo ok 48000; head -c 4 >/dev/null; kill -SEGV $$", 2000)));
        assert!(settles(&s, State::Up), "the probe answered");
        for _ in 0..20 {
            s.play(Sound::Nav);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(settles(&s, State::Off), "a dead player turns the sounds off");
        s.play(Sound::Confirm);
        close_is_quick(&s);
    }

    #[test]
    fn a_player_that_dies_at_the_probe_turns_the_sounds_off() {
        let s = Sounds::start(true, Some(sh("kill -9 $$", 2000)));
        assert!(settles(&s, State::Off));
        s.play(Sound::Nav);
        close_is_quick(&s);
    }

    #[test]
    fn a_failed_probe_turns_the_sounds_off() {
        let s = Sounds::start(true, Some(sh("echo 'err /dev/dsp: No such file or directory'; exit 1", 2000)));
        assert!(settles(&s, State::Off));
        close_is_quick(&s);
    }

    #[test]
    fn a_player_that_never_answers_is_ended_and_the_sounds_go_off() {
        let s = Sounds::start(true, Some(sh("exec sleep 30", 300)));
        assert!(settles(&s, State::Off));
        close_is_quick(&s);
    }

    #[test]
    fn without_a_device_sounds_are_silent_and_close_does_not_wait_long() {
        let s = Sounds::start(true, None);
        assert_eq!(s.state(), State::Off);
        s.play(Sound::Nav);
        close_is_quick(&s);
        assert_eq!(player_main("/nonexistent/dsp"), 1, "the player answers err and ends");
    }

    #[test]
    fn sounds_off_at_the_start_start_no_player() {
        let s = Sounds::start(false, Some(sh("echo ok 48000; exec cat >/dev/null", 2000)));
        s.play(Sound::Nav);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(s.state(), State::Idle);
    }

    #[test]
    fn a_working_player_gets_each_sound_as_length_and_bytes_and_close_ends_it() {
        let f = std::env::temp_dir().join(format!("mini-player-{}", std::process::id()));
        let _ = std::fs::remove_file(&f);
        let s = Sounds::start(true, Some(sh(&format!("echo ok 48000; exec cat >'{}'", f.display()), 2000)));
        assert!(settles(&s, State::Up));
        s.play(Sound::Nav);
        let want = stereo(&pocket_ui::ui_sound::synth_at(Sound::Nav, 48_000));
        let t = Instant::now();
        while std::fs::metadata(&f).map(|m| m.len()).unwrap_or(0) < (want.len() + 4) as u64 && t.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(10));
        }
        close_is_quick(&s);
        let got = std::fs::read(&f).unwrap();
        std::fs::remove_file(&f).unwrap();
        assert_eq!(got.len(), want.len() + 4);
        assert_eq!(u32::from_le_bytes([got[0], got[1], got[2], got[3]]) as usize, want.len());
        assert_eq!(&got[4..], &want[..]);
    }

    /// Way ordering across the Miyoo Mini family: direct audioserver FIFOs first when present (Flip/Plus),
    /// then libpadsp when present (Mini v4 / OnionOS), then plain `/dev/dsp`.
    #[test]
    fn ways_order_prefers_audioserver_fifo_then_libpadsp_then_plain_dsp() {
        let fifo = Way::Fifo(PathBuf::from(AUDIO_FIFO_DIR));
        let pad = Way::Preload(PADSP.to_string());
        assert_eq!(ways_for(None, true, true), vec![fifo.clone(), pad.clone(), Way::Plain], "Flip/Plus with FIFOs and libpadsp");
        assert_eq!(ways_for(Some(""), true, false), vec![fifo, Way::Plain], "FIFOs without libpadsp");
        assert_eq!(ways_for(None, false, true), vec![pad.clone(), Way::Plain], "Mini v4 socket audioserver: libpadsp then plain");
        assert_eq!(ways_for(None, false, false), vec![Way::Plain], "no audioserver: only plain /dev/dsp");
        assert_eq!(ways_for(Some("0"), true, true), vec![Way::Plain], "0: only plain /dev/dsp");
        assert_eq!(ways_for(Some("1"), true, false), vec![pad, Way::Plain], "1: explicit libpadsp then plain");
        assert_eq!(ways_for(Some(" /x/libother.so "), true, true), vec![Way::Preload("/x/libother.so".to_string()), Way::Plain], "custom library, then plain");
        // Verify the preload chain starts preload first and keeps it.
        let d = scratch("first");
        let s = Sounds::start(true, Some(padsp_then_plain(&two_ways(&d, "echo ok 48000; exec cat >/dev/null", "echo ok 48000; exec cat >/dev/null"), 2000)));
        assert!(settles(&s, State::Up));
        close_is_quick(&s);
        assert_eq!(starts(&d), vec![format!("padsp {PADSP}")], "libpadsp tried first and kept");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// "/dev/dsp busy" the other way round: the preload's probe fails, plain `/dev/dsp` plays.
    #[test]
    fn a_padsp_player_failing_its_probe_hands_over_to_plain_dsp() {
        let d = scratch("probe");
        let out = d.join("out");
        let s = Sounds::start(true, Some(padsp_then_plain(&two_ways(&d, "echo 'err the probe sound: Input/output error'; exit 1", &format!("echo ok 48000; exec cat >'{}'", out.display())), 2000)));
        assert!(settles(&s, State::Up), "plain /dev/dsp came up");
        s.play(Sound::Nav);
        let want = stereo(&pocket_ui::ui_sound::synth_at(Sound::Nav, 48_000)).len() + 4;
        assert_eq!(grows_to(&out, want), want, "the sound went to the plain player");
        close_is_quick(&s);
        assert_eq!(starts(&d), vec![format!("padsp {PADSP}"), "plain".to_string()]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A preload that hangs the player: ended after the probe wait, plain `/dev/dsp` within one more wait.
    #[test]
    fn a_padsp_player_that_never_answers_hands_over_within_the_wait() {
        let d = scratch("hang");
        let t = Instant::now();
        let s = Sounds::start(true, Some(padsp_then_plain(&two_ways(&d, "exec sleep 30", "echo ok 48000; exec cat >/dev/null"), 300)));
        assert!(settles(&s, State::Up));
        assert!(t.elapsed() < Duration::from_millis(1500), "took {:?}", t.elapsed());
        close_is_quick(&s);
        assert_eq!(starts(&d).len(), 2);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The Flip's old crash, now in the player: the preloaded player dies on its first real sound. Plain `/dev/dsp`
    /// takes over once and plays that sound; pocket-mini never notices more than a log line.
    #[test]
    fn a_padsp_player_dying_on_its_first_sound_hands_over_to_plain_dsp_once() {
        let d = scratch("segv");
        let out = d.join("out");
        let s = Sounds::start(true, Some(padsp_then_plain(&two_ways(&d, "echo ok 48000; head -c 4 >/dev/null; kill -SEGV $$", &format!("echo ok 48000; exec cat >'{}'", out.display())), 2000)));
        assert!(settles(&s, State::Up), "the preload's probe answered");
        // The first sound may still fit into the pipe of the player that died on it: the next one finds it gone.
        let want = stereo(&pocket_ui::ui_sound::synth_at(Sound::Nav, 48_000)).len() + 4;
        let t = Instant::now();
        while std::fs::metadata(&out).map(|m| m.len() as usize).unwrap_or(0) < want && t.elapsed() < Duration::from_secs(3) {
            s.play(Sound::Nav);
            std::thread::sleep(Duration::from_millis(30));
        }
        assert!(grows_to(&out, want) >= want, "the plain player plays the sounds");
        for _ in 0..10 {
            s.play(Sound::Confirm);
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(s.state(), State::Up);
        close_is_quick(&s);
        assert_eq!(starts(&d), vec![format!("padsp {PADSP}"), "plain".to_string()], "one hand-over, no third start");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Both ways fail (the preload dies at the probe, plain `/dev/dsp` is busy): silent, no crash, no more tries.
    #[test]
    fn when_both_ways_fail_the_sounds_go_off_without_a_crash() {
        let d = scratch("both");
        let s = Sounds::start(true, Some(padsp_then_plain(&two_ways(&d, "kill -SEGV $$", "echo 'err /dev/dsp: Device or resource busy'; exit 1"), 2000)));
        assert!(settles(&s, State::Off));
        for _ in 0..5 {
            s.play(Sound::Nav);
        }
        std::thread::sleep(Duration::from_millis(100));
        close_is_quick(&s);
        assert_eq!(starts(&d).len(), 2, "each way once");
        // A plain player that dies on a sound after a failed preload: off too, never a third start.
        let d2 = scratch("both2");
        let s = Sounds::start(true, Some(padsp_then_plain(&two_ways(&d2, "exit 1", "echo ok 48000; head -c 4 >/dev/null; kill -9 $$"), 2000)));
        assert!(settles(&s, State::Up));
        let t = Instant::now();
        while s.state() != State::Off && t.elapsed() < Duration::from_secs(3) {
            s.play(Sound::Nav);
            std::thread::sleep(Duration::from_millis(30));
        }
        assert_eq!(s.state(), State::Off);
        s.play(Sound::Nav);
        std::thread::sleep(Duration::from_millis(100));
        close_is_quick(&s);
        assert_eq!(starts(&d2).len(), 2);
        std::fs::remove_dir_all(&d).unwrap();
        std::fs::remove_dir_all(&d2).unwrap();
    }

    /// A game starting while the preload's probe still waits: close is quick, the player ends, and no plain player
    /// comes up afterwards to hold `/dev/dsp` under the emulator.
    #[test]
    fn close_during_a_slow_probe_starts_no_further_way() {
        let d = scratch("close");
        let s = Sounds::start(true, Some(padsp_then_plain(&two_ways(&d, "exec sleep 30", "echo ok 48000; exec cat >/dev/null"), 2000)));
        std::thread::sleep(Duration::from_millis(150));
        close_is_quick(&s);
        std::thread::sleep(Duration::from_millis(2300));
        assert_eq!(starts(&d), vec![format!("padsp {PADSP}")], "no plain player after close");
        assert_ne!(s.state(), State::Up);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The device's libpadsp: the firmware's, or the card's `miyoo/lib` (OnionOS).
    #[test]
    fn libpadsp_on_the_card_counts() {
        let d = scratch("padsp");
        let firmware = Path::new("/customer/lib").join(PADSP).is_file();
        assert_eq!(has_padsp(&d), firmware);
        std::fs::create_dir_all(d.join("miyoo/lib")).unwrap();
        std::fs::write(d.join("miyoo/lib").join(PADSP), b"").unwrap();
        assert!(has_padsp(&d));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_sound_is_written_to_the_device_as_16_bit_stereo() {
        // A FIFO-less stand-in: a plain file takes the bytes (the ioctls fail on it, so it must say so and stay silent).
        let p = std::env::temp_dir().join(format!("mini-dsp-{}", std::process::id()));
        std::fs::write(&p, b"").unwrap();
        assert!(open(p.to_str().unwrap()).is_err(), "a file is no sound device");
        std::fs::remove_file(&p).unwrap();
    }

    fn make_fifo(path: &Path) {
        let c = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        // SAFETY: creating a named pipe in our test scratch directory.
        let r = unsafe { libc::mkfifo(c.as_ptr(), 0o666) };
        assert_eq!(r, 0, "mkfifo {}: {}", path.display(), std::io::Error::last_os_error());
    }

    /// End-to-end test of the exact `audioserver_354` FIFO wire protocol:
    /// 24-byte ioctl requests (`cmd`, `arg[16]`, `size`), 28-byte replies (`ret`, `err`, `arg[16]`, `pad`),
    /// raw 16-bit LE stereo PCM stream on `audio_fifo_server`, and clean EOF on drop so emulators take over.
    #[test]
    fn audioserver_fifo_protocol_negotiates_ioctls_streams_pcm_and_releases_on_drop() {
        let d = scratch("fifo-ok");
        assert!(!has_audio_fifo(&d));
        make_fifo(&d.join(FIFO_DATA));
        make_fifo(&d.join(FIFO_IOCTL_REQ));
        make_fifo(&d.join(FIFO_IOCTL_RES));
        assert!(has_audio_fifo(&d));

        let d_io = d.clone();
        let ioctl_server = std::thread::spawn(move || {
            // Match audioserver_354's exact open order: O_RDONLY on req, then O_WRONLY on res.
            let mut req = std::fs::File::open(d_io.join(FIFO_IOCTL_REQ)).unwrap();
            let mut res = std::fs::OpenOptions::new().write(true).open(d_io.join(FIFO_IOCTL_RES)).unwrap();
            let mut seen = Vec::new();
            for _ in 0..4 {
                let mut buf = [0u8; 24];
                req.read_exact(&mut buf).unwrap();
                let cmd = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
                let arg = i32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]);
                let size = u32::from_le_bytes([buf[20], buf[21], buf[22], buf[23]]);
                assert_eq!(size, 4, "int ioctl payload size");
                seen.push((cmd, arg));
                let mut reply = [0u8; 28];
                // ret = 0, err = 0, echo arg at offset 8
                reply[8..12].copy_from_slice(&arg.to_le_bytes());
                res.write_all(&reply).unwrap();
            }
            seen
        });

        let d_pcm = d.clone();
        let data_server = std::thread::spawn(move || {
            // Match audioserver_354: open audio_fifo_server O_RDONLY and read until writer closes (EOF).
            let mut f = std::fs::File::open(d_pcm.join(FIFO_DATA)).unwrap();
            let mut got = Vec::new();
            f.read_to_end(&mut got).unwrap();
            got
        });

        let target = format!("{FIFO_TARGET_PREFIX}{}", d.display());
        let dsp = open_target(&target).expect("open_fifo succeeds against mock audioserver");
        assert_eq!(dsp.rate(), RATE);
        let probe = vec![0u8; (RATE as usize / 50) * 4];
        let click = stereo(&pocket_ui::ui_sound::synth_at(Sound::Nav, RATE));
        dsp.write_all(&probe).unwrap();
        dsp.write_all(&click).unwrap();
        // Dropping Dsp::Fifo closes audio_fifo_server -> server receives EOF cleanly.
        drop(dsp);

        let seen = ioctl_server.join().unwrap();
        assert_eq!(
            seen,
            vec![
                (SNDCTL_DSP_SETFRAGMENT, (4 << 16) | 11),
                (SNDCTL_DSP_SETFMT, AFMT_S16_LE),
                (SNDCTL_DSP_CHANNELS, 2),
                (SNDCTL_DSP_SPEED, RATE as i32),
            ]
        );
        let pcm = data_server.join().unwrap();
        assert_eq!(pcm.len(), probe.len() + click.len());
        assert_eq!(&pcm[..probe.len()], &probe[..]);
        assert_eq!(&pcm[probe.len()..], &click[..]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Stale `/tmp/audio_fifo_*` with no running `audioserver` must fail cleanly on timeout without hanging.
    #[test]
    fn stale_audioserver_fifos_time_out_cleanly_without_hanging() {
        let d = scratch("fifo-stale");
        make_fifo(&d.join(FIFO_DATA));
        make_fifo(&d.join(FIFO_IOCTL_REQ));
        make_fifo(&d.join(FIFO_IOCTL_RES));
        let t = Instant::now();
        let err = open_fifo(&d).err().expect("stale fifos must fail");
        assert!(t.elapsed() < Duration::from_millis(1500), "timeout took {:?}", t.elapsed());
        assert!(err.contains("did not answer") || err.contains("timed out"), "unexpected error: {err}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Unread stale bytes in `audio_fifo_ioctl_res` from a crashed previous client are drained before
    /// reading our own 28-byte reply, so negotiation stays aligned.
    #[test]
    fn audioserver_fifo_drains_stale_ioctl_reply_bytes() {
        let d = scratch("fifo-drain");
        make_fifo(&d.join(FIFO_DATA));
        make_fifo(&d.join(FIFO_IOCTL_REQ));
        make_fifo(&d.join(FIFO_IOCTL_RES));
        // Hold res open O_RDWR and pre-seed 13 junk bytes simulating a truncated earlier reply.
        let pre = open_fifo_fd(&d.join(FIFO_IOCTL_RES)).unwrap();
        write_all_timeout(pre.0, b"stale-junk!!!", Duration::from_millis(200)).unwrap();

        let d_io = d.clone();
        let server = std::thread::spawn(move || {
            let mut req = std::fs::File::open(d_io.join(FIFO_IOCTL_REQ)).unwrap();
            let mut res = std::fs::OpenOptions::new().write(true).open(d_io.join(FIFO_IOCTL_RES)).unwrap();
            for _ in 0..4 {
                let mut buf = [0u8; 24];
                req.read_exact(&mut buf).unwrap();
                let arg = i32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]);
                let mut reply = [0u8; 28];
                reply[8..12].copy_from_slice(&arg.to_le_bytes());
                res.write_all(&reply).unwrap();
            }
        });
        let dsp = open_fifo(&d).expect("stale reply bytes drained cleanly");
        assert_eq!(dsp.rate(), RATE);
        drop(dsp);
        drop(pre);
        server.join().unwrap();
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Redirecting the player's stdout to stderr while keeping a private reply descriptor guarantees
    /// that stray `printf()` calls from a preloaded library (`libpadsp.so` `pipe_resize`) never
    /// corrupt the `"ok <rate>"` line read by pocket-mini.
    #[test]
    fn reply_stdout_isolation_keeps_preload_printf_noise_out_of_handshake() {
        use std::os::unix::io::FromRawFd;
        let mut reply_pipe = [-1 as libc::c_int; 2];
        let mut err_pipe = [-1 as libc::c_int; 2];
        // SAFETY: creating two standard anonymous pipes.
        assert_eq!(unsafe { libc::pipe(reply_pipe.as_mut_ptr()) }, 0);
        assert_eq!(unsafe { libc::pipe(err_pipe.as_mut_ptr()) }, 0);
        let (reply_r, sim_stdout) = (reply_pipe[0], reply_pipe[1]);
        let (err_r, sim_stderr) = (err_pipe[0], err_pipe[1]);

        let mut reply = isolate_reply_fd(sim_stdout, sim_stderr).expect("isolate_reply_fd succeeds");
        // Simulate libpadsp.so's pipe_resize() printing to fd 1 (sim_stdout).
        write_all(sim_stdout, b"default pipe size: 65536\nnew pipe size: 4096\n").unwrap();
        // Simulate run_player writing the handshake to its private reply descriptor.
        writeln!(reply, "ok 48000").unwrap();
        reply.flush().unwrap();
        drop(reply);
        // SAFETY: closing the write ends so readers reach EOF.
        unsafe {
            libc::close(sim_stdout);
            libc::close(sim_stderr);
        }

        let mut got_reply = String::new();
        let mut got_err = String::new();
        // SAFETY: taking ownership of the read ends of both pipes.
        unsafe { std::fs::File::from_raw_fd(reply_r) }.read_to_string(&mut got_reply).unwrap();
        unsafe { std::fs::File::from_raw_fd(err_r) }.read_to_string(&mut got_err).unwrap();
        assert_eq!(got_reply, "ok 48000\n", "reply channel must contain only the handshake");
        assert!(got_err.contains("default pipe size: 65536"), "library stdout noise must land on stderr");
    }
}
