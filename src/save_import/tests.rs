//! Imports with the process ending, the phone's storage refusing, the power going, or another program stepping in, at every
//! single step (`owned::steps`). What a player would notice in each of them: a moment or a battery save that is gone, a game
//! that starts with half of its saves, or one that never starts again.

use super::*;
use crate::fsutil::owned::steps::{record, Entry as Step};
use crate::fsutil::owned::{private_path, Kind};
use crate::save_copy::try_lock_game;
use crate::save_transfer::tests::{known, moment, names, unpack};
use crate::save_transfer::{read_backup, Known};
use crate::testutil::TestDir;
use std::cell::RefCell;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::rc::Rc;

mod whose;

pub(crate) const GBA: &str = "00000000000000aa";
pub(crate) const GB: &str = "00000000000000bb";
pub(crate) const PSP: &str = "00000000000000cc";

/// Everything below a folder that isn't one itself, by its path.
pub(crate) type Files = BTreeMap<String, Vec<u8>>;

pub(crate) fn games() -> Vec<Known> {
    vec![known(GBA, "gba", "Zelda.gba"), known(GB, "gb", "Tetris.gb"), known(PSP, "psp", "Game.iso")]
}

pub(crate) struct Phone {
    pub dir: TestDir,
}

impl Phone {
    pub(crate) fn new() -> Phone {
        Phone { dir: TestDir::in_memory("import") }
    }

    pub(crate) fn put(&self, name: &str, bytes: &[u8]) {
        let path = self.dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    /// The player writes a battery save: the file and the note of it.
    fn plays(&self, name: &str, bytes: &[u8]) {
        self.put(name, bytes);
        let key = name.split('/').nth(1).unwrap();
        note_battery(&self.dir.join(NOTES).join(key), &self.dir.join(name), bytes);
    }

    pub(crate) fn read(&self, name: &str) -> Option<Vec<u8>> {
        fs::read(self.dir.join(name)).ok()
    }

    fn below(&self, dir: &str) -> Files {
        files(&self.dir.join(dir))
    }

    /// The games' own folders.
    pub(crate) fn here(&self) -> Files {
        FOLDERS.iter().flat_map(|f| self.below(f).into_iter().map(move |(n, b)| (format!("{f}/{n}"), b))).collect()
    }

    fn game(&self, key: &str) -> Files {
        self.here().into_iter().filter(|(n, _)| n.split('/').nth(1) == Some(key)).collect()
    }

    /// Everything an import may have put anywhere, so that nothing counts as gone too early.
    fn all(&self) -> Files {
        [IMPORT_OLD, IMPORT_PART, IMPORT_KEPT].iter().flat_map(|f| self.below(f).into_iter().map(move |(n, b)| (format!("{f}/{n}"), b))).chain(self.here()).collect()
    }

    /// `import.kept/<id>.<what>/…`, without the id.
    pub(crate) fn kept(&self, what: &str) -> Files {
        self.below(IMPORT_KEPT)
            .into_iter()
            .filter_map(|(n, b)| {
                let (id, rest) = n.split_once('/')?;
                (id.split_once('.')?.1 == what).then(|| (rest.to_string(), b))
            })
            .collect()
    }

    fn journal(&self) -> Option<Journal> {
        serde_json::from_slice(&self.read(IMPORT_JOURNAL)?).ok()
    }

    fn put_journal(&self, j: &Journal) {
        self.put(IMPORT_JOURNAL, &serde_json::to_vec(j).unwrap());
    }

    /// Whether the game starts now. A refusal has to be the import's.
    fn starts(&self, key: &str) -> bool {
        match try_lock_game(&self.dir, key) {
            Ok(Some(_)) => true,
            Ok(None) => panic!("the lock of {key} was left behind"),
            Err(e) => {
                assert!(ImportPending::of(&e).is_some(), "{e}");
                false
            }
        }
    }

    pub(crate) fn choose(&self, zip: &Zip, replace: bool) -> ImportPlan {
        let plan = read_backup(&self.dir, Some(&zip.manifest), &names(&zip.files), &games()).unwrap().plan(replace);
        unpack(&plan, &zip.files, &self.dir);
        plan
    }

    pub(crate) fn import(&self, zip: &Zip) -> Imported {
        commit_import(&self.dir, self.choose(zip, true))
    }
}

fn files(dir: &Path) -> Files {
    let Ok(all) = inventory(dir) else { return Files::new() };
    all.into_iter()
        .filter(|e| e.kind != EntryKind::Folder)
        .map(|e| {
            let path = dir.join(&e.path);
            let bytes = if e.kind == EntryKind::File { fs::read(&path).unwrap() } else { format!("-> {:?}", fs::read_link(&path).ok()).into_bytes() };
            (e.path.to_str().unwrap().to_string(), bytes)
        })
        .collect()
}

pub(crate) struct Zip {
    manifest: String,
    files: Files,
}

pub(crate) fn zip(files: &[(&str, &[u8])]) -> Zip {
    let listed: BTreeMap<&str, u64> = files.iter().map(|(n, _)| (*n, 1_700_000_000_000)).collect();
    let manifest = serde_json::json!({ "format": 1, "app": "pocket-ui", "files": listed }).to_string();
    Zip { manifest, files: files.iter().map(|(n, b)| (n.to_string(), b.to_vec())).collect() }
}

/// The name of one of a game's files.
fn state(key: &str, rest: &str) -> String {
    let game = games().into_iter().find(|g| g.key == key).unwrap();
    format!("states/{key}/{}.pstate{rest}", game.file.split_once('.').unwrap().0)
}

fn save(key: &str, ending: &str) -> String {
    let game = games().into_iter().find(|g| g.key == key).unwrap();
    format!("saves/{key}/{}.{ending}", game.file.split_once('.').unwrap().0)
}

fn private(phone: &Phone, key: &str, kind: Kind) -> String {
    let path = private_path(&phone.dir.join(state(key, ".auto.z")), kind).unwrap();
    path.strip_prefix(&*phone.dir).unwrap().to_str().unwrap().to_string()
}

fn has(files: &Files, bytes: &[u8]) -> bool {
    files.values().any(|b| b == bytes)
}

/// Whether one of the game's kept names holds `bytes`.
fn kept_here(phone: &Phone, key: &str, bytes: &[u8]) -> bool {
    phone.game(key).iter().any(|(n, b)| b == bytes && n.contains(".auto") && n.contains(".kept"))
}

/// The game's folders are all of `old` or all of `new`; with the new ones there may be moments that were carried over.
fn assert_whole(phone: &Phone, key: &str, old: &Files, new: &Files, what: &str) {
    let of = |all: &Files| -> Files { all.iter().filter(|(n, _)| n.split('/').nth(1) == Some(key)).map(|(n, b)| (n.clone(), b.clone())).collect() };
    let (old, new, now) = (of(old), of(new), phone.game(key));
    if now == old {
        return;
    }
    let rest: Files = now.iter().filter(|(n, b)| new.get(*n) == Some(b) || !(n.contains(".kept") && has(&old, b))).map(|(n, b)| (n.clone(), b.clone())).collect();
    let names = |f: &Files| f.keys().cloned().collect::<Vec<_>>();
    assert!(rest == new, "{key} is free with neither the old nor the new saves whole: {:?}\nold {:?}\nnew {:?}\n{what}", names(&now), names(&old), names(&new));
}

// ---- What a power cut takes -----------------------------------------------------------------------------------------

#[derive(Clone)]
struct Node {
    ino: u64,
    dir: bool,
    bytes: Rc<Vec<u8>>,
    seen: (i64, i64, u64),
}

type Tree = BTreeMap<PathBuf, Node>;

/// A folder by its inode, and a name in it.
type Name = (u64, std::ffi::OsString);

enum Did {
    /// `over`: what the name held before.
    Moved { ino: u64, from: Name, to: Name, over: Option<Rc<Vec<u8>>> },
    Gone { was: Node, at: Name },
    New { ino: u64, dir: bool, at: Name },
}

struct Change {
    did: Did,
    /// The folders that were not synced since. Without any the change is there for good.
    waits: BTreeSet<u64>,
}

/// A phone's storage that keeps a change of a folder only once that folder is synced, across the ends of processes. It tells
/// what changed from the folders themselves, so no step can change something unseen.
struct Storage {
    root: PathBuf,
    seen: Tree,
    open: Vec<Change>,
    syncing: Option<PathBuf>,
    /// Only for a test that cuts the power: this looks at every file after every step.
    on: bool,
}

impl Storage {
    fn new(root: &Path) -> Storage {
        let mut s = Storage { root: root.to_path_buf(), seen: Tree::new(), open: Vec::new(), syncing: None, on: true };
        s.seen = s.tree();
        s
    }

    fn tree(&self) -> Tree {
        fn walk(s: &Storage, dir: &Path, tree: &mut Tree) {
            for e in fs::read_dir(dir).unwrap().flatten() {
                let (path, m) = (e.path(), fs::symlink_metadata(e.path()).unwrap());
                let seen = (m.mtime(), m.mtime_nsec(), m.len());
                let bytes = match s.seen.get(&path) {
                    Some(n) if n.ino == m.ino() && n.seen == seen => n.bytes.clone(),
                    _ if m.is_file() => Rc::new(fs::read(&path).unwrap()),
                    _ => Rc::default(),
                };
                tree.insert(path.clone(), Node { ino: m.ino(), dir: m.is_dir(), bytes, seen });
                if m.is_dir() {
                    walk(s, &path, tree);
                }
            }
        }
        let mut tree = Tree::new();
        let m = fs::symlink_metadata(&self.root).unwrap();
        tree.insert(self.root.clone(), Node { ino: m.ino(), dir: true, bytes: Rc::default(), seen: (0, 0, 0) });
        walk(self, &self.root, &mut tree);
        tree
    }

    /// Writes down what changed since the last call.
    fn look(&mut self) {
        let now = self.tree();
        let name = |tree: &Tree, path: &Path| -> Name { (tree[path.parent().unwrap()].ino, path.file_name().unwrap().to_os_string()) };
        let was: BTreeMap<u64, &PathBuf> = self.seen.iter().map(|(p, n)| (n.ino, p)).collect();
        let is: BTreeMap<u64, &PathBuf> = now.iter().map(|(p, n)| (n.ino, p)).collect();
        let mut changes = Vec::new();
        for (path, node) in &now {
            match was.get(&node.ino) {
                None => changes.push(Did::New { ino: node.ino, dir: node.dir, at: name(&now, path) }),
                Some(before) if *path != self.root && name(&self.seen, before) != name(&now, path) => {
                    let over = self.seen.get(path).filter(|n| !is.contains_key(&n.ino)).map(|n| n.bytes.clone());
                    changes.push(Did::Moved { ino: node.ino, from: name(&self.seen, before), to: name(&now, path), over });
                }
                _ => {}
            }
        }
        for (path, node) in self.seen.iter().rev() {
            let replaced = now.get(path).is_some_and(|n| was.contains_key(&n.ino));
            if !is.contains_key(&node.ino) && !replaced {
                changes.push(Did::Gone { was: node.clone(), at: name(&self.seen, path) });
            }
        }
        for did in changes {
            let waits = match &did {
                Did::Moved { from, to, .. } => BTreeSet::from([from.0, to.0]),
                Did::Gone { at, .. } | Did::New { at, .. } => BTreeSet::from([at.0]),
            };
            self.open.push(Change { did, waits });
        }
        // What a folder lost for good was lost from it: nothing waits for a folder that isn't there any more.
        self.seen = now;
    }

    fn settle(&mut self) {
        let synced = self.syncing.take().and_then(|p| self.seen.get(&p).map(|n| n.ino));
        // What changed up to here came after the sync, except what was seen before it.
        if let Some(ino) = synced {
            for c in &mut self.open {
                c.waits.remove(&ino);
            }
            self.open.retain(|c| !c.waits.is_empty());
        }
        self.look();
    }

    /// Before a step that isn't refused.
    fn before(&mut self, step: &str, path: &Path) {
        if !self.on {
            return;
        }
        self.settle();
        if step == "sync_dir" {
            self.syncing = Some(path.to_path_buf());
        }
    }

    fn at(&self, (dir, name): &Name) -> Option<PathBuf> {
        self.seen.iter().find(|(_, n)| n.ino == *dir).map(|(p, _)| p.join(name))
    }

    /// Takes one change back. False: what came after it is in the way.
    fn undo(&mut self, n: usize) -> bool {
        let c = &self.open[n];
        match &c.did {
            Did::Moved { ino, from, to, over } => {
                let there = self.seen.iter().find(|(_, n)| n.ino == *ino).map(|(p, _)| p.clone());
                let (Some(back), Some(there)) = (self.at(from), there) else { return false };
                if Some(&there) != self.at(to).as_ref() || self.seen.contains_key(&back) {
                    return false;
                }
                fs::rename(&there, back).unwrap();
                if let Some(bytes) = over {
                    fs::write(there, bytes.as_slice()).unwrap();
                }
            }
            Did::Gone { was, at } => {
                let Some(path) = self.at(at) else { return false };
                if self.seen.contains_key(&path) {
                    return false;
                }
                if was.dir {
                    fs::create_dir(&path).unwrap();
                    let (old, new) = (was.ino, fs::symlink_metadata(&path).unwrap().ino());
                    for c in &mut self.open {
                        let names = match &mut c.did {
                            Did::Moved { from, to, .. } => vec![from, to],
                            Did::Gone { at, .. } | Did::New { at, .. } => vec![at],
                        };
                        names.into_iter().filter(|n| n.0 == old).for_each(|n| n.0 = new);
                    }
                } else {
                    fs::write(path, was.bytes.as_slice()).unwrap();
                }
            }
            Did::New { ino, dir, at } => {
                let Some(path) = self.seen.iter().find(|(_, n)| n.ino == *ino).map(|(p, _)| p.clone()) else { return false };
                if Some(&path) != self.at(at).as_ref() {
                    return false;
                }
                if *dir { fs::remove_dir_all(path) } else { fs::remove_file(path) }.unwrap();
            }
        }
        self.seen = self.tree();
        true
    }

    /// The power goes. `only`: of what isn't on the storage for certain just this one change is lost, else all of it.
    fn cut(&mut self, only: Option<usize>) -> bool {
        self.settle();
        self.lose(only)
    }

    /// [`Storage::cut`] right after [`when`], which has just looked at the folder: nothing can have changed since.
    fn lose(&mut self, only: Option<usize>) -> bool {
        self.syncing = None;
        let done = match only {
            Some(n) => n < self.open.len() && self.undo(n),
            None => {
                for n in (0..self.open.len()).rev() {
                    self.undo(n);
                }
                true
            }
        };
        self.open.clear();
        done
    }
}

/// What lies on a card, as far as a recovery can tell two cards apart: every name with its kind and links, and every file's
/// bytes exactly. Only what differs from one run to the next by chance is written as what it stands for: the random part of
/// a private name, an import's number, which is the clock, and the inodes by which the journal knows its folders.
type Card = Vec<(String, &'static str, u64, Vec<u8>)>;

struct Lying {
    parts: Vec<String>,
    kind: &'static str,
    links: u64,
    ino: u64,
    bytes: Vec<u8>,
}

/// The random part of a private name (`.pui-<family>-<random>.<kind>`).
fn random_part(name: &str) -> Option<&str> {
    name.strip_prefix(".pui-")?.split(['-', '.']).find(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// A private name with its random part as a number, in the order they are met.
fn numbered(name: &str, met: &mut Vec<String>) -> String {
    let Some(random) = random_part(name) else { return name.to_string() };
    let n = met.iter().position(|m| m == random).unwrap_or_else(|| {
        met.push(random.to_string());
        met.len() - 1
    });
    name.replace(random, &format!("R{n}"))
}

fn each_string(value: &mut serde_json::Value, change: &mut impl FnMut(&str) -> String) {
    match value {
        serde_json::Value::String(s) => *s = change(s),
        serde_json::Value::Array(all) => all.iter_mut().for_each(|v| each_string(v, change)),
        serde_json::Value::Object(all) => all.values_mut().for_each(|v| each_string(v, change)),
        _ => {}
    }
}

fn card(root: &Path) -> Card {
    fn walk(root: &Path, dir: &Path, found: &mut Vec<Lying>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let meta = fs::symlink_metadata(&path).unwrap();
            let (kind, bytes) = if meta.is_dir() {
                walk(root, &path, found);
                ("folder", Vec::new())
            } else if meta.is_file() {
                ("file", fs::read(&path).unwrap())
            } else {
                ("link", fs::read_link(&path).unwrap().into_os_string().into_encoded_bytes())
            };
            let parts = path.strip_prefix(root).unwrap().iter().map(|p| p.to_str().unwrap().to_string()).collect();
            found.push(Lying { parts, kind, links: meta.nlink(), ino: meta.ino(), bytes });
        }
    }
    let mut found = Vec::new();
    walk(root, root, &mut found);
    // An order that asks nothing of the random parts, then they are numbered in it.
    let blank = |name: &String| random_part(name).map_or_else(|| name.clone(), |r| name.replace(r, "R"));
    found.sort_by_cached_key(|f| (f.parts.iter().map(blank).collect::<Vec<_>>(), f.bytes.clone()));
    let mut met = Vec::new();
    for f in &found {
        f.parts.iter().for_each(|p| _ = numbered(p, &mut met));
    }
    let journals: Vec<Option<serde_json::Value>> = found
        .iter()
        .map(|f| f.parts.last().filter(|n| n.starts_with(IMPORT_JOURNAL)).and_then(|_| serde_json::from_slice(&f.bytes).ok()))
        .collect();
    // An import's folders in `import.kept` are named `<id>.<what>`.
    let number = |name: &str| name.split('.').next().and_then(|n| n.parse::<u64>().ok());
    let mut ids: BTreeSet<u64> = found.iter().filter(|f| f.parts.len() > 1 && f.parts[0] == IMPORT_KEPT).filter_map(|f| number(&f.parts[1])).collect();
    ids.extend(journals.iter().flatten().filter_map(|j| j.get("id")?.as_u64()));
    let id = |n: u64| format!("id{}", ids.iter().position(|i| *i == n).unwrap());
    let mut name = |parts: &[String]| {
        let parts: Vec<String> = parts
            .iter()
            .enumerate()
            .map(|(at, p)| match number(p).filter(|_| at == 1 && parts[0] == IMPORT_KEPT) {
                Some(n) => format!("{}{}", id(n), p.find('.').map_or("", |dot| &p[dot..])),
                None => numbered(p, &mut met),
            })
            .collect();
        parts.join("/")
    };
    let names: Vec<String> = found.iter().map(|f| name(&f.parts)).collect();
    let folders: BTreeMap<u64, &String> = found.iter().zip(&names).filter(|(f, _)| f.kind == "folder").map(|(f, n)| (f.ino, n)).collect();
    let mut gone = Vec::new();
    let mut card = Card::new();
    for ((f, path), journal) in found.iter().zip(&names).zip(journals) {
        let bytes = match journal {
            None => f.bytes.clone(),
            Some(mut journal) => {
                each_string(&mut journal, &mut |s| s.split('/').map(|p| numbered(p, &mut met)).collect::<Vec<_>>().join("/"));
                if let Some(n) = journal.get("id").and_then(|v| v.as_u64()) {
                    journal["id"] = id(n).into();
                }
                if let Some(listed) = journal.get_mut("folders").and_then(|f| f.as_array_mut()) {
                    let inodes = listed.iter_mut().flat_map(|f| f.as_object_mut()).flat_map(|f| f.iter_mut()).filter(|(k, _)| *k == "old" || *k == "new");
                    for (_, value) in inodes {
                        let Some(ino) = value.as_u64() else { continue };
                        // A folder that isn't there any more: the same one gets the same word.
                        let stands = folders.get(&ino).map(|f| f.to_string()).unwrap_or_else(|| {
                            let at = gone.iter().position(|g| *g == ino).unwrap_or_else(|| {
                                gone.push(ino);
                                gone.len() - 1
                            });
                            format!("gone{at}")
                        });
                        *value = stands.into();
                    }
                }
                serde_json::to_vec(&journal).unwrap()
            }
        };
        card.push((path.clone(), f.kind, f.links, bytes));
    }
    card.sort();
    card
}

// ---- Steps ----------------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    /// The process ends before the step.
    End,
    /// The step fails with this errno.
    Once(i32),
}

/// The steps that change something, or make a change last.
const CHANGES: [&str; 9] = ["rename", "make_dirs", "remove_dir", "remove_file", "write_journal", "replace_journal", "remove_journal", "sync_dir", "sync_file"];
/// The points between two phases.
const POINTS: [&str; 10] = ["locked", "compared", "unlocked", "is_swap", "is_undo", "is_list", "is_carry", "is_carried", "is_done", "is_aside"];

fn changes(step: &str) -> bool {
    CHANGES.contains(&step)
}

/// Whether an errno can come from it at all.
fn fails(step: &str) -> bool {
    changes(step) || ["read_dir", "lstat", "look", "open", "read", "open_dir"].contains(&step)
}

/// What happens before a step.
enum Does {
    Nothing,
    Ends,
    Fails(i32),
}

/// Runs `run`, asking `does` before each step. None: the process ended there.
fn when<T>(storage: &Rc<RefCell<Storage>>, mut does: impl FnMut(usize, &'static str, &Path) -> Does + 'static, run: impl FnOnce() -> T) -> (Option<T>, Vec<Step>) {
    let (s, mut n) = (storage.clone(), 0);
    let log = Rc::new(RefCell::new(Vec::new()));
    let seen = log.clone();
    let hook = move |step: &'static str, path: &Path| {
        let this = n;
        n += 1;
        seen.borrow_mut().push(Step { step, path: path.to_path_buf(), errno: 0 });
        match does(this, step, path) {
            // Not `panic!`: nothing is printed for it.
            Does::Ends => std::panic::resume_unwind(Box::new("the process ends")),
            Does::Fails(e) => return Some(e),
            Does::Nothing => {}
        }
        s.borrow_mut().before(step, path);
        None
    };
    let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| record(hook, run)));
    if storage.borrow().on {
        storage.borrow_mut().settle();
    }
    let steps = std::mem::take(&mut *log.borrow_mut());
    match done {
        Ok((t, log)) => (Some(t), log),
        Err(e) if e.downcast_ref::<&str>() == Some(&"the process ends") => (None, steps),
        Err(e) => std::panic::resume_unwind(e),
    }
}

/// [`when`] with `fault` at the step number `at`.
fn with<T>(storage: &Rc<RefCell<Storage>>, at: usize, fault: Fault, run: impl FnOnce() -> T) -> (Option<T>, Vec<Step>) {
    let does = move |this: usize, step: &'static str, _: &Path| match fault {
        Fault::End if this == at => Does::Ends,
        Fault::Once(e) if this == at => Does::Fails(e),
        _ => Does::Nothing,
    };
    when(storage, does, run)
}

const NEVER: usize = usize::MAX;

/// The steps of an undisturbed run.
fn steps_of(phone: &Phone, run: impl FnOnce()) -> Vec<Step> {
    with(&plugged_in(), NEVER, Fault::End, run).1
}

fn storage(phone: &Phone) -> Rc<RefCell<Storage>> {
    Rc::new(RefCell::new(Storage::new(&phone.dir)))
}

/// For a test in which the power stays on.
fn plugged_in() -> Rc<RefCell<Storage>> {
    Rc::new(RefCell::new(Storage { root: PathBuf::new(), seen: Tree::new(), open: Vec::new(), syncing: None, on: false }))
}

/// Starts of pocket-ui until nothing is left to do.
fn to_the_end(phone: &Phone, what: &str) -> Option<Imported> {
    let mut last = None;
    for _ in 0..12 {
        match recover_import(&phone.dir) {
            None => return last,
            done => last = done,
        }
        if !phone.dir.join(IMPORT_JOURNAL).exists() {
            return last;
        }
    }
    panic!("the import never ends: {last:?}, {:?}\n{what}", phone.journal());
}

/// Shares the runs out among a few threads: the steps are written down for each thread alone.
fn on_threads(count: usize, run: impl Fn(usize) + Sync) {
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        let all: Vec<_> = (0..4)
            .map(|_| {
                s.spawn(|| loop {
                    let n = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if n >= count {
                        return;
                    }
                    run(n);
                })
            })
            .collect();
        for t in all {
            if let Err(e) = t.join() {
                std::panic::resume_unwind(e);
            }
        }
    });
}

fn at(steps: &[Step], step: &str) -> usize {
    steps.iter().position(|s| s.step == step).unwrap_or_else(|| panic!("no step {step}"))
}

fn slot(key: &str, n: usize) -> String {
    let base = state(key, "").strip_suffix(".pstate").unwrap().to_string();
    crate::slots::state_path(Path::new(&base), n).to_str().unwrap().to_string()
}

const MINE: &[u8] = b"what the player saved here";
const THEIRS: &[u8] = b"what the backup brings along";

/// A moment that lies here under a kept name only, a slot, and a battery save the player wrote. The backup brings another
/// Continue and another battery save.
fn small() -> (Phone, Zip) {
    let phone = Phone::new();
    phone.put(&state(GBA, ".auto.z.kept0"), &moment("A"));
    phone.put(&slot(GBA, 0), &moment("slot"));
    phone.plays(&save(GBA, "srm"), MINE);
    let zip = zip(&[(&state(GBA, ".auto.z"), &moment("N")), (&save(GBA, "srm"), THEIRS)]);
    (phone, zip)
}

/// The next start, before anything went on: a game that starts has whole saves, and one that an open journal names doesn't.
fn assert_locked_until_done(phone: &Phone, key: &str, old: &Files, new: &Files, what: &str) {
    let open = phone.journal().is_some_and(|j| j.phase != Phase::Done && j.keys().contains(key));
    let starts = phone.starts(key);
    assert!(!(open && starts), "{key} starts in the middle of an import: {what}");
    if starts {
        assert_whole(phone, key, old, new, what);
    }
}

fn assert_kept(phone: &Phone, key: &str, old: &Files, name: &str, what: &str) {
    let there = phone.game(key) == old.iter().filter(|(n, _)| n.contains(key)).map(|(n, b)| (n.clone(), b.clone())).collect()
        || kept_here(phone, key, &moment(name))
        || has(&phone.below(IMPORT_KEPT), &moment(name));
    assert!(there, "{name} is gone: {what}\n{:?}", phone.all().keys().collect::<Vec<_>>());
}

#[test]
fn an_import_resumes_from_its_list() {
    let (phone, zip) = small();
    let (old, new) = (phone.here(), zip.files.clone());
    let plan = phone.choose(&zip, true);
    let steps = steps_of(&phone, || assert_eq!(commit_import(&phone.dir, plan), Imported::Done(None)));
    assert_whole(&phone, GBA, &old, &new, "undisturbed");
    assert!(kept_here(&phone, GBA, &moment("A")) && phone.below(IMPORT_KEPT).is_empty(), "{:?}", phone.all().keys());
    assert_confirmed(&phone, &steps[..at(&steps, "rename")], "a folder moved before the card confirmed the journal");
    assert!(steps.len() >= 150, "only {} steps to cut at", steps.len());
    // Cut at every step, and after it the power: nothing more is lost, everything unsynced, or one change of it alone.
    on_threads(steps.len(), |at| {
        for power in 0.. {
            let (phone, zip) = small();
            let plan = phone.choose(&zip, true);
            let s = storage(&phone);
            let (ended, _) = with(&s, at, Fault::End, || commit_import(&phone.dir, plan));
            assert!(ended.is_none());
            let what = format!("cut at {at}, {:?}, power {power}", steps[at]);
            match power {
                0 => {}
                1 => _ = s.borrow_mut().cut(None),
                n if n - 2 < s.borrow().open.len() => {
                    if !s.borrow_mut().cut(Some(n - 2)) {
                        continue;
                    }
                }
                _ => break,
            }
            let began = phone.journal();
            assert_locked_until_done(&phone, GBA, &old, &new, &what);
            to_the_end(&phone, &what);
            assert!(phone.starts(GBA), "it never starts again: {what}");
            assert_whole(&phone, GBA, &old, &new, &what);
            assert_kept(&phone, GBA, &old, "A", &what);
            if began.is_some() {
                assert!(new.iter().all(|(n, b)| phone.read(n).as_ref() == Some(b)), "one end doesn't send an import back: {what}");
                assert!(phone.below(IMPORT_KEPT).is_empty(), "nothing is left over: {what}");
            }
        }
    });
}

/// A moment gets a copy, one byte of it is damaged and the copy goes too early. The card that lost the moment is never taken
/// for the untouched one, or no cut would go on from it.
#[test]
fn a_moment_damaged_in_one_byte_is_another_card() {
    let phone = Phone::new();
    let (own, copy) = (state(GBA, ".auto.z"), state(GBA, ".auto.z.copy"));
    // A packed moment is not text.
    phone.put(&own, b"moment \xa1");
    let untouched = card(&phone.dir);
    phone.put(&copy, b"moment \xa1");
    phone.put(&own, b"moment \xa0");
    let damaged = card(&phone.dir);
    fs::remove_file(phone.dir.join(&copy)).unwrap();
    let lost = card(&phone.dir);
    assert!(untouched != damaged && damaged != lost);
    assert_ne!(untouched, lost, "the moment is gone and nothing tells");
    // In a file, long numbers and runs of hex digits are bytes like any others.
    for (one, other) in [("1700000000001".to_string(), "1700000000002".to_string()), ("a".repeat(32), "b".repeat(32))] {
        phone.put(&own, one.as_bytes());
        let before = card(&phone.dir);
        phone.put(&own, other.as_bytes());
        assert_ne!(card(&phone.dir), before, "{one} {other}");
    }
}

/// The process that goes on is ended as well, at each of its steps, and what isn't synced goes each time.
#[test]
fn an_import_resumes_from_its_list_however_often_it_is_cut() {
    let (phone, zip) = small();
    let (old, new) = (phone.here(), zip.files.clone());
    let plan = phone.choose(&zip, true);
    let steps = steps_of(&phone, || assert_eq!(commit_import(&phone.dir, plan), Imported::Done(None)));
    // The import on a new phone, ended before `at`, and what wasn't synced is gone.
    let cut_at = |at: usize| {
        let (phone, zip) = small();
        let plan = phone.choose(&zip, true);
        let s = storage(&phone);
        with(&s, at, Fault::End, || commit_import(&phone.dir, plan));
        s.borrow_mut().lose(None);
        (phone, s)
    };
    // Where two cuts leave the same card, all that can follow them is the same: one of them goes on.
    let mut cards = BTreeSet::new();
    let first: Vec<usize> = (0..steps.len())
        .filter(|&n| changes(steps[n].step) || POINTS.contains(&steps[n].step))
        .filter(|&n| cards.insert(card(&cut_at(n).0.dir)))
        .collect();
    assert!(first.len() >= 20, "only {} cards to go on from", first.len());
    let again = std::sync::atomic::AtomicUsize::new(0);
    on_threads(first.len(), |n| {
        let mut second = 0;
        loop {
            let (phone, s) = cut_at(first[n]);
            // The next step of the kind from here on.
            let mut found = None;
            let (mut from, seen) = (0, Rc::new(RefCell::new(None)));
            let note = seen.clone();
            let does = move |_: usize, step: &'static str, path: &Path| {
                if !(changes(step) || POINTS.contains(&step)) {
                    return Does::Nothing;
                }
                from += 1;
                if from <= second {
                    return Does::Nothing;
                }
                *note.borrow_mut() = Some((step, path.to_path_buf()));
                Does::Ends
            };
            if when(&s, does, || recover_import(&phone.dir)).0.is_none() {
                found = seen.borrow().clone();
            }
            s.borrow_mut().lose(None);
            let what = format!("cut at {:?}, then at {found:?}", steps[first[n]]);
            assert_locked_until_done(&phone, GBA, &old, &new, &what);
            to_the_end(&phone, &what);
            assert!(phone.starts(GBA), "it never starts again: {what}");
            assert_whole(&phone, GBA, &old, &new, &what);
            assert_kept(&phone, GBA, &old, "A", &what);
            if found.is_none() {
                break;
            }
            second += 1;
        }
        again.fetch_add(second, std::sync::atomic::Ordering::Relaxed);
    });
    let again = again.into_inner();
    assert!(again >= 1000, "only {again} second cuts");
}

/// An import that ended when it had just written down its list, with nothing carried over yet.
fn listed() -> (Phone, Files) {
    let (phone, zip) = small();
    let plan = phone.choose(&zip, true);
    let s = storage(&phone);
    let ended = when(&s, |_, step, _| if step == "is_carry" { Does::Ends } else { Does::Nothing }, || commit_import(&phone.dir, plan)).0;
    assert!(ended.is_none());
    let j = phone.journal().unwrap();
    assert_eq!((j.phase, j.keep.len()), (Phase::Carry, 1));
    (phone, zip.files)
}

/// The last journal in `steps` was read back and its folder synced.
fn assert_confirmed(phone: &Phone, steps: &[Step], what: &str) {
    let said = steps.iter().rposition(|s| s.step == "replace_journal").unwrap();
    for (step, path) in [("sync_file", phone.dir.join(IMPORT_JOURNAL)), ("sync_dir", phone.dir.to_path_buf())] {
        assert!(steps[said..].iter().any(|s| s.step == step && s.path == path && s.errno == 0), "{what}: no {step}");
    }
}

#[test]
fn a_moment_that_moved_unsynced_is_synced_before_it_counts() {
    let (phone, zip) = small();
    let plan = phone.choose(&zip, true);
    let to = phone.dir.join(state(GBA, ".auto.z.kept0"));
    let (goal, mut moved) = (to.clone(), false);
    let s = storage(&phone);
    // Right between its new name and the first sync after that.
    let does = move |_: usize, step: &'static str, path: &Path| {
        let before = moved;
        moved |= step == "rename" && path == goal;
        if before && step.starts_with("sync") { Does::Ends } else { Does::Nothing }
    };
    assert!(when(&s, does, || commit_import(&phone.dir, plan)).0.is_none());
    assert_eq!(fs::read(&to).unwrap(), moment("A"), "it has its name");
    assert_eq!(phone.journal().unwrap().phase, Phase::Carry, "a moment moved that no list tells of");
    let from = phone.dir.join(IMPORT_OLD).join(state(GBA, ".auto.z.kept0"));
    let (ended, steps) = with(&s, NEVER, Fault::End, || recover_import(&phone.dir));
    assert_eq!(ended.unwrap(), Some(Imported::Done(None)));
    let before = &steps[..at(&steps, "is_carried")];
    for (step, path) in [("sync_file", to.as_path()), ("sync_dir", to.parent().unwrap()), ("sync_dir", from.parent().unwrap())] {
        assert!(before.iter().any(|s| s.step == step && s.path == path && s.errno == 0), "{step} of {} by the process that goes on", path.display());
    }
    // Nothing goes before the disk has it that everything is carried over.
    let first = steps.iter().position(|s| s.step == "remove_file").unwrap();
    assert!(at(&steps, "is_carried") < first, "something went before that");
    assert_confirmed(&phone, &steps[..first], "something went before the card confirmed that");
}

/// From the last confirmation on nothing is looked for any more, and no end leads to a way out or a question.
#[test]
fn an_import_that_carried_everything_over_always_ends() {
    let (phone, zip) = small();
    let plan = phone.choose(&zip, true);
    let steps = steps_of(&phone, || _ = commit_import(&phone.dir, plan));
    let from = steps.iter().position(|s| s.step == "is_carried" || s.step == "remove_file").unwrap();
    // Once the old folders are being cleared away, not even a moment that another program took since is asked for.
    let clearing = steps.iter().position(|s| s.step == "remove_file").unwrap();
    on_threads(steps.len() - from, |n| {
        for (power, taken) in [(false, false), (true, false), (false, true)] {
            if taken && from + n <= clearing {
                continue;
            }
            let (phone, zip) = small();
            let plan = phone.choose(&zip, true);
            let s = storage(&phone);
            with(&s, from + n, Fault::End, || commit_import(&phone.dir, plan));
            if power {
                s.borrow_mut().cut(None);
            }
            if taken {
                fs::remove_file(phone.dir.join(state(GBA, ".auto.z.kept0"))).unwrap();
            }
            let what = format!("cut at {:?}, power {power}, taken {taken}", steps[from + n]);
            let first = recover_import(&phone.dir);
            assert!(matches!(first, None | Some(Imported::Done(None))), "a way out it didn't need: {first:?}: {what}");
            let ended = to_the_end(&phone, &what);
            assert!(matches!(ended, None | Some(Imported::Done(None))), "{ended:?}: {what}");
            assert!(phone.journal().is_none() && phone.starts(GBA), "{what}");
            assert!(phone.below(IMPORT_KEPT).is_empty(), "a way out it didn't need: {what}");
            assert!(!phone.dir.join(IMPORT_OLD).exists(), "nobody clears the old folders away any more: {what}");
        }
    });
}

#[test]
fn a_list_is_worked_off_whatever_lies_there_by_now() {
    let name = state(GBA, ".auto.z.kept0");
    let from = format!("{IMPORT_OLD}/{name}");
    let a = moment("A");
    // Another program's file has the name by now, also one of the same length.
    for theirs in [b"another program's".to_vec(), vec![7; a.len()]] {
        let (phone, new) = listed();
        phone.put(&name, &theirs);
        assert_eq!(recover_import(&phone.dir), Some(Imported::Done(None)));
        assert_eq!(phone.read(&name), Some(theirs), "theirs stays");
        assert_eq!(phone.read(&state(GBA, ".auto.z.kept1")), Some(a.clone()));
        assert!(new.iter().all(|(n, b)| phone.read(n).as_ref() == Some(b)) && phone.starts(GBA));
    }
    // It lies in both places, each a file of its own.
    let (phone, _) = listed();
    phone.put(&name, &a);
    assert_eq!(recover_import(&phone.dir), Some(Imported::Done(None)));
    assert_eq!(phone.game(GBA).values().filter(|b| **b == a).count(), 1);
    assert!(phone.starts(GBA));
    // Two names of one file are no copy.
    let (phone, _) = listed();
    fs::hard_link(phone.dir.join(&from), phone.dir.join(&name)).unwrap();
    assert_eq!(recover_import(&phone.dir), Some(Imported::Done(None)));
    assert_eq!(phone.read(&state(GBA, ".auto.z.kept1")), Some(a.clone()), "a name of its own for the original");
    // It is nowhere. The game waits, through restarts, until it is there again or the player says so.
    for back in [false, true] {
        let (phone, new) = listed();
        fs::remove_file(phone.dir.join(&from)).unwrap();
        for _ in 0..3 {
            recover_import(&phone.dir);
            assert_eq!(waiting(&phone.dir, GBA), Some(ImportPending::Missing));
            assert!(!phone.starts(GBA), "it starts without a moment nobody found");
            assert!(phone.starts(GB), "another game has nothing to do with it");
        }
        assert!(phone.kept("old").contains_key(&slot(GBA, 0)), "nothing was removed: {:?}", phone.all().keys());
        assert_eq!(unfinished_words(&phone.dir), Some(MISSING));
        if back {
            phone.put(&name, &a);
            recover_import(&phone.dir);
        } else {
            play_without(&phone.dir, GBA).unwrap();
        }
        assert!(phone.starts(GBA) && phone.journal().is_none() && unfinished_words(&phone.dir).is_none());
        assert!(new.iter().all(|(n, b)| phone.read(n).as_ref() == Some(b)));
    }
}

/// Phases that can't end, and the way out of them.
#[test]
fn an_import_that_cannot_carry_over_keeps_the_old_folders_whole() {
    for stuck in ["list", "carry"] {
        let (phone, zip) = small();
        let (old, new) = (phone.here(), zip.files.clone());
        let plan = phone.choose(&zip, true);
        let root = phone.dir.to_path_buf();
        let s = storage(&phone);
        let no_list = move |_: usize, step: &'static str, path: &Path| {
            let old = path.starts_with(root.join(IMPORT_OLD));
            let refused = if stuck == "list" { step == "read_dir" && old } else { step == "rename" && path.to_string_lossy().ends_with("kept0") };
            if refused { Does::Fails(libc::EIO) } else { Does::Nothing }
        };
        let (ended, steps) = when(&s, no_list, || commit_import(&phone.dir, plan));
        assert!(matches!(ended, Some(Imported::Done(Some(_)))), "{ended:?}");
        // Its phase and its place were on the disk first, and the old folders moved as one.
        let aside = at(&steps, "is_aside");
        let moved = steps.iter().rposition(|s| s.step == "rename" && s.path.starts_with(phone.dir.join(IMPORT_KEPT))).unwrap();
        assert!(aside < moved, "{stuck}");
        assert_eq!(phone.kept("old"), old, "{stuck}: all of it");
        assert!(phone.game(GBA) == new && phone.starts(GBA), "{stuck}");
    }
    // The way out is ended at each of its steps.
    let stuck = || {
        let (phone, new) = listed();
        let mut j = phone.journal().unwrap();
        j.tries = TRIES;
        phone.put_journal(&j);
        (phone, new)
    };
    let (phone, new) = stuck();
    let steps = steps_of(&phone, || assert!(matches!(recover_import(&phone.dir), Some(Imported::Done(Some(_))))));
    at(&steps, "is_aside");
    on_threads(steps.len(), |n| {
        for fault in [Fault::End, Fault::Once(libc::EIO)] {
            if fault != Fault::End && !fails(steps[n].step) {
                continue;
            }
            let (phone, _) = stuck();
            let s = storage(&phone);
            with(&s, n, fault, || recover_import(&phone.dir));
            s.borrow_mut().cut(None);
            let what = format!("{fault:?} at {:?}", steps[n]);
            assert_locked_until_done(&phone, GBA, &Files::new(), &new, &what);
            to_the_end(&phone, &what);
            assert!(phone.starts(GBA) && has(&phone.kept("old"), &moment("A")), "{what}: {:?}", phone.all().keys());
        }
    });
    // It can't be taken either: the game stays locked, nothing is lost, and it goes on when it can.
    let (phone, _) = stuck();
    let s = storage(&phone);
    for _ in 0..3 {
        let no_way = |_: usize, step: &'static str, _: &Path| if step == "rename" { Does::Fails(libc::EIO) } else { Does::Nothing };
        assert!(matches!(when(&s, no_way, || recover_import(&phone.dir)).0, Some(Some(Imported::Waiting(_)))));
        assert!(!phone.starts(GBA), "free without a confirmation");
        assert!(has(&phone.below(IMPORT_OLD), &moment("A")));
    }
    to_the_end(&phone, "it can move again");
    assert!(phone.starts(GBA) && has(&phone.kept("old"), &moment("A")));
    // Nor confirmed: it moved, and nobody knows whether it stays.
    let (phone, _) = stuck();
    let s = storage(&phone);
    let kept = phone.dir.join(IMPORT_KEPT);
    let no_sync = move |_: usize, step: &'static str, path: &Path| if step == "sync_dir" && path.starts_with(&kept) { Does::Fails(libc::EIO) } else { Does::Nothing };
    assert!(matches!(when(&s, no_sync, || recover_import(&phone.dir)).0, Some(Some(Imported::Waiting(_)))));
    assert!(!phone.starts(GBA), "free without a confirmation");
    to_the_end(&phone, "it can sync again");
    assert!(phone.starts(GBA) && has(&phone.kept("old"), &moment("A")));
}

/// After the last moment is confirmed nothing locks a game for long: what can't be removed moves, and what can't move stays.
#[test]
fn what_cannot_be_cleared_away_locks_nothing() {
    for refused in [&["remove_file"][..], &["remove_file", "remove_dir", "rename"]] {
        let (phone, zip) = small();
        let new = zip.files.clone();
        let plan = phone.choose(&zip, true);
        let (s, mut carried) = (storage(&phone), false);
        let does = move |_: usize, step: &'static str, _: &Path| {
            carried |= step == "is_carried";
            if carried && refused.contains(&step) { Does::Fails(libc::EIO) } else { Does::Nothing }
        };
        let ended = when(&s, does, || commit_import(&phone.dir, plan)).0.unwrap();
        assert!(matches!(ended, Imported::Done(_)), "{ended:?}");
        assert!(phone.starts(GBA) && new.iter().all(|(n, b)| phone.read(n).as_ref() == Some(b)));
        assert!(kept_here(&phone, GBA, &moment("A")));
        assert!(has(&phone.all(), MINE), "what couldn't be removed is still there");
    }
}

// ---- Two imports ----------------------------------------------------------------------------------------------------

/// Every kind of moment there is, and a battery save.
const OLD: [(&str, &str); 6] = [("auto", ".auto.z"), ("previous", ".auto.z.prev"), ("taken", ".auto.z.taken"), ("kept", ".auto.z.kept0"), ("raw", ".auto"), ("half taken", ".auto.taken")];

fn rich() -> Phone {
    let phone = Phone::new();
    for (name, rest) in OLD {
        phone.put(&state(GBA, rest), &moment(name));
    }
    phone.plays(&save(GBA, "srm"), MINE);
    phone.put(&save(GB, "srm"), b"another game");
    phone
}

fn first_zip() -> Zip {
    zip(&[(&state(GBA, ".auto.z"), &moment("first")), (&save(GBA, "srm"), THEIRS)])
}

fn second_zip() -> Zip {
    zip(&[(&state(GBA, ".auto.z"), &moment("second")), (&slot(GBA, 1), &moment("a slot")), (&save(GBA, "srm"), b"the second backup's")])
}

#[test]
fn import_twice_keeps_everything() {
    let phone = rich();
    let zip = first_zip();
    let old = phone.here();
    let plan = phone.choose(&zip, true);
    let first = steps_of(&phone, || assert_eq!(commit_import(&phone.dir, plan), Imported::Done(None)));
    let between = phone.here();
    let plan = phone.choose(&second_zip(), true);
    // The first backup's battery save has no note: nobody knows whose it is.
    let second = steps_of(&phone, || assert!(matches!(commit_import(&phone.dir, plan), Imported::Done(Some(_)))));
    // `before`: what was here when the last import began. An import that didn't happen leaves exactly that.
    let all = |phone: &Phone, before: &Files, also: &[&str], what: &str| {
        let unchanged = phone.here() == *before;
        for name in OLD.iter().map(|(n, _)| n).chain(also) {
            let found = has(&phone.below(IMPORT_KEPT), &moment(name)) || phone.game(GBA).iter().any(|(n, b)| *b == moment(name) && (unchanged || n.contains(".kept") || n.ends_with(".prev")));
            assert!(found, "{name} is gone: {what}\n{:?}", phone.all().keys().collect::<Vec<_>>());
        }
        assert_eq!(phone.read(&save(GB, "srm")).as_deref(), Some(&b"another game"[..]), "{what}");
    };
    all(&phone, &between, &["first"], "undisturbed");
    let faults = [Fault::End, Fault::Once(libc::EIO), Fault::Once(libc::ENOSPC)];
    for (steps, again) in [(&first, false), (&second, true)] {
        on_threads(steps.len() * faults.len(), |n| {
            let (at, fault) = (n / faults.len(), faults[n % faults.len()]);
            if fault != Fault::End && !fails(steps[at].step) {
                return;
            }
            let what = format!("import {}, {fault:?} at {at}, {:?}", 1 + again as u8, steps[at]);
            let phone = rich();
            if again {
                assert_eq!(phone.import(&first_zip()), Imported::Done(None));
            }
            let zip = if again { second_zip() } else { first_zip() };
            let plan = phone.choose(&zip, true);
            let before = phone.here();
            let ended = with(&plugged_in(), at, fault, || commit_import(&phone.dir, plan)).0;
            assert_locked_until_done(&phone, GBA, &before, &zip.files, &what);
            let mut also = if again { vec!["first"] } else { vec![] };
            match &ended {
                Some(Imported::Done(_)) => assert!(zip.files.iter().all(|(n, b)| phone.read(n).as_ref() == Some(b)), "{what}"),
                Some(Imported::Undone | Imported::Refused(_)) => assert_eq!(phone.here(), before, "{what}"),
                Some(Imported::Waiting(_)) => assert!(phone.journal().is_some(), "{what}"),
                Some(Imported::Changed) => panic!("nothing changed: {what}"),
                None => {}
            }
            let went_in = phone.journal().is_some() || matches!(ended, Some(Imported::Done(_)));
            to_the_end(&phone, &what);
            assert!(phone.starts(GBA) && phone.starts(GB), "{what}");
            all(&phone, &before, &also, &what);
            if !again {
                // The second one, with nothing in its way.
                let before = phone.here();
                let ended = phone.import(&second_zip());
                assert!(matches!(ended, Imported::Done(_)), "{ended:?}: {what}");
                if went_in && fs::read_dir(phone.dir.join(IMPORT_KEPT)).is_ok_and(|mut d| !d.any(|e| e.unwrap().file_name().to_string_lossy().ends_with(".part"))) {
                    also.push("first");
                }
                all(&phone, &before, &also, &what);
                assert!(phone.starts(GBA));
            }
        });
    }
    assert!(between != old);
}

/// A moment under a kept name whose bytes the first backup brings only as a slot: a slot is no place that keeps it, the second
/// backup may replace it.
#[test]
fn a_slot_is_no_copy_of_a_kept_moment() {
    let phone = Phone::new();
    let a = moment("A");
    phone.put(&state(GBA, ".auto.z.kept0"), &a);
    assert_eq!(phone.import(&zip(&[(&slot(GBA, 0), &a), (&state(GBA, ".auto.z"), &moment("N"))])), Imported::Done(None));
    assert!(kept_here(&phone, GBA, &a), "only a slot has it now: {:?}", phone.here().keys());
    assert_eq!(phone.import(&zip(&[(&state(GBA, ".auto.z"), &moment("M"))])), Imported::Done(None));
    assert!(kept_here(&phone, GBA, &a) && kept_here(&phone, GBA, &moment("N")), "{:?}", phone.here().keys());
    // The same backup again: what is covered already isn't kept once more.
    let kept = |phone: &Phone| phone.here().keys().filter(|n| n.contains(".kept")).count();
    let before = kept(&phone);
    let again = zip(&[(&state(GBA, ".auto.z"), &moment("M")), (&state(GBA, ".auto.z.kept0"), &a), (&state(GBA, ".auto.z.kept1"), &moment("N"))]);
    assert_eq!(phone.import(&again), Imported::Done(None));
    assert_eq!(kept(&phone), before + 1, "only the Continue that made way: {:?}", phone.here().keys());
}

/// Continue goes in first: whatever an attempt gets done, that one is it.
#[test]
fn the_continue_is_carried_over_first() {
    let phone = rich();
    let plan = phone.choose(&first_zip(), true);
    let mut left = 1;
    let does = move |_: usize, step: &'static str, path: &Path| {
        if step != "rename" || !path.to_string_lossy().contains(".kept") || path.to_string_lossy().contains(IMPORT_KEPT) {
            return Does::Nothing;
        }
        left -= 1;
        if left < 0 { Does::Ends } else { Does::Nothing }
    };
    assert!(when(&plugged_in(), does, || commit_import(&phone.dir, plan)).0.is_none());
    assert!(kept_here(&phone, GBA, &moment("auto")), "something else went in before the Continue: {:?}", phone.here().keys());
}

// ---- What the player decided on -------------------------------------------------------------------------------------

/// A game that the backup has, and another one that it doesn't.
fn beside() -> Phone {
    let phone = Phone::new();
    phone.plays(&save(GB, "srm"), b"another game");
    phone.put(&state(GB, ".auto.z"), &moment("another game"));
    phone
}

fn nothing_moved(steps: &[Step], what: &str) {
    let moved = steps.iter().find(|s| ["rename", "write_journal", "replace_journal", "remove_file"].contains(&s.step));
    assert!(moved.is_none(), "{what}: {moved:?}");
}

fn commit_recorded(phone: &Phone, plan: ImportPlan) -> (Imported, Vec<Step>) {
    let (ended, steps) = with(&plugged_in(), NEVER, Fault::End, || commit_import(&phone.dir, plan));
    (ended.unwrap(), steps)
}

/// What another program or the player does between the answer and the import.
type Meanwhile = (&'static str, fn(&Phone));

#[test]
fn a_changed_choice_asks_again() {
    // Nothing was here, so nobody was asked. The game is played while the ZIP is unpacked.
    let phone = beside();
    let zip = first_zip();
    let plan = phone.choose(&zip, false);
    assert_eq!(plan.kept, 0);
    {
        let _playing = try_lock_game(&phone.dir, GBA).unwrap().unwrap();
        phone.plays(&save(GBA, "srm"), MINE);
    }
    let before = phone.here();
    let (ended, steps) = commit_recorded(&phone, plan);
    assert_eq!(ended, Imported::Changed, "S made way without a question");
    nothing_moved(&steps, "played meanwhile");
    assert_eq!(phone.here(), before);
    assert!(phone.journal().is_none());

    // The player chose the backup's saves, and then something else lies there.
    let changes: [Meanwhile; 7] = [
        ("other bytes, as long and as old", |p| {
            let path = p.dir.join(save(GBA, "srm"));
            let time = fs::metadata(&path).unwrap().modified().unwrap();
            let f = fs::File::options().write(true).open(&path).unwrap();
            std::os::unix::fs::FileExt::write_all_at(&f, b"!", 3).unwrap();
            f.set_modified(time).unwrap();
        }),
        ("a new slot", |p| p.put(&slot(GBA, 4), &moment("new"))),
        ("a new kept moment", |p| p.put(&state(GBA, ".auto.z.kept7"), &moment("new"))),
        ("a private file", |p| p.put(&private(p, GBA, Kind::New), b"half")),
        ("a link instead of the file", |p| {
            let path = p.dir.join(save(GBA, "srm"));
            fs::rename(&path, p.dir.join("elsewhere")).unwrap();
            std::os::unix::fs::symlink(p.dir.join("elsewhere"), path).unwrap();
        }),
        ("a folder", |p| fs::create_dir(p.dir.join(format!("saves/{GBA}/new"))).unwrap()),
        ("it is gone", |p| fs::remove_file(p.dir.join(save(GBA, "srm"))).unwrap()),
    ];
    for (what, change) in changes {
        let phone = beside();
        phone.plays(&save(GBA, "srm"), MINE);
        let plan = phone.choose(&zip, true);
        change(&phone);
        let before = phone.here();
        let (ended, steps) = commit_recorded(&phone, plan);
        assert_eq!(ended, Imported::Changed, "{what}");
        nothing_moved(&steps, what);
        assert!(phone.here() == before && phone.journal().is_none(), "{what}");
        assert!(phone.starts(GBA), "{what}");
        // Asked anew, it goes in.
        assert_eq!(recover_import(&phone.dir), None);
        let ended = phone.import(&zip);
        assert!(matches!(ended, Imported::Done(_)), "{what}: {ended:?}");
        assert_eq!(phone.read(&save(GBA, "srm")).as_deref(), Some(THEIRS));
        assert_eq!(phone.game(GB), before.into_iter().filter(|(n, _)| n.contains(GB)).collect(), "{what}");
    }
}

/// What can't be read is never taken for nothing, neither when the player is asked nor right before the import.
#[test]
fn an_unreadable_save_is_no_answer() {
    let make = || {
        let phone = beside();
        phone.plays(&save(GBA, "srm"), MINE);
        phone.put(&state(GBA, ".auto.z"), &moment("A"));
        phone
    };
    let ask = |phone: &Phone| read_backup(&phone.dir, Some(&first_zip().manifest), &names(&first_zip().files), &games());
    let phone = make();
    let (_, steps) = with(&storage(&phone), NEVER, Fault::End, || assert_eq!(ask(&phone).unwrap().here(), 1));
    let mut tried = 0;
    for n in (0..steps.len()).filter(|n| fails(steps[*n].step)) {
        let phone = make();
        let got = with(&plugged_in(), n, Fault::Once(libc::EIO), || ask(&phone)).0.unwrap();
        assert!(got.is_err(), "{:?} is taken for no saves", steps[n]);
        tried += 1;
    }
    assert!(tried > 10, "{tried}");
    let phone = make();
    let plan = phone.choose(&first_zip(), true);
    let (_, steps) = commit_recorded(&phone, plan);
    let compare = at(&steps, "locked")..at(&steps, "write_journal");
    for n in compare.filter(|n| fails(steps[*n].step)) {
        let phone = make();
        let plan = phone.choose(&first_zip(), true);
        let before = phone.here();
        let (ended, done) = with(&plugged_in(), n, Fault::Once(libc::EIO), || commit_import(&phone.dir, plan));
        assert!(matches!(ended, Some(Imported::Refused(_))), "a read error is no answer to go on with: {ended:?}: {:?}", steps[n]);
        nothing_moved(&done, &format!("{:?}", steps[n]));
        assert!(phone.here() == before && phone.starts(GBA));
    }
}

/// Nobody can change anything between the last look and the end.
#[test]
fn the_choice_is_compared_under_every_lock_and_they_are_held_to_the_end() {
    let phone = beside();
    phone.plays(&save(GBA, "srm"), MINE);
    let zip = zip(&[(&state(GBA, ".auto.z"), &moment("N")), (&save(GBA, "srm"), THEIRS), (&save(GB, "srm"), b"the backup's other game")]);
    let plan = phone.choose(&zip, true);
    let data = phone.dir.to_path_buf();
    let free = Rc::new(RefCell::new(Vec::new()));
    let (seen, mut held) = (free.clone(), false);
    let does = move |_: usize, step: &'static str, path: &Path| {
        held |= step == "locked";
        held &= step != "unlocked";
        if held {
            for key in [GBA, GB] {
                if crate::save_copy::flock_game(&data, key).unwrap().is_some() {
                    seen.borrow_mut().push((step, path.to_path_buf()));
                }
            }
        }
        Does::Nothing
    };
    let (ended, steps) = when(&plugged_in(), does, || commit_import(&phone.dir, plan));
    assert!(matches!(ended, Some(Imported::Done(None))), "nobody changed anything, nobody is asked again: {ended:?}");
    assert!(free.borrow().is_empty(), "a game was free before the import was done: {:?}", free.borrow());
    let (locked, journal) = (at(&steps, "locked"), at(&steps, "write_journal"));
    for name in [save(GBA, "srm"), save(GB, "srm"), state(GB, ".auto.z")] {
        let read: Vec<usize> = (0..journal).filter(|n| steps[*n].step == "open" && steps[*n].path == phone.dir.join(&name)).collect();
        assert!(!read.is_empty() && read.iter().all(|n| *n > locked), "{name} is compared before every lock is held");
    }
    assert!(at(&steps, "is_done") < at(&steps, "unlocked") && at(&steps, "unlocked") < at(&steps, "remove_journal"));
    assert_eq!(steps.iter().filter(|s| s.step == "compared").count(), 2);
}

/// Changed after the last look, past the lock: it isn't what the player chose to replace, and is kept.
#[test]
fn a_battery_save_written_after_the_last_look_is_kept() {
    let phone = beside();
    phone.plays(&save(GBA, "srm"), MINE);
    let plan = phone.choose(&first_zip(), true);
    let later: &'static [u8] = b"What the player saved here";
    assert_eq!(later.len(), MINE.len());
    let (path, notes) = (phone.dir.join(save(GBA, "srm")), phone.dir.join(NOTES).join(GBA));
    let does = move |_: usize, step: &'static str, _: &Path| {
        if step == "is_swap" && path.exists() {
            fs::write(&path, later).unwrap();
            note_battery(&notes, &path, later);
        }
        Does::Nothing
    };
    let ended = when(&plugged_in(), does, || commit_import(&phone.dir, plan)).0.unwrap();
    assert!(matches!(ended, Imported::Done(Some(_))), "nobody hears of the save written after the last look: {ended:?}");
    assert_eq!(phone.kept("old").get(&save(GBA, "srm")).map(Vec::as_slice), Some(later), "it went without a word");
    assert_eq!(phone.read(&save(GBA, "srm")).as_deref(), Some(THEIRS));
}

// ---- Folders that are only half there -------------------------------------------------------------------------------

/// Two games: the backup has no battery save of the first one, and the second one had none here.
fn two() -> (Phone, Zip) {
    let phone = Phone::new();
    phone.put(&state(GBA, ".auto.z"), &moment("A"));
    phone.plays(&save(GBA, "srm"), MINE);
    phone.put(&state(GB, ".auto.z"), &moment("B"));
    let zip = zip(&[(&state(GBA, ".auto.z"), &moment("A2")), (&state(GB, ".auto.z"), &moment("B2")), (&save(GB, "srm"), THEIRS)]);
    (phone, zip)
}

/// Every folder of the old and of the new saves is somewhere, whole.
fn assert_nothing_lost(phone: &Phone, old: &Files, new: &Files, what: &str) {
    let all = phone.all();
    for bytes in old.values().chain(new.values()) {
        assert!(has(&all, bytes), "{what}: {:?}", all.keys());
    }
}

#[test]
fn a_half_swapped_game_stays_locked() {
    let (phone, zip) = two();
    let (old, new) = (phone.here(), zip.files.clone());
    let plan = phone.choose(&zip, true);
    let steps = steps_of(&phone, || assert!(matches!(commit_import(&phone.dir, plan), Imported::Done(_))));
    let swap: Vec<usize> = (at(&steps, "is_swap") + 1..at(&steps, "is_list")).filter(|n| changes(steps[*n].step) || steps[*n].step == "look").collect();
    let both = |phone: &Phone, what: &str| for key in [GBA, GB] {
        assert_locked_until_done(phone, key, &old, &new, what);
    };
    // Where the first folder is aside and the backup's isn't in: the import's own journal is written twice before.
    let gap = steps.iter().position(|s| s.step == "rename" && s.path.starts_with(phone.dir.join("states")) || s.step == "rename" && s.path.starts_with(phone.dir.join("saves"))).unwrap();
    assert!(swap.contains(&gap));
    on_threads(swap.len(), |n| {
        for cuts in 1..=3 {
            let (phone, zip) = two();
            let plan = phone.choose(&zip, true);
            let s = storage(&phone);
            let what = format!("{cuts} times at {:?}", steps[swap[n]]);
            // Always at the same place: the same step on the same path.
            let (root, at) = (phone.dir.to_path_buf(), steps[swap[n]].clone());
            let goal = steps[..swap[n]].iter().filter(|s| s.step == at.step && s.path == at.path).count();
            let rel = |p: &Path, root: &Path| p.strip_prefix(root).map(Path::to_path_buf).unwrap_or_default();
            let place = rel(&at.path, &phone_root(&steps));
            let there = move |_: usize, step: &'static str, path: &Path| step == at.step && rel(path, &root) == place;
            let mut plan = Some(plan);
            for cut in 0..cuts {
                let (t, mut seen) = (there.clone(), 0);
                let does = move |n: usize, step: &'static str, path: &Path| {
                    if t(n, step, path) {
                        seen += 1;
                        if seen > if cut == 0 { goal } else { 0 } {
                            return Does::Ends;
                        }
                    }
                    Does::Nothing
                };
                match plan.take() {
                    Some(plan) => assert!(when(&s, does, || commit_import(&phone.dir, plan)).0.is_none(), "{what}"),
                    None => _ = when(&s, does, || recover_import(&phone.dir)),
                }
                both(&phone, &what);
                assert_nothing_lost(&phone, &old, &new, &what);
            }
            let tries = phone.journal().map_or(0, |j| j.tries);
            let ended = to_the_end(&phone, &what);
            both(&phone, &what);
            assert!(phone.starts(GBA) && phone.starts(GB), "{what}");
            if tries >= TRIES {
                assert_eq!(ended, Some(Imported::Undone), "{what}");
                assert_eq!(phone.here(), old, "{what}: back to what it was");
                assert_eq!(phone.kept("part"), new, "{what}: what was unpacked is kept as a whole");
            } else {
                assert!(matches!(ended, Some(Imported::Done(_))), "{what}: {ended:?}");
                assert!(new.iter().all(|(n, b)| phone.read(n).as_ref() == Some(b)), "{what}");
            }
        }
    });
}

/// The folder the steps were written down in.
fn phone_root(steps: &[Step]) -> PathBuf {
    let journal = steps.iter().find(|s| s.step == "replace_journal").unwrap();
    journal.path.parent().unwrap().to_path_buf()
}

/// An import that three ends of the process stopped with the first folder aside and the backup's not in yet.
fn three_times_cut() -> (Phone, Files, Files, Rc<RefCell<Storage>>) {
    let (phone, zip) = two();
    let (old, new) = (phone.here(), zip.files.clone());
    let s = storage(&phone);
    let cut = |root: PathBuf| move |_: usize, step: &'static str, path: &Path| {
        if step == "rename" && FOLDERS.iter().any(|f| path.starts_with(root.join(f))) { Does::Ends } else { Does::Nothing }
    };
    let plan = phone.choose(&zip, true);
    assert!(when(&s, cut(phone.dir.to_path_buf()), || commit_import(&phone.dir, plan)).0.is_none());
    for _ in 0..2 {
        assert!(!phone.starts(GBA) && !phone.starts(GB), "a game starts without its saves");
        assert!(phone.game(GBA) != old.iter().filter(|(n, _)| n.contains(GBA)).map(|(n, b)| (n.clone(), b.clone())).collect());
        assert!(when(&s, cut(phone.dir.to_path_buf()), || recover_import(&phone.dir)).0.is_none());
    }
    assert_eq!(phone.journal().unwrap().tries, TRIES);
    (phone, old, new, s)
}

#[test]
fn the_way_back_ends_with_what_the_phone_had() {
    let (phone, old, new, s) = three_times_cut();
    let (ended, steps) = with(&s, NEVER, Fault::End, || recover_import(&phone.dir));
    assert_eq!(ended.unwrap(), Some(Imported::Undone));
    assert!(at(&steps, "is_undo") < at(&steps, "rename"), "the way back is on the disk first");
    assert!(phone.here() == old && phone.kept("part") == new && phone.starts(GBA) && phone.starts(GB));
    assert!(steps.iter().all(|s| s.step != "is_aside"));
    // It is ended at each of its own steps.
    on_threads(steps.len(), |n| {
        let (phone, old, new, s) = three_times_cut();
        with(&s, n, Fault::End, || recover_import(&phone.dir));
        s.borrow_mut().cut(None);
        let what = format!("the way back ends at {:?}", steps[n]);
        for key in [GBA, GB] {
            assert_locked_until_done(&phone, key, &old, &old, &what);
        }
        to_the_end(&phone, &what);
        assert!(phone.here() == old && phone.starts(GBA) && phone.starts(GB), "{what}");
        assert_nothing_lost(&phone, &old, &new, &what);
    });
    // It can't move back: locked through three starts, and nothing is given away or put aside.
    let (phone, old, new, s) = three_times_cut();
    for _ in 0..3 {
        let stuck = |_: usize, step: &'static str, _: &Path| if step == "rename" { Does::Fails(libc::EIO) } else { Does::Nothing };
        let (ended, steps) = when(&s, stuck, || recover_import(&phone.dir));
        assert!(matches!(ended, Some(Some(Imported::Waiting(_)))));
        assert!(steps.iter().all(|s| s.step != "is_done" && s.step != "is_aside"), "a way out without whole saves");
        assert_eq!(phone.journal().unwrap().phase, Phase::Undo);
        assert!(!phone.starts(GBA) && !phone.starts(GB));
        assert_nothing_lost(&phone, &old, &new, "it can't move");
        assert!(phone.below(IMPORT_KEPT).is_empty());
    }
    assert_eq!(recover_import(&phone.dir), Some(Imported::Undone));
    assert!(phone.here() == old && phone.starts(GBA) && phone.starts(GB));
}

/// Between the two moves another program makes a folder at the game's place.
#[test]
fn a_folder_somebody_made_meanwhile_is_no_saves_of_the_import() {
    for (inside, what) in [(Some(b"another program's".as_slice()), "with a file"), (None, "empty")] {
        let (phone, zip) = two();
        let new = zip.files.clone();
        let plan = phone.choose(&zip, true);
        let (root, mut made) = (phone.dir.to_path_buf(), None);
        let does = move |_: usize, step: &'static str, path: &Path| {
            let place = FOLDERS.iter().any(|f| path.starts_with(root.join(f)));
            if step == "rename" && place && made.is_none() {
                fs::create_dir_all(path.join("deep")).unwrap();
                if let Some(bytes) = inside {
                    fs::write(path.join("deep/theirs"), bytes).unwrap();
                }
                made = Some(path.to_path_buf());
            }
            Does::Nothing
        };
        let ended = when(&plugged_in(), does, || commit_import(&phone.dir, plan)).0.unwrap();
        assert!(matches!(ended, Imported::Done(_)), "{what}: {ended:?}");
        assert!(new.iter().all(|(n, b)| phone.read(n).as_ref() == Some(b)), "{what}: the backup's saves are whole");
        let extra = phone.kept("extra");
        assert_eq!(extra.iter().map(|(n, b)| (n.ends_with("/deep/theirs"), b.as_slice())).collect::<Vec<_>>(), inside.map(|b| (true, b)).into_iter().collect::<Vec<_>>(), "{what}");
        assert!(phone.starts(GBA) && phone.starts(GB));
    }
}

/// What nothing explains stays as it is, and the game waits.
#[test]
fn folders_that_nothing_explains_move_nowhere() {
    let (phone, zip) = two();
    let plan = phone.choose(&zip, true);
    let mut n = 0;
    let does = move |_: usize, step: &'static str, _: &Path| {
        n += usize::from(step == "rename");
        if step == "rename" && n == 2 { Does::Ends } else { Does::Nothing }
    };
    when(&plugged_in(), does, || commit_import(&phone.dir, plan));
    fs::remove_dir_all(phone.dir.join(IMPORT_PART)).unwrap();
    let before = phone.all();
    for _ in 0..2 {
        assert!(matches!(recover_import(&phone.dir), Some(Imported::Waiting(_))));
        assert!(phone.all() == before && !phone.starts(GBA));
    }
    // A journal nobody can read locks every game, and no other import begins.
    phone.put(IMPORT_JOURNAL, b"{ half a jour");
    assert!(matches!(recover_import(&phone.dir), Some(Imported::Waiting(_))));
    assert!(!phone.starts(GBA) && !phone.starts(PSP) && phone.all() == before);
    assert!(matches!(commit_import(&phone.dir, ImportPlan::default()), Imported::Refused(_)));
}

/// A version before this one ended in the middle: its journal has neither a phase nor the folders' inodes.
#[test]
fn an_older_versions_import_is_gone_on_with() {
    let folders = [format!("saves/{GBA}"), format!("states/{GBA}"), format!("saves/{GB}"), format!("states/{GB}")];
    for moved in 0..=4 {
        let (phone, zip) = two();
        let (old, new) = (phone.here(), zip.files.clone());
        let plan = phone.choose(&zip, true);
        let journal = serde_json::json!({ "remove": plan.remove, "place": plan.place, "id": 7 });
        phone.put(IMPORT_JOURNAL, journal.to_string().as_bytes());
        for name in &folders[..moved] {
            let (here, aside, part) = (phone.dir.join(name), phone.dir.join(IMPORT_OLD).join(name), phone.dir.join(IMPORT_PART).join(name));
            if here.exists() {
                fs::create_dir_all(aside.parent().unwrap()).unwrap();
                fs::rename(&here, aside).unwrap();
            }
            if part.exists() {
                fs::rename(part, here).unwrap();
            }
        }
        assert!(!phone.starts(GBA) && !phone.starts(GB));
        let ended = recover_import(&phone.dir);
        assert!(matches!(ended, Some(Imported::Done(Some(_)))), "{moved}: {ended:?}");
        assert!(new.iter().all(|(n, b)| phone.read(n).as_ref() == Some(b)) && phone.starts(GBA) && phone.starts(GB));
        assert_nothing_lost(&phone, &old, &new, &format!("{moved} moved"));
        assert_eq!(phone.kept("old").get(&save(GBA, "srm")).map(Vec::as_slice), Some(MINE), "nobody wrote down whose it is");
    }
}

// ---- The end, and who may see it ------------------------------------------------------------------------------------

/// `done` lies there under its name, and the process ended before the folder was synced.
fn seen_but_not_synced() -> (Phone, Rc<RefCell<Storage>>, Files) {
    let (phone, zip) = small();
    let plan = phone.choose(&zip, true);
    let s = storage(&phone);
    let journal = phone.dir.join(IMPORT_JOURNAL);
    let does = move |_: usize, step: &'static str, _: &Path| {
        let done = || serde_json::from_slice::<Journal>(&fs::read(&journal).unwrap_or_default()).is_ok_and(|j| j.phase == Phase::Done);
        if step.starts_with("sync") && done() { Does::Ends } else { Does::Nothing }
    };
    assert!(when(&s, does, || commit_import(&phone.dir, plan)).0.is_none());
    assert_eq!(phone.journal().unwrap().phase, Phase::Done);
    (phone, s, zip.files)
}

#[test]
fn a_visible_done_is_not_yet_done() {
    // The process that starts the game has the disk confirm it itself.
    let (phone, s, _) = seen_but_not_synced();
    let (lock, steps) = with(&s, NEVER, Fault::End, || try_lock_game(&phone.dir, GBA));
    assert!(lock.unwrap().unwrap().is_some());
    for (step, path) in [("sync_file", phone.dir.join(IMPORT_JOURNAL)), ("sync_dir", phone.dir.to_path_buf())] {
        assert!(steps.iter().any(|s| s.step == step && s.path == path && s.errno == 0), "free by a journal nobody synced: {step}");
    }
    // The player deletes the moment that was kept, and the power goes: no earlier journal comes back and asks for it.
    fs::remove_file(phone.dir.join(state(GBA, ".auto.z.kept0"))).unwrap();
    s.borrow_mut().cut(None);
    assert!(phone.journal().is_none_or(|j| j.phase == Phase::Done), "an earlier journal is back");
    to_the_end(&phone, "after the power cut");
    assert!(phone.starts(GBA) && waiting(&phone.dir, GBA).is_none());

    // It can't be confirmed: the game waits until it can.
    for refused in ["sync_file", "sync_dir"] {
        let (phone, s, _) = seen_but_not_synced();
        let no = move |_: usize, step: &'static str, _: &Path| if step == refused { Does::Fails(libc::EIO) } else { Does::Nothing };
        let lock = when(&s, no, || try_lock_game(&phone.dir, GBA)).0.unwrap();
        assert_eq!(lock.err().as_ref().and_then(ImportPending::of), Some(ImportPending::Open), "{refused}");
        assert!(phone.starts(GBA), "{refused}");
    }

    // The process ends anywhere between the last confirmation and the last step.
    let (phone, zip) = small();
    let plan = phone.choose(&zip, true);
    let steps = steps_of(&phone, || _ = commit_import(&phone.dir, plan));
    let done = steps.iter().rposition(|s| s.step == "replace_journal").unwrap();
    for (n, step) in steps.iter().enumerate().skip(done) {
        for power in [false, true] {
            let (phone, zip) = small();
            let plan = phone.choose(&zip, true);
            let s = storage(&phone);
            with(&s, n, Fault::End, || commit_import(&phone.dir, plan));
            if power {
                s.borrow_mut().cut(None);
            }
            to_the_end(&phone, &format!("{step:?}"));
            assert!(phone.starts(GBA) && phone.journal().is_none(), "{step:?}, power {power}");
        }
    }
}

/// An import that ended when it had just written down that it is in `phase`.
fn open_in(phase: Phase) -> Phone {
    if phase == Phase::Undo {
        let (phone, ..) = three_times_cut();
        let s = storage(&phone);
        assert!(when(&s, |_, step, _| if step == "is_undo" { Does::Ends } else { Does::Nothing }, || recover_import(&phone.dir)).0.is_none());
        return phone;
    }
    let (phone, zip) = two();
    let plan = phone.choose(&zip, true);
    let root = phone.dir.join(IMPORT_OLD);
    let does = move |_: usize, step: &'static str, path: &Path| {
        if step == phase_point(phase) {
            Does::Ends
        } else if phase == Phase::Aside && step == "read_dir" && path.starts_with(&root) {
            Does::Fails(libc::EIO)
        } else {
            Does::Nothing
        }
    };
    assert!(when(&plugged_in(), does, || commit_import(&phone.dir, plan)).0.is_none());
    phone
}

/// Ends the test instead of hanging it.
fn in_time<T: Send + 'static>(run: impl FnOnce() -> T + Send + 'static) -> T {
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || _ = tell.send(run()));
    told.recv_timeout(Duration::from_secs(60)).expect("somebody waits for ever")
}

#[test]
fn the_resume_gets_past_its_own_journal() {
    for phase in [Phase::Swap, Phase::Undo, Phase::List, Phase::Carry, Phase::Carried, Phase::Aside] {
        let phone = open_in(phase);
        assert_eq!(phone.journal().unwrap().phase, phase);
        for key in [GBA, GB] {
            let lock = try_lock_game(&phone.dir, key);
            assert_eq!(lock.as_ref().err().and_then(ImportPending::of), Some(ImportPending::Open), "{phase:?}");
            let import = ImportLock::wait(&phone.dir).unwrap();
            assert!(matches!(lock_for_import(&import, key), Ok(Some(_))), "{phase:?}: the import gets no lock past its own journal");
        }
        assert!(try_lock_game(&phone.dir, PSP).unwrap().is_some(), "a game it doesn't name");
        // Two processes go on with it, and starts of the game look at the same moment.
        let data = phone.dir.to_path_buf();
        let ended = in_time(move || {
            let stop = std::sync::atomic::AtomicBool::new(false);
            std::thread::scope(|s| {
                for key in [GBA, GB] {
                    s.spawn({
                        let (data, stop) = (&data, &stop);
                        move || while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                            drop(try_lock_game(data, key));
                            std::thread::yield_now();
                        }
                    });
                }
                let both: Vec<_> = (0..2).map(|_| s.spawn(|| recover_import(&data))).collect();
                let ended: Vec<_> = both.into_iter().map(|t| t.join().unwrap()).collect();
                stop.store(true, std::sync::atomic::Ordering::Relaxed);
                ended
            })
        });
        let done = ended.iter().flatten().filter(|e| matches!(e, Imported::Done(_) | Imported::Undone)).count();
        assert!(done >= 1, "{phase:?}: {ended:?}");
        assert!(phone.journal().is_none() && phone.starts(GBA) && phone.starts(GB), "{phase:?}: {ended:?}");
    }
}

/// The next one gets the import's lock as soon as this one's work is done, also while a program that was started meanwhile
/// has a copy of the open file.
#[test]
#[cfg(target_os = "linux")]
fn the_import_lock_ends_with_the_work() {
    let phone = Phone::new();
    let lock = phone.dir.join(IMPORT_LOCK);
    let held = ImportLock::wait(&phone.dir).unwrap();
    assert!(!crate::testutil::lock_is_free(&lock), "held during the work");
    let inherited = crate::testutil::inherited_copy(&lock);
    drop(held);
    assert!(crate::testutil::lock_is_free(&lock));
    drop(inherited);
}

// ---- What isn't pocket-ui's -----------------------------------------------------------------------------------------

/// Beside a good moment of a PSP game: everything that somebody else may have put there.
fn found(phone: &Phone, round: &str) -> Files {
    let states = format!("states/{PSP}");
    let new = fs::read_dir(phone.dir.join(&states)).ok().into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).find(|n| n.ends_with(".new"));
    assert!(new.is_none(), "the next set starts clean");
    let mut whole = moment("half");
    whole.truncate(whole.len() / 2);
    let theirs = [
        (private(phone, PSP, Kind::New), whole),
        (private(phone, PSP, Kind::Out), Vec::new()),
        (format!("{states}/unknown.{round}"), format!("unknown {round}").into_bytes()),
        (format!("{states}/.pui-empty/rest"), format!("rest {round}").into_bytes()),
        (state(PSP, ".auto.z.held"), format!("no mark of ours {round}").into_bytes()),
        (save(PSP, "srm"), format!("srm {round}").into_bytes()),
        (save(PSP, "rtc"), format!("rtc {round}").into_bytes()),
        (format!("saves/{PSP}/PSP/Cheats/MINE.ini"), format!("cheats {round}").into_bytes()),
        (format!("saves/{PSP}/notes.txt"), format!("notes {round}").into_bytes()),
    ];
    for (name, bytes) in &theirs {
        phone.put(name, bytes);
    }
    let link = phone.dir.join(format!("{states}/link"));
    _ = std::os::unix::fs::symlink(format!("nowhere {round}"), &link);
    // Somebody's note says that both battery saves are the player's.
    for ending in ["srm", "rtc"] {
        let name = save(PSP, ending);
        note_battery(&phone.dir.join(NOTES).join(PSP), &phone.dir.join(&name), &phone.read(&name).unwrap());
    }
    let mut all: Files = theirs.into_iter().collect();
    all.insert(format!("{states}/link"), format!("-> {:?}", Some(PathBuf::from(format!("nowhere {round}")))).into_bytes());
    all
}

fn psp_zip(name: &str) -> Zip {
    zip(&[(&state(PSP, ".auto.z"), &moment(name)), (&save(PSP, "srm"), format!("srm of {name}").as_bytes()), (&save(PSP, "rtc"), format!("rtc of {name}").as_bytes())])
}

#[test]
fn a_found_file_is_never_written_by_an_import() {
    let make = || {
        let phone = Phone::new();
        phone.put(&state(PSP, ".auto.z"), &moment("A"));
        let theirs = found(&phone, "one");
        (phone, theirs)
    };
    let one = |phone: &Phone, theirs: &Files, what: &str| {
        assert!(kept_here(phone, PSP, &moment("A")) || has(&phone.below(IMPORT_KEPT), &moment("A")), "{what}");
        let kept = phone.kept("old");
        for (name, bytes) in theirs {
            assert_eq!(kept.get(name), Some(bytes), "{name}: {what}\n{:?}", kept.keys());
        }
        for ending in ["srm", "rtc"] {
            assert_eq!(phone.read(&save(PSP, ending)), Some(format!("{ending} of first").into_bytes()), "{what}");
        }
    };
    let (phone, theirs) = make();
    let plan = phone.choose(&psp_zip("first"), true);
    let own = Rc::new(RefCell::new(None));
    let (seen, path) = (own.clone(), phone.dir.join(IMPORT_JOURNAL));
    let does = move |_: usize, step: &'static str, _: &Path| {
        if step == "is_list" {
            *seen.borrow_mut() = Some(serde_json::from_slice::<Journal>(&fs::read(&path).unwrap()).unwrap().own_saves);
        }
        Does::Nothing
    };
    let (ended, steps) = when(&plugged_in(), does, || commit_import(&phone.dir, plan));
    assert!(matches!(ended, Some(Imported::Done(Some(_)))), "nothing was put aside: {ended:?}");
    assert_eq!(own.borrow().as_deref(), Some(&[][..]), "no battery save of a PSP game is the player's");
    one(&phone, &theirs, "the first import");
    // The second one, with new files of others under the same names.
    let first = phone.below(IMPORT_KEPT);
    let again = found(&phone, "two");
    assert!(matches!(phone.import(&psp_zip("second")), Imported::Done(Some(_))));
    let all = phone.below(IMPORT_KEPT);
    assert!(first.iter().all(|(n, b)| all.get(n) == Some(b)), "the first import's folder is as it was");
    let second: Files = all.iter().filter(|(n, _)| !first.contains_key(*n)).map(|(n, b)| (n.split_once('/').unwrap().1.to_string(), b.clone())).collect();
    for (name, bytes) in &again {
        assert_eq!(second.get(name), Some(bytes), "{name}: {:?}", second.keys());
    }
    assert!(kept_here(&phone, PSP, &moment("first")));

    // Ended before and after everything that goes, and with nothing that can be removed.
    let gone: Vec<usize> = (at(&steps, "is_carried")..steps.len()).filter(|n| changes(steps[*n].step)).collect();
    on_threads(gone.len(), |n| {
        for fault in [Fault::End, Fault::Once(libc::EIO)] {
            let (phone, theirs) = make();
            let plan = phone.choose(&psp_zip("first"), true);
            let what = format!("{fault:?} at {:?}", steps[gone[n]]);
            with(&plugged_in(), gone[n], fault, || commit_import(&phone.dir, plan));
            to_the_end(&phone, &what);
            if phone.dir.join(IMPORT_OLD).exists() {
                // It couldn't be put away; the next import does.
                let left = phone.below(IMPORT_OLD);
                assert!(theirs.iter().all(|(n, b)| left.get(n) == Some(b)), "{what}");
                assert!(matches!(phone.import(&psp_zip("first")), Imported::Done(_)));
            }
            one(&phone, &theirs, &what);
        }
    });

    // Left by an older version, without a journal: it is put away whole before a new import begins.
    let (phone, _) = make();
    phone.put(&format!("{IMPORT_OLD}/saves/{GB}/Tetris.srm"), b"left over");
    assert!(matches!(phone.import(&psp_zip("first")), Imported::Done(Some(_))));
    assert_eq!(phone.kept("old").get(&save(GB, "srm")).map(Vec::as_slice), Some(&b"left over"[..]));
}

/// A battery save that the player wrote and noted makes way for the backup's, a clock as well. Anything less is no proof.
#[test]
fn only_a_noted_battery_save_makes_way() {
    let zip = |n: &str| zip(&[
        (&save(GBA, "srm"), format!("gba {n}").as_bytes()),
        (&save(GB, "srm"), format!("gb {n}").as_bytes()),
        (&save(GB, "rtc"), format!("clock {n}").as_bytes()),
        (&state(GBA, ".auto.z"), &moment(n)),
    ]);
    let phone = Phone::new();
    phone.put(&state(GBA, ".auto.z"), &moment("A"));
    phone.put(&slot(GBA, 2), &moment("slot"));
    phone.put(&format!("{}.png", slot(GBA, 2)), b"picture");
    for round in ["first", "second"] {
        for name in [save(GBA, "srm"), save(GB, "srm"), save(GB, "rtc")] {
            phone.plays(&name, format!("played before the {round}: {name}").as_bytes());
        }
        assert_eq!(phone.import(&zip(round)), Imported::Done(None), "{round}");
        assert_eq!(phone.read(&save(GB, "rtc")), Some(format!("clock {round}").into_bytes()));
        assert!(!phone.dir.join(IMPORT_OLD).exists() && phone.below(IMPORT_KEPT).is_empty(), "{round}: {:?}", phone.all().keys());
    }

    let note = |phone: &Phone| phone.dir.join(NOTES).join(GBA);
    let doubts: [Meanwhile; 6] = [
        ("no note", |p| fs::remove_file(p.dir.join(NOTES).join(GBA)).unwrap()),
        ("a note nobody can read", |p| fs::write(p.dir.join(NOTES).join(GBA), b"{ half").unwrap()),
        ("a note of the clock", |p| {
            let mut all = read_notes(&p.dir.join(NOTES).join(GBA));
            all.get_mut("Zelda.srm").unwrap().kind = "RTC".into();
            fs::write(p.dir.join(NOTES).join(GBA), serde_json::to_vec(&all).unwrap()).unwrap();
        }),
        ("a note of other bytes", |p| note_battery(&p.dir.join(NOTES).join(GBA), &p.dir.join(save(GBA, "srm")), b"What the player saved here")),
        ("another program's bytes, as long and as old", |p| {
            let path = p.dir.join(save(GBA, "srm"));
            let time = fs::metadata(&path).unwrap().modified().unwrap();
            fs::write(&path, b"what somebody else put her").unwrap();
            fs::File::options().write(true).open(path).unwrap().set_modified(time).unwrap();
        }),
        ("a name the player doesn't make", |p| {
            for n in ["Zelda (1).srm", "zelda.srm"] {
                p.plays(&format!("saves/{GBA}/{n}"), MINE);
            }
            fs::remove_file(p.dir.join(save(GBA, "srm"))).unwrap();
        }),
    ];
    for (what, doubt) in doubts {
        let phone = Phone::new();
        phone.plays(&save(GBA, "srm"), MINE);
        assert!(note(&phone).exists());
        doubt(&phone);
        let theirs = phone.game(GBA);
        let ended = phone.import(&zip("first"));
        assert!(matches!(ended, Imported::Done(Some(_))), "{what}: {ended:?}");
        assert!(theirs.iter().all(|(n, b)| phone.kept("old").get(n) == Some(b)), "{what}: {:?}", phone.all().keys());
    }
    // One that the backup doesn't bring isn't replaced by anything.
    let phone = Phone::new();
    phone.plays(&save(GBA, "srm"), MINE);
    assert!(matches!(phone.import(&super::tests::zip(&[(&state(GBA, ".auto.z"), &moment("N"))])), Imported::Done(Some(_))));
    assert_eq!(phone.kept("old").get(&save(GBA, "srm")).map(Vec::as_slice), Some(MINE));
}

/// The backup has nothing of a game's moments, only its battery save: the phone's moments get a folder of their own there.
#[test]
fn moments_the_backup_has_no_folder_for_are_kept_in_the_game() {
    let make = || {
        let phone = Phone::new();
        phone.put(&state(GBA, ".auto.z"), &moment("A"));
        phone.put(&slot(GBA, 0), &moment("slot"));
        phone.plays(&save(GBA, "srm"), MINE);
        phone
    };
    let zip = zip(&[(&save(GBA, "srm"), THEIRS)]);
    let phone = make();
    let old = phone.here();
    let plan = phone.choose(&zip, true);
    let steps = steps_of(&phone, || assert_eq!(commit_import(&phone.dir, plan), Imported::Done(None)));
    assert!(kept_here(&phone, GBA, &moment("A")) && !phone.dir.join(slot(GBA, 0)).exists(), "{:?}", phone.all().keys());
    on_threads(steps.len(), |n| {
        for fault in [Fault::End, Fault::Once(libc::EIO)] {
            if fault != Fault::End && !fails(steps[n].step) {
                continue;
            }
            let (phone, what) = (make(), format!("{fault:?} at {:?}", steps[n]));
            let plan = phone.choose(&zip, true);
            let s = storage(&phone);
            with(&s, n, fault, || commit_import(&phone.dir, plan));
            s.borrow_mut().cut(None);
            assert_locked_until_done(&phone, GBA, &old, &zip.files, &what);
            to_the_end(&phone, &what);
            assert!(phone.starts(GBA), "{what}");
            assert_whole(&phone, GBA, &old, &zip.files, &what);
            assert_kept(&phone, GBA, &old, "A", &what);
        }
    });
}

/// Fonts that PPSSPP installed into the PSP's own NAND are in no backup. The game keeps them when its saves are replaced,
/// wherever the import is cut or refused, also when the backup brings only moments or the phone has nothing but them.
#[test]
fn a_psp_game_keeps_its_nand_when_its_saves_are_replaced() {
    let font = format!("saves/{PSP}/PSP/NAND/flash0/font/ltn0.pgf");
    let data = format!("saves/{PSP}/PSP/SAVEDATA/ULUS10041/DATA.BIN");
    let only_state = || zip(&[(&state(PSP, ".auto.z"), &moment("N"))]);
    let whole = || zip(&[(&state(PSP, ".auto.z"), &moment("N")), (&data, THEIRS)]);
    for (what, zip, played) in [("saves and moments", whole(), true), ("moments only", only_state(), true), ("no saves here", whole(), false)] {
        let make = || {
            let phone = Phone::new();
            phone.put(&font, b"a font from a disc");
            if played {
                phone.put(&data, MINE);
                phone.put(&state(PSP, ".auto.z"), &moment("A"));
            }
            phone
        };
        let phone = make();
        let backup = read_backup(&phone.dir, Some(&zip.manifest), &names(&zip.files), &games()).unwrap();
        assert_eq!(backup.here(), usize::from(played), "{what}: fonts alone are nothing to ask about");
        let plan = phone.choose(&zip, played);
        let steps = steps_of(&phone, || assert!(matches!(commit_import(&phone.dir, plan), Imported::Done(_)), "{what}"));
        assert_eq!(phone.read(&font).as_deref(), Some(&b"a font from a disc"[..]), "{what}");
        assert_eq!(phone.read(&data), zip.files.get(&data).cloned(), "{what}");
        on_threads(steps.len(), |n| {
            for fault in [Fault::End, Fault::Once(libc::EIO)] {
                if fault != Fault::End && !fails(steps[n].step) {
                    continue;
                }
                let (phone, at) = (make(), format!("{what}: {fault:?} at {:?}", steps[n]));
                let plan = phone.choose(&zip, played);
                let s = storage(&phone);
                with(&s, n, fault, || commit_import(&phone.dir, plan));
                s.borrow_mut().cut(None);
                let begun = phone.dir.join(IMPORT_JOURNAL).exists();
                to_the_end(&phone, &at);
                assert_eq!(phone.read(&font).as_deref(), Some(&b"a font from a disc"[..]), "{at}\n{:?}", phone.all().keys());
                assert!(phone.starts(PSP), "{at}");
                let save = phone.read(&data);
                // Before the journal stands, the import hasn't begun: the game is as it was, which may be without a save.
                let before = played.then_some(MINE);
                assert!(save == zip.files.get(&data).cloned() || (!begun && save.as_deref() == before), "{at}: {save:?}");
            }
        });
    }
}

/// The storage refuses several times in a row, before the NAND moved or while it does: three failures end the carrying, and
/// also then the game is locked until its fonts are back in it.
#[test]
fn a_nand_that_cannot_move_keeps_its_game_locked() {
    let font = format!("saves/{PSP}/PSP/NAND/flash0/font/ltn0.pgf");
    let data = format!("saves/{PSP}/PSP/SAVEDATA/ULUS10041/DATA.BIN");
    let (whole, moments) = (zip(&[(&state(PSP, ".auto.z"), &moment("N")), (&data, THEIRS)]), zip(&[(&state(PSP, ".auto.z"), &moment("N"))]));
    let (mut locked, mut ended) = (0, 0);
    for zip in [&whole, &moments] {
        // Reading the old folder, the move itself, and making it last.
        for (step, below) in [("read_dir", "import.old/saves"), ("rename", "PSP/NAND"), ("sync_dir", "/PSP")] {
            for times in 1..=5 {
                let phone = Phone::new();
                phone.put(&font, b"a font from a disc");
                phone.put(&data, MINE);
                let what = format!("{} files, {step} at {below}, {times} times", zip.files.len());
                let plan = phone.choose(zip, true);
                let s = storage(&phone);
                let (mut armed, mut left) = (false, times);
                let does = move |_: usize, this: &'static str, path: &Path| {
                    armed |= this == "is_list";
                    if armed && left > 0 && this == step && path.to_str().unwrap().contains(below) {
                        left -= 1;
                        return Does::Fails(libc::EIO);
                    }
                    Does::Nothing
                };
                when(&s, does, || commit_import(&phone.dir, plan));
                s.borrow_mut().cut(None);
                let there = |phone: &Phone| phone.read(&font).as_deref() == Some(&b"a font from a disc"[..]);
                if phone.starts(PSP) {
                    ended += 1;
                    assert!(there(&phone), "{what}: free without its fonts: {:?}", phone.all().keys());
                } else {
                    locked += 1;
                }
                to_the_end(&phone, &what);
                assert!(phone.starts(PSP) && there(&phone), "{what}: {:?}", phone.all().keys());
            }
        }
    }
    assert!(locked > 0 && ended > 0, "{locked} locked, {ended} ended");
}
