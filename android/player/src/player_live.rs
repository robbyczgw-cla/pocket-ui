//! Process-wide liveness generation for the Android `:player` process.
//!
//! Each live `Player` claims a unique non-zero generation so a late drop of an earlier
//! session can never clear a newer session's active flag.

use std::sync::atomic::{AtomicU64, Ordering};

/// Active player generation (`0` = no player alive).
static PLAYER_ALIVE: AtomicU64 = AtomicU64::new(0);
/// Monotonic generation counter (starts at `1` so `0` always denotes inactive).
static NEXT_GEN: AtomicU64 = AtomicU64::new(1);
/// Teardowns still settling their writes and the launcher's note (`retire`): the player counts as alive meanwhile.
static RETIRING: AtomicU64 = AtomicU64::new(0);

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

/// Whether any player generation is currently active, or a teardown is still finishing (`retire`).
pub fn is_alive() -> bool {
    PLAYER_ALIVE.load(Ordering::Acquire) != 0 || RETIRING.load(Ordering::Acquire) != 0
}

/// Held while a teardown finishes: `is_alive` stays true until it drops.
pub struct Retiring(());

impl Retiring {
    /// Starts counting a teardown as alive; take it before the player (and its `LiveFlag`) is dropped.
    pub fn begin() -> Self {
        RETIRING.fetch_add(1, Ordering::AcqRel);
        Self(())
    }
}

impl Drop for Retiring {
    fn drop(&mut self) {
        RETIRING.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Ends a session: `put` brings what it holds to the card, then `session` is dropped (its core, save lock and `LiveFlag`), then
/// `after` runs (the card writer's settle, the launcher's copy-back note). In this order, as the drop may be the end of the
/// process: a core whose graphics are gone can't be taken down (`hw_render::stop_lost_player`). The player counts as alive until `after` returned, so whoever waits for
/// `is_alive` to turn false (the next start, the shelf's end message) only goes on once the saves are on the disk and
/// noted.
pub fn retire<T>(mut session: T, put: impl FnOnce(&mut T), after: impl FnOnce()) {
    let _busy = Retiring::begin();
    put(&mut session);
    drop(session);
    after();
}

/// Active generation (`0` when no player is live).
#[allow(dead_code)]
pub fn current_generation() -> u64 {
    PLAYER_ALIVE.load(Ordering::Acquire)
}
