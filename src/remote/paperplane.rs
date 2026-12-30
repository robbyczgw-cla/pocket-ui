//! Remote access (SSH) on PaperPlaneOS. The system's server lets nobody in unless pocket-ui opened it on the device, for this
//! session and with a password made for it. The files that say so are in RAM; the head of
//! `deploy/paperplane/image/ssh/session.c` describes them, and the server checks them again at every login. Nothing here
//! knows the system's own password, and nothing of it reaches a log, an argument, the environment or the card.
//!
//! [`Place`] is the files and the system's `ppssh`, [`Page`] what Settings shows of it. Only a thread touches the first.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use zeroize::Zeroizing;

use crate::control::ipc;
use crate::fsutil::FlockGuard;
use crate::gfx::Canvas;
use crate::pad::Button;
use crate::palette::*;
use crate::proc;
use crate::text::{Face, Text};

const PASSWORD_LEN: usize = 26;
const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
/// How far ahead an opening that is not confirmed yet runs out, in seconds. The server takes 60 at most; [`Limits`] need less.
const UNCONFIRMED: u64 = 45;

/// What stands in the way. Only these words reach the page or the log, never what a helper said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The image has no server that checks the session.
    Unavailable,
    /// The system names the session that may open SSH after the first picture.
    NotReady,
    NoNetwork,
    /// The screen bridge doesn't keep the password out of screenshots.
    Screen,
    Busy,
    Start,
    /// The server has ended, but the saved choice still says on.
    NotSaved,
    /// It may still be open.
    StillOpen,
    Unreadable,
}

impl Fault {
    fn text(self) -> &'static str {
        match self {
            Fault::Unavailable => "Remote access isn't available on this system.",
            Fault::NotReady => "The system is still starting. Try again in a moment.",
            Fault::NoNetwork => "Connect to Wi-Fi first.",
            Fault::Screen => "Screenshots can't be blocked right now. Try again in a moment.",
            Fault::Busy => "Remote access is busy. Try again in a moment.",
            Fault::Start => "Remote access didn't start. It is off again.",
            Fault::NotSaved => "The server has stopped, but the setting wasn't saved. Check the card, then turn it off again.",
            Fault::StillOpen => "Turning it off isn't confirmed. Restart the Pocket to be sure.",
            Fault::Unreadable => "Couldn't read the state of remote access.",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Off,
    /// Open for this session, but without Wi-Fi the system stops the server. It starts again with the network.
    Waiting,
    On,
    /// Something of an opening is left that has to be turned off, or nothing says that it isn't.
    Failed,
    /// There is nothing here to switch yet.
    Unknown,
}

impl State {
    /// The value of the row in Settings.
    pub fn label(self) -> &'static str {
        match self {
            State::Off => "Off",
            State::Waiting => "Waiting",
            State::On => "On",
            State::Failed | State::Unknown => "Unknown",
        }
    }
}

/// One look at everything together: never the state of one moment with the address of another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    pub state: State,
    ip: Option<String>,
    fault: Option<Fault>,
}

/// Who may open SSH: the session's start script, by process and start time.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Owner {
    boot: String,
    pid: i32,
    start: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Opening {
    by: Owner,
    nonce: String,
    dev: u64,
    ino: u64,
    until: u64,
}

impl Owner {
    fn line(&self) -> String {
        format!("1 {} {} {}\n", self.boot, self.pid, self.start)
    }

    fn read(text: &str) -> Option<Owner> {
        let mut f = text.strip_suffix('\n')?.split(' ').skip(1);
        let owner = Owner { boot: f.next()?.into(), pid: f.next()?.parse().ok()?, start: f.next()?.parse().ok()? };
        // Only the one spelling of a line is valid.
        (owner.line() == text && owner.pid > 0).then_some(owner)
    }
}

impl Opening {
    fn line(&self) -> String {
        format!("{} {} {} {} {}\n", self.by.line().trim_end(), self.nonce, self.dev, self.ino, self.until)
    }

    fn read(text: &str) -> Option<Opening> {
        let words: Vec<&str> = text.strip_suffix('\n')?.split(' ').collect();
        let [_, _, _, _, nonce, dev, ino, until] = words[..] else { return None };
        let by = Owner::read(&format!("{}\n", words[..4].join(" ")))?;
        let o = Opening { by, nonce: nonce.into(), dev: dev.parse().ok()?, ino: ino.parse().ok()?, until: until.parse().ok()? };
        (o.line() == text && is_nonce(nonce)).then_some(o)
    }
}

/// What the server says of itself once it listens.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Serving {
    nonce: String,
    pid: i32,
    start: u64,
}

impl Serving {
    fn line(&self) -> String {
        format!("1 {} {} {}\n", self.nonce, self.pid, self.start)
    }

    fn read(text: &str) -> Option<Serving> {
        let words: Vec<&str> = text.strip_suffix('\n')?.split(' ').collect();
        let [_, nonce, pid, start] = words[..] else { return None };
        let s = Serving { nonce: nonce.into(), pid: pid.parse().ok()?, start: start.parse().ok()? };
        (s.line() == text && is_nonce(nonce) && s.pid > 0).then_some(s)
    }
}

fn is_nonce(word: &str) -> bool {
    word.len() == 32 && word.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// What `ppssh status` says that counts here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Told {
    /// The saved choice.
    enabled: bool,
    failed: bool,
}

impl Told {
    /// Every key once and only known words. The program ends with 0 whatever happened, so the words are all there is.
    fn read(out: &[u8]) -> Option<Told> {
        let text = std::str::from_utf8(out).ok().filter(|t| t.len() <= 1024 && t.is_ascii() && t.ends_with('\n'))?;
        let (mut enabled, mut state, mut seen) = (None, None, Vec::new());
        for line in text.lines() {
            let (key, value) = line.split_once('=')?;
            if seen.contains(&key) {
                return None;
            }
            seen.push(key);
            match (key, value) {
                ("enabled", "0" | "1") => enabled = Some(value == "1"),
                ("state", "on" | "off" | "failed") => state = Some(value == "failed"),
                ("pid", v) if v.parse::<i32>().is_ok_and(|p| p > 1) => {}
                ("error", v) if !v.is_empty() => {}
                _ => return None,
            }
        }
        Some(Told { enabled: enabled?, failed: state? })
    }
}

/// How long each step may take. Together less than [`UNCONFIRMED`].
struct Limits {
    control: Duration,
    status: Duration,
    change: Duration,
    /// For the server to say that it listens, once `on` has returned.
    listen: Duration,
    /// For it to end by itself after its opening is gone; it looks every second.
    end: Duration,
}

const LIMITS: Limits = Limits {
    control: Duration::from_secs(2),
    status: Duration::from_secs(2),
    change: Duration::from_secs(8),
    listen: Duration::from_secs(8),
    end: Duration::from_secs(3),
};

/// The system's files and its helper, below `/`; the tests have a tree of their own.
struct Place {
    root: PathBuf,
    /// Whose files count.
    owner: u32,
    /// The folder has to be in RAM.
    ram: bool,
    limits: Limits,
}

impl Place {
    fn here() -> Place {
        Place { root: "/".into(), owner: 0, ram: true, limits: LIMITS }
    }

    /// Whether this image has the server that checks the session. An older one has another, which would take the system's password.
    fn available(&self) -> bool {
        let runs = |p: &str| fs::metadata(self.root.join(p)).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
        fs::read(self.root.join("usr/lib/pocket-ui/gate/ssh-v1")).is_ok_and(|mark| mark == b"1\n")
            && self.root.join("etc/ppwifi/device.conf").is_file()
            && ["lib/paperplane/ppssh", "usr/lib/pocket-ui/gate/dropbear", "usr/lib/pocket-ui/gate/ssh-session"].iter().all(|p| runs(p))
    }

    /// The folder of the session's files. Nobody but root may have had a hand in it or in the ones above.
    fn folder(&self) -> io::Result<PathBuf> {
        let no = || io::Error::from(io::ErrorKind::PermissionDenied);
        let mut at = self.root.join("run");
        for name in ["", "pocket-ui", "gate", "ssh"] {
            if !name.is_empty() {
                at.push(name);
            }
            let m = fs::symlink_metadata(&at)?;
            if !m.is_dir() || m.uid() != self.owner || m.mode() & 0o022 != 0 || (name == "ssh" && m.mode() & 0o7777 != 0o700) {
                return Err(no());
            }
        }
        if self.ram {
            let path = std::ffi::CString::new(at.as_os_str().as_encoded_bytes()).map_err(|_| no())?;
            // SAFETY: a zeroed statfs is valid, and statfs(2) only writes into it.
            let kind = unsafe {
                let mut fs: libc::statfs = std::mem::zeroed();
                (libc::statfs(path.as_ptr(), &mut fs) == 0).then_some(fs.f_type)
            };
            if kind.is_none_or(|k| k as i64 != libc::TMPFS_MAGIC as i64) {
                return Err(no());
            }
        }
        Ok(at)
    }

    fn ours(&self, m: &fs::Metadata) -> bool {
        m.is_file() && m.uid() == self.owner && m.mode() & 0o7777 == 0o600 && m.nlink() == 1
    }

    /// A small file of the folder, and which file it is.
    fn read(&self, dir: &Path, name: &str) -> Option<(Zeroizing<String>, fs::Metadata)> {
        let mut f = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(dir.join(name)).ok()?;
        let m = f.metadata().ok().filter(|m| self.ours(m) && m.len() < 256)?;
        let mut text = Zeroizing::new(String::with_capacity(256));
        (&mut f).take(256).read_to_string(&mut text).ok()?;
        Some((text, m))
    }

    fn write(&self, dir: &Path, name: &str, text: &str) -> io::Result<fs::Metadata> {
        let new = dir.join(format!("{name}.new"));
        let _ = fs::remove_file(&new);
        let written = (|| {
            let mut f = OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(&new)?;
            f.set_permissions(fs::Permissions::from_mode(0o600))?;
            f.write_all(text.as_bytes())?;
            fs::rename(&new, dir.join(name))?;
            f.metadata()
        })();
        if written.is_err() {
            let _ = fs::remove_file(&new);
        }
        written
    }

    /// One of the two lock files, locked. Dropping it lets go.
    fn lock(&self, dir: &Path, name: &str, within: Duration) -> Option<FlockGuard> {
        let f = OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(dir.join(name)).ok()?;
        f.metadata().ok().filter(|m| self.ours(m))?;
        let end = Instant::now() + within;
        FlockGuard::poll(f, Duration::from_millis(20), || Instant::now() >= end).ok()?
    }

    /// No server and no connection is left: they hold `lock` as long as one of them lives. `within` is never zero: the
    /// system's own tool looks the same way and holds it for a moment.
    fn idle(&self, dir: &Path, within: Duration) -> bool {
        !dir.join("lock").exists() || self.lock(dir, "lock", within).is_some()
    }

    /// The session that may open SSH, when it is the one pocket-ui runs in.
    fn session(&self, dir: &Path) -> Option<Owner> {
        let owner = Owner::read(&self.read(dir, "session")?.0)?;
        (alive(&owner) && is_above_me(owner.pid)).then_some(owner)
    }

    fn opening(&self, dir: &Path) -> Option<Opening> {
        let o = Opening::read(&self.read(dir, "open")?.0)?;
        let now = now_secs();
        (self.session(dir)? == o.by && (o.until == 0 || (o.until >= now && o.until - now <= 60))).then_some(o)
    }

    /// Whether the server of this opening runs. It says so itself once it listens.
    fn serves(&self, dir: &Path, o: &Opening) -> bool {
        let server = self.read(dir, "server").and_then(|(text, _)| Serving::read(&text));
        server.is_some_and(|s| s.nonce == o.nonce && process(s.pid).is_some_and(|p| p.1 == s.start))
    }

    /// The system's helper with one word. It gets nothing of our environment.
    fn ppssh(&self, word: &'static str) -> Command {
        let mut cmd = Command::new(self.root.join("lib/paperplane/ppssh"));
        cmd.arg(word).env_clear().env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin").env("LC_ALL", "C").current_dir("/");
        cmd
    }

    fn change(&self, word: &'static str) {
        let _ = proc::status_with_timeout(&mut self.ppssh(word), self.limits.change);
    }

    fn told(&self) -> Option<Told> {
        let out = proc::run_with_timeout(&mut self.ppssh("status"), self.limits.status).ok()?;
        out.status.success().then(|| Told::read(&out.stdout))?
    }

    fn look(&self, ip: Option<String>) -> Seen {
        let seen = |state, fault| Seen { state, ip: ip.clone(), fault };
        if !self.available() {
            return seen(State::Unknown, Some(Fault::Unavailable));
        }
        // Without the helper's word an opening may stand, and off works without it (`close`).
        let Some(told) = self.told() else { return seen(State::Failed, Some(Fault::Unreadable)) };
        let dir = match self.folder() {
            Ok(dir) => dir,
            // Nothing was opened since the start of the system.
            Err(e) if e.kind() == io::ErrorKind::NotFound && !told.enabled => return seen(State::Off, None),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return seen(State::Unknown, Some(Fault::NotReady)),
            Err(_) => return seen(State::Failed, Some(Fault::Unreadable)),
        };
        match self.opening(&dir) {
            Some(o) if o.until == 0 && told.enabled => {
                if self.serves(&dir, &o) {
                    seen(State::On, None)
                } else if told.failed && ip.is_some() {
                    seen(State::Failed, Some(Fault::StillOpen))
                } else {
                    seen(State::Waiting, None)
                }
            }
            None if !dir.join("open").exists() && self.idle(&dir, GLIMPSE) => {
                if told.enabled { seen(State::Failed, Some(Fault::NotSaved)) } else { seen(State::Off, None) }
            }
            _ => seen(State::Failed, Some(Fault::StillOpen)),
        }
    }

    /// Opens SSH for this session. `wanted`: the page that asked is still there. `screen`: the password can be kept out of
    /// screenshots. Whatever goes wrong, it is closed again before this returns, or the error says what is not.
    fn turn_on(&self, online: bool, wanted: &dyn Fn() -> bool, screen: &dyn Fn() -> bool) -> Result<(), Fault> {
        if !self.available() {
            return Err(Fault::Unavailable);
        }
        if !online {
            return Err(Fault::NoNetwork);
        }
        let dir = self.folder().map_err(|_| Fault::NotReady)?;
        if !dir.join("control.lock").exists() {
            return Err(Fault::NotReady);
        }
        let _control = self.lock(&dir, "control.lock", self.limits.control).ok_or(Fault::Busy)?;
        let me = self.session(&dir).ok_or(Fault::NotReady)?;
        if self.opening(&dir).is_some_and(|o| o.until == 0 && self.serves(&dir, &o)) {
            return Ok(());
        }
        // What an earlier opening left is turned off first, so that nobody comes in with an older password.
        if dir.join("open").exists() || !self.idle(&dir, GLIMPSE) {
            return Err(Fault::StillOpen);
        }
        if !screen() {
            return Err(Fault::Screen);
        }
        if !wanted() {
            return Err(Fault::Start);
        }
        self.open(&dir, me, wanted).map_err(|()| self.close(&dir).err().unwrap_or(Fault::Start))
    }

    fn open(&self, dir: &Path, by: Owner, wanted: &dyn Fn() -> bool) -> Result<(), ()> {
        let _ = fs::remove_file(dir.join("server"));
        let mut password = new_password().map_err(drop)?;
        password.push('\n');
        let file = self.write(dir, "password", &password).map_err(drop)?;
        drop(password);
        let mut o = Opening { by, nonce: hex(&*random().map_err(drop)?), dev: file.dev(), ino: file.ino(), until: now_secs() + UNCONFIRMED };
        // Last: from here on a server may start.
        self.write(dir, "open", &o.line()).map_err(drop)?;
        self.change("on");
        let end = Instant::now() + self.limits.listen;
        while !self.serves(dir, &o) {
            if Instant::now() >= end || self.told().is_none_or(|t| t.failed || !t.enabled) {
                return Err(());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        // Without the saved choice the system would not start it again after a break in the Wi-Fi.
        if !self.told().is_some_and(|t| t.enabled) || !wanted() || self.session(dir).as_ref() != Some(&o.by) {
            return Err(());
        }
        o.until = 0;
        self.write(dir, "open", &o.line()).map_err(drop)?;
        if self.opening(dir).as_ref() == Some(&o) && self.serves(dir, &o) { Ok(()) } else { Err(()) }
    }

    /// The opening goes first: from then on nobody gets in, however long the rest takes. Ok only when nothing is left.
    fn close(&self, dir: &Path) -> Result<(), Fault> {
        let gone = |name: &str| fs::remove_file(dir.join(name)).map_or_else(|e| e.kind() == io::ErrorKind::NotFound, |()| true);
        let revoked = gone("open") & gone("open.new");
        let cleared = ["password", "password.new", "server", "server.new"].map(gone);
        self.change("off");
        if !self.idle(dir, self.limits.end) || self.told().is_none_or(|t| t.enabled) {
            self.change("stop");
        }
        if !revoked || cleared.contains(&false) || !self.idle(dir, self.limits.end) {
            return Err(Fault::StillOpen);
        }
        self.saved_off()
    }

    fn saved_off(&self) -> Result<(), Fault> {
        match self.told() {
            None => Err(Fault::Unreadable),
            Some(t) if t.enabled => Err(Fault::NotSaved),
            Some(_) => Ok(()),
        }
    }

    fn turn_off(&self) -> Result<(), Fault> {
        if !self.available() {
            return Err(Fault::Unavailable);
        }
        let dir = match self.folder() {
            Ok(dir) => dir,
            Err(e) => {
                self.change("off");
                if e.kind() != io::ErrorKind::NotFound {
                    // `off` ends no server when the card doesn't take the choice.
                    self.change("stop");
                    return Err(Fault::StillOpen);
                }
                return self.saved_off();
            }
        };
        let other = self.read(&dir, "session").and_then(|(t, _)| Owner::read(&t)).filter(|o| alive(o) && !is_above_me(o.pid));
        if other.is_some() {
            return Err(Fault::Busy);
        }
        // Before waiting for anybody, and again when nobody else can be writing (`close`).
        let _ = fs::remove_file(dir.join("open"));
        let control = self.lock(&dir, "control.lock", self.limits.control);
        let closed = self.close(&dir);
        if control.is_none() { closed.and(Err(Fault::StillOpen)) } else { closed }
    }

    /// The password of the opening that stands, from the very file the server reads it from.
    fn password(&self) -> Result<Secret, Fault> {
        let dir = self.folder().map_err(|_| Fault::Unreadable)?;
        let o = self.opening(&dir).filter(|o| o.until == 0 && self.serves(&dir, o)).ok_or(Fault::Unreadable)?;
        let (mut text, file) = self.read(&dir, "password").ok_or(Fault::Unreadable)?;
        let whole = text.pop() == Some('\n') && text.len() == PASSWORD_LEN && text.bytes().all(|b| ALPHABET.contains(&b));
        if !whole || (file.dev(), file.ino()) != (o.dev, o.ino) {
            return Err(Fault::Unreadable);
        }
        Ok(Secret(text))
    }
}

fn boot_id() -> Option<String> {
    Some(fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?.trim_end().to_string())
}

/// Parent and start time of a process that runs.
fn process(pid: i32) -> Option<(i32, u64)> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let mut fields = stat.get(stat.rfind(')')? + 2..)?.split(' ');
    if matches!(fields.next()?, "Z" | "X") {
        return None;
    }
    let parent = fields.next()?.parse().ok()?;
    Some((parent, fields.nth(17)?.parse().ok()?))
}

fn alive(o: &Owner) -> bool {
    boot_id().as_deref() == Some(&o.boot) && process(o.pid).is_some_and(|p| p.1 == o.start)
}

fn is_above_me(pid: i32) -> bool {
    let mut at = std::process::id() as i32;
    for _ in 0..32 {
        let Some((parent, _)) = process(at).filter(|_| at > 1) else { return false };
        if parent == pid {
            return true;
        }
        at = parent;
    }
    false
}

/// Seconds since the start of the system, its sleep included, as the server counts them.
fn now_secs() -> u64 {
    crate::auto_off::clock() as u64
}

fn random() -> io::Result<Zeroizing<[u8; 16]>> {
    let mut bytes = Zeroizing::new([0u8; 16]);
    let mut have = 0;
    while have < bytes.len() {
        // SAFETY: getrandom(2) writes at most the length given into the rest of the array.
        let n = unsafe { libc::getrandom(bytes[have..].as_mut_ptr().cast(), bytes.len() - have, libc::GRND_NONBLOCK) };
        match n {
            n if n > 0 => have += n as usize,
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            _ => {
                let e = io::Error::last_os_error();
                if e.kind() != io::ErrorKind::Interrupted {
                    return Err(e);
                }
            }
        }
    }
    Ok(bytes)
}

fn hex(bytes: &[u8; 16]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// 128 random bits in the letters the server takes. None of them looks like another (no 0, 1, 8 or 9).
fn new_password() -> io::Result<Zeroizing<String>> {
    let bits = random()?;
    let number = Zeroizing::new(u128::from_be_bytes(*bits));
    // One byte more than the letters: the line end goes in without moving them.
    let mut text = Zeroizing::new(String::with_capacity(PASSWORD_LEN + 1));
    for i in 0..PASSWORD_LEN {
        let shift = 123 - 5 * i as i32;
        let five = if shift >= 0 { *number >> shift } else { *number << -shift };
        text.push(char::from(ALPHABET[(five & 31) as usize]));
    }
    Ok(text)
}

/// The session's password. It has no words of its own in a log.
struct Secret(Zeroizing<String>);

/// Long enough for a lock nobody means to keep (`Place::idle`).
const GLIMPSE: Duration = Duration::from_millis(250);

/// While this lives, the screen bridge gives no picture of pocket-ui's window to anybody, and after it only once the window
/// shows another picture (`pocket_private` in `src/bin/pocket_fb.rs`).
struct Hold(u64);

const BRIDGE: Duration = Duration::from_millis(300);

impl Hold {
    fn take() -> Option<Hold> {
        static LAST: AtomicU64 = AtomicU64::new(0);
        let hold = Hold(LAST.fetch_add(1, Ordering::SeqCst) + 1);
        // Said twice: a bridge that knows the command takes it once. One from before says yes to every word.
        let words = [hold.word("on"), hold.word("on")].join("; ");
        let answer = ipc::request(ipc::RUN_COMMAND, &words, Duration::from_secs(1)).ok()?;
        promised(&answer).then_some(hold)
    }

    fn word(&self, verb: &str) -> String {
        ["pocket_private", verb, &self.0.to_string()].join(" ")
    }
}

/// Whether the bridge took the word said twice exactly once.
fn promised(reply: &[u8]) -> bool {
    let all = serde_json::from_slice::<Vec<serde_json::Value>>(reply).unwrap_or_default();
    all.iter().map(|r| r["success"].as_bool() == Some(true)).eq([true, false])
}

impl Drop for Hold {
    /// On the UI thread before the page is painted without the secret, so that picture is the one that ends it.
    fn drop(&mut self) {
        let words = self.word("off");
        if ipc::request(ipc::RUN_COMMAND, &words, BRIDGE).is_err() && ipc::socket().is_some() {
            let _ = std::thread::Builder::new().name("remote-hold".into()).spawn(move || {
                for _ in 0..10 {
                    std::thread::sleep(Duration::from_secs(1));
                    if ipc::request(ipc::RUN_COMMAND, &words, BRIDGE).is_ok() {
                        return;
                    }
                }
            });
        }
    }
}

/// The password for the page, with the bridge holding back its pictures.
pub struct Login {
    secret: Secret,
    _hold: Option<Hold>,
}

fn mock() -> bool {
    std::env::var_os("POCKETUI_MOCK").is_some()
}

/// Pictures of this run go into a file by themselves, past the screen bridge.
fn recorded() -> bool {
    static ARGS: OnceLock<bool> = OnceLock::new();
    crate::frame_dump::on() || *ARGS.get_or_init(|| std::env::args().any(|a| matches!(a.as_str(), "--snapshot" | "--snapshot-batch" | "--test-driver")))
}

/// The made-up state of a mock run that asks for the page (`POCKETUI_MOCK_REMOTE=off|offline|on|waiting|failed|unknown`): no
/// file and no program of the system is touched.
fn demo() -> Option<Seen> {
    demo_state().lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn demo_state() -> &'static Mutex<Option<Seen>> {
    static DEMO: OnceLock<Mutex<Option<Seen>>> = OnceLock::new();
    DEMO.get_or_init(|| Mutex::new((|| {
        let asked = std::env::var("POCKETUI_MOCK_REMOTE").ok().filter(|_| mock())?;
        let ip = Some("192.0.2.123".to_string());
        Some(match asked.as_str() {
            "on" => Seen { state: State::On, ip, fault: None },
            "waiting" => Seen { state: State::Waiting, ip: None, fault: None },
            "failed" => Seen { state: State::Failed, ip, fault: Some(Fault::NotSaved) },
            "unknown" => Seen { state: State::Unknown, ip, fault: Some(Fault::NotReady) },
            "offline" => Seen { state: State::Off, ip: None, fault: None },
            _ => Seen { state: State::Off, ip, fault: None },
        })
    })()))
}

/// Whether Settings has the row. The image doesn't change while it runs, so it is looked at once.
pub fn available() -> bool {
    static HERE: OnceLock<bool> = OnceLock::new();
    demo().is_some() || (!mock() && *HERE.get_or_init(|| Place::here().available()))
}

/// One change or look at a time: a look never sees half of a change.
static ONE: Mutex<()> = Mutex::new(());

/// On a thread: it starts programs.
pub fn look() -> Seen {
    if let Some(seen) = demo() {
        return seen;
    }
    if mock() || recorded() {
        return Seen { state: State::Unknown, ip: None, fault: Some(Fault::Unavailable) };
    }
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    Place::here().look(crate::wifi::ip_now())
}

fn switch(on: bool, wanted: &dyn Fn() -> bool) -> (Seen, Result<(), Fault>) {
    if let Some(mut seen) = demo() {
        (seen.state, seen.fault) = (if on { State::On } else { State::Off }, None);
        *demo_state().lock().unwrap_or_else(|e| e.into_inner()) = Some(seen.clone());
        crate::settings_values::remote_changed();
        return (seen, Ok(()));
    }
    if mock() || recorded() {
        return (look(), Err(Fault::Unavailable));
    }
    let done = {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let place = Place::here();
        if on { place.turn_on(crate::wifi::ip_now().is_some(), wanted, &|| Hold::take().is_some()) } else { place.turn_off() }
    };
    println!("remote access: {} {}", if on { "on" } else { "off" }, done.map_or_else(|f| format!("{f:?}"), |()| "done".into()));
    crate::settings_values::remote_changed();
    (look(), done)
}

fn login() -> Result<Login, Fault> {
    if demo().is_some() {
        return Ok(Login { secret: Secret(Zeroizing::new("exampleexampleexampleexamp".into())), _hold: None });
    }
    if mock() || recorded() {
        return Err(Fault::Screen);
    }
    let hold = Hold::take().ok_or(Fault::Screen)?;
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    Ok(Login { secret: Place::here().password()?, _hold: Some(hold) })
}

/// For the callers of `remote::turn_off` who know nothing of the page.
pub fn turn_off() -> Result<(), String> {
    switch(false, &|| true).1.map_err(|f| f.text().to_string())
}

/// How often an open page looks.
const EVERY: Duration = Duration::from_secs(2);
/// An answer older than this says nothing about now.
const FRESH: u64 = 10;
/// How long the password stays on the screen: time to type its 26 characters on a computer.
const SHOWN: u64 = 60;

/// What a thread found, for the page and the press that asked.
pub struct Event {
    page: u64,
    turn: u64,
    what: What,
}

enum What {
    Looked(Seen),
    Switched(Seen, Result<(), Fault>),
    Login(Result<Login, Fault>),
    /// The password's time is over, or the system slept.
    Hide,
}

impl std::fmt::Debug for Event {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let what = match &self.what {
            What::Looked(seen) => format!("{seen:?}"),
            What::Switched(seen, done) => format!("{seen:?} {done:?}"),
            What::Login(l) => format!("login {:?}", l.as_ref().map(drop)),
            What::Hide => "hide".into(),
        };
        write!(f, "{}/{} {what}", self.page, self.turn)
    }
}

type Send_ = Arc<dyn Fn(Event) + Send + Sync>;

/// Where the page gets its answers; the tests have their own.
#[derive(Clone)]
struct Source {
    look: Arc<dyn Fn() -> Seen + Send + Sync>,
    #[allow(clippy::type_complexity)]
    switch: Arc<dyn Fn(bool, &dyn Fn() -> bool) -> (Seen, Result<(), Fault>) + Send + Sync>,
    login: Arc<dyn Fn() -> Result<Login, Fault> + Send + Sync>,
    every: Duration,
}

impl Source {
    fn real() -> Source {
        Source { look: Arc::new(look), switch: Arc::new(switch), login: Arc::new(login), every: EVERY }
    }
}

/// What the page and its watching thread both know.
#[derive(Default)]
struct Shared {
    /// Counts the presses that change something. An answer from before the last one is dropped.
    turn: AtomicU64,
    /// When the last look ended, in seconds since the start of the system.
    looked: AtomicU64,
    /// When the password goes, 0 without one.
    hide: AtomicU64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Doing {
    Switch,
    Login,
}

/// Settings › Connections › Remote access (SSH) on PaperPlaneOS.
pub struct Page {
    id: u64,
    send: Send_,
    source: Source,
    shared: Arc<Shared>,
    /// The threads hold it weakly: with the page gone they end, and an "on" under way is taken back.
    here: Arc<()>,
    seen: Option<Seen>,
    doing: Option<Doing>,
    fault: Option<Fault>,
    login: Option<Login>,
}

impl Page {
    pub fn open(send: Send_) -> Page {
        Page::with(send, Source::real())
    }

    fn with(send: Send_, source: Source) -> Page {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let page = Page { id, send, source, shared: Arc::default(), here: Arc::new(()), seen: None, doing: None, fault: None, login: None };
        page.watch();
        page
    }

    fn watch(&self) {
        let (id, send, source, shared, here) = (self.id, self.send.clone(), self.source.clone(), self.shared.clone(), Arc::downgrade(&self.here));
        let started = std::thread::Builder::new().name("remote-page".into()).spawn(move || {
            let mut told = None;
            while here.strong_count() > 0 {
                let turn = shared.turn.load(Ordering::SeqCst);
                let seen = (source.look)();
                shared.looked.store(now_secs(), Ordering::SeqCst);
                if told.as_ref() != Some(&(turn, seen.clone())) {
                    told = Some((turn, seen.clone()));
                    send(Event { page: id, turn, what: What::Looked(seen) });
                }
                let (until, slept) = (Instant::now() + source.every, crate::sleep::suspended_secs());
                while Instant::now() < until && here.strong_count() > 0 {
                    std::thread::sleep(source.every.min(Duration::from_millis(100)));
                    let woke = crate::sleep::suspended_secs() - slept > 0.5;
                    let hide = shared.hide.load(Ordering::SeqCst);
                    if hide != 0 && (woke || now_secs() >= hide) {
                        shared.hide.store(0, Ordering::SeqCst);
                        send(Event { page: id, turn: shared.turn.load(Ordering::SeqCst), what: What::Hide });
                    }
                    if woke {
                        told = None;
                        break;
                    }
                }
            }
        });
        if started.is_err() {
            (self.send)(Event { page: self.id, turn: 0, what: What::Looked(Seen { state: State::Unknown, ip: None, fault: Some(Fault::Unreadable) }) });
        }
    }

    /// The page waits for a thread.
    pub fn waits(&self) -> bool {
        self.doing.is_some() || self.now().is_none()
    }

    /// What was found, unless it is too old to say anything about now.
    fn now(&self) -> Option<&Seen> {
        self.seen.as_ref().filter(|_| now_secs().saturating_sub(self.shared.looked.load(Ordering::SeqCst)) <= FRESH)
    }

    /// Something else takes the page's place on the screen, and the page stays: the password goes as if the page was left, and one
    /// that is still on its way never comes. Before the next picture is painted: that one ends the hold on screenshots.
    pub fn hide_secret(&mut self) {
        self.hide();
        if self.doing == Some(Doing::Login) {
            self.shared.turn.fetch_add(1, Ordering::SeqCst);
            self.doing = None;
        }
    }

    fn hide(&mut self) {
        self.shared.hide.store(0, Ordering::SeqCst);
        self.login = None;
    }

    /// The password, while it may be on the screen.
    fn shown(&self) -> Option<&str> {
        let until = self.shared.hide.load(Ordering::SeqCst);
        let on = self.doing.is_none() && self.now().is_some_and(|s| s.state == State::On && s.ip.is_some());
        self.login.as_ref().filter(|_| on && now_secs() < until).map(|l| l.secret.0.as_str())
    }

    pub fn take(&mut self, ev: Event) {
        if ev.page != self.id || ev.turn != self.shared.turn.load(Ordering::SeqCst) {
            return;
        }
        match ev.what {
            What::Looked(seen) if self.doing != Some(Doing::Switch) => {
                // What a press couldn't confirm is settled once a look finds it off.
                if seen.state == State::Off && matches!(self.fault, Some(Fault::StillOpen | Fault::NotSaved | Fault::Unreadable)) {
                    self.fault = None;
                }
                self.found(seen);
            }
            What::Looked(_) => {}
            What::Switched(seen, done) => {
                self.doing = None;
                self.fault = done.err();
                self.shared.looked.store(now_secs(), Ordering::SeqCst);
                self.found(seen);
            }
            What::Login(answer) => {
                self.doing = None;
                self.fault = None;
                match answer {
                    Ok(login) if self.now().is_some_and(|s| s.state == State::On && s.ip.is_some()) => {
                        self.shared.hide.store(now_secs() + SHOWN, Ordering::SeqCst);
                        self.login = Some(login);
                    }
                    Ok(_) => {}
                    Err(fault) => self.fault = Some(fault),
                }
            }
            What::Hide => self.hide(),
        }
    }

    fn found(&mut self, seen: Seen) {
        // Another address or state: the login on the screen is not the one of now.
        if self.seen.as_ref() != Some(&seen) {
            self.hide();
        }
        self.seen = Some(seen);
    }

    /// `--snapshot`: the answers read here at once, the login X asked for too.
    pub fn looked_now(&mut self) {
        let seen = (self.source.look)();
        self.shared.looked.store(now_secs(), Ordering::SeqCst);
        self.found(seen);
        if self.doing == Some(Doing::Login) {
            // Its thread answers to a turn that is over.
            let turn = self.shared.turn.fetch_add(1, Ordering::SeqCst) + 1;
            let answer = (self.source.login)();
            self.take(Event { page: self.id, turn, what: What::Login(answer) });
        }
    }

    /// What A does now: the word of its hint, and what to switch to (None: look again).
    fn main_action(&self) -> Option<(&'static str, Option<bool>)> {
        let seen = self.now().filter(|_| self.doing.is_none())?;
        match seen.state {
            State::Off if seen.ip.is_some() => Some(("Turn on", Some(true))),
            State::Off => None,
            State::On | State::Waiting | State::Failed => Some(("Turn off", Some(false))),
            State::Unknown => Some(("Check again", None)),
        }
    }

    fn can_show(&self) -> bool {
        self.doing.is_none() && self.now().is_some_and(|s| s.state == State::On && s.ip.is_some())
    }

    /// A and X. B and START are the setup's own.
    pub fn press(&mut self, b: Button) {
        match b {
            Button::East => match self.main_action() {
                Some((_, Some(on))) => self.start(Doing::Switch, on),
                Some((_, None)) => {
                    (self.seen, self.fault) = (None, None);
                    self.shared.turn.fetch_add(1, Ordering::SeqCst);
                }
                None => {}
            },
            Button::North if self.login.is_some() => self.hide(),
            Button::North if self.can_show() => self.start(Doing::Login, false),
            _ => {}
        }
    }

    fn start(&mut self, doing: Doing, on: bool) {
        self.hide();
        (self.doing, self.fault) = (Some(doing), None);
        let turn = self.shared.turn.fetch_add(1, Ordering::SeqCst) + 1;
        let (id, send, source, here) = (self.id, self.send.clone(), self.source.clone(), Arc::downgrade(&self.here));
        let started = std::thread::Builder::new().name("remote-switch".into()).spawn(move || {
            let what = match doing {
                Doing::Switch => {
                    let (seen, done) = (source.switch)(on, &|| here.strong_count() > 0);
                    What::Switched(seen, done)
                }
                Doing::Login => What::Login((source.login)()),
            };
            send(Event { page: id, turn, what });
        });
        if started.is_err() {
            (self.doing, self.fault) = (None, Some(Fault::Busy));
        }
    }

    fn status(&self, dots: &str) -> (String, u32) {
        if self.doing == Some(Doing::Switch) {
            return (format!("Switching remote access{dots}"), pal().dust);
        }
        let Some(seen) = self.now() else { return (format!("Looking at remote access{dots}"), pal().dust) };
        if let Some(fault) = self.fault.or(seen.fault) {
            return (fault.text().into(), pal().alert);
        }
        let quiet = |s: &str| (s.to_string(), pal().dust);
        match (seen.state, &seen.ip) {
            (State::On, Some(_)) => ("Remote access is on.".into(), pal().chalk),
            (State::On | State::Waiting, None) => quiet("Waiting for Wi-Fi"),
            (State::Waiting, Some(_)) => quiet("Starting"),
            (State::Off, None) => quiet("Connect to Wi-Fi first."),
            (State::Off, Some(_)) => quiet("Remote access is off."),
            (State::Failed | State::Unknown, _) => (Fault::Unreadable.text().into(), pal().alert),
        }
    }

    /// Paints the page under its title, from `top`, `x` from both edges. Returns its hints.
    pub fn paint(&self, c: &mut Canvas, text: &mut Text, x: i32, top: i32, dots: &str) -> Vec<(&'static str, &'static str)> {
        let (room, step) = (c.w - 2 * x, crate::type_scale::line(28, 12));
        let mut y = top;
        let prose = |c: &mut Canvas, text: &mut Text, y: &mut i32, color: u32, s: &str| {
            for line in text.wrap_prose(Face::Body, 28, s, room) {
                text.draw(c, Face::Body, 28, x, *y, color, &line);
                *y += step;
            }
        };
        let login = self.now().filter(|s| s.state == State::On && self.doing != Some(Doing::Switch)).and_then(|s| s.ip.as_ref());
        match login {
            None => {
                prose(c, text, &mut y, pal().dust, "Connect to this Pocket over SSH from a PC on your Wi-Fi.");
                // What went wrong needs the room on a small screen.
                if self.fault.or(self.now().and_then(|s| s.fault)).is_none() {
                    prose(c, text, &mut y, pal().dust, "It stays on until you turn it off or the Pocket restarts.");
                }
                y += step / 2;
                prose(c, text, &mut y, pal().chalk, "Whoever has the password can read, change and delete everything on this Pocket. Turn it on only on a Wi-Fi you trust.");
            }
            Some(ip) => {
                prose(c, text, &mut y, pal().dust, "It stays on until you turn it off or the Pocket restarts.");
                let row = crate::type_scale::line(37, 14);
                y += row - step / 2;
                text.draw(c, Face::Title, 37, x, y, pal().chalk, &format!("ssh root@{ip}"));
                let names = ["User", "Port", "Password"];
                let value_x = x + names.iter().map(|n| text.width(Face::Body, 28, n)).max().unwrap_or(0) + 24;
                for (name, value) in names.into_iter().zip(["root", "22"]) {
                    y += row;
                    text.draw(c, Face::Body, 28, x, y, pal().dust, name);
                    text.draw(c, Face::Title, 37, value_x, y, pal().chalk, value);
                }
                y += row;
                text.draw(c, Face::Body, 28, x, y, pal().dust, names[2]);
                match self.shown() {
                    None => {
                        text.draw(c, Face::Title, 37, value_x, y, pal().chalk, "••••••••");
                    }
                    Some(secret) => {
                        // Two lines of thirteen, a little apart after every few letters: nothing but the letters is painted.
                        for (i, half) in [&secret[..PASSWORD_LEN / 2], &secret[PASSWORD_LEN / 2..]].into_iter().enumerate() {
                            y += if i > 0 { row } else { 0 };
                            let mut at = value_x;
                            for part in [&half[..4], &half[4..8], &half[8..]] {
                                at += text.draw_private(c, Face::Title, 37, at, y, pal().chalk, part, "••••") + 12;
                            }
                        }
                        y += step + step / 3;
                        prose(c, text, &mut y, pal().dust, "26 characters, no spaces. It hides itself after 60 seconds.");
                        y -= step;
                    }
                }
                y += row;
            }
        }
        y += step / 2;
        let (status, color) = self.status(dots);
        // On and the password beside it: that says it, and a small screen needs the room.
        if self.shown().is_none() {
            prose(c, text, &mut y, color, &status);
        }
        let mut hints = vec![("B", "Back")];
        if self.can_show() {
            hints.push(("X", if self.shown().is_some() { "Hide password" } else { "Show password" }));
        }
        hints.extend(self.main_action().map(|(word, _)| ("A", word)));
        hints
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{write_executable, TestDir};
    use std::cell::Cell;

    /// An image of its own with a stand-in for the system's helper and for its server, which keeps the lock, says that it
    /// listens and ends once its opening is gone, as the real one does.
    struct Image {
        place: Place,
        dir: TestDir,
    }

    const HELPER: &str = r#"#!/bin/sh
umask 077
g=$root/run/pocket-ui/gate/ssh
has() { [ -e "$root/$1" ]; }
echo "$1 open=$([ -e "$g/open" ] && cut -d' ' -f8 "$g/open") password=$([ -e "$g/password" ] && echo yes) env=$(env | cut -d= -f1 | sort | tr '\n' ,)" >>"$root/calls"
serve() {
    has broken && { echo failed >"$root/state"; return; }
    setsid sh -c '
        exec 9<>"$1/lock"; flock -n 9 || exit 1
        read -r v b p s nonce rest <"$1/open" || exit 1
        read -r stat </proc/$$/stat; set -- "$1" "$2" $stat
        shift 23; start=$1; set -- "$g" "$root"
        printf "1 %s %s %s\n" "$nonce" $$ "$start" >"$g/server.new"; mv "$g/server.new" "$g/server"
        echo $$ >"$root/pid"
        while [ -e "$root/stubborn" ] || [ -e "$g/open" ]; do sleep 0.02; done
    ' serve "$g" "$root" </dev/null >/dev/null 2>&1 &
    echo on >"$root/state"
}
save() { has readonly || [ "$1" = "$(cat "$root/keeps" 2>/dev/null)" ] || echo "$1" >"$root/enabled"; }
case $1 in
    on) save 1; serve ;;
    off) save 0; echo off >"$root/state" ;;
    stop) echo off >"$root/state" ;;
    # What the Wi-Fi service does.
    lost) kill "$(cat "$root/pid")"; echo off >"$root/state" ;;
    back) serve ;;
    status) has mute && { cat "$root/mute"; exit 1; }; echo "enabled=$(cat "$root/enabled")"; echo "state=$(cat "$root/state")" ;;
esac
exit 0
"#;

    impl Image {
        fn new() -> Image {
            let dir = TestDir::new("remote-session");
            let root = dir.to_path_buf();
            for d in ["usr/lib/pocket-ui/gate", "lib/paperplane", "etc/ppwifi"] {
                fs::create_dir_all(root.join(d)).unwrap();
            }
            fs::write(root.join("usr/lib/pocket-ui/gate/ssh-v1"), "1\n").unwrap();
            fs::write(root.join("etc/ppwifi/device.conf"), "").unwrap();
            write_executable(&root.join("usr/lib/pocket-ui/gate/dropbear"), "#!/bin/sh\n");
            write_executable(&root.join("usr/lib/pocket-ui/gate/ssh-session"), "#!/bin/sh\n");
            let helper = HELPER.replacen("umask 077", &format!("umask 077\nexport root='{0}' g='{0}/run/pocket-ui/gate/ssh'", root.display()), 1);
            write_executable(&root.join("lib/paperplane/ppssh"), &helper);
            fs::write(root.join("enabled"), "0\n").unwrap();
            fs::write(root.join("state"), "off\n").unwrap();
            let limits = Limits { control: Duration::from_millis(500), status: Duration::from_secs(10), change: Duration::from_secs(10), listen: Duration::from_secs(10), end: Duration::from_secs(10) };
            // SAFETY: geteuid(2) has no arguments and cannot fail.
            Image { place: Place { root, owner: unsafe { libc::geteuid() }, ram: false, limits }, dir }
        }

        /// As the start script leaves it after the first picture, for a session of process `pid`.
        fn session_of(self, pid: i32) -> Image {
            let mut at = self.dir.join("run");
            fs::create_dir_all(self.gate()).unwrap();
            for name in ["", "pocket-ui", "gate", "ssh"] {
                if !name.is_empty() {
                    at.push(name);
                }
                fs::set_permissions(&at, fs::Permissions::from_mode(0o700)).unwrap();
            }
            for name in ["control.lock", "lock"] {
                self.place.write(&self.gate(), name, "").unwrap();
            }
            let me = Owner { boot: boot_id().unwrap(), pid, start: process(pid).unwrap().1 };
            self.place.write(&self.gate(), "session", &me.line()).unwrap();
            self
        }

        fn ready() -> Image {
            Image::new().session_of(std::os::unix::process::parent_id() as i32)
        }

        fn gate(&self) -> PathBuf {
            self.dir.join("run/pocket-ui/gate/ssh")
        }

        /// The helper's `status` fails, with `said` as all it says.
        fn mute(&self, said: &str) {
            fs::write(self.dir.join("mute"), said).unwrap();
        }

        fn file(&self, name: &str) -> Option<String> {
            fs::read_to_string(self.gate().join(name)).ok()
        }

        fn on(&self) -> Result<(), Fault> {
            self.place.turn_on(true, &|| true, &|| true)
        }

        fn state(&self, ip: Option<&str>) -> State {
            self.place.look(ip.map(Into::into)).state
        }

        fn system(&self, word: &'static str) {
            self.place.change(word);
        }

        /// The helper's calls that changed something, with what was there at that moment.
        fn calls(&self) -> Vec<String> {
            let all = fs::read_to_string(self.dir.join("calls")).unwrap_or_default();
            all.lines().filter(|l| !l.starts_with("status")).map(Into::into).collect()
        }

        /// Nobody can come in and nothing of it is left.
        fn closed(&self) {
            for name in ["open", "password", "server", "open.new", "password.new", "server.new"] {
                assert!(!self.gate().join(name).exists(), "{name} is left");
            }
            assert!(self.place.idle(&self.gate(), Duration::from_secs(2)), "a server still runs");
        }

        fn until(&self, what: &str, done: impl Fn() -> bool) {
            let end = Instant::now() + Duration::from_secs(10);
            while !done() {
                assert!(Instant::now() < end, "never: {what}");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    impl Drop for Image {
        fn drop(&mut self) {
            let _ = fs::remove_file(self.dir.join("stubborn"));
            let _ = fs::remove_file(self.gate().join("open"));
            self.place.idle(&self.gate(), Duration::from_secs(2));
        }
    }

    const IP: Option<&str> = Some("192.0.2.7");

    #[test]
    fn only_an_image_with_the_checked_server_has_remote_access() {
        let gate = "usr/lib/pocket-ui/gate";
        assert!(Image::new().place.available());
        let without: [(&str, &dyn Fn(&Path)); 7] = [
            ("the mark", &|r| fs::remove_file(r.join(gate).join("ssh-v1")).unwrap()),
            ("its content", &|r| fs::write(r.join(gate).join("ssh-v1"), "2\n").unwrap()),
            ("its line end", &|r| fs::write(r.join(gate).join("ssh-v1"), "1").unwrap()),
            ("the helper", &|r| fs::remove_file(r.join("lib/paperplane/ppssh")).unwrap()),
            ("a helper that runs", &|r| fs::set_permissions(r.join("lib/paperplane/ppssh"), fs::Permissions::from_mode(0o644)).unwrap()),
            ("the server", &|r| fs::remove_file(r.join(gate).join("dropbear")).unwrap()),
            ("Wi-Fi", &|r| fs::remove_file(r.join("etc/ppwifi/device.conf")).unwrap()),
        ];
        for (what, take_away) in without {
            let image = Image::ready();
            take_away(&image.dir);
            assert!(!image.place.available(), "without {what}");
            assert_eq!(image.on(), Err(Fault::Unavailable), "without {what}");
            assert_eq!(image.place.turn_off(), Err(Fault::Unavailable), "without {what}");
            assert_eq!(image.place.look(None).fault, Some(Fault::Unavailable), "without {what}");
            assert!(image.calls().is_empty(), "without {what} nothing of the system is called");
        }
    }

    #[test]
    fn on_opens_the_session_step_by_step_and_off_leaves_nothing() {
        let image = Image::ready();
        assert_eq!(image.state(IP), State::Off);
        assert_eq!(image.on(), Ok(()));
        assert_eq!(image.state(IP), State::On);
        let first = image.place.password().unwrap();
        assert!(first.0.len() == 26 && first.0.bytes().all(|b| ALPHABET.contains(&b)));
        assert_eq!(image.file("password"), Some(format!("{}\n", *first.0)));
        let open = image.file("open").unwrap();
        assert!(open.ends_with(" 0\n"), "confirmed for the session: {open}");
        for name in ["open", "password"] {
            assert_eq!(fs::metadata(image.gate().join(name)).unwrap().mode() & 0o7777, 0o600, "{name}");
        }
        assert_eq!(image.on(), Ok(()), "on already");
        assert_eq!(image.file("open").unwrap(), open, "the same opening");

        assert_eq!(image.place.turn_off(), Ok(()));
        image.closed();
        assert!(image.file("session").is_some(), "the session itself stays, for the next time");
        assert_eq!(image.state(IP), State::Off);
        assert!(image.place.password().is_err());

        let calls = image.calls();
        let [on, off] = &calls[..] else { panic!("{calls:?}") };
        let until: u64 = on.strip_prefix("on open=").and_then(|l| l.split(' ').next()).unwrap().parse().unwrap();
        assert!(until > 0 && until <= now_secs() + 60, "not confirmed before the server runs: {on}");
        assert!(on.contains("password=yes"), "the password is there first: {on}");
        assert!(off.starts_with("off open= password= "), "the opening goes before the helper is asked: {off}");
        for line in &calls {
            let env = line.split("env=").nth(1).unwrap();
            assert!(!env.contains("SWAYSOCK") && !env.contains("HOME") && !env.contains("POCKETUI"), "nothing of ours: {env}");
        }

        assert_eq!(image.on(), Ok(()));
        assert_ne!(*image.place.password().unwrap().0, *first.0, "a new password for every opening");
        assert_ne!(image.file("open").unwrap().split(' ').nth(4), open.split(' ').nth(4), "and a new number");
    }

    /// A lock somebody held only for a moment is no server that still runs: the page says off, and A switches on.
    #[test]
    fn a_lock_held_for_a_moment_is_no_server() {
        let image = Image::ready();
        let held = || {
            let lock = image.place.lock(&image.gate(), "lock", Duration::from_secs(2)).unwrap();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(60));
                drop(lock);
            })
        };
        let holder = held();
        assert_eq!(image.state(IP), State::Off);
        holder.join().unwrap();
        let holder = held();
        assert_eq!(image.on(), Ok(()));
        holder.join().unwrap();
    }

    /// A program another thread starts meanwhile has a copy of our open files until its `exec`. The locks are free without it.
    #[test]
    fn a_program_that_starts_meanwhile_keeps_no_lock() {
        use crate::testutil::{inherited_copy, lock_is_free};
        let image = Image::ready();
        let control = image.gate().join("control.lock");
        let copy = std::cell::RefCell::new(None);
        let wanted = || { copy.borrow_mut().get_or_insert_with(|| inherited_copy(&control)); true };
        assert_eq!(image.place.turn_on(true, &wanted, &|| true), Ok(()));
        assert!(copy.borrow().is_some() && lock_is_free(&control));
        assert_eq!(image.place.turn_off(), Ok(()));
    }

    /// The system stops the server without Wi-Fi and starts one again with it. The same password goes on working.
    #[test]
    fn without_wifi_it_waits_and_comes_back_by_itself() {
        let image = Image::ready();
        image.on().unwrap();
        let password = image.place.password().unwrap();
        image.system("lost");
        image.until("the server's end", || image.place.idle(&image.gate(), Duration::ZERO));
        assert_eq!(image.state(None), State::Waiting);
        assert!(image.place.password().is_err(), "no login for a server that is not there");
        image.system("back");
        image.until("on again", || image.state(IP) == State::On);
        assert_eq!(*image.place.password().unwrap().0, *password.0);
        // Off works without Wi-Fi too.
        image.system("lost");
        image.until("the server's end", || image.place.idle(&image.gate(), Duration::ZERO));
        assert_eq!(image.place.turn_off(), Ok(()));
        image.closed();
        assert_eq!(image.state(None), State::Off);
    }

    #[test]
    fn a_failed_start_is_closed_again() {
        let started = |image: &Image| image.calls().iter().any(|c| c.starts_with("on "));
        // The server ends at once.
        let image = Image::ready();
        fs::write(image.dir.join("broken"), "").unwrap();
        assert_eq!(image.on(), Err(Fault::Start));
        assert!(started(&image));
        image.closed();
        assert!(image.calls().last().unwrap().starts_with("off open= "), "{:?}", image.calls());
        assert_eq!(image.state(IP), State::Off);
        // The card takes no choice: the system would not start it again after a break in the Wi-Fi.
        let image = Image::ready();
        fs::write(image.dir.join("readonly"), "").unwrap();
        assert_eq!(image.on(), Err(Fault::Start));
        assert!(started(&image));
        image.closed();
        // The page was left while it started.
        let image = Image::ready();
        let asked = Cell::new(0);
        let left = || { asked.set(asked.get() + 1); asked.get() == 1 };
        assert_eq!(image.place.turn_on(true, &left, &|| true), Err(Fault::Start));
        assert!(started(&image));
        image.closed();
        assert_eq!(image.state(IP), State::Off);
    }

    #[test]
    fn nothing_is_opened_without_a_session_a_network_or_the_screens_word() {
        let refused = |image: &Image, fault: Fault, online: bool, screen: bool| {
            assert_eq!(image.place.turn_on(online, &|| true, &|| screen), Err(fault));
            assert!(image.calls().is_empty() && image.file("open").is_none() && image.file("password").is_none(), "{fault:?}");
        };
        refused(&Image::new(), Fault::NotReady, true, true);
        refused(&Image::ready(), Fault::NoNetwork, false, true);
        refused(&Image::ready(), Fault::Screen, true, false);
        // Somebody else's session, one that is over, and a folder others can write in.
        let mut other = Command::new("sleep").arg("30").spawn().unwrap();
        let image = Image::new().session_of(other.id() as i32);
        refused(&image, Fault::NotReady, true, true);
        assert_eq!(image.place.turn_off(), Err(Fault::Busy), "nor is it ours to close");
        assert!(image.calls().is_empty());
        other.kill().unwrap();
        other.wait().unwrap();
        refused(&image, Fault::NotReady, true, true);
        let image = Image::ready();
        fs::set_permissions(image.gate(), fs::Permissions::from_mode(0o770)).unwrap();
        refused(&image, Fault::NotReady, true, true);
        // Another program changes it right now.
        let image = Image::ready();
        let held = image.place.lock(&image.gate(), "control.lock", Duration::ZERO).unwrap();
        refused(&image, Fault::Busy, true, true);
        drop(held);
        assert_eq!(image.on(), Ok(()));
    }

    /// "Off" is said only when it is: a server that goes on, or a choice that could not be saved, is something else.
    #[test]
    fn off_is_only_said_when_it_is_closed() {
        let mut image = Image::ready();
        image.on().unwrap();
        fs::write(image.dir.join("stubborn"), "").unwrap();
        image.place.limits.end = Duration::from_millis(300);
        assert_eq!(image.place.turn_off(), Err(Fault::StillOpen));
        assert!(image.file("open").is_none() && image.file("password").is_none(), "nobody new gets in all the same");
        assert!(image.calls().last().unwrap().starts_with("stop "), "the second way was tried: {:?}", image.calls());
        assert_eq!(image.state(IP), State::Failed);
        assert_eq!(image.on(), Err(Fault::StillOpen), "no second opening beside it");
        fs::remove_file(image.dir.join("stubborn")).unwrap();
        image.until("its end", || image.place.turn_off() == Ok(()));
        assert_eq!(image.state(IP), State::Off);

        let image = Image::ready();
        image.on().unwrap();
        fs::write(image.dir.join("readonly"), "").unwrap();
        assert_eq!(image.place.turn_off(), Err(Fault::NotSaved));
        image.closed();
        assert_eq!(image.place.look(None), Seen { state: State::Failed, ip: None, fault: Some(Fault::NotSaved) });
    }

    /// A start that fails is only "off again" when that is so. What couldn't be saved or read is said, and off stays possible.
    #[test]
    fn a_failed_start_says_what_is_left() {
        let image = Arc::new(Image::ready());
        fs::write(image.dir.join("broken"), "").unwrap();
        fs::write(image.dir.join("keeps"), "0\n").unwrap();
        let mut d = Desk::of(image.clone());
        d.until("the first look", |p| p.main_action().is_some_and(|(word, _)| word == "Turn on"));
        d.page.press(Button::East);
        d.until("the failure", |p| !p.waits());
        let (_, hints, words) = d.painted();
        assert!(words.contains("the setting wasn't saved") && !words.contains("didn't start"), "{words}");
        assert_eq!(hints, [("B", "Back"), ("A", "Turn off")]);
        image.closed();
        fs::remove_file(image.dir.join("keeps")).unwrap();
        d.page.press(Button::East);
        d.until("off", |p| p.main_action().is_some_and(|(word, _)| word == "Turn on"));
        assert_eq!(fs::read_to_string(image.dir.join("enabled")).unwrap(), "0\n");
        d.end(&image);

        let image = Image::ready();
        image.mute("");
        assert_eq!(image.on(), Err(Fault::Unreadable));
        image.closed();
        assert_eq!(image.place.look(None), Seen { state: State::Failed, ip: None, fault: Some(Fault::Unreadable) });
        fs::remove_file(image.dir.join("mute")).unwrap();
        assert_eq!(image.state(IP), State::Off);
    }

    /// The helper's status is only for the page. An open SSH is turned off without it, and once it answers again the page says off.
    #[test]
    fn off_works_while_the_status_fails() {
        for said in ["", "enabled=1\n", "enabled=1\nstate=on\n", "sh: out of memory\n"] {
            let image = Arc::new(Image::ready());
            image.on().unwrap();
            image.mute(said);
            let mut d = Desk::of(image.clone());
            d.until("the first look", |p| !p.waits());
            let (_, hints, words) = d.painted();
            assert_eq!(hints, [("B", "Back"), ("A", "Turn off")], "{said:?}");
            assert!(words.contains("Couldn't read the state"), "{said:?}: {words}");
            d.page.press(Button::East);
            d.until("the answer", |p| !p.waits());
            image.closed();
            assert_eq!(fs::read_to_string(image.dir.join("enabled")).unwrap(), "0\n", "{said:?}");
            assert_eq!(d.painted().1, [("B", "Back"), ("A", "Turn off")], "nothing says that it is off");
            fs::remove_file(image.dir.join("mute")).unwrap();
            d.until("off", |p| p.main_action().is_some_and(|(word, _)| word == "Turn on"));
            assert!(d.painted().2.contains("Remote access is off."), "{}", d.painted().2);
            d.end(&image);
        }
    }

    /// In a folder that isn't safe the files say nothing. The system's own switch is used all the same.
    #[test]
    fn off_reaches_the_system_without_a_safe_folder() {
        let image = Image::ready();
        image.on().unwrap();
        fs::set_permissions(image.gate(), fs::Permissions::from_mode(0o770)).unwrap();
        assert_eq!(image.place.look(None), Seen { state: State::Failed, ip: None, fault: Some(Fault::Unreadable) });
        assert_eq!(image.place.turn_off(), Err(Fault::StillOpen));
        assert_eq!(fs::read_to_string(image.dir.join("enabled")).unwrap(), "0\n");
        assert!(image.calls().last().unwrap().starts_with("stop "), "{:?}", image.calls());
        fs::set_permissions(image.gate(), fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(image.place.turn_off(), Ok(()));
        image.closed();
    }

    /// Only the file the opening names is the password, and only a server that says so is on.
    #[test]
    fn a_changed_file_or_a_dead_server_is_not_on() {
        let image = Image::ready();
        image.on().unwrap();
        let (server, password) = (image.file("server").unwrap(), image.file("password").unwrap());
        let other_spellings = [server.trim_end().to_string(), format!("{server}\n"), format!(" {server}"), server.replacen("1 ", "01 ", 1), server.replacen("1 ", "1  ", 1), server.replacen('\n', " \n", 1), {
            let (start, pid_at) = (server.rsplit(' ').next().unwrap(), server.trim_end().rsplit_once(' ').unwrap().0.rsplit_once(' ').unwrap());
            format!("{} +{} {start}", pid_at.0, pid_at.1)
        }];
        let wrongs = ["".to_string(), "1 0 1 1\n".into(), server.replacen("1 ", "2 ", 1), format!("{} 1\n", server.rsplit_once(' ').unwrap().0)];
        for wrong in wrongs.iter().chain(&other_spellings) {
            image.place.write(&image.gate(), "server", wrong).unwrap();
            assert_ne!(image.state(IP), State::On, "{wrong:?}");
        }
        image.place.write(&image.gate(), "server", &server).unwrap();
        assert_eq!(image.state(IP), State::On);
        // The same letters in another file.
        let keep = File::open(image.gate().join("password")).unwrap();
        image.place.write(&image.gate(), "password", &password).unwrap();
        assert_eq!(image.place.password().err(), Some(Fault::Unreadable));
        drop(keep);
    }

    #[test]
    fn a_line_has_one_spelling() {
        let by = Owner { boot: "01234567-89ab-cdef-0123-456789abcdef".into(), pid: 812, start: 3456 };
        let o = Opening { by, nonce: "0123456789abcdef0123456789abcdef".into(), dev: 25, ino: 77, until: 0 };
        let line = "1 01234567-89ab-cdef-0123-456789abcdef 812 3456 0123456789abcdef0123456789abcdef 25 77 0\n";
        assert_eq!(o.line(), line);
        assert_eq!(Opening::read(line), Some(o));
        for wrong in [line.trim_end(), &line.replace(" 812 ", " 0812 "), &line.replace(" 25 ", "  25 "), &line.replacen("1 ", "2 ", 1), &line.replace("abcdef 25", "abcdeF 25"), &format!("{line}\n")] {
            assert_eq!(Opening::read(wrong), None, "{wrong:?}");
        }
        let line = "1 0123456789abcdef0123456789abcdef 812 3456\n";
        let s = Serving { nonce: "0123456789abcdef0123456789abcdef".into(), pid: 812, start: 3456 };
        assert_eq!(s.line(), line);
        assert_eq!(Serving::read(line), Some(s));
        for wrong in ["", "\n", line.trim_end(), &format!("{line}\n"), &format!("{line}{line}"), &line.replace(" 812 ", " 0812 "), &line.replace(" 812 ", " +812 "), &line.replace(" 812 ", " -812 "), &line.replace(" 812 ", " 0 "), &line.replace(" 3456", " 03456"), &line.replace(" 3456", "  3456"), &line.replace(' ', "\t"), &line.replace("3456\n", "3456 \n"), &line.replace("3456\n", "3456 1\n"), &line.replace('\n', "\r\n"), &line.replacen("1 ", "2 ", 1), &line.replacen("1 ", "01 ", 1), &line.replace("cdef 812", "cdeF 812"), &line.replace("cdef 812", "cde 812")] {
            assert_eq!(Serving::read(wrong), None, "{wrong:?}");
        }
        assert_eq!(Told::read(b"enabled=1\nstate=on\npid=77\n"), Some(Told { enabled: true, failed: false }));
        assert_eq!(Told::read(b"enabled=0\nstate=failed\nerror=exited\n"), Some(Told { enabled: false, failed: true }));
        for wrong in ["", "enabled=1\n", "enabled=1\nenabled=0\nstate=on\n", "enabled=yes\nstate=on\n", "enabled=1\nstate=on", "enabled=1\nstate=on\npid=1\n", "enabled=1\nstate=on\nport=22\n"] {
            assert_eq!(Told::read(wrong.as_bytes()), None, "{wrong:?}");
        }
    }

    const SECRET: &str = "abcdefghijklmnopqrstuvwxyz";

    /// The page with answers of the test's own, and the events its threads sent.
    struct Desk {
        page: Page,
        events: std::sync::mpsc::Receiver<Event>,
        now: Arc<Mutex<Seen>>,
        switched: Arc<Mutex<Vec<bool>>>,
        fails: Arc<Mutex<Option<Fault>>>,
    }

    fn seen(state: State, ip: Option<&str>) -> Seen {
        Seen { state, ip: ip.map(Into::into), fault: None }
    }

    impl Desk {
        /// The page over an image, as on the device.
        fn of(image: Arc<Image>) -> Desk {
            let (look, change, one) = (image.clone(), image, Arc::new(Mutex::new(())));
            let alone = one.clone();
            let ip = || IP.map(Into::into);
            let source = Source {
                look: Arc::new(move || {
                    let _one = alone.lock().unwrap();
                    look.place.look(ip())
                }),
                switch: Arc::new(move |on, wanted| {
                    let _one = one.lock().unwrap();
                    let done = if on { change.place.turn_on(true, wanted, &|| true) } else { change.place.turn_off() };
                    (change.place.look(ip()), done)
                }),
                login: Arc::new(|| Err(Fault::Screen)),
                every: Duration::from_millis(5),
            };
            Desk::with(source, Arc::default(), Arc::default(), Arc::new(Mutex::new(seen(State::Off, None))))
        }

        /// The page goes, and its threads let go of the image.
        fn end(self, image: &Arc<Image>) {
            drop(self);
            image.until("the end of the page's threads", || Arc::strong_count(image) == 1);
        }

        fn with(source: Source, switched: Arc<Mutex<Vec<bool>>>, fails: Arc<Mutex<Option<Fault>>>, now: Arc<Mutex<Seen>>) -> Desk {
            let (tx, events) = std::sync::mpsc::channel();
            let tx = Mutex::new(tx);
            let page = Page::with(Arc::new(move |e| { let _ = tx.lock().unwrap().send(e); }), source);
            Desk { page, events, now, switched, fails }
        }

        fn new(first: Seen) -> Desk {
            let (now, switched, fails) = (Arc::new(Mutex::new(first)), Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(None)));
            let source = Source {
                look: { let now = now.clone(); Arc::new(move || now.lock().unwrap().clone()) },
                switch: {
                    let (now, switched, fails) = (now.clone(), switched.clone(), fails.clone());
                    Arc::new(move |on, _| {
                        switched.lock().unwrap().push(on);
                        let done = fails.lock().unwrap().map_or(Ok(()), Err);
                        if done.is_ok() {
                            now.lock().unwrap().state = if on { State::On } else { State::Off };
                        }
                        (now.lock().unwrap().clone(), done)
                    })
                },
                login: Arc::new(|| Ok(Login { secret: Secret(Zeroizing::new(SECRET.into())), _hold: None })),
                every: Duration::from_millis(5),
            };
            Desk::with(source, switched, fails, now)
        }

        /// Takes the threads' answers until the page is as wanted.
        fn until(&mut self, what: &str, done: impl Fn(&Page) -> bool) {
            let end = Instant::now() + Duration::from_secs(10);
            while !done(&self.page) {
                assert!(Instant::now() < end, "never: {what}");
                if let Ok(e) = self.events.recv_timeout(Duration::from_millis(50)) {
                    let words = format!("{e:?}");
                    assert!(!words.contains(SECRET), "{words}");
                    self.page.take(e);
                }
            }
        }

        /// What is painted, the hints, and what a record of the painting holds.
        fn painted(&self) -> (Vec<u32>, Vec<(&'static str, &'static str)>, String) {
            let mut px = vec![0u32; 1024 * 768];
            let mut c = Canvas::new(&mut px, 1024, 768);
            let mut text = Text::builtin();
            let (hints, drawn) = crate::text::boxes::capture_drawn(|| self.page.paint(&mut c, &mut text, 72, 210, ""));
            (px, hints, drawn.into_iter().map(|(_, _, w)| w).collect::<Vec<_>>().join("|"))
        }
    }

    #[test]
    fn a_switches_and_x_shows_the_password_for_a_while() {
        let mut d = Desk::new(seen(State::Off, IP));
        assert!(d.page.waits(), "it says that it looks");
        assert_eq!(d.painted().1, [("B", "Back")]);
        d.until("the first look", |p| !p.waits());
        let (_, hints, words) = d.painted();
        assert_eq!(hints, [("B", "Back"), ("A", "Turn on")]);
        assert!(words.contains("Whoever has the password") && !words.contains("ssh root@"), "{words}");
        d.page.press(Button::North);
        assert!(!d.page.waits(), "no password to show while it is off");

        d.page.press(Button::East);
        d.page.press(Button::East);
        assert_eq!(d.painted().1, [("B", "Back")], "nothing else while it switches");
        d.until("on", |p| !p.waits());
        assert_eq!(*d.switched.lock().unwrap(), [true], "a second press did nothing");
        let (hidden, hints, words) = d.painted();
        assert_eq!(hints, [("B", "Back"), ("X", "Show password"), ("A", "Turn off")]);
        assert!(words.contains("ssh root@192.0.2.7") && words.contains("22"), "{words}");

        d.page.press(Button::North);
        d.until("the password", |p| p.shown().is_some());
        let (shown, hints, words) = d.painted();
        assert_eq!(hints[1], ("X", "Hide password"));
        assert_ne!(shown, hidden);
        assert!(!words.contains("abcd") && !words.contains("wxyz"), "no record of it: {words}");
        d.page.press(Button::North);
        assert!(d.page.login.is_none());
        assert!(d.painted().0 == hidden, "the same page as before");

        // Its time runs out, also when nobody tells the page.
        d.page.press(Button::North);
        d.until("the password", |p| p.shown().is_some());
        d.page.shared.hide.store(1, Ordering::SeqCst);
        assert!(d.page.shown().is_none() && d.painted().0 == hidden);
        d.until("its end", |p| p.login.is_none());

        d.page.press(Button::North);
        d.until("the password", |p| p.shown().is_some());
        d.page.press(Button::East);
        assert!(d.page.login.is_none(), "gone with the press, not with the answer");
        d.until("off", |p| !p.waits());
        assert_eq!(*d.switched.lock().unwrap(), [true, false]);
        assert!(d.painted().2.contains("Remote access is off."));
    }

    /// The page stays behind the manual: nothing of the password waits there, not even one that comes later.
    #[test]
    fn a_covered_page_has_no_password() {
        let mut d = Desk::new(seen(State::On, IP));
        d.until("on", |p| !p.waits());
        let hidden = d.painted().0;
        d.page.press(Button::North);
        d.until("the password", |p| p.shown().is_some());
        d.page.hide_secret();
        assert!(d.page.login.is_none() && d.painted().0 == hidden, "gone at once");

        d.page.press(Button::North);
        d.page.hide_secret();
        let came = d.events.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(!d.page.waits());
        d.page.take(came);
        std::thread::sleep(Duration::from_millis(100));
        while let Ok(e) = d.events.try_recv() {
            d.page.take(e);
            assert!(d.page.login.is_none());
        }
        assert!(d.painted().0 == hidden);
        d.page.press(Button::North);
        d.until("the password again", |p| p.shown().is_some());

        // A switch under way goes on: only the password is hidden.
        d.page.press(Button::East);
        d.page.hide_secret();
        assert!(d.page.waits());
        d.until("off", |p| p.main_action().is_some_and(|(word, _)| word == "Turn on"));
    }

    #[test]
    fn the_page_follows_the_wifi_and_an_old_answer_changes_nothing() {
        let mut d = Desk::new(seen(State::On, IP));
        d.until("on", |p| !p.waits());
        d.page.press(Button::North);
        d.until("the password", |p| p.shown().is_some());
        *d.now.lock().unwrap() = seen(State::Waiting, None);
        d.until("waiting", |p| p.now().is_some_and(|s| s.state == State::Waiting));
        assert!(d.page.login.is_none(), "no password for an address that is gone");
        let (_, hints, words) = d.painted();
        assert_eq!(hints, [("B", "Back"), ("A", "Turn off")], "off works without Wi-Fi");
        assert!(words.contains("Waiting for Wi-Fi") && !words.contains("ssh root@"), "{words}");
        *d.now.lock().unwrap() = seen(State::On, Some("192.0.2.99"));
        d.until("the new address", |p| p.now().is_some_and(|s| s.ip.as_deref() == Some("192.0.2.99")));
        assert!(d.page.login.is_none() && d.painted().2.contains("ssh root@192.0.2.99"));

        // Of another page, and from before the last press.
        let turn = d.page.shared.turn.load(Ordering::SeqCst);
        d.page.take(Event { page: d.page.id + 1, turn, what: What::Looked(seen(State::Off, None)) });
        d.page.take(Event { page: d.page.id, turn: turn.wrapping_sub(1), what: What::Looked(seen(State::Off, None)) });
        d.page.take(Event { page: d.page.id, turn: turn.wrapping_sub(1), what: What::Login((d.page.source.login)()) });
        assert!(d.page.login.is_none() && d.page.now().is_some_and(|s| s.state == State::On));

        // An answer that is too old says nothing about now.
        d.page.shared.looked.store(now_secs().saturating_sub(FRESH + 1), Ordering::SeqCst);
        let page = Page { shared: Arc::new(Shared { looked: AtomicU64::new(0), ..Shared::default() }), here: Arc::new(()), send: d.page.send.clone(), source: d.page.source.clone(), id: 0, seen: d.page.seen.clone(), doing: None, fault: None, login: None };
        assert!(now_secs() <= FRESH || page.now().is_none(), "looked at long ago");
    }

    #[test]
    fn every_state_says_something_and_offers_what_works() {
        let mut d = Desk::new(seen(State::Off, None));
        d.until("the first look", |p| !p.waits());
        let (_, hints, words) = d.painted();
        assert_eq!(hints, [("B", "Back")], "nothing to switch on without a network");
        assert!(words.contains("Connect to Wi-Fi first."), "{words}");
        d.page.press(Button::East);
        assert!(d.switched.lock().unwrap().is_empty());

        *d.now.lock().unwrap() = seen(State::Off, IP);
        d.until("the network", |p| p.main_action().is_some());
        *d.fails.lock().unwrap() = Some(Fault::Start);
        d.page.press(Button::East);
        d.until("the failure", |p| !p.waits());
        assert!(d.painted().2.contains("Remote access didn't start"), "{}", d.painted().2);
        assert_eq!(d.painted().1[1], ("A", "Turn on"), "to try again");

        for fault in [Fault::Unavailable, Fault::NotReady] {
            *d.now.lock().unwrap() = Seen { state: State::Unknown, ip: None, fault: Some(fault) };
            d.until("unknown", |p| p.now().is_some_and(|s| s.fault == Some(fault)));
            d.page.fault = None;
            assert_eq!(d.painted().1, [("B", "Back"), ("A", "Check again")]);
            assert!(d.painted().2.contains(&fault.text()[..20]), "{}", d.painted().2);
        }
        d.page.press(Button::East);
        assert!(d.page.waits());
        d.until("another look", |p| !p.waits());

        *d.now.lock().unwrap() = Seen { state: State::Failed, ip: None, fault: Some(Fault::NotSaved) };
        d.until("a rest", |p| p.now().is_some_and(|s| s.state == State::Failed));
        assert_eq!(d.painted().1, [("B", "Back"), ("A", "Turn off")]);
    }

    /// A page that was left takes back what it had not finished.
    #[test]
    fn a_page_that_is_gone_is_not_wanted_any_more() {
        let (tx, rx) = std::sync::mpsc::channel();
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let (tx, wait) = (Mutex::new(tx), Mutex::new(wait));
        let source = Source {
            look: Arc::new(|| seen(State::Off, IP)),
            switch: Arc::new(move |_, wanted| {
                let before = wanted();
                wait.lock().unwrap().recv().unwrap();
                tx.lock().unwrap().send((before, wanted())).unwrap();
                (seen(State::Off, IP), Ok(()))
            }),
            login: Arc::new(|| Err(Fault::Screen)),
            every: Duration::from_millis(5),
        };
        let mut page = Page::with(Arc::new(|_| {}), source);
        page.looked_now();
        page.press(Button::East);
        drop(page);
        go.send(()).unwrap();
        assert!(!rx.recv_timeout(Duration::from_secs(10)).unwrap().1);
    }

    /// An older screen bridge says yes to every word it doesn't know: that is no promise to hold the pictures back.
    #[test]
    fn a_bridge_that_says_yes_to_everything_holds_nothing_back() {
        assert!(promised(br#"[{"success":true},{"success":false,"error":"x"}]"#));
        for reply in [&br#"[{"success":true},{"success":true}]"#[..], br#"[{"success":true}]"#, br#"[{"success":false},{"success":false}]"#, b"", b"{}"] {
            assert!(!promised(reply), "{}", String::from_utf8_lossy(reply));
        }
    }
}
