//! Waiting for the card writer while Android waits for us. As the view's window goes, Android's main thread stands still
//! until the native loop is through with it, and a main thread that stands still for five seconds is an app that "isn't
//! responding". `fsutil::settle` gives a slow card 30 s, so the loop waits for it here, a short time only: the wait
//! itself goes on on a thread, and so does the writer. Nothing queued is dropped.
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

/// All the time the view's going behind may take (`HandheldActivity`'s own end has 1.5 s, `DisplayGuard.NATIVE_FLUSH_BUDGET_MS`).
pub const BUDGET: Duration = Duration::from_millis(1200);

pub struct BriefSettle {
    asks: Mutex<Asks>,
    settled: Condvar,
}

struct Asks {
    /// How often it was asked for, and up to which ask everything queued before it is written.
    asked: u64,
    written: u64,
    /// A thread waits for the writer.
    waiting: bool,
}

impl BriefSettle {
    pub const fn new() -> Self {
        Self { asks: Mutex::new(Asks { asked: 0, written: 0, waiting: false }), settled: Condvar::new() }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Asks> {
        self.asks.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Waits until `settle` (true: nothing is waiting any more) has seen everything queued before this call written, at
    /// the latest until `until`. False: it is still being written, or `settle` gave up. One thread waits at a time,
    /// however often the view comes and goes meanwhile.
    pub fn until(&'static self, until: Instant, settle: fn() -> bool) -> bool {
        let mut asks = self.lock();
        asks.asked += 1;
        let mine = asks.asked;
        if !asks.waiting {
            asks.waiting = std::thread::Builder::new().name("settle".into()).spawn(move || self.wait(settle)).is_ok();
        }
        while asks.written < mine && asks.waiting {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            asks = self.settled.wait_timeout(asks, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        asks.written >= mine
    }

    fn wait(&self, settle: fn() -> bool) {
        loop {
            // An ask that comes while `settle` returns may have queued after its last look: only the asks before it count.
            let asked = self.lock().asked;
            let written = settle();
            let mut asks = self.lock();
            if written {
                asks.written = asked;
            }
            asks.waiting = written && asks.asked > asked;
            self.settled.notify_all();
            if !asks.waiting {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};

    const SHORT: Duration = Duration::from_millis(60);

    #[test]
    fn a_card_that_hangs_holds_the_view_for_its_budget_only_and_is_still_written() {
        static SETTLE: BriefSettle = BriefSettle::new();
        static CARD_ANSWERS: AtomicBool = AtomicBool::new(false);
        static WAITS: AtomicUsize = AtomicUsize::new(0);
        fn settle() -> bool {
            WAITS.fetch_add(1, SeqCst);
            while !CARD_ANSWERS.load(SeqCst) {
                std::thread::sleep(Duration::from_millis(1));
            }
            true
        }
        // Home, back and Home again while the card hangs: each time the view is through within its budget.
        for _ in 0..3 {
            let began = Instant::now();
            assert!(!SETTLE.until(began + SHORT, settle));
            assert!(began.elapsed() < BUDGET, "{:?}", began.elapsed());
        }
        assert_eq!(WAITS.load(SeqCst), 1, "one thread waits, not one a time");
        CARD_ANSWERS.store(true, SeqCst);
        assert!(SETTLE.until(Instant::now() + 10 * BUDGET, settle), "the card answers: written");
        assert!(WAITS.load(SeqCst) >= 2, "what was queued after the first wait began is waited for too");
    }

    #[test]
    fn a_wait_that_gave_up_is_no_saved_card_and_the_next_asks_again() {
        static SETTLE: BriefSettle = BriefSettle::new();
        static CARD_IN: AtomicBool = AtomicBool::new(false);
        let settle = || CARD_IN.load(SeqCst);
        assert!(!SETTLE.until(Instant::now() + 10 * BUDGET, settle));
        CARD_IN.store(true, SeqCst);
        assert!(SETTLE.until(Instant::now() + 10 * BUDGET, settle));
    }
}
