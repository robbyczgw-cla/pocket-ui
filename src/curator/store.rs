//! `smart-shelves.json`: the smart shelves that exclude something, or once did.
//!
//! pocket-ui 1.0 doesn't know exclusions. It would show such a shelf with the very games the player took out, and write it back
//! without them, over Library data on every device. So these shelves never are in `curator.json` nor in the part of the sync 1.0
//! reads: a shelf moves here with its first exclusion and stays, also once it has none any more. The app sees one list
//! (`Prefs::shelves`); [`Prefs::edit`](super::prefs::Prefs::edit) and the saves take it apart ([`CuratorStore::next`]).
//!
//! **Versions, not clocks.** Each saved state of such a shelf is a [`Version`] under a random mark that never gets another content.
//! An edit makes a new one and notes the marks the player had in front of them as gone; a deletion only notes them. Merging two
//! devices is a union ([`Lenses::merge`]), so its order doesn't matter, and nothing goes that the one who removed it never saw. A
//! file that is missing or damaged removes nothing: absence says nothing here.
//!
//! The file also notes which shelves of `curator.json` the player removed (`dropped`), so that `library_sync` tells a deletion from
//! a list that lost them.
//!
//! **Two files, one save.** This one is written first: cut off in between, a shelf may be there twice, never not at all. If the
//! second one fails, the first is put back, and until that has worked nothing else is saved and no sync reads the two
//! ([`writing`], [`settled`]).

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use super::lens::Lens;
use super::prefs::{free_name, name_key, SmartShelf, SHELF_NAME_MAX};
use super::sort::Order;
use crate::fsutil::{self, Kept};
use crate::signed_data::sha256_hex;

pub const FILE: &str = "smart-shelves.json";
/// The version written now.
const VERSION: u32 = 1;
/// What a shelf may need of the app that shows it (`needs`): this one knows exclusions.
const KNOWS: u32 = 1;

/// One saved state of a shelf.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Version {
    /// The shelf ([`Body`]), with fields of newer versions as they came.
    pub body: Map<String, Value>,
    /// What it was made from: marks, or `=<name key>` for a shelf of `curator.json`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub was: Vec<String>,
}

/// What this version reads of a [`Version::body`].
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Body {
    name: String,
    #[serde(flatten)]
    lens: Lens,
    #[serde(default = "yes")]
    pinned: bool,
    #[serde(default, skip_serializing_if = "Order::is_name")]
    order: Order,
    /// Absent: 1. A shelf that needs more than [`KNOWS`] is carried along and not shown.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    needs: u32,
}

fn yes() -> bool {
    true
}

fn one() -> u32 {
    1
}

fn is_one(n: &u32) -> bool {
    *n == 1
}

/// The keys of a [`Body`] an edit writes anew.
const EDITED: [&str; 5] = ["name", "picks", "exclude", "pinned", "order"];

impl Version {
    fn read(&self) -> Option<Body> {
        serde_json::from_value::<Body>(Value::Object(self.body.clone())).ok().filter(|b| b.needs <= KNOWS)
    }

    /// `shelf` as a version, with what only a newer app knows of the one it was made from.
    pub fn of(shelf: &SmartShelf, before: Option<&Version>, was: Vec<String>) -> Version {
        let mut body = before.map(|v| v.body.clone()).unwrap_or_default();
        EDITED.iter().for_each(|k| drop(body.remove(*k)));
        let new = Body { name: shelf.name.clone(), lens: shelf.lens.clone(), pinned: shelf.pinned, order: shelf.order, needs: 1 };
        if let Ok(Value::Object(new)) = serde_json::to_value(new) {
            body.extend(new);
        }
        Version { body, was }
    }

    /// Two versions with the same one are one shelf to the player: everything but the pin and the order, whatever order the
    /// values were ticked in.
    fn sameness(&self) -> Value {
        let mut body = self.body.clone();
        body.remove("pinned");
        body.remove("order");
        for side in ["picks", "exclude"] {
            if let Some(Value::Object(facets)) = body.get_mut(side) {
                for keys in facets.values_mut().filter_map(Value::as_array_mut) {
                    keys.sort_by_key(Value::to_string);
                }
            }
        }
        Value::Object(body)
    }
}

/// Every version of these shelves a device knows, and the marks of those that are gone for good. Library data carries it
/// (`library_sync::State::lenses`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Lenses {
    pub live: BTreeMap<String, Version>,
    pub gone: BTreeSet<String>,
}

impl Lenses {
    pub fn is_empty(&self) -> bool {
        self.live.is_empty() && self.gone.is_empty()
    }

    /// The union, without what is gone. A mark with two contents (made by hand only, or a rescued shelf whose pin differed)
    /// keeps the same one everywhere.
    pub fn merge(&mut self, other: &Lenses) {
        self.gone.extend(other.gone.iter().cloned());
        for (tag, theirs) in &other.live {
            match self.live.get(tag) {
                Some(ours) if as_text(ours) >= as_text(theirs) => {}
                _ => drop(self.live.insert(tag.clone(), theirs.clone())),
            }
        }
        let gone = &self.gone;
        self.live.retain(|tag, _| !gone.contains(tag));
    }

    /// For a file of another device: one this version can't read says nothing, and the rest of that file still counts.
    pub fn lenient<'de, D: Deserializer<'de>>(d: D) -> Result<Lenses, D::Error> {
        let mut read = serde_json::from_value::<Lenses>(Value::deserialize(d)?).unwrap_or_default();
        let ours = |tag: &String| (1..=64).contains(&tag.len()) && tag.bytes().all(|b| b.is_ascii_alphanumeric());
        read.live.retain(|tag, _| ours(tag));
        read.gone.retain(ours);
        Ok(read)
    }
}

fn as_text(v: &Version) -> String {
    serde_json::to_string(v).unwrap_or_default()
}

/// The file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Saved {
    version: u32,
    shelves: Vec<SavedShelf>,
    gone: BTreeSet<String>,
    dropped: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct SavedShelf {
    tag: String,
    /// Its place among all smart shelves on this device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    at: Option<usize>,
    #[serde(flatten)]
    version: Version,
}

/// What `Prefs` knows of the file beside its shelves.
#[derive(Clone, Debug, Default)]
pub struct CuratorStore {
    lenses: Lenses,
    /// The places of the shelves in the list.
    at: BTreeMap<String, usize>,
    /// The name keys of shelves the player took out of `curator.json`: deleted, renamed or moved here.
    dropped: BTreeSet<String>,
    /// These shelves as the list had them when it was last read or saved: what the player has in front of them.
    shown: Vec<SmartShelf>,
    /// The name keys of the others then.
    plain: BTreeSet<String>,
    /// It took in what other devices have ([`take`](Self::take)), and no save has put that on the card yet.
    unsaved: bool,
}

/// What was shown is no part of what is saved.
impl PartialEq for CuratorStore {
    fn eq(&self, other: &CuratorStore) -> bool {
        (&self.lenses, &self.dropped) == (&other.lenses, &other.dropped)
    }
}

impl CuratorStore {
    /// The file in `data_dir` and its shelves put among those of `curator.json`.
    pub(super) fn load(data_dir: &Path, plain: Vec<SmartShelf>) -> (CuratorStore, Vec<SmartShelf>) {
        let saved = fsutil::read_json_or_backup::<Saved>(&data_dir.join(FILE)).unwrap_or_default();
        let mut store = CuratorStore::of(saved);
        let shelves = store.show(plain);
        store.dropped.retain(|key| !store.plain.contains(key));
        (store, shelves)
    }

    fn of(saved: Saved) -> CuratorStore {
        let mut store = CuratorStore { dropped: saved.dropped, ..Default::default() };
        store.lenses.gone = saved.gone;
        for s in saved.shelves.into_iter().filter(|s| !store.lenses.gone.contains(&s.tag)) {
            store.at.extend(s.at.map(|at| (s.tag.clone(), at)));
            store.lenses.live.insert(s.tag, s.version);
        }
        store
    }

    fn to_save(&self) -> Saved {
        let mut shelves: Vec<SavedShelf> =
            self.lenses.live.iter().map(|(tag, v)| SavedShelf { tag: tag.clone(), at: self.at.get(tag).copied(), version: v.clone() }).collect();
        shelves.sort_by_key(|s| s.at.unwrap_or(usize::MAX));
        Saved { version: VERSION, shelves, gone: self.lenses.gone.clone(), dropped: self.dropped.clone() }
    }

    pub fn lenses(&self) -> &Lenses {
        &self.lenses
    }

    /// Whether the player took a shelf of this name key out of `curator.json`.
    pub fn dropped(&self) -> &BTreeSet<String> {
        &self.dropped
    }

    /// How many shelves need a newer version of pocket-ui: they are kept and synced, and not listed.
    pub fn newer(&self) -> usize {
        self.lenses.live.values().filter(|v| v.read().is_none()).count()
    }

    /// The whole list: `plain` and the shelves kept here, each at its place. Versions that say the same are one shelf with all
    /// their marks. Two shelves of one name are numbered in the list only, those of `curator.json` first.
    fn show(&mut self, plain: Vec<SmartShelf>) -> Vec<SmartShelf> {
        let mut groups: Vec<(Value, usize, SmartShelf)> = Vec::new();
        for (tag, version) in &self.lenses.live {
            let Some(body) = version.read() else { continue };
            let (same, at) = (version.sameness(), self.at.get(tag).copied().unwrap_or(usize::MAX));
            match groups.iter_mut().find(|g| g.0 == same) {
                Some((_, place, shelf)) => {
                    shelf.tags.push(tag.clone());
                    shelf.pinned |= body.pinned;
                    shelf.order = body.order;
                    *place = at.min(*place);
                }
                None => groups.push((same, at, SmartShelf { name: body.name, lens: body.lens, pinned: body.pinned, order: body.order, tags: vec![tag.clone()] })),
            }
        }
        self.plain = plain.iter().map(|s| name_key(&s.name)).collect();
        let mut taken = self.plain.clone();
        for (.., shelf) in &mut groups {
            shelf.name = free_name(&shelf.name, |name| taken.contains(&name_key(name)));
            taken.insert(name_key(&shelf.name));
        }
        groups.sort_by_key(|g| g.1);
        self.shown = groups.iter().map(|g| g.2.clone()).collect();
        let mut all = plain;
        for (_, at, shelf) in groups {
            all.insert(at.min(all.len()), shelf);
        }
        all
    }

    /// Takes in what other devices have, and gives the list with it.
    pub(super) fn take(&mut self, other: &Lenses, shelves: Vec<SmartShelf>) -> Vec<SmartShelf> {
        self.note_places(&shelves);
        let before = self.lenses.clone();
        self.lenses.merge(other);
        self.unsaved |= self.lenses != before;
        self.show(shelves.into_iter().filter(SmartShelf::is_plain).collect())
    }

    fn note_places(&mut self, shelves: &[SmartShelf]) {
        self.at = shelves.iter().enumerate().flat_map(|(i, s)| s.tags.iter().map(move |t| (t.clone(), i))).collect();
    }

    /// What is saved once the list is `shelves`, and the list then: a shelf that is another than the one shown gets a new mark,
    /// the marks shown and no longer there are gone. `synced`: other devices took the shelves away that `curator.json` lacks now,
    /// not the player. `on_card` is the file as it is: what this copy of the list never saw of it stays.
    fn next(&self, on_card: &CuratorStore, shelves: &[SmartShelf], synced: bool) -> io::Result<(CuratorStore, Vec<SmartShelf>)> {
        let mut next = CuratorStore { lenses: on_card.lenses.clone(), dropped: &on_card.dropped | &self.dropped, ..Default::default() };
        next.lenses.merge(&self.lenses);
        let mut shelves = shelves.to_vec();
        let mut kept: BTreeSet<String> = BTreeSet::new();
        let seen: BTreeSet<&String> = self.shown.iter().flat_map(|s| &s.tags).collect();
        for shelf in shelves.iter_mut().filter(|s| !s.is_plain()) {
            let shown = self.shown.iter().find(|s| !s.tags.is_empty() && s.tags == shelf.tags);
            let before = shelf.tags.iter().rev().find_map(|t| next.lenses.live.get(t).or_else(|| self.lenses.live.get(t))).cloned();
            // Also one that this copy of the switches was not told of.
            let unchanged = shown == Some(shelf)
                || shown.is_none() && !shelf.tags.is_empty() && shelf.tags.iter().all(|t| next.lenses.live.contains_key(t)) && before.as_ref().is_some_and(|v| Version::of(shelf, Some(v), Vec::new()).body == v.body);
            if unchanged && !shelf.tags.iter().any(|t| kept.contains(t)) {
                kept.extend(shelf.tags.iter().cloned());
                continue;
            }
            let mut named = shelf.clone();
            // Numbered in the list only, until the player gives it a name.
            if let (true, Some(body)) = (shown.is_some_and(|s| s.name == shelf.name), before.as_ref().and_then(Version::read)) {
                named.name = body.name;
            }
            let was = match shelf.tags.as_slice() {
                [] => Some(name_key(&shelf.name)).filter(|key| self.plain.contains(key)).map(|key| format!("={key}")).into_iter().collect(),
                tags => tags.to_vec(),
            };
            let version = Version::of(&named, before.as_ref(), was);
            // Saved already from a list that was not told of it (`Prefs::save`).
            let there = next.lenses.live.iter().find(|(tag, v)| **v == version && !seen.contains(tag) && !kept.contains(*tag)).map(|(tag, _)| tag.clone());
            let tag = match there {
                Some(tag) => tag,
                None => new_tag()?,
            };
            next.lenses.gone.extend(std::mem::take(&mut shelf.tags).into_iter().filter(|t| !kept.contains(t)));
            next.lenses.live.insert(tag.clone(), version);
            kept.insert(tag.clone());
            shelf.tags = vec![tag];
        }
        next.lenses.gone.extend(seen.into_iter().filter(|tag| !kept.contains(*tag)).cloned());
        next.lenses.merge(&Lenses::default());
        next.note_places(&shelves);
        shelves = next.show(shelves.into_iter().filter(SmartShelf::is_plain).collect());
        if !synced {
            next.dropped.extend(self.plain.iter().cloned());
        }
        next.dropped.retain(|key| !next.plain.contains(key));
        Ok((next, shelves))
    }

    /// Saves the list `shelves` in `data_dir`: this file if it changes, then `curator.json` through `second`. An error: both are as
    /// they were. Returns what `Prefs` goes on with.
    pub(super) fn save(&self, data_dir: &Path, shelves: &[SmartShelf], synced: bool, second: impl FnOnce(&[SmartShelf]) -> io::Result<()>) -> io::Result<(CuratorStore, Vec<SmartShelf>)> {
        let mut card = writing(data_dir)?;
        let file = data_dir.join(FILE);
        let read = fsutil::read_kept::<Saved>(&file);
        let sound = matches!(read, Kept::Good(_) | Kept::Missing);
        let (on_card, unclear) = match read {
            Kept::Good(saved) | Kept::Restored(saved) => (Some(saved), false),
            Kept::Missing | Kept::Damaged => (None, false),
            Kept::Unclear(_) => (None, true),
        };
        let base = if unclear { self.clone() } else { CuratorStore::of(on_card.clone().unwrap_or_default()) };
        let (next, list) = self.next(&base, shelves, synced)?;
        let new = next.to_save();
        if unclear {
            // The switches can be saved; nothing that needs this file can. Least of all the filters of another device in place of
            // those a shelf just taken in still has.
            if self.unsaved || next != *self {
                return Err(fsutil::refuse_unread(&file));
            }
        } else if new != on_card.unwrap_or(Saved { version: VERSION, ..Saved::default() }) {
            let before = [file.clone(), fsutil::backup_path(&file)].into_iter().map(|p| fsutil::read_to_put_back(&p).map(|was| (p, was))).collect::<io::Result<Vec<_>>>()?;
            if !sound {
                fsutil::keep_damaged::<Saved>(&file)?;
            }
            card.back = before;
            fsutil::write_json(&file, &new)?;
        }
        second(&list)?;
        card.back.clear();
        Ok((next, list))
    }
}

/// 128 random bits as hex. Without the system's randomness nothing is saved.
fn new_tag() -> io::Result<String> {
    use std::io::Read;
    let mut b = [0u8; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(b.iter().map(|v| format!("{v:02x}")).collect())
}

/// The mark of a shelf of `curator.json` as one register of the sync had it: every device works out the same one.
pub fn mark_of_register(parts: [&str; 4]) -> String {
    let mut mark = sha256_hex(parts.join("\0").as_bytes());
    mark.truncate(32);
    mark
}

// ---- both files at once -------------------------------------------------------------------------------------------

/// What this process knows of the files of one data directory.
#[derive(Default)]
struct Card {
    /// Counts the saves that ended.
    number: u64,
    writers: u32,
    /// What a failed save could not put back: the files with what they held.
    back: Held,
}

type Held = Vec<(PathBuf, Option<Vec<u8>>)>;

static CARDS: Mutex<BTreeMap<PathBuf, Card>> = Mutex::new(BTreeMap::new());

fn with_card<T>(dir: &Path, act: impl FnOnce(&mut Card) -> T) -> T {
    act(CARDS.lock().unwrap_or_else(|e| e.into_inner()).entry(dir.to_path_buf()).or_default())
}

/// `curator.json` and [`FILE`] are being written until this is dropped.
pub(crate) struct Writing {
    dir: PathBuf,
    /// Put back when it is dropped.
    back: Held,
}

/// The right to write them in `data_dir`. An error: a save that failed left them apart, and the card still doesn't take back what
/// was there before it.
pub(crate) fn writing(data_dir: &Path) -> io::Result<Writing> {
    let dir = data_dir.canonicalize().unwrap_or_else(|_| data_dir.to_path_buf());
    let left = with_card(&dir, |c| {
        c.writers += 1;
        std::mem::take(&mut c.back)
    });
    let card = Writing { dir, back: Vec::new() };
    if let Err(e) = put_back(&left) {
        with_card(&card.dir, |c| c.back = left);
        return Err(e);
    }
    Ok(card)
}

impl Drop for Writing {
    fn drop(&mut self) {
        let back = std::mem::take(&mut self.back);
        let failed = put_back(&back).inspect_err(|e| eprintln!("curator: {FILE} is not as before the failed save: {e}")).is_err();
        with_card(&self.dir, |c| {
            if failed {
                c.back = back;
            }
            c.writers -= 1;
            c.number += 1;
        });
    }
}

fn put_back(files: &Held) -> io::Result<()> {
    for (path, was) in files {
        if fsutil::read_to_put_back(path)? == *was {
            continue;
        }
        match was {
            Some(bytes) => fsutil::write_atomic(path, bytes)?,
            None => std::fs::remove_file(path)?,
        }
        if fsutil::read_to_put_back(path)? != *was {
            return Err(io::Error::other(format!("{}: not as it was", path.display())));
        }
    }
    Ok(())
}

/// Which state the two files are in: read them between two equal answers. None: they are being written, or a failed save
/// could not be taken back, and what they say together was never saved.
pub(crate) fn settled(data_dir: &Path) -> Option<u64> {
    let dir = data_dir.canonicalize().unwrap_or_else(|_| data_dir.to_path_buf());
    with_card(&dir, |c| (c.writers == 0 && c.back.is_empty()).then_some(c.number))
}

// ---- backups and moves --------------------------------------------------------------------------------------------

/// Whether these bytes are a file of ours.
pub(crate) fn is_saved(bytes: &[u8]) -> bool {
    serde_json::from_slice::<Saved>(bytes).is_ok()
}

/// The shelves of a backup's file ([`brought_back`]); None when it can't be read.
pub(crate) fn shelves_in(bytes: &[u8]) -> Option<Vec<Map<String, Value>>> {
    Some(serde_json::from_slice::<Saved>(bytes).ok()?.shelves.into_iter().map(|s| s.version.body).collect())
}

/// The file for `data_dir` with these shelves in place of those it has, as new versions: whatever was deleted since, on any
/// device, the player just asked for them. What is known to be gone stays known. None: it has just these shelves already.
pub(crate) fn brought_back(bodies: Vec<Map<String, Value>>, data_dir: &Path) -> io::Result<Option<Vec<u8>>> {
    let file = data_dir.join(FILE);
    let here = match fsutil::read_kept::<Saved>(&file) {
        Kept::Good(saved) | Kept::Restored(saved) => saved,
        Kept::Missing | Kept::Damaged => Saved::default(),
        Kept::Unclear(_) => return Err(fsutil::refuse_unread(&file)),
    };
    if here.shelves.iter().map(|s| &s.version.body).eq(&bodies) {
        return Ok(None);
    }
    let mut new = Saved { version: VERSION, shelves: Vec::new(), ..here };
    for body in bodies {
        new.shelves.push(SavedShelf { tag: new_tag()?, at: None, version: Version { body, was: Vec::new() } });
    }
    Ok(Some(serde_json::to_vec_pretty(&new)?))
}

/// The shelves of `data_dir` for another Pocket: the fields this version knows. One that needs a newer version stays here.
pub(crate) fn portable(data_dir: &Path) -> io::Result<Vec<Value>> {
    let file = data_dir.join(FILE);
    let saved = match fsutil::read_kept::<Saved>(&file) {
        Kept::Good(saved) | Kept::Restored(saved) => saved,
        Kept::Missing => return Ok(Vec::new()),
        Kept::Damaged | Kept::Unclear(_) => return Err(io::Error::other("it can't be read")),
    };
    saved.shelves.iter().filter_map(|s| s.version.read()).map(|b| serde_json::to_value(b).map_err(io::Error::other)).collect()
}

/// The file of another card for a device that has none: its shelves with the fields this version knows, and the marks known to be
/// gone. A shelf keeps its mark, so with Library data on both it stays one. None: damaged, or nothing in it.
pub(crate) fn from_card(bytes: &[u8]) -> Option<Vec<u8>> {
    let saved = serde_json::from_slice::<Saved>(bytes).ok()?;
    let is_mark = |tag: &String| tag.len() == 32 && tag.bytes().all(|b| b.is_ascii_hexdigit());
    let mut new = Saved { version: VERSION, gone: saved.gone.into_iter().filter(is_mark).collect(), ..Saved::default() };
    for SavedShelf { tag, at, version } in saved.shelves {
        // One that needs a newer version stays there.
        let Some(Ok(Value::Object(body))) = version.read().map(serde_json::to_value) else { continue };
        // A mark never gets another content.
        let tag = if is_mark(&tag) && body == version.body { tag } else { new_tag().ok()? };
        let was = version.was.into_iter().filter(|w| is_mark(w) || w.starts_with('=')).collect();
        new.shelves.push(SavedShelf { tag, at, version: Version { body, was } });
    }
    (!new.shelves.is_empty() || !new.gone.is_empty()).then(|| serde_json::to_vec_pretty(&new).ok())?
}

/// What [`portable`] gave, from another Pocket: known fields only.
pub(crate) fn from_portable(shelves: &Value) -> Result<Vec<Map<String, Value>>, String> {
    let shelves = Vec::<Body>::deserialize(shelves).map_err(|e| e.to_string())?;
    let known = shelves.into_iter().filter(|b| b.needs <= KNOWS).map(|mut b| {
        b.name = b.name.chars().take(SHELF_NAME_MAX).collect();
        serde_json::to_value(b).map_err(|e| e.to_string())
    });
    known.map(|v| v.map(|v| v.as_object().cloned().unwrap_or_default())).collect()
}
