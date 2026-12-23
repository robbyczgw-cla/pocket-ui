//! Shelf jobs yield the card to games and updates.
//! A syscall already in the kernel can finish. The reader issues no further
//! reads or seeks once it observes cancellation, including inside a file.
use std::cell::Cell;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, Mutex, Weak};
use std::sync::atomic::{AtomicU64, Ordering};

pub(crate) const READ_SIZE: usize = 64 * 1024;

const GAME: u64 = 1;
const UPDATE: u64 = 2;
const PAUSES: u64 = GAME | UPDATE;
const GENERATION: u64 = PAUSES + 1;

// A generation change invalidates old readers even if the pause has already ended.
static STATE: AtomicU64 = AtomicU64::new(0);
static UPDATES: Mutex<usize> = Mutex::new(0);
static UNPAUSE_HOOKS: Mutex<Vec<Weak<dyn Fn() + Send + Sync>>> = Mutex::new(Vec::new());

/// Keeps an unpause notification callback registered until dropped.
pub struct UnpauseHook {
    _keep: Arc<dyn Fn() + Send + Sync>,
}

/// Registers a callback invoked whenever background I/O transitions from paused to unpaused.
/// Workers hold the returned guard so they can park on a `Condvar` without periodic polling.
pub fn on_unpause(wake: impl Fn() + Send + Sync + 'static) -> UnpauseHook {
    let keep: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
    let mut hooks = UNPAUSE_HOOKS.lock().unwrap_or_else(|e| e.into_inner());
    hooks.retain(|w| w.strong_count() > 0);
    hooks.push(Arc::downgrade(&keep));
    UnpauseHook { _keep: keep }
}

fn notify_unpaused() {
    let live: Vec<Arc<dyn Fn() + Send + Sync>> = {
        let mut hooks = UNPAUSE_HOOKS.lock().unwrap_or_else(|e| e.into_inner());
        let mut live = Vec::with_capacity(hooks.len());
        hooks.retain(|w| match w.upgrade() {
            Some(f) => {
                live.push(f);
                true
            }
            None => false,
        });
        live
    };
    for wake in live {
        wake();
    }
}
thread_local! {
    static JOB: Cell<Option<u64>> = const { Cell::new(None) };
    /// Update pauses taken on this thread ([`pauses_taken_here`]).
    static TAKEN: Cell<u64> = const { Cell::new(0) };
}

fn set_pause(reason: u64, on: bool) {
    let changed = STATE.fetch_update(Ordering::AcqRel, Ordering::Acquire, |at| {
        ((at & reason != 0) != on).then(|| at.wrapping_add(GENERATION) ^ reason)
    });
    if let Ok(prev) = changed {
        let next = prev.wrapping_add(GENERATION) ^ reason;
        if prev & PAUSES != 0 && next & PAUSES == 0 {
            notify_unpaused();
        }
    }
}

pub(crate) fn set_game_on(on: bool) {
    set_pause(GAME, on);
}

pub(crate) fn game_on() -> bool {
    STATE.load(Ordering::Acquire) & GAME != 0
}

pub fn paused() -> bool {
    STATE.load(Ordering::Acquire) & PAUSES != 0
}

/// An update keeps the card until the last overlapping update operation finishes.
pub struct UpdatePause { _private: () }

pub fn pause_for_update() -> UpdatePause {
    TAKEN.set(TAKEN.get() + 1);
    let mut count = UPDATES.lock().unwrap();
    *count += 1;
    if *count == 1 { set_pause(UPDATE, true); }
    UpdatePause { _private: () }
}

impl Drop for UpdatePause {
    fn drop(&mut self) {
        let mut count = UPDATES.lock().unwrap();
        *count -= 1;
        if *count == 0 { set_pause(UPDATE, false); }
    }
}

/// How many update pauses this thread has taken: a test can tell that a step took none (the shelf's update look
/// only reads the signed list over HTTPS and leaves the card to the shelf's jobs, `app_update_hint`), without the
/// other tests' pauses that run beside it.
pub fn pauses_taken_here() -> u64 {
    TAKEN.get()
}

/// Why a shelf job lost the card, for its log line: what holds the card now, or that a game or an update had it
/// meanwhile and has let go already.
pub fn why_stopped() -> &'static str {
    why(STATE.load(Ordering::Acquire))
}

fn why(state: u64) -> &'static str {
    if state & GAME != 0 {
        "a game started"
    } else if state & UPDATE != 0 {
        "an update needs the card"
    } else {
        "a game or an update had the card meanwhile"
    }
}

struct Scope(Option<u64>);
impl Drop for Scope {
    fn drop(&mut self) {
        JOB.set(self.0);
    }
}

/// A completed shelf job can publish its result. Cancelled jobs can be queued again.
pub fn job<T>(run: impl FnOnce() -> T) -> Option<T> {
    let start = JOB.get().unwrap_or_else(|| STATE.load(Ordering::Acquire));
    let _scope = Scope(JOB.replace(Some(start)));
    check().ok()?;
    let result = run();
    check().ok().map(|()| result)
}

pub(crate) fn check() -> io::Result<()> {
    if JOB.get().is_some_and(|start| start & PAUSES != 0 || start != STATE.load(Ordering::Acquire)) {
        return Err(stop_error());
    }
    Ok(())
}

/// Whether a currently scoped shelf job lost access to the card.
pub fn cancelled() -> bool {
    check().is_err()
}

fn stop_error() -> io::Error {
    // Read::read_exact retries Interrupted.
    io::Error::other("shelf reader interrupted")
}

/// Checks for cancellation before each bounded read and each seek. An explicit predicate
/// also lets Identify stop for reasons other than a game.
pub(crate) struct Reader<R, F> {
    inner: R,
    stop: F,
}

impl<R, F: Fn() -> bool> Reader<R, F> {
    pub(crate) fn new(inner: R, stop: F) -> Self {
        Self { inner, stop }
    }

    pub(crate) fn into_inner(self) -> R {
        self.inner
    }

    fn check(&self) -> io::Result<()> {
        check()?;
        if (self.stop)() { Err(stop_error()) } else { Ok(()) }
    }
}

impl<R: Read, F: Fn() -> bool> Read for Reader<R, F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.check()?;
        let limit = buf.len().min(READ_SIZE);
        self.inner.read(&mut buf[..limit])
    }
}

impl<R: Seek, F: Fn() -> bool> Seek for Reader<R, F> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.check()?;
        self.inner.seek(pos)
    }
}

impl<F: Fn() -> bool> Reader<fs::File, F> {
    pub(crate) fn metadata(&self) -> io::Result<fs::Metadata> {
        self.check()?;
        self.inner.metadata()
    }
}

fn not_stopped() -> bool { false }

pub(crate) type File = Reader<fs::File, fn() -> bool>;

pub(crate) fn open(path: impl AsRef<Path>) -> io::Result<File> {
    open_until(path, not_stopped as fn() -> bool)
}

pub(crate) fn open_until<F: Fn() -> bool>(path: impl AsRef<Path>, stop: F) -> io::Result<Reader<fs::File, F>> {
    check()?;
    if stop() { return Err(stop_error()); }
    fs::File::open(path).map(|file| Reader::new(file, stop))
}

/// Opens a regular file without blocking on FIFOs or special device nodes.
/// When `no_follow` is true, refuses symlinks at the final component (`O_NOFOLLOW` on Unix).
/// Always verifies `fstat` (`file.metadata()?.is_file()`) on the opened handle before returning.
pub(crate) fn open_regular_until<F: Fn() -> bool>(
    path: impl AsRef<Path>,
    no_follow: bool,
    stop: F,
) -> io::Result<Option<Reader<fs::File, F>>> {
    check()?;
    if stop() {
        return Err(stop_error());
    }
    let path = path.as_ref();
    let sym = fs::symlink_metadata(path)?;
    if no_follow {
        if !sym.file_type().is_file() {
            return Ok(None);
        }
    } else if sym.file_type().is_symlink() {
        if !fs::metadata(path)?.is_file() {
            return Ok(None);
        }
    } else if !sym.file_type().is_file() {
        return Ok(None);
    }

    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut flags = libc::O_NONBLOCK;
        if no_follow {
            flags |= libc::O_NOFOLLOW;
        }
        opts.custom_flags(flags);
    }
    let file = match opts.open(path) {
        Ok(f) => f,
        #[cfg(unix)]
        Err(e) if no_follow && e.raw_os_error() == Some(libc::ELOOP) => return Ok(None),
        Err(e) => return Err(e),
    };
    if !file.metadata()?.is_file() {
        return Ok(None);
    }
    Ok(Some(Reader::new(file, stop)))
}

pub(crate) fn metadata(path: impl AsRef<Path>) -> io::Result<fs::Metadata> {
    check()?;
    fs::metadata(path)
}

pub fn exists(path: impl AsRef<Path>) -> bool {
    metadata(path).is_ok()
}

pub(crate) fn canonicalize(path: impl AsRef<Path>) -> io::Result<std::path::PathBuf> {
    check()?;
    fs::canonicalize(path)
}

pub(crate) fn is_file(path: impl AsRef<Path>) -> bool {
    metadata(path).is_ok_and(|m| m.is_file())
}

pub(crate) fn is_dir(path: impl AsRef<Path>) -> bool {
    metadata(path).is_ok_and(|m| m.is_dir())
}

pub(crate) fn metadata_stamp(m: &fs::Metadata) -> Option<(u64, u64)> {
    if !m.is_file() {
        return None;
    }
    let mtime = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    Some((m.len(), mtime))
}

/// Reads at most `max` bytes from `reader`, returning `Ok(None)` if the stream yields more than `max` bytes.
pub(crate) fn read_bounded(mut reader: impl Read, max: u64) -> io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    let limit = max.saturating_add(1);
    (&mut reader).take(limit).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Ok(None);
    }
    Ok(Some(bytes))
}

/// Opens a regular file via [`open_regular_until`], checks its open-handle size against `max`, reads at most
/// `max` bytes via [`read_bounded`], and confirms the read length and open-handle `(len, mtime)` stay unchanged
/// afterwards. Returns `Ok(None)` for non-regular files, oversized files, or files modified mid-read.
pub(crate) fn read_regular_bounded(path: impl AsRef<Path>, max: u64) -> io::Result<Option<((u64, u64), Vec<u8>)>> {
    let Some(mut file) = open_regular_until(path, false, not_stopped as fn() -> bool)? else {
        return Ok(None);
    };
    let before = file.metadata()?;
    let Some(before_stamp) = metadata_stamp(&before) else {
        return Ok(None);
    };
    if before_stamp.0 > max {
        return Ok(None);
    }
    let Some(bytes) = read_bounded(&mut file, max)? else {
        return Ok(None);
    };
    let after = file.metadata()?;
    let Some(after_stamp) = metadata_stamp(&after) else {
        return Ok(None);
    };
    if bytes.len() as u64 != before_stamp.0 || after_stamp != before_stamp {
        return Ok(None);
    }
    Ok(Some((before_stamp, bytes)))
}

pub(crate) fn read(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    if JOB.get().is_none() { return fs::read(path); }
    let mut bytes = Vec::new();
    open(path)?.read_to_end(&mut bytes)?;
    Ok(bytes)
}

pub(crate) fn read_to_string(path: impl AsRef<Path>) -> io::Result<String> {
    if JOB.get().is_none() { return fs::read_to_string(path); }
    let mut text = String::new();
    open(path)?.read_to_string(&mut text)?;
    Ok(text)
}

pub(crate) struct ReadDir(fs::ReadDir);
impl Iterator for ReadDir {
    type Item = io::Result<fs::DirEntry>;

    fn next(&mut self) -> Option<Self::Item> {
        check().ok()?;
        self.0.next()
    }
}

pub(crate) fn read_dir(path: impl AsRef<Path>) -> io::Result<ReadDir> {
    check()?;
    fs::read_dir(path).map(ReadDir)
}

#[cfg(test)]
pub(crate) fn after_launch_request<T>(read: impl FnOnce() -> T) -> T {
    let _lock = crate::covers::READER_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let mut result = None;
    job(|| {
        set_game_on(true);
        set_game_on(false);
        result = Some(read());
    });
    result.expect("the job had started before the launch request")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stopped_job_names_what_took_the_card() {
        assert_eq!(why(GAME), "a game started");
        assert_eq!(why(GAME | UPDATE), "a game started");
        assert_eq!(why(UPDATE + 3 * GENERATION), "an update needs the card");
        assert_eq!(why(2 * GENERATION), "a game or an update had the card meanwhile");
    }

    #[test]
    fn pauses_are_counted_on_the_thread_that_takes_them() {
        // The pause moves the generation: the other readers' tests hold this lock for that.
        let _lock = crate::covers::READER_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let before = pauses_taken_here();
        drop(pause_for_update());
        assert_eq!(pauses_taken_here(), before + 1);
        assert_eq!(std::thread::spawn(pauses_taken_here).join().unwrap(), 0, "another thread took none");
    }

    #[test]
    fn file_source_rule_background_reads_have_the_same_bytes_and_errors() {
        let dir = crate::testutil::TestDir::new("shelf-reader-bytes");
        let path = dir.join("fixture");
        let _lock = crate::covers::READER_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let missing = job(|| read(&path)).unwrap().unwrap_err();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
        let whole = b"valid UTF-8\n".as_slice();
        let mut flipped = whole.to_vec();
        flipped[1] ^= 0x20;
        for bytes in [b"".as_slice(), &whole[..4], &flipped, whole, b"\xff\xfe"] {
            fs::write(&path, bytes).unwrap();
            assert_eq!(job(|| read(&path).unwrap()).unwrap(), bytes);
            let text = job(|| read_to_string(&path)).unwrap();
            assert_eq!(text.as_deref().ok(), std::str::from_utf8(bytes).ok());
        }
    }

    #[test]
    fn r36s_readers_a_cancelled_job_cannot_read_seek_walk_or_stat() {
        let dir = crate::testutil::TestDir::new("shelf-reader-gate");
        let path = dir.join("game.n64");
        std::fs::write(&path, b"fixture").unwrap();
        let _lock = crate::covers::READER_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let discarded = job(|| {
            let mut file = open(&path).unwrap();
            let mut entries = read_dir(&dir).unwrap();
            let mut bytes = [0; 4];
            file.read_exact(&mut bytes).unwrap();
            assert_eq!(&bytes, b"fixt");
            set_game_on(true);
            set_game_on(false);
            assert!(file.read_exact(&mut bytes).is_err());
            assert!(file.seek(SeekFrom::Start(0)).is_err());
            assert!(entries.next().is_none());
            assert!(metadata(&path).is_err());
        });
        assert!(discarded.is_none());
        assert_eq!(job(|| read(&path).unwrap()), Some(b"fixture".to_vec()));
    }

    #[test]
    fn r36s_fix_a_overlapping_search_install_and_game_keep_the_card_paused() {
        let _lock = crate::covers::READER_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let discarded = job(|| {
            let mut file = Reader::new(std::io::Cursor::new(b"fixture"), || false);
            let mut bytes = [0; 4];
            file.read_exact(&mut bytes).unwrap();
            let search = pause_for_update();
            let install = pause_for_update();
            assert!(file.read_exact(&mut bytes).is_err());
            drop(search);
            assert!(paused() && !game_on());
            set_game_on(true);
            drop(install);
            assert!(paused() && game_on());
            set_game_on(false);
            assert!(!paused());
            assert!(file.seek(SeekFrom::Start(0)).is_err());
        });
        assert!(discarded.is_none());
        assert_eq!(job(|| 7), Some(7));
    }

    #[test]
    fn r36s_readers_one_file_read_is_bounded_and_cancellation_is_not_retried() {
        let source = std::io::Cursor::new(vec![1; READ_SIZE * 3]);
        let stop = std::cell::Cell::new(false);
        let mut reader = Reader::new(source, || stop.get());
        let mut bytes = vec![0; READ_SIZE * 3];
        assert_eq!(reader.read(&mut bytes).unwrap(), READ_SIZE);
        stop.set(true);
        assert!(reader.read_exact(&mut bytes).is_err());
        assert_eq!(reader.inner.position(), READ_SIZE as u64);
    }

    #[test]
    fn on_unpause_notifies_only_when_last_pause_clears_and_prunes_dropped_hooks() {
        use std::sync::atomic::AtomicUsize;

        let _lock = crate::covers::READER_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let live_hits = Arc::new(AtomicUsize::new(0));
        let dead_hits = Arc::new(AtomicUsize::new(0));
        let live_guard = {
            let hits = live_hits.clone();
            on_unpause(move || { hits.fetch_add(1, Ordering::SeqCst); })
        };
        let dead_guard = {
            let hits = dead_hits.clone();
            on_unpause(move || { hits.fetch_add(1, Ordering::SeqCst); })
        };
        drop(dead_guard);

        let update = pause_for_update();
        set_game_on(true);
        drop(update);
        assert_eq!(live_hits.load(Ordering::SeqCst), 0, "still paused by game");
        set_game_on(false);
        assert_eq!(live_hits.load(Ordering::SeqCst), 1, "notified once all pauses cleared");
        assert_eq!(dead_hits.load(Ordering::SeqCst), 0, "dropped hook must not run");
        drop(live_guard);
    }

    #[test]
    fn read_bounded_caps_stream_reads_and_rejects_oversized_or_non_regular_sources() {
        struct CountingStream {
            byte: u8,
            remaining: usize,
            pulled: usize,
        }
        impl Read for CountingStream {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                let n = buf.len().min(self.remaining);
                buf[..n].fill(self.byte);
                self.remaining -= n;
                self.pulled += n;
                Ok(n)
            }
        }

        // Exact boundary passes; 1 byte over limit is discarded.
        assert_eq!(read_bounded(io::Cursor::new(vec![0xAB; 1024]), 1024).unwrap().map(|v| v.len()), Some(1024));
        assert_eq!(read_bounded(io::Cursor::new(vec![0xAB; 1025]), 1024).unwrap(), None);

        // An oversized stream (simulating a growing or swapped file) stops strictly at max + 1 bytes.
        let limit = 64 * 1024 + 17;
        let mut oversized = CountingStream { byte: 0x55, remaining: limit as usize + 128 * 1024, pulled: 0 };
        assert_eq!(read_bounded(&mut oversized, limit).unwrap(), None);
        assert_eq!(oversized.pulled as u64, limit + 1, "must never read past max + 1 bytes");

        // Regular files at and over the limit.
        let dir = crate::testutil::TestDir::new("bounded-regular");
        let exact = dir.join("exact.sav");
        let over = dir.join("over.sav");
        fs::write(&exact, vec![7u8; 512]).unwrap();
        fs::write(&over, vec![7u8; 513]).unwrap();
        let (st, bytes) = read_regular_bounded(&exact, 512).unwrap().expect("exact-size file must pass");
        assert_eq!(st.0, 512);
        assert_eq!(bytes.len(), 512);
        assert_eq!(read_regular_bounded(&over, 512).unwrap(), None, "oversized regular file must be discarded");

        #[cfg(unix)]
        {
            use std::ffi::CString;
            use std::os::unix::ffi::OsStrExt;
            let fifo = dir.join("pipe.sav");
            let cpath = CString::new(fifo.as_os_str().as_bytes()).unwrap();
            let rc = unsafe { libc::mkfifo(cpath.as_ptr(), 0o600) };
            assert_eq!(rc, 0, "mkfifo should succeed in temp dir");
            assert_eq!(read_regular_bounded(&fifo, 512).unwrap(), None, "FIFO must be rejected without blocking");
        }
    }
}
