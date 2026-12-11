//! Process-wide liveness generation for the Android `:player` process.
//!
//! Each live `Player` claims a unique non-zero generation so a late drop of an earlier
//! session can never clear a newer session's active flag.

use std::sync::atomic::{AtomicU64, Ordering};

/// Active player generation (`0` = no player alive).
static PLAYER_ALIVE: AtomicU64 = AtomicU64::new(0);
/// Monotonic generation counter (starts at `1` so `0` always denotes inactive).
static NEXT_GEN: AtomicU64 = AtomicU64::new(1);

/// Guard held by a live `Player`. Clears [`PLAYER_ALIVE`] on drop only if its own generation
/// is still the active one.
pub struct LiveFlag {
    gen: u64,
}

impl LiveFlag {
    /// Claims a new non-zero generation and publishes it as the active player.
    pub fn claim() -> Self {
        let mut gen = NEXT_GEN.fetch_add(1, Ordering::Relaxed);
        if gen == 0 {
            gen = NEXT_GEN.fetch_add(1, Ordering::Relaxed);
        }
        PLAYER_ALIVE.store(gen, Ordering::Release);
        Self { gen }
    }

    #[allow(dead_code)]
    pub fn generation(&self) -> u64 {
        self.gen
    }
}

impl Drop for LiveFlag {
    fn drop(&mut self) {
        let _ = PLAYER_ALIVE.compare_exchange(self.gen, 0, Ordering::AcqRel, Ordering::Acquire);
    }
}

/// Whether any player generation is currently active.
pub fn is_alive() -> bool {
    PLAYER_ALIVE.load(Ordering::Acquire) != 0
}

/// Active generation (`0` when no player is live).
#[allow(dead_code)]
pub fn current_generation() -> u64 {
    PLAYER_ALIVE.load(Ordering::Acquire)
}
