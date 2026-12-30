//! PPSSPP's system files (`compat.ini`, the dialogs' atlas, fonts, shaders, languages) in `<system dir>/PPSSPP`, where the
//! libretro core reads them. Every core version comes with a set of its own, and the player may have changed any file there.
//!
//! One rule decides whose a file is: its **whole** content is one that shipped under **this very path**
//! (`assets/data/ppsspp-system-hashes.tsv`, made by `scripts/ppsspp/system-hashes.py`). Such a file is replaced by the set's,
//! forwards and backwards. Everything else is the player's: another font, an emptied or shortened file, a link, a folder.
//! Files that no set names are never looked at, and nothing is ever deleted because a set lacks it.
//!
//! A name is never written over. The old file moves aside, is read again under that name (what was moved is what counts, not
//! what was read before), and goes only once the new one is in place. A start after a power cut puts back what still lies
//! aside. [`MARKER`] says which set the folder holds, so that an ordinary start costs a `stat` per file.
//!
//! `super::fsutil`: the Android player includes this file as a module of its own, beside `pocket_ui::fsutil`.

use super::fsutil::dirfd::{DirFd, EntryKind, FileId, PublishNoReplace};
use super::fsutil::{flush_all, sha256_hex};
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::OnceLock;

/// The folder in the core's system directory.
pub const FOLDER: &str = "PPSSPP";
/// Which set the folder holds: written last, removed before the first change.
pub const MARKER: &str = ".pocket-ui-system";
/// Without these the dialogs stay empty or games run with the wrong workarounds.
pub const REQUIRED: [&str; 5] = ["compat.ini", "ppge_atlas.zim", "ppge_atlas.meta", "flash0/font/ltn0.pgf", "lang/en_US.ini"];

const PART: &str = ".pocket-ui-part";
const ASIDE: &str = ".pocket-ui-old-";
const MARKER_MAX: usize = 128;
/// Folders below the set's own (`flash0/font` is two).
const DEPTH: u8 = 4;

static TABLE: &str = include_str!("../assets/data/ppsspp-system-hashes.tsv");

/// Whether `sha256` is a file that shipped as `rel` (`flash0/font/ltn0.pgf`).
pub fn shipped(rel: &str, sha256: &str) -> bool {
    static KNOWN: OnceLock<HashMap<&'static str, Vec<&'static str>>> = OnceLock::new();
    let known = KNOWN.get_or_init(|| {
        let mut all: HashMap<_, Vec<_>> = HashMap::new();
        for line in TABLE.lines().filter(|l| !l.starts_with('#')) {
            let mut cells = line.split('\t');
            if let (Some(path), Some(sha)) = (cells.next(), cells.next()) {
                all.entry(path).or_default().push(sha);
            }
        }
        all
    });
    known.get(rel).is_some_and(|all| all.contains(&sha256))
}

/// What a set may do to the folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Files that are missing come, files of another set make way.
    Update,
    /// Only what is missing comes: the core is one the player chose, and its files may be of any version.
    Fill,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub added: usize,
    pub replaced: usize,
    /// The player's own under a name of the set. They stay.
    pub kept: Vec<String>,
    /// Not in place now; the next start tries again.
    pub failed: Vec<String>,
    /// Of [`REQUIRED`], what isn't there or is empty.
    pub missing: Vec<String>,
}

impl Report {
    pub fn copied(&self) -> usize {
        self.added + self.replaced
    }
}

/// Names the set in `src` by its files' names, sizes and times, without reading them.
pub fn set_id(src: &Path) -> String {
    use std::os::unix::fs::MetadataExt;
    fn list(dir: &Path, rel: &str, depth: u8, out: &mut Vec<String>) {
        for (name, path, meta) in source_entries(dir) {
            let rel = join(rel, &name);
            if meta.is_dir() && depth > 0 {
                list(&path, &rel, depth - 1, out);
            } else if meta.is_file() {
                out.push(format!("{rel}\t{}\t{}", meta.len(), meta.mtime()));
            }
        }
    }
    let mut all = Vec::new();
    list(src, "", DEPTH, &mut all);
    all.sort();
    sha256_hex(all.join("\n").as_bytes())
}

/// Whether the folder holds the set `id` and none of [`REQUIRED`] is gone.
pub fn holds(system: &Path, id: &str) -> bool {
    let Ok(dir) = DirFd::open_root_no_follow(system).and_then(|d| d.open_subdir(OsStr::new(FOLDER))) else { return false };
    marker(&dir).as_deref() == Some(id) && missing(&dir).is_empty()
}

/// Of [`REQUIRED`], what `<system>/PPSSPP` lacks or has empty.
pub fn missing_in(system: &Path) -> Vec<String> {
    let dir = DirFd::open_root_no_follow(system).and_then(|d| d.open_subdir(OsStr::new(FOLDER)));
    dir.map_or_else(|_| REQUIRED.map(String::from).to_vec(), |d| missing(&d))
}

/// Of [`REQUIRED`], what `<system>/PPSSPP` has nothing at all for. Only this may keep a game from starting: an empty file, a
/// link or a folder under such a name is the player's, whatever comes of it.
pub fn gone_in(system: &Path) -> Vec<String> {
    let dir = system.join(FOLDER);
    let gone = |rel: &str| matches!(std::fs::symlink_metadata(dir.join(rel)), Err(e) if e.kind() == io::ErrorKind::NotFound);
    REQUIRED.iter().filter(|rel| gone(rel)).map(|rel| rel.to_string()).collect()
}

/// Brings `<system>/PPSSPP` to the set in `src`. `id` names the set ([`set_id`], or what the caller knows it by). Never fails
/// as a whole: a game starts with what is there, and [`Report`] says what that lacks.
pub fn install(src: &Path, system: &Path, id: &str, mode: Mode) -> Report {
    install_known(src, system, id, mode, &shipped)
}

fn install_known(src: &Path, system: &Path, id: &str, mode: Mode, known: &dyn Fn(&str, &str) -> bool) -> Report {
    let mut run = Run { known, mode, same_set: false, report: Report::default(), jobs: Vec::new(), marker_gone: false };
    if !src.is_dir() {
        // Nothing to bring, and nothing is made. What the folder lacks is said all the same.
        run.report.missing = missing_in(system);
        return run.report;
    }
    // Neither the system folder nor PPSSPP itself may be a link: the set would land wherever it points.
    let root = std::fs::create_dir_all(system)
        .and_then(|()| DirFd::open_root_no_follow(system))
        .and_then(|d| d.ensure_rel_dir(Path::new(FOLDER)));
    let root = match root {
        Ok((dir, _)) => Rc::new(dir),
        Err(e) => {
            eprintln!("ppsspp files: {}/{FOLDER} is not used: {e}", system.display());
            run.report.failed.push(FOLDER.into());
            run.report.missing = REQUIRED.map(String::from).to_vec();
            return run.report;
        }
    };
    let before = marker(&root);
    run.same_set = before.as_deref() == Some(id);
    run.look_over(src, &root, "", DEPTH);
    if !run.jobs.is_empty() {
        // From here on the folder is of no set until all of it is in place.
        if !run.same_set || mode == Mode::Fill {
            run.drop_marker(&root);
        }
        // One flush for all of them: a file under its final name is whole after a power cut.
        flush_all();
        run.publish();
    }
    if mode == Mode::Update && run.report.failed.is_empty() && (!run.same_set || run.marker_gone) {
        run.set_marker(&root, id);
    }
    run.report.missing = missing(&root);
    run.report
}

/// A name of the set that has to come, waiting under a temporary one.
struct Job {
    dir: Rc<DirFd>,
    rel: String,
    name: OsString,
    part: String,
    /// A file of another set lies there.
    replaces: bool,
}

struct Run<'a> {
    known: &'a dyn Fn(&str, &str) -> bool,
    mode: Mode,
    /// The marker already names this set: only gaps and files of another size are looked into.
    same_set: bool,
    report: Report,
    jobs: Vec<Job>,
    marker_gone: bool,
}

enum There {
    Nothing,
    File(std::fs::File, FileId),
    /// A link, a folder, anything that can't be read.
    Other,
}

fn there(dir: &DirFd, name: &OsStr) -> There {
    match dir.open_file_read(name) {
        Ok((file, id)) => There::File(file, id),
        Err(e) if e.kind() == io::ErrorKind::NotFound => There::Nothing,
        Err(_) => There::Other,
    }
}

fn read_all(file: &mut std::fs::File) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// A file of the set, whole. It is read once: what is judged is what gets written.
fn source(path: &Path) -> io::Result<Vec<u8>> {
    let mut file = std::fs::File::open(path)?;
    let (size, bytes) = (file.metadata()?.len(), read_all(&mut file)?);
    if bytes.len() as u64 == size { Ok(bytes) } else { Err(io::Error::other("the file changed while it was read")) }
}

fn join(rel: &str, name: &str) -> String {
    if rel.is_empty() { name.to_string() } else { format!("{rel}/{name}") }
}

/// The set's entries. A link counts as what it points at if that is part of the set or of the read-only system
/// (ROCKNIX links fonts), and not at all otherwise.
fn source_entries(dir: &Path) -> Vec<(String, PathBuf, std::fs::Metadata)> {
    let Ok(read) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut all: Vec<_> = read
        .flatten()
        .filter_map(|e| {
            let (name, path) = (e.file_name().to_str()?.to_string(), e.path());
            if e.file_type().ok()?.is_symlink() {
                let (to, set) = (std::fs::canonicalize(&path).ok()?, std::fs::canonicalize(dir).ok()?);
                if !to.starts_with(set) && !to.starts_with("/usr") {
                    return None;
                }
            }
            let meta = std::fs::metadata(&path).ok()?;
            Some((name, path, meta))
        })
        .collect();
    all.sort_by(|a, b| a.0.cmp(&b.0));
    all
}

fn marker(dir: &DirFd) -> Option<String> {
    let bytes = dir.read_file_bounded(OsStr::new(MARKER), MARKER_MAX as u64).ok()?;
    String::from_utf8(bytes).ok().map(|s| s.trim_end().to_string())
}

fn missing(dir: &DirFd) -> Vec<String> {
    REQUIRED.iter().filter(|rel| !dir.open_rel_file_read(Path::new(rel)).is_ok_and(|(_, id)| id.size > 0)).map(|rel| rel.to_string()).collect()
}

impl Run<'_> {
    fn is_known(&self, rel: &str, file: &mut std::fs::File) -> io::Result<Option<String>> {
        let sha = sha256_hex(&read_all(file)?);
        Ok((self.known)(rel, &sha).then_some(sha))
    }

    fn fail(&mut self, rel: &str, e: &io::Error) {
        eprintln!("ppsspp files: {rel}: {e}");
        self.report.failed.push(rel.to_string());
    }

    /// Compares one folder with the set's and stages what has to come.
    fn look_over(&mut self, from: &Path, to: &Rc<DirFd>, rel: &str, depth: u8) {
        self.put_back(to, rel);
        for (name, path, meta) in source_entries(from) {
            let (rel, os) = (join(rel, &name), OsString::from(&name));
            if meta.is_dir() {
                if depth == 0 {
                    continue;
                }
                match to.ensure_rel_dir(Path::new(&name)) {
                    Ok((dir, _)) => self.look_over(&path, &Rc::new(dir), &rel, depth - 1),
                    // A link or a file under the folder's name: all below it is the player's, the rest goes on.
                    Err(_) if !matches!(to.stat_entry(&os), Err(ref e) if e.kind() == io::ErrorKind::NotFound) => self.report.kept.push(rel),
                    Err(e) => self.fail(&rel, &e),
                }
            } else if meta.is_file() {
                // The hash of the shipped file that has to make way.
                let old = match there(to, &os) {
                    There::Nothing => None,
                    There::Other => {
                        self.report.kept.push(rel);
                        continue;
                    }
                    There::File(..) if self.mode == Mode::Fill => continue,
                    There::File(_, id) if self.same_set && id.size == meta.len() => continue,
                    There::File(mut file, _) => match self.is_known(&rel, &mut file) {
                        Ok(Some(sha)) => Some(sha),
                        Ok(None) => {
                            self.report.kept.push(rel);
                            continue;
                        }
                        Err(e) => {
                            self.fail(&rel, &e);
                            continue;
                        }
                    },
                };
                let staged = source(&path).and_then(|bytes| {
                    if let Some(old) = &old {
                        let new = sha256_hex(&bytes);
                        // One that nobody could tell from a player's later never takes a good one's place.
                        if new == *old || !(self.known)(&rel, &new) {
                            return Ok(None);
                        }
                    }
                    self.stage(&path, &bytes, to, old.is_some()).map(Some)
                });
                match staged {
                    Ok(Some(part)) => self.jobs.push(Job { dir: to.clone(), rel, name: os, part, replaces: old.is_some() }),
                    Ok(None) => {}
                    Err(e) => self.fail(&rel, &e),
                }
            }
        }
    }

    /// The set's file `from`, read as `bytes`, beside its place, under a name nobody had.
    fn stage(&self, from: &Path, bytes: &[u8], dir: &DirFd, durable: bool) -> io::Result<String> {
        let (part, mut out, _) = dir.create_temp_file(PART, 0o644)?;
        let done = (|| {
            step("copy", from)?;
            out.write_all(bytes)?;
            if durable { out.sync_all() } else { Ok(()) }
        })();
        done.map(|()| part.clone()).inspect_err(|_| _ = dir.unlink_file(OsStr::new(&part)))
    }

    fn publish(&mut self) {
        let mut old = Vec::new();
        for job in std::mem::take(&mut self.jobs) {
            let done = if job.replaces { self.swap(&job, &mut old) } else { self.place(&job).map(|ours| self.report.added += usize::from(ours)) };
            let _ = job.dir.unlink_file(OsStr::new(&job.part));
            if let Err(e) = done {
                self.fail(&job.rel, &e);
            }
        }
        // The new names are on the card before the old files go.
        flush_all();
        for (dir, aside, id) in old {
            let _ = step("forget", Path::new(&aside));
            if dir.stat_entry(&aside).is_ok_and(|st| FileId::from_stat(&st) == id) {
                let _ = dir.unlink_file(&aside);
            }
        }
    }

    /// False: something has the name by now, and stays.
    fn place(&self, job: &Job) -> io::Result<bool> {
        step("place", Path::new(&job.rel))?;
        match job.dir.rename_no_replace_within(OsStr::new(&job.part), &job.name) {
            Ok(PublishNoReplace::Published | PublishNoReplace::PublishedTempLeftBehind(_)) => Ok(true),
            Ok(PublishNoReplace::AlreadyExists) => Ok(false),
            // A file system that can't rename without replacing: only over a name that is free right now.
            Err(e) if e.kind() == io::ErrorKind::Unsupported && matches!(job.dir.stat_entry(&job.name), Err(ref e) if e.kind() == io::ErrorKind::NotFound) => {
                job.dir.rename_replace_within(OsStr::new(&job.part), &job.name).map(|()| true)
            }
            Err(e) => Err(e),
        }
    }

    fn swap(&mut self, job: &Job, old: &mut Vec<(Rc<DirFd>, OsString, FileId)>) -> io::Result<()> {
        step("aside", Path::new(&job.rel))?;
        let Some(aside) = move_aside(&job.dir, &job.name)? else {
            // Gone meanwhile.
            return self.place(job).map(|ours| self.report.added += usize::from(ours));
        };
        // What was moved is judged, whatever was read under the name before.
        let moved = match there(&job.dir, &aside) {
            There::File(mut file, id) => matches!(self.is_known(&job.rel, &mut file), Ok(Some(_))).then_some(id),
            _ => None,
        };
        let Some(id) = moved else {
            self.report.kept.push(job.rel.clone());
            return give_back(&job.dir, &aside, &job.name);
        };
        match self.place(job) {
            Ok(ours) => {
                self.report.replaced += usize::from(ours);
                old.push((job.dir.clone(), aside, id));
                Ok(())
            }
            Err(e) => give_back(&job.dir, &aside, &job.name).and(Err(e)),
        }
    }

    /// What an earlier run left aside in this folder: back to its name if that is free. Beside a file with the name only a
    /// shipped one goes; anything else stays where it is.
    fn put_back(&mut self, dir: &DirFd, rel: &str) {
        for entry in dir.read_entries().unwrap_or_default() {
            let Some(name) = entry.name.to_str().and_then(|n| n.strip_prefix(ASIDE)).and_then(|n| n.split_once('.')).map(|(_, name)| name) else { continue };
            if name.is_empty() {
                continue;
            }
            if matches!(dir.rename_no_replace_within(&entry.name, OsStr::new(name)), Ok(PublishNoReplace::AlreadyExists)) && entry.kind == EntryKind::File {
                let ours = match there(dir, &entry.name) {
                    There::File(mut file, _) => matches!(self.is_known(&join(rel, name), &mut file), Ok(Some(_))),
                    _ => false,
                };
                if ours && matches!(there(dir, OsStr::new(name)), There::File(..)) {
                    let _ = dir.unlink_file(&entry.name);
                } else {
                    eprintln!("ppsspp files: {} is kept beside {name}", entry.name.to_string_lossy());
                }
            }
        }
    }

    /// Only a plain file is the marker. Anything else under its name stays, and every start compares the whole folder.
    fn drop_marker(&mut self, dir: &DirFd) {
        if let There::File(..) = there(dir, OsStr::new(MARKER)) {
            self.marker_gone = dir.unlink_file(OsStr::new(MARKER)).is_ok();
        }
    }

    fn set_marker(&self, dir: &DirFd, id: &str) {
        if matches!(there(dir, OsStr::new(MARKER)), There::Other) || id.len() >= MARKER_MAX {
            return;
        }
        let done = step("marker", Path::new(MARKER)).and_then(|()| dir.write_atomic_checked(OsStr::new(MARKER), format!("{id}\n").as_bytes(), 0o644, false, false, &[]));
        if let Err(e) = done {
            eprintln!("ppsspp files: {MARKER}: {e}");
        }
    }
}

/// Renames `name` to a free name beside it. None: there is no such entry any more.
fn move_aside(dir: &DirFd, name: &OsStr) -> io::Result<Option<OsString>> {
    static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    for _ in 0..32 {
        let mut aside = OsString::from(format!("{ASIDE}{}-{}.", std::process::id(), SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        aside.push(name);
        match dir.rename_no_replace_within(name, &aside) {
            Ok(PublishNoReplace::Published) => return Ok(Some(aside)),
            Ok(PublishNoReplace::AlreadyExists) => {}
            Ok(PublishNoReplace::PublishedTempLeftBehind(e)) => {
                // Two names of one file: the second one goes again.
                let _ = dir.unlink_file(&aside);
                return Err(e);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

fn give_back(dir: &DirFd, aside: &OsStr, name: &OsStr) -> io::Result<()> {
    step("back", Path::new(name))?;
    match dir.rename_no_replace_within(aside, name)? {
        PublishNoReplace::AlreadyExists => {
            eprintln!("ppsspp files: {} is kept beside {}", aside.to_string_lossy(), name.to_string_lossy());
            Ok(())
        }
        PublishNoReplace::Published | PublishNoReplace::PublishedTempLeftBehind(_) => Ok(()),
    }
}

#[cfg(test)]
thread_local! {
    static STEP: std::cell::RefCell<Option<Box<dyn FnMut(&str, &Path) -> io::Result<()>>>> = const { std::cell::RefCell::new(None) };
}

/// Tests: what another program does, or how the card answers, right before a step.
#[cfg(test)]
fn step(what: &str, path: &Path) -> io::Result<()> {
    let hook = STEP.with(|s| s.borrow_mut().take());
    let Some(mut hook) = hook else { return Ok(()) };
    let said = hook(what, path);
    STEP.with(|s| *s.borrow_mut() = Some(hook));
    said
}

#[cfg(not(test))]
#[inline(always)]
fn step(_: &str, _: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;
    use std::fs;
    use std::os::unix::fs::{symlink, MetadataExt};

    /// A set of a core version: each file says its path and the version, `same` files are alike in both.
    fn set(root: &TestDir, version: &str) -> PathBuf {
        let src = root.join(version);
        let more = if version == "old" { "vfpu/asin.dat" } else { "lang/nn_NO.ini" };
        for rel in REQUIRED.into_iter().chain(["shaders/fxaa.fsh", "lang/de_DE.ini", "flash0/font/jpn0.pgf", more]) {
            put(&src.join(rel), content(rel, version).as_bytes());
        }
        src
    }

    fn content(rel: &str, version: &str) -> String {
        // The fonts are the same in both versions.
        if rel.ends_with(".pgf") { format!("shipped {rel}") } else { format!("shipped {rel} of the {version} core") }
    }

    fn known(rel: &str, sha: &str) -> bool {
        ["old", "new"].iter().any(|v| sha256_hex(content(rel, v).as_bytes()) == sha)
    }

    fn put(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn run(src: &Path, bios: &Path, mode: Mode) -> Report {
        install_known(src, bios, &set_id(src), mode, &known)
    }

    fn text(path: PathBuf) -> String {
        fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    fn assert_set(bios: &Path, src: &Path, but: &[&str], what: &str) {
        fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
            for e in fs::read_dir(dir).unwrap().flatten() {
                if e.path().is_dir() { walk(&e.path(), out) } else { out.push(e.path()) }
            }
        }
        let mut all = Vec::new();
        walk(src, &mut all);
        for path in all {
            let rel = path.strip_prefix(src).unwrap();
            if !but.contains(&rel.to_str().unwrap()) {
                assert_eq!(text(bios.join(FOLDER).join(rel)), text(path.clone()), "{}: {what}", rel.display());
            }
        }
    }

    fn leftovers(bios: &Path) -> Vec<String> {
        fn walk(dir: &Path, out: &mut Vec<String>) {
            for e in fs::read_dir(dir).unwrap().flatten() {
                let name = e.file_name().into_string().unwrap();
                if name.starts_with(PART) || name.starts_with(ASIDE) { out.push(name) }
                if e.file_type().unwrap().is_dir() { walk(&e.path(), out) }
            }
        }
        let mut out = Vec::new();
        walk(bios, &mut out);
        out
    }

    fn on_step(hook: impl FnMut(&str, &Path) -> io::Result<()> + 'static) {
        STEP.with(|s| *s.borrow_mut() = Some(Box::new(hook)));
    }

    #[test]
    fn known_old_files_become_the_new_ones_and_go_back() {
        let d = TestDir::new("psp-swap");
        let (old, new, bios) = (set(&d, "old"), set(&d, "new"), d.join("bios"));
        assert_eq!(run(&old, &bios, Mode::Update), Report { added: 9, ..Default::default() });
        let r = run(&new, &bios, Mode::Update);
        assert_eq!((r.added, r.replaced, r.kept.len(), r.failed.len()), (1, 6, 0, 0), "{r:?}");
        assert_set(&bios, &new, &[], "after the update");
        assert!(bios.join("PPSSPP/vfpu/asin.dat").is_file(), "nothing goes because the new set lacks it");
        fs::remove_file(bios.join("PPSSPP/vfpu/asin.dat")).unwrap();
        assert_eq!(run(&old, &bios, Mode::Update).replaced, 6);
        assert_set(&bios, &old, &[], "back on the old core");
        assert!(leftovers(&bios).is_empty(), "{:?}", leftovers(&bios));
    }

    #[test]
    fn a_players_files_survive_every_core_change() {
        let d = TestDir::new("psp-own");
        let (old, new, bios) = (set(&d, "old"), set(&d, "new"), d.join("bios"));
        run(&old, &bios, Mode::Update);
        let at = bios.join(FOLDER);
        let shader = content("shaders/fxaa.fsh", "old");
        let font = content("flash0/font/ltn0.pgf", "old").to_uppercase();
        let own: Vec<(&str, Vec<u8>)> = vec![
            ("compat.ini", b"[my games]".to_vec()),
            ("lang/de_DE.ini", Vec::new()),
            ("shaders/fxaa.fsh", shader.as_bytes()[..10].to_vec()),
            ("flash0/font/ltn0.pgf", font.into_bytes()),
            // A shipped font, but under another font's name.
            ("flash0/font/jpn0.pgf", content("flash0/font/ltn0.pgf", "old").into_bytes()),
            ("shaders/mine.fsh", b"mine".to_vec()),
            ("lang/xx.ini", b"xx".to_vec()),
        ];
        for (rel, bytes) in &own {
            put(&at.join(rel), bytes);
        }
        let inodes: Vec<u64> = own.iter().map(|(rel, _)| fs::metadata(at.join(rel)).unwrap().ino()).collect();
        for src in [&new, &old, &new] {
            let r = run(src, &bios, Mode::Update);
            assert!(r.failed.is_empty() && r.kept.len() == 5, "{r:?}");
            for ((rel, bytes), ino) in own.iter().zip(&inodes) {
                assert_eq!(&fs::read(at.join(rel)).unwrap(), bytes, "{rel}");
                assert_eq!(fs::metadata(at.join(rel)).unwrap().ino(), *ino, "{rel} is the same file");
            }
            assert_set(&bios, src, &["compat.ini", "lang/de_DE.ini", "shaders/fxaa.fsh", "flash0/font/ltn0.pgf", "flash0/font/jpn0.pgf"], "the rest");
        }
    }

    #[test]
    fn links_and_folders_are_left_alone_and_never_followed() {
        for at in ["PPSSPP", "PPSSPP/flash0", "PPSSPP/flash0/font", "PPSSPP/lang", "PPSSPP/compat.ini", "PPSSPP/.pocket-ui-system"] {
            let d = TestDir::new("psp-links");
            let (old, new, bios, outside) = (set(&d, "old"), set(&d, "new"), d.join("bios"), d.join("outside"));
            run(&old, &bios, Mode::Update);
            fs::rename(bios.join(at), &outside).unwrap();
            symlink(&outside, bios.join(at)).unwrap();
            let before = snapshot(&outside);
            let r = run(&new, &bios, Mode::Update);
            assert_eq!(snapshot(&outside), before, "{at}: written through a link");
            assert!(fs::symlink_metadata(bios.join(at)).unwrap().is_symlink(), "{at}");
            if at != "PPSSPP" {
                assert!(r.failed.is_empty(), "{at}: {r:?}");
                assert_eq!(text(bios.join("PPSSPP/shaders/fxaa.fsh")), content("shaders/fxaa.fsh", "new"), "{at}: the rest goes on");
            }
        }
        // The BIOS folder itself.
        let d = TestDir::new("psp-link-bios");
        let (new, outside) = (set(&d, "new"), d.join("outside"));
        fs::create_dir(&outside).unwrap();
        symlink(&outside, d.join("bios")).unwrap();
        assert_eq!(run(&new, &d.join("bios"), Mode::Update).missing.len(), REQUIRED.len());
        assert!(fs::read_dir(&outside).unwrap().next().is_none());
        // A folder with a file's name.
        let d = TestDir::new("psp-folder");
        let (new, bios) = (set(&d, "new"), d.join("bios"));
        fs::create_dir_all(bios.join("PPSSPP/compat.ini")).unwrap();
        let r = run(&new, &bios, Mode::Update);
        assert_eq!((r.kept, r.missing), (vec!["compat.ini".to_string()], vec!["compat.ini".to_string()]));
        assert_set(&bios, &new, &["compat.ini"], "beside the folder");
    }

    fn snapshot(at: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut out = Vec::new();
        if at.is_dir() {
            for e in fs::read_dir(at).unwrap().flatten() {
                out.extend(snapshot(&e.path()));
            }
        } else {
            out.push((at.to_path_buf(), fs::read(at).unwrap()));
        }
        out.sort();
        out
    }

    #[test]
    fn a_file_put_there_in_the_middle_of_a_swap_is_never_lost() {
        // Another file under the name after the last look at it, and one more while that is put back.
        for again in [false, true] {
            let d = TestDir::new("psp-race");
            let (old, new, bios) = (set(&d, "old"), set(&d, "new"), d.join("bios"));
            run(&old, &bios, Mode::Update);
            let at = bios.join("PPSSPP/compat.ini");
            on_step(move |what, path| {
                if path.ends_with("compat.ini") {
                    match what {
                        "aside" => {
                            fs::remove_file(&at).unwrap();
                            fs::write(&at, "the player's").unwrap();
                        }
                        "back" if again => fs::write(&at, "another one").unwrap(),
                        _ => {}
                    }
                }
                Ok(())
            });
            run(&new, &bios, Mode::Update);
            STEP.with(|s| s.borrow_mut().take());
            let there: Vec<Vec<u8>> = snapshot(&bios).into_iter().map(|(_, b)| b).collect();
            assert!(there.contains(&b"the player's".to_vec()), "again: {again}");
            assert_eq!(text(bios.join("PPSSPP/compat.ini")), if again { "another one" } else { "the player's" });
            // The next start leaves both.
            run(&new, &bios, Mode::Update);
            assert!(snapshot(&bios).iter().any(|(_, b)| b == b"the player's"), "again: {again}");
        }
    }

    #[test]
    fn a_cut_or_a_refusal_at_any_step_heals_at_the_next_start() {
        let count = {
            let d = TestDir::new("psp-steps");
            let (old, new, bios) = (set(&d, "old"), set(&d, "new"), d.join("bios"));
            run(&old, &bios, Mode::Update);
            let n = Rc::new(std::cell::Cell::new(0));
            let seen = n.clone();
            on_step(move |_, _| { seen.set(seen.get() + 1); Ok(()) });
            run(&new, &bios, Mode::Update);
            STEP.with(|s| s.borrow_mut().take());
            n.get()
        };
        assert!(count > 20, "{count} steps");
        for at in 0..count {
            for cut in [true, false] {
                let d = TestDir::new("psp-cut");
                let (old, new, bios) = (set(&d, "old"), set(&d, "new"), d.join("bios"));
                run(&old, &bios, Mode::Update);
                put(&bios.join("PPSSPP/lang/de_DE.ini"), b"mine");
                let mut n = 0;
                on_step(move |_, _| {
                    n += 1;
                    match n - 1 == at {
                        true if cut => std::panic::resume_unwind(Box::new("cut")),
                        true => Err(io::Error::from_raw_os_error(28)),
                        false => Ok(()),
                    }
                });
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&new, &bios, Mode::Update)));
                STEP.with(|s| s.borrow_mut().take());
                let what = format!("step {at}, cut {cut}");
                for rel in ["compat.ini", "ppge_atlas.zim", "shaders/fxaa.fsh"] {
                    if let Ok(now) = fs::read_to_string(bios.join(FOLDER).join(rel)) {
                        assert!([content(rel, "old"), content(rel, "new")].contains(&now), "{rel} is not whole: {what}");
                    }
                }
                let r = run(&new, &bios, Mode::Update);
                assert!(r.failed.is_empty() && r.missing.is_empty(), "{what}: {r:?}");
                assert_set(&bios, &new, &["lang/de_DE.ini"], &what);
                assert_eq!(text(bios.join("PPSSPP/lang/de_DE.ini")), "mine", "{what}");
                assert!(!leftovers(&bios).iter().any(|n| n.starts_with(ASIDE)), "{what}: {:?}", leftovers(&bios));
                assert!(holds(&bios, &set_id(&new)), "{what}");
            }
        }
    }

    #[test]
    fn a_matching_marker_still_fills_gaps_and_reads_nothing_else() {
        let d = TestDir::new("psp-marker");
        let (new, bios) = (set(&d, "new"), d.join("bios"));
        run(&new, &bios, Mode::Update);
        let looked = std::cell::Cell::new(0);
        let count = |rel: &str, sha: &str| { looked.set(looked.get() + 1); known(rel, sha) };
        let id = set_id(&new);
        assert_eq!(install_known(&new, &bios, &id, Mode::Update, &count), Report::default());
        assert_eq!(looked.get(), 0, "no file is read again");
        fs::remove_file(bios.join("PPSSPP/shaders/fxaa.fsh")).unwrap();
        assert_eq!(install_known(&new, &bios, &id, Mode::Update, &count).added, 1);
        assert!(holds(&bios, &id));
        fs::write(bios.join("PPSSPP/compat.ini"), "").unwrap();
        let r = run(&new, &bios, Mode::Update);
        assert_eq!((r.kept, r.missing), (vec!["compat.ini".to_string()], vec!["compat.ini".to_string()]), "an emptied file stays and is named");
        assert!(!holds(&bios, &id), "Android looks again");
    }

    /// The set's file changes right after it was judged: what comes in its place is what was judged.
    #[test]
    fn only_the_bytes_that_were_judged_are_written() {
        let d = TestDir::new("psp-judged");
        let (old, new, bios) = (set(&d, "old"), set(&d, "new"), d.join("bios"));
        run(&old, &bios, Mode::Update);
        let swapped = Rc::new(std::cell::Cell::new(false));
        let seen = swapped.clone();
        on_step(move |what, path| {
            if what == "copy" && path.ends_with("compat.ini") {
                fs::write(path, "something else").unwrap();
                seen.set(true);
            }
            Ok(())
        });
        let r = run(&new, &bios, Mode::Update);
        STEP.with(|s| s.borrow_mut().take());
        assert!(swapped.get() && r.failed.is_empty(), "{r:?}");
        assert_eq!(text(bios.join("PPSSPP/compat.ini")), content("compat.ini", "new"));
    }

    /// A game starts with whatever the player put under a required name, also with nothing in it. Only a gap keeps it back.
    #[test]
    fn an_empty_file_of_the_players_keeps_no_game_from_starting() {
        let d = TestDir::new("psp-empty");
        let (new, bios) = (set(&d, "new"), d.join("bios"));
        assert_eq!(gone_in(&bios), REQUIRED);
        run(&new, &bios, Mode::Update);
        fs::write(bios.join("PPSSPP/compat.ini"), "").unwrap();
        fs::remove_file(bios.join("PPSSPP/lang/en_US.ini")).unwrap();
        symlink(d.join("nowhere"), bios.join("PPSSPP/lang/en_US.ini")).unwrap();
        let r = run(&new, &bios, Mode::Update);
        assert_eq!(r.missing, ["compat.ini", "lang/en_US.ini"], "both are named");
        assert!(gone_in(&bios).is_empty(), "and neither is a reason not to start");
        fs::remove_file(bios.join("PPSSPP/ppge_atlas.zim")).unwrap();
        assert_eq!(gone_in(&bios), ["ppge_atlas.zim"]);
    }

    #[test]
    fn a_core_of_the_players_choice_only_gets_what_is_missing() {
        let d = TestDir::new("psp-fill");
        let (old, new, bios) = (set(&d, "old"), set(&d, "new"), d.join("bios"));
        run(&old, &bios, Mode::Update);
        assert_eq!(run(&new, &bios, Mode::Fill), Report { added: 1, ..Default::default() });
        assert_set(&bios, &old, &[], "nothing replaced");
        assert_eq!(run(&new, &bios, Mode::Update).replaced, 6, "our own core brings its set");
        assert_set(&bios, &new, &[], "again ours");
    }

    #[test]
    fn foreign_files_beside_ours_and_an_unknown_set_change_nothing() {
        let d = TestDir::new("psp-foreign");
        let (old, new, bios) = (set(&d, "old"), set(&d, "new"), d.join("bios"));
        run(&old, &bios, Mode::Update);
        for name in ["compat.ini.pocket-part", ".pocket-ui-part-1-0.tmp", ".pocket-ui-old-1-0.compat.ini", ".pocket-ui-seeded.json"] {
            put(&bios.join(FOLDER).join(name), b"foreign");
        }
        // A damaged file of the set never takes a good one's place.
        fs::write(new.join("ppge_atlas.zim"), "dam").unwrap();
        run(&new, &bios, Mode::Update);
        assert_eq!(text(bios.join("PPSSPP/ppge_atlas.zim")), content("ppge_atlas.zim", "old"));
        for name in ["compat.ini.pocket-part", ".pocket-ui-part-1-0.tmp", ".pocket-ui-old-1-0.compat.ini", ".pocket-ui-seeded.json"] {
            assert_eq!(text(bios.join(FOLDER).join(name)), "foreign", "{name}");
        }
        let r = run(&d.join("no such set"), &d.join("elsewhere"), Mode::Update);
        assert_eq!((r.copied(), r.missing.len()), (0, REQUIRED.len()));
        assert!(!d.join("elsewhere").exists());
    }

    /// The table that ships: both versions, a hash only for its own path.
    #[test]
    fn the_shipped_table_knows_both_versions_by_path() {
        let rows = |version: &str| TABLE.lines().filter(|l| l.split('\t').nth(2) == Some(version)).count();
        assert_eq!((rows("1.20.4"), rows("2.0.2")), (178, 59), "2.0.2 brings 59 files that differ from 1.20.4's");
        let (old, new) = ("e0db159acb3a69325bbc4117e508dee1fe21892ff619cb3a11e632793a589da1", "4dd771e5c64904afff148c881b780719c47b76c04c3aebd3bbe57432275088c5");
        assert!(shipped("compat.ini", old) && shipped("compat.ini", new) && !shipped("compatvr.ini", old));
        assert!(!TABLE.contains(&sha256_hex(b"")), "an empty file is always the player's");
        for rel in REQUIRED {
            assert!(TABLE.lines().any(|l| l.split('\t').next() == Some(rel)), "{rel}");
        }
    }
}
