//! The jailed process that decodes films and music for Pocket Media.
//!
//! The engine (`pocketmedia.so`) reads files nobody has checked, so it never runs inside the app. One worker process
//! serves one file. It gets five open descriptors and no path, proves the engine to itself, loads it, gives up every
//! right it has and only then looks at the file:
//!
//! | fd | What | In the worker |
//! |---|---|---|
//! | 3 | channel to the app (`SOCK_SEQPACKET`, `ipc`) | read, write |
//! | 4 | the media file | read only |
//! | 5 | picture memory | mapped before the jail, then closed |
//! | 6 | the engine, a sealed memory file (`seal`) | loaded before the jail, then closed |
//! | 7 | the signed manifest, a sealed memory file | read before the engine is loaded, then closed |
//!
//! [`worker::MediaWorker`] is the app's side, [`worker::run_worker_entry`] the process's own `main`, `jail` what it does
//! before the first byte of the file is read, and [`selftest`] plays an add-on's test clip through the whole chain.

pub mod codec;
pub mod ffi;
pub mod ipc;
pub mod jail;
pub mod seal;
pub mod selftest;
pub mod worker;

pub use seal::{seal_file_to_memfd, seal_proof_memfd, verify_sealed_fd, SealedMemfd};
pub use selftest::run_selftest;
pub use worker::{run_worker_entry, MediaWorker, Role, Start};

/// What the signed manifest says about the engine. The code that checks the signature fills it in, so the worker needs
/// to know nothing about add-ons.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineProofRef {
    pub size: u64,
    /// 64 lower-case hex digits.
    pub sha256: String,
    pub abi: u32,
    pub target: String,
}
