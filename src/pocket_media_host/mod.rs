//! Plays a film or music on Linux: Pocket Media's side that has the screen and the sound.
//!
//! The engine reads and decodes the file in a process of its own (`session::MediaDecoder` is what is seen of it here). This side
//! writes the sound (`audio::media`), knows from it what time it is in the film (`clock`), picks the picture for that time, carries out
//! jumps and changes of track (`seek`) and says what is written over the picture (`overlay`). `session` puts it together.
//!
//! `host` is the process `pocket-core --media` around it: its orders come over `wire`, `engine` is the decoder and `screen` the window.
//! `player` is the app's end, and `quiet` its short way to silence.

pub mod clock;
pub mod engine;
pub mod host;
pub mod overlay;
pub mod player;
pub mod quiet;
pub mod screen;
pub mod seek;
pub mod session;
pub mod wire;
