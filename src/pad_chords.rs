//! Hotkey chords for an emulator behind the controller bridge (`pad_bridge`).
//!
//! Such an emulator knows only the bridge's four seats. A chord pressed on the handheld's own pad (InputPlumber) would have
//! to pass the bridge like the player's hands do: through the gate that waits after a pause until every button is let go
//! (`ResumeGate`), on whatever seat the handheld's pad has, among the buttons the player holds. So pocket-ui asks the
//! bridge itself, over a socket pair the bridge's process is started with, and the bridge plays the chord on seat 1.
//!
//! - [`Link`] is pocket-ui's end: [`Link::press`] sends one chord and waits for its answer.
//! - [`Port`] is the bridge's end: its worker calls [`Port::tick`] every few milliseconds and shows seat 1 what it says.
//!
//! Every request has a time it must be over by, on the clock both processes share. A bridge stopped with its game (the pause
//! menu) that wakes up later never starts an old chord and never presses the rest of a begun one: it only lets go, in
//! order, and says it failed.

use super::Button;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::sync::Mutex;
use std::time::Duration;

/// The number of the bridge's end in its process.
const ENV: &str = "POCKETUI_BRIDGE_CHORDS";
/// Between two presses or releases, as InputPlumber's `SendButtonChord` does it.
const STEP_MS: u64 = 80;
/// After the last release, before the player's own buttons count again and the next chord may start: the emulator's loop
/// has to see the hotkey let go.
const SETTLE_MS: u64 = 90;
/// How much later than asked a chord may be over (a busy handheld, a bridge just woken).
const SLACK_MS: u64 = 2000;
/// The bridge makes its four pads before it answers; a chord is never asked for that early in a game's start.
const READY_WAIT: Duration = Duration::from_secs(3);
/// Sent once by a bridge that has its seats. A socket closed without it: the game runs with its own controller setup.
const READY: u8 = b'R';
const KEYS: usize = 8;
const NO_KEY: u8 = 0xFF;
/// Number (u32), over by (u64, `monotonic_ms`), the buttons' places in `Button::ALL`.
const REQUEST: usize = 4 + 8 + KEYS;
/// Number (u32), 1 when the whole chord went out.
const ANSWER: usize = 4 + 1;

/// Milliseconds of `CLOCK_MONOTONIC`, the same in every process.
pub fn monotonic_ms() -> u64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `t` is valid for the call.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    t.tv_sec as u64 * 1000 + t.tv_nsec as u64 / 1_000_000
}

/// From the first press to the end of the settling time.
fn length_ms(keys: usize) -> u64 {
    STEP_MS * (2 * keys as u64).saturating_sub(1) + SETTLE_MS
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

// ---- pocket-ui's end ---------------------------------------------------------------------------------------------

pub struct Link {
    state: Mutex<LinkState>,
}

struct LinkState {
    sock: UnixStream,
    /// The bridge has its seats; Some(false): it couldn't make them.
    seats: Option<bool>,
    sent: u32,
    got: Vec<u8>,
}

impl Link {
    /// Gives the bridge `cmd` starts its end of a new link.
    pub fn attach(cmd: &mut Command) -> io::Result<Link> {
        let (ours, theirs) = UnixStream::pair()?;
        let theirs = OwnedFd::from(theirs);
        cmd.env(ENV, theirs.as_raw_fd().to_string());
        // SAFETY: only `fcntl` runs between fork and exec. The closure owns the end, so it is open until `cmd` is dropped.
        unsafe {
            cmd.pre_exec(move || if libc::fcntl(theirs.as_raw_fd(), libc::F_SETFD, 0) < 0 { Err(io::Error::last_os_error()) } else { Ok(()) });
        }
        Ok(Link::over(ours))
    }

    fn over(sock: UnixStream) -> Link {
        Link { state: Mutex::new(LinkState { sock, seats: None, sent: 0, got: Vec::new() }) }
    }

    /// Presses `buttons` together on seat 1: in order, let go in reverse. Returns once the emulator has had time to see
    /// the last release; Some(false) when not all of it went out. None: this game runs without the bridge's seats.
    pub fn press(&self, buttons: &[Button]) -> Option<bool> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let s = &mut *state;
        if s.seats.is_none() {
            let mut hello = [0u8; 1];
            let _ = s.sock.set_read_timeout(Some(READY_WAIT));
            s.seats = match s.sock.read(&mut hello) {
                Ok(1) => Some(hello[0] == READY),
                Ok(_) => Some(false),
                Err(e) if e.kind() == io::ErrorKind::ConnectionReset => Some(false),
                Err(_) => return Some(false),
            };
        }
        if s.seats == Some(false) {
            return None;
        }
        if buttons.is_empty() || buttons.len() > KEYS {
            return Some(false);
        }
        s.sent = s.sent.wrapping_add(1);
        let length = length_ms(buttons.len());
        let over_by = monotonic_ms() + length + SLACK_MS;
        let mut request = Vec::with_capacity(REQUEST);
        request.extend_from_slice(&s.sent.to_le_bytes());
        request.extend_from_slice(&over_by.to_le_bytes());
        request.extend((0..KEYS).map(|i| buttons.get(i).and_then(|b| Button::ALL.iter().position(|a| a == b)).map_or(NO_KEY, |n| n as u8)));
        if s.sock.write_all(&request).is_err() {
            return Some(false);
        }
        // One that ran late still has to let go of what it holds.
        let give_up = over_by + length;
        loop {
            while s.got.len() >= ANSWER {
                let answer: Vec<u8> = s.got.drain(..ANSWER).collect();
                // An answer to an earlier one nobody waited for any more.
                if u32_at(&answer, 0) == s.sent {
                    return Some(answer[4] == 1);
                }
            }
            let left = give_up.saturating_sub(monotonic_ms());
            if left == 0 {
                return Some(false);
            }
            let _ = s.sock.set_read_timeout(Some(Duration::from_millis(left)));
            let mut buf = [0u8; 64];
            match s.sock.read(&mut buf) {
                Ok(0) => return Some(false),
                Ok(n) => s.got.extend_from_slice(&buf[..n]),
                Err(e) if matches!(e.kind(), io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {}
                Err(_) => return Some(false),
            }
        }
    }
}

// ---- the bridge's end --------------------------------------------------------------------------------------------

pub struct Port {
    sock: UnixStream,
    got: Vec<u8>,
    playing: Option<Playing>,
    /// pocket-ui's end is closed: nobody waits for a chord.
    closed: bool,
}

struct Playing {
    number: u32,
    over_by: u64,
    /// What is held at each step: one more button each, then one less each, the last step none.
    held: Vec<u32>,
    step: usize,
    /// When the next step is due.
    next: u64,
    whole: bool,
}

impl Port {
    /// The end this process was started with. The emulator it starts doesn't get it ([`Port::keep_from`]).
    pub fn from_env() -> Option<Port> {
        let fd: RawFd = std::env::var(ENV).ok()?.parse().ok().filter(|fd| *fd > 2)?;
        // SAFETY: `st` is valid for the call; a number that is no open descriptor is an error.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(fd, &mut st) } != 0 || st.st_mode & libc::S_IFMT != libc::S_IFSOCK {
            return None;
        }
        // SAFETY: `Link::attach` made this end for this process alone.
        let sock = unsafe { UnixStream::from_raw_fd(fd) };
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            return None;
        }
        Port::over(sock).ok()
    }

    fn over(sock: UnixStream) -> io::Result<Port> {
        sock.set_nonblocking(true)?;
        Ok(Port { sock, got: Vec::new(), playing: None, closed: false })
    }

    /// `cmd`, the emulator, is told nothing of the link.
    pub fn keep_from(cmd: &mut Command) {
        cmd.env_remove(ENV);
    }

    /// The seats are there: chords go through them from now on.
    pub fn ready(&mut self) {
        let _ = self.sock.write_all(&[READY]);
    }

    /// What seat 1 holds at `now` ([`monotonic_ms`]) for a chord, as a full state in place of the player's; None: no chord
    /// is being played, the seat is the player's.
    pub fn tick(&mut self, now: u64) -> Option<u32> {
        self.receive();
        if self.playing.is_none() {
            self.begin(now);
            return self.playing.as_ref().map(|p| p.held[p.step]);
        }
        let p = self.playing.as_mut()?;
        let keys = p.held.len() / 2;
        // Too late, or for nobody: what isn't pressed yet stays so, what is held is let go in order.
        let cut_short = p.step + 1 < keys && (now >= p.over_by || self.closed);
        if now < p.next && !cut_short {
            return Some(p.held[p.step]);
        }
        if p.step + 1 == p.held.len() {
            let (number, whole) = (p.number, p.whole);
            self.playing = None;
            self.answer(number, whole);
            return None;
        }
        if cut_short {
            p.whole = false;
            p.step = p.held.len() - p.step - 1;
        } else {
            p.step += 1;
        }
        p.next = now + if p.step + 1 == p.held.len() { SETTLE_MS } else { STEP_MS };
        Some(p.held[p.step])
    }

    /// Starts the next request that is still in time.
    fn begin(&mut self, now: u64) {
        while self.got.len() >= REQUEST {
            let r: Vec<u8> = self.got.drain(..REQUEST).collect();
            let number = u32_at(&r, 0);
            let over_by = u64::from(u32_at(&r, 4)) | u64::from(u32_at(&r, 8)) << 32;
            let bits: Vec<u32> = r[12..].iter().take_while(|k| **k != NO_KEY).filter_map(|k| Button::ALL.get(*k as usize)).map(|b| b.bit()).collect();
            if self.closed || bits.is_empty() || now + length_ms(bits.len()) > over_by {
                self.answer(number, false);
                continue;
            }
            let held = (1..=bits.len()).chain((0..bits.len()).rev()).map(|n| bits[..n].iter().fold(0, |all, b| all | b)).collect();
            self.playing = Some(Playing { number, over_by, held, step: 0, next: now + STEP_MS, whole: true });
            return;
        }
    }

    fn answer(&mut self, number: u32, whole: bool) {
        let mut a = number.to_le_bytes().to_vec();
        a.push(u8::from(whole));
        let _ = self.sock.write_all(&a);
    }

    fn receive(&mut self) {
        let mut buf = [0u8; 256];
        while !self.closed {
            match self.sock.read(&mut buf) {
                Ok(0) => self.closed = true,
                Ok(n) => self.got.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return,
                Err(_) => self.closed = true,
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn test_pair() -> (Link, Port) {
    let (a, b) = UnixStream::pair().unwrap();
    (Link::over(a), Port::over(b).unwrap())
}

#[cfg(test)]
#[path = "pad_chords_tests.rs"]
mod tests;
