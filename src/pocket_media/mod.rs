//! Pocket Media: films and music, played by an engine that comes as an add-on (`addons`).

pub mod backend;
pub mod desk;
pub mod formats;
pub mod identity;
pub mod journal;
pub mod library;
pub mod local;
pub mod pictures;
pub mod playlist;
pub mod progress;
pub mod srt;

// What the app and the engine have agreed on at build time. The app never learns any of it from the network.

/// The C interface between the app and the engine (`PM_ABI` in the engine's header).
pub const ENGINE_ABI: u32 = 1;

/// The engine's file in the add-on.
pub const ENGINE_FILE: &str = "pocketmedia.so";

/// The kind of system the engine is built for.
pub const TARGET: &str = "linux-aarch64-glibc2.17";

/// What the process that loads the engine asks before `dlopen`. Android has no add-ons.
#[cfg(any(target_os = "linux", test))]
pub use crate::addons::proof::{engine_from_proof, EngineProof};
