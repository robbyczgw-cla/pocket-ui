//! How the list and the packages get here: over HTTPS from GitHub, or from files the player put on the card.
//!
//! Every address, also each one a redirect names, is checked before anything is sent to it. A download goes on where it
//! stopped only when the server continues at exactly that byte of a file of exactly that size. What arrives is counted
//! here and stops at the first byte too many. A file is bound to its hash before the first byte is asked for.
//!
//! What lies in the download folder already is only read. Nothing but the hash of the whole package tells whether its bytes
//! are ours, so a download that goes on takes a copy of the beginning along into a new file of its own.

use super::catalog::{list_url, Invalid, Package, SignedList, MAX_LIST, MAX_SIG};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// GitHub, and where it keeps release files.
const HOSTS: [&str; 3] = ["github.com", "release-assets.githubusercontent.com", "objects.githubusercontent.com"];
pub const MAX_REDIRECTS: usize = 4;
const MAX_ADDRESS: usize = 4096;

/// Why something didn't arrive. Never holds an address: GitHub's carry a signature after the `?`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// An address that isn't plain HTTPS to one of GitHub's hosts. Nothing was sent to it.
    NotAllowed,
    TooManyRedirects,
    /// No network, or the server can't be reached.
    Unreachable,
    /// The server's certificate can't be checked. With a wrong clock none can.
    Certificate,
    /// The connection broke or the server went quiet. What has arrived is kept.
    Broke,
    /// The server doesn't have the file.
    Missing,
    /// An answer that doesn't fit the question: another status, another part of the file, another size.
    Answer,
    TooBig,
    /// Complete, but not the file the list names.
    Damaged,
    /// The card gave an error.
    Card,
    Stopped,
    /// List and signature don't belong together, twice, and there is no earlier list.
    NotReady,
    /// Signed by us, but nothing this app can use.
    List(Invalid),
}

/// An address that passed the check. There is no other way to get one, so nothing else can be asked for.
#[derive(Clone, PartialEq, Eq)]
pub struct Address(String);

impl std::fmt::Debug for Address {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.0.split('?').next().unwrap_or_default())
    }
}

impl Address {
    pub fn check(url: &str) -> Result<Address, Failure> {
        // Only plain letters: a character that two programs read differently could name another host to one of them.
        let plain = url.len() <= MAX_ADDRESS && url.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b'\\' | b'"' | b'<' | b'>' | b'#'));
        let rest = url.strip_prefix("https://").filter(|_| plain).ok_or(Failure::NotAllowed)?;
        // The whole part before the path has to be the host: no name, no password, no port.
        let host = rest.split(['/', '?']).next().unwrap_or_default();
        if HOSTS.contains(&host) { Ok(Address(url.to_string())) } else { Err(Failure::NotAllowed) }
    }

    /// Where `location` leads from here.
    fn next(&self, location: &str) -> Result<Address, Failure> {
        if location.starts_with('/') && !location.starts_with("//") {
            let host = self.0["https://".len()..].split(['/', '?']).next().unwrap_or_default();
            return Address::check(&format!("https://{host}{location}"));
        }
        Address::check(location)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The part of an answer that comes before the file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Head {
    pub status: u16,
    pub location: Option<String>,
    pub length: Option<u64>,
    pub range: Option<String>,
}

/// What follows the head.
pub trait Body {
    /// Like `Read::read`: 0 is the end, and only a complete answer ends with it.
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, Failure>;
}

/// Sends one request and follows nothing.
pub trait Wire {
    /// Asks for `address` from byte `from` on (0: the whole file).
    fn ask<'a>(&'a self, address: &Address, from: u64, stop: &'a AtomicBool) -> Result<(Head, Box<dyn Body + 'a>), Failure>;
}

/// Asks, and follows up to [`MAX_REDIRECTS`] redirects, each one checked before it is asked.
fn follow<'a>(wire: &'a dyn Wire, url: &str, from: u64, stop: &'a AtomicBool) -> Result<(Head, Box<dyn Body + 'a>), Failure> {
    let mut address = Address::check(url)?;
    for hop in 0.. {
        if stop.load(Ordering::Relaxed) {
            return Err(Failure::Stopped);
        }
        let (head, body) = wire.ask(&address, from, stop)?;
        if !matches!(head.status, 301 | 302 | 303 | 307 | 308) {
            return Ok((head, body));
        }
        if hop == MAX_REDIRECTS {
            return Err(Failure::TooManyRedirects);
        }
        address = address.next(head.location.as_deref().ok_or(Failure::Answer)?)?;
    }
    unreachable!("the loop returns at the last redirect")
}

/// The status of an answer that brings no file.
fn no_file(status: u16) -> Failure {
    if matches!(status, 404 | 410) { Failure::Missing } else { Failure::Answer }
}

/// A small file into memory, at most `max` bytes of it.
fn small(wire: &dyn Wire, url: &str, max: u64, stop: &AtomicBool) -> Result<Vec<u8>, Failure> {
    let (head, mut body) = follow(wire, url, 0, stop)?;
    if head.status != 200 {
        return Err(no_file(head.status));
    }
    if head.length.is_some_and(|n| n > max) {
        return Err(Failure::TooBig);
    }
    let (mut out, mut buf) = (Vec::new(), [0u8; 8 << 10]);
    loop {
        match body.read(&mut buf)? {
            0 => return Ok(out),
            n if (out.len() + n) as u64 > max => return Err(Failure::TooBig),
            n => out.extend_from_slice(&buf[..n]),
        }
    }
}

/// A checked list and the address it came from: it never stands in for one of the other channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    from: String,
    pub list: SignedList,
}

/// The channel's list, or the last checked one when the channel is being changed right now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fetched {
    New(Listed),
    Kept(Listed),
}

/// Fetches list and signature. They are two files, so while a release goes out they may not fit together: both are
/// fetched once more then, and after that the last checked list counts.
pub fn fetch_list(wire: &dyn Wire, key: &[u8; 32], kept: Option<&Listed>, stop: &AtomicBool) -> Result<Fetched, Failure> {
    fetch_from(list_url(), wire, key, kept, stop)
}

fn fetch_from(url: String, wire: &dyn Wire, key: &[u8; 32], kept: Option<&Listed>, stop: &AtomicBool) -> Result<Fetched, Failure> {
    for _ in 0..2 {
        let pair = small(wire, &url, MAX_LIST, stop).and_then(|raw| Ok((raw, small(wire, &format!("{url}.sig"), MAX_SIG, stop)?)));
        match pair {
            Ok((raw, sig)) => match SignedList::read(&raw, &sig, key) {
                Ok(list) => return Ok(Fetched::New(Listed { from: url, list })),
                Err(Invalid::Signature | Invalid::Size) => {}
                Err(why) => return Err(Failure::List(why)),
            },
            // One of the two isn't there yet.
            Err(Failure::Missing) => {}
            Err(why) => return Err(why),
        }
    }
    kept.filter(|k| k.from == url).cloned().map(Fetched::Kept).ok_or(Failure::NotReady)
}

/// The file a download has to become.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Want {
    pub target: String,
    pub size: u64,
    pub sha256: String,
}

impl Want {
    pub fn of(package: &Package) -> Want {
        Want { target: package.needs.target.clone(), size: package.size, sha256: package.sha256.clone() }
    }

    /// What stands at the start of its unfinished downloads, always [`Part::HEADER`] bytes.
    fn header(&self) -> Vec<u8> {
        let mut line = ["pocket-ui-addon-part/1", &self.target, &self.size.to_string(), &self.sha256].join(" ").into_bytes();
        line.resize(Part::HEADER as usize - 1, b' ');
        line.push(b'\n');
        line
    }
}

/// An unfinished download on the card, bound to one [`Want`] by its name and its own first bytes.
///
/// The files of one package are `<sha256>.part`, `<sha256>.1.part`, `<sha256>.2.part` and so on. The header says what a file
/// was meant to become, not that the bytes after it are still the ones we wrote. So a file that was there before is never
/// written to, cut or removed, only the one this download has created itself. The newest one that can be used is the one to
/// go on with: after a new beginning, a damaged older one doesn't get in the way again.
#[derive(Debug)]
pub struct Part {
    folder: PathBuf,
    want: Want,
    /// Where the bytes so far are: an earlier file, open for reading only, or our `own`. None: there are none yet.
    file: Option<File>,
    own: bool,
    have: u64,
    /// The number after all that are there.
    next: u32,
}

impl Part {
    /// The package starts after this many bytes of the file.
    pub const HEADER: u64 = 256;
    const MAX_NUMBER: u32 = 99_999;

    /// Finds what `folder` has of `want`: all of it, checked, or else a beginning to go on with. Changes nothing there.
    pub fn open(folder: &Path, want: &Want) -> Result<Part, Failure> {
        let mut part = Part { folder: folder.to_path_buf(), want: want.clone(), file: None, own: false, have: 0, next: 0 };
        let mut numbers = Vec::new();
        for entry in std::fs::read_dir(folder).map_err(card)? {
            numbers.extend(entry.map_err(card)?.file_name().to_str().and_then(|name| part.number(name)));
        }
        numbers.sort_unstable_by(|a, b| b.cmp(a));
        part.next = numbers.first().map_or(0, |newest| newest + 1);
        for number in numbers {
            let Some((mut file, have)) = part.earlier(number) else { continue };
            if have == want.size {
                // Damaged, unreadable or somebody else's: it stays as it is, and doesn't count.
                if sha256_of(&mut file).is_ok_and(|sha256| sha256 == want.sha256) {
                    (part.file, part.have) = (Some(file), have);
                    break;
                }
            } else if part.file.is_none() {
                (part.file, part.have) = (Some(file), have);
            }
        }
        Ok(part)
    }

    fn name(&self, number: u32) -> String {
        if number == 0 { format!("{}.part", self.want.sha256) } else { format!("{}.{number}.part", self.want.sha256) }
    }

    fn number(&self, name: &str) -> Option<u32> {
        let middle = name.strip_prefix(self.want.sha256.as_str())?.strip_suffix(".part")?;
        let number = if middle.is_empty() { 0 } else { middle.strip_prefix('.')?.parse().ok()? };
        (number <= Part::MAX_NUMBER && self.name(number) == name).then_some(number)
    }

    /// An earlier file with the right header and no more bytes than the package has, open at the package's first byte.
    fn earlier(&self, number: u32) -> Option<(File, u64)> {
        let mut file = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.folder.join(self.name(number))).ok()?;
        let meta = file.metadata().ok().filter(|m| m.is_file())?;
        let mut header = [0; Part::HEADER as usize];
        file.read_exact(&mut header).ok()?;
        let have = meta.len().checked_sub(Part::HEADER)?;
        (header[..] == self.want.header() && have <= self.want.size).then_some((file, have))
    }

    /// Our own file, open after the last byte that has arrived. The first call creates it, under a name nothing has yet,
    /// and copies what an earlier one brought.
    fn own(&mut self) -> Result<&mut File, Failure> {
        if !self.own {
            let mut file = self.create()?;
            file.write_all(&self.want.header()).map_err(card)?;
            if let Some(earlier) = &mut self.file {
                earlier.seek(SeekFrom::Start(Part::HEADER)).map_err(card)?;
                if !io::copy(&mut earlier.take(self.have), &mut file).is_ok_and(|n| n == self.have) {
                    // It can't be read, or the card is full. Without the copy the next try starts over.
                    let _ = file.set_len(Part::HEADER);
                    return Err(Failure::Card);
                }
            }
            (self.file, self.own) = (Some(file), true);
        }
        self.file.as_mut().ok_or(Failure::Card)
    }

    fn create(&mut self) -> Result<File, Failure> {
        while self.next <= Part::MAX_NUMBER {
            let path = self.folder.join(self.name(self.next));
            self.next += 1;
            match OpenOptions::new().read(true).write(true).create_new(true).mode(0o644).open(path) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                file => return file.map_err(card),
            }
        }
        Err(Failure::Card)
    }

    /// The bytes of the package that have arrived.
    pub fn have(&self) -> u64 {
        self.have
    }

    /// Whether all of it is there. [`Part::open`] and [`Part::finish`] let only the right bytes count as that.
    fn complete(&self) -> bool {
        self.have == self.want.size
    }

    /// Back to the first byte. Only our own file is cut, an earlier one is just put aside.
    fn restart(&mut self) -> Result<(), Failure> {
        self.have = 0;
        match &mut self.file {
            Some(own) if self.own => {
                own.set_len(Part::HEADER).map_err(card)?;
                own.seek(SeekFrom::Start(Part::HEADER)).map_err(card)?;
            }
            earlier => *earlier = None,
        }
        Ok(())
    }

    /// Adds what `body` brings, up to the size that was agreed on.
    fn take(&mut self, body: &mut dyn Body, stop: &AtomicBool, progress: &dyn Fn(u64)) -> Result<(), Failure> {
        let mut buf = vec![0u8; 64 << 10];
        loop {
            if stop.load(Ordering::Relaxed) {
                return Err(Failure::Stopped);
            }
            let n = body.read(&mut buf)?;
            if n == 0 {
                break;
            }
            // Before the size is checked: after a try that brought too much, the next one starts over.
            self.own()?;
            if self.have + n as u64 > self.want.size {
                self.restart()?;
                return Err(Failure::TooBig);
            }
            self.own()?.write_all(&buf[..n]).map_err(card)?;
            self.have += n as u64;
            progress(self.have);
        }
        if self.have == self.want.size { Ok(()) } else { Err(Failure::Broke) }
    }

    /// Whether our own file now is the package the list names, read back from it. If not, it starts over.
    fn finish(&mut self) -> Result<bool, Failure> {
        let file = self.own()?;
        file.sync_all().map_err(card)?;
        file.seek(SeekFrom::Start(Part::HEADER)).map_err(card)?;
        if sha256_of(file)? == self.want.sha256 {
            return Ok(true);
        }
        self.restart()?;
        Ok(false)
    }

    /// The checked package, from its first byte on.
    fn package(self) -> Result<File, Failure> {
        let mut file = self.file.filter(|_| self.have == self.want.size).ok_or(Failure::Damaged)?;
        file.seek(SeekFrom::Start(Part::HEADER)).map_err(card)?;
        Ok(file)
    }
}

fn card(_: io::Error) -> Failure {
    Failure::Card
}

fn sha256_of(file: &mut File) -> Result<String, Failure> {
    let (mut hasher, mut buf) = (Sha256::new(), vec![0u8; 256 << 10]);
    loop {
        match file.read(&mut buf).map_err(card)? {
            0 => return Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect()),
            n => hasher.update(&buf[..n]),
        }
    }
}

/// Whether the server goes on at byte `from` of a file of `size` bytes, and brings it to its end.
fn goes_on_at(range: Option<&str>, from: u64, size: u64) -> bool {
    let read = |range: &str| {
        let (span, total) = range.strip_prefix("bytes ")?.split_once('/')?;
        let (first, last) = span.split_once('-')?;
        Some((first.parse().ok()?, last.parse().ok()?, total.parse().ok()?))
    };
    range.and_then(read) == Some((from, size - 1, size))
}

/// Downloads a package into `folder`, or goes on with it, and gives it back open at its first byte: complete and with the
/// hash the list names. The package's files keep their `.part` names. The caller may remove those whose bytes the package
/// proves, and leaves the others. `progress` hears the bytes so far.
/// `folder` may be one in memory, for a handheld that shouldn't use Wi-Fi and the card at the same time.
pub fn download(wire: &dyn Wire, package: &Package, folder: &Path, stop: &AtomicBool, progress: &dyn Fn(u64)) -> Result<File, Failure> {
    let mut part = Part::open(folder, &Want::of(package))?;
    if part.complete() {
        return part.package();
    }
    let (url, size) = (package.url(), package.size);
    // An earlier part may be damaged, or no longer what the server has: that is worth one new beginning.
    let mut may_restart = part.have > 0;
    loop {
        progress(part.have);
        let (head, mut body) = follow(wire, &url, part.have, stop)?;
        match head.status {
            200 => {
                if head.length.is_some_and(|n| n != size) {
                    return Err(Failure::Answer);
                }
                // The whole file, also when only the rest was asked for.
                part.restart()?;
            }
            206 if part.have > 0 && goes_on_at(head.range.as_deref(), part.have, size) => {}
            416 if may_restart => {
                may_restart = false;
                part.restart()?;
                continue;
            }
            status => return Err(no_file(status)),
        }
        let went_on = part.have > 0;
        part.take(&mut *body, stop, progress)?;
        if part.finish()? {
            return part.package();
        }
        if !(went_on && may_restart) {
            return Err(Failure::Damaged);
        }
        may_restart = false;
    }
}

/// Reads `path` when it is a plain file of at most `max` bytes. None: there is nothing like that.
fn card_file(path: &Path, max: u64) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    open_on_card(path)?.take(max + 1).read_to_end(&mut out).ok()?;
    (out.len() as u64 <= max).then_some(out)
}

fn open_on_card(path: &Path) -> Option<File> {
    let file = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path).ok()?;
    file.metadata().is_ok_and(|m| m.is_file()).then_some(file)
}

/// The newest list signed by us that lies in one of `places` (`update::card::places`) with its signature beside it.
/// It counts no more than one from the network: [`super::channel::Known::admit`] decides about both.
pub fn list_on_card(places: &[PathBuf], key: &[u8; 32]) -> Option<SignedList> {
    let read = |dir: &PathBuf| {
        let raw = card_file(&dir.join(super::catalog::LIST_FILE), MAX_LIST)?;
        let sig = card_file(&dir.join(format!("{}.sig", super::catalog::LIST_FILE)), MAX_SIG)?;
        SignedList::read(&raw, &sig, key).ok()
    };
    places.iter().filter_map(read).max_by_key(|l| l.list.serial)
}

/// The package from one of `places`, copied into `folder` and checked like a download. The player's own file is only
/// read, never changed or removed. [`Failure::Missing`]: it isn't there. [`Failure::Damaged`]: only broken copies are.
pub fn copy_from_card(package: &Package, places: &[PathBuf], folder: &Path, stop: &AtomicBool, progress: &dyn Fn(u64)) -> Result<File, Failure> {
    struct OnCard(File);
    impl Body for OnCard {
        fn read(&mut self, buf: &mut [u8]) -> Result<usize, Failure> {
            self.0.read(buf).map_err(card)
        }
    }
    let mut part = Part::open(folder, &Want::of(package))?;
    if part.complete() {
        return part.package();
    }
    let mut why = Failure::Missing;
    for place in places {
        let Some(file) = open_on_card(&place.join(package.file_name())) else { continue };
        part.restart()?;
        match part.take(&mut OnCard(file), stop, progress) {
            Err(Failure::Stopped) => return Err(Failure::Stopped),
            Err(Failure::Card) => why = Failure::Card,
            Ok(()) if part.finish()? => return part.package(),
            _ => why = Failure::Damaged,
        }
    }
    Err(why)
}

#[cfg(test)]
#[path = "transport_tests.rs"]
mod tests;
