//! The saved places: what the player's journals say (`journal`), taken over into one list, `media_progress.json`.
//!
//! ```text
//! <data>/media_progress.json, .bak           the list, twice
//! <data>/media_progress.next.json            a new list on its way in (clear, restore, repair)
//! <data>/media/lock                          one at a time: giving out a number, taking over, clearing, restoring
//! <data>/media/floor-a.json, floor-b.json    the floor: the epoch that counts, the highest session number
//! <data>/media/journal/e3-s42/               one session (`journal`)
//! <data>/media/journal/sweep                 segments are being deleted, and not all of that is on the card yet
//! ```
//!
//! Three rules keep a place from getting lost or coming back from the dead.
//!
//! An entry counts when its **epoch** is the floor's, and among those the higher (session, number) wins. Times decide
//! nothing, and a smaller position is fine: that is someone who went back.
//!
//! A segment of a journal goes only when **every** entry in it is covered elsewhere for certain. Taking over the end of a
//! session is no reason of its own.
//!
//! Clearing and restoring switch at the **floor**, not at the list. So it is settled what no longer counts before a copy is
//! replaced or a journal deleted. If the floor can't say what counts, nothing is written, taken over or deleted, and the
//! player is asked.
//!
//! The order of locks is always the store's, then a session's.

use super::identity::{Key, Kind, Media};
use super::journal::{self, Journal, Session};
use crate::durable::{self, Change, Found, HoldError, SlotError, SlotWriter, TwoSlots};
use crate::fsutil::dirfd::{DirFd, FileLock};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The list's file name, the only one a backup knows.
pub const FILE: &str = "media_progress.json";
const BAK: &str = "media_progress.json.bak";
const NEXT: &str = "media_progress.next.json";
const DAMAGED: [&str; 2] = ["media_progress.damaged-1.json", "media_progress.damaged-2.json"];
const FLOOR: [&str; 2] = ["floor-a.json", "floor-b.json"];
const FLOOR_SIZE: usize = 4 << 10;
const SWEEP: &str = "sweep";

const SCHEMA: u64 = 1;
pub const MAX_ITEMS: usize = 5000;
/// The whole file. No longer one is ever written ([`List::to_bytes`]).
const MAX_BYTES: usize = 2 << 20;
/// Left free by new titles, so that those already in the list can still change.
const HEADROOM: usize = 128 << 10;
/// Clear and restore wait so long for the player to stop.
const STOP_WAIT: Duration = Duration::from_secs(3);
/// A look at the list waits so long for whoever is changing it.
const LOOK_WAIT: Duration = Duration::from_secs(2);

/// A saved place.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    #[serde(flatten)]
    pub media: Media,
    pub pos_ms: u64,
    pub dur_ms: u64,
    pub done: bool,
    pub s: u64,
    pub n: u64,
    pub at: i64,
    #[serde(default)]
    pub audio: String,
    #[serde(default)]
    pub sub: String,
}

impl Item {
    fn of(r: &journal::Record) -> Item {
        let n = r.note.clone();
        Item { media: n.item, pos_ms: n.pos_ms, dur_ms: n.dur_ms, done: n.done, s: r.s, n: r.n, at: n.at, audio: n.audio, sub: n.sub }
    }

    /// What decides which of two is newer, and [`identity::resume`](super::identity::resume)'s number.
    pub fn number(&self) -> (u64, u64) {
        (self.s, self.n)
    }
}

/// What a series is played with: picture, sound and subtitles.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Series {
    pub kind: Kind,
    pub root: String,
    pub rel: String,
    #[serde(default)]
    pub look: String,
    #[serde(default)]
    pub audio: String,
    #[serde(default)]
    pub sub: String,
}

/// A title the player took out of the list. Entries up to this number are still in a journal and don't count.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Gone {
    #[serde(flatten)]
    key: Key,
    s: u64,
    n: u64,
}

/// `media_progress.json` as text.
#[derive(Serialize, Deserialize)]
struct Text {
    schema: u64,
    epoch: u64,
    next_s: u64,
    items: Vec<Item>,
    #[serde(default)]
    series: Vec<Series>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    gone: Vec<Gone>,
}

/// The list in memory.
#[derive(Clone, Debug, Default)]
struct List {
    epoch: u64,
    next_s: u64,
    items: BTreeMap<Key, Item>,
    series: Vec<Series>,
    gone: BTreeMap<Key, (u64, u64)>,
}

type Items = BTreeMap<Key, Item>;

/// Puts `item` in unless there is a newer one of its title.
fn newest(items: &mut Items, item: Item) {
    let key = item.media.key();
    if items.get(&key).is_none_or(|have| have.number() < item.number()) {
        items.insert(key, item);
    }
}

fn len_of(value: &impl Serialize) -> usize {
    serde_json::to_vec(value).map_or(0, |v| v.len() + 1)
}

impl List {
    fn from_text(t: Text) -> List {
        let mut items = Items::new();
        t.items.into_iter().for_each(|i| newest(&mut items, i));
        let gone = t.gone.into_iter().map(|g| (g.key, (g.s, g.n))).collect();
        List { epoch: t.epoch, next_s: t.next_s, items, series: t.series, gone }
    }

    fn text(&self, items: Vec<Item>) -> Text {
        let gone = self.gone.iter().map(|(k, (s, n))| Gone { key: k.clone(), s: *s, n: *n }).collect();
        Text { schema: SCHEMA, epoch: self.epoch, next_s: self.next_s, items, series: self.series.clone(), gone }
    }

    /// The length of the file, with room for the epoch and number to grow: a list that fits once can always be written again.
    fn size(&self) -> usize {
        let rest = Text { epoch: u64::MAX, next_s: u64::MAX, ..self.text(Vec::new()) };
        len_of(&rest) + self.items.values().map(len_of).sum::<usize>()
    }

    /// The file. Every list goes through here on its way to the card, so this is where the limits are kept.
    fn to_bytes(&self) -> Result<Vec<u8>, Trouble> {
        if self.items.len() > MAX_ITEMS || self.size() > MAX_BYTES {
            return Err(Trouble::Full);
        }
        Ok(serde_json::to_vec(&self.text(self.items.values().cloned().collect())).map_err(io::Error::from)?)
    }

    /// The list holds every place that counts, so nothing is lost with the journals.
    fn holds_all_of(&self, journals: &[Journal]) -> Result<(), Trouble> {
        for j in journals.iter().filter(|j| j.epoch == self.epoch) {
            if j.unread {
                return Err(Trouble::Card(io::Error::other(format!("{} can't be read", j.name()))));
            }
            if j.segments.iter().any(|s| s.strange) {
                return Err(Trouble::TooNew);
            }
        }
        let held = |i: &Item| self.items.get(&i.media.key()).is_some_and(|have| have.number() >= i.number());
        if self.heard(journals).values().all(held) {
            Ok(())
        } else {
            Err(Trouble::Full)
        }
    }

    /// Everything the journals say that counts, the newest of each title.
    fn heard(&self, journals: &[Journal]) -> Items {
        let mut out = Items::new();
        for r in journals.iter().flat_map(|j| &j.segments).flat_map(|s| &s.records).filter(|r| r.e == self.epoch) {
            let item = Item::of(r);
            if self.gone.get(&item.media.key()).is_none_or(|gone| *gone < item.number()) {
                newest(&mut out, item);
            }
        }
        out
    }

    /// Takes `heard` in. Titles already in the list are always kept up to date; a new one only while there is room, and
    /// nothing is pushed out for it. What didn't fit is returned: it stays in its journal and is shown all the same.
    fn take(&mut self, heard: Items) -> Items {
        let mut size = self.size();
        let mut left = Items::new();
        let mut new: Vec<(Key, Item)> = Vec::new();
        for (key, item) in heard {
            match self.items.get_mut(&key) {
                Some(have) if have.number() >= item.number() => {}
                Some(have) => {
                    let then = size - len_of(have) + len_of(&item);
                    if then <= MAX_BYTES {
                        size = then;
                        *have = item;
                    } else {
                        left.insert(key, item);
                    }
                }
                None => new.push((key, item)),
            }
        }
        new.sort_by_key(|(_, i)| i.number());
        for (key, item) in new {
            let then = size + len_of(&item);
            if self.items.len() < MAX_ITEMS && then <= MAX_BYTES - HEADROOM {
                size = then;
                self.items.insert(key, item);
            } else {
                left.insert(key, item);
            }
        }
        left
    }
}

/// The floor's two values. They only ever rise, no backup holds them and no restore touches them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Floor {
    /// The epoch that counts.
    min_epoch: u64,
    /// The highest session number ever given out.
    max_s: u64,
}

impl Floor {
    fn body(self) -> Vec<u8> {
        format!(r#"{{"min_epoch":{},"max_s":{}}}"#, self.min_epoch, self.max_s).into_bytes()
    }
}

/// A list file as it was read.
enum Doc {
    Missing,
    /// It was read, and it is no list.
    Damaged,
    /// The card didn't answer. It may hold anything, also the only list that counts.
    Unreadable,
    /// Written by a later version.
    TooNew,
    Good(Box<List>, Vec<u8>),
}

impl Doc {
    fn parse(bytes: Vec<u8>) -> Doc {
        #[derive(Deserialize)]
        struct Any {
            schema: u64,
        }
        match serde_json::from_slice::<Any>(&bytes) {
            Ok(Any { schema }) if schema > SCHEMA => Doc::TooNew,
            Ok(Any { schema: SCHEMA }) => match serde_json::from_slice::<Text>(&bytes) {
                Ok(t) => Doc::Good(Box::new(List::from_text(t)), bytes),
                Err(_) => Doc::Damaged,
            },
            _ => Doc::Damaged,
        }
    }

    fn read(dir: &DirFd, name: &str) -> Doc {
        match durable::read(dir, name, 2 * MAX_BYTES as u64) {
            Ok(bytes) => Doc::parse(bytes),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Doc::Missing,
            // Far too long, or no file: no error of the card.
            Err(e) if matches!(e.raw_os_error(), None | Some(libc::ELOOP)) => Doc::Damaged,
            Err(e) => {
                eprintln!("pocket media: {name}: {e}");
                Doc::Unreadable
            }
        }
    }

    fn good(&self) -> Option<(&List, &[u8])> {
        if let Doc::Good(list, bytes) = self {
            Some((list, bytes))
        } else {
            None
        }
    }

    fn list(&self) -> Option<&List> {
        self.good().map(|(list, _)| list)
    }

    fn epoch(&self) -> Option<u64> {
        self.list().map(|l| l.epoch)
    }

    fn is(&self, bytes: &[u8]) -> bool {
        matches!(self, Doc::Good(_, b) if b == bytes)
    }
}

struct Docs {
    main: Doc,
    bak: Doc,
    next: Doc,
}

impl Docs {
    fn read(data: &DirFd) -> Docs {
        Docs { main: Doc::read(data, FILE), bak: Doc::read(data, BAK), next: Doc::read(data, NEXT) }
    }

    fn all(&self) -> [&Doc; 3] {
        [&self.main, &self.bak, &self.next]
    }

    fn unclear(&self, why: Unclear) -> Trouble {
        let copies = [(Copy::Main, &self.main), (Copy::Bak, &self.bak), (Copy::Next, &self.next)];
        let latest = |list: &List| list.items.values().map(|i| i.at).max().unwrap_or(0);
        Trouble::Unclear(why, copies.iter().filter_map(|(c, d)| Some((*c, latest(d.list()?)))).collect())
    }
}

/// Why it can't be told which saved places count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unclear {
    /// The floor is damaged, or gone while there are saved places.
    Floor,
    /// A new list was on its way in, and the place of the floor that may have let it in is damaged.
    Interrupted,
    /// Something carries an epoch above the floor's.
    Ahead,
    /// Every copy that can be read is older than the floor.
    OnlyOlder,
    /// The card failed to read a list that may be the one that counts. This one can pass by itself.
    Unreadable,
}

/// A copy that can be read in an unclear state, offered to the player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Copy {
    Main,
    Bak,
    Next,
}

/// What the player chose for an unclear state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Repair {
    /// "Start fresh".
    Fresh,
    /// "Use the copy from 24 Dec".
    Use(Copy),
}

/// Why something wasn't done.
#[derive(Debug)]
pub enum Trouble {
    /// "Your watch history needs a repair." Nothing was changed, and nothing is saved until the player chose. With the copies
    /// there are, each with the time of its latest entry.
    Unclear(Unclear, Vec<(Copy, i64)>),
    /// Written by a later version: only ever read by that one.
    TooNew,
    /// The player still runs. Nothing was changed.
    Playing,
    /// Whoever waits for its turn was told to stop, or waited too long.
    GaveUp,
    /// More than the list has room for. A place that is only in a journal would be lost, or a file written that is too long.
    /// Nothing was changed.
    Full,
    /// The card refused. Nothing changed, or nothing that counts.
    Card(io::Error),
    /// A clear, restore or repair counts from now on, but the card refused one of its last steps. The next one who opens the
    /// store finishes it.
    Unfinished(io::Error),
}

impl std::fmt::Display for Trouble {
    /// For the log. What the player reads is up to the page.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Trouble::Card(e) | Trouble::Unfinished(e) => write!(f, "{FILE}: {e}"),
            other => write!(f, "{FILE}: {other:?}"),
        }
    }
}

impl From<io::Error> for Trouble {
    fn from(e: io::Error) -> Trouble {
        Trouble::Card(e)
    }
}

/// The saved places as a page shows them: the list and, on top, what the journals say.
#[derive(Clone, Debug, Default)]
pub struct View {
    pub items: Vec<Item>,
    pub series: Vec<Series>,
    /// "Your watch history is full.": something plays that found no room in the list. It is kept and shown all the same.
    pub full: bool,
}

impl View {
    fn of(list: &List, left: Items) -> View {
        let full = !left.is_empty();
        let mut items = list.items.clone();
        items.extend(left);
        View { items: items.into_values().collect(), series: list.series.clone(), full }
    }
}

enum Source {
    Main,
    Bak,
    Next,
    /// No list yet, or none that can be read.
    Nowhere,
}

enum Verdict {
    /// Pocket Media never saved anything here.
    New,
    Counts(Floor, Source),
    Unclear(Unclear),
    TooNew,
}

/// Which list counts, going by what is on the card and before anything is repaired.
fn judge(found: &Found, docs: &Docs, sessions: &[(u64, u64)]) -> Verdict {
    if docs.all().iter().any(|d| matches!(d, Doc::TooNew)) {
        return Verdict::TooNew;
    }
    let (body, alone) = match found {
        Found::Unclear(_) => return Verdict::Unclear(Unclear::Floor),
        Found::Blank => (None, false),
        Found::Both { newer, .. } => (newer.body.as_ref(), false),
        Found::One(slot) => (slot.body.as_ref(), true),
    };
    let Some(body) = body else {
        let any = !sessions.is_empty() || docs.all().iter().any(|d| !matches!(d, Doc::Missing));
        return if any { Verdict::Unclear(Unclear::Floor) } else { Verdict::New };
    };
    let Ok(floor) = serde_json::from_slice::<Floor>(body) else { return Verdict::Unclear(Unclear::Floor) };
    let min = floor.min_epoch;
    // It may be the list of a switch that only the damaged place knew of, or the only one that counts.
    if matches!(docs.next, Doc::Unreadable) {
        return Verdict::Unclear(Unclear::Unreadable);
    }
    if alone && docs.next.epoch().is_some_and(|e| e > min) {
        return Verdict::Unclear(Unclear::Interrupted);
    }
    let lists = [docs.main.epoch(), docs.bak.epoch()];
    if lists.into_iter().flatten().chain(sessions.iter().map(|(e, _)| *e)).any(|e| e > min) {
        return Verdict::Unclear(Unclear::Ahead);
    }
    let from = match lists {
        [Some(e), _] if e == min => Source::Main,
        [_, Some(e)] if e == min => Source::Bak,
        _ if docs.next.epoch() == Some(min) => Source::Next,
        [None, None] if [&docs.main, &docs.bak].iter().any(|d| matches!(d, Doc::Unreadable)) => return Verdict::Unclear(Unclear::Unreadable),
        [None, None] => Source::Nowhere,
        _ => return Verdict::Unclear(Unclear::OnlyOlder),
    };
    Verdict::Counts(floor, from)
}

/// What the store needs open while it holds the lock.
struct Held {
    data: DirFd,
    journal: DirFd,
    floor: TwoSlots,
    lock: FileLock,
}

fn floor_slots(media: DirFd) -> TwoSlots {
    TwoSlots::new(media, FLOOR, FLOOR_SIZE)
}

impl Held {
    /// The state everything starts from: judged first, then the floor confirmed in both places and its number raised above
    /// all that is in use. The lists stay as they are. Only a new one that never came to count is taken away before the floor is
    /// written, or a torn write would make it look like one that might. One that counts is brought in to the end, because the
    /// next clear or restore writes over it. So there is no new list left after this.
    fn settle(&self) -> Result<Settled<'_>, Trouble> {
        let mut docs = Docs::read(&self.data);
        let sessions = journal::sessions(&self.journal)?;
        let (mut floor, from) = match judge(&self.floor.look(), &docs, &sessions) {
            Verdict::TooNew => return Err(Trouble::TooNew),
            Verdict::Unclear(why) => return Err(docs.unclear(why)),
            Verdict::New => (Floor { min_epoch: 1, max_s: 0 }, Source::Nowhere),
            Verdict::Counts(floor, from) => (floor, from),
        };
        if docs.next.epoch().is_some_and(|e| e > floor.min_epoch) {
            durable::remove(&self.data, NEXT)?;
            durable::sync_dir(&self.data, Change::Same)?.proof()?;
            docs.next = Doc::Missing;
        }
        let current = match from {
            Source::Main => docs.main.good(),
            Source::Bak => docs.bak.good(),
            Source::Next => docs.next.good(),
            Source::Nowhere => None,
        };
        let current = current.map(|(list, bytes)| (list.clone(), bytes.to_vec()));
        let list = current.as_ref().map_or_else(|| List { epoch: floor.min_epoch, ..List::default() }, |(list, _)| list.clone());
        floor.max_s = sessions.iter().map(|(_, s)| *s).chain([list.next_s.saturating_sub(1), floor.max_s]).max().unwrap_or(0);
        let mut writer = self.floor.writer(&self.lock).map_err(|e| match e {
            SlotError::Unclear(_) => docs.unclear(Unclear::Floor),
            SlotError::Io(e) => Trouble::Card(e),
        })?;
        writer.hold(&floor.body()).map_err(|e| Trouble::Card(e.error))?;
        if let Some((list, bytes)) = current.filter(|_| docs.next.epoch().is_some()) {
            self.write_lists(&docs, &bytes)?;
            docs.main = Doc::Good(Box::new(list.clone()), bytes.clone());
            docs.bak = Doc::Good(Box::new(list), bytes);
        }
        if !matches!(docs.next, Doc::Missing) {
            durable::remove(&self.data, NEXT)?;
            durable::sync_dir(&self.data, Change::Same)?.proof()?;
            docs.next = Doc::Missing;
        }
        Ok(Settled { docs, floor, list, writer })
    }

    fn read_journals(&self, take: bool) -> io::Result<Vec<Journal>> {
        let mut out = Vec::new();
        for id in journal::sessions(&self.journal)? {
            out.extend(journal::read(&self.journal, id, take)?);
        }
        Ok(out)
    }

    /// The list in both files, each read back: only then may a journal go. Damaged files are moved aside, not written over.
    fn write_lists(&self, docs: &Docs, bytes: &[u8]) -> io::Result<()> {
        if docs.main.list().or(docs.bak.list()).is_none() {
            let mut names = DAMAGED.to_vec();
            // Free names first; two damaged files are all that is kept.
            names.sort_by_key(|n| self.data.stat_entry(OsStr::new(n)).is_ok());
            let damaged = [(&docs.main, FILE), (&docs.bak, BAK)].into_iter().filter(|(d, _)| matches!(d, Doc::Damaged));
            for ((_, file), to) in damaged.zip(names) {
                eprintln!("pocket media: {file} can't be read, kept as {to}");
                durable::rename(&self.data, file, to)?;
            }
        }
        durable::replace(&self.data, FILE, bytes)?.proof()?;
        durable::replace(&self.data, BAK, bytes)?.proof()
    }

    /// Whether every segment deleted so far is gone from the card too. While a note of an unfinished deletion from this run of
    /// the system lies there, one that can't be seen may still come back with a power cut: that a later sync works doesn't say
    /// that an earlier one did. After a restart what can be seen is what the card has.
    fn swept(&self) -> bool {
        match durable::read(&self.journal, SWEEP, 1 << 10) {
            Ok(from) => durable::boot().is_some_and(|now| now.as_bytes() != from),
            Err(e) => e.kind() == io::ErrorKind::NotFound,
        }
    }

    /// Takes the journals over into the list, lets `edit` change it, writes it, and deletes what is covered. `edit` gets the
    /// list and all titles there are, those without room included. With `whole` it is refused, and nothing changed, unless
    /// the list ends up with every place there is.
    fn take_over(&self, journals: Vec<Journal>, whole: bool, edit: impl FnOnce(&mut List, &Items)) -> Result<View, Trouble> {
        let Settled { docs, floor, mut list, writer: _writer } = self.settle()?;
        list.next_s = floor.max_s + 1;
        let left = list.take(list.heard(&journals));
        let mut all = list.items.clone();
        all.extend(left);
        edit(&mut list, &all);
        let heard = list.heard(&journals);
        // A title taken out is remembered only while a journal still has it, or may have it again after a power cut.
        let swept = self.swept();
        if swept && journals.iter().all(|j| !j.rest) {
            let in_journals: std::collections::BTreeSet<Key> =
                journals.iter().flat_map(|j| &j.segments).flat_map(|s| &s.records).map(|r| r.note.item.key()).collect();
            list.gone.retain(|k, _| in_journals.contains(k));
        }
        let left = list.take(heard);
        let List { gone, items, .. } = &mut list;
        gone.retain(|k, gone| items.get(k).is_none_or(|have| have.number() < *gone));
        if whole {
            list.holds_all_of(&journals)?;
        }
        let bytes = list.to_bytes()?;
        // That the files hold the right bytes already is no proof that they are on the card. So whenever something may be
        // deleted because of them, they are written again.
        let deletes = journals.iter().any(|j| j.segments.iter().any(|s| j.ended.is_some() || j.closed(s)));
        let first = matches!(docs.main, Doc::Missing) && list.items.is_empty() && list.series.is_empty() && list.gone.is_empty() && !deletes;
        if !first && (deletes || !docs.main.is(&bytes) || !docs.bak.is(&bytes)) {
            self.write_lists(&docs, &bytes)?;
        }
        if let Err(e) = self.delete_covered(journals, &list, floor, swept) {
            eprintln!("pocket media: tidying up: {e}");
        }
        Ok(View::of(&list, left))
    }

    /// Deletes segments one by one, each only when every entry in it is covered: by the list (which is in both files by
    /// now), by a proven newer entry in a segment that is still there, or because its epoch no longer counts. A failure
    /// here costs room, not places: the next run goes on. The note `SWEEP` is there from before the first deletion until all
    /// of them are on the card, and stays when that can't be said ([`Self::swept`]).
    fn delete_covered(&self, mut journals: Vec<Journal>, list: &List, floor: Floor, swept: bool) -> io::Result<()> {
        let mut noted = !swept;
        for at in 0..journals.len() {
            let old = journals[at].epoch < floor.min_epoch;
            let mut deleted = false;
            let mut i = 0;
            while i < journals[at].segments.len() {
                let (j, seg) = (&journals[at], &journals[at].segments[i]);
                let covered = |r: &journal::Record| {
                    let (key, number) = (r.note.item.key(), (r.s, r.n));
                    list.items.get(&key).is_some_and(|have| have.number() >= number)
                        || list.gone.get(&key).is_some_and(|gone| *gone >= number)
                        || journals.iter().enumerate().any(|(k, other)| {
                            let mut rest = other.segments.iter().enumerate().filter(|(l, _)| (k, *l) != (at, i));
                            rest.any(|(_, s)| s.records.iter().any(|x| x.e == r.e && (x.s, x.n) >= number && x.note.item.key() == key && other.proves(s, x.n)))
                        })
                };
                let may_go = (j.ended.is_some() || j.closed(seg)) && (old || !seg.strange && seg.records.iter().all(covered));
                if !may_go {
                    i += 1;
                    continue;
                }
                if !noted {
                    let boot = durable::boot().unwrap_or_default();
                    durable::replace(&self.journal, SWEEP, boot.as_bytes())?.proof()?;
                    noted = true;
                }
                durable::remove(&j.dir, &seg.name())?;
                deleted = true;
                journals[at].segments.remove(i);
            }
            let j = &journals[at];
            if deleted {
                durable::sync_dir(&j.dir, Change::Same)?.proof()?;
            }
            if j.segments.is_empty() && !j.rest && j.ended.is_some() {
                // The number stays taken: the floor has it.
                durable::remove(&j.dir, "lock")?;
                durable::remove_dir(&self.journal, &j.name())?;
                durable::sync_dir(&self.journal, Change::Same)?.proof()?;
            }
        }
        if swept && noted {
            durable::remove(&self.journal, SWEEP)?;
        }
        Ok(())
    }
}

struct Settled<'h> {
    docs: Docs,
    floor: Floor,
    list: List,
    writer: SlotWriter<'h>,
}

/// The saved places in a data folder. It keeps nothing in memory: several processes use it at once.
pub struct Store {
    data: PathBuf,
    stop_wait: Duration,
}

impl Store {
    pub fn new(data: &Path) -> Store {
        Store { data: data.to_path_buf(), stop_wait: STOP_WAIT }
    }

    fn lock(&self, mut give_up: impl FnMut() -> bool) -> Result<Held, Trouble> {
        let journal = durable::ensure_path(&self.data.join("media/journal"), Some(&self.data.join("media/lock")))?;
        let data = DirFd::open_root_allow_mount(&self.data)?;
        let media = data.open_subdir(OsStr::new("media"))?;
        let lock = loop {
            match media.try_flock_exclusive(OsStr::new("lock")) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if give_up() {
                        return Err(Trouble::GaveUp);
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                other => break other?,
            }
        };
        Ok(Held { data, journal, floor: floor_slots(media), lock })
    }

    /// The saved places, without changing anything or waiting for the card to write.
    pub fn look(&self) -> Result<View, Trouble> {
        match self.look_once() {
            Err(Trouble::Unclear(..)) if self.data.join("media/lock").exists() => {
                // Read in the middle of someone's change, or really unclear: the lock tells.
                let until = Instant::now() + LOOK_WAIT;
                let _held = self.lock(|| Instant::now() >= until)?;
                self.look_once()
            }
            other => other,
        }
    }

    fn look_once(&self) -> Result<View, Trouble> {
        let open = |dir: io::Result<DirFd>| match dir {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            other => other.map(Some),
        };
        let Some(data) = open(DirFd::open_root_allow_mount(&self.data))? else { return Ok(View::default()) };
        let media = open(data.open_subdir(OsStr::new("media")))?;
        // The journals first: what is taken over and deleted meanwhile is in the list then.
        let mut journals = Vec::new();
        let mut sessions = Vec::new();
        if let Some(journal) = media.as_ref().map(|m| open(m.open_subdir(OsStr::new("journal")))).transpose()?.flatten() {
            sessions = journal::sessions(&journal)?;
            for id in &sessions {
                journals.extend(journal::read(&journal, *id, false)?);
            }
        }
        let docs = Docs::read(&data);
        let found = media.map_or(Found::Blank, |m| floor_slots(m).look());
        let mut list = match judge(&found, &docs, &sessions) {
            Verdict::New => return Ok(View::default()),
            Verdict::TooNew => return Err(Trouble::TooNew),
            Verdict::Unclear(why) => return Err(docs.unclear(why)),
            Verdict::Counts(floor, from) => match from {
                Source::Main => docs.main,
                Source::Bak => docs.bak,
                Source::Next => docs.next,
                Source::Nowhere => Doc::Missing,
            }
            .list()
            .cloned()
            .unwrap_or_else(|| List { epoch: floor.min_epoch, ..List::default() }),
        };
        let left = list.take(list.heard(&journals));
        Ok(View::of(&list, left))
    }

    /// A new session for the player. Its number was never used before and never will be again, also when the power goes in
    /// between. Waits for its turn until `give_up` says so; the film doesn't wait for this.
    pub fn begin(&self, give_up: impl FnMut() -> bool) -> Result<Session, Trouble> {
        let held = self.lock(give_up)?;
        let Settled { mut floor, mut writer, .. } = held.settle()?;
        floor.max_s += 1;
        writer.hold(&floor.body()).map_err(|e| Trouble::Card(e.error))?;
        Ok(Session::create(&held.journal, floor.min_epoch, floor.max_s)?)
    }

    /// Takes over what the journals have, also those of a session that still runs. For before the first page that shows
    /// saved places, and after the player ended.
    pub fn adopt(&self) -> Result<View, Trouble> {
        self.edit(|_, _| ())
    }

    fn edit(&self, change: impl FnOnce(&mut List, &Items)) -> Result<View, Trouble> {
        // Nothing was ever played here: nothing is made.
        if !self.data.join("media").exists() && !self.data.join(FILE).exists() {
            return self.look();
        }
        let held = self.lock(|| false)?;
        let journals = held.read_journals(true)?;
        held.take_over(journals, false, change)
    }

    /// Takes titles out of the list, to make room or because the player is done with them.
    pub fn forget(&self, keys: &[Key]) -> Result<View, Trouble> {
        self.edit(|list, all| {
            for key in keys {
                if let Some(item) = all.get(key) {
                    list.items.remove(key);
                    list.gone.insert(key.clone(), item.number());
                }
            }
        })
    }

    /// The player said yes to "Continue at 12:31?": the place `was` belongs to `now` from here on.
    pub fn same_film(&self, was: &Key, now: &Media) -> Result<View, Trouble> {
        self.edit(|list, all| {
            let Some(item) = all.get(was).cloned() else { return };
            let to = now.key();
            let room = list.items.contains_key(was) || list.items.contains_key(&to) || list.items.len() < MAX_ITEMS;
            if !room || (to != *was && all.get(&to).is_some_and(|have| have.number() > item.number())) {
                return;
            }
            if to != *was {
                list.items.remove(was);
                list.gone.insert(was.clone(), item.number());
            }
            list.gone.remove(&to);
            list.items.insert(to, Item { media: now.clone(), ..item });
        })
    }

    /// Remembers how a series is played.
    pub fn set_series(&self, series: Series) -> Result<View, Trouble> {
        // The first thing ever saved may be this one.
        let held = self.lock(|| false)?;
        let journals = held.read_journals(true)?;
        held.take_over(journals, false, |list, _| {
            list.series.retain(|s| (s.kind, &s.root, &s.rel) != (series.kind, &series.root, &series.rel));
            list.series.push(series);
            let extra = list.series.len().saturating_sub(MAX_SERIES);
            list.series.drain(..extra);
            let (older, mut over) = (list.series.len() - 1, list.size().saturating_sub(MAX_BYTES));
            let mut extra = 0;
            while over > 0 && extra < older {
                over = over.saturating_sub(len_of(&list.series[extra]));
                extra += 1;
            }
            list.series.drain(..extra);
        })
    }

    /// Stops the player and keeps everyone out, for a clear, restore or repair. `stop` tells it to quit; then its session
    /// has three seconds to end. Until something is replaced, nothing changes.
    pub fn stopped(&self, stop: impl FnOnce()) -> Result<Stopped, Trouble> {
        let until = Instant::now() + LOOK_WAIT;
        let held = self.lock(|| Instant::now() >= until)?;
        stop();
        let until = Instant::now() + self.stop_wait;
        loop {
            let journals = held.read_journals(true)?;
            if journals.iter().all(|j| j.ended.is_some()) {
                return Ok(Stopped { held, journals });
            }
            if Instant::now() >= until {
                return Err(Trouble::Playing);
            }
            drop(journals);
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Series whose settings are remembered; the ones set longest ago go first.
const MAX_SERIES: usize = 1000;

/// What a backup's `media_progress.json` holds that a restore may use: the titles and series. Never its numbers.
pub struct FromBackup(List);

impl FromBackup {
    /// None: damaged, from a later version, or more than the list has room for.
    pub fn read(bytes: Vec<u8>) -> Option<FromBackup> {
        match Doc::parse(bytes) {
            Doc::Good(list, _) => {
                let list = List { gone: BTreeMap::new(), ..*list };
                list.to_bytes().is_ok().then_some(FromBackup(list))
            }
            _ => None,
        }
    }
}

/// The store with the player stopped and the lock held.
pub struct Stopped {
    held: Held,
    journals: Vec<Journal>,
}

impl Stopped {
    /// Takes the journals over first, so that the backup made before a restore has everything. When it wouldn't, because the
    /// list is full or a journal can't be read, nothing is changed and there must be no restore. Returns the list as that backup
    /// has to hold it; None: nothing was ever saved.
    pub fn adopt(&mut self) -> Result<Option<Vec<u8>>, Trouble> {
        let taken = self.held.take_over(std::mem::take(&mut self.journals), true, |_, _| ());
        self.journals = self.held.read_journals(true)?;
        let nothing = taken.map(|view| view.items.is_empty() && view.series.is_empty())?;
        match Doc::read(&self.held.data, FILE) {
            Doc::Good(_, bytes) => Ok(Some(bytes)),
            Doc::Missing if nothing => Ok(None),
            // It was written just now.
            _ => Err(Trouble::Unclear(Unclear::Unreadable, Vec::new())),
        }
    }

    /// "Clear watch history".
    pub fn clear(self) -> Result<(), Trouble> {
        self.switch_to(List::default(), false)
    }

    /// Replaces all saved places with a backup's. Refused while a journal has places that the list doesn't: only the list
    /// goes into the backup made before.
    pub fn restore(self, new: FromBackup) -> Result<(), Trouble> {
        self.switch_to(new.0, true)
    }

    fn switch_to(self, new: List, keep: bool) -> Result<(), Trouble> {
        let Settled { docs, floor, list, mut writer } = self.held.settle()?;
        if keep {
            list.holds_all_of(&self.journals)?;
        }
        self.replace(new, &docs, Floor { min_epoch: floor.min_epoch + 1, max_s: floor.max_s }, |floor| writer.hold(&floor.body()))
    }

    /// Ends an unclear state the way the player chose. The new epoch and number are above everything that can be read. A copy
    /// is refused when what was played on top of it can't come along.
    pub fn repair(self, how: Repair) -> Result<(), Trouble> {
        let docs = Docs::read(&self.held.data);
        if docs.all().iter().any(|d| matches!(d, Doc::TooNew)) {
            return Err(Trouble::TooNew);
        }
        let mut top = Floor { min_epoch: 0, max_s: 0 };
        let mut above = |e: u64, s: u64| top = Floor { min_epoch: top.min_epoch.max(e), max_s: top.max_s.max(s) };
        for slot in self.held.floor.readable() {
            if let Some(f) = slot.body.and_then(|b| serde_json::from_slice::<Floor>(&b).ok()) {
                above(f.min_epoch, f.max_s);
            }
        }
        docs.all().iter().filter_map(|d| d.list()).for_each(|l| above(l.epoch, l.next_s.saturating_sub(1)));
        self.journals.iter().for_each(|j| above(j.epoch, j.session));
        let list = match how {
            Repair::Fresh => List::default(),
            Repair::Use(copy) => {
                let doc = match copy {
                    Copy::Main => &docs.main,
                    Copy::Bak => &docs.bak,
                    Copy::Next => &docs.next,
                };
                // It could be read when it was offered.
                let mut list = doc.list().cloned().ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
                // What was played on top of that copy belongs to it.
                list.take(list.heard(&self.journals));
                list.holds_all_of(&self.journals)?;
                list
            }
        };
        let (floor, lock) = (&self.held.floor, &self.held.lock);
        self.replace(list, &docs, Floor { min_epoch: top.min_epoch + 1, ..top }, |new| floor.start_over(lock, &new.body()))
    }

    /// The one way a new list comes in: beside the old one first, then the floor in both places, and only then over the old
    /// one. The floor is the switch. Before it all of the old counts, from its first confirmed place on all of the new, and
    /// whoever opens the store next finishes what a power cut left.
    fn replace(&self, new: List, docs: &Docs, floor: Floor, switch: impl FnOnce(Floor) -> Result<(), HoldError>) -> Result<(), Trouble> {
        let items = new.items.into_iter().map(|(k, i)| (k, Item { s: 0, n: 0, ..i })).collect();
        let list = List { epoch: floor.min_epoch, next_s: floor.max_s + 1, items, series: new.series, gone: BTreeMap::new() };
        let bytes = list.to_bytes()?;
        durable::replace(&self.held.data, NEXT, &bytes)?.proof()?;
        switch(floor).map_err(|e| if e.places == 0 { Trouble::Card(e.error) } else { Trouble::Unfinished(e.error) })?;
        self.held.write_lists(docs, &bytes).map_err(Trouble::Unfinished)?;
        // Done. What follows is tidying, and none of it counts any more.
        for j in &self.journals {
            let gone = j.segments.iter().all(|s| durable::remove(&j.dir, &s.name()).is_ok());
            if gone && !j.rest && durable::remove(&j.dir, "lock").is_ok() {
                let _ = durable::remove_dir(&self.held.journal, &j.name());
            }
        }
        // Whatever of these segments comes back is of an epoch that is over.
        let _ = durable::remove(&self.held.journal, SWEEP);
        let tidied = durable::sync_dir(&self.held.journal, Change::Same).and_then(|_| durable::remove(&self.held.data, NEXT));
        if let Err(e) = tidied.and_then(|()| durable::sync_dir(&self.held.data, Change::Same)) {
            eprintln!("pocket media: after a new {FILE}: {e}");
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "progress_tests.rs"]
mod tests;
