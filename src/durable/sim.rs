//! Tests: a memory card that forgets. The code under test works on a real folder; this keeps beside it what of that would
//! be on the card if the power went now, following the syncs `durable` makes. Then the test cuts the power at a step,
//! writes out what is left and starts again from there.
//!
//! Two habits of real cards are in it. After a failed `fsync` the kernel takes the pages for clean, so the next one succeeds
//! without having written them, a file's as well as a folder's. And FAT as in Linux 4.9 flushes the card first and writes the allocation table after, so
//! new clusters are only reachable once another flush has followed.

use crate::fsutil::dirfd::DirFd;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Write,
    SyncFile,
    SyncDir,
    /// A name made, renamed or removed.
    Name,
    /// Asking what a name stands for.
    Look,
}

pub enum Fault {
    Errno(i32),
    /// Only so many bytes go through.
    Short(usize),
}

/// What reaches the card of what no sync has confirmed.
#[derive(Clone, Copy, Debug)]
pub enum Loss {
    /// Only the program stopped: everything is as the page cache has it.
    Nothing,
    /// All of it is gone.
    All,
    /// Any part of it, in any order.
    Some(u64),
}

#[derive(Clone, Copy, PartialEq)]
enum Byte {
    Clean,
    Dirty,
    /// A sync failed over it: in memory only, and no later sync writes it.
    Lost,
}

#[derive(Default)]
struct FileState {
    name: String,
    card: Vec<u8>,
    bytes: Vec<Byte>,
    /// Clusters the table on the card knows, and those of the last sync (written, not flushed).
    chain: usize,
    table: usize,
}

#[derive(Default)]
struct DirState {
    card: BTreeMap<String, u64>,
    last: BTreeMap<String, u64>,
    /// What a failed sync was to write: in memory only until the name changes again. None: the name is gone.
    lost: BTreeMap<String, Option<u64>>,
}

type Rule = Box<dyn FnMut(Op, &str) -> Option<Fault>>;

pub struct Card {
    root: PathBuf,
    /// FAT, flushed in the order of Linux 4.9.
    pub fat: bool,
    pub cluster: usize,
    pub folders_sync: bool,
    pub kernel: String,
    /// Steps taken so far; the power goes at step `cut_at`, before it does anything.
    pub steps: usize,
    pub cut_at: Option<usize>,
    pub off: bool,
    pub rule: Option<Rule>,
    pub unreadable: BTreeSet<String>,
    ids: HashMap<u64, u64>,
    next_id: u64,
    files: HashMap<u64, FileState>,
    dirs: HashMap<u64, DirState>,
    naming: String,
}

thread_local! {
    static CARD: RefCell<Option<Card>> = const { RefCell::new(None) };
    static CHECKING: Cell<bool> = const { Cell::new(false) };
}

/// From here on `root` is a card, and all that is in it is on it. For this thread.
pub fn insert(root: &Path, setup: impl FnOnce(&mut Card)) {
    let mut card = Card {
        root: root.to_path_buf(),
        fat: false,
        cluster: 512,
        folders_sync: true,
        kernel: "6.6.0".into(),
        steps: 0,
        cut_at: None,
        off: false,
        rule: None,
        unreadable: BTreeSet::new(),
        ids: HashMap::new(),
        next_id: 0,
        files: HashMap::new(),
        dirs: HashMap::new(),
        naming: String::new(),
    };
    card.learn(root);
    setup(&mut card);
    CARD.with(|c| *c.borrow_mut() = Some(card));
}

/// The card with what it remembers, out of its slot: `durable` works on plain files again.
pub fn eject() -> Card {
    CARD.with(|c| c.borrow_mut().take()).expect("a card was inserted")
}

pub fn with<R>(f: impl FnOnce(&mut Card) -> R) -> R {
    CARD.with(|c| f(c.borrow_mut().as_mut().expect("a card was inserted")))
}

fn eio() -> io::Error {
    io::Error::from_raw_os_error(libc::EIO)
}

fn inode(fd: libc::c_int) -> u64 {
    // SAFETY: a zeroed stat filled in by fstat on an open descriptor.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    assert_eq!(unsafe { libc::fstat(fd, &mut st) }, 0);
    st.st_ino
}

fn real_path(fd: libc::c_int) -> PathBuf {
    std::fs::read_link(format!("/proc/self/fd/{fd}")).expect("an open folder")
}

impl Card {
    fn new_id(&mut self, ino: u64) -> u64 {
        self.next_id += 1;
        self.ids.insert(ino, self.next_id);
        self.next_id
    }

    /// Something the simulator has not seen being made: it counts as on the card.
    fn learn(&mut self, path: &Path) -> u64 {
        let meta = std::fs::symlink_metadata(path).unwrap();
        let known = self.ids.get(&meta.ino()).copied();
        if let Some(id) = known.filter(|id| if meta.is_dir() { self.dirs.contains_key(id) } else { self.files.contains_key(id) }) {
            return id;
        }
        let id = self.new_id(meta.ino());
        if meta.is_dir() {
            let card: BTreeMap<String, u64> = list(path).into_iter().map(|name| (name.clone(), self.learn(&path.join(name)))).collect();
            self.dirs.insert(id, DirState { last: card.clone(), card, ..Default::default() });
        } else {
            let card = std::fs::read(path).unwrap();
            let chain = card.len().div_ceil(self.cluster);
            let name = path.file_name().unwrap().to_str().unwrap().to_string();
            self.files.insert(id, FileState { name, bytes: vec![Byte::Clean; card.len()], card, chain, table: chain });
        }
        id
    }

    fn step(&mut self, op: Op, name: &str) -> io::Result<Option<usize>> {
        if self.cut_at == Some(self.steps) {
            self.off = true;
        }
        self.steps += 1;
        if self.off {
            return Err(io::Error::from_raw_os_error(libc::ENODEV));
        }
        match self.rule.as_mut().and_then(|r| r(op, name)) {
            None => Ok(None),
            Some(Fault::Short(n)) => Ok(Some(n)),
            Some(Fault::Errno(e)) => Err(io::Error::from_raw_os_error(e)),
        }
    }

    fn file(&mut self, fd: libc::c_int) -> u64 {
        match self.ids.get(&inode(fd)) {
            Some(id) if self.files.contains_key(id) => *id,
            _ => self.learn(&real_path(fd)),
        }
    }

    fn dir(&mut self, fd: libc::c_int) -> u64 {
        match self.ids.get(&inode(fd)) {
            Some(id) if self.dirs.contains_key(id) => *id,
            _ => self.learn(&real_path(fd)),
        }
    }

    /// Folders above the card are none of its business.
    fn holds(&self, path: &Path) -> bool {
        path.starts_with(std::fs::canonicalize(&self.root).unwrap())
    }

    fn listing(&mut self, path: &Path) -> BTreeMap<String, u64> {
        list(path).into_iter().map(|name| (name.clone(), self.learn(&path.join(name)))).collect()
    }

    /// What is left after the power went (`Loss`), written out under `to`.
    pub fn after(&mut self, loss: Loss, to: &Path) {
        if let Loss::Nothing = loss {
            return copy_tree(&self.root, to);
        }
        let mut now = HashMap::new();
        let root = self.root.clone();
        let id = self.learn(&root);
        self.locate(&root, &mut now);
        let mut dice = Dice(if let Loss::Some(seed) = loss { Some(seed) } else { None });
        self.write_dir(id, to, &now, &mut dice);
    }

    fn locate(&mut self, path: &Path, now: &mut HashMap<u64, PathBuf>) {
        let id = self.learn(path);
        now.insert(id, path.to_path_buf());
        if path.is_dir() {
            for name in list(path) {
                self.locate(&path.join(name), now);
            }
        }
    }

    fn write_dir(&mut self, id: u64, to: &Path, now: &HashMap<u64, PathBuf>, dice: &mut Dice) {
        std::fs::create_dir_all(to).unwrap();
        let card = self.dirs[&id].card.clone();
        let current = now.get(&id).cloned().map_or_else(|| card.clone(), |p| self.listing(&p));
        let names: BTreeSet<&String> = card.keys().chain(current.keys()).collect();
        for name in names {
            let child = match (card.get(name), current.get(name)) {
                (Some(a), Some(b)) if a == b => Some(*a),
                (was, is) => {
                    // On FAT a name can also be neither the old nor the new.
                    if self.fat && dice.one_in(4) {
                        None
                    } else if dice.one_in(2) {
                        is.copied()
                    } else {
                        was.copied()
                    }
                }
            };
            let Some(child) = child else { continue };
            if self.dirs.contains_key(&child) {
                self.write_dir(child, &to.join(name), now, dice);
            } else {
                let bytes = self.file_after(child, now.get(&child), dice);
                std::fs::write(to.join(name), bytes).unwrap();
            }
        }
    }

    fn file_after(&self, id: u64, now: Option<&PathBuf>, dice: &mut Dice) -> Vec<u8> {
        let f = &self.files[&id];
        let mut out = f.card.clone();
        let Some(now) = now.map(|p| std::fs::read(p).unwrap()) else { return out };
        if !dice.one_in(2) || !f.bytes.contains(&Byte::Dirty) {
            return out;
        }
        let whole = dice.one_in(2);
        let grown = now.len().saturating_sub(out.len());
        out.resize(out.len() + if whole { grown } else { dice.below(grown + 1) }, 0);
        for from in (0..out.len()).step_by(64) {
            if whole || dice.one_in(2) {
                for i in from..out.len().min(from + 64) {
                    if f.bytes.get(i) == Some(&Byte::Dirty) {
                        out[i] = now[i];
                    }
                }
            }
        }
        out
    }
}

/// None: always the least that is certain.
struct Dice(Option<u64>);

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        let Some(s) = &mut self.0 else { return usize::MAX };
        *s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((*s >> 33) as usize) % n
    }

    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }
}

fn list(path: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(path).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

pub fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for name in list(from) {
        let (a, b) = (from.join(&name), to.join(&name));
        if a.is_dir() {
            copy_tree(&a, &b);
        } else {
            std::fs::copy(a, b).unwrap();
        }
    }
}

/// Runs `act` on copies of `start`, the power going at every step in turn, and hands `check` what each cut left on the
/// card: nothing unconfirmed, everything, and a few mixtures. The last run has no cut (`cut` is None).
pub fn every_cut(start: &Path, setup: impl Fn(&mut Card), act: impl Fn(&Path), mut check: impl FnMut(&Path, Option<usize>, Loss)) {
    for step in 0.. {
        let d = crate::testutil::TestDir::new("card");
        let work = d.join("work");
        copy_tree(start, &work);
        insert(&work, |c| {
            setup(c);
            c.cut_at = Some(step);
        });
        act(&work);
        let mut card = eject();
        let cut = card.off.then_some(step);
        for (i, loss) in [Loss::Nothing, Loss::All, Loss::Some(step as u64 * 3 + 1), Loss::Some(step as u64 * 3 + 2), Loss::Some(step as u64 * 3 + 3)].into_iter().enumerate() {
            let left = d.join(format!("left{i}"));
            card.after(loss, &left);
            // No power goes any more: what `check` syncs needs no real card.
            CHECKING.set(true);
            check(&left, cut, loss);
            CHECKING.set(false);
        }
        if cut.is_none() {
            return;
        }
    }
}

// ---- called by `durable` ----

fn on<R>(f: impl FnOnce(&mut Card) -> R) -> Option<R> {
    CARD.with(|c| c.borrow_mut().as_mut().map(f))
}

pub fn is_fat() -> Option<bool> {
    on(|c| c.fat)
}

pub fn kernel() -> Option<String> {
    on(|c| c.kernel.clone())
}

/// The start of the system the card is in; another one once it is out and `every_cut` checks what is left.
pub fn boot() -> Option<String> {
    on(|_| "card".to_string())
}

pub fn unreadable(name: &str) -> bool {
    on(|c| c.unreadable.contains(name)).unwrap_or(false)
}

pub fn look(path: &Path) -> io::Result<()> {
    on(|c| c.step(Op::Look, &path.file_name().unwrap().to_string_lossy()).map(|_| ())).unwrap_or(Ok(()))
}

/// A name in `dir` is about to change.
pub fn entry(dir: &DirFd, name: &str) -> io::Result<()> {
    on(|c| {
        c.dir(dir.as_raw_fd());
        c.naming = name.to_string();
        c.step(Op::Name, name).map(|_| ())
    })
    .unwrap_or(Ok(()))
}

pub fn created(file: &File) {
    on(|c| {
        let id = c.new_id(inode(file.as_raw_fd()));
        let name = c.naming.clone();
        c.files.insert(id, FileState { name, ..Default::default() });
    });
}

pub fn made_dir(dir: &DirFd) {
    on(|c| {
        let id = c.new_id(inode(dir.as_raw_fd()));
        c.dirs.insert(id, DirState::default());
    });
}

pub fn write(file: &File, bytes: &[u8], at: u64) -> io::Result<()> {
    on(|c| {
        let id = c.file(file.as_raw_fd());
        let name = c.files[&id].name.clone();
        let short = c.step(Op::Write, &name)?;
        let n = short.unwrap_or(bytes.len()).min(bytes.len());
        let (from, to) = (at as usize, at as usize + n);
        let f = c.files.get_mut(&id).unwrap();
        if f.bytes.len() < to {
            f.bytes.resize(to, Byte::Dirty);
        }
        f.bytes[from..to].fill(Byte::Dirty);
        match short {
            None => Ok(()),
            Some(_) => {
                file.write_all_at(&bytes[..n], at)?;
                Err(super::short_write())
            }
        }
    })
    .unwrap_or(Ok(()))
}

fn sync_on(f: impl FnOnce(&mut Card) -> io::Result<()>) -> Option<io::Result<()>> {
    on(f).or_else(|| CHECKING.get().then_some(Ok(())))
}

/// None: no card is inserted, the real call is due.
pub fn fsync(fd: libc::c_int) -> Option<io::Result<()>> {
    sync_on(|c| {
        let id = c.file(fd);
        let name = c.files[&id].name.clone();
        let result = c.step(Op::SyncFile, &name);
        let (fat, off, cluster) = (c.fat, c.off, c.cluster);
        let f = c.files.get_mut(&id).unwrap();
        if let Err(e) = result {
            if !off {
                f.bytes.iter_mut().filter(|b| **b == Byte::Dirty).for_each(|b| *b = Byte::Lost);
            }
            return Err(e);
        }
        let now = std::fs::read(format!("/proc/self/fd/{fd}")).map_err(|_| eio())?;
        let clusters = now.len().div_ceil(cluster);
        // This flush carries the table the last sync wrote; its own table is written after it.
        f.chain = if fat { f.chain.max(f.table) } else { clusters };
        f.table = clusters;
        f.bytes.resize(now.len(), Byte::Dirty);
        // Written bytes are in their clusters even while the table doesn't reach them yet.
        let mut whole = f.card.clone();
        whole.resize(now.len(), 0);
        for (i, b) in f.bytes.iter_mut().enumerate() {
            if *b == Byte::Dirty {
                whole[i] = now[i];
                if i < f.chain * cluster {
                    *b = Byte::Clean;
                }
            }
        }
        whole.truncate(f.chain * cluster);
        f.card = whole;
        Ok(())
    })
}

pub fn fsync_dir(fd: libc::c_int) -> Option<io::Result<()>> {
    sync_on(|c| {
        let path = real_path(fd);
        if !c.holds(&path) {
            return Ok(());
        }
        let id = c.dir(fd);
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if !c.folders_sync {
            return Err(io::Error::from_raw_os_error(libc::EINVAL));
        }
        let result = c.step(Op::SyncDir, &name);
        if c.off {
            return result.map(|_| ());
        }
        let now = c.listing(&path);
        let fat = c.fat;
        let d = c.dirs.get_mut(&id).unwrap();
        let names: BTreeSet<String> = d.card.keys().chain(now.keys()).cloned().collect();
        if let Err(e) = result {
            let changed = names.into_iter().filter(|n| d.card.get(n) != now.get(n));
            d.lost.extend(changed.map(|n| (n.clone(), now.get(&n).copied())));
            return Err(e);
        }
        d.lost.retain(|name, state| *state == now.get(name).copied());
        // A name that needed room in the folder is there after the flush that follows.
        let there = |name: &String| !fat || d.card.contains_key(name) || d.last.contains_key(name);
        let state = |name: &String| if d.lost.contains_key(name) { d.card.get(name) } else { now.get(name).filter(|_| there(name)) };
        let card = names.iter().filter_map(|n| Some((n.clone(), *state(n)?))).collect();
        d.card = card;
        d.last = now;
        Ok(())
    })
}

/// The whole card, as a kernel does it that says nothing of what failed.
pub fn syncfs(fd: libc::c_int) -> Option<io::Result<()>> {
    sync_on(|c| {
        c.step(Op::SyncDir, "syncfs")?;
        let id = c.dir(fd);
        let now = c.listing(&real_path(fd));
        c.dirs.get_mut(&id).unwrap().card = now;
        Ok(())
    })
}
