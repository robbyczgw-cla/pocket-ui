//! Who may write a session's Continue: one permit for each attempt, taken at the last moment, by whoever gets there first.
//! And which moments the exit watchdog may fall back on: only the ones this session took itself.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::SystemTime;

use crate::fsutil::owned::{own, Content, Own};
use crate::resume_gate::{Cleared, Epochs};

/// One per session.
#[derive(Debug)]
pub struct Desk {
    epochs: Epochs,
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    /// The attempt that was begun last.
    attempt: u64,
    /// Its permit was given out. There is no second one, also when nothing came of it.
    taken: bool,
    /// The permit is still out.
    open: bool,
    /// A moment waits to be put away: nothing may take Continue's place until it is.
    held: bool,
}

/// An attempt to save, begun before the core is asked for its state. Of one desk: another session's has the same numbers.
#[derive(Debug)]
pub struct Attempt {
    number: u64,
    of: Epochs,
}

/// Not `Clone`, not `Copy`. Dropped when the attempt is over.
#[derive(Debug)]
pub struct Permit {
    desk: Arc<Desk>,
    epoch: u64,
}

#[cfg(test)]
thread_local! {
    /// Runs once between the question whether a permission holds and the permit for it.
    pub(super) static BETWEEN: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}

/// Why there is no permit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The other writer of this attempt has it, or had it.
    Taken,
    /// The core was started again, or its boot went another way, since the question.
    Stale,
    Held,
}

impl Desk {
    pub(super) fn new(epochs: &Epochs) -> Arc<Desk> {
        Arc::new(Desk { epochs: epochs.clone(), state: Mutex::default() })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A new attempt. None while the one before still has its permit.
    pub fn begin(&self) -> Option<Attempt> {
        let mut s = self.lock();
        if s.open {
            return None;
        }
        s.attempt += 1;
        s.taken = false;
        Some(Attempt { number: s.attempt, of: self.epochs.clone() })
    }

    /// The attempt that runs, for the watchdog. None when none was begun, or its permit is gone.
    pub(super) fn running(&self) -> Option<Attempt> {
        let s = self.lock();
        (s.attempt > 0 && !s.taken).then(|| Attempt { number: s.attempt, of: self.epochs.clone() })
    }

    /// The permit of `attempt`. Right before the first step that changes a name, never before the core has answered: a
    /// writer that hangs in the core has none, and the watchdog gets it.
    pub fn take(self: &Arc<Desk>, cleared: &Cleared, attempt: &Attempt) -> Result<Permit, Refused> {
        let mut s = self.lock();
        if s.held {
            return Err(Refused::Held);
        }
        if !cleared.holds(&self.epochs) {
            return Err(Refused::Stale);
        }
        if s.open || s.taken || attempt.of != self.epochs || s.attempt != attempt.number {
            return Err(Refused::Taken);
        }
        #[cfg(test)]
        BETWEEN.with(|b| b.borrow_mut().take()).into_iter().for_each(|b| b());
        (s.open, s.taken) = (true, true);
        // The epoch that was asked about. One raised since the question makes this permit void from the start.
        Ok(Permit { desk: self.clone(), epoch: cleared.epoch() })
    }

    /// Whether a moment waits to be put away. What was permitted before is void once one does.
    pub(super) fn hold(&self, held: bool) {
        let mut s = self.lock();
        if held && !s.held {
            self.epochs.raise();
        }
        s.held = held;
    }
}

impl Permit {
    /// Asked once more right before the new moment gets its name.
    pub fn holds(&self) -> bool {
        let s = self.desk.lock();
        !s.held && self.desk.epochs.now() == self.epoch
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        self.desk.lock().open = false;
    }
}

/// A moment this session took and wrote. The file is open since, so a later one in its place changes nothing here.
#[derive(Debug)]
pub struct Capture {
    seq: u64,
    own: Own,
    /// Of the bytes in memory, before they went to the card.
    content: Content,
    from: PathBuf,
}

/// The newest of this session's own moments, newest first.
#[derive(Clone, Debug, Default)]
pub struct Captures(Arc<Mutex<Taken>>);

#[derive(Debug, Default)]
struct Taken {
    seq: u64,
    list: VecDeque<Capture>,
}

/// How many stay open.
const OPEN: usize = 3;

/// What the watchdog found.
pub(super) struct Found {
    pub bytes: Vec<u8>,
    pub at: Option<SystemTime>,
    pub from: PathBuf,
}

impl Captures {
    fn lock(&self) -> MutexGuard<'_, Taken> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `state` was written to `path` just now. Only for what the running core handed over: never for a moment that was
    /// moved, copied or put back.
    pub fn note(&self, path: &Path, state: &[u8]) {
        let content = Content::of(state);
        let Ok(own) = own(path) else { return };
        let mut t = self.lock();
        t.seq += 1;
        let seq = t.seq;
        t.list.push_front(Capture { seq, own, content, from: path.to_path_buf() });
        t.list.truncate(OPEN);
    }

    /// The Continue was written: older captures are no fallback any more.
    pub(super) fn superseded(&self) {
        self.lock().list.clear();
    }

    /// Another core instance: what the one before handed over is not its moment.
    pub fn forget(&self) {
        self.lock().list.clear();
    }

    /// The newest one that still holds what was captured, read through the file that was open all along.
    pub(super) fn newest(&self) -> Option<Found> {
        let t = self.lock();
        debug_assert!(t.list.iter().zip(t.list.iter().skip(1)).all(|(a, b)| a.seq > b.seq));
        t.list.iter().find_map(|c| {
            let (bytes, content) = c.own.read(crate::state_file::MAX_STATE as u64).ok()?;
            (content == c.content && !bytes.is_empty()).then(|| Found { bytes, at: c.own.modified().ok(), from: c.from.clone() })
        })
    }
}
