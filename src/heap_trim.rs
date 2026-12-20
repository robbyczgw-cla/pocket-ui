//! Gives the heap's free memory back to the system now and then.
//!
//! pocket-ui builds and drops large pictures all day (the Cabinet's wood and cases, covers, the pages' frames). glibc's
//! malloc raises its mmap threshold as such buffers are freed, so later ones come from the heap, and the holes between
//! the live ones are never returned: in a 30-minute monkey run of the Cabinet look (`scripts/monkey.py`, 2026-10-29) the
//! heap held 78 MB of live data in a 110 MB arena and the process grew from 53 to 154 MB. `malloc_trim(0)` returns
//! the free pages inside the arena as well; a thread does it every `EVERY`, off the UI thread, which a trim blocks
//! only for as long as it holds malloc's lock (milliseconds).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;
use std::thread::Thread;
use std::time::Duration;

/// How often the heap is trimmed while frames are being painted.
pub const EVERY: Duration = Duration::from_secs(20);

static FRAMES: AtomicU64 = AtomicU64::new(0);
static IDLE_PARKED: AtomicBool = AtomicBool::new(false);
static WORKER: OnceLock<Thread> = OnceLock::new();

/// Record that a frame was painted since the last trim, waking the trim thread if it parked while idle.
pub fn note_frame() {
    FRAMES.fetch_add(1, Ordering::SeqCst);
    if IDLE_PARKED.load(Ordering::SeqCst) && IDLE_PARKED.swap(false, Ordering::AcqRel) {
        if let Some(worker) = WORKER.get() {
            worker.unpark();
        }
    }
}

/// Returns free heap pages to the system; whether any were.
pub fn trim_now() -> bool {
    // SAFETY: malloc_trim has no preconditions; it only releases free memory.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        libc::malloc_trim(0) != 0
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    false
}

fn run_loop(every: Duration, frames: &AtomicU64, parked: &AtomicBool, stop: &AtomicBool, mut on_trim: impl FnMut()) {
    // Start at 0 so frames painted before the worker starts still receive their trim.
    let mut last = 0u64;
    while !stop.load(Ordering::Acquire) {
        let now = frames.load(Ordering::SeqCst);
        if now == last {
            parked.store(true, Ordering::SeqCst);
            if frames.load(Ordering::SeqCst) == last && !stop.load(Ordering::SeqCst) {
                std::thread::park();
            }
            parked.store(false, Ordering::Relaxed);
            continue;
        }
        std::thread::sleep(every);
        if stop.load(Ordering::Acquire) {
            break;
        }
        let after = frames.load(Ordering::SeqCst);
        if after != last {
            last = after;
            on_trim();
        }
    }
}

/// Tunes glibc's allocator for 1 GB handhelds: keeps multi-thread arena count bounded and routes
/// >= 64 KiB allocations through `mmap` so freed image buffers return to the kernel immediately.
pub fn tune_small_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    if crate::device::small_memory() {
        // SAFETY: `mallopt` only configures glibc allocator thresholds and is safe at any point.
        unsafe {
            libc::mallopt(libc::M_MMAP_THRESHOLD, 64 * 1024);
            libc::mallopt(libc::M_ARENA_MAX, 2);
        }
    }
}

/// A thread that trims every `EVERY` while frames are being painted, and parks with zero wakeups while idle.
pub fn spawn() {
    tune_small_memory();
    static NEVER_STOP: AtomicBool = AtomicBool::new(false);
    let _ = std::thread::Builder::new().name("heap-trim".into()).spawn(|| {
        let _ = WORKER.set(std::thread::current());
        run_loop(EVERY, &FRAMES, &IDLE_PARKED, &NEVER_STOP, || {
            trim_now();
        });
    });
}

#[cfg(test)]
mod idle_tests {
    use super::*;
    use std::sync::{Arc, atomic::AtomicUsize};

    #[test]
    fn skips_trim_and_parks_when_idle_then_trims_once_after_frame_activity() {
        let frames = Arc::new(AtomicU64::new(0));
        let parked = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let trims = Arc::new(AtomicUsize::new(0));

        let (f2, p2, s2, t2) = (frames.clone(), parked.clone(), stop.clone(), trims.clone());
        let handle = std::thread::spawn(move || {
            run_loop(Duration::from_millis(25), &f2, &p2, &s2, || {
                t2.fetch_add(1, Ordering::SeqCst);
            });
        });

        // Starts idle: must park without calling trim.
        let wait_parked = |want: bool| {
            for _ in 0..100 {
                if parked.load(Ordering::SeqCst) == want {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            false
        };
        assert!(wait_parked(true), "worker should park when no frames were painted");
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(trims.load(Ordering::SeqCst), 0, "no trim while idle");

        // Paint a frame and unpark: should trim once, then park again with no second trim.
        frames.fetch_add(1, Ordering::SeqCst);
        if parked.swap(false, Ordering::AcqRel) {
            handle.thread().unpark();
        }
        let wait_trims = |want: usize| {
            for _ in 0..100 {
                if trims.load(Ordering::SeqCst) == want {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            false
        };
        assert!(wait_trims(1), "exactly one trim for one burst of frames");
        assert!(wait_parked(true), "worker should park again once idle after trimming");
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(trims.load(Ordering::SeqCst), 1, "still no extra trim while parked");

        stop.store(true, Ordering::SeqCst);
        handle.thread().unpark();
        handle.join().unwrap();
    }

    #[test]
    fn trims_a_first_frame_painted_before_the_worker_starts() {
        let frames = Arc::new(AtomicU64::new(1));
        let parked = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let trims = Arc::new(AtomicUsize::new(0));

        let (f2, p2, s2, t2) = (frames.clone(), parked.clone(), stop.clone(), trims.clone());
        let handle = std::thread::spawn(move || {
            run_loop(Duration::from_millis(15), &f2, &p2, &s2, || {
                t2.fetch_add(1, Ordering::SeqCst);
            });
        });

        for _ in 0..100 {
            if trims.load(Ordering::SeqCst) == 1 && parked.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(trims.load(Ordering::SeqCst), 1, "first frame painted before worker startup must still be trimmed");
        assert!(parked.load(Ordering::SeqCst), "worker parks once that initial trim completes");

        stop.store(true, Ordering::SeqCst);
        handle.thread().unpark();
        handle.join().unwrap();
    }
}

#[cfg(all(test, target_os = "linux", target_env = "gnu"))]
mod tests {
    use super::*;

    fn rss_kb() -> usize {
        let s = std::fs::read_to_string("/proc/self/status").unwrap();
        s.lines().find_map(|l| l.strip_prefix("VmRSS:")?.trim().trim_end_matches("kB").trim().parse().ok()).unwrap()
    }

    /// A big run of blocks freed below a few that stay (the top of the heap is not free, so the break cannot move down):
    /// only a trim hands the pages back.
    #[test]
    fn free_pages_below_live_blocks_go_back_after_a_trim() {
        let mut blocks: Vec<Vec<u8>> = (0..60_000).map(|i| vec![i as u8; 4096]).collect();
        let full = rss_kb();
        blocks.drain(..50_000);
        let before = rss_kb();
        trim_now();
        let after = rss_kb();
        assert!(after + 100_000 < before.max(full), "full {full} kB, freed {before} kB, trimmed {after} kB");
        drop(blocks);
    }
}
