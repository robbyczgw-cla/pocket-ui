//! Where each film is, written down while it plays: one folder per session, only ever appended to.
//!
//! A single file that every title overwrites loses the last one's place when the next begins. Here every entry is a line of
//! its own with a checksum, and `progress` takes them over later. A line that was cut off costs only itself.
//!
//! **Readable is not saved.** After an I/O error a line can sit in memory only. So every line says up to which number the
//! writer itself saw a clean sync (`ok`), and only that counts as proof when another copy is about to be deleted.

use super::identity::{Key, Media};
use crate::durable;
use crate::fsutil::dirfd::{DirFd, EntryKind, FileLock};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::time::{Duration, Instant};

/// A segment this long gets a successor.
const SEGMENT: u64 = 256 << 10;
/// A line with its end.
const MAX_LINE: usize = 16 << 10;
/// A longer path gets no saved place.
pub const MAX_NAME: usize = 4 << 10;
/// Titles kept in memory while the card refuses to write.
const MAX_WAITING: usize = 64;
/// More than the largest segment: all waiting titles at once.
const MAX_READ: u64 = 4 << 20;
/// How often a card that refused is tried again.
pub const RETRY: Duration = Duration::from_secs(10);
/// So long without a saved entry, and the player is told.
pub const TELL_AFTER: Duration = Duration::from_secs(20);
const LOCK: &str = "lock";

/// What made an entry due.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Why {
    /// Every ten seconds.
    Tick,
    Pause,
    Seek,
    /// The last one of a title before the next begins.
    Switch,
    Sleep,
    End,
    #[serde(other)]
    Other,
}

/// Where a title is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub item: Media,
    /// The last moment that was really heard or seen.
    pub pos_ms: u64,
    pub dur_ms: u64,
    pub done: bool,
    #[serde(default)]
    pub audio: String,
    #[serde(default)]
    pub sub: String,
    /// Unix time, for a person to read. It never decides anything.
    pub at: i64,
}

/// A line of the journal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// Epoch, session and number in it: these three decide what is newer.
    pub e: u64,
    pub s: u64,
    pub n: u64,
    /// The highest number the writer saw synced when it wrote this.
    pub ok: u64,
    pub why: Why,
    #[serde(flatten)]
    pub note: Note,
}

/// The first line of every segment but the first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Head {
    seg: u32,
    /// The segment before this one is finished: its length and SHA-256.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prev_len: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prev_sha256: Option<String>,
    /// The segment before this one took an error, or a sync that proves nothing. What `ok` says does not reach over it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    torn: Option<u32>,
    ok: u64,
}

/// `<crc32> <json>\n`
fn line(value: &impl Serialize) -> io::Result<Vec<u8>> {
    let json = serde_json::to_vec(value)?;
    let mut out = format!("{:08x} ", crc32fast::hash(&json)).into_bytes();
    out.extend_from_slice(&json);
    out.push(b'\n');
    Ok(out)
}

/// The JSON of a line whose checksum is right.
fn checked(line: &[u8]) -> Option<&[u8]> {
    let (sum, json) = (line.get(..9)?, &line[9..]);
    (sum == format!("{:08x} ", crc32fast::hash(json)).as_bytes()).then_some(json)
}

fn folder(epoch: u64, session: u64) -> String {
    format!("e{epoch}-s{session}")
}

fn segment_name(no: u32) -> String {
    format!("{no:03}.log")
}

// ---- writing ----

struct Open {
    no: u32,
    file: File,
    len: u64,
    sha: Sha256,
}

/// What became of an entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stored {
    pub n: u64,
    /// It is on the card, and the kernel would have said otherwise. False: it is kept and tried again.
    pub durable: bool,
}

/// The path is too long to be saved ([`MAX_NAME`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NameTooLong;

/// The one who writes: the player's process, from its start to its end. Made by `progress::Store::begin`. Every call waits
/// for the card, so it lives on a thread of its own; the film never waits for it.
pub struct Session {
    dir: DirFd,
    _lock: FileLock,
    epoch: u64,
    number: u64,
    /// Numbers given out, and synced.
    n: u64,
    ok: u64,
    open: Option<Open>,
    next_segment: u32,
    torn: Option<u32>,
    /// The newest entry of each title that isn't on the card.
    waiting: BTreeMap<Key, (u64, Why, Note)>,
    failing_since: Option<Instant>,
    retry_at: Option<Instant>,
    /// [`SEGMENT`]; tests take a smaller one.
    pub(super) segment: u64,
}

impl Session {
    /// The folder of a number nobody ever had. `progress` holds its lock around this and has recorded the number.
    pub(super) fn create(journal: &DirFd, epoch: u64, number: u64) -> io::Result<Session> {
        let (dir, synced) = durable::make_dir(journal, &folder(epoch, number))?;
        synced.proof()?;
        let lock = dir.try_flock_exclusive(OsStr::new(LOCK))?;
        Ok(Session {
            dir,
            _lock: lock,
            epoch,
            number,
            n: 0,
            ok: 0,
            open: None,
            next_segment: 0,
            torn: None,
            waiting: BTreeMap::new(),
            failing_since: None,
            retry_at: None,
            segment: SEGMENT,
        })
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn number(&self) -> u64 {
        self.number
    }

    /// Saves where a title is. The last entry of one title goes in before the first of the next.
    pub fn store(&mut self, note: Note, why: Why, now: Instant) -> Result<Stored, NameTooLong> {
        let n = self.n + 1;
        let record = Record { e: self.epoch, s: self.number, n, ok: self.ok, why, note };
        if record.note.item.rel.len() > MAX_NAME || line(&record).map_or(true, |l| l.len() > MAX_LINE) {
            return Err(NameTooLong);
        }
        self.n = n;
        self.waiting.insert(record.note.item.key(), (n, why, record.note));
        while self.waiting.len() > MAX_WAITING {
            let oldest = self.waiting.iter().min_by_key(|(_, (n, ..))| *n).map(|(k, _)| k.clone());
            oldest.and_then(|k| self.waiting.remove(&k));
        }
        // Before sleep and at the end there is no later.
        let durable = self.save(now, matches!(why, Why::Sleep | Why::End));
        Ok(Stored { n, durable })
    }

    /// Time passes: entries the card refused are tried again when they are due.
    pub fn tick(&mut self, now: Instant) {
        self.save(now, false);
    }

    /// Nothing could be saved for a while: "Your place can't be saved right now."
    pub fn in_trouble(&self, now: Instant) -> bool {
        self.failing_since.is_some_and(|since| now.duration_since(since) >= TELL_AFTER)
    }

    /// The end of the session. False when something isn't on the card for certain.
    pub fn finish(mut self, now: Instant) -> bool {
        self.save(now, true);
        self.ok == self.n
    }

    /// True when all entries are on the card.
    fn save(&mut self, now: Instant, at_once: bool) -> bool {
        if self.waiting.is_empty() {
            return true;
        }
        if !at_once && self.retry_at.is_some_and(|at| now < at) {
            return false;
        }
        match self.write_waiting() {
            Ok(()) => {
                self.waiting.clear();
                self.failing_since = None;
                self.retry_at = None;
                true
            }
            Err(e) => {
                eprintln!("pocket media: session {}: {e}", self.number);
                self.failing_since.get_or_insert(now);
                self.retry_at = Some(now + RETRY);
                false
            }
        }
    }

    /// Writes what waits, each entry with the number it was given. After an error, short write or full card included, the
    /// segment is not touched again; the next try makes a new one. A sync that proves nothing is an error like any other.
    fn write_waiting(&mut self) -> io::Result<()> {
        let mut entries: Vec<&(u64, Why, Note)> = self.waiting.values().collect();
        entries.sort_by_key(|(n, ..)| *n);
        let last = entries.last().map_or(self.ok, |(n, ..)| *n);
        let mut lines = Vec::new();
        for (n, why, note) in entries {
            lines.extend(line(&Record { e: self.epoch, s: self.number, n: *n, ok: self.ok, why: *why, note: note.clone() })?);
        }
        let open = match self.open.take() {
            Some(mut open) if open.len + lines.len() as u64 <= self.segment => {
                self.torn = Some(open.no);
                durable::append(&open.file, open.len, &lines)?.proof()?;
                open.len += lines.len() as u64;
                open.sha.update(&lines);
                open
            }
            full => {
                let no = self.next_segment;
                self.next_segment += 1;
                let head = match (full, self.torn) {
                    (Some(prev), _) => {
                        let sha = durable::hex(&prev.sha.finalize());
                        Some(Head { seg: no, prev_len: Some(prev.len), prev_sha256: Some(sha), torn: None, ok: self.ok })
                    }
                    (None, Some(torn)) => Some(Head { seg: no, prev_len: None, prev_sha256: None, torn: Some(torn), ok: self.ok }),
                    (None, None) => None,
                };
                let mut bytes = head.map_or(Ok(Vec::new()), |h| line(&h))?;
                bytes.extend_from_slice(&lines);
                self.torn = Some(no);
                let (file, synced) = durable::create_new(&self.dir, &segment_name(no), &bytes)?;
                synced.proof()?;
                Open { no, file, len: bytes.len() as u64, sha: Sha256::new_with_prefix(&bytes) }
            }
        };
        self.torn = None;
        self.open = Some(open);
        self.ok = last;
        Ok(())
    }
}

// ---- reading ----

/// A segment as it was read.
pub(super) struct Segment {
    no: u32,
    len: u64,
    sha: String,
    head: Option<Head>,
    pub records: Vec<Record>,
    /// Holds lines with a good checksum that we don't understand, from a later version: never deleted while they count.
    pub strange: bool,
}

impl Segment {
    fn parse(no: u32, epoch: u64, session: u64, bytes: &[u8]) -> Segment {
        let mut out = Segment { no, len: bytes.len() as u64, sha: durable::sha256_hex(bytes), head: None, records: Vec::new(), strange: false };
        for json in bytes.split_inclusive(|&b| b == b'\n').filter_map(|l| checked(l.strip_suffix(b"\n")?)) {
            if let Ok(r) = serde_json::from_slice::<Record>(json) {
                if (r.e, r.s) == (epoch, session) {
                    out.records.push(r);
                    continue;
                }
            } else if let Ok(h) = serde_json::from_slice::<Head>(json) {
                if h.seg == no && out.head.is_none() {
                    out.head = Some(h);
                    continue;
                }
            }
            out.strange = true;
        }
        out
    }

    pub fn name(&self) -> String {
        segment_name(self.no)
    }
}

/// A session's folder as it was read.
pub(super) struct Journal {
    pub epoch: u64,
    pub session: u64,
    pub dir: DirFd,
    /// Its lock: the writer is gone, and what was read is all there will ever be. None: it still writes, or nobody asked.
    pub ended: Option<FileLock>,
    pub segments: Vec<Segment>,
    /// Something in the folder couldn't be read, or isn't ours: the folder stays.
    pub rest: bool,
    /// It was a segment that couldn't be read. Nobody knows which places are in it.
    pub unread: bool,
}

impl Journal {
    pub fn name(&self) -> String {
        folder(self.epoch, self.session)
    }

    /// The segment's end is known: its successor names its length and checksum, so nothing is written there any more.
    fn successor(&self, seg: &Segment) -> Option<&Head> {
        let head = self.segments.iter().find(|s| s.no == seg.no + 1)?.head.as_ref()?;
        (head.torn.is_none() && head.prev_len == Some(seg.len) && head.prev_sha256.as_ref() == Some(&seg.sha)).then_some(head)
    }

    pub fn closed(&self, seg: &Segment) -> bool {
        self.successor(seg).is_some()
    }

    /// Entry `n` of this segment is on the card for certain: a line of the **same** segment says so, or the head that
    /// closes it. Never one behind an error.
    pub fn proves(&self, seg: &Segment, n: u64) -> bool {
        seg.records.iter().any(|r| r.ok >= n) || self.successor(seg).is_some_and(|h| h.ok >= n)
    }
}

/// The sessions there are: epoch and number. Any other name is not ours.
pub(super) fn sessions(journal: &DirFd) -> io::Result<Vec<(u64, u64)>> {
    let ours = |name: &str| {
        let (e, s) = name.strip_prefix('e')?.split_once("-s")?;
        let (e, s) = (e.parse().ok()?, s.parse().ok()?);
        (folder(e, s) == name).then_some((e, s))
    };
    let entries = journal.read_all_entries()?;
    Ok(entries.iter().filter(|e| e.kind == EntryKind::Dir).filter_map(|e| ours(e.name.to_str()?)).collect())
}

#[cfg(test)]
thread_local! {
    /// Tests: happens between the two steps of the next [`read`], asking for the lock and reading.
    pub(super) static MEANWHILE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}

/// Reads a session, `take` with its lock if nobody has it. The lock comes **first**: what the writer added before it let go
/// is in what is read after. None when the folder is gone.
pub(super) fn read(journal: &DirFd, (epoch, session): (u64, u64), take: bool) -> io::Result<Option<Journal>> {
    let dir = match journal.open_subdir(OsStr::new(&folder(epoch, session))) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    let ended = match take.then(|| dir.try_flock_exclusive(OsStr::new(LOCK))).transpose() {
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => None,
        other => other?,
    };
    #[cfg(test)]
    if let Some(meanwhile) = MEANWHILE.take() {
        meanwhile();
    }
    let mut out = Journal { epoch, session, dir, ended, segments: Vec::new(), rest: false, unread: false };
    for entry in out.dir.read_all_entries()? {
        let name = entry.name.to_string_lossy();
        let no = name.strip_suffix(".log").and_then(|n| n.parse().ok()).filter(|n| segment_name(*n) == name);
        match (no, entry.kind) {
            (Some(no), EntryKind::File) => match durable::read(&out.dir, &name, MAX_READ) {
                Ok(bytes) => out.segments.push(Segment::parse(no, epoch, session, &bytes)),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => {
                    eprintln!("pocket media: {}/{name}: {e}", folder(epoch, session));
                    (out.rest, out.unread) = (true, true);
                }
            },
            _ => out.rest |= name != LOCK,
        }
    }
    out.segments.sort_by_key(|s| s.no);
    Ok(Some(out))
}
