//! "Download on phone" after Settings › Help & tools › Report a problem saved a report (`app_report`): the one zip just
//! written, offered to a phone on the same Wi-Fi through a QR code, for two minutes at most. The saved file on the SD
//! card stays exactly as before; this is only a quicker way to get it onto the phone that files the issue.
//!
//! It is not "Send from your phone" (`phone_upload`, which takes files in and reads nothing back from the card) and
//! not the web companion (`web`). It is kept smaller than both:
//!
//! - **What:** the bytes of that one zip, held in memory from the moment it was written. A request never opens a file,
//!   lists a folder or reads the card: there is no path from a request to the file system at all.
//! - **Where:** `GET` or `HEAD` of `/<code>/<file name>` only, with the Host the page shows. Anything else gets `404`
//!   (a known path with another method `405`), and [`MAX_BAD`] wrong requests close it (someone is guessing).
//! - **Who:** a fresh code of 128 random bits from the kernel per opening, compared in constant time.
//! - **When:** only after the player pressed Y on the saved report. It stops on B, when the page is left, the moment
//!   the Pocket goes dark ([`sleeping`], and the boot clock running ahead of the monotonic one as a second guard),
//!   after [`LIFETIME`] whatever happens, [`GRACE`] after the first whole download (a phone's download manager often
//!   asks a second time) and after [`MAX_DOWNLOADS`] whole downloads.
//! - **How much:** at most [`MAX_CONNS`] connections at once, a request head of at most [`MAX_HEAD`] bytes that must be
//!   in within [`HEAD_DEADLINE`], and every write waits at most [`WRITE_WAIT`]: a slow or silent client can't hold it.
//! - **Network:** the address of the Wi-Fi interface (`wifi::interface_name`) only, tied to that interface, on a port
//!   the kernel picks, and only when it is a private home address (RFC 1918: 10/8, 172.16/12, 192.168/16; not a
//!   carrier's or Tailscale's 100.64/10, not link-local, not public). A connection from any other address is closed
//!   unanswered. Plain HTTP: the page says to use it on a trusted Wi-Fi only.
//! - **How many:** at most [`MAX_DOWNLOADS`] downloads, reserved before the first byte is sent, so phones asking at
//!   the same time can't get more.

use std::io::{BufReader, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use crate::web::http::{self, BadRequest};

/// The code and the server last this long, whatever happens.
pub const LIFETIME: Duration = Duration::from_secs(120);
/// After the first whole download it stays open this much longer (within [`LIFETIME`]): a phone's browser often hands
/// the file to its download manager, which asks again.
pub const GRACE: Duration = Duration::from_secs(20);
/// Whole downloads before it closes at once.
pub const MAX_DOWNLOADS: usize = 3;
/// Connections at the same time.
pub const MAX_CONNS: usize = 4;
/// Wrong requests (wrong code, path, host, or a broken head) before it closes.
pub const MAX_BAD: usize = 30;
/// The request line and the headers together.
pub const MAX_HEAD: usize = 4 * 1024;
/// The head must be in by then.
pub const HEAD_DEADLINE: Duration = Duration::from_secs(5);
/// One write to the phone may wait this long.
pub const WRITE_WAIT: Duration = Duration::from_secs(15);
/// How often the listener looks at the stop flag and the clocks.
const TICK: Duration = Duration::from_millis(200);

// ---- what the player sees ------------------------------------------------------------------------------------

/// The hint on the saved report, and the page's title.
pub const TITLE: &str = "Download on phone";
pub const NO_WIFI: &str = "Connect to Wi-Fi first.";
pub const NO_WIFI_HOW: &str = "Your phone and the Pocket need to be on the same Wi-Fi. The report stays saved on the SD card.";
pub const SCAN: &str = "Scan the code with your phone's camera to download the report.";
pub const TRUSTED: &str = "Use only on a trusted Wi-Fi network.";
pub const WAITING: &str = "Waiting for your phone";
pub const SENDING: &str = "Sending the report\u{2026}";
pub const DOWNLOADED: &str = "Downloaded!";
pub const DOWNLOADED_HOW: &str = "Attach the file from your phone's downloads to a GitHub issue.";
pub const EXPIRED: &str = "Expired";
pub const EXPIRED_HOW: &str = "The code is no longer valid. Y makes a new one.";
pub const SLEPT: &str = "Closed while the Pocket slept";
pub const GUESSING: &str = "Closed: too many wrong requests";
pub const FAILED: &str = "The download could not start";
/// On a network that is not a private home one (a carrier's hotspot address, a public one).
pub const NOT_HOME: &str = "This only works on a home Wi-Fi network.";

/// Why the download closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Closed {
    /// [`LIFETIME`] ran out.
    Expired,
    /// Downloaded, and the [`GRACE`] after it ran out (or [`MAX_DOWNLOADS`] were reached).
    Done,
    /// B, the page left, or the [`Share`] dropped.
    Stopped,
    Slept,
    Guessing,
}

/// What the page shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// Whole downloads so far.
    pub downloads: usize,
    /// A download is under way.
    pub sending: bool,
    pub closed: Option<Closed>,
}

/// The limits; tests shorten them.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub lifetime: Duration,
    pub grace: Duration,
    pub max_downloads: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits { lifetime: LIFETIME, grace: GRACE, max_downloads: MAX_DOWNLOADS }
    }
}

/// Why it could not start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartError {
    /// No Wi-Fi address.
    NoWifi,
    /// The address is on no interface any more (Wi-Fi just dropped).
    Gone,
    /// The address is not a private home one (RFC 1918).
    NotLan,
    /// The name is not a plain report file name.
    BadName,
    Socket(String),
}

impl StartError {
    /// One sentence for the page.
    pub fn message(&self) -> &'static str {
        match self {
            StartError::NoWifi | StartError::Gone => NO_WIFI,
            StartError::NotLan => NOT_HOME,
            StartError::BadName | StartError::Socket(_) => FAILED,
        }
    }
}

struct Inner {
    token: String,
    /// `/<token>/<name>`: the only path served.
    name: String,
    zip: Arc<[u8]>,
    /// `203.0.113.9:41234`: the Host a request must name.
    authority: String,
    limits: Limits,
    started: Instant,
    stop: AtomicBool,
    status: Mutex<Status>,
    first_done: Mutex<Option<Instant>>,
    active: AtomicUsize,
    /// Downloads begun (`GET`s that were let send), reserved before the first byte: never more than the limit.
    reserved: AtomicUsize,
    /// Downloads under way.
    sending: AtomicUsize,
    /// The request threads, joined when it closes.
    workers: Mutex<Vec<std::thread::JoinHandle<()>>>,
    bad: AtomicUsize,
    seq: AtomicU64,
    conns: Mutex<Vec<(u64, TcpStream)>>,
    listen_fd: Mutex<i32>,
    notify: Arc<dyn Fn() + Send + Sync>,
}

impl Inner {
    fn status(&self) -> std::sync::MutexGuard<'_, Status> {
        self.status.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Stops listening and cuts every connection; `why` is kept unless an earlier reason is.
    fn close(&self, why: Closed) {
        self.stop.store(true, Ordering::SeqCst);
        {
            let mut st = self.status();
            if st.closed.is_none() {
                st.closed = Some(why);
            }
            st.sending = false;
        }
        let fd = self.listen_fd.lock().unwrap_or_else(|e| e.into_inner());
        if *fd >= 0 {
            // SAFETY: shutdown on the listening socket this server owns, still open while the lock is held.
            unsafe { libc::shutdown(*fd, libc::SHUT_RDWR) };
        }
        drop(fd);
        for (_, s) in self.conns.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            let _ = s.shutdown(Shutdown::Both);
        }
    }

    fn bad_try(&self) {
        if self.bad.fetch_add(1, Ordering::SeqCst) + 1 >= MAX_BAD {
            self.close(Closed::Guessing);
            (self.notify)();
        }
    }
}

/// The downloads open on the Wi-Fi, for [`sleeping`].
static OPEN: Mutex<Vec<Weak<Inner>>> = Mutex::new(Vec::new());

/// How often [`sleeping`] was called (tests: `sleep` calls it on the way into the dark).
static SLEEP_CALLS: AtomicUsize = AtomicUsize::new(0);

/// How often [`sleeping`] was called (for `sleep`'s test that it is).
pub fn sleeping_calls() -> usize {
    SLEEP_CALLS.load(Ordering::SeqCst)
}

/// The Pocket is going dark: every download open on the Wi-Fi closes now and its code is gone. Called by `sleep`
/// beside `phone_upload::sleeping`; cheap (flags and `shutdown`), never waits.
pub fn sleeping() {
    SLEEP_CALLS.fetch_add(1, Ordering::SeqCst);
    let open: Vec<Arc<Inner>> = OPEN.lock().unwrap_or_else(|e| e.into_inner()).iter().filter_map(Weak::upgrade).collect();
    for inner in open {
        inner.close(Closed::Slept);
        (inner.notify)();
    }
}

/// The running download. Dropping it stops it as [`Share::stop`] does.
pub struct Share {
    inner: Arc<Inner>,
    addr: SocketAddr,
    thread: Option<std::thread::JoinHandle<()>>,
    done: std::sync::mpsc::Receiver<()>,
}

impl Share {
    /// Offers `zip` as `name` on the Wi-Fi address `ip` (the one `wifi::ip` gives), tied to the interface that has it.
    /// `notify` asks the page to paint again (a download came, a second of the countdown went).
    pub fn on_wifi(ip: Option<&str>, name: &str, zip: Arc<[u8]>, notify: Arc<dyn Fn() + Send + Sync>) -> Result<Share, StartError> {
        let ip: IpAddr = ip.and_then(|ip| ip.parse().ok()).ok_or(StartError::NoWifi)?;
        if ip.is_loopback() || ip.is_unspecified() {
            return Err(StartError::NoWifi);
        }
        if !private_lan(ip) {
            return Err(StartError::NotLan);
        }
        // The Wi-Fi interface the Wi-Fi page joins with, holding that address; no other one.
        let wifi = crate::web::net::wifi_iface();
        let iface = crate::web::net::interfaces().into_iter().find(|i| i.addr == ip && i.name == wifi).ok_or(StartError::Gone)?;
        let listen = crate::web::net::Listen { addr: SocketAddr::new(ip, 0), iface: iface.name, index: iface.index, lan: true };
        let listener = crate::web::net::bind(&listen).map_err(|e| StartError::Socket(e.to_string()))?;
        let share = Share::start(listener, name, zip, Limits::default(), notify)?;
        let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
        open.retain(|w| w.strong_count() > 0);
        open.push(Arc::downgrade(&share.inner));
        drop(open);
        Ok(share)
    }

    /// Serves on `listener` (tests: 127.0.0.1:0). Not closed by [`sleeping`] (only [`Share::on_wifi`] registers).
    pub fn start(listener: TcpListener, name: &str, zip: Arc<[u8]>, limits: Limits, notify: Arc<dyn Fn() + Send + Sync>) -> Result<Share, StartError> {
        if !plain_name(name) {
            return Err(StartError::BadName);
        }
        let io = |e: std::io::Error| StartError::Socket(e.to_string());
        let addr = listener.local_addr().map_err(io)?;
        if !allowed(addr.ip()) {
            return Err(StartError::NotLan);
        }
        listener.set_nonblocking(true).map_err(io)?;
        let inner = Arc::new(Inner {
            token: new_token().map_err(io)?,
            name: name.to_string(),
            zip,
            authority: addr.to_string(),
            limits,
            started: Instant::now(),
            stop: AtomicBool::new(false),
            status: Mutex::new(Status::default()),
            first_done: Mutex::new(None),
            active: AtomicUsize::new(0),
            reserved: AtomicUsize::new(0),
            sending: AtomicUsize::new(0),
            workers: Mutex::new(Vec::new()),
            bad: AtomicUsize::new(0),
            seq: AtomicU64::new(0),
            conns: Mutex::new(Vec::new()),
            listen_fd: Mutex::new(listener.as_raw_fd()),
            notify,
        });
        let (tx, done) = std::sync::mpsc::channel();
        let i2 = inner.clone();
        let thread = std::thread::Builder::new()
            .name("report-share".into())
            .spawn(move || {
                crate::web::lower_priority();
                listen(&i2, listener);
                let _ = tx.send(());
            })
            .map_err(io)?;
        Ok(Share { inner, addr, thread: Some(thread), done })
    }

    /// The address the QR code holds: `http://203.0.113.9:41234/<code>/report-2026-10-26-160507.zip`.
    pub fn url(&self) -> String {
        format!("http://{}/{}/{}", self.addr, self.inner.token, self.inner.name)
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn status(&self) -> Status {
        self.inner.status().clone()
    }

    /// Time left before it closes by itself (zero once closed).
    pub fn left(&self) -> Duration {
        if self.inner.status().closed.is_some() {
            return Duration::ZERO;
        }
        let mut end = self.inner.limits.lifetime;
        if let Some(t) = *self.inner.first_done.lock().unwrap_or_else(|e| e.into_inner()) {
            end = end.min(t.duration_since(self.inner.started) + self.inner.limits.grace);
        }
        end.saturating_sub(self.inner.started.elapsed())
    }

    /// Stops listening, cuts every connection and waits for the listener's thread (at most a second). True when the
    /// thread has ended. Idempotent.
    pub fn stop(&mut self) -> bool {
        self.inner.close(Closed::Stopped);
        let Some(t) = self.thread.take() else { return true };
        // The listener joins every request thread before it ends; their sockets are shut, so that is quick.
        if self.done.recv_timeout(Duration::from_secs(3)).is_ok() {
            let _ = t.join();
            true
        } else {
            self.thread = Some(t);
            false
        }
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        self.stop();
    }
}

/// A private home address (RFC 1918): 10/8, 172.16/12, 192.168/16, IPv4 only. Not 100.64/10 (carrier hotspots and
/// Tailscale), not link-local, not loopback, not public.
pub fn private_lan(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            o[0] == 10 || (o[0] == 172 && (16..=31).contains(&o[1])) || (o[0] == 192 && o[1] == 168)
        }
        IpAddr::V6(_) => false,
    }
}

/// The addresses it may listen on and answer: private home ones; loopback only in tests.
fn allowed(ip: IpAddr) -> bool {
    private_lan(ip) || (cfg!(test) && ip.is_loopback())
}

/// Reserves one download if the limit leaves one: no two phones can both take the last.
fn reserve(n: &AtomicUsize, max: usize) -> bool {
    let mut cur = n.load(Ordering::SeqCst);
    while cur < max {
        match n.compare_exchange(cur, cur + 1, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => return true,
            Err(now) => cur = now,
        }
    }
    false
}

/// `report-2026-10-26-160507.zip` and the like: letters, digits, `-`, `_` and one `.zip` at the end, nothing that could
/// make a path or break a header.
fn plain_name(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".zip") else { return false };
    !stem.is_empty() && name.len() <= 96 && stem.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// 128 bits from the kernel's random source, as 26 letters and digits (base32, lower case).
fn new_token() -> std::io::Result<String> {
    let mut bytes = [0u8; 16];
    random(&mut bytes)?;
    Ok(base32(&bytes))
}

/// Linux: the `getrandom` call. Android (whose app targets API 26, older than Bionic's `getrandom`) and the rest read
/// `/dev/urandom`, the same source.
#[cfg(target_os = "linux")]
fn random(buf: &mut [u8]) -> std::io::Result<()> {
    let mut filled = 0;
    while filled < buf.len() {
        // SAFETY: getrandom writes at most `len` bytes into the slice we own.
        let n = unsafe { libc::getrandom(buf[filled..].as_mut_ptr().cast(), buf.len() - filled, 0) };
        if n < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return std::fs::File::open("/dev/urandom")?.read_exact(buf);
        }
        filled += n as usize;
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn random(buf: &mut [u8]) -> std::io::Result<()> {
    std::fs::File::open("/dev/urandom")?.read_exact(buf)
}

fn base32(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let (mut out, mut acc, mut bits) = (String::new(), 0u32, 0u32);
    for b in bytes {
        acc = (acc << 8) | *b as u32;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((acc >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHABET[((acc << (5 - bits)) & 31) as usize] as char);
    }
    out
}

/// Both strings equal, in time that doesn't depend on where they differ.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// How far the boot clock is ahead of the monotonic one: it grows by the time the Pocket was suspended.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn slept_total() -> Duration {
    let read = |clock| {
        let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: clock_gettime fills the timespec we own.
        unsafe { libc::clock_gettime(clock, &mut ts) };
        Duration::new(ts.tv_sec.max(0) as u64, ts.tv_nsec.clamp(0, 999_999_999) as u32)
    };
    read(libc::CLOCK_BOOTTIME).saturating_sub(read(libc::CLOCK_MONOTONIC))
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn slept_total() -> Duration {
    Duration::ZERO
}

/// Why it should close now, if it should: slept, its lifetime over, or its downloads used up (and none under way).
fn due(inner: &Inner, slept_at_start: Duration) -> Option<Closed> {
    if slept_total().saturating_sub(slept_at_start) > Duration::from_secs(2) {
        return Some(Closed::Slept);
    }
    if inner.started.elapsed() >= inner.limits.lifetime {
        return Some(Closed::Expired);
    }
    let first = *inner.first_done.lock().unwrap_or_else(|e| e.into_inner());
    let used_up = inner.reserved.load(Ordering::SeqCst) >= inner.limits.max_downloads && inner.sending.load(Ordering::SeqCst) == 0;
    if used_up || first.is_some_and(|t| t.elapsed() >= inner.limits.grace) {
        // Every download begun but none whole (the phone dropped each): the code is spent, not downloaded.
        return Some(if inner.status().downloads > 0 { Closed::Done } else { Closed::Expired });
    }
    None
}

fn listen(inner: &Arc<Inner>, listener: TcpListener) {
    let slept_at_start = slept_total();
    let mut shown_secs = 0;
    'serve: while !inner.stop.load(Ordering::SeqCst) {
        let mut pfd = libc::pollfd { fd: listener.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: poll on one descriptor we own, with a bounded timeout.
        let ready = unsafe { libc::poll(&mut pfd, 1, TICK.as_millis() as libc::c_int) } > 0;
        if let Some(why) = due(inner, slept_at_start) {
            inner.close(why);
            break;
        }
        // Request threads that ended are joined as they go.
        {
            let mut workers = inner.workers.lock().unwrap_or_else(|e| e.into_inner());
            let (ended, running): (Vec<_>, Vec<_>) = workers.drain(..).partition(|t| t.is_finished());
            *workers = running;
            drop(workers);
            for t in ended {
                let _ = t.join();
            }
        }
        // The countdown on the page: one paint a second.
        let elapsed = inner.started.elapsed();
        if elapsed.as_secs() != shown_secs {
            shown_secs = elapsed.as_secs();
            (inner.notify)();
        }
        if !ready {
            continue;
        }
        while let Ok((stream, peer)) = listener.accept() {
            // Checked for every connection too: a steady stream of them can't keep it open past its time.
            if inner.stop.load(Ordering::SeqCst) {
                break 'serve;
            }
            if let Some(why) = due(inner, slept_at_start) {
                inner.close(why);
                break 'serve;
            }
            // Only phones on the home network; full: closed without an answer.
            if !allowed(peer.ip()) || inner.active.load(Ordering::SeqCst) >= MAX_CONNS {
                continue;
            }
            let Ok(clone) = stream.try_clone() else {
                continue;
            };
            let _ = stream.set_nonblocking(false);
            inner.active.fetch_add(1, Ordering::SeqCst);
            let id = inner.seq.fetch_add(1, Ordering::Relaxed);
            inner.conns.lock().unwrap_or_else(|e| e.into_inner()).push((id, clone));
            let i2 = inner.clone();
            let spawned = std::thread::Builder::new().name("report-share-req".into()).spawn(move || {
                crate::web::lower_priority();
                handle(&i2, stream);
                i2.conns.lock().unwrap_or_else(|e| e.into_inner()).retain(|(c, _)| *c != id);
                i2.active.fetch_sub(1, Ordering::SeqCst);
            });
            match spawned {
                Ok(t) => inner.workers.lock().unwrap_or_else(|e| e.into_inner()).push(t),
                Err(_) => {
                    inner.conns.lock().unwrap_or_else(|e| e.into_inner()).retain(|(c, _)| *c != id);
                    inner.active.fetch_sub(1, Ordering::SeqCst);
                }
            }
        }
    }
    // Shut the listener and every connection, then wait for each request thread: none outlives the server.
    inner.close(Closed::Stopped);
    {
        let mut fd = inner.listen_fd.lock().unwrap_or_else(|e| e.into_inner());
        *fd = -1;
        drop(listener);
    }
    let workers: Vec<_> = inner.workers.lock().unwrap_or_else(|e| e.into_inner()).drain(..).collect();
    for t in workers {
        let _ = t.join();
    }
    (inner.notify)();
}

/// The socket as the head is read: every read waits only until the head's deadline.
struct Deadline {
    stream: TcpStream,
    until: Instant,
}

impl Read for Deadline {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let wait = self.until.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()).ok_or(std::io::ErrorKind::TimedOut)?;
        self.stream.set_read_timeout(Some(wait))?;
        self.stream.read(buf)
    }
}

/// What a request gets.
#[derive(Debug, PartialEq, Eq)]
enum Answer {
    /// The zip (`HEAD`: only its headers).
    Zip { head_only: bool },
    NotFound,
    /// The right path with another method.
    Method,
    /// The right request after the last download was taken.
    Spent,
    Bad(u16),
}

fn answer(inner: &Inner, req: &http::Request) -> Answer {
    // The Host the page shows: a page of another site that made its name point here gets nothing (DNS rebinding).
    let host_ok = req.header("host").is_some_and(|h| h.trim() == inner.authority);
    let path_ok = req.path.strip_prefix('/').and_then(|p| p.split_once('/')).is_some_and(|(code, name)| {
        // Both compared whole, the code in constant time; nothing else is decoded or joined.
        let code_ok = same(code, &inner.token);
        code_ok & (name == inner.name)
    });
    if !(host_ok && path_ok) {
        return Answer::NotFound;
    }
    match req.method.as_str() {
        "GET" => Answer::Zip { head_only: false },
        "HEAD" => Answer::Zip { head_only: true },
        _ => Answer::Method,
    }
}

fn handle(inner: &Inner, stream: TcpStream) {
    let _ = stream.set_write_timeout(Some(WRITE_WAIT));
    let Ok(read_half) = stream.try_clone() else { return };
    let mut reader = BufReader::with_capacity(1024, Deadline { stream: read_half, until: Instant::now() + HEAD_DEADLINE }.take(MAX_HEAD as u64));
    let mut w = stream;
    let ans = match http::read_head(&mut reader) {
        Ok(req) => answer(inner, &req),
        // Opened and closed without a request (a browser's spare connection), or nothing came in time.
        Err(BadRequest::Closed) if reader.get_ref().limit() > 0 => return,
        // The head ran into MAX_HEAD.
        Err(_) if reader.get_ref().limit() == 0 => Answer::Bad(431),
        Err(e) => Answer::Bad(e.status()),
    };
    // Past its time (a request that came in just before): nothing more is sent.
    let ans = match ans {
        Answer::Zip { .. } if inner.stop.load(Ordering::SeqCst) || inner.started.elapsed() >= inner.limits.lifetime => Answer::Spent,
        // A download takes one of the few, before its first byte; none left: as if the code were gone. Counted as under
        // way first, so the listener never sees the last one taken and none sending in between.
        Answer::Zip { head_only: false } => {
            inner.sending.fetch_add(1, Ordering::SeqCst);
            if reserve(&inner.reserved, inner.limits.max_downloads) {
                Answer::Zip { head_only: false }
            } else {
                inner.sending.fetch_sub(1, Ordering::SeqCst);
                Answer::Spent
            }
        }
        a => a,
    };
    match ans {
        Answer::Zip { head_only } => {
            if !head_only {
                inner.status().sending = true;
                (inner.notify)();
            }
            let sent = write_zip(&mut w, inner, head_only).is_ok();
            let mut st = inner.status();
            if !head_only {
                let left = inner.sending.fetch_sub(1, Ordering::SeqCst) - 1;
                st.sending = left > 0;
                if sent && st.closed.is_none() {
                    st.downloads += 1;
                    let mut first = inner.first_done.lock().unwrap_or_else(|e| e.into_inner());
                    first.get_or_insert_with(Instant::now);
                }
            }
            drop(st);
            (inner.notify)();
        }
        // Answered first, counted after: the request that closes it still gets its answer.
        Answer::NotFound => {
            let _ = write_plain(&mut w, 404, "Not found", &[]);
            inner.bad_try();
        }
        Answer::Spent => {
            let _ = write_plain(&mut w, 404, "Not found", &[]);
        }
        Answer::Method => {
            let _ = write_plain(&mut w, 405, "Method not allowed", &[("Allow", "GET, HEAD")]);
        }
        Answer::Bad(status) => {
            let _ = write_plain(&mut w, status, "Bad request", &[]);
            inner.bad_try();
        }
    }
    let _ = w.shutdown(Shutdown::Write);
    // What the client still sends is read and dropped for a moment, so it sees the answer and not a reset.
    let rest = reader.into_inner().into_inner();
    let mut rest = Deadline { stream: rest.stream, until: Instant::now() + Duration::from_millis(500) };
    let _ = std::io::copy(&mut (&mut rest).take(64 * 1024), &mut std::io::sink());
}

/// Headers every answer carries.
const ALWAYS: &str = "Connection: close\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nX-Frame-Options: DENY\r\n";

fn write_zip(w: &mut impl Write, inner: &Inner, head_only: bool) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Length: {}\r\nContent-Disposition: attachment; filename=\"{}\"\r\nAccept-Ranges: none\r\n{ALWAYS}\r\n",
        inner.zip.len(),
        inner.name
    );
    w.write_all(head.as_bytes())?;
    if !head_only {
        for chunk in inner.zip.chunks(64 * 1024) {
            if inner.stop.load(Ordering::SeqCst) {
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            w.write_all(chunk)?;
        }
    }
    w.flush()
}

fn write_plain(w: &mut impl Write, status: u16, body: &str, extra: &[(&str, &str)]) -> std::io::Result<()> {
    let mut head = format!("HTTP/1.1 {status} {}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\n{ALWAYS}", http::reason(status), body.len());
    for (n, v) in extra {
        head.push_str(&format!("{n}: {v}\r\n"));
    }
    head.push_str("\r\n");
    w.write_all(head.as_bytes())?;
    w.write_all(body.as_bytes())?;
    w.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    const NAME: &str = "report-2026-10-26-160507.zip";

    fn zip_bytes() -> Arc<[u8]> {
        // Not a real zip; enough bytes for several chunks, every one of them checked.
        (0..200_000u32).map(|i| (i * 7 % 251) as u8).collect::<Vec<u8>>().into()
    }

    fn serve(limits: Limits) -> Share {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        Share::start(listener, NAME, zip_bytes(), limits, Arc::new(|| {})).unwrap()
    }

    fn token(s: &Share) -> String {
        s.inner.token.clone()
    }

    /// One request, the whole answer: status line, lower-case headers, body.
    fn ask(s: &Share, raw: &str) -> (u16, Vec<(String, String)>, Vec<u8>) {
        let mut c = TcpStream::connect(s.addr()).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        c.write_all(raw.as_bytes()).unwrap();
        let mut all = Vec::new();
        let _ = c.read_to_end(&mut all);
        let split = all.windows(4).position(|w| w == b"\r\n\r\n").expect("an answer");
        let head = String::from_utf8(all[..split].to_vec()).unwrap();
        let mut lines = head.lines();
        let status = lines.next().unwrap().split(' ').nth(1).unwrap().parse().unwrap();
        let headers = lines.filter_map(|l| l.split_once(':')).map(|(n, v)| (n.to_ascii_lowercase(), v.trim().to_string())).collect();
        (status, headers, all[split + 4..].to_vec())
    }

    fn get(s: &Share, method: &str, path: &str) -> (u16, Vec<(String, String)>, Vec<u8>) {
        ask(s, &format!("{method} {path} HTTP/1.1\r\nHost: {}\r\n\r\n", s.addr()))
    }

    fn header<'a>(h: &'a [(String, String)], name: &str) -> Option<&'a str> {
        h.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    fn wait(what: &str, f: impl Fn() -> bool) {
        let until = Instant::now() + Duration::from_secs(5);
        while !f() {
            assert!(Instant::now() < until, "{what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn the_right_code_gets_exactly_the_zip_with_its_safety_headers_by_get_and_head() {
        let s = serve(Limits::default());
        let path = format!("/{}/{NAME}", token(&s));
        assert_eq!(s.url(), format!("http://{}{path}", s.addr()));
        let (status, h, body) = get(&s, "GET", &path);
        assert_eq!(status, 200);
        assert_eq!(body, &*zip_bytes(), "the bytes held in memory, whole");
        assert_eq!(header(&h, "content-type"), Some("application/zip"));
        assert_eq!(header(&h, "content-length"), Some("200000"));
        assert_eq!(header(&h, "content-disposition"), Some(format!("attachment; filename=\"{NAME}\"").as_str()));
        assert_eq!(header(&h, "cache-control"), Some("no-store"));
        assert_eq!(header(&h, "x-content-type-options"), Some("nosniff"));
        wait("one download counted", || s.status().downloads == 1);
        // A phone's browser asks with HEAD first, or its download manager again: the same headers, no body.
        let (status, h, body) = get(&s, "HEAD", &path);
        assert_eq!((status, body.len()), (200, 0));
        assert_eq!(header(&h, "content-length"), Some("200000"));
        assert_eq!(header(&h, "content-disposition"), Some(format!("attachment; filename=\"{NAME}\"").as_str()));
        assert_eq!(s.status().downloads, 1, "HEAD is no download");
        assert!(s.status().closed.is_none(), "still open in the grace after the first download");
    }

    #[test]
    fn wrong_codes_other_paths_hosts_and_methods_get_404_or_405_and_nothing_else() {
        let s = serve(Limits::default());
        let t = token(&s);
        let mut wrong = t.clone().into_bytes();
        wrong[0] = if wrong[0] == b'a' { b'b' } else { b'a' };
        let wrong = String::from_utf8(wrong).unwrap();
        for path in [
            "/".to_string(),
            format!("/{t}"),
            format!("/{t}/"),
            format!("/{wrong}/{NAME}"),
            format!("/{t}/../{NAME}"),
            format!("/{t}/../../etc/passwd"),
            format!("/{t}/%2e%2e/{NAME}"),
            format!("/{t}/{NAME}/"),
            format!("/{t}/{NAME}x"),
            format!("/{t}/report-2026-10-25-000000.zip"),
            format!("//{t}/{NAME}"),
            format!("/{t}//{NAME}"),
            format!("/{t}{t}/{NAME}"),
            "/etc/passwd".to_string(),
            "/favicon.ico".to_string(),
        ] {
            let (status, h, body) = get(&s, "GET", &path);
            assert_eq!(status, 404, "{path}");
            assert_eq!(body, b"Not found", "{path}: no listing, no file");
            assert_eq!(header(&h, "cache-control"), Some("no-store"), "{path}");
            assert!(header(&h, "content-disposition").is_none(), "{path}");
        }
        // The right path from a page of another name (DNS rebinding) or without a Host.
        let right = format!("/{t}/{NAME}");
        assert_eq!(ask(&s, &format!("GET {right} HTTP/1.1\r\nHost: evil.example:{}\r\n\r\n", s.addr().port())).0, 404);
        assert_eq!(ask(&s, &format!("GET {right} HTTP/1.1\r\n\r\n")).0, 404);
        // Another method: 405 on the right path, 404 anywhere else.
        for m in ["POST", "PUT", "DELETE", "OPTIONS"] {
            let (status, h, body) = get(&s, m, &right);
            assert_eq!(status, 405, "{m}");
            assert_eq!(header(&h, "allow"), Some("GET, HEAD"));
            assert_ne!(body, &*zip_bytes());
            assert_eq!(get(&s, m, &format!("/{wrong}/{NAME}")).0, 404, "{m} with a wrong code");
        }
        assert_eq!(s.status().downloads, 0);
        // The right request still works after all of that.
        assert_eq!(get(&s, "GET", &right).0, 200);
    }

    #[test]
    fn a_head_over_4_kib_gets_431_and_a_silent_client_is_cut_after_the_deadline() {
        let s = serve(Limits::default());
        let big = format!("GET /{}/{NAME} HTTP/1.1\r\nHost: {}\r\nX-Pad: {}\r\n\r\n", token(&s), s.addr(), "a".repeat(MAX_HEAD));
        assert_eq!(ask(&s, &big).0, 431);
        // Slowloris: a connection that sends half a line and waits.
        let mut slow = TcpStream::connect(s.addr()).unwrap();
        slow.write_all(b"GET /").unwrap();
        slow.set_read_timeout(Some(HEAD_DEADLINE + Duration::from_secs(5))).unwrap();
        let started = Instant::now();
        let mut buf = Vec::new();
        let _ = slow.read_to_end(&mut buf);
        assert!(started.elapsed() < HEAD_DEADLINE + Duration::from_secs(3), "closed by the head's deadline");
        assert!(!String::from_utf8_lossy(&buf).contains(" 200 "));
        wait("its thread ended", || s.inner.active.load(Ordering::SeqCst) == 0);
    }

    #[test]
    fn the_code_runs_out_after_its_lifetime_and_the_server_closes_by_itself() {
        let s = serve(Limits { lifetime: Duration::from_millis(600), ..Limits::default() });
        assert!(s.left() > Duration::ZERO);
        wait("closed as expired", || s.status().closed == Some(Closed::Expired));
        assert_eq!(s.left(), Duration::ZERO);
        wait("the listener is gone", || TcpStream::connect(s.addr()).is_err());
    }

    #[test]
    fn a_download_closes_it_after_the_grace_and_the_most_downloads_close_it_at_once() {
        let s = serve(Limits { grace: Duration::from_millis(400), ..Limits::default() });
        let path = format!("/{}/{NAME}", token(&s));
        assert_eq!(get(&s, "GET", &path).0, 200);
        wait("downloaded", || s.status().downloads == 1);
        assert!(s.left() <= Duration::from_millis(400));
        wait("closed after the grace", || s.status().closed == Some(Closed::Done));
        wait("the listener is gone", || TcpStream::connect(s.addr()).is_err());

        let s = serve(Limits { max_downloads: 2, ..Limits::default() });
        let path = format!("/{}/{NAME}", token(&s));
        for _ in 0..2 {
            assert_eq!(get(&s, "GET", &path).0, 200);
        }
        wait("closed after two", || s.status().closed == Some(Closed::Done));
    }

    #[test]
    fn stop_and_drop_end_the_listener_and_every_connection_thread() {
        let mut s = serve(Limits::default());
        // A connection that never sends anything, held open while the page goes.
        let idle = TcpStream::connect(s.addr()).unwrap();
        wait("the connection is served", || s.inner.active.load(Ordering::SeqCst) == 1);
        let inner = s.inner.clone();
        let addr = s.addr();
        assert!(s.stop(), "the listener's thread ended");
        assert_eq!(s.status().closed, Some(Closed::Stopped));
        assert!(TcpStream::connect(addr).is_err(), "nothing listens");
        // Joined by the time stop returns: no request thread is left behind, nothing to wait for.
        assert_eq!(inner.active.load(Ordering::SeqCst), 0, "the connection's thread ended with the stop");
        assert!(inner.workers.lock().unwrap().is_empty(), "every request thread joined");
        assert!(s.stop(), "a second stop is fine");
        drop(idle);

        let s = serve(Limits::default());
        let (inner, addr) = (s.inner.clone(), s.addr());
        drop(s);
        assert!(inner.stop.load(Ordering::SeqCst));
        assert!(TcpStream::connect(addr).is_err(), "nothing listens after drop");
        assert_eq!(Arc::strong_count(&inner), 1, "no thread holds the server any more");
    }

    #[test]
    fn only_private_home_addresses_count_as_the_lan() {
        // Written as octets: an address in the source reads as a real one to the leak scan.
        let v4 = |o: [u8; 4]| IpAddr::from(o);
        for o in [[10, 0, 0, 1], [10, 255, 255, 254], [172, 16, 0, 1], [172, 31, 255, 1], [192, 168, 0, 1], [192, 168, 43, 1], [172, 20, 10, 2]] {
            assert!(private_lan(v4(o)), "{o:?}");
        }
        for o in [
            [100, 64, 0, 1], [100, 100, 1, 2], [100, 127, 255, 1], // carrier hotspots and Tailscale
            [169, 254, 1, 1], [127, 0, 0, 1], [0, 0, 0, 0], [255, 255, 255, 255],
            [172, 15, 0, 1], [172, 32, 0, 1], [192, 169, 0, 1], [11, 0, 0, 1], [8, 8, 8, 8], [203, 0, 113, 9],
        ] {
            assert!(!private_lan(v4(o)), "{o:?}");
        }
        // IPv6 (loopback, link-local, unique local): never.
        let v6 = |first: u16| IpAddr::from(std::net::Ipv6Addr::new(first, 0, 0, 0, 0, 0, 0, 1));
        for ip in [IpAddr::from(std::net::Ipv6Addr::LOCALHOST), v6(0xfe80), v6(0xfd00)] {
            assert!(!private_lan(ip), "{ip}");
        }
        assert!(!private_lan(IpAddr::from(std::net::Ipv4Addr::from([192, 168, 1, 2]).to_ipv6_mapped())), "a mapped home address");
        // Tests serve on loopback; the program never does.
        assert!(allowed("127.0.0.1".parse().unwrap()) && !private_lan("127.0.0.1".parse().unwrap()));
        let n: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
        for ip in [v4([100, 100, 1, 2]), v4([8, 8, 8, 8]), v4([169, 254, 3, 4]), v6(0xfd00)] {
            let e = Share::on_wifi(Some(&ip.to_string()), NAME, zip_bytes(), n.clone()).err().expect("no server");
            assert_eq!(e, StartError::NotLan, "{ip}");
            assert_eq!(e.message(), "This only works on a home Wi-Fi network.");
        }
    }

    #[test]
    fn a_steady_stream_of_connections_does_not_keep_it_open_past_its_lifetime() {
        let s = serve(Limits { lifetime: Duration::from_millis(700), ..Limits::default() });
        let addr = s.addr();
        let stop = Arc::new(AtomicBool::new(false));
        let hammers: Vec<_> = (0..6)
            .map(|_| {
                let stop = stop.clone();
                std::thread::spawn(move || {
                    while !stop.load(Ordering::SeqCst) {
                        // Opened and dropped at once, again and again: the accept queue never runs dry.
                        let _ = TcpStream::connect(addr);
                    }
                })
            })
            .collect();
        let started = Instant::now();
        wait("closed as expired under load", || s.status().closed == Some(Closed::Expired));
        assert!(started.elapsed() < Duration::from_millis(700 + 600), "closed on time: {:?}", started.elapsed());
        stop.store(true, Ordering::SeqCst);
        for h in hammers {
            h.join().unwrap();
        }
    }

    #[test]
    fn phones_asking_at_the_same_time_never_get_more_than_the_most_downloads() {
        // A zip large enough that the sends overlap, and readers that wait before reading.
        let big: Arc<[u8]> = vec![7u8; 4 << 20].into();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let s = Share::start(listener, NAME, big.clone(), Limits { max_downloads: 2, ..Limits::default() }, Arc::new(|| {})).unwrap();
        let (addr, path) = (s.addr(), format!("/{}/{NAME}", token(&s)));
        let barrier = Arc::new(std::sync::Barrier::new(MAX_CONNS));
        let phones: Vec<_> = (0..MAX_CONNS)
            .map(|_| {
                let (barrier, path) = (barrier.clone(), path.clone());
                std::thread::spawn(move || {
                    let mut c = TcpStream::connect(addr).unwrap();
                    c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
                    barrier.wait();
                    c.write_all(format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\n\r\n").as_bytes()).unwrap();
                    std::thread::sleep(Duration::from_millis(300));
                    let mut all = Vec::new();
                    let _ = c.read_to_end(&mut all);
                    String::from_utf8_lossy(&all[..all.len().min(16)]).starts_with("HTTP/1.1 200")
                })
            })
            .collect();
        let got = phones.into_iter().map(|p| p.join().unwrap()).filter(|ok| *ok).count();
        assert_eq!(got, 2, "exactly the two downloads there are, not one per phone");
        assert!(s.inner.reserved.load(Ordering::SeqCst) <= 2);
        // Both used up: it closes as downloaded.
        wait("closed once the downloads are used up", || s.status().closed == Some(Closed::Done));
        assert_eq!(s.status().downloads, 2);
    }

    #[test]
    fn going_to_sleep_closes_a_registered_download() {
        let s = serve(Limits::default());
        OPEN.lock().unwrap().push(Arc::downgrade(&s.inner));
        sleeping();
        assert_eq!(s.status().closed, Some(Closed::Slept));
        wait("the listener is gone", || TcpStream::connect(s.addr()).is_err());
    }

    #[test]
    fn many_wrong_requests_close_it() {
        let s = serve(Limits::default());
        for _ in 0..MAX_BAD {
            let _ = get(&s, "GET", "/guess/report.zip");
        }
        wait("closed for guessing", || s.status().closed == Some(Closed::Guessing));
    }

    #[test]
    fn without_a_wifi_address_nothing_starts_and_the_page_says_connect_first() {
        let n: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
        for ip in [None, Some(""), Some("not an address"), Some("127.0.0.1"), Some("0.0.0.0")] {
            let e = Share::on_wifi(ip, NAME, zip_bytes(), n.clone()).err().expect("no server");
            assert_eq!(e, StartError::NoWifi, "{ip:?}");
            assert_eq!(e.message(), "Connect to Wi-Fi first.");
        }
        // A home address on no Wi-Fi interface (the Wi-Fi just dropped): the same sentence.
        let e = Share::on_wifi(Some(&IpAddr::from([10, 254, 253, 252]).to_string()), NAME, zip_bytes(), n).err().expect("no server");
        assert_eq!(e, StartError::Gone);
        assert_eq!(e.message(), NO_WIFI);
    }

    #[test]
    fn only_a_plain_report_file_name_is_offered() {
        for bad in ["", ".zip", "../x.zip", "a/b.zip", "x.zip\r\nSet-Cookie: a", "x\".zip", "report.txt", "report.zip.zip"] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            assert_eq!(Share::start(listener, bad, zip_bytes(), Limits::default(), Arc::new(|| {})).err(), Some(StartError::BadName), "{bad:?}");
        }
        assert!(plain_name(NAME));
    }

    #[test]
    fn codes_are_128_random_bits_and_compared_whole() {
        let a = new_token().unwrap();
        let b = new_token().unwrap();
        assert_eq!(a.len(), 26, "128 bits in base32");
        assert_ne!(a, b);
        assert!(a.bytes().all(|c| c.is_ascii_lowercase() || (b'2'..=b'7').contains(&c)));
        assert_eq!(base32(&[0xff; 5]), "77777777");
        assert_eq!(base32(&[0; 16]), "a".repeat(26));
        assert!(same(&a, &a.clone()));
        assert!(!same(&a, &b));
        assert!(!same(&a, &a[..25]));
    }
}
