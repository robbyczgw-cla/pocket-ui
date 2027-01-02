//! Puts an unpacked backup in place of a phone's saves (`save_transfer` decides what goes where; docs/ANDROID-MVP.md).
//!
//! Three folders lie beside the saves meanwhile: [`IMPORT_PART`] with what was unpacked, [`IMPORT_OLD`] with the phone's own
//! folders once they moved aside, and [`IMPORT_KEPT`] with everything that was neither carried over nor known to be ours.
//! Nothing in `import.kept` is ever removed by pocket-ui.
//!
//! The journal ([`IMPORT_JOURNAL`]) says how far it got. It is on the disk before the step it speaks of:
//!
//! | phase     | what happens                                                                                          |
//! |-----------|-------------------------------------------------------------------------------------------------------|
//! | `swap`    | every folder of the phone's moves aside, every one of the backup's moves in                           |
//! | `undo`    | the way back, after three tries: from here on only back, until all of the phone's own is there again  |
//! | `list`    | everything moved in. The phone's protected moments are read whole and written down                    |
//! | `carry`   | each of them gets a kept name in the new folder, or a copy that is there already is confirmed. Before |
//! |           | them a PSP's `PSP/NAND` moves over whole: no backup has it, and its game goes on needing it           |
//! | `carried` | all of them are confirmed. Only now something is removed, and only what is known to be replaceable    |
//! | `done`    | the games are free again. The journal is removed last                                                 |
//! | `aside`   | the way out of `list` and `carry`, after three tries: the phone's old folders are kept as a whole,    |
//! |           | but for a PSP's `PSP/NAND`: until that has moved over, the games stay locked                          |
//!
//! A process that finds a journal first has the disk confirm it, and goes on from there. The games it names stay locked
//! until `done` is confirmed ([`waiting`], which `save_copy::try_lock_game` asks), also after a restart: a game sees all of
//! the old saves or all of the new ones, never half of either.

use crate::fsutil::owned::{self, act, confirm, look, move_own, own, point, sync_dir_proven, Confirmed, Content, Durable, Ident, Look, Moved, Own};
use crate::moments::carry::{self, Role};
use crate::save_copy::GameLock;
use crate::save_transfer::{is_game_folder, is_psp_system, is_save, ImportPlan, FOLDERS};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

/// Where an import's files wait beside the saves until all of them are there.
pub const IMPORT_PART: &str = "import.part";
/// The phone's folders an import replaces, until everything in them is carried over or kept.
pub const IMPORT_OLD: &str = "import.old";
/// How far the import got.
pub const IMPORT_JOURNAL: &str = "import.commit";
/// What an import didn't take over and pocket-ui can't call its own: a folder for each import, never removed.
pub const IMPORT_KEPT: &str = "import.kept";
/// Held while an import is put in place or finished.
pub const IMPORT_LOCK: &str = "import.lock";

/// So often a phase is tried in a row, ends of the process included.
const TRIES: u8 = 3;
/// How long finishing an import waits for a start that is just looking at its game.
const GAME_WAIT: Duration = Duration::from_secs(2);
/// The journal and the notes are small; anything larger isn't one.
const MAX_JOURNAL: u64 = 64 << 20;
/// More folders than `import.kept` ever has in a row.
const MAX_IDS: u64 = 10_000;

// ---- What lies in a folder ------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Folder,
    /// A link or anything else.
    Other,
}

/// One entry of [`inventory`], with its path below the folder.
#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub kind: EntryKind,
    pub len: u64,
    pub mtime_ns: i128,
}

/// Everything below `dir`, links not followed. Strict: whatever can't be read ends it, and nothing is left out. A folder
/// that isn't there is empty.
pub fn inventory(dir: &Path) -> io::Result<Vec<Entry>> {
    fn walk(root: &Path, below: &Path, found: &mut Vec<Entry>) -> io::Result<()> {
        use std::os::unix::fs::MetadataExt;
        let dir = root.join(below);
        let mut names = act("read_dir", &dir, || std::fs::read_dir(&dir)?.map(|e| e.map(|e| e.file_name())).collect::<io::Result<Vec<_>>>())?;
        names.sort();
        for name in names {
            let path = below.join(&name);
            let m = act("lstat", &root.join(&path), || std::fs::symlink_metadata(root.join(&path)))?;
            let kind = if m.is_dir() { EntryKind::Folder } else if m.is_file() { EntryKind::File } else { EntryKind::Other };
            found.push(Entry { path: path.clone(), kind, len: m.len(), mtime_ns: i128::from(m.mtime()) * 1_000_000_000 + i128::from(m.mtime_nsec()) });
            if kind == EntryKind::Folder {
                walk(root, &path, found)?;
            }
        }
        Ok(())
    }
    let mut found = Vec::new();
    match std::fs::symlink_metadata(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(found),
        Err(e) => return Err(e),
        Ok(m) if !m.is_dir() => return Err(io::Error::other("not a folder")),
        Ok(_) => {}
    }
    walk(dir, Path::new(""), &mut found)?;
    Ok(found)
}

/// Removes the folders below `dir`, and `dir`, that have nothing in them. True: nothing is left of it. A file ends no
/// call: it stays, with every folder it is in.
pub fn remove_empty_tree(dir: &Path) -> io::Result<bool> {
    let mut folders: Vec<PathBuf> = inventory(dir)?.into_iter().filter(|e| e.kind == EntryKind::Folder).map(|e| dir.join(e.path)).collect();
    folders.insert(0, dir.to_path_buf());
    for f in folders.iter().rev() {
        match act("remove_dir", f, || std::fs::remove_dir(f)) {
            Err(e) if !matches!(e.raw_os_error(), Some(libc::ENOTEMPTY | libc::EEXIST | libc::ENOENT)) => return Err(e),
            _ => {}
        }
    }
    match look(dir) {
        Look::Free => Ok(true),
        Look::Unknown(e) => Err(e),
        _ => Ok(false),
    }
}

// ---- What the player decided on -------------------------------------------------------------------------------------

/// One entry of a game's folders as it was when the player was asked.
#[derive(Clone, Debug, PartialEq)]
struct SeenEntry {
    path: PathBuf,
    kind: EntryKind,
    len: u64,
    /// None for what isn't a regular file, and below the two folders that only have their names compared.
    content: Option<Content>,
    /// Only where the content isn't known.
    mtime_ns: Option<i128>,
}

/// The games' files as they were when the player decided. Only [`ChoiceSeen::look`] fills it, together with the answer to
/// whether there are saves, and an import uses it up.
#[derive(Debug, Default, PartialEq)]
pub struct ChoiceSeen {
    games: BTreeMap<String, Vec<SeenEntry>>,
}

impl ChoiceSeen {
    /// Looks at the game's folders under its lock and remembers them. True: there are saves. An error is never "no saves".
    pub(crate) fn look(&mut self, data: &Path, key: &str) -> io::Result<bool> {
        let lock = crate::save_copy::try_lock_game(data, key)?.ok_or_else(|| io::Error::from_raw_os_error(libc::EBUSY))?;
        let entries = entries_of(data, &lock)?;
        let any = entries.iter().any(|e| e.kind == EntryKind::File && is_save(&e.path));
        self.games.insert(key.to_string(), entries);
        Ok(any)
    }

    /// Only the games of `keys`.
    pub(crate) fn only(mut self, keys: &BTreeSet<&str>) -> ChoiceSeen {
        self.games.retain(|k, _| keys.contains(k.as_str()));
        self
    }
}

/// A PSP's system files may be gigabytes, and no import ever removes them: name, size and time are enough.
fn only_named(path: &Path) -> bool {
    let mut parts = path.components().skip(2).filter_map(|c| c.as_os_str().to_str());
    parts.next().is_some_and(|psp| parts.next().is_some_and(|name| is_psp_system(&[psp], name)))
}

/// The folders `PSP/NAND` in a game's saves folder, whatever their case, by their path below it. Links are none.
fn nands(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let folders = |below: &Path, name: &str| -> io::Result<Vec<PathBuf>> {
        let dir = dir.join(below);
        if !matches!(at(&dir)?, At::Dir(_)) {
            return Ok(Vec::new());
        }
        let mut all = Vec::new();
        for e in act("read_dir", &dir, || std::fs::read_dir(&dir)?.collect::<io::Result<Vec<_>>>())? {
            if e.file_name().eq_ignore_ascii_case(name) && e.file_type()?.is_dir() {
                all.push(below.join(e.file_name()));
            }
        }
        all.sort();
        Ok(all)
    };
    let mut all = Vec::new();
    for psp in folders(Path::new(""), "PSP")? {
        all.extend(folders(&psp, "NAND")?);
    }
    Ok(all)
}

fn entries_of(data: &Path, lock: &GameLock) -> io::Result<Vec<SeenEntry>> {
    let mut all = Vec::new();
    for folder in FOLDERS {
        let name = Path::new(folder).join(lock.key());
        for e in inventory(&data.join(&name))? {
            let path = name.join(&e.path);
            let whole = e.kind == EntryKind::File && !only_named(&path);
            let content = if whole { Some(own(&data.join(&path))?.content()?) } else { None };
            all.push(SeenEntry { mtime_ns: (e.kind == EntryKind::File && !whole).then_some(e.mtime_ns), len: if e.kind == EntryKind::File { e.len } else { 0 }, path, kind: e.kind, content });
        }
    }
    Ok(all)
}

// ---- The player's own battery saves ---------------------------------------------------------------------------------

/// The folder of the notes in the app's data, a file for each game. It isn't part of a backup.
pub const NOTES: &str = "battery-notes";

/// What the player's note says of one file: which memory it is and what was written, all of it.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Note {
    kind: String,
    len: u64,
    sha256: String,
}

/// The core memory a battery save's ending stands for.
fn memory_of(name: &str) -> Option<&'static str> {
    match name.rsplit_once('.')?.1 {
        "srm" => Some("SAVE_RAM"),
        "rtc" => Some("RTC"),
        _ => None,
    }
}

/// The player wrote `file`, the whole of it, as the battery save at `path`. A note that can't be written costs nothing but
/// room: an import keeps the file then instead of replacing it.
pub fn note_battery(notes: &Path, path: &Path, file: &[u8]) {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return };
    let Some(kind) = memory_of(name) else { return };
    let mut all = read_notes(notes);
    all.insert(name.to_string(), Note { kind: kind.into(), len: file.len() as u64, sha256: hex(Content::of(file).sha256()) });
    let done = notes.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| crate::fsutil::write_atomic(notes, &serde_json::to_vec(&all).unwrap_or_default()));
    if let Err(e) = done {
        eprintln!("battery save: no note of {name}: {e}");
    }
}

fn read_notes(notes: &Path) -> BTreeMap<String, Note> {
    std::fs::read(notes).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// ---- The journal ----------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    /// Also what a journal of an older version says, which has no phase.
    #[default]
    Swap,
    Undo,
    List,
    Carry,
    Carried,
    Done,
    Aside,
}

/// A game's folder with the inodes of the phone's and of the backup's. None: there is none. A folder is known by this,
/// never by its name: another one may lie there by now.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct Folder {
    name: String,
    old: Option<u64>,
    new: Option<u64>,
}

/// One protected original: where it lies below `import.old`, and the name it gets below the app's data.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Keep {
    from: String,
    to: String,
    /// The start of its game's names, with the folder of its core, below the app's data. Only a name of exactly this one counts.
    #[serde(default)]
    base: String,
    /// Only a kept name is as good as the one it had.
    #[serde(default = "yes")]
    protected: bool,
    len: u64,
    sha256: String,
    #[serde(default)]
    confirmed: bool,
    /// Its picture, which goes beside it wherever it goes.
    #[serde(default)]
    picture: Option<Picture>,
}

fn yes() -> bool {
    true
}

impl Keep {
    /// Whether the name it is to have is one that protects it: asked before it moves, and again before anything goes for it.
    fn admitted(&self, data: &Path) -> bool {
        self.base_in(data).is_some_and(|base| carry::admits(&data.join(&self.to), &base, self.packed(), self.protected))
    }

    fn base_in(&self, data: &Path) -> Option<PathBuf> {
        if self.base.is_empty() { carry::base_of(&data.join(&self.to)) } else { Some(data.join(&self.base)) }
    }

    fn packed(&self) -> bool {
        carry::is_packed(Path::new(&self.from))
    }
}

/// The picture of a protected original, below `import.old`.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Picture {
    from: String,
    len: u64,
    sha256: String,
}

/// A battery save or clock that the player wrote itself, as it was when the player of the game chose.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct OwnSave {
    from: String,
    len: u64,
    sha256: String,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Journal {
    remove: Vec<String>,
    place: Vec<String>,
    /// This import's own folders under [`IMPORT_KEPT`]: `<id>.old`, `<id>.part`, `<id>.extra`.
    id: u64,
    phase: Phase,
    tries: u8,
    folders: Vec<Folder>,
    keep: Vec<Keep>,
    own_saves: Vec<OwnSave>,
    /// Whose each states folder is, for the games of the library. Of any other one nothing is carried over or removed: all of
    /// it is kept as it lies there.
    games: BTreeMap<String, carry::Whose>,
    /// Games with a kept moment that was found nowhere. They wait for the player's word.
    blocked: Vec<String>,
    /// It ended with the phone's own saves.
    undone: bool,
}

impl Journal {
    /// Every folder the import touches, each once, in the plan's order.
    fn touched(&self) -> Vec<&String> {
        let mut seen = BTreeSet::new();
        self.remove.iter().chain(&self.place).filter(|n| seen.insert(n.as_str())).collect()
    }

    fn keys(&self) -> BTreeSet<&str> {
        self.touched().into_iter().filter_map(|n| n.split_once('/').map(|(_, k)| k)).collect()
    }

    fn valid(&self) -> bool {
        let below = |p: &str| Path::new(p).components().all(|c| matches!(c, std::path::Component::Normal(_))) && p.split('/').count() > 2;
        self.touched().into_iter().all(|n| is_game_folder(n))
            && self.folders.iter().all(|f| is_game_folder(&f.name))
            && self.keep.iter().all(|k| below(&k.from) && below(&k.to) && (k.base.is_empty() || below(&k.base)) && k.picture.as_ref().is_none_or(|p| below(&p.from)))
            && self.own_saves.iter().all(|o| below(&o.from))
    }
}

/// What the journal says. `Done` only once this process had the disk confirm it: seeing it isn't enough, a power cut can
/// still bring the one before back.
#[derive(Debug)]
pub enum JournalState {
    None,
    Open(Journal),
    Done(Journal),
    Unproven(Journal, io::Error),
    Unreadable,
}

pub fn journal_state(data: &Path) -> JournalState {
    let path = data.join(IMPORT_JOURNAL);
    // Another process may put the next one there, or remove it, while this one looks.
    for _ in 0..8 {
        match look(&path) {
            Look::Free => return JournalState::None,
            Look::File(_) => {}
            Look::Other | Look::Unknown(_) => return JournalState::Unreadable,
        }
        let read = own(&path).and_then(|own| own.read(MAX_JOURNAL).map(|(bytes, content)| (own, bytes, content)));
        let (own, bytes, content) = match read {
            Ok(r) => r,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => {
                eprintln!("saves import: the journal can't be read: {e}");
                return JournalState::Unreadable;
            }
        };
        let Some(journal) = serde_json::from_slice::<Journal>(&bytes).ok().filter(Journal::valid) else { return JournalState::Unreadable };
        match confirm(&own, &content) {
            Confirmed::Settled(_) if journal.phase == Phase::Done => return JournalState::Done(journal),
            Confirmed::Settled(_) => return JournalState::Open(journal),
            Confirmed::Unproven(e) => return JournalState::Unproven(journal, e),
            Confirmed::Changed => {}
        }
    }
    JournalState::Unreadable
}

/// Why a game can't start and nobody may touch its saves: an import isn't finished with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportPending {
    /// It has to be finished first ([`recover_import`]).
    Open,
    /// A kept moment wasn't found. The player decides ([`play_without`]).
    Missing,
}

impl std::fmt::Display for ImportPending {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.words())
    }
}

impl std::error::Error for ImportPending {}

impl ImportPending {
    /// For the player.
    pub fn words(self) -> &'static str {
        match self {
            ImportPending::Open => PENDING,
            ImportPending::Missing => MISSING,
        }
    }

    /// What a refused lock was refused for.
    pub fn of(e: &io::Error) -> Option<ImportPending> {
        e.get_ref()?.downcast_ref().copied()
    }
}

/// Said when a game waits for an import, and when a moment is gone.
pub const PENDING: &str = "This moment is still waiting for an unfinished import.";
pub const MISSING: &str = "A kept moment couldn't be found. Try again or play without it.";

/// Whether `key` has to wait. Asked with the game's lock held, so that the answer stays true.
pub fn waiting(data: &Path, key: &str) -> Option<ImportPending> {
    match journal_state(data) {
        JournalState::None => None,
        JournalState::Open(j) | JournalState::Unproven(j, _) => j.keys().contains(key).then_some(ImportPending::Open),
        JournalState::Done(j) => j.blocked.iter().any(|k| k == key).then_some(ImportPending::Missing),
        JournalState::Unreadable => Some(ImportPending::Open),
    }
}

// ---- The locks ------------------------------------------------------------------------------------------------------

/// Held as long as an import is put in place or finished. Only with it a game's lock can be had past the journal:
///
/// ```compile_fail,E0451
/// let lock = pocket_ui::save_import::ImportLock { data: "/data".into(), _file: todo!() };
/// let _ = pocket_ui::save_import::lock_for_import(&lock, "0123456789abcdef");
/// ```
#[derive(Debug)]
pub struct ImportLock {
    data: PathBuf,
    _file: crate::fsutil::FlockGuard,
}

impl ImportLock {
    /// Waits for the other process that has it.
    pub fn wait(data: &Path) -> io::Result<ImportLock> {
        let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(data.join(IMPORT_LOCK))?;
        Ok(ImportLock { data: data.to_path_buf(), _file: crate::fsutil::FlockGuard::wait(file)? })
    }
}

/// The lock of a game the import names, without asking the journal, which is this import's own. None: somebody has it.
pub fn lock_for_import(lock: &ImportLock, key: &str) -> io::Result<Option<GameLock>> {
    let until = std::time::Instant::now() + GAME_WAIT;
    loop {
        match crate::save_copy::flock_game(&lock.data, key)? {
            Some(l) => return Ok(Some(l)),
            None if std::time::Instant::now() >= until => return Ok(None),
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

fn lock_all(lock: &ImportLock, keys: &BTreeSet<&str>) -> io::Result<Option<Vec<GameLock>>> {
    let mut all = Vec::new();
    for key in keys {
        match lock_for_import(lock, key)? {
            Some(l) => all.push(l),
            None => return Ok(None),
        }
    }
    point("locked", &lock.data);
    Ok(Some(all))
}

// ---- What came of it ------------------------------------------------------------------------------------------------

#[derive(Debug, PartialEq)]
pub enum Imported {
    /// The backup's saves are in place. Where the phone's old files are that weren't carried over, if they hold anything.
    Done(Option<PathBuf>),
    /// It didn't work. Every game has exactly the saves it had.
    Undone,
    /// Nothing was changed: the saves aren't those any more that the player decided on. Ask again.
    Changed,
    /// Nothing was changed.
    Refused(String),
    /// It is under way and can't go on now. The games it names stay locked; [`recover_import`] tries again.
    Waiting(String),
}

fn proven(d: Durable) -> io::Result<()> {
    match d {
        Durable::Proven => Ok(()),
        Durable::Unproven(e) => Err(e),
    }
}

fn parent(path: &Path) -> &Path {
    path.parent().unwrap_or(Path::new("."))
}

/// The folder and those above it up to the app's data, each on the disk.
fn make_dirs(data: &Path, dir: &Path) -> io::Result<()> {
    if !dir.is_dir() {
        act("make_dirs", dir, || std::fs::create_dir_all(dir))?;
    }
    for d in dir.ancestors().take_while(|d| d.starts_with(data)) {
        proven(sync_dir_proven(d))?;
    }
    Ok(())
}

/// What lies at a folder's place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum At {
    Free,
    Dir(u64),
    Else,
}

fn at(path: &Path) -> io::Result<At> {
    use std::os::unix::fs::MetadataExt;
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => Ok(At::Dir(m.ino())),
        Ok(_) => Ok(At::Else),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(At::Free),
        Err(e) => Err(e),
    }
}

impl From<Option<u64>> for At {
    fn from(ino: Option<u64>) -> At {
        ino.map_or(At::Free, At::Dir)
    }
}

/// A whole folder to a name that is free, and both sides on the disk. Without the rename that can't replace, the plain one
/// does: over a folder with something in it or over a file it fails for a folder.
fn move_dir(data: &Path, from: &Path, to: &Path) -> io::Result<()> {
    make_dirs(data, parent(to))?;
    match owned::rename_free(from, to) {
        Err(e) if matches!(e.raw_os_error(), Some(libc::ENOSYS | libc::EINVAL)) => {
            if at(to)? != At::Free {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            act("rename", to, || std::fs::rename(from, to))?;
        }
        other => other?,
    }
    proven(sync_dir_proven(parent(to)))?;
    proven(sync_dir_proven(parent(from)))
}

/// The first number from `id` on that no import has a folder of. Only a name that is taken counts as one: when the folder
/// can't be read, or isn't one, that ends it.
fn free_id(data: &Path, id: u64) -> io::Result<u64> {
    'ids: for id in id..id.saturating_add(MAX_IDS) {
        for what in ["", ".old", ".part", ".extra"] {
            if at(&data.join(IMPORT_KEPT).join(format!("{id}{what}")))? != At::Free {
                continue 'ids;
            }
        }
        return Ok(id);
    }
    Err(io::Error::other("no free name for an import"))
}

/// How a folder's swap stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stands {
    Start,
    Middle,
    End,
    /// Somebody made something else at the game's place meanwhile.
    Foreign,
    Unclear,
}

/// Why an attempt ended.
#[derive(Debug)]
enum Stop {
    Failed(io::Error),
    /// Something lies where nothing explains it. Trying again changes nothing.
    Unclear(String),
    /// A protected original that is not on the list any more, or was never on it.
    Uncovered,
}

impl From<io::Error> for Stop {
    fn from(e: io::Error) -> Stop {
        Stop::Failed(e)
    }
}

struct Run<'a> {
    data: &'a Path,
    j: Journal,
}

impl Run<'_> {
    fn at_place(&self, name: &str) -> PathBuf {
        self.data.join(name)
    }

    fn aside(&self, name: &str) -> PathBuf {
        self.data.join(IMPORT_OLD).join(name)
    }

    fn part(&self, name: &str) -> PathBuf {
        self.data.join(IMPORT_PART).join(name)
    }

    fn kept(&self, what: &str) -> PathBuf {
        self.data.join(IMPORT_KEPT).join(format!("{}.{what}", self.j.id))
    }

    // ---- The journal's own steps ----

    /// Whole or not at all, and confirmed: the next step may rely on it.
    fn write(&self) -> io::Result<()> {
        let (path, bytes) = (self.data.join(IMPORT_JOURNAL), serde_json::to_vec(&self.j).map_err(io::Error::other)?);
        let new = self.data.join(format!("{IMPORT_JOURNAL}.tmp"));
        act("write_journal", &new, || {
            use std::io::Write;
            let mut f = std::fs::File::create(&new)?;
            f.write_all(&bytes)?;
            f.sync_all()
        })?;
        act("replace_journal", &path, || std::fs::rename(&new, &path))?;
        match confirm(&own(&path)?, &Content::of(&bytes)) {
            Confirmed::Settled(_) => {
                point(phase_point(self.j.phase), &path);
                Ok(())
            }
            Confirmed::Unproven(e) => Err(e),
            Confirmed::Changed => Err(io::Error::other("the journal isn't the one that was written")),
        }
    }

    fn enter(&mut self, phase: Phase, tries: u8) -> io::Result<()> {
        let before = (self.j.phase, self.j.tries);
        (self.j.phase, self.j.tries) = (phase, tries);
        self.write().inspect_err(|_| (self.j.phase, self.j.tries) = before)
    }

    /// The next free name for this import's folders: written down before anything moves there.
    fn free_id(&mut self, what: &str) -> io::Result<()> {
        if at(&self.kept(what))? == At::Free {
            return Ok(());
        }
        let before = self.j.id;
        self.j.id = free_id(self.data, before)?;
        self.write().inspect_err(|_| self.j.id = before)
    }

    // ---- The swap ----

    fn stands(&self, f: &Folder) -> io::Result<Stands> {
        let (here, aside, part) = (at(&self.at_place(&f.name))?, at(&self.aside(&f.name))?, at(&self.part(&f.name))?);
        let (old, new) = (At::from(f.old), At::from(f.new));
        Ok(if here == new && aside == old && part == At::Free {
            Stands::End
        } else if here == old && aside == At::Free && part == new {
            Stands::Start
        } else if here == At::Free && aside == old && part == new {
            Stands::Middle
        } else if here != At::Free && here != old && here != new && aside == old && part == new {
            Stands::Foreign
        } else {
            Stands::Unclear
        })
    }

    /// Every folder to its end, or back to its start.
    fn swap(&mut self, back: bool) -> Result<(), Stop> {
        let goal = if back { Stands::Start } else { Stands::End };
        for f in self.j.folders.clone() {
            let (here, aside, part) = (self.at_place(&f.name), self.aside(&f.name), self.part(&f.name));
            for _ in 0..8 {
                let stands = self.stands(&f)?;
                if stands == goal {
                    break;
                }
                match (stands, back) {
                    (Stands::Unclear, _) => return Err(Stop::Unclear(f.name)),
                    (Stands::Foreign, _) => self.put_extra(&f.name)?,
                    (Stands::Start, false) if f.old.is_some() => move_dir(self.data, &here, &aside)?,
                    // There was none: it starts in the middle.
                    (Stands::Start | Stands::Middle, false) => move_dir(self.data, &part, &here)?,
                    (Stands::Middle, true) => move_dir(self.data, &aside, &here)?,
                    (Stands::End, true) if f.new.is_some() => move_dir(self.data, &here, &part)?,
                    (Stands::End, true) => move_dir(self.data, &aside, &here)?,
                    (Stands::End, false) | (Stands::Start, true) => {}
                }
            }
        }
        // Also what an earlier process moved counts only once this one had it confirmed.
        for base in [self.data.to_path_buf(), self.data.join(IMPORT_OLD), self.data.join(IMPORT_PART)] {
            for dir in FOLDERS.iter().map(|f| base.join(f)).chain([base.clone()]) {
                if at(&dir)? != At::Free {
                    proven(sync_dir_proven(&dir))?;
                }
            }
        }
        for f in &self.j.folders {
            if self.stands(f)? != goal {
                return Err(Stop::Unclear(f.name.clone()));
            }
        }
        Ok(())
    }

    /// Empty folders go, as a game's start makes them. Anything else is kept as a whole.
    fn put_extra(&mut self, name: &str) -> io::Result<()> {
        let here = self.at_place(name);
        if matches!(at(&here)?, At::Dir(_)) && remove_empty_tree(&here)? {
            return proven(sync_dir_proven(parent(&here)));
        }
        if at(&self.kept("extra").join(name))? != At::Free {
            // One of this import's is there already: this one gets a folder of its own.
            self.free_id("extra")?;
        }
        move_dir(self.data, &here, &self.kept("extra").join(name))
    }

    // ---- The phone's protected moments ----

    /// Every protected original of a game that lies in `import.old` now, whole.
    fn protected(&self) -> io::Result<Vec<Original>> {
        let mut all = Vec::new();
        for f in self.j.folders.iter().filter(|f| f.name.starts_with("states/") && f.old.is_some()) {
            let dir = self.aside(&f.name);
            let entries = inventory(&dir)?;
            let Some(whose) = f.name.split_once('/').and_then(|(_, key)| self.j.games.get(key)) else { continue };
            let names: Vec<PathBuf> = entries.iter().map(|e| e.path.clone()).chain(inventory(&self.at_place(&f.name))?.into_iter().map(|e| e.path)).collect();
            for e in entries.iter().filter(|e| e.kind == EntryKind::File) {
                let Some(found) = carry::original(&dir, &e.path, &names, whose)? else { continue };
                all.push(Original { folder: f.name.clone(), path: e.path.clone(), found });
            }
        }
        // Auto first, then what is left over: also its raw form of old versions, when both lie there.
        all.sort_by_key(|o| (o.found.role != Role::Auto, !o.found.packed));
        Ok(all)
    }

    /// The new folder for the moments of a game that the backup has none of. The journal knows it from the next phase on;
    /// one that an earlier process made and didn't get to write down is empty and goes first.
    fn make_room(&mut self, name: &str) -> Result<(), Stop> {
        let here = self.at_place(name);
        let Some(n) = self.j.folders.iter().position(|f| f.name == name && f.new.is_none()) else { return Ok(()) };
        if !remove_empty_tree(&here)? {
            return Err(Stop::Unclear(name.to_string()));
        }
        make_dirs(self.data, &here)?;
        let At::Dir(ino) = at(&here)? else { return Err(Stop::Unclear(name.to_string())) };
        self.j.folders[n].new = Some(ino);
        Ok(())
    }

    /// The phone's saves folders that may have a NAND in them. A game of another console has none, so nothing about its folders
    /// holds it up.
    fn psp_saves(&self) -> impl Iterator<Item = &Folder> {
        self.j.folders.iter().filter(|f| {
            let key = f.name.strip_prefix("saves/").filter(|_| f.old.is_some());
            key.is_some_and(|key| self.j.games.get(key).is_none_or(|whose| whose.system.starts_with("psp")))
        })
    }

    /// Those of them that still have it in `import.old`.
    fn left_nands(&self) -> io::Result<Vec<(String, PathBuf)>> {
        let mut all = Vec::new();
        for f in self.psp_saves() {
            all.extend(nands(&self.aside(&f.name))?.into_iter().map(|below| (f.name.clone(), below)));
        }
        Ok(all)
    }

    /// Each of them moves to the same place in the new folder, as a whole: a step that is done or isn't, whenever the process
    /// ends. The swap is never undone from here on. One that a list of an older version unpacked there makes way.
    fn carry_nands(&self) -> io::Result<()> {
        for (name, below) in self.left_nands()? {
            let (from, to) = (self.aside(&name).join(&below), self.at_place(&name).join(&below));
            if at(&to)? != At::Free {
                move_dir(self.data, &to, &self.part(&name).join(&below))?;
            }
            move_dir(self.data, &from, &to)?;
        }
        // One that an earlier try moved counts only once this one had both sides confirmed.
        for f in self.psp_saves() {
            for below in nands(&self.at_place(&f.name))? {
                proven(sync_dir_proven(parent(&self.at_place(&f.name).join(&below))))?;
                self.sync_from(&self.aside(&f.name).join(&below))?;
            }
        }
        Ok(())
    }

    /// Writes down where each of them goes. What the list has stays on it: its original may have moved by now.
    fn list(&mut self) -> Result<(), Stop> {
        // The backup may have none of the game's saves but its moments only.
        for (name, _) in self.left_nands()? {
            self.make_room(&name)?;
        }
        for o in self.protected()? {
            self.make_room(&o.folder)?;
            let Some(from) = o.name() else { return Err(Stop::Failed(io::Error::other("a moment's name isn't text"))) };
            let sha256 = hex(o.found.content.sha256());
            if let Some(n) = self.j.keep.iter().position(|k| k.from == from && k.len == o.found.content.len() && k.sha256 == sha256) {
                // Of what was seen of it then and what is seen now the stricter one counts.
                self.j.keep[n].protected |= o.found.protected;
                if !self.j.keep[n].admitted(self.data) {
                    self.j.keep[n].to = self.free_kept(&self.base(&o), o.found.packed)?;
                }
                continue;
            }
            self.j.keep.retain(|k| k.from != from);
            let to = self.target(&o)?;
            let base = self.below(&self.base(&o)).ok_or_else(|| io::Error::other("a game's name isn't text"))?;
            let picture = self.picture(&o)?;
            self.j.keep.push(Keep { from, to, base, protected: o.found.protected, len: o.found.content.len(), sha256, confirmed: false, picture });
        }
        Ok(())
    }

    /// The start of its game's names in the new folder.
    fn base(&self, o: &Original) -> PathBuf {
        self.at_place(&o.folder).join(&o.found.base)
    }

    /// Its picture. Auto and what a start took of it have one together: it goes with the first of them on the list.
    fn picture(&self, o: &Original) -> io::Result<Option<Picture>> {
        let Some(from) = o.found.picture.as_ref().and_then(|p| Some(format!("{}/{}", o.folder, p.to_str()?))) else { return Ok(None) };
        let path = self.data.join(IMPORT_OLD).join(&from);
        if self.j.keep.iter().any(|k| k.picture.as_ref().is_some_and(|p| p.from == from)) {
            return Ok(None);
        }
        match look(&path) {
            Look::File(_) => {}
            Look::Free | Look::Other => return Ok(None),
            Look::Unknown(e) => return Err(e),
        }
        let content = own(&path)?.content()?;
        Ok(Some(Picture { from, len: content.len(), sha256: hex(content.sha256()) }))
    }

    /// A copy that counts and lies in the new folder already, else a free kept name.
    fn target(&self, o: &Original) -> io::Result<String> {
        let (base, packed, protected) = (self.base(o), o.found.packed, o.found.protected);
        for path in carry::covering(&base, packed, protected)? {
            let Look::File(there) = look(&path) else { continue };
            if there.len() == o.found.content.len() && own(&path)?.content()? == o.found.content {
                if let Some(name) = self.below(&path) {
                    return Ok(name);
                }
            }
        }
        // The same bytes under two names here need only one there, if it is one that this one may count on as well.
        let sha256 = hex(o.found.content.sha256());
        let same = self.j.keep.iter().find(|k| k.len == o.found.content.len() && k.sha256 == sha256 && carry::admits(&self.data.join(&k.to), &base, packed, protected));
        match same {
            Some(k) => Ok(k.to.clone()),
            None => self.free_kept(&base, packed),
        }
    }

    fn below(&self, path: &Path) -> Option<String> {
        path.strip_prefix(self.data).ok()?.to_str().map(str::to_string)
    }

    /// A kept name that nothing has, and whose picture's name is free as well: one that lies there shows another moment.
    fn free_kept(&self, base: &Path, packed: bool) -> io::Result<String> {
        for path in carry::kept_names(base, packed) {
            let Some(name) = self.below(&path) else { break };
            match (look(&path), look(&carry::picture_for(&path))) {
                (Look::Unknown(e), _) | (_, Look::Unknown(e)) => return Err(e),
                (Look::Free, Look::Free) if !self.j.keep.iter().any(|k| k.to == name) => return Ok(name),
                _ => {}
            }
        }
        Err(io::Error::other("no free name for a kept moment"))
    }

    /// Brings each one on the list to its new name, and has every one confirmed by this process.
    fn carry(&mut self) -> Result<(), Stop> {
        self.carry_nands()?;
        for n in 0..self.j.keep.len() {
            loop {
                let k = self.j.keep[n].clone();
                if !k.admitted(self.data) {
                    self.another_name(n)?;
                    continue;
                }
                let (from, to) = (self.data.join(IMPORT_OLD).join(&k.from), self.data.join(&k.to));
                match (fits(&from, k.len, &k.sha256)?, fits(&to, k.len, &k.sha256)?) {
                    // A core's own folder may be one that the backup doesn't bring.
                    (Fits::Yes(mut own), Fits::Free) => match make_dirs(self.data, parent(&to)).map_err(Moved::Not).and_then(|()| move_own(&mut own, &to)) {
                        Ok(()) => {
                            settle(&own, &k.sha256)?;
                            break;
                        }
                        Err(Moved::Not(e)) if e.kind() == io::ErrorKind::AlreadyExists => self.another_name(n)?,
                        Err(Moved::Not(e) | Moved::Unconfirmed(e)) => return Err(e.into()),
                        Err(Moved::Swapped(_)) => return Err(io::Error::other("another file took the moment's name").into()),
                    },
                    (from_is, Fits::Yes(there)) => {
                        // Two names of one file are no copy.
                        if let Fits::Yes(source) = &from_is {
                            if source.ident()?.same_file(&there.ident()?) {
                                self.another_name(n)?;
                                continue;
                            }
                        }
                        // It may have got there right before a process ended: the folder it came from counts as well.
                        settle(&there, &k.sha256)?;
                        self.sync_from(&from)?;
                        break;
                    }
                    (Fits::Yes(_), _) => self.another_name(n)?,
                    _ => return Err(io::Error::new(io::ErrorKind::NotFound, format!("{} is missing", k.from)).into()),
                }
            }
            self.carry_picture(&self.j.keep[n])?;
            self.j.keep[n].confirmed = true;
        }
        // All of it once more, as one picture, and against what still lies there.
        for k in &self.j.keep {
            match fits(&self.data.join(&k.to), k.len, &k.sha256)? {
                Fits::Yes(own) if k.admitted(self.data) => settle(&own, &k.sha256)?,
                _ => return Err(io::Error::other(format!("{} changed", k.to)).into()),
            }
        }
        for o in self.protected()? {
            let sha256 = hex(o.found.content.sha256());
            if !self.j.keep.iter().any(|k| Some(&k.from) == o.name().as_ref() && k.sha256 == sha256) {
                return Err(Stop::Uncovered);
            }
        }
        Ok(())
    }

    /// The picture of a moment that is at its new name. It takes no other picture's place: one that lies there already stays,
    /// and this one is kept with what isn't carried over. Asked again for each moment after an end of the process, whichever
    /// of the two had moved by then.
    fn carry_picture(&self, k: &Keep) -> io::Result<()> {
        let Some(p) = &k.picture else { return Ok(()) };
        let (from, to) = (self.data.join(IMPORT_OLD).join(&p.from), carry::picture_for(&self.data.join(&k.to)));
        match (fits(&from, p.len, &p.sha256)?, fits(&to, p.len, &p.sha256)?) {
            (_, Fits::Yes(there)) => {
                settle(&there, &p.sha256)?;
                self.sync_from(&from)
            }
            (Fits::Yes(mut own), Fits::Free) => match move_own(&mut own, &to) {
                Ok(()) => settle(&own, &p.sha256),
                Err(Moved::Not(e)) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
                Err(Moved::Not(e) | Moved::Unconfirmed(e)) => Err(e),
                Err(Moved::Swapped(_)) => Err(io::Error::other("another file took the picture's name")),
            },
            // Taken by another one, or there is none any more. No moment waits for its picture.
            _ => Ok(()),
        }
    }

    fn another_name(&mut self, n: usize) -> io::Result<()> {
        let k = self.j.keep[n].clone();
        let base = k.base_in(self.data).ok_or_else(|| io::Error::other("no name for a kept moment"))?;
        self.j.keep[n].to = self.free_kept(&base, k.packed())?;
        self.write()
    }

    /// The folder a moment came from, or the nearest one above it that is still there.
    fn sync_from(&self, from: &Path) -> io::Result<()> {
        for dir in from.ancestors().skip(1).take_while(|d| d.starts_with(self.data)) {
            if at(dir)? != At::Free {
                return proven(sync_dir_proven(dir));
            }
        }
        Ok(())
    }

    // ---- What is left ----

    /// The names in the game's states folders, the old one and the new one.
    fn names(&self, key: &str) -> io::Result<Vec<PathBuf>> {
        let name = format!("states/{key}");
        let mut all = inventory(&self.aside(&name))?;
        all.extend(inventory(&self.at_place(&name))?);
        Ok(all.into_iter().map(|e| e.path).collect())
    }

    /// Removes from `import.old` what is known to be replaceable, and nothing else.
    fn clean(&self) -> io::Result<()> {
        let old = self.data.join(IMPORT_OLD);
        for e in inventory(&old)?.into_iter().filter(|e| e.kind == EntryKind::File) {
            let (path, Some(name)) = (old.join(&e.path), e.path.to_str()) else { continue };
            let same = |len: u64, sha256: &str| -> io::Result<bool> {
                Ok(e.len == len && hex(own(&path)?.content()?.sha256()) == sha256)
            };
            let goes = if let Some(k) = self.j.keep.iter().find(|k| k.from == name) {
                same(k.len, &k.sha256)?
            } else if let Some(o) = self.j.own_saves.iter().find(|o| o.from == name) {
                same(o.len, &o.sha256)?
            } else if let Some((k, p)) = self.j.keep.iter().find_map(|k| k.picture.as_ref().filter(|p| p.from == name).map(|p| (k, p))) {
                same(p.len, &p.sha256)? && matches!(fits(&carry::picture_for(&self.data.join(&k.to)), p.len, &p.sha256)?, Fits::Yes(_))
            } else {
                match name.splitn(3, '/').collect::<Vec<_>>()[..] {
                    ["states", key, rest] => match self.j.games.get(key) {
                        Some(whose) => carry::is_replaceable(&old.join("states").join(key), Path::new(rest), || self.names(key), whose)?,
                        None => false,
                    },
                    _ => false,
                }
            };
            if goes {
                match act("remove_file", &path, || std::fs::remove_file(&path)) {
                    Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                    _ => {}
                }
            }
        }
        remove_empty_tree(&old).map(|_| ())
    }

    /// What still lies at `name` (`import.old`, `import.part`) goes to this import's folder in `import.kept`, whole.
    fn put_away(&mut self, name: &str, what: &str) -> io::Result<()> {
        let from = self.data.join(name);
        if at(&from)? != At::Free {
            self.free_id(what)?;
            move_dir(self.data, &from, &self.kept(what))?;
        }
        proven(sync_dir_proven(self.data))?;
        let kept = self.data.join(IMPORT_KEPT);
        if at(&kept)? != At::Free {
            proven(sync_dir_proven(&kept))?;
        }
        Ok(())
    }

    fn tidy(&mut self, whole: bool) -> io::Result<()> {
        if !whole {
            self.clean()?;
        }
        self.put_away(IMPORT_OLD, "old")?;
        if !whole {
            remove_empty_tree(&self.data.join(IMPORT_PART))?;
        }
        self.put_away(IMPORT_PART, "part")
    }

    // ---- The way out ----

    /// The old folders are kept as a whole. Only over a finished swap, and only with every moment on the list confirmed
    /// here or there. A PSP's NAND never stays behind with them: its game would start without it. `Ok`: the games with a
    /// moment that is nowhere.
    fn put_aside(&mut self) -> Result<Vec<String>, Stop> {
        self.all_new_there()?;
        let nands = self.left_nands()?;
        if !nands.is_empty() {
            for (name, _) in nands {
                self.make_room(&name)?;
            }
            // The journal knows the new folders before anything lies in them.
            self.write()?;
        }
        self.carry_nands()?;
        if self.j.phase != Phase::Aside {
            if at(&self.data.join(IMPORT_OLD))? != At::Free {
                self.free_id("old")?;
            }
            self.enter(Phase::Aside, 0)?;
        }
        let old = self.data.join(IMPORT_OLD);
        if at(&old)? != At::Free {
            move_dir(self.data, &old, &self.kept("old"))?;
        }
        proven(sync_dir_proven(self.data))?;
        proven(sync_dir_proven(&self.data.join(IMPORT_KEPT)))?;
        let missing = self.missing()?;
        self.all_new_there()?;
        Ok(missing)
    }

    fn all_new_there(&self) -> Result<(), Stop> {
        for f in &self.j.folders {
            let here = self.at_place(&f.name);
            // An empty one of `make_room`'s that the journal doesn't know.
            let empty = f.new.is_none() && at(&here)? != At::Free && remove_empty_tree(&here)?;
            if !empty && at(&here)? != At::from(f.new) {
                return Err(Stop::Unclear(f.name.clone()));
            }
        }
        Ok(())
    }

    /// The games with a moment on the list that lies neither at its new name nor among what was kept.
    fn missing(&self) -> io::Result<Vec<String>> {
        let mut missing = Vec::new();
        for k in &self.j.keep {
            let mut there = false;
            for path in [self.data.join(&k.to), self.kept("old").join(&k.from)] {
                there |= match fits(&path, k.len, &k.sha256) {
                    Ok(Fits::Yes(own)) => {
                        settle(&own, &k.sha256)?;
                        true
                    }
                    Ok(_) => false,
                    // It can't be read. It lies there as it lay before, and that is all that can be said of it.
                    Err(_) => {
                        let whole = matches!(look(&path), Look::File(i) if i.len() == k.len);
                        if whole {
                            proven(sync_dir_proven(parent(&path)))?;
                        }
                        whole
                    }
                };
            }
            let key = k.to.split('/').nth(1).unwrap_or_default().to_string();
            if !there && !missing.contains(&key) {
                missing.push(key);
            }
        }
        Ok(missing)
    }

    // ---- All of it ----

    /// Goes on from the journal's phase until `done` is confirmed. `Err` leaves the games locked.
    fn go(&mut self) -> Result<(), String> {
        let said = |what: &str, e: &dyn std::fmt::Debug| {
            eprintln!("saves import: {what}: {e:?}");
            format!("{what}: {e:?}")
        };
        if self.j.folders.is_empty() && self.j.phase == Phase::Swap && !self.j.touched().is_empty() {
            self.j.folders = self.folders_now().map_err(|e| said("folders", &e))?;
            self.write().map_err(|e| said("journal", &e))?;
        }
        let mut undo_tries = 0;
        loop {
            let journal = |e: io::Error| said("journal", &e);
            match self.j.phase {
                Phase::Swap if self.j.tries >= TRIES => self.enter(Phase::Undo, 0).map_err(journal)?,
                Phase::Swap => {
                    self.enter(Phase::Swap, self.j.tries + 1).map_err(journal)?;
                    match self.swap(false) {
                        Ok(()) => self.enter(Phase::List, 0).map_err(journal)?,
                        Err(Stop::Unclear(name)) => return Err(said("unclear", &name)),
                        Err(e) => _ = said("swap", &e),
                    }
                }
                // No way out here: neither the old saves nor the new ones are whole at their place.
                Phase::Undo if undo_tries >= TRIES => return Err(said("undo", &"three tries")),
                Phase::Undo => {
                    undo_tries += 1;
                    self.enter(Phase::Undo, self.j.tries.saturating_add(1)).map_err(journal)?;
                    match self.swap(true) {
                        Ok(()) => {
                            self.j.undone = true;
                            self.enter(Phase::Done, 0).map_err(journal)?;
                        }
                        Err(Stop::Unclear(name)) => return Err(said("unclear", &name)),
                        Err(e) => _ = said("undo", &e),
                    }
                }
                Phase::List | Phase::Carry if self.j.tries >= TRIES => {
                    let missing = self.put_aside().map_err(|e| said("aside", &e))?;
                    self.j.blocked = missing;
                    self.enter(Phase::Done, 0).map_err(journal)?;
                }
                Phase::List => {
                    self.enter(Phase::List, self.j.tries + 1).map_err(journal)?;
                    match self.list() {
                        Ok(()) => self.enter(Phase::Carry, self.j.tries - 1).map_err(journal)?,
                        Err(Stop::Unclear(name)) => return Err(said("unclear", &name)),
                        Err(e) => _ = said("list", &e),
                    }
                }
                Phase::Carry => {
                    self.enter(Phase::Carry, self.j.tries + 1).map_err(journal)?;
                    match self.carry() {
                        Ok(()) => self.enter(Phase::Carried, 0).map_err(journal)?,
                        Err(Stop::Uncovered) => self.enter(Phase::List, self.j.tries).map_err(journal)?,
                        Err(e) => _ = said("carry", &e),
                    }
                }
                // Every protected moment is in the new folder. From here on nothing keeps the games locked for long.
                Phase::Carried if self.j.tries >= TRIES => {
                    if let Err(e) = self.tidy(true) {
                        said("left", &e);
                    }
                    self.enter(Phase::Done, 0).map_err(journal)?;
                }
                Phase::Carried => {
                    self.enter(Phase::Carried, self.j.tries + 1).map_err(journal)?;
                    match self.tidy(false) {
                        Ok(()) => self.enter(Phase::Done, 0).map_err(journal)?,
                        Err(e) => _ = said("tidy", &e),
                    }
                }
                Phase::Aside => {
                    let missing = self.put_aside().map_err(|e| said("aside", &e))?;
                    self.j.blocked = missing;
                    self.enter(Phase::Done, 0).map_err(journal)?;
                }
                Phase::Done => return Ok(()),
            }
        }
    }

    /// An older version's journal names its folders without their inodes: they are read off the three places.
    fn folders_now(&self) -> io::Result<Vec<Folder>> {
        let mut all = Vec::new();
        for name in self.j.touched() {
            // That version decided for what a game had saved meanwhile, and kept the phone's own in this place.
            if at(&self.data.join(IMPORT_KEPT).join(self.j.id.to_string()).join(name))? != At::Free {
                continue;
            }
            let ino = |a: At| match a {
                At::Free => Ok(None),
                At::Dir(i) => Ok(Some(i)),
                At::Else => Err(io::Error::other(format!("{name} isn't a folder"))),
            };
            let (here, aside, part) = (ino(at(&self.at_place(name))?)?, ino(at(&self.aside(name))?)?, ino(at(&self.part(name))?)?);
            let comes = self.j.place.contains(name);
            let (old, new) = match (aside, part) {
                (Some(a), Some(p)) => (Some(a), Some(p)),
                (Some(a), None) => (Some(a), here.filter(|_| comes)),
                (None, Some(p)) => (here, Some(p)),
                (None, None) if comes => (None, here),
                (None, None) => (here, None),
            };
            if old.is_some() || new.is_some() {
                all.push(Folder { name: name.clone(), old, new });
            }
        }
        Ok(all)
    }

    /// After `done`: the games are free, and what is left of the import goes. The journal last, so that no earlier one can
    /// come back once a player used or deleted a moment that was carried over.
    fn finish(mut self) -> Imported {
        let undone = self.j.undone;
        let what = (|| {
            for name in [IMPORT_OLD, IMPORT_PART] {
                remove_empty_tree(&self.data.join(name))?;
            }
            self.put_away(IMPORT_PART, "part")?;
            if !self.j.blocked.is_empty() {
                return Ok(());
            }
            let path = self.data.join(IMPORT_JOURNAL);
            act("remove_journal", &path, || std::fs::remove_file(&path))?;
            proven(sync_dir_proven(self.data))
        })();
        if let Err::<(), io::Error>(e) = what {
            eprintln!("saves import: not tidied, tried again later: {e}");
        }
        if undone {
            return Imported::Undone;
        }
        let kept = self.kept("old");
        let holds = inventory(&kept).is_ok_and(|all| all.iter().any(|e| e.kind == EntryKind::File && e.len > 0));
        Imported::Done(holds.then_some(kept))
    }
}

fn phase_point(phase: Phase) -> &'static str {
    match phase {
        Phase::Swap => "is_swap",
        Phase::Undo => "is_undo",
        Phase::List => "is_list",
        Phase::Carry => "is_carry",
        Phase::Carried => "is_carried",
        Phase::Done => "is_done",
        Phase::Aside => "is_aside",
    }
}

struct Original {
    folder: String,
    path: PathBuf,
    found: carry::Original,
}

impl Original {
    /// Its path below `import.old`.
    fn name(&self) -> Option<String> {
        Some(format!("{}/{}", self.folder, self.path.to_str()?))
    }
}

enum Fits {
    Free,
    Yes(Own),
    No,
}

/// Whether the file at `path` holds what the list says. An error is no answer.
fn fits(path: &Path, len: u64, sha256: &str) -> io::Result<Fits> {
    let there: Ident = match look(path) {
        Look::Free => return Ok(Fits::Free),
        Look::Other => return Ok(Fits::No),
        Look::Unknown(e) => return Err(e),
        Look::File(i) => i,
    };
    let own = own(path)?;
    if there.len() != len || hex(own.content()?.sha256()) != sha256 {
        return Ok(Fits::No);
    }
    Ok(Fits::Yes(own))
}

/// File and folder on the disk, and read back whole after that.
fn settle(own: &Own, sha256: &str) -> io::Result<()> {
    let want = own.content()?;
    if hex(want.sha256()) != sha256 {
        return Err(io::Error::other("a kept moment changed"));
    }
    match confirm(own, &want) {
        Confirmed::Settled(_) => Ok(()),
        Confirmed::Unproven(e) => Err(e),
        Confirmed::Changed => Err(io::Error::other("a kept moment changed")),
    }
}

// ---- From outside ---------------------------------------------------------------------------------------------------

/// Puts an unpacked import in place (`SaveBackup.apply` answered "unpacked").
pub fn commit_import(data: &Path, plan: ImportPlan) -> Imported {
    match begin(data, plan) {
        Ok(done) => done,
        Err(e) => Imported::Refused(e.to_string()),
    }
}

fn begin(data: &Path, plan: ImportPlan) -> io::Result<Imported> {
    let lock = ImportLock::wait(data)?;
    if !matches!(journal_state(data), JournalState::None) {
        return Err(io::Error::other("an earlier import is not finished"));
    }
    let mut run = Run { data, j: Journal { remove: plan.remove.clone(), place: plan.place.clone(), ..Default::default() } };
    if let Some(name) = run.j.touched().into_iter().find(|n| !is_game_folder(n)) {
        return Err(io::Error::other(format!("not a game's save folder: {name}")));
    }
    // A name no earlier import has (also when the clock went back).
    run.j.id = free_id(data, std::time::SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64))?;
    let keys: BTreeSet<String> = run.j.keys().into_iter().map(str::to_string).collect();
    let Some(locks) = lock_all(&lock, &keys.iter().map(String::as_str).collect())? else {
        return Err(io::Error::from_raw_os_error(libc::EBUSY));
    };
    // Every folder of what was unpacked: its files are on the disk, their entries may not be.
    let part = data.join(IMPORT_PART);
    let unpacked = inventory(&part)?;
    only_what_was_picked(&unpacked, &plan)?;
    for e in unpacked.iter().filter(|e| e.kind == EntryKind::Folder) {
        proven(sync_dir_proven(&part.join(&e.path)))?;
    }
    proven(sync_dir_proven(&part))?;
    proven(sync_dir_proven(data))?;
    let ino = |path: &Path| match at(path)? {
        At::Free => Ok(None),
        At::Dir(i) => Ok(Some(i)),
        At::Else => Err(io::Error::other(format!("{} isn't a folder", path.display()))),
    };
    for name in run.j.touched().into_iter().cloned().collect::<Vec<_>>() {
        let new = ino(&run.part(&name))?;
        if run.j.place.contains(&name) && new.is_none() {
            return Err(io::Error::other(format!("{name} was not unpacked")));
        }
        let old = ino(&run.at_place(&name))?;
        if old.is_some() || new.is_some() {
            run.j.folders.push(Folder { name, old, new });
        }
    }
    // What the player decided on is still what is there, with every lock held: nothing can change it from here on.
    for l in &locks {
        let now = entries_of(data, l);
        point("compared", &data.join(l.key()));
        match (now, plan.seen.games.get(l.key())) {
            (Err(e), _) => return Err(e),
            (Ok(now), Some(seen)) if now == *seen => {}
            _ => return Ok(Imported::Changed),
        }
    }
    run.j.own_saves = own_saves(data, &plan);
    let whose = |system: &str, file: &str| carry::Whose { system: system.into(), stem: crate::softpatch::save_stem(Path::new(file), &[]) };
    run.j.games = plan.games.iter().filter(|(_, (_, file))| !file.is_empty()).map(|(key, (system, file))| (key.clone(), whose(system, file))).collect();
    // Left without a journal by an older version, or by an import that couldn't put it away. Nobody knows what is in it.
    if !remove_empty_tree(&data.join(IMPORT_OLD))? {
        move_dir(data, &data.join(IMPORT_OLD), &run.kept("old"))?;
        run.j.id = free_id(data, run.j.id)?;
    }
    if let Err(e) = run.write() {
        // Nothing moves without a journal that is on the disk. One that is there all the same is gone on with later.
        return if matches!(look(&data.join(IMPORT_JOURNAL)), Look::Free) { Err(e) } else { Ok(Imported::Waiting(e.to_string())) };
    }
    Ok(end(run, locks))
}

/// What was unpacked is what the player picked: every file of the plan, and nothing that an earlier try left behind.
fn only_what_was_picked(unpacked: &[Entry], plan: &ImportPlan) -> io::Result<()> {
    let want: BTreeSet<&Path> = plan.take.iter().map(|t| Path::new(&t.to)).collect();
    let folders: BTreeSet<&Path> = want.iter().flat_map(|p| p.ancestors().skip(1)).collect();
    let mut there = 0;
    for e in unpacked {
        let fits = match e.kind {
            EntryKind::File => want.contains(e.path.as_path()),
            EntryKind::Folder => folders.contains(e.path.as_path()),
            EntryKind::Other => false,
        };
        if !fits {
            return Err(io::Error::other(format!("{} isn't part of the backup", e.path.display())));
        }
        there += usize::from(e.kind == EntryKind::File);
    }
    if there == want.len() { Ok(()) } else { Err(io::Error::other("not every file of the backup was unpacked")) }
}

fn end(mut run: Run, locks: Vec<GameLock>) -> Imported {
    match run.go() {
        Err(why) => Imported::Waiting(why),
        Ok(()) => {
            drop(locks);
            point("unlocked", run.data);
            run.finish()
        }
    }
}

/// The battery saves and clocks here that the player wrote itself, by its own notes, and that the backup brings as well.
fn own_saves(data: &Path, plan: &ImportPlan) -> Vec<OwnSave> {
    let mut all = Vec::new();
    for (key, entries) in &plan.seen.games {
        // A PSP game's core offers no battery save at all: a file under such a name is somebody else's.
        let Some((_, file)) = plan.games.get(key).filter(|(system, file)| !system.is_empty() && system != "psp" && !file.is_empty()) else { continue };
        let rom = Path::new(file);
        let notes = read_notes(&data.join(NOTES).join(key));
        for e in entries {
            let Some((name, content)) = e.path.file_name().and_then(|n| n.to_str()).zip(e.content.as_ref()) else { continue };
            let from = format!("saves/{key}/{name}");
            let Some(((stem, _), kind)) = name.rsplit_once('.').zip(memory_of(name)) else { continue };
            let plain = crate::softpatch::save_stem(rom, &[]);
            let ours = e.path == Path::new(&from)
                && (stem == plain || crate::softpatch::is_patch_save_stem(stem, &plain))
                && notes.get(name) == Some(&Note { kind: kind.into(), len: content.len(), sha256: hex(content.sha256()) })
                && plan.take.iter().any(|t| t.to == from);
            if ours {
                all.push(OwnSave { from, len: content.len(), sha256: hex(content.sha256()) });
            }
        }
    }
    all
}

/// At each start before any game, and when a game had to wait: goes on with an import that a process left unfinished.
/// None: there was nothing to do.
pub fn recover_import(data: &Path) -> Option<Imported> {
    if [IMPORT_JOURNAL, IMPORT_OLD, IMPORT_PART].iter().all(|n| matches!(look(&data.join(n)), Look::Free)) {
        return None; // the usual start: no lock file made
    }
    let done = (|| {
        let lock = ImportLock::wait(data)?;
        let j = match journal_state(data) {
            JournalState::None => {
                // It stopped while it unpacked: only a copy of what is in the picked file.
                match std::fs::remove_dir_all(data.join(IMPORT_PART)) {
                    Err(e) if e.kind() != io::ErrorKind::NotFound => eprintln!("saves import: {IMPORT_PART} not removed: {e}"),
                    _ => {}
                }
                return Ok(None);
            }
            JournalState::Unreadable => return Err(io::Error::other("the journal can't be read")),
            JournalState::Unproven(_, e) => return Err(e),
            JournalState::Open(j) | JournalState::Done(j) => j,
        };
        let mut run = Run { data, j };
        if run.j.phase == Phase::Done {
            if !run.j.blocked.is_empty() {
                // What was missing may be there again.
                let missing = run.missing()?;
                if missing != run.j.blocked {
                    run.j.blocked.retain(|k| missing.contains(k));
                    run.write()?;
                }
            }
            return Ok(Some(run.finish()));
        }
        let keys: BTreeSet<String> = run.j.keys().into_iter().map(str::to_string).collect();
        let Some(locks) = lock_all(&lock, &keys.iter().map(String::as_str).collect())? else {
            return Err(io::Error::from_raw_os_error(libc::EBUSY));
        };
        Ok(Some(end(run, locks)))
    })();
    done.unwrap_or_else(|e: io::Error| {
        eprintln!("saves import: not finished: {e}");
        Some(Imported::Waiting(e.to_string()))
    })
}

/// Whether a journal lies there: an import isn't finished, or not cleared away.
pub fn unfinished(data: &Path) -> bool {
    !matches!(look(&data.join(IMPORT_JOURNAL)), Look::Free)
}

/// Why no new import can begin, for the player. None: one can.
pub fn unfinished_words(data: &Path) -> Option<&'static str> {
    match journal_state(data) {
        JournalState::None => None,
        JournalState::Done(j) if !j.blocked.is_empty() => Some(MISSING),
        _ => Some(PENDING),
    }
}

/// The player plays `key` without the moment that was found nowhere. Only this lifts that lock.
pub fn play_without(data: &Path, key: &str) -> io::Result<()> {
    let _lock = ImportLock::wait(data)?;
    let JournalState::Done(j) = journal_state(data) else { return Err(io::Error::other("the import isn't finished")) };
    let mut run = Run { data, j };
    run.j.blocked.retain(|k| k != key);
    run.write()?;
    if run.j.blocked.is_empty() {
        // The list goes to the folders it speaks of: it says what was looked for.
        let (from, to) = (data.join(IMPORT_JOURNAL), run.kept("old").join(IMPORT_JOURNAL));
        if run.kept("old").is_dir() {
            let mut own = own(&from)?;
            if move_own(&mut own, &to).is_ok() {
                return Ok(());
            }
        }
        run.finish();
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests;
