//! The battery save, written off the game thread: writing syncs to the card, which can
//! take long enough to cost a frame. pocket-core copies the bytes on the game thread and hands them over
//! (`libretro::Core::write_sram_in_background`); a worker thread writes them. When a newer save arrives
//! while one is still being written, it replaces any that waits (only the newest matters).
//! On quit and before a sleep the save is written synchronously (`Core::write_sram`), after `wait`, so
//! nothing older can land behind it and it is on disk before the process ends.
//! The cartridge clock (`.rtc`, `Core`'s `MEMORY_RTC`) goes the same way, as a file of its own.
//! Every write's outcome is kept per file (`failed`, `trouble`): a failed one is written again at the next flush,
//! and while one fails the player is told (`save_trouble`). The file on the card stays the last good one meanwhile.
//!
//! Every write follows from the save the session knows on the card ([`SaveWriter::opened`], then what was written and
//! confirmed), never from one that was only handed over. When somebody else's lies there instead (the file share, a sync),
//! it stays, this session's goes on in a copy beside it, and that is a failure until the session ends
//! (`fsutil::publish_save`, `Trouble::Conflict`). All ways to write go through the same place, the last one of a drop too.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;

use crate::fsutil::{is_theirs, mark_theirs, publish_kept, publish_save, save_conflict, Basis, SaveConflict};
use crate::save_trouble::Trouble;

type WriteFn = dyn Fn(&Path, &[u8]) -> io::Result<()> + Send + Sync;

#[derive(Default)]
struct State {
    /// What waits to be written, one entry per file (the battery save, the cartridge clock): a newer copy of a file
    /// replaces the one waiting, the others stay.
    next: Vec<(PathBuf, Vec<u8>)>,
    busy: bool,
    /// The files whose newest write failed, and why; a file leaves the list when a write of it gets through.
    failing: Vec<(PathBuf, Trouble)>,
    quit: bool,
    /// What each file's next write follows from.
    files: Vec<OneFile>,
}

/// One file of the session and what lies there as far as it is confirmed.
#[derive(Clone, Default)]
struct OneFile {
    path: PathBuf,
    basis: Basis,
    /// The newest write that failed: it may lie there all the same.
    tried: Option<Vec<u8>>,
    /// Somebody else's save took the place: this session's copy beside it, and what is in that.
    beside: Option<(PathBuf, Vec<u8>)>,
}

impl State {
    fn file(&mut self, path: &Path) -> &mut OneFile {
        let at = self.files.iter().position(|f| f.path == path).unwrap_or_else(|| {
            self.files.push(OneFile { path: path.to_path_buf(), ..Default::default() });
            self.files.len() - 1
        });
        &mut self.files[at]
    }

    /// Keeps the outcome of a write of `path`. The log hears of a change only, not of every retry 10 s apart.
    fn note(&mut self, path: &Path, r: &io::Result<()>) {
        let before = self.failing.iter().position(|(p, _)| p == path).map(|i| self.failing.remove(i).1);
        match r {
            Err(e) => {
                let now = Trouble::of(e);
                if before != Some(now) {
                    eprintln!("battery save {}: {e} (tried again at every flush)", path.display());
                }
                self.failing.push((path.to_path_buf(), now));
            }
            Ok(()) if before.is_some() => eprintln!("battery save {}: written again", path.display()),
            Ok(()) => {}
        }
    }
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    /// Tests: in place of the card.
    write: Option<Box<WriteFn>>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The only way to the card. One at a time for each file: the worker, or a caller that waited for it.
    fn write(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        if let Some(write) = &self.write {
            return write(path, bytes);
        }
        let file = self.lock().file(path).clone();
        if let Some((kept, last)) = file.beside {
            if last == bytes {
                return Err(io::Error::other(SaveConflict { kept }));
            }
            // The copy too may be somebody else's by now: it is only replaced while it holds what went in.
            let done = publish_kept(path, &kept, bytes, &last, file.tried.as_deref());
            let mut st = self.lock();
            let file = st.file(path);
            let kept = match done {
                Ok(()) => kept,
                Err(e) => match save_conflict(&e) {
                    Some(c) => c.kept.clone(),
                    None => {
                        file.tried = Some(bytes.to_vec());
                        drop(st);
                        self.mark(path, true);
                        return Err(e);
                    }
                },
            };
            (file.beside, file.tried) = (Some((kept.clone(), bytes.to_vec())), None);
            drop(st);
            self.mark(path, false);
            return Err(io::Error::other(SaveConflict { kept }));
        }
        let done = publish_save(path, bytes, &file.basis, file.tried.as_deref());
        let mut st = self.lock();
        let file = st.file(path);
        match &done {
            Ok(()) => (file.basis, file.tried) = (Basis::Bytes(bytes.to_vec()), None),
            Err(e) => match save_conflict(e) {
                Some(c) => (file.beside, file.tried) = (Some((c.kept.clone(), bytes.to_vec())), None),
                None => file.tried = Some(bytes.to_vec()),
            },
        }
        drop(st);
        let no_copy = done.as_ref().is_err_and(|e| save_conflict(e).is_none());
        self.mark(path, no_copy && self.somebody_elses(path));
        done
    }

    /// Says beside the save that it is somebody else's and that no copy shows it (a full card), for a start that finds this
    /// session's moment and knows nothing of the session. A save or a copy that got through takes it back, an older session's too.
    fn mark(&self, path: &Path, theirs: bool) {
        if is_theirs(path) != theirs {
            mark_theirs(path, theirs);
        }
    }

    fn settle(&self, worker: bool) {
        let mut st = self.lock();
        while worker && (!st.next.is_empty() || st.busy) {
            st = self.changed.wait(st).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn somebody_elses(&self, path: &Path) -> bool {
        let Some(file) = self.lock().files.iter().find(|f| f.path == path).cloned() else { return false };
        file.beside.is_some() || std::fs::read(path).is_ok_and(|there| !crate::fsutil::follows(&there, &file.basis, file.tried.as_deref()))
    }
}

/// See [`SaveWriter::rest`].
#[derive(Clone)]
pub struct Rest {
    shared: Arc<Shared>,
    worker: bool,
}

impl Rest {
    pub fn wait(&self) {
        self.shared.settle(self.worker);
    }
}

pub struct SaveWriter {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl SaveWriter {
    pub fn new() -> SaveWriter {
        SaveWriter::start(None)
    }

    /// With another way of writing (tests: a card that is full, read-only or slow).
    pub fn with(write: impl Fn(&Path, &[u8]) -> io::Result<()> + Send + Sync + 'static) -> SaveWriter {
        SaveWriter::start(Some(Box::new(write)))
    }

    fn start(write: Option<Box<WriteFn>>) -> SaveWriter {
        let shared = Arc::new(Shared { state: Mutex::new(State::default()), changed: Condvar::new(), write });
        let s = shared.clone();
        let thread = std::thread::Builder::new().name("save-writer".into()).spawn(move || worker(&s)).ok();
        SaveWriter { shared, thread }
    }

    /// What the session found at `path` when it read its save there: the first write follows from it. A path nobody said
    /// anything about counts as empty, so a save that lies there after all is never replaced.
    pub fn opened(&self, path: &Path, basis: Basis) {
        self.wait();
        let mut st = self.shared.lock();
        *st.file(path) = OneFile { path: path.to_path_buf(), basis, ..Default::default() };
        st.failing.retain(|(p, _)| p != path);
    }

    /// The bytes this session last read from `path` or had confirmed there: what a write under way replaces.
    pub fn confirmed(&self, path: &Path) -> Option<Vec<u8>> {
        match &self.shared.lock().files.iter().find(|f| f.path == path)?.basis {
            Basis::Absent => None,
            Basis::Bytes(b) => Some(b.clone()),
        }
    }

    /// Where this session's save of `path` goes on, when somebody else's took its place.
    pub fn beside(&self, path: &Path) -> Option<PathBuf> {
        self.shared.lock().files.iter().find(|f| f.path == path)?.beside.as_ref().map(|(kept, _)| kept.clone())
    }

    /// Whether somebody else's save lies at `path` now, also when this session's found no room beside it.
    pub fn somebody_elses(&self, path: &Path) -> bool {
        self.shared.somebody_elses(path)
    }

    /// What waits for everything handed over so far, for the end of a process that may come on any thread.
    pub fn rest(&self) -> Rest {
        Rest { shared: self.shared.clone(), worker: self.thread.is_some() }
    }

    /// Tests: the thread that couldn't be started.
    #[cfg(test)]
    pub(crate) fn lose_worker(&mut self) {
        self.shared.lock().quit = true;
        self.shared.changed.notify_all();
        self.thread.take().unwrap().join().unwrap();
    }

    /// Hands `bytes` over to be written to `path`; returns at once. Replaces a save of the same file still waiting.
    pub fn submit(&self, path: PathBuf, bytes: Vec<u8>) {
        if self.thread.is_none() {
            // No thread could be started: write here.
            let _ = self.write_now(&path, &bytes);
            return;
        }
        let mut st = self.shared.lock();
        match st.next.iter_mut().find(|(p, _)| *p == path) {
            Some(waiting) => waiting.1 = bytes,
            None => st.next.push((path, bytes)),
        }
        drop(st);
        self.shared.changed.notify_all();
    }

    /// Writes `bytes` to `path` on this thread (quit, sleep; after `wait`), noting the outcome as the worker does.
    pub fn write_now(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        self.wait();
        let r = self.shared.write(path, bytes);
        self.shared.lock().note(path, &r);
        r
    }

    /// Waits until everything handed over has been tried.
    pub fn wait(&self) {
        self.shared.settle(self.thread.is_some());
    }

    /// Whether the newest write of `path` failed, without waiting: the next flush writes it again.
    pub fn failed(&self, path: &Path) -> bool {
        self.shared.lock().failing.iter().any(|(p, _)| p == path)
    }

    /// Why saves don't reach the card, if any file's newest write failed; without waiting (the 10 s flush).
    pub fn trouble(&self) -> Option<Trouble> {
        let st = self.shared.lock();
        // The one that no later try gets rid of.
        st.failing.iter().find(|(_, t)| *t == Trouble::Conflict).or(st.failing.first()).map(|(_, t)| *t)
    }
}

fn worker(s: &Shared) {
    let mut st = s.lock();
    loop {
        if !st.next.is_empty() {
            let (path, bytes) = st.next.remove(0);
            st.busy = true;
            drop(st);
            let r = s.write(&path, &bytes);
            st = s.lock();
            st.busy = false;
            st.note(&path, &r);
            s.changed.notify_all();
        } else if st.quit {
            return;
        } else {
            st = s.changed.wait(st).unwrap_or_else(|e| e.into_inner());
        }
    }
}

impl Default for SaveWriter {
    fn default() -> SaveWriter {
        SaveWriter::new()
    }
}

impl Drop for SaveWriter {
    /// Writes what is still waiting, then ends the thread.
    fn drop(&mut self) {
        self.shared.lock().quit = true;
        self.shared.changed.notify_all();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn writes_in_the_background_and_drops_superseded_saves() {
        let written = Arc::new(Mutex::new(Vec::<Vec<u8>>::new()));
        let log = written.clone();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        let caller = std::thread::current().id();
        let w = SaveWriter::with(move |_, bytes| {
            if bytes == b"A" {
                entered_tx.send(std::thread::current().id()).unwrap();
                release_rx.lock().unwrap().recv_timeout(crate::testutil::timeout(Duration::from_secs(5))).map_err(io::Error::other)?;
            }
            log.lock().unwrap().push(bytes.to_vec());
            Ok(())
        });
        w.submit("Game.srm".into(), b"A".to_vec());
        assert_ne!(entered_rx.recv_timeout(crate::testutil::timeout(Duration::from_secs(5))).unwrap(), caller, "the card writes on its own thread");
        // A is being written; B is replaced by C before its turn.
        w.submit("Game.srm".into(), b"B".to_vec());
        w.submit("Game.srm".into(), b"C".to_vec());
        assert!(written.lock().unwrap().is_empty(), "submits returned while the card is blocked");
        release_tx.send(()).unwrap();
        w.wait();
        assert_eq!(w.trouble(), None);
        assert_eq!(*written.lock().unwrap(), [b"A".to_vec(), b"C".to_vec()]);
    }

    /// What a write replaces is what the card is known to hold, not what was handed over since: with the worker held in its
    /// first write, two more come, and then somebody else's save lies there.
    #[test]
    fn only_a_confirmed_write_moves_what_the_next_one_follows_from() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Game.srm");
        std::fs::write(&path, b"A").unwrap();
        let (at, go) = (Arc::new(std::sync::Barrier::new(2)), Arc::new(std::sync::Barrier::new(2)));
        let (there, on) = (at.clone(), go.clone());
        let first = std::sync::atomic::AtomicBool::new(true);
        crate::fsutil::on_save_step(&path, move |s| {
            if s == "save-written-beside" && first.swap(false, std::sync::atomic::Ordering::SeqCst) {
                there.wait();
                on.wait();
            }
        });
        let w = SaveWriter::new();
        w.opened(&path, Basis::Bytes(b"A".to_vec()));
        w.submit(path.clone(), b"B".to_vec());
        at.wait();
        let known = w.confirmed(&path);
        w.submit(path.clone(), b"C".to_vec());
        w.submit(path.clone(), b"D".to_vec());
        go.wait();
        w.wait();
        assert_eq!(known.as_deref(), Some(b"A".as_slice()), "handed over is not written");
        assert_eq!((w.confirmed(&path).as_deref(), std::fs::read(&path).unwrap()), (Some(b"D".as_slice()), b"D".to_vec()));
        assert_eq!(w.trouble(), None);

        std::fs::write(&path, b"X").unwrap();
        w.submit(path.clone(), b"E".to_vec());
        w.wait();
        assert_eq!((w.trouble(), w.confirmed(&path).as_deref()), (Some(Trouble::Conflict), Some(b"D".as_slice())));
        // From here on this session's goes into its copy, on every way, and the clock's success takes nothing back.
        let clock = path.with_extension("rtc");
        w.opened(&clock, Basis::Absent);
        w.submit(clock.clone(), b"T".to_vec());
        assert!(w.write_now(&path, b"F").is_err());
        assert_eq!(w.trouble(), Some(Trouble::Conflict));
        w.submit(path.clone(), b"G".to_vec());
        drop(w);
        let read = |p: &str| std::fs::read(dir.path().join(p)).unwrap();
        assert_eq!((read("Game.srm"), read("Game.srm.conflict"), read("Game.rtc")), (b"X".to_vec(), b"G".to_vec(), b"T".to_vec()));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
    }

    /// The copy beside somebody else's save may be replaced as well (a sync, the file share), before a write of it or while it is
    /// on its way. What came stays, and this session's goes on in the next free name.
    #[test]
    fn a_copy_that_somebody_replaced_is_not_written_over() {
        for during in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("Game.srm");
            let kept = dir.path().join("Game.srm.conflict");
            std::fs::write(&path, b"A").unwrap();
            let w = SaveWriter::new();
            w.opened(&path, Basis::Bytes(b"A".to_vec()));
            std::fs::write(&path, b"X").unwrap();
            assert!(w.write_now(&path, b"B").is_err());
            assert!(w.write_now(&path, b"C").is_err());
            assert_eq!(std::fs::read(&kept).unwrap(), b"C", "the session's own copy goes on");
            if during {
                let at = kept.clone();
                crate::fsutil::on_save_step(&kept, move |s| {
                    if s == "save-written-beside" {
                        std::fs::write(&at, b"THEIRS").unwrap();
                    }
                });
            } else {
                std::fs::write(&kept, b"THEIRS").unwrap();
            }
            for bytes in [b"D", b"E"] {
                assert_eq!(Trouble::of(&w.write_now(&path, bytes).unwrap_err()), Trouble::Conflict);
            }
            let mut all: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().map(|e| (e.file_name().into_string().unwrap(), std::fs::read(e.path()).unwrap())).collect();
            all.sort();
            let want = [("Game.srm", b"X".to_vec()), ("Game.srm.conflict", b"THEIRS".to_vec()), ("Game.srm.conflict-2", b"E".to_vec())].map(|(n, b)| (n.to_string(), b));
            assert_eq!(all, want, "during: {during}");
            assert_eq!(w.beside(&path), Some(dir.path().join("Game.srm.conflict-2")));
        }
    }

    /// A write that didn't come through is not what the next one follows from: the save from before still lies there, and it is
    /// this session's own.
    #[test]
    fn a_failed_write_is_not_taken_for_the_one_on_the_card() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Game.srm");
        std::fs::write(&path, b"A").unwrap();
        let w = SaveWriter::new();
        w.opened(&path, Basis::Bytes(b"A".to_vec()));
        crate::fsutil::card_refuses(dir.path(), libc::ENOSPC);
        assert!(w.write_now(&path, b"B").is_err());
        crate::fsutil::card_works_again(dir.path());
        assert_eq!((std::fs::read(&path).unwrap(), w.confirmed(&path)), (b"A".to_vec(), Some(b"A".to_vec())));
        w.write_now(&path, b"C").unwrap();
        assert_eq!((std::fs::read(&path).unwrap(), w.trouble()), (b"C".to_vec(), None));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "nobody else's save was there");
    }

    #[test]
    fn a_failed_write_is_kept_until_one_of_that_file_gets_through() {
        // ENOSPC from a full card, without touching a real one.
        let full = Arc::new(Mutex::new(true));
        let card = full.clone();
        let w = SaveWriter::with(move |_, _| if *card.lock().unwrap() { Err(io::Error::from_raw_os_error(libc::ENOSPC)) } else { Ok(()) });
        w.submit("Game.srm".into(), b"A".to_vec());
        w.wait();
        assert!(w.failed(Path::new("Game.srm")));
        assert_eq!(w.trouble(), Some(Trouble::Full), "the reason reaches the flush, more than once");
        assert_eq!(w.trouble(), Some(Trouble::Full));
        assert!(!w.failed(Path::new("Game.rtc")), "per file");
        *full.lock().unwrap() = false;
        w.submit("Game.srm".into(), b"A".to_vec());
        w.wait();
        assert_eq!(w.trouble(), None, "space was freed: the next try clears it");
    }

    #[test]
    fn a_read_only_card_is_reported_from_a_write_on_the_spot_too() {
        let w = SaveWriter::with(|_, _| Err(io::Error::from_raw_os_error(libc::EROFS)));
        let e = w.write_now(Path::new("Game.srm"), b"A").unwrap_err();
        assert_eq!(e.raw_os_error(), Some(libc::EROFS));
        assert_eq!(w.trouble(), Some(Trouble::Unwritable));
    }

    #[test]
    fn the_clock_waiting_does_not_push_out_the_battery_save() {
        let written = Arc::new(Mutex::new(Vec::<(PathBuf, Vec<u8>)>::new()));
        let log = written.clone();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        let w = SaveWriter::with(move |path, bytes| {
            if bytes == b"A" {
                entered_tx.send(()).unwrap();
                release_rx.lock().unwrap().recv_timeout(crate::testutil::timeout(Duration::from_secs(5))).map_err(io::Error::other)?;
            }
            log.lock().unwrap().push((path.to_path_buf(), bytes.to_vec()));
            Ok(())
        });
        w.submit("Game.srm".into(), b"A".to_vec());
        entered_rx.recv_timeout(crate::testutil::timeout(Duration::from_secs(5))).unwrap();
        w.submit("Game.srm".into(), b"B".to_vec());
        w.submit("Game.rtc".into(), b"T".to_vec());
        w.submit("Game.srm".into(), b"C".to_vec());
        release_tx.send(()).unwrap();
        w.wait();
        let got = written.lock().unwrap().clone();
        assert_eq!(got, [("Game.srm".into(), b"A".to_vec()), ("Game.srm".into(), b"C".to_vec()), ("Game.rtc".into(), b"T".to_vec())]);
    }
}
