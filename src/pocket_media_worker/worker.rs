//! Both ends of a worker: [`MediaWorker`] in the app, [`run_worker_entry`] in the process it starts.

use super::codec;
use super::ffi::{self, PmApi, PmFrame, PmInfo, PmIo, PmLimits, PmPcm, PmSession, Refusal};
use super::ipc::{self, Channel, ChannelError, Cue, Frame, Info, Op, Pcm, Pictures, Reply, Request, MAX_PCM_FRAMES, SLOT_BYTES};
use super::jail::{self, Failure, Mode, FD_CHANNEL, FD_ENGINE, FD_MEDIA, FD_PICTURES, FD_PROOF};
use super::seal::SealedMemfd;
use super::EngineProofRef;
use std::ffi::{c_char, c_int, c_void, CString, OsStr};
use std::fs::File;
use std::io;
use std::mem::{zeroed, MaybeUninit};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::null_mut;
use std::time::{Duration, Instant};

/// The first argument of a program started as a worker. Its `main` then calls [`run_worker_entry`] before anything else.
pub const WORKER_ARG: &str = "--media-worker";

/// The first argument of a test's worker. A program that only knows [`run_worker_entry`] doesn't take it.
#[doc(hidden)]
pub const UNPRIVILEGED_TEST_WORKER_ARG: &str = "--media-worker-unprivileged-for-test";

impl Mode {
    fn arg(self) -> &'static str {
        match self {
            Mode::Full => WORKER_ARG,
            Mode::UnprivilegedForTest => UNPRIVILEGED_TEST_WORKER_ARG,
        }
    }
}

/// How long a worker that is done or killed may take to disappear before a thread of its own waits for it.
const GONE_WITHIN: Duration = Duration::from_millis(500);

/// What a worker is for. Each role has its own user, so one can't use up the threads of another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Play,
    /// The next title, opened while the current one still plays.
    Preload,
    /// Facts, cover and preview picture for the library.
    Probe,
    SelfTest,
}

impl Role {
    fn name(self) -> &'static str {
        match self {
            Role::Play => "play",
            Role::Preload => "preload",
            Role::Probe => "probe",
            Role::SelfTest => "selftest",
        }
    }

    fn from_name(name: &str) -> Option<Role> {
        [Role::Play, Role::Preload, Role::Probe, Role::SelfTest].into_iter().find(|r| r.name() == name)
    }

    /// Pictures in memory at once.
    pub fn slots(self) -> u32 {
        if self == Role::Play { 4 } else { 1 }
    }

    pub(super) fn user_id(self) -> u32 {
        61401 + self as u32
    }

    /// The worker's whole address space: program, engine, pictures and what a file makes the engine use.
    pub(super) fn memory(self) -> u64 {
        match self {
            Role::Play | Role::Preload => 256 << 20,
            Role::Probe | Role::SelfTest => 160 << 20,
        }
    }

    pub(super) fn threads(self) -> u64 {
        match self {
            Role::Play | Role::Preload => 24,
            Role::Probe | Role::SelfTest => 8,
        }
    }

    pub(super) fn cpu_seconds(self) -> Option<u64> {
        match self {
            Role::Play | Role::Preload => None,
            Role::Probe => Some(10),
            Role::SelfTest => Some(15),
        }
    }

    /// For everything together. Films take as long as they take.
    fn total(self) -> Option<Duration> {
        match self {
            Role::Play | Role::Preload => None,
            Role::Probe => Some(Duration::from_secs(8)),
            Role::SelfTest => Some(Duration::from_secs(10)),
        }
    }
}

/// How the process ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    Exit(i32),
    /// `SIGSYS`: the filter stopped a call that is not on its list.
    Signal(i32),
    Unknown,
}

#[derive(Debug)]
pub enum Error {
    /// The engine's no. The worker is fine and takes the next call.
    Refused(Refusal),
    /// The process could not be started.
    Start(io::Error),
    /// The worker stopped itself before it was ready.
    Jail(Failure),
    /// The worker says it is ready, but the app can't confirm this part of its jail.
    Open(jail::Layer),
    /// No answer in time.
    Timeout,
    Died(Ending),
    /// An answer that can't be true.
    Protocol,
    /// Ended by an earlier error.
    Gone,
}

/// What a call brought.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step<T> {
    Got(T),
    /// The engine takes no more of the file before a picture or sound is taken out.
    Full,
    /// Nothing yet: pump first.
    Again,
    End,
}

/// Everything a worker starts with. Only open files, no path into the card.
pub struct Start<'a> {
    pub role: Role,
    /// The program whose `main` knows [`WORKER_ARG`].
    pub program: &'a Path,
    /// `LD_LIBRARY_PATH`, the only variable the worker gets.
    pub library_path: Option<&'a OsStr>,
    pub engine: &'a SealedMemfd,
    pub proof: &'a SealedMemfd,
    /// Opened for reading only.
    pub media: &'a File,
    /// The longest wait for one answer.
    pub answer_within: Duration,
    /// The longest life of the worker, however busy it is.
    pub total: Option<Duration>,
}

impl<'a> Start<'a> {
    /// With the role's own time limits.
    pub fn new(role: Role, program: &'a Path, engine: &'a SealedMemfd, proof: &'a SealedMemfd, media: &'a File) -> Start<'a> {
        Start { role, program, library_path: None, engine, proof, media, answer_within: Duration::from_secs(5), total: role.total() }
    }
}

/// One file in one jailed process. Whatever goes wrong with it, dropping this ends the process.
///
/// The kernel ties the worker's life to the **thread** that started it, so that has to be one that stays.
pub struct MediaWorker {
    process: Process,
    channel: Channel,
    pictures: Pictures,
    answer_within: Duration,
    until: Option<Instant>,
    seq: u32,
}

impl MediaWorker {
    /// Returns once the worker sits in its jail and the app has seen every layer of it for itself. If one is missing or
    /// can't be seen, the worker is ended and collected without ever getting a request. This needs an app that runs as
    /// root and may look at other users' processes.
    pub fn start(start: &Start) -> Result<MediaWorker, Error> {
        MediaWorker::start_in(Mode::Full, start)
    }

    /// Only for tests, which rarely run as root: a worker under the test's own user, with the file system still in sight.
    /// The program has to answer to it with [`run_worker_entry_unprivileged_for_test`].
    #[doc(hidden)]
    pub fn start_unprivileged_for_test(start: &Start) -> Result<MediaWorker, Error> {
        MediaWorker::start_in(Mode::UnprivilegedForTest, start)
    }

    fn start_in(mode: Mode, start: &Start) -> Result<MediaWorker, Error> {
        let until = start.total.map(|t| Instant::now() + t);
        let (channel, theirs) = Channel::pair().map_err(Error::Start)?;
        let (pictures, memory) = Pictures::create(start.role.slots()).map_err(Error::Start)?;
        let process = Process::start(mode, start, theirs, &memory).map_err(Error::Start)?;
        let mut worker = MediaWorker { process, channel, pictures, answer_within: start.answer_within, until, seq: 0 };
        let deadline = worker.deadline();
        let ready = match worker.channel.recv(deadline) {
            Ok(raw) => ipc::read_reply(raw, Op::Ready, 0).and_then(|(rc, payload)| match (rc, payload.len()) {
                (0, 0) => Some(Ok(())),
                (_, 8) => {
                    let n = |at: usize| u32::from_le_bytes([payload[at], payload[at + 1], payload[at + 2], payload[at + 3]]);
                    Failure::from_numbers(n(0), n(4)).map(|f| Err(Error::Jail(f)))
                }
                _ => None,
            }).unwrap_or(Err(Error::Protocol)),
            Err(e) => Err(worker.no_answer(e)),
        };
        // Leaving early drops `worker`, and that kills and collects the process.
        ready?;
        jail::confirm(worker.process.pid, start.role, mode).map_err(Error::Open)?;
        Ok(worker)
    }

    /// Opens the file. `out_rate` is the rate `audio` gives its sound out in, `threads` a limit for decoding (0: the engine's).
    /// [`Refusal::unsupported`] says that the engine doesn't play this kind of file.
    pub fn open(&mut self, out_rate: u32, threads: u32) -> Result<(), Error> {
        self.ask_done(Op::Open, (0, 0, out_rate, threads))
    }

    pub fn info(&mut self) -> Result<Info, Error> {
        self.ask_one(Op::Info, (0, 0, 0, 0), ipc::read_info)
    }

    /// Chapter `i`, counted from 0, with its title and start.
    pub fn chapter(&mut self, i: u32) -> Result<Cue, Error> {
        self.ask_one(Op::Chapter, (0, 0, i, 0), ipc::read_cue)
    }

    /// Reads one packet of the file.
    pub fn pump(&mut self) -> Result<Step<()>, Error> {
        self.ask(Op::Pump, (0, 0, 0, 0), empty)
    }

    /// The next picture, into `slot` of the shared memory. A picture much wider than `max_w` comes shrunk
    /// (0: always whole).
    pub fn video(&mut self, slot: u32, max_w: u32) -> Result<Step<Frame>, Error> {
        self.ask(Op::Video, (0, 0, slot, max_w), |p| ipc::read_frame(p, slot))
    }

    /// The next sound, at most `max_frames` (and never more than [`MAX_PCM_FRAMES`]), into `out`.
    pub fn audio(&mut self, max_frames: u32, out: &mut Pcm) -> Result<Step<()>, Error> {
        let most = max_frames.min(MAX_PCM_FRAMES);
        self.ask(Op::Audio, (0, 0, most, 0), |p| ipc::read_pcm(p, most, out))
    }

    pub fn text(&mut self) -> Result<Step<Cue>, Error> {
        self.ask(Op::Text, (0, 0, 0, 0), ipc::read_cue)
    }

    pub fn seek(&mut self, to_us: i64) -> Result<(), Error> {
        self.ask_done(Op::Seek, (to_us, 0, 0, 0))
    }

    /// The sound and text track, counted from 0. `None`: none.
    pub fn select(&mut self, audio: Option<u32>, text: Option<u32>) -> Result<(), Error> {
        let number = |track: Option<u32>| track.map_or(-1, i64::from);
        self.ask_done(Op::Select, (number(audio), number(text), 0, 0))
    }

    /// 0: every picture, 1: only those others are built on, 2: none.
    pub fn load(&mut self, level: u32) -> Result<(), Error> {
        self.ask_done(Op::Load, (0, 0, level, 0))
    }

    /// The picture at `at_us`, or with `None` the file's cover, into `slot`.
    pub fn still(&mut self, at_us: Option<i64>, slot: u32) -> Result<Frame, Error> {
        self.ask_one(Op::Still, (at_us.map_or(-1, |t| t.max(0)), 0, slot, 0), |p| ipc::read_frame(p, slot))
    }

    /// Lets the engine clean up and the process end by itself.
    pub fn close(mut self) -> Result<(), Error> {
        self.ask_done(Op::Close, (0, 0, 0, 0))?;
        match self.process.wait(GONE_WITHIN) {
            Some(Ending::Exit(0)) => Ok(()),
            Some(ending) => Err(Error::Died(ending)),
            None => Err(Error::Timeout),
        }
    }

    /// The memory `video` and `still` paint into.
    pub fn pictures(&self) -> &Pictures {
        &self.pictures
    }

    pub fn pid(&self) -> i32 {
        self.process.pid
    }

    fn deadline(&self) -> Instant {
        let answer = Instant::now() + self.answer_within;
        self.until.map_or(answer, |u| u.min(answer))
    }

    fn ask<T>(&mut self, op: Op, (a, b, c, d): (i64, i64, u32, u32), read: impl FnOnce(&[u8]) -> Option<T>) -> Result<Step<T>, Error> {
        if self.process.ending.is_some() {
            return Err(Error::Gone);
        }
        self.seq = self.seq.wrapping_add(1);
        let deadline = self.deadline();
        if let Err(e) = self.channel.send(Request { op, seq: self.seq, a, b, c, d }) {
            return Err(self.no_answer(e));
        }
        let step = match self.channel.recv(deadline) {
            Ok(raw) => ipc::read_reply(raw, op, self.seq).and_then(|(rc, payload)| match (rc, payload.is_empty()) {
                (ffi::PM_OK, _) => read(payload).map(|t| Ok(Step::Got(t))),
                (ffi::PM_FULL, true) => Some(Ok(Step::Full)),
                (ffi::PM_AGAIN, true) => Some(Ok(Step::Again)),
                (ffi::PM_EOF, true) => Some(Ok(Step::End)),
                (rc, true) => Refusal::from_code(rc).map(|r| Err(Error::Refused(r))),
                _ => None,
            }),
            Err(e) => return Err(self.no_answer(e)),
        };
        step.unwrap_or_else(|| self.wrong_answer())
    }

    /// A call that either brings something or fails.
    fn ask_one<T>(&mut self, op: Op, args: (i64, i64, u32, u32), read: impl FnOnce(&[u8]) -> Option<T>) -> Result<T, Error> {
        match self.ask(op, args, read)? {
            Step::Got(t) => Ok(t),
            // A preview past the last picture.
            Step::End if op == Op::Still => Err(Error::Refused(Refusal::Nothing)),
            _ => self.wrong_answer(),
        }
    }

    fn ask_done(&mut self, op: Op, args: (i64, i64, u32, u32)) -> Result<(), Error> {
        self.ask_one(op, args, empty)
    }

    fn wrong_answer<T>(&mut self) -> Result<T, Error> {
        self.process.kill();
        Err(Error::Protocol)
    }

    fn no_answer(&mut self, e: ChannelError) -> Error {
        let error = match e {
            ChannelError::Timeout => Error::Timeout,
            // It closed the channel by ending, so there is a reason to fetch.
            ChannelError::Closed => Error::Died(self.process.wait(GONE_WITHIN).unwrap_or(Ending::Unknown)),
            ChannelError::TooLong => Error::Protocol,
            ChannelError::Io(e) => Error::Start(e),
        };
        self.process.kill();
        error
    }
}

fn empty(payload: &[u8]) -> Option<()> {
    payload.is_empty().then_some(())
}

/// A started process that is always collected.
struct Process {
    pid: i32,
    ending: Option<Ending>,
}

impl Process {
    /// `posix_spawn`, because the app has many threads: between a fork and its exec hardly anything would be allowed.
    fn start(mode: Mode, start: &Start, channel: OwnedFd, pictures: &File) -> io::Result<Process> {
        // Out of the way of the numbers the worker expects, or one copy could overwrite the next one's source.
        let high = |fd: BorrowedFd| -> io::Result<OwnedFd> {
            // SAFETY: duplicates a borrowed descriptor; the new one gets one owner.
            unsafe {
                let n = libc::fcntl(fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, FD_PROOF + 1);
                if n < 0 { Err(io::Error::last_os_error()) } else { Ok(OwnedFd::from_raw_fd(n)) }
            }
        };
        let given = [
            (high(channel.as_fd())?, FD_CHANNEL),
            (high(start.media.as_fd())?, FD_MEDIA),
            (high(pictures.as_fd())?, FD_PICTURES),
            (high(start.engine.as_fd())?, FD_ENGINE),
            (high(start.proof.as_fd())?, FD_PROOF),
        ];
        let text = |s: &[u8]| CString::new(s).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput));
        let me = std::process::id();
        // A program in memory is named by this process's descriptor. In the worker the same number can mean another file.
        let program = match start.program.to_str().and_then(|p| p.strip_prefix("/proc/self/")) {
            Some(rest) => text(format!("/proc/{me}/{rest}").as_bytes())?,
            None => text(start.program.as_os_str().as_bytes())?,
        };
        let args = [text(b"pocket-mworker")?, text(mode.arg().as_bytes())?, text(start.role.name().as_bytes())?, text(me.to_string().as_bytes())?];
        let env = match start.library_path {
            Some(path) => Some(text(&[b"LD_LIBRARY_PATH=", path.as_bytes()].concat())?),
            None => None,
        };
        let argv = [args[0].as_ptr().cast_mut(), args[1].as_ptr().cast_mut(), args[2].as_ptr().cast_mut(), args[3].as_ptr().cast_mut(), null_mut()];
        let envp = [env.as_ref().map_or(null_mut(), |e| e.as_ptr().cast_mut()), null_mut()];
        let ok = |errno: c_int| if errno == 0 { Ok(()) } else { Err(io::Error::from_raw_os_error(errno)) };
        // SAFETY: both structures are initialised before use and destroyed after it; every pointer outlives the call.
        unsafe {
            let mut files = MaybeUninit::<libc::posix_spawn_file_actions_t>::uninit();
            ok(libc::posix_spawn_file_actions_init(files.as_mut_ptr()))?;
            let mut attr = MaybeUninit::<libc::posix_spawnattr_t>::uninit();
            if let Err(e) = ok(libc::posix_spawnattr_init(attr.as_mut_ptr())) {
                libc::posix_spawn_file_actions_destroy(files.as_mut_ptr());
                return Err(e);
            }
            let mut pid = 0;
            let started = (|| {
                let (files, attr) = (files.as_mut_ptr(), attr.as_mut_ptr());
                ok(libc::posix_spawn_file_actions_addopen(files, 0, c"/dev/null".as_ptr(), libc::O_RDWR, 0))?;
                for to in [1, 2] {
                    ok(libc::posix_spawn_file_actions_adddup2(files, 0, to))?;
                }
                for (from, to) in &given {
                    ok(libc::posix_spawn_file_actions_adddup2(files, from.as_raw_fd(), *to))?;
                }
                let mut signals: libc::sigset_t = zeroed();
                libc::sigemptyset(&mut signals);
                ok(libc::posix_spawnattr_setsigmask(attr, &signals))?;
                libc::sigfillset(&mut signals);
                ok(libc::posix_spawnattr_setsigdefault(attr, &signals))?;
                ok(libc::posix_spawnattr_setpgroup(attr, 0))?;
                let flags = libc::POSIX_SPAWN_SETSIGMASK | libc::POSIX_SPAWN_SETSIGDEF | libc::POSIX_SPAWN_SETPGROUP;
                ok(libc::posix_spawnattr_setflags(attr, flags as libc::c_short))?;
                ok(libc::posix_spawn(&mut pid, program.as_ptr(), files, attr, argv.as_ptr(), envp.as_ptr()))
            })();
            libc::posix_spawnattr_destroy(attr.as_mut_ptr());
            libc::posix_spawn_file_actions_destroy(files.as_mut_ptr());
            started?;
            Ok(Process { pid, ending: None })
        }
    }

    /// The end of the process, if it comes in time.
    fn wait(&mut self, within: Duration) -> Option<Ending> {
        let until = Instant::now() + within;
        while self.ending.is_none() {
            let mut status = 0;
            // SAFETY: waits for this process's own child, which is collected once.
            let got = unsafe { libc::waitpid(self.pid, &mut status, libc::WNOHANG) };
            if got == self.pid {
                self.ending = Some(if libc::WIFEXITED(status) { Ending::Exit(libc::WEXITSTATUS(status)) } else { Ending::Signal(libc::WTERMSIG(status)) });
            } else if got < 0 && io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
                self.ending = Some(Ending::Unknown);
            } else if Instant::now() >= until {
                break;
            } else {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        self.ending
    }

    /// Ends the whole group. A process that hangs in the kernel, on a card that doesn't answer, is left to a thread, so
    /// nobody waits for it here.
    fn kill(&mut self) {
        if self.ending.is_some() {
            return;
        }
        // SAFETY: the child isn't collected yet, so its number, and that of its group, still belongs to it.
        unsafe { libc::kill(-self.pid, libc::SIGKILL) };
        if self.wait(GONE_WITHIN).is_none() {
            self.ending = Some(Ending::Signal(libc::SIGKILL));
            let pid = self.pid;
            std::thread::spawn(move || {
                let mut status = 0;
                // SAFETY: the only one left who waits for this child.
                while unsafe { libc::waitpid(pid, &mut status, 0) } < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {}
            });
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.kill();
    }
}

/// The worker's `main`. The program has to call it first thing, on its first thread, when its first argument is
/// [`WORKER_ARG`].
///
/// `verify` gets the raw manifest and its signature and says what they vouch for, or `None` if the signature isn't ours or
/// the engine doesn't fit this app.
pub fn run_worker_entry(verify: impl FnOnce(&[u8], &[u8]) -> Option<EngineProofRef>) -> ! {
    enter(Mode::Full, verify)
}

/// The other side of [`MediaWorker::start_unprivileged_for_test`]. No program but a test may call it.
#[doc(hidden)]
pub fn run_worker_entry_unprivileged_for_test(verify: impl FnOnce(&[u8], &[u8]) -> Option<EngineProofRef>) -> ! {
    enter(Mode::UnprivilegedForTest, verify)
}

fn enter(mode: Mode, verify: impl FnOnce(&[u8], &[u8]) -> Option<EngineProofRef>) -> ! {
    let mut args = std::env::args().skip(1);
    let asked = match (args.next(), args.next(), args.next(), args.next()) {
        (Some(arg), Some(role), Some(parent), None) if arg == mode.arg() => Role::from_name(&role).zip(parent.parse().ok()),
        _ => None,
    };
    let Some((role, parent)) = asked else { fail(Failure { step: jail::Step::Arguments, errno: 0 }) };
    if role != Role::Play {
        // SAFETY: a plain system call. Nothing on screen waits for these.
        unsafe { libc::setpriority(libc::PRIO_PROCESS as _, 0, if role == Role::Probe { 19 } else { 5 }) };
    }
    // SAFETY: this process has one thread and exists for this.
    let jailed = match unsafe { jail::lock_down(role, mode, parent, verify) } {
        Ok(jailed) => jailed,
        Err(failure) => fail(failure),
    };
    // SAFETY: `get` is the engine's own export, and the engine is never unloaded.
    let Some(api) = (unsafe { ffi::checked_api(jailed.get) }) else { fail(Failure { step: jail::Step::Interface, errno: 0 }) };
    // SAFETY: as above.
    let hevc = unsafe { ffi::plays_hevc(jailed.get) };
    let mut reply = Reply::default();
    reply.start(Op::Ready, 0, ffi::PM_OK);
    answer(&mut reply);
    // SAFETY: the calls of a checked engine, all from this one thread.
    unsafe { serve(api, hevc, &jailed.pictures, jailed.media_len) }
}

fn fail(failure: Failure) -> ! {
    let mut reply = Reply::default();
    reply.start(Op::Ready, 0, -1);
    reply.u32s(&[failure.step as u32, failure.errno as u32]);
    let raw = reply.bytes();
    // SAFETY: the process ends here; if there is no channel, its exit code says it.
    unsafe {
        libc::write(FD_CHANNEL, raw.as_ptr().cast(), raw.len());
        libc::_exit(64 + failure.step as i32)
    }
}

/// Without an app there is nothing left to do.
fn answer(reply: &mut Reply) {
    let raw = reply.bytes();
    // SAFETY: the buffer outlives the call.
    unsafe {
        if libc::write(FD_CHANNEL, raw.as_ptr().cast(), raw.len()) != raw.len() as isize {
            libc::_exit(2);
        }
    }
}

fn next_request() -> Option<Request> {
    let mut raw = [0u8; ipc::REQUEST_BYTES + 1];
    loop {
        // SAFETY: the buffer outlives the call.
        let n = unsafe { libc::read(FD_CHANNEL, raw.as_mut_ptr().cast(), raw.len()) };
        if n >= 0 {
            return Request::from_bytes(&raw[..n as usize]);
        }
        if io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            return None;
        }
    }
}

unsafe extern "C" fn read_media(_: *mut c_void, off: i64, dst: *mut u8, len: u32) -> i32 {
    loop {
        // SAFETY: the engine gives a buffer of `len` bytes.
        let n = unsafe { libc::pread64(FD_MEDIA, dst.cast(), len.min(i32::MAX as u32) as usize, off) };
        if n >= 0 {
            return n as i32;
        }
        if io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            return -1;
        }
    }
}

/// Answers calls until the file is closed or the app is gone.
unsafe fn serve(api: &PmApi, hevc: bool, pictures: &Pictures, media_len: i64) -> ! {
    // `checked_api` has seen all of them.
    let (Some(open), Some(info), Some(chapter), Some(pump), Some(video), Some(audio), Some(text), Some(seek), Some(select), Some(load), Some(still), Some(close)) =
        (api.open, api.info, api.chapter, api.pump, api.video, api.audio, api.text, api.seek, api.select, api.load, api.still, api.close)
    else {
        unreachable!()
    };
    let io = PmIo { size: ffi::size_of_u32::<PmIo>(), ctx: null_mut(), length: media_len, read_at: Some(read_media) };
    let mut session: *mut PmSession = null_mut();
    let mut reply = Reply::default();
    let mut words = [0u8; ffi::MAX_TEXT];
    let mut sound = vec![0i16; MAX_PCM_FRAMES as usize * 2];
    while let Some(Request { op, seq, a, b, c, d }) = next_request() {
        // SAFETY: `session` comes from `open` and is used by this thread only; every buffer is as large as the engine is told.
        unsafe {
            if session.is_null() != (op == Op::Open) {
                reply.start(op, seq, ffi::PM_ERR_ARG);
                answer(&mut reply);
                continue;
            }
            match op {
                Op::Open => {
                    let limits = PmLimits { size: ffi::size_of_u32::<PmLimits>(), threads: d, ..zeroed() };
                    let mut rc = open(&io, &limits, c, &mut session);
                    if matches!(rc, ffi::PM_ERR_FORMAT | ffi::PM_ERR_LIMIT) {
                        let read = |at: u64, to: &mut [u8]| usize::try_from(read_media(null_mut(), at as i64, to.as_mut_ptr(), to.len() as u32)).unwrap_or(0);
                        rc = codec::missing(media_len.max(0) as u64, hevc, read).unwrap_or(rc);
                    }
                    reply.start(op, seq, rc);
                }
                Op::Info => {
                    let mut found = PmInfo { size: ffi::size_of_u32::<PmInfo>(), ..zeroed() };
                    let rc = info(session, &mut found);
                    reply.start(op, seq, rc);
                    if rc == ffi::PM_OK {
                        reply.info(&found);
                    }
                }
                Op::Chapter | Op::Text => {
                    let (mut from, mut to) = (0i64, 0i64);
                    let (at, cap) = (words.as_mut_ptr().cast::<c_char>(), words.len() as u32);
                    let rc = if op == Op::Text { text(session, at, cap, &mut from, &mut to) } else { chapter(session, c, at, cap, &mut from) };
                    reply.start(op, seq, rc);
                    if rc == ffi::PM_OK {
                        let end = words.iter().position(|&b| b == 0).unwrap_or(words.len() - 1);
                        reply.text(from, to, &words[..end]);
                    }
                }
                Op::Video | Op::Still => {
                    let mut frame = PmFrame { size: ffi::size_of_u32::<PmFrame>(), ..zeroed() };
                    let rc = match pictures.slot(c) {
                        None => ffi::PM_ERR_ARG,
                        Some(to) if op == Op::Video => video(session, to, SLOT_BYTES as u32, d, &mut frame),
                        Some(to) => still(session, a, to, SLOT_BYTES as u32, &mut frame),
                    };
                    reply.start(op, seq, rc);
                    if rc == ffi::PM_OK {
                        reply.frame(&frame);
                    }
                }
                Op::Audio => {
                    let mut pcm = PmPcm { size: ffi::size_of_u32::<PmPcm>(), ..zeroed() };
                    let rc = audio(session, sound.as_mut_ptr(), c.min(MAX_PCM_FRAMES), &mut pcm);
                    reply.start(op, seq, rc);
                    if rc == ffi::PM_OK {
                        reply.pcm(&pcm, &sound[..pcm.frames.min(MAX_PCM_FRAMES) as usize * 2]);
                    }
                }
                Op::Pump => {
                    let rc = pump(session);
                    reply.start(op, seq, rc);
                }
                Op::Seek => {
                    let rc = seek(session, a);
                    reply.start(op, seq, rc);
                }
                Op::Select => {
                    let rc = select(session, a as c_int, b as c_int);
                    reply.start(op, seq, rc);
                }
                Op::Load => {
                    let rc = load(session, c as c_int);
                    reply.start(op, seq, rc);
                }
                Op::Close => {
                    close(session);
                    reply.start(op, seq, ffi::PM_OK);
                    answer(&mut reply);
                    libc::_exit(0);
                }
                Op::Ready => libc::_exit(2),
            }
            answer(&mut reply);
        }
    }
    // SAFETY: ends the process.
    unsafe { libc::_exit(0) }
}
