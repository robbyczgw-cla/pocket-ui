//! Rewind as both players run it: takes the running game's states, keeps the history and plays it backwards.
//!
//! Only `retro_serialize` happens on the game's thread, after the picture is out. The buffer then goes to a thread of
//! its own, which works out the difference to the state before (`rewind`), keeps the buffer as the newest state and
//! clears the one it replaces for the next time. The history itself travels with the buffer and back, so there is
//! nothing to lock:
//!
//! - while the game plays, its thread never waits: a state that is due while the last one is still away is left out;
//! - before the game's first picture nothing is taken and nothing judged: cores name placeholder sizes until then (PPSSPP
//!   128 MiB) and take their time to start;
//! - playing backwards waits for that one difference at most;
//! - a load, a reset or Rewind switched off count `epoch` up, and a history that comes back from an older one is
//!   emptied.
//!
//! The other thread never panics (release builds would abort the game): what goes wrong there comes back as `Lost`, and
//! rewind is over until the next start.
//!
//! States stay in memory, never in a file. When one is due is `rewind_pace`'s decision.

use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TryRecvError};
use std::time::Instant;

use crate::play_speed::{REWIND_BYTES, REWIND_FAILED, REWIND_FRAMES, REWIND_TOO_LARGE, REWIND_TOO_SLOW};
use crate::rewind::{Captured, Gap, Lost, Rewind};
use crate::rewind_pace::{Load, Off, Pace, MAX_STATE};

/// The longest a step back stands still, in refreshes. A longer gap (a scene too heavy for states) is jumped over.
const HOLD_MAX: u16 = crate::rewind_pace::STRIDE_MAX as u16;

/// What rewind needs from a core (`libretro::Core`; the tests have their own).
pub trait Machine {
    type Out;
    /// The game's state into `buf`, which comes empty or all zeros.
    fn capture(&self, history: &mut Rewind, buf: &mut Vec<u8>, limit: usize) -> Captured;
    /// `state`, saved a moment ago by run-ahead, into `buf`.
    fn remember(&self, history: &mut Rewind, state: &[u8], buf: &mut Vec<u8>, limit: usize) -> Captured;
    /// One state back, and the frame after it.
    fn step(&mut self, history: &mut Rewind) -> Option<Self::Out>;
}

impl Machine for crate::libretro::Core {
    type Out = (Option<crate::libretro::Frame>, Vec<i16>, Option<crate::libretro::AvInfo>, Option<crate::libretro::Geometry>);

    fn capture(&self, history: &mut Rewind, buf: &mut Vec<u8>, limit: usize) -> Captured {
        self.capture_rewind(history, buf, limit)
    }

    fn remember(&self, history: &mut Rewind, state: &[u8], buf: &mut Vec<u8>, limit: usize) -> Captured {
        self.remember_frame(history, state, buf, limit)
    }

    fn step(&mut self, history: &mut Rewind) -> Option<Self::Out> {
        self.rewind_frame(history)
    }
}

/// A refresh in which the game ran forward.
pub struct Played<'a> {
    /// Emulated frames in it.
    pub ran: u32,
    pub load: Load,
    /// The game has shown a picture since it started.
    pub rendered: bool,
    /// The state run-ahead saved of the real game in this refresh.
    pub ahead: Option<&'a [u8]>,
}

/// One refresh of playing backwards.
#[derive(Debug, PartialEq, Eq)]
pub enum Back<T> {
    /// A state back, and what the core made of it.
    Step(T),
    /// The last step stands for this refresh too: the picture stays.
    Hold,
    /// Nothing older is left (or the core refused: `Core::saves_blocked` tells).
    End,
}

struct Job {
    history: Rewind,
    state: Vec<u8>,
    gap: Gap,
    epoch: u64,
}

struct Done {
    history: Rewind,
    /// The buffer for the next state, all zeros.
    free: Vec<u8>,
    epoch: u64,
    ms: f32,
}

struct Worker {
    jobs: SyncSender<Job>,
    done: Receiver<Result<Done, Lost>>,
}

/// Times and counts for the log.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    /// States taken, and what `retro_serialize` cost the game's thread.
    pub states: u64,
    pub serialize_ms: f64,
    pub serialize_max_ms: f32,
    /// States run-ahead had saved already.
    pub shared: u64,
    /// The other thread's part: the difference and clearing the next buffer.
    pub delta_ms: f64,
    pub delta_max_ms: f32,
    /// Refreshes a due state found the last one still away, or no room beside the game's own work.
    pub away: u64,
    pub heavy: u64,
}

/// Test aid (`POCKET_CORE_REWIND_CHECK=1`): how many frames came back the way they were shown the first time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Check {
    pub same: u64,
    pub different: u64,
}

pub struct Recorder {
    /// None while the other thread works on it.
    history: Option<Rewind>,
    /// Where the next state goes: all zeros. Empty while `history` is away.
    free: Vec<u8>,
    worker: Option<Worker>,
    /// Memory held by the history and state buffer while they are on the worker thread.
    away_bytes: usize,
    epoch: u64,
    pace: Pace,
    /// Rewind is switched on.
    on: bool,
    /// The other thread ended or could not start: no rewind until the game starts again.
    failed: bool,
    /// Refreshes played since the newest state, and the checksum of the first picture among them.
    since: u16,
    first_picture: Option<u64>,
    hold: u16,
    /// The next refresh goes without a state (`skip_next`).
    skip: bool,
    /// The picture the last step back has to bring (`check`).
    expected: Option<u64>,
    /// Why rewind stopped, until a player has shown it.
    notice: Option<&'static str>,
    check: Option<Check>,
    pub stats: Stats,
    /// Runs on the other thread before each difference.
    #[cfg(test)]
    before_delta: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
}

impl Default for Recorder {
    fn default() -> Self {
        Recorder {
            history: Some(empty()),
            free: Vec::new(),
            worker: None,
            away_bytes: 0,
            epoch: 0,
            pace: Pace::default(),
            on: true,
            failed: false,
            since: 0,
            first_picture: None,
            hold: 0,
            skip: false,
            expected: None,
            notice: None,
            check: std::env::var_os("POCKET_CORE_REWIND_CHECK").map(|_| Check::default()),
            stats: Stats::default(),
            #[cfg(test)]
            before_delta: None,
        }
    }
}

const NO_MEMORY: &str = "no memory for its history";

fn empty() -> Rewind {
    Rewind::new(REWIND_BYTES, REWIND_FRAMES)
}

/// FNV-1a over the bytes of a frame.
pub fn frame_hash(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf29ce484222325, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3))
}

impl Recorder {
    /// Rewind is on or off in the settings. Switched on it looks at the game afresh; switched off it gives its memory back.
    pub fn switch(&mut self, on: bool) {
        if on == self.on {
            return;
        }
        self.on = on;
        self.rearm();
        if !on {
            self.release();
        }
    }

    /// What the game costs may have changed (its internal resolution): judged from the start again.
    pub fn rearm(&mut self) {
        self.pace = Pace::default();
        self.notice = None;
    }

    /// A load, a reset, the start's Continue: what is remembered is no longer the game's past.
    pub fn clear(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        if let Some(h) = self.history.as_mut() {
            *h = empty();
        }
        self.free = Vec::new();
        (self.since, self.first_picture, self.hold, self.expected) = (0, None, 0, None);
    }

    /// `clear`, and no memory kept for a next state. A history still away is left to its thread, which ends with it.
    fn release(&mut self) {
        self.clear();
        self.away_bytes = 0;
        if self.history.replace(empty()).is_none() {
            self.worker = None;
        }
    }

    fn stopped(&self) -> bool {
        !self.on || self.failed || self.pace.off().is_some()
    }

    /// It takes states of this game: switched on, and not stopped for it.
    pub fn active(&self) -> bool {
        !self.stopped()
    }

    /// Someone else takes a state in the next refresh (Earlier): one serialize is enough there.
    pub fn skip_next(&mut self) {
        self.skip = true;
    }

    /// Why rewind does not run though it is switched on: what its shortcut says.
    pub fn off_notice(&self) -> Option<&'static str> {
        if !self.on {
            return None;
        }
        match self.pace.off() {
            _ if self.failed => Some(REWIND_FAILED),
            Some(Off::TooSlow) => Some(REWIND_TOO_SLOW),
            Some(Off::TooLarge) => Some(REWIND_TOO_LARGE),
            None => None,
        }
    }

    /// `off_notice`, once at the moment rewind stops.
    pub fn take_notice(&mut self) -> Option<&'static str> {
        self.notice.take()
    }

    /// Rewind just stopped: said once, and its memory goes.
    fn stop(&mut self) {
        self.release();
        self.notice = self.off_notice();
    }

    fn fail(&mut self, why: &str) {
        let _ = std::io::Write::write_fmt(&mut std::io::stderr(), format_args!("rewind: {why}\n"));
        self.worker = None;
        self.history = Some(empty());
        self.failed = true;
        self.stop();
    }

    /// Steps back there are, and the memory in use. While a difference is being worked out: `len` is none until it is
    /// done, while `bytes` still counts the history and state buffer on the other thread plus `free`.
    pub fn len(&self) -> usize {
        self.history.as_ref().map_or(0, Rewind::len)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn bytes(&self) -> usize {
        self.history.as_ref().map_or(self.away_bytes, Rewind::held) + self.free.capacity()
    }

    /// What `retro_serialize` of this game costs, if rewind measured it.
    pub fn serialize_ms(&self) -> Option<f32> {
        (self.stats.states > 0).then(|| (self.stats.serialize_ms / self.stats.states as f64) as f32)
    }

    /// The history back from the other thread, if it is done.
    fn collect(&mut self) {
        if self.history.is_some() {
            return;
        }
        match self.worker.as_ref().map(|w| w.done.try_recv()) {
            Some(Ok(Ok(done))) => self.home(done),
            Some(Ok(Err(Lost))) => self.fail(NO_MEMORY),
            Some(Err(TryRecvError::Empty)) => {}
            Some(Err(TryRecvError::Disconnected)) | None => self.fail("its thread ended"),
        }
    }

    /// Waits for it: the difference being worked out right now, no more.
    pub(crate) fn settle(&mut self) {
        if self.history.is_some() {
            return;
        }
        match self.worker.as_ref().map(|w| w.done.recv()) {
            Some(Ok(Ok(done))) => self.home(done),
            Some(Ok(Err(Lost))) => self.fail(NO_MEMORY),
            _ => self.fail("its thread ended"),
        }
    }

    fn home(&mut self, done: Done) {
        self.stats.delta_ms += done.ms as f64;
        self.stats.delta_max_ms = self.stats.delta_max_ms.max(done.ms);
        self.away_bytes = 0;
        // Cleared while it was away: none of it is this game's past any more, so drop its buffers too.
        if done.epoch != self.epoch {
            self.history = Some(empty());
            self.free = Vec::new();
        } else {
            self.history = Some(done.history);
            self.free = done.free;
        }
    }

    /// The game ran forward in this refresh and its picture is out: takes a state if one is due. `picture`: the checksum
    /// of the picture shown, asked only by the test aid. The core's own GL context has to be current. True when the core
    /// was asked for its state.
    pub fn played<M: Machine>(&mut self, core: &M, p: Played, picture: impl FnOnce() -> Option<u64>) -> bool {
        self.collect();
        let skip = std::mem::take(&mut self.skip);
        if self.stopped() || p.ran == 0 || !p.rendered {
            return false;
        }
        (self.hold, self.expected) = (0, None);
        self.since = self.since.saturating_add(1);
        if self.since == 1 && self.check.is_some() && p.ran == 1 && p.ahead.is_none() {
            self.first_picture = picture();
        }
        if self.since as usize > REWIND_FRAMES {
            // The newest state is a minute old: no moment to be thrown back to.
            self.clear();
        }
        if skip {
            return false;
        }
        if !self.pace.due(p.load) {
            self.stats.heavy += self.pace.waiting() as u64;
            if self.pace.off().is_some() {
                self.stop();
            }
            return false;
        }
        let Some(history) = self.history.as_mut() else {
            self.stats.away += 1;
            return false;
        };
        let t = Instant::now();
        let mut take = |history: &mut Rewind, limit: usize| match p.ahead {
            Some(state) => core.remember(history, state, &mut self.free, limit),
            None => core.capture(history, &mut self.free, limit),
        };
        let mut got = take(history, MAX_STATE.min(history.room()));
        if matches!(got, Captured::TooLarge(n) if n <= MAX_STATE) {
            // It grew: the states of the old size are no use to it, and go before it gets its memory.
            history.clear();
            got = take(history, MAX_STATE);
        }
        let ms = t.elapsed().as_secs_f32() * 1000.0;
        match got {
            Captured::State => {
                self.pace.took(ms, p.load);
                if p.ahead.is_some() {
                    self.stats.shared += 1;
                } else {
                    self.stats.states += 1;
                    self.stats.serialize_ms += ms as f64;
                    self.stats.serialize_max_ms = self.stats.serialize_max_ms.max(ms);
                }
                self.hand_over();
            }
            Captured::TooLarge(_) => {
                self.free = Vec::new();
                self.pace.too_large();
            }
            Captured::Refused => {
                self.pace.refused();
                self.clear();
            }
        }
        if self.pace.off().is_some() {
            self.stop();
        }
        p.ahead.is_none()
    }

    /// The state in `free` goes to the other thread, with the history.
    fn hand_over(&mut self) {
        if self.worker.is_none() {
            match self.spawn() {
                Ok(w) => self.worker = Some(w),
                Err(e) => return self.fail(&format!("no thread for it: {e}")),
            }
        }
        let (Some(history), Some(worker)) = (self.history.take(), self.worker.as_ref()) else { return };
        let gap = Gap { refreshes: self.since, check: self.first_picture.take() };
        self.since = 0;
        let state = std::mem::take(&mut self.free);
        self.away_bytes = history.held() + state.capacity();
        // Never waits: there is one job at most, and it is this one.
        if worker.jobs.send(Job { history, state, gap, epoch: self.epoch }).is_err() {
            self.fail("its thread ended");
        }
    }

    /// With `POCKET_CORE_REWIND_CHECK`'s comparison on.
    #[cfg(test)]
    pub(crate) fn checking() -> Self {
        Recorder { check: Some(Check::default()), ..Recorder::default() }
    }

    #[cfg(test)]
    pub(crate) fn checked(&self) -> Check {
        self.check.unwrap_or_default()
    }

    /// A state for tests that only need a history to be there.
    #[cfg(test)]
    pub(crate) fn push(&mut self, state: &[u8]) {
        self.settle();
        if let Some(h) = self.history.as_mut() {
            h.push(state);
        }
    }

    fn spawn(&self) -> std::io::Result<Worker> {
        let (jobs, todo) = sync_channel::<Job>(1);
        let (finished, done) = sync_channel(1);
        #[cfg(test)]
        let before_delta = self.before_delta.clone();
        std::thread::Builder::new().name("rewind".into()).spawn(move || {
            behind_the_game();
            for job in todo {
                #[cfg(test)]
                if let Some(f) = &before_delta {
                    f();
                }
                let done = work(job);
                let lost = done.is_err();
                if finished.send(done).is_err() || lost {
                    return;
                }
            }
        })?;
        Ok(Worker { jobs, done })
    }

    /// One refresh of playing backwards, in real time: a step back stands for as many refreshes as lay between the two
    /// states (`HOLD_MAX` at most).
    pub fn back<M: Machine>(&mut self, core: &mut M) -> Back<M::Out> {
        if self.hold > 0 {
            self.hold -= 1;
            return Back::Hold;
        }
        self.settle();
        let Some(history) = self.history.as_mut() else { return Back::End };
        let Some(out) = core.step(history) else { return Back::End };
        let gap = history.stepped();
        self.hold = gap.refreshes.clamp(1, HOLD_MAX) - 1;
        (self.expected, self.first_picture) = (gap.check, None);
        // The game has run one frame past the state it went back to.
        self.since = 1;
        Back::Step(out)
    }

    /// The test aid: `picture` is the checksum of what the last step back brought.
    pub fn compare(&mut self, picture: impl FnOnce() -> Option<u64>) {
        let Some(check) = self.check.as_mut() else { return };
        self.first_picture = picture();
        match (self.expected.take(), self.first_picture) {
            (Some(a), Some(b)) if a == b => check.same += 1,
            (Some(_), Some(_)) => check.different += 1,
            _ => {}
        }
    }

    /// Lines for the log: what rewind cost and what it holds. None if it never took a state.
    pub fn report(&mut self) -> Vec<String> {
        self.collect();
        let mut lines = Vec::new();
        if let Some(c) = &self.check {
            lines.push(format!("rewind check: {} frames came back identical, {} differed", c.same, c.different));
        }
        let s = &self.stats;
        let taken = s.states + s.shared;
        if taken > 0 {
            let mean = |total: f64, n: u64| total / n.max(1) as f64;
            let (span, len) = self.history.as_ref().map_or((0, 0), |h| (h.refreshes(), h.len()));
            lines.push(format!(
                "rewind: {} states ({} from run-ahead), serialize {:.2} ms each (max {:.2} ms), on its own thread {:.2} ms (max {:.2} ms), every {}. refresh, \
                 left out {} (game heavy) + {} (thread busy), history {len} states over {span} refreshes in {:.1} MB{}",
                taken,
                s.shared,
                mean(s.serialize_ms, s.states),
                s.serialize_max_ms,
                mean(s.delta_ms, taken),
                s.delta_max_ms,
                self.pace.stride(),
                s.heavy,
                s.away,
                self.bytes() as f64 / 1048576.0,
                self.pace.off().map_or(String::new(), |o| format!(", stopped: {o:?}")),
            ));
        }
        lines
    }
}

/// The other thread's part of a state.
fn work(job: Job) -> Result<Done, Lost> {
    let t = Instant::now();
    let Job { mut history, state, gap, epoch } = job;
    let len = state.len();
    let mut free = history.push_owned(state, gap)?;
    free.clear();
    crate::rewind::reserve(&mut free, len)?;
    free.resize(len, 0);
    Ok(Done { history, free, epoch, ms: t.elapsed().as_secs_f32() * 1000.0 })
}

/// The calling thread gives way to the game's (Linux and Android alike).
fn behind_the_game() {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    // SAFETY: gettid and setpriority take and return plain integers; only this thread's scheduling changes.
    unsafe {
        let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS, tid, 10);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::Duration;

    /// A game whose state names its frame; `run` shows a picture that only the frame decides.
    #[derive(Default)]
    struct Game {
        frame: u64,
        /// What it says its state takes; 0: 40,000 bytes.
        size: usize,
        generation: u64,
        captures: Cell<u32>,
        refuse: Cell<bool>,
        dirty_buffers: Cell<u32>,
    }

    fn bytes_of(frame: u64, len: usize) -> Vec<u8> {
        let mut s: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
        s[..8].copy_from_slice(&frame.to_le_bytes());
        for k in 0..30u64 {
            let at = 8 + (frame * 7919 + k * 1237) as usize % (len - 8);
            s[at] ^= (frame + k) as u8 | 1;
        }
        s
    }

    impl Game {
        fn len(&self) -> usize {
            if self.size == 0 { 40_000 } else { self.size }
        }
        fn picture(&self) -> u64 {
            frame_hash(&self.frame.to_le_bytes())
        }
    }

    impl Machine for Game {
        type Out = u64;
        fn capture(&self, history: &mut Rewind, buf: &mut Vec<u8>, limit: usize) -> Captured {
            history.bind(self.generation);
            if self.len() > limit {
                return Captured::TooLarge(self.len());
            }
            if self.refuse.get() {
                buf.clear();
                return Captured::Refused;
            }
            self.captures.set(self.captures.get() + 1);
            self.dirty_buffers.set(self.dirty_buffers.get() + buf.iter().any(|b| *b != 0) as u32);
            assert!(self.len() <= history.room(), "{} bytes more than the budget has room for", self.len());
            buf.clear();
            buf.extend(bytes_of(self.frame, self.len()));
            Captured::State
        }
        fn remember(&self, history: &mut Rewind, state: &[u8], buf: &mut Vec<u8>, _: usize) -> Captured {
            history.bind(self.generation);
            buf.clear();
            buf.extend_from_slice(state);
            Captured::State
        }
        fn step(&mut self, history: &mut Rewind) -> Option<u64> {
            history.bind(self.generation);
            let len = self.len();
            let state = history.step_back()?;
            let frame = u64::from_le_bytes(state[..8].try_into().unwrap());
            assert_eq!(state, &bytes_of(frame, len)[..], "the state of frame {frame}, byte for byte");
            self.frame = frame + 1;
            Some(frame)
        }
    }

    /// The other thread stands still while the gate is shut.
    #[derive(Clone, Default)]
    struct Gate(Arc<(Mutex<bool>, Condvar)>);

    impl Gate {
        fn shut(&self, shut: bool) {
            *self.0 .0.lock().unwrap() = shut;
            self.0 .1.notify_all();
        }
        fn hook(&self) -> Arc<dyn Fn() + Send + Sync> {
            let g = self.clone();
            Arc::new(move || {
                let mut shut = g.0 .0.lock().unwrap();
                while *shut {
                    shut = g.0 .1.wait(shut).unwrap();
                }
            })
        }
    }

    // A second per refresh: how long this machine really takes for a state decides nothing here.
    fn played(ahead: Option<&[u8]>) -> Played<'_> {
        Played { ran: 1, load: Load { work_ms: 0.0, period_ms: 1000.0, fast_forward: false }, rendered: true, ahead }
    }

    fn frame(r: &mut Recorder, g: &mut Game) {
        g.frame += 1;
        let picture = g.picture();
        r.played(g, played(None), || Some(picture));
    }

    /// `frame`, and the other thread has finished before the next one.
    fn calm_frame(r: &mut Recorder, g: &mut Game) {
        frame(r, g);
        r.settle();
    }

    /// Past the first look, a state every refresh, nothing remembered.
    fn running() -> (Recorder, Game) {
        let (mut r, mut g) = (Recorder::default(), Game::default());
        for _ in 0..40 {
            calm_frame(&mut r, &mut g);
        }
        assert_eq!(r.pace.stride(), 1);
        r.clear();
        (r, g)
    }

    fn gated() -> (Recorder, Game, Gate) {
        let gate = Gate::default();
        let (mut r, g) = running();
        r.worker = None;
        r.before_delta = Some(gate.hook());
        (r, g, gate)
    }

    /// Every step there is, newest first.
    fn all_back(r: &mut Recorder, g: &mut Game) -> Vec<u64> {
        let mut out = Vec::new();
        loop {
            match r.back(g) {
                Back::Step(f) => out.push(f),
                Back::Hold => {}
                Back::End => return out,
            }
        }
    }

    #[test]
    fn plays_back_every_state_newest_first() {
        let (mut r, mut g) = running();
        let from = g.frame;
        for _ in 0..200 {
            calm_frame(&mut r, &mut g);
        }
        assert_eq!(all_back(&mut r, &mut g), (from + 1..from + 200).rev().collect::<Vec<_>>());
        assert_eq!(g.dirty_buffers.get(), 0, "every state goes into a cleared buffer");
    }

    #[test]
    fn a_slow_thread_never_holds_the_game_up_and_leaves_states_out() {
        let (mut r, mut g, gate) = gated();
        for _ in 0..10 {
            calm_frame(&mut r, &mut g);
        }
        gate.shut(true);
        let (first, before) = (g.frame + 1, g.captures.get());
        // The gate opens only after these: a game that waited for the other thread would stand here for good.
        let (told, done) = std::sync::mpsc::channel();
        let watchdog = {
            let gate = gate.clone();
            std::thread::spawn(move || {
                let in_time = done.recv_timeout(Duration::from_secs(20)).is_ok();
                gate.shut(false);
                in_time
            })
        };
        for _ in 0..50 {
            frame(&mut r, &mut g);
        }
        told.send(()).unwrap();
        assert!(watchdog.join().unwrap(), "the game waited for the other thread");
        assert_eq!(g.captures.get() - before, 1, "one state on its way, the other 49 left out");
        assert_eq!(r.stats.away, 49);
        r.settle();
        for _ in 0..3 {
            calm_frame(&mut r, &mut g);
        }
        // What is there is exact (`Game::step` compares), with a gap where the states are missing.
        let got = all_back(&mut r, &mut g);
        assert_eq!(got[..4], [first + 51, first + 50, first, first - 1]);
    }

    #[test]
    fn nothing_from_before_a_load_comes_back_even_from_the_other_thread() {
        type What = fn(&mut Recorder, &mut Game);
        let load: What = |r, _| r.clear();
        let off_and_on: What = |r, _| {
            r.switch(false);
            r.switch(true);
        };
        let new_format: What = |_, g| g.generation += 1;
        let new_size: What = |_, g| g.size = 48_000;
        for (name, what) in [("load", load), ("off and on", off_and_on), ("reset", new_format), ("size", new_size)] {
            let (mut r, mut g, gate) = gated();
            for _ in 0..20 {
                calm_frame(&mut r, &mut g);
            }
            gate.shut(true);
            frame(&mut r, &mut g);
            assert!(r.history.is_none(), "{name}: a difference is being worked out");
            what(&mut r, &mut g);
            // The game goes on somewhere else entirely.
            g.frame = 1_000_000;
            for _ in 0..5 {
                frame(&mut r, &mut g);
            }
            gate.shut(false);
            for _ in 0..60 {
                calm_frame(&mut r, &mut g);
            }
            let got = all_back(&mut r, &mut g);
            assert!(!got.is_empty() && got.iter().all(|f| *f > 1_000_000), "{name}: {got:?}");
        }
    }

    #[test]
    fn a_step_right_after_a_load_finds_nothing_old() {
        let (mut r, mut g, gate) = gated();
        for _ in 0..20 {
            calm_frame(&mut r, &mut g);
        }
        gate.shut(true);
        frame(&mut r, &mut g);
        r.clear();
        gate.shut(false);
        assert_eq!(r.back(&mut g), Back::End);
        assert!(r.is_empty());
    }

    #[test]
    fn backwards_runs_in_real_time_and_jumps_over_long_gaps() {
        let (mut r, mut g) = running();
        // States 3 refreshes apart, then a scene of 100 refreshes without one, then 3 apart again.
        let push = |r: &mut Recorder, g: &mut Game, apart: u16| {
            g.frame += apart as u64;
            let state = bytes_of(g.frame, g.len());
            r.history.as_mut().unwrap().push_owned(state, Gap::of(apart)).unwrap();
        };
        for apart in [3, 3, 3, 100, 3, 3] {
            push(&mut r, &mut g, apart);
        }
        let mut stands = Vec::new();
        loop {
            match r.back(&mut g) {
                Back::Step(_) => stands.push(1),
                Back::Hold => *stands.last_mut().unwrap() += 1,
                Back::End => break,
            }
        }
        assert_eq!(stands, [3, 3, 6, 3, 3], "refreshes each step stands for");
    }

    #[test]
    fn letting_go_ends_the_hold_and_the_next_press_steps_at_once() {
        let (mut r, mut g) = running();
        for f in 0..4 {
            r.history.as_mut().unwrap().push_owned(bytes_of(f, g.len()), Gap::of(6)).unwrap();
        }
        assert!(matches!(r.back(&mut g), Back::Step(2)));
        assert_eq!(r.back(&mut g), Back::Hold);
        g.frame = 3;
        r.pace = Pace::default(); // no state is due in this one refresh
        frame(&mut r, &mut g);
        assert!(matches!(r.back(&mut g), Back::Step(1)));
    }

    #[test]
    fn the_check_finds_every_picture_again_and_notices_a_wrong_one() {
        for apart in [1u32, 3] {
            let (mut r, mut g) = running();
            r.check = Some(Check::default());
            for n in 0..120 {
                if n % apart != 0 {
                    r.pace = Pace::default(); // not due
                } else {
                    r.pace = running().0.pace;
                }
                calm_frame(&mut r, &mut g);
            }
            let steps = r.len() as u64;
            assert_eq!(steps, 120 / apart as u64 - 1);
            // Back and forth, as a player does it: the pictures after a turn are compared as well.
            let mut compared = 0;
            for _ in 0..5 {
                while !matches!(r.back(&mut g), Back::Step(_)) {}
                let p = g.picture();
                r.compare(|| Some(p));
                compared += 1;
            }
            r.pace = running().0.pace;
            calm_frame(&mut r, &mut g);
            loop {
                match r.back(&mut g) {
                    Back::Step(_) => {
                        let p = g.picture();
                        r.compare(|| Some(p));
                        compared += 1;
                    }
                    Back::Hold => {}
                    Back::End => break,
                }
            }
            assert_eq!(compared, steps + 1, "{apart} apart");
            assert_eq!(r.check, Some(Check { same: compared, different: 0 }), "{apart} apart");
        }
        let (mut r, mut g) = running();
        r.check = Some(Check::default());
        for _ in 0..3 {
            calm_frame(&mut r, &mut g);
        }
        assert!(matches!(r.back(&mut g), Back::Step(_)));
        r.compare(|| Some(1));
        assert_eq!(r.check, Some(Check { same: 0, different: 1 }));
    }

    /// What can go wrong on the other thread, without a panic: release builds abort on one.
    #[derive(Clone, Copy, Debug)]
    enum Wrong {
        /// It gets this many buffers, then no memory.
        NoMemory(u32),
        /// It is gone before it gets the state.
        Gone,
        /// It is gone before it gives the history back.
        GoneWithIt,
    }

    #[test]
    fn a_failing_thread_ends_rewind_and_not_the_game() {
        use Wrong::*;
        for (wrong, while_playing) in [NoMemory(0), NoMemory(1), NoMemory(2), Gone, GoneWithIt].into_iter().flat_map(|w| [(w, true), (w, false)]) {
            let (mut r, mut g) = running();
            for _ in 0..5 {
                calm_frame(&mut r, &mut g);
            }
            r.worker = None;
            let (jobs, todo) = sync_channel::<Job>(1);
            let (finished, done) = sync_channel(1);
            match wrong {
                NoMemory(buffers) => r.before_delta = Some(Arc::new(move || crate::rewind::BUFFERS_LEFT.set(Some(buffers)))),
                Gone => {
                    drop(todo);
                    r.worker = Some(Worker { jobs, done });
                }
                GoneWithIt => {
                    r.worker = Some(Worker { jobs, done });
                    std::thread::spawn(move || {
                        let _ = todo.recv();
                        drop(finished);
                    });
                }
            }
            frame(&mut r, &mut g);
            if while_playing {
                let until = Instant::now() + Duration::from_secs(20);
                while r.off_notice().is_none() && Instant::now() < until {
                    frame(&mut r, &mut g);
                    std::thread::yield_now();
                }
            } else {
                assert_eq!(r.back(&mut g), Back::End, "{wrong:?}");
            }
            assert_eq!((r.take_notice(), r.take_notice()), (Some(REWIND_FAILED), None), "{wrong:?}: said once");
            assert_eq!((r.off_notice(), r.active()), (Some(REWIND_FAILED), false), "{wrong:?}: and at every press");
            let before = g.captures.get();
            for _ in 0..20 {
                frame(&mut r, &mut g);
            }
            assert_eq!((g.captures.get(), r.bytes(), r.free.capacity()), (before, 0, 0), "{wrong:?}");
            assert_eq!(r.back(&mut g), Back::End);
        }
    }

    #[test]
    fn a_core_that_is_still_starting_is_not_judged() {
        // PPSSPP: a placeholder of 128 MiB and no time left in any refresh, for far longer than `TooSlow` waits.
        let (mut r, mut g) = (Recorder::default(), Game { size: 128 << 20, ..Game::default() });
        let load = Load { work_ms: 2000.0, period_ms: 1000.0, fast_forward: false };
        for _ in 0..5000 {
            g.frame += 1;
            assert!(!r.played(&g, Played { rendered: false, load, ..played(None) }, || None));
            assert_eq!((r.free.capacity(), r.bytes(), r.take_notice()), (0, 0, None));
        }
        assert!(r.active() && r.off_notice().is_none());
        g.size = 40_000;
        for _ in 0..40 {
            calm_frame(&mut r, &mut g);
        }
        assert!(r.len() > 5, "and it records from the first pictures on");
    }

    #[test]
    fn a_state_that_grows_gets_its_memory_only_after_the_old_ones_went() {
        let (mut r, mut g) = running();
        // Hours per refresh: writing 20 MiB in a debug build on a busy machine must not make a state too slow to take.
        let calm = |r: &mut Recorder, g: &mut Game| {
            g.frame += 1;
            r.played(g, Played { load: Load { work_ms: 0.0, period_ms: 1e7, fast_forward: false }, ..played(None) }, || None);
            r.settle();
        };
        g.size = 1 << 20;
        for n in 0..70u8 {
            r.history.as_mut().unwrap().push_owned(vec![n; 1 << 20], Gap::of(1)).unwrap();
        }
        assert!(r.bytes() > REWIND_BYTES - (2 << 20), "the budget is full: {}", r.bytes());
        // `Game::capture` checks that the budget has room for what it allocates.
        g.size = MAX_STATE;
        for _ in 0..3 {
            calm(&mut r, &mut g);
            assert!(r.bytes() <= REWIND_BYTES && r.free.capacity() <= MAX_STATE, "{}", r.bytes());
        }
        assert_eq!((r.len(), r.off_notice()), (2, None));
        g.size = 1 << 20;
        calm(&mut r, &mut g);
        assert!(r.bytes() + r.free.capacity() < 5 << 20, "small again: {}", r.bytes());
    }

    #[test]
    fn a_refresh_left_to_earlier_goes_without_a_state() {
        let (mut r, mut g) = running();
        let mut asked = |r: &mut Recorder, skip: bool, ahead: bool| {
            g.frame += 1;
            if skip {
                r.skip_next();
            }
            let (before, state) = (g.captures.get(), bytes_of(g.frame, g.len()));
            let told = r.played(&g, played(ahead.then_some(&state[..])), || None);
            r.settle();
            assert_eq!(told, g.captures.get() > before, "it tells whether the core was asked");
            told
        };
        assert!(asked(&mut r, false, false), "a state every refresh");
        assert!(!asked(&mut r, true, false));
        assert!(asked(&mut r, false, false), "only that one");
        assert!(!asked(&mut r, false, true), "run-ahead's state costs no second serialize");
    }

    #[test]
    fn a_game_too_large_stops_once_it_shows_pictures_and_never_gets_a_buffer() {
        let (mut r, mut g) = (Recorder::default(), Game { size: 128 << 20, ..Game::default() });
        for _ in 0..120 {
            g.frame += 1;
            r.played(&g, Played { rendered: false, ..played(None) }, || None);
            assert_eq!((r.free.capacity(), r.take_notice()), (0, None), "the core is only starting");
        }
        // A core that names its real size once it runs is not held to the placeholder.
        g.size = 40_000;
        for _ in 0..40 {
            calm_frame(&mut r, &mut g);
        }
        assert!(!r.is_empty());
        g.size = MAX_STATE + 1;
        for _ in 0..12 {
            calm_frame(&mut r, &mut g);
        }
        assert_eq!((r.take_notice(), r.take_notice()), (Some(REWIND_TOO_LARGE), None));
        assert_eq!((r.off_notice(), r.free.capacity(), r.bytes()), (Some(REWIND_TOO_LARGE), 0, 0));
    }

    #[test]
    fn too_slow_is_said_once_and_switching_rewind_off_and_on_tries_again() {
        let (mut r, mut g) = running();
        for _ in 0..5 {
            calm_frame(&mut r, &mut g);
        }
        let heavy = |r: &mut Recorder, g: &mut Game| {
            g.frame += 1;
            r.played(g, Played { load: Load { work_ms: 999.0, period_ms: 1000.0, fast_forward: false }, ..played(None) }, || None);
        };
        let mut said = 0;
        for _ in 0..REWIND_FRAMES + 100 {
            heavy(&mut r, &mut g);
            said += (r.take_notice() == Some(REWIND_TOO_SLOW)) as u32;
        }
        assert_eq!((said, r.off_notice(), r.bytes()), (1, Some(REWIND_TOO_SLOW), 0));
        r.switch(true);
        assert_eq!(r.off_notice(), Some(REWIND_TOO_SLOW), "it was on all along");
        r.switch(false);
        assert_eq!(r.off_notice(), None, "switched off, the setting is what the shortcut names");
        r.switch(true);
        for _ in 0..60 {
            calm_frame(&mut r, &mut g);
        }
        assert!(r.off_notice().is_none() && r.len() > 10);
    }

    #[test]
    fn a_minute_without_a_state_forgets_what_was_before() {
        let (mut r, mut g) = running();
        for _ in 0..10 {
            calm_frame(&mut r, &mut g);
        }
        r.pace = Pace::default();
        g.refuse.set(false);
        let fast = Played { load: Load { work_ms: 990.0, period_ms: 1000.0, fast_forward: true }, ..played(None) };
        for _ in 0..REWIND_FRAMES - 1 {
            r.played(&g, Played { ahead: None, load: fast.load, ..fast }, || None);
        }
        assert_eq!(r.len(), 9);
        r.played(&g, Played { ahead: None, load: fast.load, ..fast }, || None);
        r.played(&g, Played { ahead: None, load: fast.load, ..fast }, || None);
        assert!(r.is_empty(), "the newest state is over a minute old");
    }

    #[test]
    fn run_aheads_state_is_kept_instead_of_another_one() {
        let (mut r, mut g) = running();
        let (before, from) = (g.captures.get(), g.frame);
        for _ in 0..10 {
            g.frame += 1;
            let state = bytes_of(g.frame, g.len());
            r.played(&g, played(Some(&state)), || None);
            r.settle();
        }
        assert_eq!(g.captures.get(), before, "the core is not asked again");
        assert_eq!(all_back(&mut r, &mut g), (from + 1..from + 10).rev().collect::<Vec<_>>());
    }

    #[test]
    fn switched_off_it_gives_its_memory_back_even_what_is_away() {
        let (mut r, mut g, gate) = gated();
        gate.shut(true);
        frame(&mut r, &mut g);
        assert!(r.bytes() >= g.len(), "in-flight buffers count toward bytes(): {}", r.bytes());
        r.switch(false);
        assert_eq!((r.bytes(), r.free.capacity()), (0, 0));
        assert!(r.worker.is_none(), "its thread ends with what it holds");
        gate.shut(false);
        frame(&mut r, &mut g);
        assert_eq!((r.bytes(), r.back(&mut g)), (0, Back::End));
    }

    #[test]
    fn refused_serialize_releases_free_and_bytes_counts_free() {
        struct GrowThenRefuse(usize);
        impl Machine for GrowThenRefuse {
            type Out = ();
            fn capture(&self, _: &mut Rewind, buf: &mut Vec<u8>, _: usize) -> Captured {
                buf.reserve_exact(self.0);
                buf.clear();
                Captured::Refused
            }
            fn remember(&self, _: &mut Rewind, _: &[u8], _: &mut Vec<u8>, _: usize) -> Captured {
                Captured::Refused
            }
            fn step(&mut self, _: &mut Rewind) -> Option<()> {
                None
            }
        }
        let (mut r, _) = running();
        r.free.reserve_exact(20 << 20);
        assert_eq!(r.bytes(), 20 << 20, "bytes() counts an unused free buffer");
        r.clear();
        assert_eq!((r.bytes(), r.free.capacity()), (0, 0), "clear() releases free");
        let core = GrowThenRefuse(20 << 20);
        assert!(r.played(&core, played(None), || None));
        assert_eq!((r.bytes(), r.free.capacity()), (0, 0), "refused serialize releases free");
    }
}
