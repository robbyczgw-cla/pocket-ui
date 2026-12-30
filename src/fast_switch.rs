//! Fast game switching: where the time between "A in the switcher" and the next game's first frame goes, and the
//! hand-over that lets the next game start while the one before is still tearing down.
//!
//! **Timing.** [`mark`] writes one line `switch-time <CLOCK_MONOTONIC ms> <program> <step>` into the log. Both
//! programs read the same clock, so pocket-ui's and pocket-core's lines can be subtracted directly (the card copy of
//! the log, `logs/pocket-ui.log`, stamps lines only once a second, too coarse for this). A handful of lines per game
//! start and end, nothing per frame: `grep switch-time /var/log/pocket-ui.log`.
//!
//! **Hand-over.** Without it the next game starts when the process of the one before has ended: its exit save, then
//! tearing down the core, GL, the window and the sound stream, then the process exit, then pocket-ui hearing of it.
//! With it, when the switcher goes from one pocket-core game to another ([`overlap_allowed`]):
//!
//! 1. pocket-ui starts every pocket-core with the write end of a pipe ([`Handoff`], [`HANDOFF_FD`]) and sends
//!    `quit handoff` instead of closing the window.
//! 2. pocket-core writes its exit save (battery save, then the resume state, each through `fsutil::write_atomic`:
//!    temp file, fsync, rename), puts the CPU and fan settings back, stops the rumble, and only then writes
//!    [`SAVED`] into the pipe ([`announce_saved`]). PipeWire's quantum is left as it is: the next game sets the same.
//! 3. That line is when pocket-ui ends the game for itself and starts the next one. The old process tears down
//!    alongside; pocket-ui still reaps it and stops it as after any Quit if it hangs.
//!
//! **The shelf without the hand-over.** Every other pocket-core game (a core not in [`OVERLAP_CORES`]) writes [`CLOSED`]
//! once it is through with everything ([`announce_closed`]): exit save confirmed, core unloaded (with the memory cards
//! it writes itself), GL, window and sound closed. What is left is the kernel ending the process, 77 to 111 ms on the
//! TrimUI Brick, and pocket-ui shows the shelf without waiting for it. It takes the line only from the running game and
//! only after its own Quit ([`takes_over`]). What may *start* next to that process stays with [`overlap_allowed`]:
//! the next game waits until it has really ended.
//!
//! A pocket-core that crashes or is killed before step 2 is complete (mid-save included) closes the pipe without the
//! line, and pocket-ui waits for the process to end as it always did. A save in progress is either the old file or
//! the new one, never half of one. What the old process still does after the line only touches its own game's files
//! (the battery save again, unchanged, so not rewritten) or nothing on disk; that is why only cores whose unload
//! writes nothing of their own may hand over ([`may_hand_over`]), and why the next game must not share a save file with it
//! ([`same_saves`]).

use std::io::{BufRead, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

/// While pocket-core writes its exit save this file holds its process id and start time: pocket-ui's Quit and power off don't
/// stop a writer (`quit::SAVE_LIMIT`).
const SAVING_FILE: &str = "/tmp/pocket-core.saving";

// A mock player and its UI share a private directory, just like their exit receipt.
fn saving_file() -> std::path::PathBuf {
    if std::env::var_os("POCKET_CORE_TEST").is_some() {
        std::env::temp_dir().join("pocket-core.saving")
    } else {
        SAVING_FILE.into()
    }
}

/// A process's group and start time out of `/proc/<pid>/stat`. The name in it may hold anything: fields count from its last `)`.
fn group_and_start(stat: &str) -> Option<(i32, u64)> {
    let fields: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
    // After the name: state (field 3), ppid, pgrp (5), ... starttime (22).
    Some((fields.get(2)?.parse().ok()?, fields.get(19)?.parse().ok()?))
}

/// Whether a mark says what game `pgid` is doing: a process of that group, the very one that wrote it (a pid used again has
/// another start time). Anything else in the file (empty, damaged, left by a killed game) is no writer.
fn mark_holds(mark: &str, pgid: i32, stat_of: impl Fn(i32) -> Option<String>) -> bool {
    let mut words = mark.split_whitespace();
    let (Some(pid), Some(start)) = (words.next().and_then(|p| p.parse::<i32>().ok()), words.next().and_then(|s| s.parse::<u64>().ok())) else {
        return false;
    };
    pid > 0 && stat_of(pid).as_deref().and_then(group_and_start) == Some((pgid, start))
}

fn proc_stat(pid: i32) -> Option<String> {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()
}

/// pocket-core: the exit save begins (`true`) or is done.
pub fn saving(begins: bool) {
    let file = &saving_file();
    if begins {
        publish_saving(file);
    } else {
        forget_own_saving(file);
    }
}

/// The whole mark appears at once (a temporary file put in place): a reader sees it complete or not at all.
fn publish_saving(file: &Path) {
    let me = std::process::id() as i32;
    if let Some((_, start)) = proc_stat(me).as_deref().and_then(group_and_start) {
        let _ = crate::fsutil::replace_file(file, format!("{me} {start}\n").as_bytes());
    }
}

/// Only the writer takes its mark away, and only its own. A mark a killed game left names a dead process: no reader counts it,
/// and the next writer's replaces it.
fn forget_own_saving(file: &Path) {
    let me = std::process::id().to_string();
    if std::fs::read_to_string(file).is_ok_and(|mark| mark.split_whitespace().next() == Some(me.as_str())) {
        let _ = std::fs::remove_file(file);
    }
}

/// pocket-ui: game `pgid` is writing its exit save now. Only looks: empty, damaged or another's is simply no mark.
pub fn saving_now(pgid: i32) -> bool {
    saving_at(&saving_file(), pgid)
}

fn saving_at(file: &Path, pgid: i32) -> bool {
    std::fs::read_to_string(file).is_ok_and(|mark| mark_holds(&mark, pgid, proc_stat))
}

/// A running pocket-core game, as pocket-ui holds on to it: its process group and when its leader started, so that a number
/// used again by another process is never this game.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PocketCoreGroup {
    pgid: i32,
    started: u64,
}

impl PocketCoreGroup {
    pub fn of(pgid: i32) -> Option<PocketCoreGroup> {
        let (group, started) = proc_stat(pgid).as_deref().and_then(group_and_start)?;
        (pgid > 1 && group == pgid).then_some(PocketCoreGroup { pgid, started })
    }

    pub fn pgid(&self) -> i32 {
        self.pgid
    }

    /// When its leader started, in the kernel's ticks.
    pub fn started(&self) -> u64 {
        self.started
    }

    /// Whether it is still this game. A group whose leader has ended keeps its number as long as anyone is left in it.
    pub fn is_there(&self) -> bool {
        proc_stat(self.pgid).as_deref().and_then(group_and_start).is_none_or(|(_, started)| started == self.started)
    }
}

/// Environment variable with the number of the descriptor pocket-core writes [`SAVED`] into.
pub const HANDOFF_FD: &str = "POCKET_HANDOFF_FD";
/// The line pocket-core writes once its exit save is complete and nothing of it touches shared state any more.
pub const SAVED: &str = "saved";
/// The line pocket-core writes when all of its teardown is done and only the end of the process is left (see the module
/// docs): for the games that didn't write [`SAVED`].
pub const CLOSED: &str = "closed";
/// `stays <token>`: the game was asked to end with that order and goes on, paused, because its save isn't confirmed. Also when
/// its answer couldn't be written (`exit_receipt`). The pipe stays open.
pub const STAYS: &str = "stays";
/// The game's cheats are off, and its core can't let go of them: only a new start is free of them (`cheats::unclear_in`).
pub const CHEATS_STAY: &str = "cheats-stay";
/// The line pocket-core writes into the same pipe when it has taken `pause` and draws no more. pocket-ui puts its
/// window over the game only then ([`wait_paused`]): a pocket-core still inside a frame when sway hides it waits in
/// `eglSwapBuffers` for a frame callback a hidden window never gets, and from then on reads no command, the Quit
/// included. (The screenshot and the `swaymsg` calls before the raise used to leave it time enough.)
pub const PAUSED: &str = "paused";
/// The first actual game picture was successfully swapped to the display.
pub const FRAME: &str = "frame";
/// Confirms that this host supports first-frame reporting, before it loads the core.
pub const STARTING: &str = "starting";
/// First presentation is about to begin: a crash between the swap and FRAME is ambiguous, never NoFrame.
pub const PRESENTING: &str = "presenting";

/// Cores whose process may still be tearing down while the next game starts: everything they keep is the battery
/// save pocket-core writes (`retro_get_memory_data`) and the states it writes, and their `retro_unload_game` and
/// `retro_deinit` write no files of their own. Tested in the virtual device (Genesis Plus GX with a cartridge: the
/// exit wrote the state and nothing else); 3D cores (GL teardown, shader caches), cores with memory cards or shared
/// files (PPSSPP's memory stick, Flycast's VMUs) and anything not listed wait for the process to end, as before.
pub const OVERLAP_CORES: &[&str] = &["gambatte", "mgba", "nestopia", "snes9x", "genesis_plus_gx"];
/// Systems whose games write files of their own at unload even on a listed core: Genesis Plus GX keeps the Mega CD's
/// backup RAM (`scd_*.brm`, shared by every CD game) and writes it when the game is unloaded.
const UNLOAD_WRITES: &[&str] = &["segacd", "megacd", "megacdjp"];

/// Whether a game of `system` on `core` may hand over (see the module docs). pocket-ui asks before it sends
/// `quit handoff`, pocket-core again before it writes the line.
pub fn may_hand_over(core: &str, system: &str) -> bool {
    OVERLAP_CORES.contains(&core) && !UNLOAD_WRITES.contains(&system)
}

/// `POCKETUI_FAST_SWITCH=0` turns the hand-over off: the switcher waits for the old process to end, as before (to
/// compare on the device; `dev.env`).
pub fn enabled() -> bool {
    std::env::var_os("POCKETUI_FAST_SWITCH").is_none_or(|v| v != "0")
}

/// A game as far as switching goes.
#[derive(Clone, Copy, Debug)]
pub struct Game<'a> {
    pub emulator: &'a str,
    pub core: &'a str,
    pub system: &'a str,
    pub rom: &'a Path,
}

/// Whether the next game may start while the process of `old` is still ending (see the module docs): both run in
/// pocket-core, `old` [`may_hand_over`], and they share no save file.
pub fn overlap_allowed(old: Game, new: Game) -> bool {
    old.emulator == "pocket-core" && new.emulator == "pocket-core" && may_hand_over(old.core, old.system) && !same_saves(old, new)
}

/// Whether two games could touch the same files: the same ROM, or the same name in the same folder (the battery
/// save lives next to the ROM, `<stem>.srm`) or in the same system (states, `savestates/<system>/<stem>.*`).
pub fn same_saves(a: Game, b: Game) -> bool {
    let stem = |g: Game| g.rom.file_stem().map(|s| s.to_os_string());
    a.rom == b.rom || (stem(a) == stem(b) && (a.rom.parent() == b.rom.parent() || a.system == b.system))
}

// ---- timing ---------------------------------------------------------------------------------------------

/// CLOCK_MONOTONIC in milliseconds: the same clock in every process.
pub fn clock_ms() -> f64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: clock_gettime only writes the timespec it is given.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as f64 * 1000.0 + ts.tv_nsec as f64 / 1e6
}

/// Logs that `step` of a game's start or end has just happened (see the module docs).
pub fn mark(step: &str) {
    println!("switch-time {:.1} {} {step}", clock_ms(), program());
    // The same step in the latency trace, to the microsecond (`trace::step`).
    crate::trace::step(step);
}

fn program() -> &'static str {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        std::env::args_os()
            .next()
            .and_then(|a| Path::new(&a).file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "?".into())
    })
}

/// Announced before the first swap containing a game picture, closing the SIGKILL gap before FRAME can be sent.
pub fn presenting_frame() {
    static DONE: AtomicBool = AtomicBool::new(false);
    if !DONE.load(Ordering::Relaxed) && !DONE.swap(true, Ordering::Relaxed) {
        if let Some(f) = HANDOFF.lock().ok().as_mut().and_then(|h| h.as_mut()) {
            let _ = f.write_all(format!("{PRESENTING}\n").as_bytes());
        }
    }
}

/// pocket-core: the first frame is on the screen. Logged once per process; one relaxed load per frame after that.
pub fn first_frame() {
    static DONE: AtomicBool = AtomicBool::new(false);
    if !DONE.load(Ordering::Relaxed) && !DONE.swap(true, Ordering::Relaxed) {
        mark("first frame");
        if let Some(f) = HANDOFF.lock().ok().as_mut().and_then(|h| h.as_mut()) {
            let _ = f.write_all(format!("{FRAME}\n").as_bytes());
        }
    }
}

// ---- pocket-core's side ---------------------------------------------------------------------------------

static HANDOFF: Mutex<Option<std::fs::File>> = Mutex::new(None);
static REQUESTED: AtomicBool = AtomicBool::new(false);

/// pocket-core at its start, before any thread or child process: notes the start in the log and takes the hand-over
/// pipe ([`take_handoff_fd`]).
pub fn process_start() {
    mark("process start");
    #[cfg(unix)]
    take_handoff_fd();
    if let Some(f) = HANDOFF.lock().ok().as_mut().and_then(|h| h.as_mut()) {
        let _ = f.write_all(format!("{STARTING}\n").as_bytes());
    }
}

/// Takes the descriptor pocket-ui passed in [`HANDOFF_FD`] and keeps it from the programs pocket-core starts itself.
#[cfg(unix)]
fn take_handoff_fd() {
    use std::os::fd::FromRawFd;
    let Some(fd) = std::env::var(HANDOFF_FD).ok().and_then(|v| v.parse::<i32>().ok()).filter(|fd| *fd > 2) else { return };
    // SAFETY: fcntl on a number we were given; it fails (and we stop) when that is no open descriptor.
    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
        return;
    }
    // SAFETY: the descriptor is open (fcntl above) and pocket-ui passed it to this process alone to own.
    let file = unsafe { std::fs::File::from_raw_fd(fd) };
    if let Ok(mut h) = HANDOFF.lock() {
        *h = Some(file);
    }
}

/// pocket-core got `quit handoff`: the hand-over line is due once the exit is far enough.
pub fn request() {
    REQUESTED.store(true, Ordering::SeqCst);
}

pub fn requested() -> bool {
    REQUESTED.load(Ordering::SeqCst)
}

/// pocket-core, on `pause`: writes [`PAUSED`] into pocket-ui's pipe (if it gave us one), which stays open.
pub fn announce_paused() {
    if let Some(f) = HANDOFF.lock().ok().as_mut().and_then(|h| h.as_mut()) {
        let _ = f.write_all(format!("{PAUSED}\n").as_bytes());
    }
}

/// pocket-core stays after the order `token`: [`STAYS`] into pocket-ui's pipe, which stays open. False: nobody hears it.
pub fn announce_stays(token: std::num::NonZeroU64) -> bool {
    HANDOFF.lock().ok().as_mut().and_then(|h| h.as_mut()).is_some_and(|f| f.write_all(format!("{STAYS} {token}\n").as_bytes()).is_ok())
}

/// pocket-core, when its core keeps codes that were switched off: [`CHEATS_STAY`] into pocket-ui's pipe, which stays open.
pub fn announce_cheats_stay() {
    if let Some(f) = HANDOFF.lock().ok().as_mut().and_then(|h| h.as_mut()) {
        let _ = f.write_all(format!("{CHEATS_STAY}\n").as_bytes());
    }
}

/// pocket-core, after the exit save and putting the system back: writes [`SAVED`] and closes the pipe, if a
/// hand-over was asked for and pocket-ui gave us one. True when the line went out.
pub fn announce_saved() -> bool {
    if !requested() {
        return false;
    }
    let Some(mut f) = HANDOFF.lock().ok().and_then(|mut h| h.take()) else { return false };
    let ok = f.write_all(format!("{SAVED}\n").as_bytes()).is_ok();
    if ok {
        mark("hand-over: saved, the next game may start");
    }
    ok
}

/// pocket-core, last of all: the exit save is confirmed (`exit_receipt`), the core unloaded, GL, window and sound closed.
/// Writes [`CLOSED`] and closes the pipe. False, and no line, after [`announce_saved`] or without a pipe.
pub fn announce_closed() -> bool {
    let Some(mut f) = HANDOFF.lock().ok().and_then(|mut h| h.take()) else { return false };
    let ok = f.write_all(format!("{CLOSED}\n").as_bytes()).is_ok();
    if ok {
        mark("hand-over: closed, only the process is left");
    }
    ok
}

// ---- pocket-ui's side -----------------------------------------------------------------------------------

/// How a pocket-core's hand-over pipe ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// [`SAVED`]: the exit save is on the card, the teardown follows.
    Saved,
    /// [`CLOSED`]: the teardown is done too.
    Closed,
    /// [`STAYS`]: it was asked and goes on. More lines follow.
    Stays(std::num::NonZeroU64),
    /// [`CHEATS_STAY`]. More lines follow.
    CheatsStay,
    /// The pipe closed without either: a crash, a kill, an exit save that wasn't confirmed. The game ends with its process.
    End,
}

/// Whether pocket-ui ends its running game on `line` of game `from`: only the game that runs now, only after a Quit of
/// our own (`asked`: that game, and whether it was asked with `quit handoff`), and [`SAVED`] only where it was asked
/// for. A game that ends by itself (SELECT + START, a power off's quit) ends with its process.
pub fn takes_over(line: Ending, from: i32, running: Option<i32>, asked: Option<(i32, bool)>) -> bool {
    let Some((game, for_switch)) = asked else { return false };
    running == Some(from) && game == from && match line {
        Ending::Saved => for_switch,
        Ending::Closed => true,
        Ending::Stays(_) | Ending::CheatsStay | Ending::End => false,
    }
}

/// Reads what a pocket-core writes into its hand-over pipe until [`SAVED`] or [`CLOSED`] came, or the pipe closed (or
/// broke) without them, which is what a crash or a kill looks like. Each [`PAUSED`] on the way calls `paused`.
pub fn saved_line(r: impl std::io::Read, paused: impl FnMut()) -> Ending {
    saved_line_with_frame(r, paused, || {}, || {}, || {}, |_| {}).unwrap_or(Ending::End)
}

fn saved_line_with_frame(r: impl std::io::Read, mut paused: impl FnMut(), mut frame: impl FnMut(), mut starting: impl FnMut(), mut presenting: impl FnMut(), mut goes_on: impl FnMut(Ending)) -> std::io::Result<Ending> {
    for l in std::io::BufReader::new(r).lines() {
        let l = l?;
        if l == SAVED {
            return Ok(Ending::Saved);
        }
        if l == CLOSED {
            return Ok(Ending::Closed);
        }
        if l == PAUSED {
            paused();
        }
        if let Some(token) = l.strip_prefix(STAYS).and_then(|t| t.strip_prefix(' ')).and_then(|t| t.parse().ok()) {
            goes_on(Ending::Stays(token));
        }
        if l == CHEATS_STAY {
            goes_on(Ending::CheatsStay);
        }
        if l == FRAME {
            frame();
        }
        if l == STARTING {
            starting();
        }
        if l == PRESENTING {
            presenting();
        }
    }
    Ok(Ending::End)
}

/// How many [`PAUSED`] lines each game's process group has sent, newest groups last.
static PAUSES: Mutex<Vec<(i32, u64)>> = Mutex::new(Vec::new());
static PAUSES_CHANGED: Condvar = Condvar::new();

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn note_paused(pgid: i32) {
    if let Ok(mut v) = PAUSES.lock() {
        match v.iter_mut().find(|(g, _)| *g == pgid) {
            Some(e) => e.1 += 1,
            None => {
                v.push((pgid, 1));
                if v.len() > ENDED_KEEP {
                    v.remove(0);
                }
            }
        }
    }
    PAUSES_CHANGED.notify_all();
}

/// pocket-ui, before it sends `pause`: the count [`wait_paused`] waits to go past.
pub fn pauses(pgid: i32) -> u64 {
    PAUSES.lock().ok().and_then(|v| v.iter().find(|(g, _)| *g == pgid).map(|e| e.1)).unwrap_or(0)
}

/// pocket-ui, after `pause`: waits up to `timeout` for pocket-core `pgid` to say it has paused (the count goes past
/// `before`); true when it did. A pocket-core without the pipe never says so: that costs the timeout.
pub fn wait_paused(pgid: i32, before: u64, timeout: Duration) -> bool {
    let until = Instant::now() + timeout;
    let Ok(mut v) = PAUSES.lock() else { return false };
    loop {
        if v.iter().any(|(g, n)| *g == pgid && *n > before) {
            return true;
        }
        let now = Instant::now();
        if now >= until {
            return false;
        }
        v = match PAUSES_CHANGED.wait_timeout(v, until - now) {
            Ok((v, _)) => v,
            Err(_) => return false,
        };
    }
}

/// The pipe a pocket-core gets to announce its exit save (see the module docs).
#[cfg(target_os = "linux")]
pub struct Handoff {
    read: std::os::fd::OwnedFd,
    write: std::os::fd::OwnedFd,
}

#[cfg(target_os = "linux")]
impl Handoff {
    /// Gives `cmd` the write end: by number in [`HANDOFF_FD`], inherited by that child only (both ends are
    /// close-on-exec here, so nothing else pocket-ui starts meanwhile gets it). None when no pipe could be made.
    pub fn attach(cmd: &mut std::process::Command) -> Option<Handoff> {
        use std::os::fd::{AsRawFd, FromRawFd};
        use std::os::unix::process::CommandExt;
        let mut fds = [0; 2];
        // SAFETY: pipe2 writes two descriptors into the array it is given.
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
            return None;
        }
        // SAFETY: both were just opened by pipe2 and are owned by nothing else.
        let (read, write) = unsafe { (std::os::fd::OwnedFd::from_raw_fd(fds[0]), std::os::fd::OwnedFd::from_raw_fd(fds[1])) };
        let fd = write.as_raw_fd();
        cmd.env(HANDOFF_FD, fd.to_string());
        // SAFETY: fcntl is async-signal-safe; in the child it only clears close-on-exec of the one descriptor.
        unsafe {
            cmd.pre_exec(move || {
                if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        Some(Handoff { read, write })
    }

    /// After the spawn of process group `pgid`: closes our write end (the child has its own) and calls `on_line`
    /// from a thread when the child announces its exit save ([`Ending::Saved`]) or the end of its teardown
    /// ([`Ending::Closed`]), and before that each time it stays after a Quit ([`Ending::Stays`]) or keeps
    /// cheats that were switched off ([`Ending::CheatsStay`]). Nothing is called when the pipe closes without them, nor for a game closed before its first
    /// picture: whether that was a start is decided at its real end (`fallback::StartOutcome`). Its pauses are counted for [`wait_paused`].
    pub fn watch(self, pgid: i32, mut on_line: impl FnMut(Ending) + Send + 'static) -> std::sync::mpsc::Receiver<crate::fallback::StartOutcome> {
        let Handoff { read, write } = self;
        drop(write);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut supports_frames = false;
            let mut presenting = false;
            let mut shown = false;
            let result = saved_line_with_frame(std::fs::File::from(read), || note_paused(pgid), || {
                shown = true;
                let _ = tx.send(crate::fallback::StartOutcome::Shown);
            }, || supports_frames = true, || presenting = true, &mut on_line);
            match result {
                Ok(Ending::Saved) => on_line(Ending::Saved),
                Ok(Ending::Closed) if shown => on_line(Ending::Closed),
                _ => {}
            }
            if result.is_ok() && supports_frames && !presenting {
                let _ = tx.send(crate::fallback::StartOutcome::NoFrame);
            }
        });
        rx
    }
}

/// Processes of games that have ended, as the threads waiting for them saw it: lets a start wait for a game that
/// is still tearing down after its hand-over (the same game again, or one sharing its saves).
static ENDED: Mutex<Vec<i32>> = Mutex::new(Vec::new());
static ENDED_CHANGED: Condvar = Condvar::new();
/// The newest this many ended processes are remembered.
const ENDED_KEEP: usize = 16;

/// A new game must never inherit an exit confirmation from a recycled process group number.
pub fn note_started(pgid: i32) {
    if let Ok(mut v) = ENDED.lock() {
        v.retain(|p| *p != pgid);
    }
}

/// The game's process group `pgid` has ended (its leader was reaped).
pub fn note_ended(pgid: i32) {
    if let Ok(mut v) = ENDED.lock() {
        v.retain(|p| *p != pgid);
        v.push(pgid);
        if v.len() > ENDED_KEEP {
            v.remove(0);
        }
    }
    ENDED_CHANGED.notify_all();
}

/// Waits up to `timeout` for [`note_ended`] of `pgid`; true when it ended.
pub fn wait_ended(pgid: i32, timeout: Duration) -> bool {
    let until = Instant::now() + timeout;
    let Ok(mut v) = ENDED.lock() else { return false };
    loop {
        if v.contains(&pgid) {
            return true;
        }
        let now = Instant::now();
        if now >= until {
            return false;
        }
        v = match ENDED_CHANGED.wait_timeout(v, until - now) {
            Ok((v, _)) => v,
            Err(_) => return false,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saving_mark_counts_only_for_the_process_that_wrote_it_in_this_game() {
        // pid, (name), state, ppid, pgrp, ... with 22 as starttime: a name with blanks and brackets doesn't shift them.
        let stat = |pgrp: i32, start: u64| format!("41 (pocket (core) x) S 1 {pgrp} 41 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 {start} 0 0");
        let live = |pgrp, start| move |pid: i32| (pid == 41).then(|| stat(pgrp, start));
        assert!(mark_holds("41 777", 40, live(40, 777)));
        assert!(mark_holds("41 777\n", 40, live(40, 777)));
        assert!(!mark_holds("41 777", 39, live(40, 777)), "another game's group");
        assert!(!mark_holds("41 777", 40, live(40, 778)), "the pid used again by another process");
        assert!(!mark_holds("42 777", 40, live(40, 777)), "the writer is gone");
        for bad in ["", " ", "41", "-1 777", "0 777", "abc 777", "41 abc", "../1 777"] {
            assert!(!mark_holds(bad, 40, |_| Some(stat(40, 777))), "{bad:?}");
        }
    }

    use crate::testutil::TestDir;
    use std::path::PathBuf;

    fn game<'a>(emulator: &'a str, core: &'a str, system: &'a str, rom: &'a PathBuf) -> Game<'a> {
        Game { emulator, core, system, rom }
    }

    #[test]
    fn only_listed_pocket_core_games_hand_over_to_pocket_core_games() {
        let (snes, gba, psp, other_snes) = (
            PathBuf::from("/storage/roms/snes/Contra III.smc"),
            PathBuf::from("/storage/roms/gba/MegaMan.gba"),
            PathBuf::from("/storage/roms/psp/Game.iso"),
            PathBuf::from("/storage/roms/snes/Zelda.smc"),
        );
        let pc = |core, system, rom| game("pocket-core", core, system, rom);
        assert!(overlap_allowed(pc("snes9x", "snes", &snes), pc("mgba", "gba", &gba)));
        assert!(overlap_allowed(pc("mgba", "gba", &gba), pc("snes9x", "snes", &snes)));
        assert!(overlap_allowed(pc("snes9x", "snes", &snes), pc("snes9x", "snes", &other_snes)), "two games of one system");
        assert!(overlap_allowed(pc("mgba", "gba", &gba), pc("ppsspp", "psp", &psp)), "a heavy core may start next to a light one ending");
        assert!(!overlap_allowed(pc("ppsspp", "psp", &psp), pc("mgba", "gba", &gba)), "a 3D core ends before the next starts");
        assert!(!overlap_allowed(pc("mgba", "gba", &gba), game("retroarch", "mgba", "gba", &gba)), "RetroArch next: as before");
        assert!(!overlap_allowed(game("retroarch", "snes9x", "snes", &snes), pc("mgba", "gba", &gba)), "RetroArch ending: as before");
        assert!(!overlap_allowed(game("ps2", "pcsx2", "ps2", &psp), pc("mgba", "gba", &gba)), "standalone ending: as before");
        assert!(!overlap_allowed(pc("snes9x", "snes", &snes), pc("snes9x", "snes", &snes)), "the same game again waits");
        let (md, cd) = (PathBuf::from("/storage/roms/megadrive/Sonic.md"), PathBuf::from("/storage/roms/segacd/Sonic CD.chd"));
        assert!(overlap_allowed(pc("genesis_plus_gx", "megadrive", &md), pc("mgba", "gba", &gba)), "Mega Drive cartridge");
        assert!(!overlap_allowed(pc("genesis_plus_gx", "segacd", &cd), pc("mgba", "gba", &gba)), "Mega CD writes its backup RAM at unload");
    }

    #[test]
    fn games_that_could_share_a_save_file_never_overlap() {
        let a = PathBuf::from("/storage/roms/snes/Game.smc");
        let b = PathBuf::from("/storage/roms/snes/Game.sfc");
        let c = PathBuf::from("/storage/roms/snes/sub/Game.smc");
        let d = PathBuf::from("/storage/roms/gb/Game.gb");
        let e = PathBuf::from("/storage/roms/gbc/Game.gbc");
        let pc = |system, rom| game("pocket-core", "snes9x", system, rom);
        assert!(same_saves(pc("snes", &a), pc("snes", &b)), "same .srm next to both");
        assert!(same_saves(pc("snes", &a), pc("snes", &c)), "same states in savestates/snes");
        assert!(!same_saves(pc("gb", &d), pc("gbc", &e)), "other folder, other system");
        assert!(same_saves(pc("gb", &d), pc("gb", &d)));
    }

    #[test]
    fn the_saved_line_counts_only_when_it_came_before_the_pipe_closed() {
        let none = || {};
        for (word, line) in [("saved", Ending::Saved), ("closed", Ending::Closed)] {
            let read = |text: String| saved_line(text.as_bytes(), none);
            assert_eq!(read(format!("{word}\n")), line);
            assert_eq!(read(word.into()), line, "a last line without its newline");
            assert_eq!(read(word[..3].into()), Ending::End, "cut off mid-line");
            assert_eq!(read(format!("{word} later\n")), Ending::End);
            let mut paused = 0;
            assert_eq!(saved_line(format!("starting\npaused\nframe\npaused\n{word}\n").as_bytes(), || paused += 1), line, "pauses on the way don't end it");
            assert_eq!(paused, 2);
        }
        let mut said = Vec::new();
        let end = saved_line_with_frame(&b"frame\nstays 7\ncheats-stay\nclosed\n"[..], none, none, none, none, |line| said.push(line)).unwrap();
        assert_eq!((said, end), (vec![Ending::Stays(std::num::NonZeroU64::new(7).unwrap()), Ending::CheatsStay], Ending::Closed), "the game goes on after these");
        assert_eq!(saved_line(&b""[..], none), Ending::End, "ended without a word: crashed or killed");
        assert_eq!(saved_line(&b"starting\npresenting\nframe\n"[..], none), Ending::End, "a crash in the game");
    }

    #[test]
    fn a_line_ends_only_the_running_game_and_only_after_our_own_quit() {
        let (game, other) = (4001, 4002);
        let (switch, quit) = (Some((game, true)), Some((game, false)));
        assert!(takes_over(Ending::Closed, game, Some(game), quit), "Quit to the shelf");
        assert!(takes_over(Ending::Closed, game, Some(game), switch), "asked to hand over, closed instead");
        assert!(takes_over(Ending::Saved, game, Some(game), switch));
        assert!(!takes_over(Ending::Saved, game, Some(game), quit), "a plain quit is no hand-over");
        for line in [Ending::Saved, Ending::Closed] {
            assert!(!takes_over(line, game, Some(game), None), "{line:?}: SELECT + START or a power off, not our Quit");
            assert!(!takes_over(line, other, Some(game), switch), "{line:?}: a late line of the game before");
            assert!(!takes_over(line, game, Some(other), switch), "{line:?}: the next game runs already");
            assert!(!takes_over(line, game, None, switch), "{line:?}: ended already");
            assert!(!takes_over(line, game, Some(game), Some((other, true))), "{line:?}: another game was asked");
        }
        assert!(!takes_over(Ending::End, game, Some(game), switch), "a crash waits for the process");
    }

    #[test]
    fn nothing_is_announced_unless_asked() {
        // Not requested in this test process: no line, even without a pipe to write to.
        if !requested() {
            assert!(!announce_saved());
        }
    }

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_waiting_for_a_pause() {
        let pgid = 9_200_001;
        let before = pauses(pgid);
        assert!(!wait_paused(pgid, before, Duration::from_millis(20)), "nothing said yet");
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            note_paused(pgid);
        });
        assert!(wait_paused(pgid, before, crate::testutil::timeout(Duration::from_secs(5))));
        t.join().unwrap();
        assert!(!wait_paused(pgid, pauses(pgid), Duration::from_millis(10)), "an earlier pause doesn't count for the next");
    }

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_waiting_for_an_ended_game() {
        let pgid = 9_000_001;
        assert!(!wait_ended(pgid, Duration::from_millis(20)));
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            note_ended(pgid);
        });
        assert!(wait_ended(pgid, crate::testutil::timeout(Duration::from_secs(5))));
        t.join().unwrap();
        note_started(pgid);
        assert!(!wait_ended(pgid, Duration::ZERO), "a new game with the same group still runs");
        for p in 0..ENDED_KEEP as i32 + 1 {
            note_ended(9_100_000 + p);
        }
        assert!(!ENDED.lock().unwrap().contains(&9_100_000), "only the newest are kept");
    }

    /// The hand-over with real processes: the line arrives while the child still runs (the next game starts
    /// before the old process has ended), and a child that dies first never counts as saved.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_child_announces_before_it_ends_and_a_killed_one_never_does() {
        use std::sync::mpsc;
        let run = |script: &str| {
            let mut cmd = std::process::Command::new("sh");
            cmd.args(["-c", script]).stdin(std::process::Stdio::piped());
            let h = Handoff::attach(&mut cmd).expect("pipe");
            let mut child = cmd.spawn().unwrap();
            let (tx, rx) = mpsc::channel();
            let Handoff { read, write } = h;
            drop(write);
            std::thread::spawn(move || {
                let saved = saved_line(std::fs::File::from(read), || {});
                let _ = tx.send(saved);
            });
            let saved = rx.recv_timeout(crate::testutil::timeout(Duration::from_secs(120))).unwrap();
            let running_then = child.try_wait().unwrap().is_none();
            drop(child.stdin.take()); // EOF releases the acknowledged child.
            child.wait().unwrap();
            (saved != Ending::End, running_then)
        };
        // `/dev/fd/N` rather than `>&N`: dash (Debian's sh) only takes single-digit descriptors there, and with the
        // whole suite running the pipe's number can have two.
        let (saved, running) = run(r#"echo saved > "/dev/fd/$POCKET_HANDOFF_FD"; read -r release"#);
        assert!(saved && running, "saved {saved}, child still running {running}");
        let (saved, _) = run("kill -9 $$");
        assert!(!saved, "a process killed before its line never counts as saved");
        let (saved, _) = run(r#"printf sav > "/dev/fd/$POCKET_HANDOFF_FD"; kill -9 $$"#);
        assert!(!saved, "nor one killed mid-line");
    }

    /// What the line promises: whoever acts on it finds the exit save complete on disk. A stand-in for pocket-core
    /// writes the state the way `fsutil::write_atomic` does (temp file, rename) and announces afterwards. Without the
    /// sync: a reader sees the bytes either way, and with uutils coreutils `sync FILE` flushes the whole disk.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_save_is_complete_when_the_line_arrives() {
        use std::sync::mpsc;
        let dir = TestDir::new("handoff");
        let state = dir.join("game.pstate.auto");
        std::fs::write(&state, b"old").unwrap();
        let mut cmd = std::process::Command::new("sh");
        cmd.arg("-c").arg(r#"head -c 800000 /dev/zero > "$1.tmp" && mv "$1.tmp" "$1" && echo saved > "/dev/fd/$POCKET_HANDOFF_FD"; read -r release"#).arg("sh").arg(&state).stdin(std::process::Stdio::piped());
        let h = Handoff::attach(&mut cmd).expect("pipe");
        let mut child = cmd.spawn().unwrap();
        let (tx, rx) = mpsc::channel();
        let read = state.clone();
        h.watch(0, move |_| tx.send(std::fs::metadata(&read).map(|m| m.len()).unwrap_or(0)).unwrap());
        // Observe the completed file while the acknowledged child is still alive.
        // The load-aware guard catches a broken writer/pipe, not disk throughput.
        assert_eq!(rx.recv_timeout(crate::testutil::timeout(Duration::from_secs(120))), Ok(800_000), "the whole new state, not the old one or a part");
        drop(child.stdin.take());
        child.wait().unwrap();
    }

    /// Drain buffered launch evidence even if the child was killed before the pipe watcher ran.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_sigkill_after_a_frame_never_becomes_a_start_failure() {
        use crate::fallback::{self, StartOutcome};
        use std::os::unix::process::ExitStatusExt;
        for (line, expected) in [("starting\npresenting\nframe", StartOutcome::Shown), ("starting\npresenting", StartOutcome::Unknown), ("starting", StartOutcome::NoFrame), ("", StartOutcome::Unknown)] {
            let mut cmd = std::process::Command::new("python3");
            cmd.args(["-c", "import os,signal,sys; os.write(int(os.environ['POCKET_HANDOFF_FD']), (sys.argv[1]+'\\n').encode()); os.kill(os.getpid(), signal.SIGKILL)", line]);
            let pipe = Handoff::attach(&mut cmd).unwrap();
            let mut child = cmd.spawn().unwrap();
            let status = child.wait().unwrap();
            assert_eq!(status.signal(), Some(libc::SIGKILL));
            // Start reading only AFTER the kill: no scheduling race can lose the first-frame evidence.
            let observed = pipe.watch(child.id() as i32, |_| panic!("a killed game did not save"))
                .recv_timeout(crate::testutil::timeout(Duration::from_secs(5))).unwrap_or_default();
            assert_eq!(observed, expected);
            assert_eq!(fallback::should_retry(false, observed, false, None), expected == StartOutcome::NoFrame);
        }
    }

    /// Only the child gets the write end: a second process started meanwhile can't hold the pipe open.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_write_end_reaches_only_its_child() {
        let mut cmd = std::process::Command::new("sh");
        cmd.args(["-c", "true"]);
        let h = Handoff::attach(&mut cmd).expect("pipe");
        let fd = std::os::fd::AsRawFd::as_raw_fd(&h.write);
        // SAFETY: F_GETFD on a descriptor we own.
        assert_eq!(unsafe { libc::fcntl(fd, libc::F_GETFD) } & libc::FD_CLOEXEC, libc::FD_CLOEXEC);
        cmd.spawn().unwrap().wait().unwrap();
        h.watch(0, |_| {});
    }

    #[test]
    fn a_reader_never_takes_away_a_mark_and_a_writer_publishes_it_whole() {
        let d = crate::testutil::TestDir::new("saving-mark");
        let file = d.join("saving");
        let me = std::process::id() as i32;
        let (group, _) = group_and_start(&proc_stat(me).unwrap()).unwrap();
        // What the old writer showed between its open and its write: an empty file. The reader leaves it.
        std::fs::write(&file, "").unwrap();
        assert!(!saving_at(&file, group));
        assert!(file.exists(), "not unlinked under the writer");
        std::fs::write(&file, "12").unwrap();
        assert!(!saving_at(&file, group), "a partial mark is no mark");
        assert!(file.exists());
        // A dead process's mark: ignored, still there, and replaced by the next writer.
        std::fs::write(&file, "2147483646 99").unwrap();
        assert!(!saving_at(&file, group));
        assert!(file.exists());
        // Another's mark isn't this writer's to remove.
        forget_own_saving(&file);
        assert!(file.exists());
        publish_saving(&file);
        assert!(std::fs::read_to_string(&file).unwrap().ends_with('\n'), "saving mark ends with a newline for shell readers");
        assert!(saving_at(&file, group));
        assert!(!saving_at(&file, group + 1), "another game's group");
        let left: Vec<_> = std::fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, ["saving"], "no temporary file left");
        forget_own_saving(&file);
        assert!(!file.exists() && !saving_at(&file, group));
    }
}
