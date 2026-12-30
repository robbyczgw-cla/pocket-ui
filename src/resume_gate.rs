//! Whether a core is far enough to be handed a moment, or asked for one. Some cores boot on a thread of their own and lose
//! what they are given before that, or hang when asked. `moments` does nothing without a [`Cleared`], and only a [`Boot`]
//! makes one, so a way around the question doesn't compile:
//!
//! ```compile_fail,E0451
//! let cleared = pocket_ui::resume_gate::Cleared { epoch: 0, of: Default::default() };
//! ```
//!
//! PPSSPP needs more than its first frames (`state_policy::core_boots_on_its_own_thread`). Asked for a state size it stops
//! its thread until the next save or load, and unloading waits for that thread, or crashes on it. Pictures say nothing: a
//! stopped core repeats the last one as often as it is asked. Its sound does: only the running thread makes any. [`Life`]
//! keeps what the core's callbacks tell, [`Gate`] what follows from it for one instance of the core.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Counts everything after which an earlier permission no longer holds: another core instance, a refused moment, a moment
/// that couldn't be put away, a change of the boot state. One counter for a session's boot and its writes.
#[derive(Clone, Debug, Default)]
pub struct Epochs(Arc<AtomicU64>);

/// The same counter, not the same number: two sessions stand at the same number all the time.
impl PartialEq for Epochs {
    fn eq(&self, other: &Epochs) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Epochs {}

impl Epochs {
    pub fn now(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }

    /// Every [`Cleared`] and every permit from before is void.
    pub fn raise(&self) -> u64 {
        self.0.fetch_add(1, Ordering::SeqCst) + 1
    }
}

/// The core runs, as of an epoch. Not `Clone`, not `Copy`: it is asked for again each time.
#[derive(Debug, PartialEq, Eq)]
pub struct Cleared {
    epoch: u64,
    of: Epochs,
}

impl Cleared {
    /// Whether nothing has happened since that takes it back.
    pub fn holds(&self, epochs: &Epochs) -> bool {
        self.of == *epochs && self.epoch == epochs.now()
    }

    /// The epoch it was given in. What follows from it is asked against this one, never against a newer look at the counter.
    pub(crate) fn epoch(&self) -> u64 {
        self.epoch
    }
}

/// How far a core's boot is.
#[derive(Debug, PartialEq, Eq)]
pub enum BootState {
    /// Not far enough. The moment stays where it is, the core is asked for nothing, and no new Continue is written.
    Waiting,
    Ready(Cleared),
    /// It never said that it is ready. With a [`Cleared`] it is known to run all the same: its moment goes aside, and what
    /// is played from here can be saved. Without one nothing is saved.
    TimedOut(Option<Cleared>),
    /// It gave up. The moment stays, nothing is ever saved.
    Dead,
}

pub trait Boot {
    fn state(&self) -> BootState;
}

/// A core that is ready as soon as it is loaded, or whose caller has waited for its first frames.
#[derive(Debug)]
pub struct Loaded {
    epochs: Epochs,
}

impl Loaded {
    pub fn new(epochs: &Epochs) -> Loaded {
        Loaded { epochs: epochs.clone() }
    }
}

impl Boot for Loaded {
    fn state(&self) -> BootState {
        BootState::Ready(Cleared { epoch: self.epochs.now(), of: self.epochs.clone() })
    }
}

// ---- A core that boots on a thread of its own -----------------------------------------------------------------------

/// How long a core may take to say that it is ready, in time it really ran (no pause, no sleep). After that its moment is
/// put away, never loaded late into a game that is being played.
pub const BOOT_LIMIT: Duration = Duration::from_secs(60);

const UNKNOWN: u8 = 0;
/// What lay in the sound buffer from before was fetched.
const DRAINED: u8 = 1;
/// Sound came after that: the core's thread made it since it was last woken.
const RUNNING: u8 = 2;

/// What the callbacks of the loaded core tell. libretro's callbacks carry no pointer and come on any thread, so there is one
/// for the process ([`LIFE`]), without a lock; each loaded core is an instance in it.
#[derive(Debug, Default)]
pub struct Life {
    instance: AtomicU64,
    /// The instance that asked for its end (SHUTDOWN). A graphics reset, another command or a new look at it never take it
    /// back, only the next instance is alive again.
    ended: AtomicU64,
    runs: AtomicU64,
    /// It asked for changed options since it was last woken, in a run.
    asked: AtomicBool,
    proof: AtomicU8,
    /// The run in which the old sound was fetched.
    drained_in: AtomicU64,
}

pub static LIFE: Life = Life::new();

impl Life {
    pub const fn new() -> Life {
        Life {
            instance: AtomicU64::new(0),
            ended: AtomicU64::new(0),
            runs: AtomicU64::new(0),
            asked: AtomicBool::new(false),
            proof: AtomicU8::new(UNKNOWN),
            drained_in: AtomicU64::new(0),
        }
    }

    /// Another core is about to be loaded. Its number.
    pub fn begin(&self) -> u64 {
        let n = self.instance.fetch_add(1, Ordering::SeqCst) + 1;
        self.runs.store(0, Ordering::SeqCst);
        self.woken();
        n
    }

    /// SHUTDOWN: the core is over.
    pub fn end(&self) {
        self.ended.store(self.instance.load(Ordering::SeqCst), Ordering::SeqCst);
    }

    pub fn ended(&self, instance: u64) -> bool {
        self.ended.load(Ordering::SeqCst) == instance
    }

    pub fn runs(&self) -> u64 {
        self.runs.load(Ordering::SeqCst)
    }

    /// `retro_run` is about to be called.
    pub fn run(&self) {
        self.runs.fetch_add(1, Ordering::SeqCst);
    }

    /// GET_VARIABLE_UPDATE. While loading every core asks; only a run counts.
    pub fn asked_for_options(&self) {
        if self.runs() > 0 {
            self.asked.store(true, Ordering::SeqCst);
        }
    }

    /// The core handed over its sound buffer: `frames` of it, also none, also muted ones. The first time only shows that
    /// what lay there is gone.
    pub fn sound(&self, frames: usize) {
        let run = self.runs();
        match self.proof.load(Ordering::SeqCst) {
            UNKNOWN => {
                self.drained_in.store(run, Ordering::SeqCst);
                self.proof.store(DRAINED, Ordering::SeqCst);
            }
            DRAINED if frames > 0 && run != self.drained_in.load(Ordering::SeqCst) => self.proof.store(RUNNING, Ordering::SeqCst),
            _ => {}
        }
    }

    /// A call that stops and starts the core's thread. What it proved before says nothing any more.
    pub fn woken(&self) {
        self.proof.store(UNKNOWN, Ordering::SeqCst);
        self.asked.store(false, Ordering::SeqCst);
    }

    /// Whether the thread of `instance` ran since it was last woken. It can be asked for a state then, or unloaded.
    pub fn running(&self, instance: u64) -> bool {
        self.instance.load(Ordering::SeqCst) == instance && !self.ended(instance) && self.proof.load(Ordering::SeqCst) == RUNNING
    }

    fn ready(&self, instance: u64) -> bool {
        self.running(instance) && self.asked.load(Ordering::SeqCst)
    }
}

/// The time a game really ran: whatever stops it stops this.
#[derive(Debug, Default)]
struct Played {
    last: Option<Instant>,
    total: Duration,
}

impl Played {
    fn tick(&mut self, now: Instant) -> Duration {
        if let Some(last) = self.last.replace(now) {
            self.total += now.saturating_duration_since(last);
        }
        self.total
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Booting,
    Open,
    /// It said yes to a moment, which may only mean that it kept it for later.
    Handed,
    /// It ran since, or not.
    TimedOut(bool),
    Dead,
}

/// What a run of the core led to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    /// Nothing new.
    Going,
    /// It can have its moment now. Said once.
    Opened,
    /// It runs on from the moment it was handed.
    Settled,
    /// It never said that it is ready. `handed`: a moment is in it, or part of one.
    TimedOut { handed: bool },
    /// It ended itself. Nothing in it may be called any more. Said once.
    Died,
}

/// One instance of such a core, shared between the player and its watchdog.
#[derive(Debug)]
pub struct Gate {
    life: &'static Life,
    instance: u64,
    at: Mutex<(Stage, Played)>,
    epochs: Mutex<Option<Epochs>>,
}

impl Gate {
    pub fn new(life: &'static Life, instance: u64) -> Gate {
        Gate { life, instance, at: Mutex::new((Stage::Booting, Played::default())), epochs: Mutex::new(None) }
    }

    fn at(&self) -> MutexGuard<'_, (Stage, Played)> {
        self.at.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn go(&self, at: &mut Stage, to: Stage) {
        if *at != to {
            *at = to;
            if let Some(e) = self.epochs.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                e.raise();
            }
        }
    }

    pub fn ended(&self) -> bool {
        self.life.ended(self.instance)
    }

    pub fn running(&self) -> bool {
        self.life.running(self.instance)
    }

    /// Whether the player may ask it for states at all, once it runs.
    pub fn open(&self) -> bool {
        !self.ended() && matches!(self.at().0, Stage::Open | Stage::TimedOut(_))
    }

    /// Whether a moment is in it that it hasn't shown to run.
    pub fn handed(&self) -> bool {
        self.at().0 == Stage::Handed
    }

    /// After each run.
    pub fn turn(&self, now: Instant) -> Turn {
        let mut at = self.at();
        let (stage, played) = &mut *at;
        if self.ended() {
            let first = *stage != Stage::Dead;
            self.go(stage, Stage::Dead);
            return if first { Turn::Died } else { Turn::Going };
        }
        match *stage {
            Stage::Booting | Stage::Handed => {
                let handed = *stage == Stage::Handed;
                let total = played.tick(now);
                if total >= BOOT_LIMIT {
                    self.go(stage, Stage::TimedOut(self.running()));
                    return Turn::TimedOut { handed };
                }
                if !self.life.ready(self.instance) {
                    return Turn::Going;
                }
                self.go(stage, Stage::Open);
                if handed { Turn::Settled } else { Turn::Opened }
            }
            Stage::TimedOut(false) if self.running() => {
                self.go(stage, Stage::TimedOut(true));
                Turn::Going
            }
            Stage::Open | Stage::TimedOut(_) | Stage::Dead => Turn::Going,
        }
    }

    /// The game stands still (a pause, sleep): that time doesn't count.
    pub fn rest(&self) {
        self.at().1.last = None;
    }

    /// The core took a moment.
    pub fn hand_over(&self) {
        let mut at = self.at();
        self.go(&mut at.0, Stage::Handed);
    }

    /// The player gave the moment up, or it settled outside of a game's frames.
    pub fn reopen(&self) {
        let mut at = self.at();
        if at.0 == Stage::Handed {
            self.go(&mut at.0, Stage::Open);
        }
    }
}

/// The [`Boot`] of a loaded core (`libretro::Core::boot`): a [`Gate`]'s, or ready at once.
#[derive(Clone, Debug)]
pub struct CoreBoot {
    gate: Option<Arc<Gate>>,
    epochs: Epochs,
}

impl CoreBoot {
    pub fn new(gate: Option<Arc<Gate>>, epochs: &Epochs) -> CoreBoot {
        if let Some(g) = &gate {
            *g.epochs.lock().unwrap_or_else(|e| e.into_inner()) = Some(epochs.clone());
        }
        CoreBoot { gate, epochs: epochs.clone() }
    }
}

impl Boot for CoreBoot {
    fn state(&self) -> BootState {
        let cleared = || Cleared { epoch: self.epochs.now(), of: self.epochs.clone() };
        let Some(gate) = &self.gate else { return BootState::Ready(cleared()) };
        if gate.ended() {
            return BootState::Dead;
        }
        match gate.at().0 {
            Stage::Booting | Stage::Handed => BootState::Waiting,
            Stage::Open => BootState::Ready(cleared()),
            Stage::TimedOut(runs) => BootState::TimedOut(runs.then(cleared)),
            Stage::Dead => BootState::Dead,
        }
    }
}

/// The core ended itself. No call into it may follow, not even one that would clean up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CoreEnded;

impl std::fmt::Display for CoreEnded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the core ended itself")
    }
}

/// The right to call a core's first `context_reset`, before its first frame: its thread doesn't exist yet, so there is
/// nothing to prove and nothing to disturb. One for each loaded core, gone with its use:
///
/// ```compile_fail,E0382
/// fn twice(first: pocket_ui::resume_gate::FirstContext) {
///     let _ = first.start(|| ());
///     let _ = first.start(|| ());
/// }
/// ```
#[derive(Debug)]
pub struct FirstContext {
    life: &'static Life,
    /// The instance, for a core whose end is watched.
    watched: Option<u64>,
}

impl FirstContext {
    pub(crate) fn new(life: &'static Life, watched: Option<u64>) -> FirstContext {
        FirstContext { life, watched }
    }

    /// For a core that can be taken down at any time.
    #[cfg(test)]
    pub(crate) fn for_test() -> FirstContext {
        FirstContext { life: &LIFE, watched: None }
    }

    /// One of the calls that belong to the start of its graphics (Vulkan's instance and device): not after its end, and
    /// what it returns counts for nothing when it ended in it.
    pub fn step<T>(&self, call: impl FnOnce() -> T) -> Result<T, CoreEnded> {
        self.alive()?;
        let done = call();
        self.alive()?;
        Ok(done)
    }

    /// `context_reset`.
    pub fn start(self, reset: impl FnOnce()) -> Result<(), CoreEnded> {
        self.step(reset)
    }

    /// Whether nothing of a failed start may be taken down (`state_policy::core_boots_on_its_own_thread`): the core may
    /// already have a thread at work that uses it.
    pub fn watched(&self) -> bool {
        self.watched.is_some()
    }

    fn alive(&self) -> Result<(), CoreEnded> {
        if self.watched.is_some_and(|i| self.life.ended(i)) { Err(CoreEnded) } else { Ok(()) }
    }
}

/// What came of saving a session's moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MomentSaved {
    /// On the card under Continue's name, read back.
    Written,
    /// This core has no states.
    Unavailable,
    /// Not saved, or not confirmed by the card.
    Failed,
    /// A stuck game keeps the Continue it had (`freeze_guard`).
    Kept,
    /// Nothing was played yet: the Continue on the card is still the right one.
    Untouched,
}

/// A boot that a test takes through its states.
#[cfg(test)]
pub(crate) struct Steered {
    epochs: Epochs,
    at: std::cell::Cell<At>,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum At {
    Waiting,
    Ready,
    /// Known to run or not.
    TimedOut(bool),
    Dead,
}

#[cfg(test)]
impl Steered {
    pub(crate) fn new(epochs: &Epochs, at: At) -> Steered {
        Steered { epochs: epochs.clone(), at: std::cell::Cell::new(at) }
    }

    pub(crate) fn go(&self, at: At) {
        if self.at.replace(at) != at {
            self.epochs.raise();
        }
    }
}

#[cfg(test)]
impl Boot for Steered {
    fn state(&self) -> BootState {
        let cleared = || Cleared { epoch: self.epochs.now(), of: self.epochs.clone() };
        match self.at.get() {
            At::Waiting => BootState::Waiting,
            At::Ready => BootState::Ready(cleared()),
            At::TimedOut(runs) => BootState::TimedOut(runs.then(cleared)),
            At::Dead => BootState::Dead,
        }
    }
}

#[cfg(test)]
#[path = "resume_gate_tests.rs"]
mod tests;
