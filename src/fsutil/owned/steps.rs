//! What the steps of [`super`] did on this thread, in order, for the tests; and the place where a test steps in between two
//! of them: another program that writes to the folder at exactly that point, or a card that answers with an error.

use std::cell::RefCell;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub step: &'static str,
    pub path: PathBuf,
    /// 0 when it worked.
    pub errno: i32,
}

/// Called before a step. An errno makes the step fail with it, without its system call.
type Hook = Box<dyn FnMut(&'static str, &Path) -> Option<i32>>;

thread_local! {
    static LOG: RefCell<Option<Vec<Entry>>> = const { RefCell::new(None) };
    static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
}

/// Ends the recording also when the test panics.
struct Recording;

impl Drop for Recording {
    fn drop(&mut self) {
        LOG.with(|l| l.borrow_mut().take());
        HOOK.with(|h| h.borrow_mut().take());
    }
}

/// Runs `run` with `hook` before each of its steps; what they were, in order.
pub(crate) fn record<T>(hook: impl FnMut(&'static str, &Path) -> Option<i32> + 'static, run: impl FnOnce() -> T) -> (T, Vec<Entry>) {
    LOG.with(|l| *l.borrow_mut() = Some(Vec::new()));
    HOOK.with(|h| *h.borrow_mut() = Some(Box::new(hook)));
    let _recording = Recording;
    let done = run();
    let log = LOG.with(|l| l.borrow_mut().take()).unwrap_or_default();
    (done, log)
}

/// Whether this thread's steps are being written down: what usually runs beside the game stays on it then.
pub(crate) fn recording() -> bool {
    LOG.with(|l| l.borrow().is_some())
}

pub(super) fn before(step: &'static str, path: &Path) -> Option<i32> {
    // Out of its place while it runs, so that the hook itself may use the steps.
    let mut hook = HOOK.with(|h| h.borrow_mut().take())?;
    let errno = hook(step, path);
    HOOK.with(|h| *h.borrow_mut() = Some(hook));
    errno
}

pub(super) fn note(step: &'static str, path: &Path, error: Option<&io::Error>) {
    let errno = error.map_or(0, |e| e.raw_os_error().unwrap_or(-1));
    LOG.with(|l| {
        if let Some(log) = l.borrow_mut().as_mut() {
            log.push(Entry { step, path: path.to_path_buf(), errno });
        }
    });
}
