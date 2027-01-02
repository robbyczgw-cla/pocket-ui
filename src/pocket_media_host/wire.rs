//! What the app and the film's process say to each other: one JSON message per packet of a `SOCK_SEQPACKET` pair, at most
//! [`MAX_MESSAGE`] long, with open files beside it where a message brings some.
//!
//! The app numbers its orders (`n`), and an answer carries the number it is for. A message that doesn't read, is of another version
//! or session or has another number of files than it says ends the connection: both ends are ours, so then something is broken.

use super::session::Chapter;
use crate::pocket_media::identity::Media;
use serde::{Deserialize, Serialize};
use std::io;
use std::mem::{size_of, zeroed};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};

pub const VERSION: u32 = 1;
pub const MAX_MESSAGE: usize = 16 << 10;
/// The most files one message brings: a film and its subtitles, or an engine and its proof.
const MAX_FILES: usize = 2;

#[derive(Debug, Serialize, Deserialize)]
pub struct ToHost {
    pub v: u32,
    pub sid: u64,
    pub n: u64,
    #[serde(flatten)]
    pub order: Order,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Order {
    /// The first one. With the sealed engine and its sealed proof. `large`: the app's text size at this moment, docked or not.
    Start { data: String, manifest: String, window: bool, large: bool },
    /// With the film, and after it the subtitles if `srt`. `after`: the last silence known when it was wished for. `silence`: the last
    /// one there was when this was sent, for a process that began after it.
    Load { item: u64, media: Media, at_us: i64, audio: String, sub: String, look: String, srt: bool, after: u64, silence: u64 },
    Play { after: u64 },
    Pause,
    SeekTo { us: i64 },
    SeekBy { us: i64 },
    Audio { id: i64 },
    Subtitles { id: Option<i64> },
    SubtitlesLater { ms: i32 },
    Look { look: String },
    /// The screen is off, or on again: music needs no pictures and few looks.
    Dark { on: bool },
    /// Silent at once and paused, and the place on the card (`quiet`).
    Hush { tok: u64 },
    Chapters { item: u64, from: u32 },
    /// What the desk shows over the film; None: nothing.
    Desk { desk: Option<Shown> },
    /// Save the place and end.
    Quit,
}

/// The bar over the film. Its time is the host's own.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shown {
    pub volume: Option<u8>,
    pub note: String,
    /// Where a held key or a finger has the bar. None: where the film is.
    pub at_us: Option<i64>,
}

impl Order {
    fn files(&self) -> usize {
        match self {
            Order::Start { .. } => 2,
            Order::Load { srt, .. } => 1 + usize::from(*srt),
            _ => 0,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ToApp {
    pub v: u32,
    pub sid: u64,
    pub item: u64,
    pub gen: u64,
    pub n: u64,
    #[serde(flatten)]
    pub word: Word,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase { Opening, Buffering, Playing, Paused, Ended, Failed }

/// Why a title doesn't play.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// The file is damaged, or of a kind nobody knows.
    File,
    /// Its picture is AV1.
    VideoCodec,
    /// Its picture is H.265 and the engine plays none.
    NoHevc,
    /// Its picture is larger than the engine takes, or an H.265 one larger than this device keeps up with.
    TooLarge,
    /// Its sound is DTS.
    SoundCodec,
    /// It is larger or finer than the engine takes.
    Limit,
    /// The engine's process died or answered nonsense.
    Engine,
    TimedOut,
    Screen,
    /// This version of the engine may not start any more.
    Blocked,
    /// Whether it may can't be told: the add-on needs a repair.
    Repair,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Said {
    pub phase: Phase,
    pub pos_us: i64,
    /// On the system's monotonic clock, which both processes share.
    pub at_mono_ns: u64,
    pub dur_us: Option<i64>,
    pub audio: u32,
    pub audio_now: Option<u32>,
    /// The last one is the file beside the film, if `srt`.
    pub subs: u32,
    pub sub_now: Option<u32>,
    pub srt: bool,
    pub chapters: u32,
    pub chapter: Option<u32>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "snake_case")]
pub enum Word {
    /// The process of an engine began, and when that was, as the kernel counts it: the app sees it gone before it calls the film closed.
    Worker { pid: i32, began: u64 },
    State(Said),
    Ready,
    Chapters { from: u32, list: Vec<Chapter>, next: Option<u32> },
    Settled { pos_us: i64 },
    Superseded,
    Stalled,
    NoJumps,
    NoTexts,
    AudioLost,
    /// Nothing is heard any more, and then: its place has been written, `durable` for certain.
    Quiet { tok: u64 },
    /// The driver gets nothing more, and what it still plays is over in `us`. Then comes `Quiet`.
    Fades { us: u64 },
    Stored { tok: u64, durable: bool },
    /// After `Quiet`: no sound output is open any more.
    Closed { tok: u64 },
    /// The sound hangs in the driver, and only a new process can play again.
    NeedsNewHost { pos_us: i64 },
    Ended,
    Failed { why: Why },
    /// The last word. `durable`: every place is on the card for certain.
    Bye { durable: bool },
}

pub struct Packets(OwnedFd);

impl AsFd for Packets {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

impl From<OwnedFd> for Packets {
    fn from(fd: OwnedFd) -> Packets {
        Packets(fd)
    }
}

/// What came in.
pub enum Packet {
    Message(Vec<u8>, Vec<OwnedFd>),
    /// Nobody is at the other end.
    End,
}

impl Packets {
    pub fn pair() -> io::Result<(Packets, OwnedFd)> {
        let mut fds = [0; 2];
        // SAFETY: the call fills both; each new descriptor gets one owner.
        unsafe {
            if libc::socketpair(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0, fds.as_mut_ptr()) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok((Packets(OwnedFd::from_raw_fd(fds[0])), OwnedFd::from_raw_fd(fds[1])))
        }
    }

    pub fn try_clone(&self) -> io::Result<Packets> {
        Ok(Packets(self.0.try_clone()?))
    }

    /// Ends both directions, for every copy of this socket: whoever waits in `recv` gets [`Packet::End`].
    pub fn shut(&self) {
        // SAFETY: the descriptor is open.
        unsafe { libc::shutdown(self.0.as_raw_fd(), libc::SHUT_RDWR) };
    }

    /// Never waits: `WouldBlock` when the other end doesn't read and the socket is full. A process that hangs must not
    /// take the thread that would end it along.
    pub fn send(&self, message: &impl Serialize, files: &[BorrowedFd]) -> io::Result<()> {
        let bytes = &serde_json::to_vec(message)?;
        if bytes.len() > MAX_MESSAGE || files.len() > MAX_FILES {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let raw: Vec<libc::c_int> = files.iter().map(|f| f.as_raw_fd()).collect();
        let mut room = [0u64; 8];
        loop {
            // SAFETY: every pointer outlives the call; `room` is aligned and larger than CMSG_SPACE of two descriptors.
            let sent = unsafe {
                let mut part = libc::iovec { iov_base: bytes.as_ptr().cast_mut().cast(), iov_len: bytes.len() };
                let mut head: libc::msghdr = zeroed();
                (head.msg_iov, head.msg_iovlen) = (&mut part, 1);
                if !raw.is_empty() {
                    let len = size_of::<libc::c_int>() * raw.len();
                    head.msg_control = room.as_mut_ptr().cast();
                    head.msg_controllen = libc::CMSG_SPACE(len as u32) as _;
                    let c = libc::CMSG_FIRSTHDR(&head);
                    ((*c).cmsg_level, (*c).cmsg_type, (*c).cmsg_len) = (libc::SOL_SOCKET, libc::SCM_RIGHTS, libc::CMSG_LEN(len as u32) as _);
                    std::ptr::copy_nonoverlapping(raw.as_ptr().cast::<u8>(), libc::CMSG_DATA(c), len);
                }
                libc::sendmsg(self.0.as_raw_fd(), &head, libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL)
            };
            match sent {
                n if n == bytes.len() as isize => return Ok(()),
                n if n >= 0 => return Err(io::ErrorKind::WriteZero.into()),
                _ if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted => {}
                _ => return Err(io::Error::last_os_error()),
            }
        }
    }

    /// Waits for the next message. Files that come with a message that is too long are closed with it.
    pub fn recv(&self) -> io::Result<Packet> {
        let mut bytes = vec![0u8; MAX_MESSAGE + 1];
        let mut room = [0u64; 16];
        // SAFETY: every pointer outlives the call, and each descriptor received gets one owner.
        unsafe {
            let mut part = libc::iovec { iov_base: bytes.as_mut_ptr().cast(), iov_len: bytes.len() };
            let mut head: libc::msghdr = zeroed();
            let got = loop {
                (head.msg_iov, head.msg_iovlen) = (&mut part, 1);
                (head.msg_control, head.msg_controllen) = (room.as_mut_ptr().cast(), size_of::<[u64; 16]>() as _);
                let n = libc::recvmsg(self.0.as_raw_fd(), &mut head, libc::MSG_CMSG_CLOEXEC);
                if n >= 0 {
                    break n as usize;
                }
                match io::Error::last_os_error() {
                    e if e.kind() == io::ErrorKind::Interrupted => {}
                    e if e.kind() == io::ErrorKind::ConnectionReset => return Ok(Packet::End),
                    e => return Err(e),
                }
            };
            let mut files = Vec::new();
            let mut c = libc::CMSG_FIRSTHDR(&head);
            while !c.is_null() {
                if (*c).cmsg_level == libc::SOL_SOCKET && (*c).cmsg_type == libc::SCM_RIGHTS {
                    let count = ((*c).cmsg_len as usize - libc::CMSG_LEN(0) as usize) / size_of::<libc::c_int>();
                    for i in 0..count {
                        let fd = std::ptr::read_unaligned(libc::CMSG_DATA(c).cast::<libc::c_int>().add(i));
                        files.push(OwnedFd::from_raw_fd(fd));
                    }
                }
                c = libc::CMSG_NXTHDR(&head, c);
            }
            if head.msg_flags & (libc::MSG_TRUNC | libc::MSG_CTRUNC) != 0 || got > MAX_MESSAGE {
                return Err(io::ErrorKind::InvalidData.into());
            }
            if got == 0 {
                return Ok(Packet::End);
            }
            bytes.truncate(got);
            Ok(Packet::Message(bytes, files))
        }
    }
}

/// An order as it came in. None: it breaks a rule.
pub fn read_order(bytes: &[u8], files: &[OwnedFd], sid: Option<u64>) -> Option<ToHost> {
    let m: ToHost = serde_json::from_slice(bytes).ok()?;
    (m.v == VERSION && sid.is_none_or(|sid| sid == m.sid) && m.order.files() == files.len()).then_some(m)
}

pub fn read_word(bytes: &[u8], files: &[OwnedFd], sid: u64) -> Option<ToApp> {
    let m: ToApp = serde_json::from_slice(bytes).ok()?;
    (m.v == VERSION && m.sid == sid && files.is_empty()).then_some(m)
}

/// When process `pid` began, in the kernel's ticks since the start. None: it is gone, or only waits to be collected.
pub fn began(pid: i32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The name may hold spaces and brackets.
    let mut rest = stat[stat.rfind(')')? + 1..].split_ascii_whitespace();
    let state = rest.next()?;
    let began = rest.nth(18)?.parse().ok()?;
    (!matches!(state, "Z" | "X")).then_some(began)
}

/// The socket a program was started with as its standard input.
pub fn inherited() -> io::Result<Packets> {
    // SAFETY: descriptor 0 is open in a program that was started this way; the copy gets one owner.
    let own = unsafe {
        let fd = libc::fcntl(0, libc::F_DUPFD_CLOEXEC, 3);
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        OwnedFd::from_raw_fd(fd)
    };
    // Nothing else reads it.
    let null = std::fs::File::open("/dev/null")?;
    // SAFETY: both are open; 0 is replaced.
    if unsafe { libc::dup2(null.as_raw_fd(), 0) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut kind: libc::c_int = 0;
    let mut len = size_of::<libc::c_int>() as libc::socklen_t;
    // SAFETY: the option is an int.
    let asked = unsafe { libc::getsockopt(own.as_raw_fd(), libc::SOL_SOCKET, libc::SO_TYPE, (&mut kind as *mut libc::c_int).cast(), &mut len) };
    if asked < 0 || kind != libc::SOCK_SEQPACKET {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(Packets(own))
}

/// A socket cut off as soon as this is dropped.
pub struct Cut(pub Packets);

impl Drop for Cut {
    fn drop(&mut self) {
        self.0.shut();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pocket_media::identity::Kind;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;

    fn order(order: Order) -> ToHost {
        ToHost { v: VERSION, sid: 7, n: 1, order }
    }

    fn message(p: &Packets) -> (Vec<u8>, Vec<OwnedFd>) {
        match p.recv().unwrap() {
            Packet::Message(bytes, files) => (bytes, files),
            Packet::End => panic!("closed"),
        }
    }

    fn media() -> Media {
        Media { kind: Kind::Video, root: "vfat-1".into(), rel: "Größe/日本.mkv".into(), size: 1 << 40, mtime: -5, mark: "ab".into() }
    }

    #[test]
    fn a_film_arrives_with_its_files_and_nothing_else_may_bring_any() {
        let (app, host) = Packets::pair().unwrap();
        let host = Packets::from(host);
        let (mut say, hear) = UnixStream::pair().unwrap();
        let load = |srt| order(Order::Load { item: 3, media: media(), at_us: i64::MAX, audio: "ja".into(), sub: String::new(), look: "crt".into(), srt, after: 9, silence: 11 });
        app.send(&load(true), &[hear.as_fd(), hear.as_fd()]).unwrap();
        app.send(&load(true), &[hear.as_fd()]).unwrap();
        app.send(&order(Order::Pause), &[hear.as_fd()]).unwrap();
        app.send(&order(Order::Subtitles { id: None }), &[]).unwrap();
        drop(hear);

        let (bytes, files) = message(&host);
        let read = read_order(&bytes, &files, Some(7)).unwrap();
        assert_eq!((read.n, read.order), (1, load(true).order));
        assert!(read_order(&bytes, &files, Some(8)).is_none(), "another session");
        say.write_all(b"!").unwrap();
        let mut one = [0];
        UnixStream::from(files.into_iter().next_back().unwrap()).read_exact(&mut one).unwrap();
        assert_eq!(&one, b"!", "it is the same open file");
        for what in ["a file is missing", "one too many"] {
            let (bytes, files) = message(&host);
            assert!(read_order(&bytes, &files, Some(7)).is_none(), "{what}");
        }
        let (bytes, files) = message(&host);
        assert_eq!(read_order(&bytes, &files, Some(7)).unwrap().order, Order::Subtitles { id: None });
        // Every copy is closed again.
        assert_eq!(say.write(b"?").unwrap_err().kind(), io::ErrorKind::BrokenPipe);
    }

    #[test]
    fn a_message_is_never_too_long_and_the_end_is_seen() {
        let (app, host) = Packets::pair().unwrap();
        let host = Packets::from(host);
        let long = Word::Chapters { from: 0, list: vec![Chapter { i: 0, at_us: 0, title: "x".repeat(MAX_MESSAGE) }], next: None };
        assert!(host.send(&ToApp { v: VERSION, sid: 7, item: 1, gen: 1, n: 0, word: long }, &[]).is_err());
        assert!(read_word(br#"{"v":1,"sid":7,"item":1,"gen":2,"n":3,"is":"bye","durable":true}"#, &[], 7).is_some());
        assert!(read_word(br#"{"v":2,"sid":7,"item":1,"gen":2,"n":3,"is":"bye","durable":true}"#, &[], 7).is_none(), "another version");
        drop(Cut(host));
        assert!(matches!(app.recv().unwrap(), Packet::End));
    }

    #[test]
    fn a_process_that_ended_is_seen_as_gone_before_it_is_collected() {
        let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let pid = child.id() as i32;
        let first = began(pid).unwrap();
        assert_eq!(began(pid), Some(first));
        child.kill().unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while began(pid).is_some() && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(began(pid), None);
        child.wait().unwrap();
    }
}
