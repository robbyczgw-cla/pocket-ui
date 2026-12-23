//! How exactly this device can wait. A kernel without high-resolution timers (`highres=off` on the Mini+'s boot line in
//! Allium's test data) rounds every sleep and poll timeout up to its 10 ms tick: a frame planned for 33 ms then comes at
//! 40, and the insert scene runs at 25 instead of 30 a second. So at start one short sleep is measured; when it took
//! more than a few milliseconds the frames are paced by sleeping one tick short of the deadline and yielding the rest
//! (only during the 1.6 s scene and the case turn; the shelf itself sleeps in poll until a button comes). Written to
//! the log at start with the timer's resolution and the boot line's `highres`.

use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Default)]
pub struct Pacer {
    /// The measured length of a 1 ms sleep, when it is far longer (a coarse tick); None: sleeps are exact enough.
    pub tick: Option<Duration>,
}

/// Decides whether the kernel's timer is coarse from `clock_getres`, `/proc/cmdline`, and a jiffy-aligned sleep probe.
/// Taking `.min()` of unaligned `sleep(1 ms)` calls falsely misses 10 ms tick kernels whenever a sleep starts near the
/// end of a jiffy; checking `res_ns`, `highres=off`, and aligned sleeps detects coarse timers reliably.
pub fn coarse_tick(res_ns: u64, highres_off: bool, aligned_sleep: Duration) -> Option<Duration> {
    let res = Duration::from_nanos(res_ns);
    if highres_off || res >= Duration::from_millis(4) || aligned_sleep > Duration::from_millis(4) {
        let tick = res.max(aligned_sleep).clamp(Duration::from_millis(4), Duration::from_millis(12));
        Some(tick)
    } else {
        None
    }
}

/// Measures the timer (one warmup sleep to align to a jiffy boundary, then 2 measured sleeps of 1 ms) and says what it found.
pub fn probe() -> (Pacer, String) {
    // SAFETY: clock_getres into a local timespec.
    let mut res: libc::timespec = unsafe { std::mem::zeroed() };
    unsafe { libc::clock_getres(libc::CLOCK_MONOTONIC, &mut res) };
    let res_ns = res.tv_sec as u64 * 1_000_000_000 + res.tv_nsec as u64;
    // Align to the next timer tick boundary first so the following measurements observe full ticks rather than remainders.
    std::thread::sleep(Duration::from_millis(1));
    let slept = (0..2)
        .map(|_| {
            let t = Instant::now();
            std::thread::sleep(Duration::from_millis(1));
            t.elapsed()
        })
        .max()
        .unwrap_or_default();
    let highres = std::fs::read_to_string("/proc/cmdline").ok().and_then(|c| c.split_whitespace().find(|w| w.starts_with("highres=")).map(str::to_string)).unwrap_or_else(|| "highres not on the boot line".into());
    let tick = coarse_tick(res_ns, highres == "highres=off", slept);
    let note = format!(
        "timer: resolution {res_ns} ns, sleep(1 ms) takes {:.2} ms, {highres}; frames paced {}",
        slept.as_secs_f64() * 1000.0,
        if tick.is_some() { "by sleeping a tick short and yielding the rest" } else { "by sleeping to the deadline" }
    );
    (Pacer { tick }, note)
}

impl Pacer {
    /// Waits until `deadline` (at once when it has passed).
    pub fn until(&self, deadline: Instant) {
        let now = Instant::now();
        if deadline <= now {
            return;
        }
        let left = deadline - now;
        match self.tick {
            None => std::thread::sleep(left),
            Some(t) => {
                if left > t {
                    std::thread::sleep(left - t);
                }
                while Instant::now() < deadline {
                    std::thread::yield_now();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_coarse_timer_still_meets_the_deadline() {
        for p in [Pacer { tick: None }, Pacer { tick: Some(Duration::from_millis(10)) }] {
            let t = Instant::now();
            p.until(t + Duration::from_millis(15));
            let took = t.elapsed();
            assert!(took >= Duration::from_millis(15) && took < Duration::from_millis(40), "{p:?}: {took:?}");
            // A deadline already past: no wait.
            let t = Instant::now();
            p.until(t - Duration::from_millis(1));
            assert!(t.elapsed() < Duration::from_millis(5));
        }
    }

    #[test]
    fn coarse_10ms_timer_is_detected_even_when_unaligned_sleep_is_short_and_paces_smoothly() {
        // Real highres=off 10 ms tick kernel where an unaligned sleep(1 ms) returned 1.67 ms: must still detect 10 ms tick.
        assert_eq!(coarse_tick(10_000_000, true, Duration::from_micros(1670)), Some(Duration::from_millis(10)));
        assert_eq!(coarse_tick(10_000_000, false, Duration::from_micros(2520)), Some(Duration::from_millis(10)));
        assert_eq!(coarse_tick(1, true, Duration::from_micros(1500)), Some(Duration::from_millis(4)));
        // High-resolution kernel: sleeps directly without yield spinning.
        assert_eq!(coarse_tick(1, false, Duration::from_millis(1)), None);

        // Pacing 6 consecutive 33 ms frames with a 10 ms coarse pacer keeps frame rate near 30 fps (never 10-20 fps).
        let p = Pacer { tick: Some(Duration::from_millis(10)) };
        let period = Duration::from_millis(33);
        let mut gaps = Vec::new();
        let mut last = Instant::now();
        for _ in 0..6 {
            p.until(last + period);
            let now = Instant::now();
            gaps.push(now - last);
            last = now;
        }
        gaps.sort();
        let p50_ms = gaps[gaps.len() / 2].as_secs_f64() * 1000.0;
        assert!((32.0..=40.0).contains(&p50_ms), "coarse pacer median gap {p50_ms:.2} ms out of smooth 30 fps band");
    }
}
