//! Optional add-ons, signed by us and fetched only when the player asks for them.
//!
//! The app knows its add-ons at build time: id, name, file names and addresses. The network only says which version
//! there is, how big it is, its hashes and what it works with.
//!
//! * [`catalog`]: the signed list of the channel, and the rules both signed documents share.
//! * [`proof`]: the signed manifest that stays beside an installed add-on and vouches for every later start.
//! * [`channel`]: which list counts, so that neither an older list nor a damaged card brings a blocked version back.
//! * [`transport`]: HTTPS with every redirect checked first, downloads that go on where they stopped, files on the card.
//! * [`curl`]: the requests themselves.
//! * `loader` (Linux): the installed engine from the card into sealed memory, and the worker process's own check of it.
//! * `install` (Linux): installing, updating, starting and going back to the version before.
//! * `state` (Linux): the pointer to what is installed, and the folders it names.
//! * `remove` (Linux): taking files away, and only those that prove to be ours.

pub mod catalog;
pub mod channel;
pub mod curl;
#[cfg(target_os = "linux")]
pub mod install;
#[cfg(target_os = "linux")]
pub mod loader;
pub mod proof;
#[cfg(target_os = "linux")]
pub mod remove;
#[cfg(target_os = "linux")]
pub mod state;
pub mod transport;

#[cfg(test)]
pub(crate) mod testkit;
