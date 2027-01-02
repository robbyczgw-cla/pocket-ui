//! The player's lists that Library data syncs (`library.json`, `favorites.json`, `curator.json`) after a start that could
//! not read them. Such a start shows empty lists or older ones, and two things would then destroy the real ones: the next save
//! writes what is shown over the damaged file and its last good copy, and the next sync takes everything the new file lacks for
//! removed, and everything old in it for the player's latest word, on every device.
//!
//! So these three are read here ([`read`]) and not by `fsutil::read_json_or_backup`, which other files keep: only a file that is
//! certainly not there counts as missing, and then its last good copy is still looked for. Before the first save after a start
//! that was not a good one:
//!
//! * the unreadable file and its unreadable `.bak` are set aside as `<name>.damaged` (a further one as `<name>.damaged-2`, ...),
//!   never over one that is there. A damaged file whose last good copy was read stays: the save replaces it with that copy's list.
//! * `<name>.partial` notes that what this file lacks is no removal, and what came from a last good copy with that copy's age
//!   ([`Layer`]), so it never passes for new. The note survives a restart, and `library_sync` takes it away once the file on the
//!   card is seen to hold everything again and its last good copy is that same file. It is made only where a sync state can exist.
//!
//! The note has a second use: `library_sync` saves other devices' values in a list that was read well, and its last good copy may
//! stay behind (the card refuses only that one, or the power goes in between). That copy's old values have the time of its last
//! save, later than the values that replaced them. So these are noted first ([`Guard::before_synced_save`]) and never pass for
//! new, until the copy is seen to be the same list again. The note names that copy by what is in it, never by its time: the card
//! may not say that one, and the same copy put back has a new one.
//!
//! If either can't be done, or something that is no file is in the way, the save is refused: the damaged file is still there for
//! the next try. So is a later save while the note may still name a copy that is behind, and the card doesn't let that be settled
//! or the file it could be settled from is damaged or gone by now ([`catch_up`]).

use std::fs::{File, Metadata};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::fsutil;
use crate::signed_data::sha256_hex;

/// Library data's folder beside the lists (`library_sync::FOLDER`).
pub const SYNC_FOLDER: &str = "library-sync";
/// How many damaged copies of one file are kept beside it.
const DAMAGED_MAX: u32 = 99;

/// How one of the lists could be read ([`read`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reading {
    /// The file itself.
    Good,
    /// There is neither a file nor a last good copy: a first start, or both were deleted to reset things.
    Missing,
    /// The file is gone or can't be used; this is its last good copy.
    Backup,
    /// There is a file or a last good copy, and nothing of it can be used.
    Unreadable,
}

/// A last good copy that was read in place of its file: its list, and when it was written (Unix milliseconds).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    pub t: u64,
    pub list: Value,
    /// What in it another device's newer value had replaced already: older than anything.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replaced: Vec<Replaced>,
}

/// A value of a list that another device's newer one replaced: its place there, in words of whoever syncs the list, and the value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Replaced {
    pub at: [String; 3],
    pub v: Value,
}

/// What was replaced in a list since its last good copy was made. Another copy than that one holds none of it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Behind {
    /// Which copy: the SHA-256 of what is in it.
    copy: String,
    values: Vec<Replaced>,
}

/// What `<name>.partial` holds. A value that is still as in the last layer is as old as that layer, or as the one before when it
/// was the same there already, and so on; any other value is the player's own since.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Note {
    /// The last good copies the list began from, oldest first. None: it began empty.
    layers: Vec<Layer>,
    /// An earlier note could not be read: what the oldest layer holds may be older still.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    lost: bool,
    /// Only the last good copy may be behind: the file itself, as long as it can be read, lacks nothing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    whole: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    behind: Option<Behind>,
}

/// How a list was read, with the copy it came from and the SHA-256 of what was in that.
#[derive(Debug)]
struct Start {
    reading: Reading,
    copy: Option<(Layer, String)>,
}

/// What a list knows of how it was read; its first save goes through [`before_save`](Self::before_save). Clones share it. The
/// default is a list nobody read: each save then looks at the file it replaces.
#[derive(Clone, Debug, Default)]
pub struct Guard {
    start: Option<Arc<Start>>,
    done: Arc<AtomicBool>,
}

/// How a list was read is no part of what it holds.
impl PartialEq for Guard {
    fn eq(&self, _: &Guard) -> bool {
        true
    }
}

impl Guard {
    fn new(start: Start) -> Guard {
        Guard { done: Arc::new(AtomicBool::new(start.reading == Reading::Good)), start: Some(Arc::new(start)) }
    }

    pub fn reading(&self) -> Reading {
        self.start.as_ref().map_or(Reading::Good, |s| s.reading)
    }

    /// Before every save of `file`: what the module says, once; nothing of that after a good read. A last good copy that is noted
    /// to be behind catches up first ([`catch_up`]). An error: nothing may be saved now.
    pub fn before_save(&self, file: &Path) -> io::Result<()> {
        if self.first_save(file)? { Ok(()) } else { catch_up(file) }
    }

    /// [`before_save`](Self::before_save) for a save with other devices' values in place of `values`, which are noted first
    /// ([`note_replaced`]); none, when it only adds to the list. Only this one save goes on with a copy that is noted to be behind,
    /// and it may replace a damaged or missing list. Nothing of that is written down: should it fail, the next save looks at the
    /// list and the copy like any other.
    pub fn before_synced_save(&self, file: &Path, values: Vec<Replaced>) -> io::Result<()> {
        let noted = note_replaced(file, values)?;
        if self.first_save(file)? || noted { Ok(()) } else { catch_up(file) }
    }

    /// The whole save of `list`, with other devices' values in place of `replaced` when it comes from a sync, for a list whose
    /// next start must never take it for one that was never saved. Between [`before_save`](Self::before_save) and its write
    /// neither the file nor its last good copy may be there. Here an unreadable one makes room only once the card holds the
    /// new list beside it, and is back in its place when the save fails after all.
    pub fn save<T: Serialize>(&self, file: &Path, list: &T, replaced: Option<Vec<Replaced>>) -> io::Result<()> {
        let noted = replaced.map_or(Ok(false), |values| note_replaced(file, values))?;
        let found;
        let start = match &self.start {
            _ if self.done.load(Ordering::Acquire) => None,
            Some(start) => Some(&**start),
            None => {
                found = look::<Value>(file).1;
                (found.reading != Reading::Good).then_some(&found)
            }
        };
        let Some(start) = start else {
            if !noted {
                catch_up(file)?;
            }
            return fsutil::write_json(file, list);
        };
        fsutil::wait_for_writes(None);
        let new = serde_json::to_vec_pretty(list)?;
        let mut room = Room::default();
        let saved = make_room(file, start, Some(&new), &mut room).and_then(|()| fsutil::write_json(file, list));
        match saved {
            Ok(()) if self.start.is_some() => self.done.store(true, Ordering::Release),
            Ok(()) => {}
            Err(_) => room.give_back(),
        }
        saved
    }

    /// What the first save after a start that was not a good one has to keep. False: this is no such save.
    fn first_save(&self, file: &Path) -> io::Result<bool> {
        if self.done.load(Ordering::Acquire) {
            return Ok(false);
        }
        match &self.start {
            Some(start) => {
                keep_before_save(file, start)?;
                self.done.store(true, Ordering::Release);
            }
            None => {
                let now = look::<Value>(file).1;
                if now.reading == Reading::Good {
                    return Ok(false);
                }
                keep_before_save(file, &now)?;
            }
        }
        Ok(true)
    }
}

/// The list in `file`, or in its last good copy, and what its first save has to keep. A list comes with [`Reading::Good`] and
/// [`Reading::Backup`] only; what could not be read is said on stderr.
pub fn read<T: serde::de::DeserializeOwned>(file: &Path) -> (Option<T>, Guard) {
    let (list, start) = look(file);
    (list, Guard::new(start))
}

fn look<T: serde::de::DeserializeOwned>(file: &Path) -> (Option<T>, Start) {
    let start = |reading| Start { reading, copy: None };
    let gone = match content::<T>(file) {
        Ok(Some((list, ..))) => return (Some(list), start(Reading::Good)),
        Ok(None) => true,
        Err(e) => {
            eprintln!("list guard: {} is unreadable ({e}); trying the backup", file.display());
            false
        }
    };
    let copy = fsutil::backup_path(file);
    match content::<T>(&copy) {
        Ok(Some((list, bytes, opened))) => {
            eprintln!("list guard: using the last good copy {}", copy.display());
            // Without a time it is older than anything.
            let t = written(&copy, opened.metadata()).unwrap_or(0);
            let layer = serde_json::from_slice(&bytes).ok().map(|list| (Layer { t, list, replaced: Vec::new() }, sha256_hex(&bytes)));
            (Some(list), Start { reading: Reading::Backup, copy: layer })
        }
        Ok(None) if gone => (None, start(Reading::Missing)),
        Ok(None) => (None, start(Reading::Unreadable)),
        Err(e) => {
            eprintln!("list guard: no usable backup of {} ({e})", file.display());
            (None, start(Reading::Unreadable))
        }
    }
}

/// The value in `file` with its bytes and the file they were read from; None only when there certainly is no such file.
fn content<T: serde::de::DeserializeOwned>(file: &Path) -> io::Result<Option<(T, Vec<u8>, File)>> {
    let Some((bytes, opened)) = open(file)? else { return Ok(None) };
    let value = serde_json::from_slice(&bytes)?;
    Ok(Some((value, bytes, opened)))
}

/// What is in `file`; None only when there certainly is no such file (a link that leads nowhere is there).
fn bytes(file: &Path) -> io::Result<Option<Vec<u8>>> {
    Ok(open(file)?.map(|(bytes, _)| bytes))
}

/// [`bytes`] with the file they were read from: its time is theirs, whatever has the name by then.
fn open(file: &Path) -> io::Result<Option<(Vec<u8>, File)>> {
    #[cfg(test)]
    faults::read(file)?;
    let read = File::open(file).and_then(|mut f| {
        let mut bytes = Vec::new();
        f.read_to_end(&mut bytes)?;
        Ok((bytes, f))
    });
    match read {
        Ok(r) => Ok(Some(r)),
        Err(e) if e.kind() == io::ErrorKind::NotFound && entry(file)?.is_none() => Ok(None),
        Err(e) => Err(e),
    }
}

/// The entry itself; None only when the card says there is none. Any other answer is no answer.
fn entry(file: &Path) -> io::Result<Option<Metadata>> {
    #[cfg(test)]
    faults::stat(file)?;
    match std::fs::symlink_metadata(file) {
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Whether there is anything at `path`. An error is no answer: it may well be there.
pub(crate) fn there(path: &Path) -> io::Result<bool> {
    #[cfg(test)]
    if faults::made_up(path) {
        return Ok(true);
    }
    Ok(entry(path)?.is_some())
}

/// When `file` was last written (Unix milliseconds), from what the card `says` of it. An error is no answer, and no time either.
fn written(file: &Path, says: io::Result<Metadata>) -> io::Result<u64> {
    #[cfg(test)]
    faults::time(file)?;
    let t = says.and_then(|m| m.modified()).map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", file.display())))?;
    Ok(t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64))
}

/// What [`make_room`] did, in order.
#[derive(Default)]
struct Room(Vec<Step>);

enum Step {
    /// The first is kept as the second.
    Aside(PathBuf, PathBuf),
    /// The new list is here, where nothing was.
    New(PathBuf),
}

impl Room {
    fn aside(&mut self, damaged: &Path) -> io::Result<()> {
        let to = set_aside(damaged)?;
        self.0.push(Step::Aside(damaged.to_path_buf(), to));
        Ok(())
    }

    fn put(&mut self, path: &Path, new: &[u8]) -> io::Result<()> {
        fsutil::write_atomic(path, new)?;
        self.0.push(Step::New(path.to_path_buf()));
        Ok(())
    }

    /// The save failed: everything as it was before it.
    fn give_back(self) {
        for step in self.0.into_iter().rev() {
            let (path, done) = match step {
                Step::Aside(path, kept) => {
                    let done = std::fs::rename(kept, &path);
                    (path, done)
                }
                Step::New(path) => {
                    let done = std::fs::remove_file(&path);
                    (path, done)
                }
            };
            if let Err(e) = done {
                // Whatever stays, something is there: no start takes it for a list that was never saved.
                eprintln!("list guard: {} is not as before the save: {e}", path.display());
                return;
            }
        }
    }
}

/// Before `file` is written with a list that was read as `start` says: sets aside what is damaged and notes where the list came from.
fn keep_before_save(file: &Path, start: &Start) -> io::Result<()> {
    make_room(file, start, None, &mut Room::default())
}

/// [`keep_before_save`], which notes in `room` what it did. With the `new` list there is no moment without one of the two files.
fn make_room(file: &Path, start: &Start, new: Option<&[u8]>, room: &mut Room) -> io::Result<()> {
    let copy = fsutil::backup_path(file);
    let (file_there, copy_there) = (plain_file(file)?, plain_file(&copy)?);
    // A note before anything moves: whoever finds the new file finds one. One that is there stays until the old list is out of
    // the way: should this stop halfway, it is still right about the list that is there.
    let syncs = syncs(file);
    if syncs && entry(&note_path(file))?.is_none() {
        write_note(file, start)?;
    }
    match start.reading {
        // The copy first: cut off between the two, the next start still finds a file it can't read, not a missing one whose
        // copy it would write over.
        Reading::Unreadable => {
            if let (Some(new), false) = (new, file_there) {
                room.put(file, new)?;
            }
            if copy_there {
                room.aside(&copy)?;
            }
            if let (Some(new), true) = (new, file_there) {
                room.put(&copy, new)?;
            }
            if file_there {
                room.aside(file)?;
            }
        }
        // Damaged for good, and its last good copy is what is saved: it goes. One that only could not be read at the start may
        // hold more than the copy.
        Reading::Backup if file_there && !bytes(file).is_ok_and(|b| b.is_some_and(|b| serde_json::from_slice::<Value>(&b).is_err())) => room.aside(file)?,
        _ => {}
    }
    if syncs {
        write_note(file, start)?;
    }
    // The names on the card before the list that relies on them. The very first save has none, and maybe no folder yet.
    if !syncs && !file_there && !copy_there {
        return Ok(());
    }
    file.parent().map_or(Ok(()), fsutil::sync_dir_checked)
}

/// `file` is about to be written without its entries, on this device only (a reset): that they are gone is no removal, and
/// Library data brings them back.
pub fn begin_empty(file: &Path) -> io::Result<()> {
    if syncs(file) {
        write_note(file, &Start { reading: Reading::Missing, copy: None })?;
    }
    Ok(())
}

/// Whether there is a file (or a link) at `path`. Anything else there is an error: it is not ours to move or replace.
fn plain_file(path: &Path) -> io::Result<bool> {
    match entry(path)? {
        None => Ok(false),
        Some(m) if m.is_file() || m.file_type().is_symlink() => Ok(true),
        Some(_) => Err(io::Error::other(format!("{}: not a file; nothing was changed", path.display()))),
    }
}

/// Writes `file`'s note for a list that began as `start` says. A list that began empty has nothing old in it; one from a last good
/// copy adds that copy to what an earlier note says. What is known of a copy that is behind stays known: it may be there still, or
/// be put back.
fn write_note(file: &Path, start: &Start) -> io::Result<()> {
    let mut note = Note::default();
    let before = self::note(file)?.map(|b| serde_json::from_slice::<Note>(&b));
    if start.reading != Reading::Backup {
        note.behind = before.and_then(|b| b.ok()?.behind);
    } else {
        match before {
            Some(Ok(before)) => note = Note { whole: false, ..before },
            Some(Err(_)) => note.lost = true,
            None => {}
        }
        let behind = note.behind.take();
        match &start.copy {
            Some((layer, copy)) => {
                if !note.layers.last().is_some_and(|l| (l.t, &l.list) == (layer.t, &layer.list)) {
                    note.layers.push(layer.clone());
                }
                if let (Some(last), Some(b)) = (note.layers.last_mut(), behind.filter(|b| b.copy == *copy)) {
                    add_new(&mut last.replaced, b.values);
                }
            }
            None => note.lost = true,
        }
    }
    let new = serde_json::to_vec(&note)?;
    if self::note(file)?.is_some_and(|b| b == new) {
        return Ok(());
    }
    fsutil::write_atomic(&note_path(file), &new)
}

/// Before `file`, a list this device has, is saved with other devices' values in place of `values`: should its last good copy stay
/// as it is, what it still holds of them is known to be old, with what was noted of it before. False: there is nothing to note. An
/// error: it can't be told which copy that is, so the save has to wait.
fn note_replaced(file: &Path, values: Vec<Replaced>) -> io::Result<bool> {
    if !syncs(file) {
        return Ok(false);
    }
    let before = self::note(file)?;
    let mut note = match before.as_deref().map(serde_json::from_slice::<Note>) {
        None => Note { whole: true, ..Note::default() },
        Some(Ok(note)) => note,
        // Whatever an older copy holds is of unknown age already.
        Some(Err(_)) => return Ok(false),
    };
    if values.is_empty() && note.behind.is_none() {
        return Ok(false);
    }
    // A save still on its way writes the copy too.
    fsutil::wait_for_writes(None);
    let copy = copy_to_name(file)?;
    let known = note.behind.take();
    if let Some(copy) = copy {
        let mut known = known.filter(|b| b.copy == copy).map_or_else(Vec::new, |b| b.values);
        add_new(&mut known, values);
        note.behind = (!known.is_empty()).then_some(Behind { copy, values: known });
    }
    let new = serde_json::to_vec(&note)?;
    if before.is_none_or(|b| b != new) {
        fsutil::write_atomic(&note_path(file), &new)?;
    }
    Ok(true)
}

/// The SHA-256 of `file`'s last good copy; None when there is none (a folder in its place is none and never will be). One that
/// can't be read is made anew from the list, if that is a good one.
fn copy_to_name(file: &Path) -> io::Result<Option<String>> {
    let copy = fsutil::backup_path(file);
    if entry(&copy)?.is_none_or(|m| m.is_dir()) {
        return Ok(None);
    }
    let mut read = bytes(&copy);
    if read.is_err() && matches!(content::<Value>(file), Ok(Some(_))) && renew_copy(file)? {
        read = bytes(&copy);
    }
    Ok(read?.map(|b| sha256_hex(&b)))
}

/// `file` is about to be saved, and its last good copy may still hold what other devices' values had replaced in it. The player may
/// have set just such a value again, and the list would be the very same as that copy, whose values are noted to be old. So the
/// copy first becomes what the list is now, and the note no longer speaks of it. Not before the save the values were noted for
/// ([`Guard::before_synced_save`]): until then the list has the old ones itself. Whether that save went through is not asked here:
/// one that failed says nothing about the list or the copy. An error: the card doesn't say what is noted, or doesn't take the copy
/// or the note without it, or the list on the card is damaged or gone, so that the copy can't become it. The save has to wait
/// then: it could write just what the note calls old.
fn catch_up(file: &Path) -> io::Result<()> {
    let Some(before) = note(file)? else { return Ok(()) };
    let Ok(mut note) = serde_json::from_slice::<Note>(&before) else { return Ok(()) };
    let Some(Behind { copy, .. }) = note.behind.take() else { return Ok(()) };
    fsutil::wait_for_writes(None);
    let now = bytes(file)?;
    // A list damaged since it was read must not become its own last good copy, and the note must not let go of that one while it
    // is there: it is all the next start would find. Another copy in its place holds none of what is noted.
    if !now.is_some_and(|now| serde_json::from_slice::<Value>(&now).is_ok()) {
        if has_copy(file, &copy)? {
            return Err(io::Error::other(format!("{}: damaged or gone, and its last good copy is an older one", file.display())));
        }
    } else if !renew_copy(file)? {
        return Err(io::Error::other(format!("{}: it changed while its last good copy was renewed", file.display())));
    }
    fsutil::write_atomic(&note_path(file), &serde_json::to_vec(&note)?)
}

/// Whether only a sync can save `file` now: it is damaged or gone, and the last good copy left of it is noted to be behind
/// ([`catch_up`] refuses the player's saves). `library_sync` then saves the list also when it finds nothing to change in it.
pub fn waits_for_sync(file: &Path) -> io::Result<bool> {
    let Some(Ok(Note { behind: Some(Behind { copy, .. }), .. })) = note(file)?.map(|b| serde_json::from_slice(&b)) else { return Ok(false) };
    Ok(!bytes(file)?.is_some_and(|now| serde_json::from_slice::<Value>(&now).is_ok()) && has_copy(file, &copy)?)
}

/// Whether the last good copy of `file` is the one with this SHA-256.
fn has_copy(file: &Path, sha: &str) -> io::Result<bool> {
    let copy = fsutil::backup_path(file);
    if entry(&copy)?.is_none_or(|m| m.is_dir()) {
        return Ok(false);
    }
    Ok(bytes(&copy)?.is_some_and(|b| sha256_hex(&b) == sha))
}

/// Adds to `known` what of `values` it doesn't have.
fn add_new(known: &mut Vec<Replaced>, values: Vec<Replaced>) {
    let had = known.len();
    for v in values {
        if !known[..had].contains(&v) {
            known.push(v);
        }
    }
}

/// Whether this note only says that the last good copy may be behind.
pub fn only_copy(note: &[u8]) -> bool {
    serde_json::from_slice::<Note>(note).is_ok_and(|n| n.whole)
}

/// What is known of where the list in a file came from ([`origin`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Origin {
    /// When the file, or the last good copy read in its place, was written (Unix milliseconds); 0 without either.
    pub written: u64,
    /// What the file lacks is no removal.
    pub partial: bool,
    /// The last good copies it began from, oldest first ([`Note`]'s rule).
    pub layers: Vec<Layer>,
    /// What the oldest layer holds may be older still; without a layer, everything.
    pub lost: bool,
    /// Read from the last good copy: what in it another device's newer value had replaced already, older than anything.
    pub replaced: Vec<Replaced>,
}

/// Where the list in `file`, read as `reading` says, came from, and how old it is. An error: the card doesn't say whether there is
/// a note, or how old the list is, or which copy it was read from, so nothing can be told from this file now. Call it after the file
/// was read: whoever saves a partial list notes that first.
pub fn origin(file: &Path, reading: Reading) -> io::Result<Origin> {
    let note = note(file)?;
    // A copy's time and what is in it from one look at it.
    let (written, copy) = match reading {
        Reading::Good => (written(file, std::fs::metadata(file))?, None),
        Reading::Backup => {
            let copy = fsutil::backup_path(file);
            let Some((bytes, opened)) = open(&copy)? else { return Err(io::Error::from(io::ErrorKind::NotFound)) };
            (written(&copy, opened.metadata())?, Some(sha256_hex(&bytes)))
        }
        Reading::Missing | Reading::Unreadable => (0, None),
    };
    let Some(note) = note else { return Ok(Origin { written, partial: reading != Reading::Good, ..Origin::default() }) };
    Ok(match serde_json::from_slice::<Note>(&note) {
        Ok(n) if n.whole && reading == Reading::Good => Origin { written, ..Origin::default() },
        Ok(n) => {
            let behind = n.behind.filter(|b| copy.as_ref() == Some(&b.copy));
            Origin { written, partial: true, layers: n.layers, lost: n.lost, replaced: behind.map_or_else(Vec::new, |b| b.values) }
        }
        Err(_) => Origin { written, partial: true, lost: true, ..Origin::default() },
    })
}

/// `file`'s note as it is on the card; None only when there certainly is none.
pub fn note(file: &Path) -> io::Result<Option<Vec<u8>>> {
    let path = note_path(file);
    // Asked for by itself: this answer decides whether a gap is a removal.
    match entry(&path)? {
        Some(_) => bytes(&path),
        None => Ok(None),
    }
}

/// `file` was seen to hold everything again while its note was `seen`: the note goes, unless it is another one by now. Not before
/// the last good copy holds the same: a save goes through without its copy, and an older list left there carries the time it was
/// saved again, not its own. Only the note knows better, should the file be damaged once more.
pub fn whole_again(file: &Path, seen: &[u8]) -> io::Result<()> {
    if !renew_copy(file)? {
        return Ok(());
    }
    // The file's own name first: a note gone with the list it stood for not yet there would be the old gap again.
    file.parent().map_or(Ok(()), fsutil::sync_dir_checked)?;
    if note(file)?.is_some_and(|b| b == seen) {
        std::fs::remove_file(note_path(file))?;
    }
    Ok(())
}

/// Makes the last good copy of `file` what `file` is, unless it is already. False: the app saved the file meanwhile, and which of
/// the two copies came last is not known.
fn renew_copy(file: &Path) -> io::Result<bool> {
    let Some(now) = bytes(file)? else { return Ok(false) };
    let copy = fsutil::backup_path(file);
    if !bytes(&copy).is_ok_and(|b| b.as_ref() == Some(&now)) {
        fsutil::write_atomic(&copy, &now)?;
    }
    Ok(bytes(file)?.as_ref() == Some(&now))
}

pub fn note_path(file: &Path) -> PathBuf {
    fsutil::with_suffix(file, ".partial")
}

/// Whether Library data ever ran beside `file`: without its folder no device holds a list that could lose anything.
fn syncs(file: &Path) -> bool {
    !matches!(entry(&file.with_file_name(SYNC_FOLDER)), Ok(None))
}

/// Moves `damaged` to `<name>.damaged`, or to the next free number: what is there already may be the better copy.
fn set_aside(damaged: &Path) -> io::Result<PathBuf> {
    for n in 1..=DAMAGED_MAX {
        let to = fsutil::with_suffix(damaged, &if n == 1 { ".damaged".to_string() } else { format!(".damaged-{n}") });
        match move_aside(damaged, &to) {
            Ok(()) => {
                eprintln!("list guard: {} can't be read; kept as {}", damaged.display(), to.display());
                return Ok(to);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other(format!("{}: too many damaged copies beside it", damaged.display())))
}

/// `from` as `to`, never over anything that is there or comes there meanwhile. On a file system that can't rename like that (the
/// GAMES card's) it is copied to a name made for it, and the save replaces the original; if that fails too, so does the save.
fn move_aside(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(test)]
    let renamed = faults::rename().and_then(|()| fsutil::rename_no_replace(from, to));
    #[cfg(not(test))]
    let renamed = fsutil::rename_no_replace(from, to);
    match renamed {
        Err(e) if e.kind() == io::ErrorKind::Unsupported => {}
        done => return done,
    }
    let bytes = std::fs::read(from)?;
    #[cfg(test)]
    faults::meanwhile(to);
    let mut new = std::fs::OpenOptions::new().write(true).create_new(true).open(to)?;
    let copied = io::Write::write_all(&mut new, &bytes).and_then(|()| new.sync_all());
    if copied.is_err() {
        // Made by us just now, and not the whole copy.
        let _ = std::fs::remove_file(to);
    }
    copied
}

/// Tests: a card that gives no answer for some files, and one without a rename that spares what is there.
#[cfg(test)]
pub(crate) mod faults {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Faults {
        reads: Vec<PathBuf>,
        stats: Vec<PathBuf>,
        time: Option<(PathBuf, Option<u32>)>,
        made_up: Vec<PathBuf>,
        no_rename: bool,
        /// Somebody else's file, made at the target between a look at it and the move.
        race: Option<&'static str>,
    }

    thread_local! {
        static NOW: RefCell<Faults> = RefCell::default();
    }

    /// Until this is dropped.
    pub(crate) struct Fault(());

    impl Drop for Fault {
        fn drop(&mut self) {
            NOW.with_borrow_mut(|f| *f = Faults::default());
        }
    }

    fn set(change: impl FnOnce(&mut Faults)) -> Fault {
        NOW.with_borrow_mut(change);
        Fault(())
    }

    /// Reading these fails with EIO on this thread.
    pub(crate) fn no_reads(files: &[PathBuf]) -> Fault {
        set(|f| f.reads = files.to_vec())
    }

    /// Looking for these fails with EIO on this thread.
    pub(crate) fn no_stats(files: &[PathBuf]) -> Fault {
        set(|f| f.stats = files.to_vec())
    }

    /// The card doesn't say on this thread when this file was written: the `nth` time it is asked from now on (1 is the next one),
    /// or never.
    pub(crate) fn no_time(file: &Path, nth: Option<u32>) -> Fault {
        set(|f| f.time = Some((file.to_path_buf(), nth)))
    }

    pub(super) fn time(file: &Path) -> io::Result<()> {
        eio(NOW.with_borrow_mut(|f| match &mut f.time {
            Some((p, None)) => p == file,
            Some((p, Some(nth))) if p == file && *nth > 0 => {
                *nth -= 1;
                *nth == 0
            }
            _ => false,
        }))
    }

    /// These games are on the card for this thread ([`there`]).
    pub(crate) fn games(files: &[PathBuf]) -> Fault {
        set(|f| f.made_up = files.to_vec())
    }

    pub(super) fn made_up(file: &Path) -> bool {
        NOW.with_borrow(|f| f.made_up.iter().any(|p| p == file))
    }

    pub(super) fn no_rename(race: Option<&'static str>) -> Fault {
        set(|f| (f.no_rename, f.race) = (true, race))
    }

    fn eio(on: bool) -> io::Result<()> {
        if on { Err(io::Error::from_raw_os_error(libc::EIO)) } else { Ok(()) }
    }

    pub(super) fn read(file: &Path) -> io::Result<()> {
        eio(NOW.with_borrow(|f| f.reads.iter().any(|p| p == file)))
    }

    pub(super) fn stat(file: &Path) -> io::Result<()> {
        eio(NOW.with_borrow(|f| f.stats.iter().any(|p| p == file)))
    }

    pub(super) fn rename() -> io::Result<()> {
        if NOW.with_borrow(|f| f.no_rename) { Err(io::Error::from(io::ErrorKind::Unsupported)) } else { Ok(()) }
    }

    /// The moment between a look at `to` and what is done there.
    pub(super) fn meanwhile(to: &Path) {
        if std::fs::symlink_metadata(to).is_err() {
            if let Some(theirs) = NOW.with_borrow_mut(|f| f.race.take()) {
                std::fs::write(to, theirs).unwrap();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curator::prefs::Prefs;
    use crate::favorites::Favorites;
    use crate::library_meta::LibraryMeta;
    use crate::testutil::TestDir;
    use std::fs;

    const GAME: &str = "/storage/roms/gb/Tetris (World).gb";

    fn read(p: PathBuf) -> String {
        fs::read_to_string(p).unwrap()
    }

    fn noted(file: &Path) -> bool {
        note(file).unwrap().is_some()
    }

    /// Each list with something in it (its last good copy the same), below a folder that syncs.
    fn filled(name: &str) -> TestDir {
        let d = TestDir::new(&format!("listguard-{name}"));
        fs::create_dir_all(d.join("library-sync")).unwrap();
        LibraryMeta::load(&d).set_note(Path::new(GAME), "old").unwrap();
        assert!(Favorites::load(&d).toggle("gb", "Tetris", Path::new(GAME)).unwrap());
        let mut p = Prefs::load(&d);
        p.add_shelf("Racing", Default::default());
        p.save_now(&d).unwrap();
        for f in LISTS {
            fs::remove_file(d.join(format!("{f}.partial"))).unwrap();
        }
        d
    }

    const LISTS: [&str; 3] = ["library.json", "favorites.json", "curator.json"];

    /// One of the three lists as the app has it: loaded, and saved with one more thing in it.
    enum App {
        Library(LibraryMeta),
        Favorites(Favorites),
        Curator(Prefs),
    }

    impl App {
        fn load(file: &str, d: &Path) -> App {
            match file {
                "library.json" => App::Library(LibraryMeta::load(d)),
                "favorites.json" => App::Favorites(Favorites::load(d)),
                _ => App::Curator(Prefs::load(d)),
            }
        }

        fn reading(&self) -> Reading {
            match self {
                App::Library(m) => m.reading(),
                App::Favorites(f) => f.reading(),
                App::Curator(p) => p.reading(),
            }
        }

        /// How many of the entries of `filled` and of `save` are in it.
        fn len(&self) -> usize {
            match self {
                App::Library(m) => m.games().len(),
                App::Favorites(f) => f.list.len(),
                App::Curator(p) => p.shelves.len(),
            }
        }

        fn save(&mut self, d: &Path) -> io::Result<()> {
            let new = Path::new("/storage/roms/gb/New.gb");
            match self {
                App::Library(m) => m.set_note(new, "new"),
                App::Favorites(f) => f.set_saved("gb", "New", new, true).map(|_| ()),
                App::Curator(p) => {
                    p.add_shelf("New", Default::default());
                    p.save_now(d)
                }
            }
        }
    }

    fn names(d: &Path) -> Vec<String> {
        let mut n: Vec<String> = fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        n.sort();
        n
    }

    /// Only the file is gone (a card check moved it away): its last good copy is still the list. One that can't be read either is
    /// set aside, not written over: it may be the only thing left.
    #[test]
    fn a_missing_file_still_has_its_last_good_copy() {
        for file in LISTS {
            let d = filled("only-copy");
            fs::remove_file(d.join(file)).unwrap();
            let mut app = App::load(file, &d);
            assert_eq!((app.reading(), app.len()), (Reading::Backup, 1), "{file}");
            app.save(&d).unwrap();
            assert_eq!(App::load(file, &d).len(), 2, "{file}");
            assert!(noted(&d.join(file)), "{file}");

            let d = filled("only-bad-copy");
            fs::remove_file(d.join(file)).unwrap();
            fs::write(d.join(format!("{file}.bak")), "{\"cut").unwrap();
            let mut app = App::load(file, &d);
            assert_eq!((app.reading(), app.len()), (Reading::Unreadable, 0), "{file}");
            app.save(&d).unwrap();
            assert_eq!(read(d.join(format!("{file}.bak.damaged"))), "{\"cut", "{file}");
        }
    }

    /// The very first save, before there is even a folder for it.
    #[test]
    fn the_first_save_makes_its_folder() {
        for file in LISTS {
            let d = TestDir::new("listguard-first");
            let data = d.join("not/yet");
            let mut app = App::load(file, &data);
            assert_eq!(app.reading(), Reading::Missing, "{file}");
            app.save(&data).unwrap();
            assert_eq!((App::load(file, &data).len(), names(&data)), (1, vec![file.to_string(), format!("{file}.bak")]), "{file}");
        }
    }

    /// Files that are not one of these lists keep their reset: deleted is deleted, whatever a last good copy says.
    #[test]
    fn other_settings_are_still_reset_by_deleting_their_file() {
        let d = TestDir::new("listguard-others");
        fs::create_dir_all(&d).unwrap();
        fsutil::write_json(&d.join("leds.json"), &[1]).unwrap();
        fs::remove_file(d.join("leds.json")).unwrap();
        assert_eq!(fsutil::read_json_or_backup::<Vec<u8>>(&d.join("leds.json")), None);
    }

    /// A card that gives no answer about a file has not said that there is none.
    #[test]
    fn a_failed_look_is_not_a_missing_file() {
        for file in LISTS {
            let d = filled("no-answer");
            let (main, copy) = (d.join(file), d.join(format!("{file}.bak")));
            fs::remove_file(&main).unwrap();
            fs::remove_file(&copy).unwrap();
            assert_eq!(App::load(file, &d).reading(), Reading::Missing, "{file}");
            for unknown in [&main, &copy] {
                let _fault = faults::no_stats(std::slice::from_ref(unknown));
                assert_eq!(App::load(file, &d).reading(), Reading::Unreadable, "{file}");
            }
        }
    }

    /// A damaged file the card gives no answer about when it is to be set aside: the save waits, and nothing was moved.
    #[test]
    fn a_failed_look_before_a_save_refuses_it() {
        for file in LISTS {
            for unknown in ["", ".bak", ".partial"] {
                let d = filled("no-answer-save");
                for name in [file.to_string(), format!("{file}.bak")] {
                    fs::write(d.join(name), "{\"cut").unwrap();
                }
                let mut app = App::load(file, &d);
                let before = names(&d);
                {
                    let _fault = faults::no_stats(&[d.join(format!("{file}{unknown}"))]);
                    assert!(app.save(&d).is_err(), "{file}{unknown}");
                }
                assert_eq!((names(&d), read(d.join(file))), (before, "{\"cut".to_string()), "{file}{unknown}");
                app.save(&d).unwrap();
                assert!(d.join(format!("{file}.damaged")).is_file() && noted(&d.join(file)), "{file}{unknown}");
            }
        }
    }

    /// The card reads again by the time of the save: the list still began empty, so what is there now is kept and the new file
    /// noted as partial.
    #[test]
    fn a_list_that_could_not_be_read_for_a_moment_is_not_written_over() {
        for file in LISTS {
            let d = filled("moment");
            let (main, copy) = (d.join(file), d.join(format!("{file}.bak")));
            let whole = read(main.clone());
            let mut app = {
                let _fault = faults::no_reads(&[main.clone(), copy.clone()]);
                App::load(file, &d)
            };
            assert_eq!((app.reading(), app.len()), (Reading::Unreadable, 0), "{file}");
            // A copy of the list knows it as well.
            if let App::Curator(p) = &app {
                app = App::Curator(p.clone());
            }
            app.save(&d).unwrap();
            assert_eq!(read(d.join(format!("{file}.damaged"))), whole, "{file}");
            assert!(noted(&main), "{file}");

            // Only the file itself failed, and the copy read in its place is older: the file is the better one.
            let d = filled("moment-copy");
            let (main, copy) = (d.join(file), d.join(format!("{file}.bak")));
            let old = read(copy.clone());
            App::load(file, &d).save(&d).unwrap();
            let newer = read(main.clone());
            fs::write(&copy, old).unwrap();
            let mut app = {
                let _fault = faults::no_reads(&[main.clone()]);
                App::load(file, &d)
            };
            assert_eq!((app.reading(), app.len()), (Reading::Backup, 1), "{file}");
            app.save(&d).unwrap();
            assert_eq!(read(d.join(format!("{file}.damaged"))), newer, "{file}");
        }
    }

    /// Something that is no file in the file's or the copy's place is not ours to move: the save is refused, and what is in it stays.
    #[test]
    fn a_folder_in_a_lists_place_stays_with_what_is_in_it() {
        for file in LISTS {
            for (folder, other) in [("", ".bak"), (".bak", "")] {
                for good in [true, false] {
                    let d = filled("folder");
                    let (at, other) = (d.join(format!("{file}{folder}")), d.join(format!("{file}{other}")));
                    fs::remove_file(&at).unwrap();
                    fs::create_dir(&at).unwrap();
                    fs::write(at.join("mine.txt"), "mine").unwrap();
                    if !good {
                        fs::write(&other, "{\"cut").unwrap();
                    } else if folder == ".bak" {
                        continue; // The file itself is good: nothing to keep, `fsutil` says that there is no copy.
                    }
                    let mut app = App::load(file, &d);
                    assert_eq!(app.reading(), if good { Reading::Backup } else { Reading::Unreadable }, "{file}{folder}");
                    let (before, was) = (names(&d), read(other.clone()));
                    assert!(app.save(&d).is_err(), "{file}{folder} {good}");
                    assert_eq!((names(&d), read(at.join("mine.txt")), read(other)), (before, "mine".to_string(), was), "{file}{folder} {good}");
                }
            }
        }
    }

    /// A card without a rename that spares what is there: the damaged file is copied to a name of its own, and a file that turns up
    /// under that name meanwhile stays.
    #[test]
    fn without_a_safe_rename_nothing_is_replaced() {
        for file in LISTS {
            let d = filled("no-rename");
            for name in [file.to_string(), format!("{file}.bak")] {
                fs::write(d.join(name), "{\"cut").unwrap();
            }
            let mut app = App::load(file, &d);
            let _fault = faults::no_rename(Some("theirs"));
            app.save(&d).unwrap();
            assert_eq!(read(d.join(format!("{file}.bak.damaged"))), "theirs", "{file}");
            assert_eq!(read(d.join(format!("{file}.bak.damaged-2"))), "{\"cut", "{file}");
            assert_eq!(read(d.join(format!("{file}.damaged"))), "{\"cut", "{file}");
            assert_eq!(App::load(file, &d).len(), 1, "{file}: the new list");
        }
    }

    /// The card doesn't confirm that the damaged file has its new name: nothing is written in its place.
    #[test]
    fn a_folder_that_does_not_reach_the_card_refuses_the_save() {
        let d = filled("folder-sync");
        for name in ["favorites.json", "favorites.json.bak"] {
            fs::write(d.join(name), "[{").unwrap();
        }
        let mut app = App::load("favorites.json", &d);
        fsutil::dir_syncs_fail(true);
        let refused = app.save(&d);
        fsutil::dir_syncs_fail(false);
        assert!(refused.is_err() && !d.join("favorites.json").exists());
        assert_eq!(read(d.join("favorites.json.damaged")), "[{");
        app.save(&d).unwrap();
        assert!(noted(&d.join("favorites.json")));
    }

    /// The note goes only as the one that was seen: one made since stands for another list.
    #[test]
    fn a_note_made_since_is_not_taken_away() {
        let d = TestDir::new("listguard-note");
        fs::create_dir_all(&d).unwrap();
        let file = d.join("favorites.json");
        fs::write(&file, "[]").unwrap();
        fs::write(note_path(&file), "first").unwrap();
        let seen = note(&file).unwrap().unwrap();
        fs::write(note_path(&file), "second").unwrap();
        whole_again(&file, &seen).unwrap();
        assert!(noted(&file));
        fsutil::dir_syncs_fail(true);
        let refused = whole_again(&file, b"second");
        fsutil::dir_syncs_fail(false);
        assert!(refused.is_err() && noted(&file));
        whole_again(&file, b"second").unwrap();
        assert!(!noted(&file));
        whole_again(&file, b"second").unwrap();
    }

    /// The damaged file and its damaged copy stay beside the new list, and a second accident takes nothing from the first.
    #[test]
    fn a_save_after_an_unreadable_start_keeps_what_was_there() {
        let d = TestDir::new("listguard-keeps");
        fs::create_dir_all(&d).unwrap();
        for (round, name) in ["library.json.damaged", "library.json.damaged-2"].iter().enumerate() {
            fs::write(d.join("library.json"), format!("{{\"games\": {{ cut {round}")).unwrap();
            fs::write(d.join("library.json.bak"), format!("half {round}")).unwrap();
            let mut m = LibraryMeta::load(&d);
            assert_eq!(m.reading(), Reading::Unreadable);
            assert!(!d.join(name).exists(), "looking changes nothing");
            m.set_note(Path::new(GAME), "after").unwrap();
            m.set_note(Path::new(GAME), "after, again").unwrap();
            assert_eq!(read(d.join(name)), format!("{{\"games\": {{ cut {round}"));
            assert_eq!(read(d.join(name.replace(".json", ".json.bak"))), format!("half {round}"));
            assert_eq!(LibraryMeta::load(&d).get(Path::new(GAME)).note, "after, again");
        }
        assert_eq!(read(d.join("library.json.damaged")), "{\"games\": { cut 0", "the first one is still the first one");
        assert!(!d.join("library.json.damaged-3").exists(), "one copy for each accident, not for each save");
    }

    /// Every way a list is saved goes past the guard, the card writer's too.
    #[test]
    fn every_kind_of_save_sets_the_damaged_file_aside() {
        type Save = fn(&Path);
        let saves: [(&str, &str, Save); 6] = [
            ("library.json", "status", |d| LibraryMeta::load(d).set_status(Path::new(GAME), crate::library_meta::Status::Playing).unwrap()),
            ("library.json", "session", |d| {
                let mut m = LibraryMeta::load(d);
                m.note_session(Path::new(GAME), 90);
                m.save_sessions_soon();
            }),
            ("library.json", "film", |d| LibraryMeta::load(d).set_unwrapped_soon(Path::new(GAME), |r| assert!(r.is_ok())).unwrap()),
            ("library.json", "case", |d| {
                let case = crate::case_stickers::CaseStickers { completed: true, ..Default::default() };
                LibraryMeta::load(d).set_case_stickers_soon(Path::new(GAME), case, |r| assert!(r.is_ok())).unwrap()
            }),
            ("favorites.json", "star", |d| assert!(Favorites::load(d).toggle("gb", "Tetris", Path::new(GAME)).unwrap())),
            ("curator.json", "switch", |d| assert!(crate::curator::prefs::Prefs::load(d).save(d))),
        ];
        for (file, what, save) in saves {
            let d = TestDir::new(&format!("listguard-{what}"));
            fs::create_dir_all(d.join("library-sync")).unwrap();
            fs::write(d.join(file), "\0\0\0\0").unwrap();
            fs::write(d.join(format!("{file}.bak")), "").unwrap();
            save(&d);
            assert!(fsutil::settle());
            assert_eq!(read(d.join(format!("{file}.damaged"))), "\0\0\0\0", "{what}");
            assert!(noted(&d.join(file)), "{what}");
            assert!(serde_json::from_str::<serde_json::Value>(&read(d.join(file))).is_ok(), "{what}: the new list is there");
        }
    }

    /// A good list is saved as ever, and where Library data never ran nothing is noted either.
    #[test]
    fn a_good_or_new_list_leaves_nothing_beside_it() {
        let d = TestDir::new("listguard-good");
        fs::create_dir_all(&d).unwrap();
        for note in ["first", "second"] {
            LibraryMeta::load(&d).set_note(Path::new(GAME), note).unwrap();
        }
        let mut names: Vec<String> = fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        assert_eq!(names, ["library.json", "library.json.bak"]);
    }

    /// The last good copy was read: the damaged file goes, the list stays, and the note says it may be an older one.
    #[test]
    fn a_list_from_its_last_good_copy_is_noted_but_not_set_aside() {
        let d = TestDir::new("listguard-backup");
        fs::create_dir_all(d.join("library-sync")).unwrap();
        Favorites::load(&d).toggle("gb", "Tetris", Path::new(GAME)).unwrap();
        fs::remove_file(d.join("favorites.json.partial")).unwrap();
        fs::write(d.join("favorites.json"), "[{").unwrap();
        let mut f = Favorites::load(&d);
        assert_eq!((f.reading(), f.list.len()), (Reading::Backup, 1));
        f.toggle("gb", "Zelda", Path::new("/storage/roms/gb/Zelda.gb")).unwrap();
        assert!(noted(&d.join("favorites.json")) && !d.join("favorites.json.damaged").exists());
        assert_eq!(Favorites::load(&d).list.len(), 2);
    }

    /// Stopped between the two: the next start still knows the list as unreadable, and its save keeps both.
    #[test]
    fn set_aside_only_halfway_the_next_start_keeps_the_rest() {
        let d = TestDir::new("listguard-halfway");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("favorites.json"), "[{").unwrap();
        fs::write(d.join("favorites.json.bak"), "[{\"half").unwrap();
        // The copy can't be moved: no name is left for it.
        for n in 1..=DAMAGED_MAX {
            fs::write(d.join(if n == 1 { "favorites.json.bak.damaged".to_string() } else { format!("favorites.json.bak.damaged-{n}") }), "kept").unwrap();
        }
        assert!(Favorites::load(&d).set_saved("gb", "Tetris", Path::new(GAME), true).is_err());
        let mut f = Favorites::load(&d);
        assert_eq!(f.reading(), Reading::Unreadable);
        fs::remove_file(d.join("favorites.json.bak.damaged-3")).unwrap();
        assert!(f.set_saved("gb", "Tetris", Path::new(GAME), true).unwrap());
        assert_eq!((read(d.join("favorites.json.damaged")), read(d.join("favorites.json.bak.damaged-3"))), ("[{".into(), "[{\"half".into()));
    }

    /// The damaged file can't be kept: the save is refused, and a browser's star is not shown as saved.
    #[test]
    fn a_save_that_can_not_keep_the_damaged_file_is_refused() {
        let d = TestDir::new("listguard-refused");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("favorites.json"), "[{").unwrap();
        for n in 1..=DAMAGED_MAX {
            fs::write(d.join(if n == 1 { "favorites.json.damaged".to_string() } else { format!("favorites.json.damaged-{n}") }), "kept").unwrap();
        }
        let mut f = Favorites::load(&d);
        assert!(f.set_saved("gb", "Tetris", Path::new(GAME), true).is_err());
        assert!(!f.contains(Path::new(GAME)));
        assert_eq!(read(d.join("favorites.json")), "[{", "nothing was written over it");
        // Room again: the same list saves.
        fs::remove_file(d.join("favorites.json.damaged-7")).unwrap();
        assert!(f.set_saved("gb", "Tetris", Path::new(GAME), true).unwrap());
        assert_eq!(read(d.join("favorites.json.damaged-7")), "[{");
    }

    /// curator.json has a switch the player turned off (Play history) beside its shelves. However the file and its copy were
    /// found, the start after a save made from that still has it off, and says that nobody knows what it was.
    #[test]
    fn a_switch_nobody_could_read_is_off_after_the_next_start_too() {
        type Break = fn(&Path, &Path) -> Option<faults::Fault>;
        let ways: [(&str, Break, Reading); 6] = [
            ("the file is gone", |file, _| { fs::remove_file(file).unwrap(); None }, Reading::Backup),
            ("the file is cut off", |file, _| { fs::write(file, "{\"shelves\"").unwrap(); None }, Reading::Backup),
            ("both are cut off", |file, copy| { fs::write(file, "{").unwrap(); fs::write(copy, "").unwrap(); None }, Reading::Unreadable),
            ("the file can't be read", |file, _| Some(faults::no_reads(&[file.into()])), Reading::Backup),
            ("neither can be read", |file, copy| Some(faults::no_reads(&[file.into(), copy.into()])), Reading::Unreadable),
            ("the file is gone, the copy can't be read", |file, copy| { fs::remove_file(file).unwrap(); Some(faults::no_reads(&[copy.into()])) }, Reading::Unreadable),
        ];
        for (what, damage, reading) in ways {
            let d = filled("switch");
            let (file, copy) = (d.join("curator.json"), d.join("curator.json.bak"));
            let switched_on = fs::read(&file).unwrap();
            Prefs::load(&d).edit(&d, |p| p.history = false).unwrap();
            // The copy is from before the switch.
            fs::write(&copy, switched_on).unwrap();
            let fault = damage(&file, &copy);
            let mut p = Prefs::load(&d);
            assert_eq!((p.reading(), p.history, p.history_unknown), (reading, false, true), "{what}");
            p.edit(&d, |p| p.add_shelf("New", Default::default())).unwrap();
            drop(fault);
            for start in 1..=2 {
                let mut p = Prefs::load(&d);
                assert_eq!((p.reading(), p.history, p.history_unknown), (Reading::Good, false, true), "{what}, start {start}");
                assert!(p.shelves.iter().any(|s| s.name == "New"), "{what}");
                p.edit(&d, |p| p.shelves[0].pinned = false).unwrap();
            }
            Prefs::load(&d).edit(&d, |p| p.history = true).unwrap();
            let p = Prefs::load(&d);
            assert!(p.history && !p.history_unknown, "{what}: the player's word");
        }
    }
}
