//! What the app and the worker say to each other, and the picture memory they share.
//!
//! One question, one answer. Questions have a fixed length; an answer carries the question's number, the engine's code
//! and its data. Sound and text travel in the answer, pictures in the shared memory. The app takes nothing the worker
//! says for granted: every number is checked here before anything uses it.

use super::ffi::{self, PmFrame, PmInfo, PmPcm};
use super::seal::{add_seals, memfd};
use std::fs::File;
use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::time::{Duration, Instant};

/// Room for the largest picture the engine gives out.
pub const SLOT_BYTES: usize = (ffi::MAX_W * ffi::MAX_H * 4) as usize;
/// Sound per answer, in stereo frames.
pub const MAX_PCM_FRAMES: u32 = 1024;

pub const REQUEST_BYTES: usize = 32;
const REPLY_HEAD: usize = 16;
const PCM_HEAD: usize = 16;
const MAX_PAYLOAD: usize = PCM_HEAD + MAX_PCM_FRAMES as usize * 4;
const MAX_REPLY: usize = REPLY_HEAD + MAX_PAYLOAD;
/// Thirty years. Anything beyond is not a time in a film, and adding to it could overflow.
const MAX_TIME_US: i64 = 1_000_000_000_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Op {
    /// Not a question: the worker's first message, once the jail is closed (or failed to close).
    Ready = 0,
    Open,
    Info,
    Chapter,
    Pump,
    Video,
    Audio,
    Text,
    Seek,
    Select,
    Load,
    Still,
    Close,
}

const OPS: [Op; 13] = [
    Op::Ready, Op::Open, Op::Info, Op::Chapter, Op::Pump, Op::Video, Op::Audio, Op::Text, Op::Seek, Op::Select, Op::Load,
    Op::Still, Op::Close,
];

/// `a` and `b` are the call's times or track numbers, `c` and `d` its picture slot, width or count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    pub op: Op,
    pub seq: u32,
    pub a: i64,
    pub b: i64,
    pub c: u32,
    pub d: u32,
}

impl Request {
    pub fn to_bytes(self) -> [u8; REQUEST_BYTES] {
        let mut out = [0u8; REQUEST_BYTES];
        out[0..4].copy_from_slice(&(self.op as u32).to_le_bytes());
        out[4..8].copy_from_slice(&self.seq.to_le_bytes());
        out[8..16].copy_from_slice(&self.a.to_le_bytes());
        out[16..24].copy_from_slice(&self.b.to_le_bytes());
        out[24..28].copy_from_slice(&self.c.to_le_bytes());
        out[28..32].copy_from_slice(&self.d.to_le_bytes());
        out
    }

    pub fn from_bytes(raw: &[u8]) -> Option<Request> {
        if raw.len() != REQUEST_BYTES {
            return None;
        }
        let mut r = Reader(raw);
        let op = OPS.get(r.u32()? as usize).copied()?;
        Some(Request { op, seq: r.u32()?, a: r.i64()?, b: r.i64()?, c: r.u32()?, d: r.u32()? })
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn i64(&mut self) -> Option<i64> {
        Some(i64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    fn end(&self) -> Option<()> {
        self.0.is_empty().then_some(())
    }
}

/// One answer as the worker puts it together. The buffer is kept, so no sound packet allocates.
pub struct Reply(Vec<u8>);

impl Default for Reply {
    fn default() -> Reply {
        Reply(Vec::with_capacity(MAX_REPLY))
    }
}

impl Reply {
    pub fn start(&mut self, op: Op, seq: u32, rc: i32) {
        self.0.clear();
        self.0.extend(seq.to_le_bytes());
        self.0.extend((op as u32).to_le_bytes());
        self.0.extend(rc.to_le_bytes());
        self.0.extend(0u32.to_le_bytes());
    }

    pub fn frame(&mut self, f: &PmFrame) {
        self.i64s(&[f.pts_us, f.dur_us]);
        self.u32s(&[f.w, f.h, f.pitch, f.sar_num, f.sar_den, f.flags]);
    }

    pub fn pcm(&mut self, p: &PmPcm, samples: &[i16]) {
        self.i64s(&[p.pts_us]);
        self.u32s(&[p.frames, p.flags]);
        for s in samples {
            self.0.extend(s.to_le_bytes());
        }
    }

    pub fn text(&mut self, from_us: i64, to_us: i64, text: &[u8]) {
        self.i64s(&[from_us, to_us]);
        self.0.extend(text);
    }

    pub fn info(&mut self, i: &PmInfo) {
        self.i64s(&[i.dur_us]);
        self.u32s(&[i.n_audio, i.n_text, i.n_chapters, i.w, i.h, i.fps_num, i.fps_den, i.rate, i.channels, i.cover_w, i.cover_h]);
        for s in [&i.format[..], &i.vcodec, &i.acodec, &i.ccodec, &i.title, &i.artist] {
            self.0.extend(s);
        }
    }

    pub fn u32s(&mut self, v: &[u32]) {
        for n in v {
            self.0.extend(n.to_le_bytes());
        }
    }

    fn i64s(&mut self, v: &[i64]) {
        for n in v {
            self.0.extend(n.to_le_bytes());
        }
    }

    /// The finished message.
    pub fn bytes(&mut self) -> &[u8] {
        let len = (self.0.len() - REPLY_HEAD) as u32;
        self.0[12..16].copy_from_slice(&len.to_le_bytes());
        &self.0
    }
}

/// The engine's code and the data of the answer to question `seq`. `None`: not an answer to that question, or not as long
/// as it says.
pub fn read_reply(raw: &[u8], op: Op, seq: u32) -> Option<(i32, &[u8])> {
    let mut r = Reader(raw);
    if r.u32()? != seq || r.u32()? != op as u32 {
        return None;
    }
    let (rc, len) = (r.u32()? as i32, r.u32()? as usize);
    let payload = r.take(len)?;
    r.end()?;
    Some((rc, payload))
}

/// A picture in the shared memory: XRGB8888, `pitch` bytes per line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub slot: u32,
    /// -1: the file doesn't say.
    pub pts_us: i64,
    pub dur_us: i64,
    pub w: u32,
    pub h: u32,
    pub pitch: u32,
    /// How wide a pixel is compared to its height.
    pub sar: (u32, u32),
    pub key: bool,
}

/// Stereo sound in the rate the file was opened with.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pcm {
    pub pts_us: i64,
    pub samples: Vec<i16>,
}

/// A subtitle, or a chapter's title (then it has no end of its own).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cue {
    pub from_us: i64,
    pub to_us: i64,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Info {
    pub dur_us: Option<i64>,
    pub audio_tracks: u32,
    pub text_tracks: u32,
    pub chapters: u32,
    pub picture: Option<(u32, u32)>,
    pub fps: Option<(u32, u32)>,
    /// Rate and channels of the file, not of what `audio` gives out.
    pub sound: Option<(u32, u32)>,
    pub cover: Option<(u32, u32)>,
    pub format: String,
    pub video_codec: String,
    pub audio_codec: String,
    pub cover_codec: String,
    pub title: String,
    pub artist: String,
}

fn time(t: i64) -> Option<i64> {
    (-MAX_TIME_US..=MAX_TIME_US).contains(&t).then_some(t)
}

/// Upright or on its side: no side longer than the engine's widest, and no more pixels than its largest picture.
fn picture_size(w: u32, h: u32) -> Option<(u32, u32)> {
    let side = 1..=ffi::MAX_W;
    (side.contains(&w) && side.contains(&h) && w * h <= ffi::MAX_W * ffi::MAX_H).then_some((w, h))
}

/// The text up to its closing zero. Broken UTF-8 becomes a replacement mark, control characters go.
fn clean(raw: &[u8]) -> String {
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    String::from_utf8_lossy(&raw[..end]).chars().filter(|&c| c == '\n' || !c.is_control()).collect()
}

pub fn read_frame(payload: &[u8], slot: u32) -> Option<Frame> {
    let mut r = Reader(payload);
    let (pts_us, dur_us) = (time(r.i64()?)?, time(r.i64()?)?.max(0));
    let (w, h) = picture_size(r.u32()?, r.u32()?)?;
    let (pitch, sar, flags) = (r.u32()?, (r.u32()?, r.u32()?), r.u32()?);
    r.end()?;
    let fits = pitch % 4 == 0 && pitch >= w * 4 && u64::from(pitch) * u64::from(h) <= SLOT_BYTES as u64;
    (fits && sar.0 > 0 && sar.1 > 0).then_some(Frame { slot, pts_us, dur_us, w, h, pitch, sar, key: flags & 1 != 0 })
}

/// Fills `out`, so that its memory is used again.
pub fn read_pcm(payload: &[u8], asked: u32, out: &mut Pcm) -> Option<()> {
    let mut r = Reader(payload);
    let (pts_us, frames, _flags) = (time(r.i64()?)?, r.u32()?, r.u32()?);
    if frames > asked {
        return None;
    }
    let samples = r.take(frames as usize * 4)?;
    r.end()?;
    out.pts_us = pts_us;
    out.samples.clear();
    out.samples.extend(samples.chunks_exact(2).map(|s| i16::from_le_bytes([s[0], s[1]])));
    Some(())
}

pub fn read_cue(payload: &[u8]) -> Option<Cue> {
    let mut r = Reader(payload);
    let (from_us, to_us) = (time(r.i64()?)?, time(r.i64()?)?);
    (r.0.len() < ffi::MAX_TEXT).then(|| Cue { from_us, to_us: to_us.max(from_us), text: clean(r.0) })
}

pub fn read_info(payload: &[u8]) -> Option<Info> {
    let mut r = Reader(payload);
    let dur_us = time(r.i64()?)?;
    let mut n = [0u32; 11];
    for v in &mut n {
        *v = r.u32()?;
    }
    let mut text = |len| r.take(len).map(clean);
    let info = Info {
        dur_us: (dur_us >= 0).then_some(dur_us),
        audio_tracks: n[0],
        text_tracks: n[1],
        chapters: n[2],
        picture: if n[3] == 0 { None } else { Some(picture_size(n[3], n[4])?) },
        fps: (n[5] > 0 && n[6] > 0).then_some((n[5], n[6])),
        sound: (n[7] > 0).then_some((n[7], n[8])),
        // The engine opens a file whose cover is too large and only refuses the cover.
        cover: picture_size(n[9], n[10]),
        format: text(40)?,
        video_codec: text(16)?,
        audio_codec: text(16)?,
        cover_codec: text(16)?,
        title: text(256)?,
        artist: text(256)?,
    };
    r.end()?;
    let counts_ok = n[0] <= ffi::MAX_STREAMS && n[1] <= ffi::MAX_STREAMS && n[2] <= ffi::MAX_CHAPTERS;
    (counts_ok && n[7] <= ffi::MAX_RATE && n[8] <= ffi::MAX_CHANNELS).then_some(info)
}

/// Why no answer came.
#[derive(Debug)]
pub enum ChannelError {
    Timeout,
    /// The other side is gone.
    Closed,
    /// Longer than any answer can be.
    TooLong,
    Io(io::Error),
}

/// The app's end of the channel.
pub struct Channel {
    fd: OwnedFd,
    /// The last answer.
    raw: Vec<u8>,
}

impl Channel {
    /// The app's end and the worker's.
    pub fn pair() -> io::Result<(Channel, OwnedFd)> {
        let mut fds = [-1 as RawFd; 2];
        // SAFETY: socketpair fills both descriptors or fails; each gets one owner.
        unsafe {
            if libc::socketpair(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0, fds.as_mut_ptr()) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok((Channel { fd: OwnedFd::from_raw_fd(fds[0]), raw: vec![0; MAX_REPLY] }, OwnedFd::from_raw_fd(fds[1])))
        }
    }

    pub fn send(&self, request: Request) -> Result<(), ChannelError> {
        let raw = request.to_bytes();
        loop {
            // SAFETY: the buffer outlives the call.
            let n = unsafe { libc::send(self.fd.as_raw_fd(), raw.as_ptr().cast(), raw.len(), libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT) };
            if n == raw.len() as isize {
                return Ok(());
            }
            let e = io::Error::last_os_error();
            match e.raw_os_error() {
                Some(libc::EINTR) => {}
                Some(libc::EPIPE | libc::ECONNRESET) => return Err(ChannelError::Closed),
                _ => return Err(ChannelError::Io(e)),
            }
        }
    }

    /// The next message, at the latest at `until`. Plain `recv`: descriptors sent along are closed by the kernel.
    pub fn recv(&mut self, until: Instant) -> Result<&[u8], ChannelError> {
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(ChannelError::Timeout);
            }
            let ms = (left + Duration::from_micros(999)).as_millis().min(60_000) as libc::c_int;
            let mut p = libc::pollfd { fd: self.fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY: one valid pollfd; the buffer outlives the call.
            let n = unsafe {
                if libc::poll(&mut p, 1, ms) == 0 {
                    continue;
                }
                libc::recv(self.fd.as_raw_fd(), self.raw.as_mut_ptr().cast(), self.raw.len(), libc::MSG_DONTWAIT | libc::MSG_TRUNC)
            };
            if n > self.raw.len() as isize {
                return Err(ChannelError::TooLong);
            }
            if n == 0 {
                return Err(ChannelError::Closed);
            }
            if n > 0 {
                return Ok(&self.raw[..n as usize]);
            }
            let e = io::Error::last_os_error();
            match e.raw_os_error() {
                Some(libc::EINTR | libc::EAGAIN) => {}
                Some(libc::ECONNRESET) => return Err(ChannelError::Closed),
                _ => return Err(ChannelError::Io(e)),
            }
        }
    }
}

/// Picture memory in this process, one or more slots of [`SLOT_BYTES`].
pub struct Pictures {
    at: *mut u8,
    slots: u32,
}

// SAFETY: a mapping belongs to the whole process, and nothing here gives out references into it.
unsafe impl Send for Pictures {}

impl Pictures {
    /// New memory of a size nobody can change. The app only reads it.
    pub fn create(slots: u32) -> io::Result<(Pictures, File)> {
        let file = memfd(c"pocketmedia-pictures", libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING)?;
        file.set_len(u64::from(slots) * SLOT_BYTES as u64)?;
        add_seals(file.as_fd(), libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_SEAL)?;
        Ok((Pictures::map(file.as_fd(), slots, libc::PROT_READ)?, file))
    }

    pub(super) fn for_worker(fd: BorrowedFd, slots: u32) -> io::Result<Pictures> {
        Pictures::map(fd, slots, libc::PROT_READ | libc::PROT_WRITE)
    }

    fn map(fd: BorrowedFd, slots: u32, prot: libc::c_int) -> io::Result<Pictures> {
        let len = slots as usize * SLOT_BYTES;
        let size = File::from(fd.try_clone_to_owned()?).metadata()?.len();
        if len == 0 || size != len as u64 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // SAFETY: a new shared mapping of the whole file.
        let at = unsafe { libc::mmap(std::ptr::null_mut(), len, prot, libc::MAP_SHARED, fd.as_raw_fd(), 0) };
        if at == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        Ok(Pictures { at: at.cast(), slots })
    }

    pub fn slots(&self) -> u32 {
        self.slots
    }

    pub(super) fn slot(&self, slot: u32) -> Option<*mut u8> {
        // SAFETY: inside the mapping.
        (slot < self.slots).then(|| unsafe { self.at.add(slot as usize * SLOT_BYTES) })
    }

    /// The picture's bytes, `pitch` times `h`, valid as long as `self`. A raw pointer, because the worker can write to them at
    /// any moment: they are pixels to copy or upload, nothing to base a decision on.
    pub fn pixels(&self, frame: &Frame) -> Option<*const [u8]> {
        let len = frame.pitch as usize * frame.h as usize;
        if frame.w == 0 || len == 0 || len > SLOT_BYTES || frame.pitch < frame.w.checked_mul(4)? {
            return None;
        }
        Some(std::ptr::slice_from_raw_parts(self.slot(frame.slot)?, len))
    }

    /// Copies the picture into `out`, line after line without the gaps between them.
    pub fn copy(&self, frame: &Frame, out: &mut Vec<u8>) -> bool {
        let Some(from) = self.pixels(frame) else { return false };
        let line = frame.w as usize * 4;
        out.resize(line * frame.h as usize, 0);
        for (y, to) in out.chunks_exact_mut(line).enumerate() {
            // SAFETY: `pixels` has checked that `h` lines of `pitch` bytes lie in the slot, and a line is no longer than that.
            unsafe { std::ptr::copy_nonoverlapping(from.cast::<u8>().add(y * frame.pitch as usize), to.as_mut_ptr(), line) };
        }
        true
    }
}

impl Drop for Pictures {
    fn drop(&mut self) {
        // SAFETY: the mapping made in `map`; no pointer into it is used after `self`.
        unsafe { libc::munmap(self.at.cast(), self.slots as usize * SLOT_BYTES) };
    }
}
