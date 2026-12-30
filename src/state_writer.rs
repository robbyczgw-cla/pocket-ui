//! pocket-core's slot saves and "Before load" states, written off the game thread. A core's state can only be taken on the emulation thread,
//! so the serialize stays there; the preview's PNG, the file and its `fsync` are this writer's. On the TrimUI Brick a
//! 16 MB N64 state held the game for 2.4 s and a 40 MB PSP one for 10 s (Brick deep test 29.11.2026): almost all of it
//! the write to the card, with the sound running dry meanwhile.
//!
//! - **Same file, same order:** one thread, first in first out; a newer save to a slot drops one still waiting for
//!   that slot and queues behind the others (only the newest matters; files land in the order they were taken), never
//!   one being written.
//! - **Nothing read before it is written:** every Load, the exit, sleep and switch saves first `wait` for what is
//!   pending, so a slot loaded right after saving it is the new one, and nothing is left half-way when the process ends.
//! - **Crash safety as before:** the file is written through `state_file::write` (a temporary file, `fsync`, rename,
//!   folder `fsync`), so a crash or power cut mid-write leaves the slot's previous state. The toast ("Saved to slot 3")
//!   comes once the state is on the card ([`StateWriter::finished`]).
//! - **Memory:** at most [`MAX_WAITING`] state waits beside the one being written; a further save waits for room
//!   first (the old, blocking behaviour, only when someone saves faster than the card writes).

use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Instant;

use crate::libretro::Frame;

/// How many states may wait beside the one being written (40 MB each for a PSP game; each costs a Load behind it up to
/// 10 s on the Brick's card).
pub const MAX_WAITING: usize = 1;

/// While slot saves are on their way, pocket-core's writer lists their files here, one per line (tmpfs; removed when
/// none is left). pocket-ui reads it: the pause menu lets Load reach a slot whose first save is still
/// being written (`pending_on_card`), and a sleep keeps waiting for its Auto state while a big slot save goes first
/// (`sleep::save_for_sleep`, bounded).
pub const PENDING_MARK: &str = "/tmp/pocket-core-slot-writes";

/// Whether pocket-core's writer still has a save for `path` on its way (see [`PENDING_MARK`]).
pub fn pending_on_card(path: &Path) -> bool {
    pending_in(Path::new(PENDING_MARK), path)
}

/// Whether any slot save is on its way (see [`PENDING_MARK`]).
pub fn any_pending() -> bool {
    Path::new(PENDING_MARK).exists()
}

fn pending_in(mark: &Path, path: &Path) -> bool {
    std::fs::read_to_string(mark).is_ok_and(|l| l.lines().any(|p| Path::new(p) == path))
}

/// A state to write: the bytes the core handed over and the picture for its preview.
pub struct Job {
    pub path: PathBuf,
    pub state: Vec<u8>,
    pub preview: Option<Frame>,
    /// The slot it goes to (0-based), for the toast; [`BEFORE_LOAD`] for the state a Load replaced.
    pub slot: usize,
}

/// `Job::slot` of "Before load", the state a Load replaced (pocket-core `keep_before_load`): no slot toast, and its
/// failure is no slot's.
pub const BEFORE_LOAD: usize = usize::MAX;

/// A finished write.
#[derive(Debug)]
pub struct Done {
    pub path: PathBuf,
    pub slot: usize,
    pub bytes: usize,
    /// How long the writer took for it (preview, file, `fsync`).
    pub ms: f32,
    pub result: io::Result<()>,
}

/// Writes a state and its preview picture; the preview first so a listed state always has one. The preview is put in
/// place through a new temporary file (never written into a link someone left in the synced states folder, never half
/// a picture), without `fsync`: a lost preview is harmless. The state is durable (`state_file::write`).
///
/// Never a Continue: that has one owner, who doesn't write over what is there (`moments`).
pub fn write(path: &Path, state: &[u8], preview: Option<&Frame>) -> io::Result<()> {
    if crate::moments::is_guarded(path) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{} is moments' alone", path.display())));
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Some(png) = preview.and_then(crate::timeline::encode_png) {
        let _ = crate::fsutil::replace_file(&crate::slots::preview_path(path), &png);
        crate::trace::step("save: preview written");
    }
    let written = crate::state_file::write(path, state);
    crate::trace::step("save: state synced to the SD card");
    written
}

type WriteFn = dyn Fn(&Job) -> io::Result<()> + Send + Sync;

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    /// The path being written now.
    busy: Option<PathBuf>,
    done: Vec<Done>,
    quit: bool,
}

struct Shared {
    queue: Mutex<Queue>,
    changed: Condvar,
    write: Box<WriteFn>,
    /// Where the pending files are listed ([`PENDING_MARK`]; tests: their own folder or none).
    mark: Option<PathBuf>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Lists the files still on their way (under the queue's lock, so the list follows the queue's order of events).
    fn publish(&self, q: &Queue) {
        let Some(mark) = &self.mark else { return };
        let paths: Vec<&Path> = q.busy.iter().map(PathBuf::as_path).chain(q.jobs.iter().map(|j| j.path.as_path())).collect();
        if paths.is_empty() {
            let _ = std::fs::remove_file(mark);
        } else {
            let list: String = paths.iter().map(|p| format!("{}\n", p.display())).collect();
            let _ = crate::fsutil::replace_file(mark, list.as_bytes());
        }
    }

    fn run(&self, job: &Job) -> Done {
        let t0 = Instant::now();
        let result = (self.write)(job);
        Done { path: job.path.clone(), slot: job.slot, bytes: job.state.len(), ms: t0.elapsed().as_secs_f32() * 1000.0, result }
    }
}

pub struct StateWriter {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl StateWriter {
    /// The writer pocket-core uses: [`write`].
    pub fn start() -> StateWriter {
        let mark = PathBuf::from(PENDING_MARK);
        // A list a crashed pocket-core left behind lists nothing that is still coming.
        let _ = std::fs::remove_file(&mark);
        Self::start_marked(|job| write(&job.path, &job.state, job.preview.as_ref()), Some(mark))
    }

    /// [`start`](Self::start), and what reaches the card is entered as this session's own moment: the exit watchdog may fall
    /// back on those (`moments::Rescue::promote`).
    pub fn start_noting(captures: &crate::moments::Captures) -> StateWriter {
        let mark = PathBuf::from(PENDING_MARK);
        let _ = std::fs::remove_file(&mark);
        let captures = captures.clone();
        Self::start_marked(move |job| {
            write(&job.path, &job.state, job.preview.as_ref())?;
            captures.note(&job.path, &job.state);
            Ok(())
        }, Some(mark))
    }

    /// With another way to write (tests: a slow or failing card).
    pub fn start_with(write: impl Fn(&Job) -> io::Result<()> + Send + Sync + 'static) -> StateWriter {
        Self::start_marked(write, None)
    }

    fn start_marked(write: impl Fn(&Job) -> io::Result<()> + Send + Sync + 'static, mark: Option<PathBuf>) -> StateWriter {
        let shared = Arc::new(Shared { queue: Mutex::new(Queue::default()), changed: Condvar::new(), write: Box::new(write), mark });
        let s = shared.clone();
        let thread = std::thread::Builder::new().name("state-writer".into()).spawn(move || worker(&s)).ok();
        if thread.is_none() {
            eprintln!("state writer: no thread; slot saves are written on the game thread");
        }
        StateWriter { shared, thread }
    }

    /// Hands a state over; returns at once unless [`MAX_WAITING`] states already wait (then it waits for room). Without
    /// a thread the state is written here, as before.
    pub fn submit(&self, job: Job) {
        if self.thread.is_none() {
            let done = self.shared.run(&job);
            self.shared.lock().done.push(done);
            return;
        }
        let mut q = self.shared.lock();
        // The older save of this slot is dropped, the newer one goes to the back: files reach the card in the order
        // they were taken (the exit watchdog's fallback picks the newest one written, `moments::Captures`).
        q.jobs.retain(|j| j.path != job.path);
        while q.jobs.len() >= MAX_WAITING {
            q = self.shared.changed.wait(q).unwrap_or_else(|e| e.into_inner());
        }
        q.jobs.push_back(job);
        self.shared.publish(&q);
        drop(q);
        self.shared.changed.notify_all();
    }

    /// Whether a state for `path` waits or is being written (it may not be on the card yet).
    pub fn pending(&self, path: &Path) -> bool {
        let q = self.shared.lock();
        q.busy.as_deref() == Some(path) || q.jobs.iter().any(|j| j.path == path)
    }

    /// Waits until everything handed over is on the card (or failed). Returns at once when nothing is pending; true when
    /// it waited.
    pub fn wait(&self) -> bool {
        self.wait_noting(|| {})
    }

    /// [`wait`](Self::wait), calling `each` whenever a write finished (pocket-core: progress for the stall guard, so a
    /// Load behind two big saves isn't taken for a hung game).
    pub fn wait_noting(&self, mut each: impl FnMut()) -> bool {
        let mut q = self.shared.lock();
        let waits = !q.jobs.is_empty() || q.busy.is_some();
        let t0 = Instant::now();
        let mut seen = q.done.len();
        while !q.jobs.is_empty() || q.busy.is_some() {
            q = self.shared.changed.wait(q).unwrap_or_else(|e| e.into_inner());
            if q.done.len() != seen {
                seen = q.done.len();
                each();
            }
        }
        if waits {
            println!("state writer: waited {:.0} ms for a slot save to reach the card", t0.elapsed().as_secs_f32() * 1000.0);
        }
        waits
    }

    /// The writes finished since the last call, oldest first.
    pub fn finished(&self) -> Vec<Done> {
        std::mem::take(&mut self.shared.lock().done)
    }
}

impl Drop for StateWriter {
    /// Everything handed over is written before the process may end: these are the player's own saves.
    fn drop(&mut self) {
        self.wait();
        self.shared.lock().quit = true;
        self.shared.changed.notify_all();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn worker(s: &Shared) {
    let mut q = s.lock();
    loop {
        if q.quit {
            return;
        }
        let Some(job) = q.jobs.pop_front() else {
            q = s.changed.wait(q).unwrap_or_else(|e| e.into_inner());
            continue;
        };
        q.busy = Some(job.path.clone());
        drop(q);
        // Room for the next one at once: a save waiting for room goes on while this one is written.
        s.changed.notify_all();
        let done = s.run(&job);
        drop(job);
        q = s.lock();
        q.busy = None;
        q.done.push(done);
        s.publish(&q);
        s.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    fn job(path: &Path, byte: u8, slot: usize) -> Job {
        Job { path: path.to_path_buf(), state: vec![byte; 1000], preview: None, slot }
    }

    /// A card that takes `ms` per state, and can be held still until released.
    fn slow_card(ms: u64, hold: Arc<AtomicBool>) -> impl Fn(&Job) -> io::Result<()> + Send + Sync + 'static {
        move |j: &Job| {
            while hold.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(2));
            }
            std::thread::sleep(Duration::from_millis(ms));
            write(&j.path, &j.state, j.preview.as_ref())
        }
    }

    /// The pause menu refused Load on a slot whose first save was still being written, and a sleep's
    /// 10 s wait ran out behind a big slot save. pocket-ui sees what is on its way in the list, and the list goes once
    /// the card has it.
    #[test]
    fn pending_saves_are_listed_for_pocket_ui_until_they_land() {
        let d = TestDir::new("state-writer-mark");
        let (path, mark) = (d.join("Game.pstate2"), d.join("writes"));
        let hold = Arc::new(AtomicBool::new(true));
        let w = StateWriter::start_marked(slow_card(0, hold.clone()), Some(mark.clone()));
        assert!(!mark.exists(), "nothing listed before a save");
        w.submit(job(&path, 7, 1));
        assert!(pending_in(&mark, &path), "a save on its way is listed for the pause menu's Load");
        assert!(!pending_in(&mark, &d.join("Game.pstate3")), "another slot is not");
        hold.store(false, Ordering::SeqCst);
        w.wait();
        assert!(!mark.exists(), "the list goes once the card has every save");
        assert!(path.exists());
    }

    #[test]
    fn a_slot_save_returns_before_the_card_has_it_and_lands_whole() {
        let d = TestDir::new("state-writer-async");
        let path = d.join("Game.pstate1");
        let hold = Arc::new(AtomicBool::new(true));
        let w = StateWriter::start_with(slow_card(0, hold.clone()));
        let t0 = Instant::now();
        w.submit(job(&path, 7, 0));
        assert!(t0.elapsed() < Duration::from_millis(500), "the game thread must not wait for the card");
        assert!(w.pending(&path), "a load must know the slot is still on its way");
        assert!(!path.exists() && w.finished().is_empty(), "no toast before the state is on the card");
        hold.store(false, Ordering::SeqCst);
        w.wait();
        assert!(!w.pending(&path));
        assert_eq!(std::fs::read(&path).unwrap(), vec![7; 1000]);
        let done = w.finished();
        assert_eq!(done.len(), 1);
        assert!(done[0].result.is_ok() && done[0].slot == 0 && done[0].bytes == 1000);
    }

    #[test]
    fn a_newer_save_to_the_same_slot_wins_and_saves_land_in_the_order_taken() {
        let d = TestDir::new("state-writer-order");
        let (one, two) = (d.join("Game.pstate1"), d.join("Game.pstate2"));
        let hold = Arc::new(AtomicBool::new(true));
        let w = StateWriter::start_with(slow_card(0, hold.clone()));
        w.submit(job(&one, 1, 0));
        // Wait until the first is being written, so the next ones queue behind it.
        while w.shared.lock().busy.is_none() {
            std::thread::sleep(Duration::from_millis(1));
        }
        w.submit(job(&two, 2, 1));
        w.submit(job(&two, 3, 1));
        assert_eq!(w.shared.lock().jobs.len(), 1, "the older save of slot 2 waits no more");
        let h = hold.clone();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            h.store(false, Ordering::SeqCst);
        });
        // No room beside slot 2's save: this one waits until the card takes the next.
        w.submit(job(&one, 4, 0));
        release.join().unwrap();
        w.wait();
        assert_eq!(std::fs::read(&one).unwrap(), vec![4; 1000], "the newest save of slot 1 is the one on the card");
        assert_eq!(std::fs::read(&two).unwrap(), vec![3; 1000], "the newest save of slot 2 is the one on the card");
        let order: Vec<_> = w.finished().iter().map(|d| d.slot).collect();
        assert_eq!(order, [0, 1, 0], "first in, first out; the replaced save of slot 2 was never written");
    }

    #[test]
    fn a_save_replacing_a_waiting_one_goes_behind_saves_taken_before_it() {
        let d = TestDir::new("state-writer-reorder");
        let (a, b, c) = (d.join("Game.pstate1"), d.join("Game.pstate2"), d.join("Game.pstate3"));
        let hold = Arc::new(AtomicBool::new(true));
        let w = Arc::new(StateWriter::start_with(slow_card(0, hold.clone())));
        w.submit(job(&c, 9, 2));
        while w.shared.lock().busy.is_none() {
            std::thread::sleep(Duration::from_millis(1));
        }
        w.submit(job(&a, 1, 0));
        // B is taken after A, then A again: A's newer state must land after B.
        let (w2, b2, a2) = (w.clone(), b.clone(), a.clone());
        let later = std::thread::spawn(move || {
            w2.submit(job(&b2, 2, 1));
            w2.submit(job(&a2, 3, 0));
        });
        std::thread::sleep(Duration::from_millis(30));
        hold.store(false, Ordering::SeqCst);
        later.join().unwrap();
        w.wait();
        let order: Vec<_> = w.finished().iter().map(|d| (d.slot, std::fs::read(&d.path).unwrap()[0])).collect();
        assert_eq!(order.last(), Some(&(0, 3)), "the newest state is written last: {order:?}");
        assert_eq!(std::fs::read(&a).unwrap(), vec![3; 1000]);
    }

    #[test]
    fn waiting_notes_every_finished_write() {
        let d = TestDir::new("state-writer-noting");
        let hold = Arc::new(AtomicBool::new(true));
        let w = StateWriter::start_with(slow_card(5, hold.clone()));
        w.submit(job(&d.join("Game.pstate1"), 1, 0));
        w.submit(job(&d.join("Game.pstate2"), 2, 1));
        hold.store(false, Ordering::SeqCst);
        let mut noted = 0;
        assert!(w.wait_noting(|| noted += 1));
        assert!(noted >= 1, "the stall guard hears of each save that reached the card");
        assert!(!w.wait(), "nothing pending: no wait");
    }

    #[test]
    fn a_failed_write_keeps_the_old_state_and_is_reported() {
        let d = TestDir::new("state-writer-fail");
        let path = d.join("Game.pstate1");
        std::fs::write(&path, b"older").unwrap();
        let w = StateWriter::start_with(|_| Err(io::Error::from_raw_os_error(libc::ENOSPC)));
        w.submit(job(&path, 9, 0));
        w.wait();
        assert_eq!(std::fs::read(&path).unwrap(), b"older");
        let done = w.finished();
        assert!(done.len() == 1 && done[0].result.is_err(), "the player must hear that the slot was not saved");
    }

    #[test]
    fn dropping_the_writer_writes_what_waits_first() {
        let d = TestDir::new("state-writer-drop");
        let paths: Vec<_> = (0..3).map(|i| d.join(format!("Game.pstate{}", i + 1))).collect();
        let w = StateWriter::start_with(slow_card(20, Arc::new(AtomicBool::new(false))));
        for (i, p) in paths.iter().enumerate() {
            w.submit(job(p, i as u8, i));
        }
        drop(w);
        for (i, p) in paths.iter().enumerate() {
            assert_eq!(std::fs::read(p).unwrap(), vec![i as u8; 1000], "a quit never loses a slot save");
        }
    }

    #[test]
    fn saves_faster_than_the_card_wait_for_room() {
        let d = TestDir::new("state-writer-room");
        let hold = Arc::new(AtomicBool::new(true));
        let w = Arc::new(StateWriter::start_with(slow_card(0, hold.clone())));
        for i in 0..=MAX_WAITING {
            w.submit(job(&d.join(format!("Game.pstate{}", i + 1)), 1, i));
        }
        while w.shared.lock().busy.is_none() {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(w.shared.lock().jobs.len(), MAX_WAITING);
        let w2 = w.clone();
        let extra = d.join("Game.pstate9");
        let e2 = extra.clone();
        let t = std::thread::spawn(move || w2.submit(job(&e2, 5, 8)));
        std::thread::sleep(Duration::from_millis(50));
        assert!(!t.is_finished(), "a fourth state in memory waits for room");
        hold.store(false, Ordering::SeqCst);
        t.join().unwrap();
        w.wait();
        assert_eq!(std::fs::read(&extra).unwrap(), vec![5; 1000]);
    }

    #[test]
    fn the_preview_is_written_with_the_state() {
        let d = TestDir::new("state-writer-preview");
        let path = d.join("Game.pstate1");
        let frame = Frame { width: 2, height: 2, pitch: 4, format: crate::libretro::PIXEL_RGB565, data: vec![0xff; 8] };
        let w = StateWriter::start();
        w.submit(Job { path: path.clone(), state: vec![1; 64], preview: Some(frame), slot: 0 });
        w.wait();
        assert!(crate::slots::preview_path(&path).is_file());
        assert_eq!(std::fs::read(&path).unwrap(), vec![1; 64]);
    }

    /// The host harness for the Brick finding (`cargo test --lib state_writer::tests::measure -- --ignored --nocapture`):
    /// how long a slot save holds the game thread before (written there) and now (handed over), and where the writer's
    /// time goes. State-like bytes (half zeros, half noise), 16 MB as N64 and 40 MB as PSP.
    #[test]
    #[ignore = "measurement, prints numbers"]
    fn measure_slot_save_time() {
        use std::io::Write;
        let d = TestDir::new("state-writer-measure");
        let ms = |t: Instant| t.elapsed().as_secs_f64() * 1000.0;
        let frame = Frame { width: 640, height: 480, pitch: 640 * 4, format: crate::libretro::PIXEL_XRGB8888, data: vec![0x5a; 640 * 480 * 4] };
        for (name, mb) in [("N64", 16usize), ("PSP", 40)] {
            let mut seed = 0x2545_f491_u32;
            let state: Vec<u8> = (0..mb << 20).map(|i| if (i >> 12) % 2 == 0 { 0 } else { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed as u8 }).collect();
            let path = d.join(format!("{name}.pstate1"));
            // Before: everything on the game thread.
            let t = Instant::now();
            write(&path, &state, Some(&frame)).unwrap();
            let before = ms(t);
            // Where it goes.
            let t = Instant::now();
            let png = crate::timeline::encode_png(&frame).unwrap();
            let png_ms = ms(t);
            let mut f = std::fs::File::create(d.join("raw")).unwrap();
            let t = Instant::now();
            f.write_all(&state).unwrap();
            let write_ms = ms(t);
            let t = Instant::now();
            f.sync_all().unwrap();
            let sync_ms = ms(t);
            let t = Instant::now();
            let packed = miniz_oxide::deflate::compress_to_vec(&state, 1);
            let compress_ms = ms(t);
            // After: the game thread hands it over.
            let w = StateWriter::start();
            let job = Job { path: path.clone(), state: state.clone(), preview: Some(frame.clone()), slot: 0 };
            let t = Instant::now();
            w.submit(job);
            let after = ms(t);
            w.wait();
            let done = w.finished().pop().unwrap();
            println!(
                "{name} {mb} MB: game thread held {before:.1} ms before, {after:.3} ms now (writer {:.1} ms); \
                 preview PNG {png_ms:.1} ms ({} KB), write {write_ms:.1} ms, fsync {sync_ms:.1} ms; \
                 exit save's compress (level 1) {compress_ms:.1} ms to {} MB",
                done.ms, png.len() / 1024, packed.len() >> 20
            );
        }
    }
}
