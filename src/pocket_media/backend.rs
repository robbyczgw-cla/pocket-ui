//! What a platform brings for Pocket Media: the folders, the pictures and the player, behind one contract.
//!
//! Linux registers the add-on ([`Mode::Addon`]), Android its own system player ([`Mode::BuiltIn`]), each once per process. No
//! backend is a valid state too: then there is no Pocket Media. The app asks [`Backend::enter`] once per visit, on a thread;
//! [`Files`] and [`pictures::Source`] are only called on threads as well. `available`, `configure`, `player` and everything of
//! [`desk::Player`] return at once and wait for no file and no other process.
//!
//! A player answers with [`Signal`]s. It keeps its `state()` up to date before it tells. `load` only means that the title was
//! taken; [`Signal::Closed`] comes once per player, and only when nothing of it plays or writes any more.

use super::{desk, identity::Kind, library::{Listing, Root, Title}, pictures};
use std::{fs::File, io, os::fd::AsRawFd, os::unix::fs::{FileExt, MetadataExt}, path::PathBuf, sync::{Arc, OnceLock}};

/// An open file, or the part of one that is the film: what Android grants can lie inside a larger file. Whoever reads it stays
/// inside and reads by position, because copies of a handle share one place in the file.
#[derive(Debug)]
pub struct Span {
    pub file: File,
    pub offset: u64,
    pub len: u64,
    /// Unix time in seconds.
    pub mtime: i64,
}

impl Span {
    /// The whole file.
    pub fn whole(file: File) -> Result<Span, Fault> {
        let len = regular(&file)?.len();
        Span::part(file, 0, len)
    }

    /// `len` bytes from `offset` on, checked against the file as it is now: a regular file, open for reading, that has them all.
    pub fn part(file: File, offset: u64, len: u64) -> Result<Span, Fault> {
        let meta = regular(&file)?;
        // SAFETY: the descriptor is open; the call only asks for its flags.
        let flags = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) };
        if flags < 0 || flags & libc::O_ACCMODE == libc::O_WRONLY {
            return Err(Fault::Unreadable);
        }
        if meta.len().checked_sub(offset).is_none_or(|rest| len > rest) {
            return Err(Fault::BadRange);
        }
        Ok(Span { file, offset, len, mtime: meta.mtime() })
    }

    /// The same bytes for a second owner.
    pub fn try_clone(&self) -> io::Result<Span> {
        Ok(Span { file: self.file.try_clone()?, offset: self.offset, len: self.len, mtime: self.mtime })
    }

    /// Reads the span from its start, and nothing around it.
    pub fn reader(&self) -> Reader<'_> {
        Reader { span: self, at: 0 }
    }
}

fn regular(file: &File) -> Result<std::fs::Metadata, Fault> {
    file.metadata().ok().filter(|m| m.is_file()).ok_or(Fault::Unreadable)
}

/// [`Span::reader`].
pub struct Reader<'a> {
    span: &'a Span,
    at: u64,
}

impl io::Read for Reader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let room = (self.span.len - self.at).min(buf.len() as u64) as usize;
        let n = self.span.file.read_at(&mut buf[..room], self.span.offset + self.at)?;
        self.at += n as u64;
        Ok(n)
    }
}

/// Where the app keeps its data, and the list that says where the games are.
#[derive(Clone, Debug)]
pub struct Paths {
    pub data: PathBuf,
    pub es_systems: PathBuf,
}

/// Whether the player comes as an add-on, or is part of the system and only switched on. A built-in one goes on to the next
/// part of its [`Queue`] by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode { Addon, BuiltIn }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Enable(bool),
    /// Let the player choose the folder.
    Pick(Kind),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    Unavailable, NotInstalled, Blocked, Repair, NoPicker, Permission,
    Gone, BadRange, TimedOut, Busy, Unreadable, Playback, Display, Audio, Save,
    /// The file: AV1, H.265 where the add-on plays none, a picture too large for the device, DTS, more than the player takes,
    /// and damaged or of a kind nobody knows.
    VideoCodec, NoHevc, TooLarge, SoundCodec, Limit, Unknown,
}

/// What became of the media folders of one kind.
#[derive(Debug)]
pub enum Scan {
    Found(Vec<Listing>),
    /// Two spellings of the folder side by side, and nobody chose yet.
    Two(Vec<String>),
    NoCard,
    /// None was chosen yet: [`Action::Pick`], when the player says so.
    ChooseFolder,
}

/// The title a player is made for, with its parts and the one it starts with.
#[derive(Clone, Debug)]
pub struct Queue {
    pub kind: Kind,
    pub root: Root,
    pub title: Title,
    pub first: usize,
    /// The setting `MediaSettings::resume_after_sleep`, for a player that learns of sleep itself (Android).
    pub resume_after_sleep: bool,
}

/// What an answer is about: the player (`sid`), the title (`item`), the decoding it belongs to (`gen`) and the request (`n`,
/// rising within a player). Reports without a request of their own carry the number of the last one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tag {
    pub sid: u64,
    pub item: u64,
    pub gen: u64,
    pub n: u64,
}

#[derive(Clone, Debug)]
pub struct Chapter {
    pub i: u32,
    pub at_us: i64,
    pub title: String,
}

#[derive(Clone, Debug)]
pub enum Signal {
    /// The one answer to a `configure` that was taken: done, or called off (`Ok(false)`).
    Configured { request: u64, action: Action, result: Result<bool, Fault> },
    /// Ready to play. A built-in player that went on by itself brings a new `item` here.
    Ready(Tag),
    State { tag: Tag, state: desk::State, chapters: u32, current: Option<u32> },
    Chapters { tag: Tag, from: u32, list: Vec<Chapter>, next: Option<u32> },
    /// A jump arrived: picture, sound and text are there.
    Settled { tag: Tag, pos_us: i64 },
    Superseded(Tag),
    Stalled(Tag),
    NoJumps(Tag),
    NoTexts(Tag),
    AudioLost(Tag),
    /// The title played to its end. Never said of one that failed.
    Ended(Tag),
    Failed(Tag, Fault),
    /// The player is gone. `durable`: the last place is known to be on the card.
    Closed { sid: u64, durable: bool },
}

pub type Notify = Arc<dyn Fn(Signal) + Send + Sync + 'static>;

pub trait Files: Send + Sync {
    /// False once the system took back the right to read the folder of a kind. Quick, and looks into no folder.
    fn may_read(&self, _: Kind) -> bool {
        true
    }
    /// The media folders of a kind. `chosen`: the spelling picked where a card has two.
    fn list(&self, kind: Kind, chosen: Option<&str>, stop: &dyn Fn() -> bool)
        -> Result<Scan, Fault>;
    /// Opens a film, a song, or a file beside one. [`Fault::Gone`] only when it isn't there any more.
    fn open(&self, kind: Kind, root: &Root, rel: &str, stop: &dyn Fn() -> bool)
        -> Result<Span, Fault>;
}

pub trait Playback: Send + Sync {
    /// Makes a player for a start that is certain. The first file comes with [`desk::Player::load`] only.
    fn player(&self, sid: u64, queue: Queue, notify: Notify)
        -> Result<Box<dyn desk::Player>, Fault>;
}

pub struct Ports {
    pub files: Arc<dyn Files>,
    pub source: Arc<dyn pictures::Source>,
    pub playback: Arc<dyn Playback>,
}

impl std::fmt::Debug for Ports {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Ports")
    }
}

pub trait Backend: Send + Sync {
    fn mode(&self) -> Mode;
    /// Whether this device can have Pocket Media, switched on or not.
    fn available(&self) -> bool;
    /// Only takes the request. `Err` ends it; after `Ok` exactly one [`Signal::Configured`] follows.
    fn configure(&self, request: u64, action: Action, notify: Notify)
        -> Result<(), Fault>;
    /// Once per visit to the library, on a thread.
    fn enter(&self, paths: Paths, stop: &dyn Fn() -> bool)
        -> Result<Ports, Fault>;
}

static BACKEND: OnceLock<Arc<dyn Backend>> = OnceLock::new();

/// Once per process, before the app's window. The backend must not hold on to the app.
pub fn register(backend: Arc<dyn Backend>) -> Result<(), Arc<dyn Backend>> {
    BACKEND.set(backend)
}

pub fn current() -> Option<Arc<dyn Backend>> {
    BACKEND.get().cloned()
}

/// Which file a span is, from the bytes that were really opened.
pub fn identify(kind: Kind, root: &Root, rel: &str, span: &Span)
    -> io::Result<super::identity::Media>
{
    Ok(super::identity::Media {
        kind,
        root: root.id.clone(),
        rel: rel.to_owned(),
        size: span.len,
        mtime: span.mtime,
        mark: super::identity::mark(&span.file, span.offset, span.len)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;
    use std::io::Read;

    #[test]
    fn a_span_stays_inside_its_part_of_the_file() {
        let d = TestDir::new("media-span");
        std::fs::write(d.join("a"), b"beforeFILMafter").unwrap();
        let open = || File::open(d.join("a")).unwrap();
        let text = |s: &Span| {
            let mut out = String::new();
            s.reader().read_to_string(&mut out).unwrap();
            out
        };
        let span = Span::part(open(), 6, 4).unwrap();
        let copy = span.try_clone().unwrap();
        assert_eq!((text(&span), text(&copy), text(&span)), ("FILM".into(), "FILM".into(), "FILM".into()), "a copy moves nobody's place");
        assert_eq!(text(&Span::whole(open()).unwrap()), "beforeFILMafter");
        for (at, len) in [(12, 4), (16, 0), (u64::MAX, 1), (1, u64::MAX)] {
            assert_eq!(Span::part(open(), at, len).unwrap_err(), Fault::BadRange, "{at}+{len}");
        }
        assert_eq!(Span::part(open(), 15, 0).unwrap().len, 0);
        let written = std::fs::OpenOptions::new().write(true).open(d.join("a")).unwrap();
        assert_eq!(Span::whole(written).unwrap_err(), Fault::Unreadable);
        assert_eq!(Span::whole(File::open(&*d).unwrap()).unwrap_err(), Fault::Unreadable, "a folder");
    }
}
