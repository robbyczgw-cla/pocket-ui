//! Where the time to the first shelf frame goes: `mark` notes a step of pocket-ui's start, `report` gives them as one
//! log line next to "first frame after" (docs/dev/start-time.md, Start time). A handful of `Instant`s in a mutex, written
//! only during the start; costs nothing measurable.

use std::sync::{Mutex, OnceLock, atomic::{AtomicBool, Ordering}};
use std::path::PathBuf;
use std::time::{Duration, Instant};

static MARKS: Mutex<Vec<(&'static str, Instant)>> = Mutex::new(Vec::new());
static N64_START: OnceLock<Instant> = OnceLock::new();
static N64_PRESENTED: AtomicBool = AtomicBool::new(false);

pub fn is_r36s_n64(system: &str) -> bool {
    cfg!(target_os = "linux") && system == "n64" && crate::device::current().model.is_some_and(|m| m.is_rk3326())
}

/// The usual summary only reaches the log after a swap. On the R36S, log N64 phases live, and sample Linux's
/// counters during a long wait so the report still has evidence if the player has to quit or reboot.
///
/// The watch is running before this returns (at most `watch_ready`): a new thread's start waits on a lock the core's
/// dlopen holds for as long as the core takes to load (a futex wait in /proc; glibc's loader lock, which a thread's start
/// takes for its thread-locals). A watch thread first scheduled after the main thread entered dlopen printed nothing for
/// the whole stall it is there for (nightly 27.11.2026, `tests/r36s_n64_start.rs`: 7 of 24 parallel runs on the aarch64 build machine).
pub fn watch_r36s_n64(started: Instant) {
    if N64_START.set(started).is_err() { return; }
    let (ready, is_ready) = std::sync::mpsc::channel();
    let watch = move || {
        let _ = ready.send(());
        std::thread::sleep(Duration::from_secs(3));
        while n64_start_pending() && started.elapsed() < Duration::from_secs(120) {
            let (phase, since) = MARKS.lock().ok().and_then(|m| m.last().copied()).unwrap_or(("process start", started));
            let sample = n64_wait_sample(std::path::Path::new("/proc"));
            println!("n64 start: waiting phase={phase} phase_ms={} {sample}", since.elapsed().as_millis());
            std::thread::sleep(Duration::from_secs(5));
        }
    };
    let spawn = |watch| std::thread::Builder::new().name("n64-start-watch".into()).spawn(watch).map(drop);
    // Tests: the watch thread starts this late, as the scheduler of a busy handheld may start it (`tests/r36s_n64_start.rs`).
    let late = std::env::var_os("POCKET_CORE_TEST").and(std::env::var("POCKET_CORE_TEST_LATE_WATCH_MS").ok()).and_then(|ms| ms.parse().ok());
    let spawned = match late {
        Some(ms) => std::thread::Builder::new().name("n64-watch-late".into()).spawn(move || {
            std::thread::sleep(Duration::from_millis(ms));
            let _ = spawn(watch);
        }).map(drop),
        None => spawn(watch),
    };
    if spawned.is_ok() {
        let _ = is_ready.recv_timeout(watch_ready());
    }
}

/// How long the start waits at most for a watch thread to run (`watch_r36s_n64`, `spawn_ready`); it takes microseconds
/// when the handheld isn't overloaded. Host tests (`POCKET_CORE_TEST`) on a loaded gate host wait longer: a hang guard.
fn watch_ready() -> Duration {
    if std::env::var_os("POCKET_CORE_TEST").is_some() { Duration::from_secs(10) } else { Duration::from_secs(1) }
}

/// A thread that has to run while the core loads (a load watch), returned once it runs (at most `watch_ready`): one
/// that first starts after the core's dlopen began waits for the whole load (`watch_r36s_n64`).
pub fn spawn_ready<T: Send + 'static>(name: &str, f: impl FnOnce() -> T + Send + 'static) -> std::io::Result<std::thread::JoinHandle<T>> {
    let (ready, is_ready) = std::sync::mpsc::channel();
    let thread = std::thread::Builder::new().name(name.into()).spawn(move || {
        let _ = ready.send(());
        f()
    })?;
    let _ = is_ready.recv_timeout(watch_ready());
    Ok(thread)
}

fn n64_wait_sample(proc: &std::path::Path) -> String {
    let stat = std::fs::read_to_string(proc.join("self/stat")).unwrap_or_default();
    let state = stat.rsplit_once(')').and_then(|(_, rest)| rest.split_whitespace().next())
        .filter(|s| matches!(*s, "R" | "S" | "D" | "Z" | "T" | "t" | "X" | "x" | "K" | "W" | "P" | "I")).unwrap_or("?");
    let io = std::fs::read_to_string(proc.join("self/io")).unwrap_or_default();
    let memory = std::fs::read_to_string(proc.join("meminfo")).unwrap_or_default();
    format!("main={state} rchar={} read_bytes={} mem_available_kib={}",
        proc_field(&io, "rchar:"), proc_field(&io, "read_bytes:"), proc_field(&memory, "MemAvailable:"))
}

fn proc_field<'a>(text: &'a str, key: &str) -> &'a str {
    text.lines().find_map(|l| l.strip_prefix(key)?.split_whitespace().next())
        .filter(|v| v.parse::<u64>().is_ok()).unwrap_or("?")
}

pub fn n64_start_pending() -> bool {
    N64_START.get().is_some() && !N64_PRESENTED.load(Ordering::Relaxed)
}

/// Only a successful swap containing the game's picture ends the watch (early blank swaps don't).
pub fn n64_game_presented() {
    if n64_start_pending() {
        mark("first game picture");
        N64_PRESENTED.store(true, Ordering::Relaxed);
    }
}

/// Notes that the step `label` of the start has just ended.
pub fn mark(label: &'static str) {
    let now = Instant::now();
    if let Ok(mut m) = MARKS.lock() {
        if m.len() < 64 {
            m.push((label, now));
        }
    }
    if let Some(started) = N64_START.get().filter(|_| n64_start_pending()) {
        println!("n64 start: {label} at {} ms", now.saturating_duration_since(*started).as_millis());
    }
}

/// "logs 1.2, event loop 3.4, ..." in milliseconds, each step since the one before (the first since `started`).
pub fn report(started: Instant) -> String {
    let Ok(m) = MARKS.lock() else { return String::new() };
    steps(started, &m).iter().map(|(l, d)| format!("{l} {:.1}", d.as_secs_f32() * 1000.0)).collect::<Vec<_>>().join(", ")
}

/// The length of each step.
fn steps(started: Instant, marks: &[(&'static str, Instant)]) -> Vec<(&'static str, Duration)> {
    let mut last = started;
    marks
        .iter()
        .map(|(l, t)| {
            let d = t.saturating_duration_since(last);
            last = (*t).max(last);
            (*l, d)
        })
        .collect()
}

/// CLOCK_MONOTONIC in milliseconds: the same clock in every process, so pocket-ui can hand the moment a game was
/// asked for to pocket-core (`LAUNCHED_AT`) and pocket-core can tell how long it took to its first frame.
pub fn clock_ms() -> f64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: clock_gettime only writes the timespec it is given.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as f64 * 1000.0 + ts.tv_nsec as f64 / 1e6
}

/// Seconds since the kernel started (`/proc/uptime`'s first number), for boot timing lines that line up with the start
/// script's `boot.log` marks. None where there is no such file.
pub fn uptime_secs() -> Option<f64> {
    parse_uptime(&std::fs::read_to_string("/proc/uptime").ok()?)
}

/// The end of a boot timing line: " at uptime 3.214 s, pid 812, card 1204 reads 48210 sectors 912 ms". The card's
/// counters (`/sys/block/mmcblk0/stat`) run from the kernel's start, so the difference of any two lines is what the time
/// between them read, also between pocket-fb's, pocket-ui's and the start script's. What can't be read is left out.
pub fn boot_stamp() -> String {
    boot_stamp_at(uptime_secs())
}

/// `boot_stamp` for something that happened at `uptime`.
fn boot_stamp_at(uptime: Option<f64>) -> String {
    stamp(uptime, std::process::id(), std::fs::read_to_string("/sys/block/mmcblk0/stat").ok().as_deref())
}

/// What is said about the first picture, `after` the start and at `uptime`: both are taken once, before anything is
/// printed, so every line about the picture names the same moment. `report` as [`report`], `began` as [`began`].
pub fn first_picture_lines(after: Duration, uptime: Option<f64>, report: &str, began: Option<&str>) -> Vec<String> {
    let at = uptime.map_or_else(String::new, |u| format!(" at uptime {u:.3}s"));
    let mut lines = vec![format!("first frame after {after:?}{at} ({report} ms)")];
    if let Some(began) = began {
        lines.push(format!("pocket-ui began{began}"));
        lines.push(format!("first picture handed over{}", boot_stamp_at(uptime)));
    }
    lines
}

fn stamp(uptime: Option<f64>, pid: u32, card: Option<&str>) -> String {
    let mut line = uptime.map_or_else(String::new, |u| format!(" at uptime {u:.3} s,"));
    line.push_str(&format!(" pid {pid}"));
    // Fields 1, 3 and 4: reads completed, sectors read, milliseconds spent reading.
    let fields: Option<Vec<u64>> = card.and_then(|c| c.split_whitespace().take(4).map(|f| f.parse().ok()).collect());
    if let Some([reads, _, sectors, ms]) = fields.as_deref() {
        line.push_str(&format!(", card {reads} reads {sectors} sectors {ms} ms"));
    }
    line
}

/// `boot_stamp` of the moment `main` began, for the lines after the first picture.
static BEGAN: OnceLock<String> = OnceLock::new();

/// Notes when this process began (`main`); said later, once there is a picture (`began`).
pub fn note_began() {
    let _ = BEGAN.set(boot_stamp());
}

/// What `note_began` noted.
pub fn began() -> Option<&'static str> {
    BEGAN.get().map(String::as_str)
}

fn parse_uptime(text: &str) -> Option<f64> {
    text.split_whitespace().next()?.parse().ok().filter(|s: &f64| s.is_finite() && *s >= 0.0)
}

/// A slow-load signal on the runtime tmpfs, shared by pocket-core and pocket-ui.
pub fn loading_path() -> std::path::PathBuf {
    std::env::temp_dir().join("pocket-core.loading")
}

/// Keeps the UI informed if loading a core/game exceeds three seconds. Dropping the guard cancels the
/// worker immediately and removes its marker, including when loading fails.
pub struct LoadWatch {
    stop: Option<std::sync::mpsc::Sender<()>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

pub fn watch_load() -> LoadWatch {
    watch_load_at(loading_path(), Duration::from_secs(3))
}

fn watch_load_at(path: std::path::PathBuf, delay: Duration) -> LoadWatch {
    let (stop, rx) = std::sync::mpsc::channel::<()>();
    let worker = spawn_ready("loading", move || {
        if rx.recv_timeout(delay) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
            let _ = std::fs::write(&path, std::process::id().to_string());
            let _ = rx.recv();
        }
        let _ = std::fs::remove_file(&path);
    }).ok();
    LoadWatch { stop: Some(stop), worker }
}

impl Drop for LoadWatch {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(worker) = self.worker.take() { let _ = worker.join(); }
    }
}

/// Environment variable with `clock_ms` at the moment the player started the game (pocket-ui sets it for pocket-core).
pub const LAUNCHED_AT: &str = "POCKET_LAUNCHED_AT";

/// Environment variable with the `clock_ms` until which pocket-core keeps its window back: Cozy's launch animation
/// (Settings > Look > Game start animation) plays over the shelf meanwhile. Unset in Quick.
pub const HOLD_UNTIL: &str = "POCKET_LAUNCH_HOLD_UNTIL";

/// pocket-core's window is still to be held back (`HOLD_UNTIL`). A visible reminder waits for a button; only an animation uses a deadline.
pub fn held() -> bool {
    // A slow or broken preview must never buy an invisible reminder. The UI opts into
    // this handshake; a core that reaches play before the card is ready simply starts as usual.
    if hold_still() && std::env::var_os(HOLD_READY).is_some_and(|p| !std::path::Path::new(&p).exists()) {
        return false;
    }
    let Some(until) = std::env::var(HOLD_UNTIL).ok().and_then(|v| v.parse::<f64>().ok()) else { return false };
    held_at(until, clock_ms(), hold_still())
}

/// `held` at `now` (`clock_ms`) for a deadline `until`.
pub fn held_at(until: f64, now: f64, still: bool) -> bool {
    let left = until - now;
    // A reminder remains readable even after a slow load or a long pause to read the note.
    still || (left > 0.0 && left <= 2000.0)
}

/// pocket-core: whether this refresh runs no frame of the game. Only in a hold that keeps the game still
/// (`HOLD_STILL`), and only once its moment is loaded (`resume_pending`: a 3D core loads it after its first frames,
/// which run hidden as in any hold).
pub fn stands_still(hold: bool, still: bool, resume_pending: bool) -> bool {
    hold && still && !resume_pending
}

/// Environment variable: "1" while the hold is "Where was I?"'s, the game stands still at its moment until a button ends the hold (no frame run, no sound), so nothing of it is missed while the card is read. Without it the game runs silently
/// behind the launch animation, as before.
pub const HOLD_STILL: &str = "POCKET_LAUNCH_HOLD_STILL";

/// Environment variable: "1" when the game stands still through a hold with a deadline, no button awaited: A on the
/// Cabinet's playing TV, whose picture grows to the full screen meanwhile; the game then goes on from that very frame
/// (`showcase`). Its sound comes with the game. Also an open case started on Cozy: its moment waits behind the scene.
pub const HOLD_PAUSE: &str = "POCKET_LAUNCH_HOLD_PAUSE";

/// pocket-core: this start's hold keeps the game still (`HOLD_PAUSE`).
pub fn hold_pause() -> bool {
    std::env::var_os(HOLD_PAUSE).is_some_and(|v| v == "1")
}

/// Optional file set by pocket-ui once the reminder has a decoded launch picture. Missing: no extra hold.
pub const HOLD_READY: &str = "POCKET_LAUNCH_HOLD_READY";

pub fn ready_path() -> std::path::PathBuf {
    skip_path().with_extension("ready")
}

/// pocket-core: the hold keeps the game still (`HOLD_STILL`).
pub fn hold_still() -> bool {
    std::env::var(HOLD_STILL).is_ok_and(|v| v == "1")
}

/// Environment variable with a path: once it exists the launch animation was skipped and the window stops waiting. A
/// button pressed before pocket-core has its pads open is seen by pocket-ui alone.
pub const HOLD_SKIP: &str = "POCKET_LAUNCH_HOLD_SKIP";

/// Where [`HOLD_SKIP`] points, on the runtime's tmpfs: nothing from an earlier start is left there ([`prepare_skip`]).
pub fn skip_path() -> std::path::PathBuf {
    std::env::temp_dir().join("pocket-launch-skip")
}

/// Before a game with a hold starts.
pub fn prepare_skip() {
    let _ = std::fs::remove_file(skip_path());
    let _ = std::fs::remove_file(ready_path());
}

/// pocket-ui: the player skipped the launch animation, the window needn't wait.
pub fn skip_hold() {
    let _ = std::fs::File::create(skip_path());
}

/// pocket-core: whether the player skipped it. One `stat` a frame, while it holds.
pub fn hold_skipped() -> bool {
    std::env::var_os(HOLD_SKIP).is_some_and(|p| std::path::Path::new(&p).exists())
}

/// Whether a button went down since the last call. Buttons already down at the first call don't count: the finger still
/// on the A that started the game. A button let go and pressed again does.
pub fn new_press<const N: usize>(now: &[u16; N], before: &mut Option<[u16; N]>) -> bool {
    let Some(b) = before else {
        *before = Some(*now);
        return false;
    };
    let pressed = now.iter().zip(b.iter()).any(|(n, b)| n & !b != 0);
    *b = *now;
    pressed
}

/// Milliseconds since `LAUNCHED_AT`, if pocket-ui set it.
pub fn since_launch_ms() -> Option<f64> {
    let at: f64 = std::env::var(LAUNCHED_AT).ok()?.parse().ok()?;
    Some(clock_ms() - at)
}

/// `POCKETUI_STARTUP_PROBE=1`: [`preload_display_libs`] before the event loop, as a step of its own.
pub const PROBE_ENV: &str = "POCKETUI_STARTUP_PROBE";

/// Loads the libraries winit opens itself while it builds the event loop (libwayland-client, libxkbcommon), so that
/// the start's log line tells their loading ("display libs", a read from the card when the page cache is cold) from
/// the connection to sway and the rest ("event loop"). They stay loaded; winit's own `dlopen` then finds them. Only
/// with [`PROBE_ENV`]: a measurement aid, it changes nothing else.
#[cfg(target_os = "linux")]
pub fn preload_display_libs() {
    for lib in ["libwayland-client.so.0", "libxkbcommon.so.0"] {
        let t0 = Instant::now();
        // SAFETY: loads a system library as winit's dlopen of it does a moment later; nothing is called from it here.
        match unsafe { libloading::Library::new(lib) } {
            Ok(l) => {
                println!("startup: {lib} loaded in {:?}", t0.elapsed());
                // Never unloaded: the event loop uses it for the life of the process.
                std::mem::forget(l);
            }
            Err(e) => println!("startup: {lib} not loaded: {e}"),
        }
    }
}

/// Jobs that wait for the first frame: None once it was there (later jobs start at once).
type Job = Box<dyn FnOnce() + Send>;
static AFTER_FIRST_FRAME: Mutex<Option<Vec<(&'static str, Job)>>> = Mutex::new(Some(Vec::new()));

/// Runs `job` on a thread of its own once the first frame is on screen ([`first_frame_done`]), or at once when it was
/// already. For what the start used to begin before it that the first frame doesn't need: with a cold page cache
/// (every power-on) each program it starts (`nmcli`, `pactl`) and each file it reads waits for the card in the same
/// queue as the first frame's own reads.
pub fn after_first_frame(name: &'static str, job: impl FnOnce() + Send + 'static) {
    let mut jobs = AFTER_FIRST_FRAME.lock().unwrap_or_else(|e| e.into_inner());
    match jobs.as_mut() {
        Some(list) => list.push((name, Box::new(job))),
        None => {
            drop(jobs);
            spawn_job(name, Box::new(job));
        }
    }
}

/// The first frame is on screen (or won't come): every job [`after_first_frame`] holds starts now. Once.
pub fn first_frame_done() {
    let jobs = AFTER_FIRST_FRAME.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
    for (name, job) in jobs {
        spawn_job(name, job);
    }
}

fn spawn_job(name: &'static str, job: Job) {
    // A job is a closure run once; the slot lets it run here when no thread can be had.
    let slot = std::sync::Arc::new(Mutex::new(Some(job)));
    let theirs = slot.clone();
    let spawned = std::thread::Builder::new().name(name.into()).spawn(move || {
        if let Some(job) = theirs.lock().unwrap_or_else(|e| e.into_inner()).take() {
            job();
        }
    });
    if spawned.is_err() {
        if let Some(job) = slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
            job();
        }
    }
}

/// The first picture has the screen to itself at least this long before the put-off work begins: two frames.
pub const PICTURE_FIRST: Duration = Duration::from_millis(34);
/// Without a picture the work begins this long after the start, or after the view came back.
pub const WITHOUT_PICTURE: Duration = Duration::from_secs(2);

/// What a turn of the event loop does about the start's put-off work ([`StartWork::turn`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Turn {
    Idle,
    /// Nothing yet: look again then.
    At(Instant),
    /// `jobs`: the put-off work. `picture`: what follows the first picture. In this order, each once in a process.
    Now { jobs: bool, picture: bool },
}

/// When the work the start put off runs, and whether the start has settled: a picture was really shown and the work
/// after it is done. Only then is the start confirmed (an update kept, the launcher told, docs/ARCHITECTURE.md, Start).
/// No clock of its own: every method is told the time.
pub struct StartWork {
    since: Instant,
    shown: Option<Instant>,
    /// Android: the view is not in front.
    behind: bool,
    /// The first picture of the process was reported.
    told: bool,
    jobs_done: bool,
    picture_done: bool,
}

impl StartWork {
    pub fn new(since: Instant) -> StartWork {
        StartWork { since, shown: None, behind: false, told: false, jobs_done: false, picture_done: false }
    }

    /// A picture was handed to the screen (never for one that was refused). True for the first of the process.
    pub fn picture_shown(&mut self, now: Instant) -> bool {
        if self.behind {
            return false;
        }
        self.shown.get_or_insert(now);
        !std::mem::replace(&mut self.told, true)
    }

    /// What is due now. What it hands out counts as done from here on: the work itself asks.
    pub fn turn(&mut self, now: Instant) -> Turn {
        if self.behind {
            return Turn::Idle;
        }
        if let Some(shown) = self.shown.filter(|_| !self.picture_done) {
            let due = shown + PICTURE_FIRST;
            if now < due {
                return Turn::At(due);
            }
            self.picture_done = true;
            return Turn::Now { jobs: !std::mem::replace(&mut self.jobs_done, true), picture: true };
        }
        if self.jobs_done {
            return Turn::Idle;
        }
        // No picture (a game started at once, a slow compositor): the work can't wait for ever, but it confirms nothing.
        let due = self.since + WITHOUT_PICTURE;
        if now < due {
            return Turn::At(due);
        }
        self.jobs_done = true;
        Turn::Now { jobs: true, picture: false }
    }

    /// A picture is on the screen, or was.
    pub fn picture_seen(&self) -> bool {
        self.shown.is_some()
    }

    /// The put-off work has begun, with or without a picture.
    pub fn jobs_done(&self) -> bool {
        self.jobs_done
    }

    /// A picture was shown and the work after it ran: the only ground for confirming a start.
    pub fn settled(&self) -> bool {
        self.picture_done && self.jobs_done
    }

    /// From when idle work counts its pause: the last input, but never from before the first picture; None until the
    /// start has settled.
    pub fn rest_from(&self, last_input: Instant) -> Option<Instant> {
        let shown = self.shown.filter(|_| self.settled())?;
        Some(shown.max(last_input))
    }

    /// Android: the view went to the background, its picture with it. One that nothing followed yet doesn't count.
    pub fn view_left(&mut self) {
        self.behind = true;
        if !self.picture_done {
            self.shown = None;
        }
    }

    /// The view is there (again). Back from the background, both waits start over; what is done stays done.
    pub fn view_back(&mut self, now: Instant) {
        if std::mem::take(&mut self.behind) {
            self.since = now;
        }
    }

    /// The test driver has no start of its own: all of it is over.
    pub fn over(&mut self, now: Instant) {
        self.shown = Some(now);
        (self.told, self.jobs_done, self.picture_done) = (true, true, true);
    }
}

/// `<var>=until:<file>` with `POCKETUI_MOCK`: a test holds this back until the file is there (docs/dev/environment.md).
fn test_until(var: &str) -> Option<PathBuf> {
    std::env::var_os("POCKETUI_MOCK")?;
    std::env::var(var).ok()?.strip_prefix("until:").map(PathBuf::from)
}

/// `POCKETUI_TEST_PRESENT`: a painted frame is refused, as a compositor may (`frame::Presenter`).
pub fn test_refuses_pictures() -> bool {
    static UNTIL: OnceLock<Option<PathBuf>> = OnceLock::new();
    UNTIL.get_or_init(|| test_until("POCKETUI_TEST_PRESENT")).as_ref().is_some_and(|f| !f.exists())
}

/// `POCKETUI_TEST_START_WORK`: the put-off work stands still once it has begun.
pub fn test_hold_start_work() {
    if let Some(go) = test_until("POCKETUI_TEST_START_WORK") {
        while !go.exists() {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// How a test holds the values read on threads back ([`Later`]); only with `POCKETUI_MOCK`.
pub enum TestLater {
    /// No value ever arrives.
    Stuck,
    /// Each reader waits for the file with its name in this folder, then goes the real way.
    Until(PathBuf),
}

/// `POCKETUI_TEST_LATER=stuck|until:<dir>` (docs/dev/environment.md).
pub fn test_later() -> Option<&'static TestLater> {
    static ASKED: std::sync::OnceLock<Option<TestLater>> = std::sync::OnceLock::new();
    ASKED
        .get_or_init(|| {
            std::env::var_os("POCKETUI_MOCK")?;
            let how = std::env::var("POCKETUI_TEST_LATER").ok()?;
            match how.strip_prefix("until:") {
                Some(dir) => Some(TestLater::Until(dir.into())),
                None => (how == "stuck").then_some(TestLater::Stuck),
            }
        })
        .as_ref()
}

/// On a reader's own thread: a test holds it here until it lets `name` go on. Nothing otherwise.
pub fn test_hold(name: &str) {
    match test_later() {
        None => {}
        Some(TestLater::Stuck) => loop {
            std::thread::park();
        },
        Some(TestLater::Until(dir)) => {
            let go = dir.join(name);
            while !go.exists() {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

/// [`Later::shown`] reads a value that isn't there on the spot (`read_in_place`).
static READ_IN_PLACE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// For a run that paints without the real start (a snapshot, the test driver): nothing reads its values on threads, so
/// what it paints is read as it is painted ([`Later::shown`]). Stays off while a test holds the readers back.
pub fn read_in_place(on: bool) {
    READ_IN_PLACE.store(on && test_later().is_none(), std::sync::atomic::Ordering::Release);
}

/// A value read on a thread of its own (`start`), for what the first frame can do without (Settings pages, the Store,
/// the web companion, RomM, the achievements). The event loop and the painting take it when it is there (`loaded`,
/// `shown`) and never wait; `start`'s notice brings what they left out. A page opened or a game started before that
/// waits for it (`get`); such a wait is logged with the line that asked.
pub struct Later<T> {
    name: &'static str,
    value: std::cell::OnceCell<T>,
    pending: std::cell::RefCell<Pending<T>>,
    /// `start` was called: its notice is given once.
    started: std::cell::Cell<bool>,
}

enum Pending<T> {
    Waiting(Load<T>),
    Running(std::sync::mpsc::Receiver<T>),
    Done,
}

type Load<T> = Box<dyn FnOnce() -> T + Send>;
type Ready = Box<dyn FnOnce() + Send>;

impl<T: Send + 'static> Later<T> {
    /// `load` runs on a thread at `start`, or here at a use that can't wait for that.
    pub fn new(name: &'static str, load: impl FnOnce() -> T + Send + 'static) -> Later<T> {
        Later::made(name, std::cell::OnceCell::new(), Pending::Waiting(Box::new(load)))
    }

    /// Already there (snapshots, tests).
    pub fn ready(name: &'static str, value: T) -> Later<T> {
        Later::made(name, std::cell::OnceCell::from(value), Pending::Done)
    }

    fn made(name: &'static str, value: std::cell::OnceCell<T>, pending: Pending<T>) -> Later<T> {
        Later { name, value, pending: std::cell::RefCell::new(pending), started: std::cell::Cell::new(false) }
    }

    /// Reads it on a thread and calls `ready` once the value can be taken: once, at the first call, also when an
    /// earlier use has read the value already. Later calls do nothing.
    pub fn start(&self, ready: impl FnOnce() + Send + 'static) {
        self.start_on(Box::new(ready), |name, job| std::thread::Builder::new().name(name).spawn(job).is_ok());
    }

    /// `start` with the thread from `spawn` (false: there is none to be had).
    fn start_on(&self, ready: Ready, spawn: impl FnOnce(String, Box<dyn FnOnce() + Send>) -> bool) {
        if self.started.replace(true) {
            return;
        }
        let was = std::mem::replace(&mut *self.pending.borrow_mut(), Pending::Done);
        let Pending::Waiting(load) = was else {
            // Read already, by a use before this.
            ready();
            return;
        };
        let (tx, rx) = std::sync::mpsc::channel();
        *self.pending.borrow_mut() = Pending::Running(rx);
        // Both in one slot, so that without a thread both can still run here.
        let slot = std::sync::Arc::new(Mutex::new(Some((load, ready))));
        let theirs = slot.clone();
        let name = self.name;
        let began = spawn(format!("later-{name}"), Box::new(move || {
            let (load, ready) = theirs.lock().unwrap_or_else(|e| e.into_inner()).take().expect("loaded once");
            test_hold(name);
            // The value first: whoever hears the notice finds it, while this thread still runs.
            let _ = tx.send(load());
            ready();
        }));
        if !began {
            let (load, ready) = slot.lock().unwrap_or_else(|e| e.into_inner()).take().expect("not started");
            *self.pending.borrow_mut() = Pending::Done;
            let _ = self.value.set(load());
            ready();
        }
    }

    /// The value when it is there. Never waits.
    pub fn loaded(&self) -> Option<&T> {
        if self.value.get().is_none() {
            let came = match &*self.pending.borrow() {
                Pending::Running(rx) => rx.try_recv(),
                Pending::Waiting(_) | Pending::Done => Err(std::sync::mpsc::TryRecvError::Empty),
            };
            match came {
                Ok(v) => {
                    *self.pending.borrow_mut() = Pending::Done;
                    let _ = self.value.set(v);
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => panic!("startup: reading {} failed", self.name),
            }
        }
        self.value.get()
    }

    /// `loaded` for painting. A snapshot or the test driver has no thread for it and reads it here (`read_in_place`).
    #[track_caller]
    pub fn shown(&self) -> Option<&T> {
        match self.loaded() {
            None if READ_IN_PLACE.load(std::sync::atomic::Ordering::Acquire) => Some(self.get()),
            v => v,
        }
    }

    /// The value: read now, or its thread waited for, if need be. Never from the event loop's turns or the painting.
    #[track_caller]
    pub fn get(&self) -> &T {
        if self.loaded().is_none() {
            let by = std::panic::Location::caller();
            // A run that holds the readers back would wait here forever: it says who asked.
            assert!(test_later().is_none(), "startup: {} is waited for at {by}", self.name);
            let t0 = Instant::now();
            let was = std::mem::replace(&mut *self.pending.borrow_mut(), Pending::Done);
            let value = match was {
                Pending::Waiting(load) => {
                    let v = load();
                    if !READ_IN_PLACE.load(std::sync::atomic::Ordering::Acquire) {
                        println!("startup: {} needed before the first frame, read in {:?} at {by}", self.name, t0.elapsed());
                    }
                    v
                }
                Pending::Running(rx) => {
                    let v = rx.recv().unwrap_or_else(|_| panic!("startup: reading {} failed", self.name));
                    let waited = t0.elapsed();
                    if waited >= Duration::from_millis(1) {
                        println!("startup: waited {waited:?} for {} at {by}", self.name);
                    }
                    v
                }
                Pending::Done => unreachable!("Later::{}: value taken", self.name),
            };
            let _ = self.value.set(value);
        }
        self.value.get().expect("just read")
    }

    #[track_caller]
    pub fn get_mut(&mut self) -> &mut T {
        self.get();
        self.value.get_mut().expect("just read")
    }
}

/// News for a reader that is not there yet: kept in the order it came until `open`, let through after it.
pub struct Held<T> {
    open: bool,
    items: Vec<T>,
}

impl<T> Default for Held<T> {
    fn default() -> Held<T> {
        Held { open: false, items: Vec::new() }
    }
}

impl<T> Held<T> {
    /// Some: handle it now. None: kept for `open`.
    pub fn admit(&mut self, item: T) -> Option<T> {
        if self.open {
            return Some(item);
        }
        self.items.push(item);
        None
    }

    /// Lets everything through from here on, also what handling the kept news brings, and hands out what was kept.
    pub fn open(&mut self) -> Vec<T> {
        self.open = true;
        std::mem::take(&mut self.items)
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn n64_wait_samples_survive_missing_and_damaged_proc_fields() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("self")).unwrap();
        let inputs: [(&str, &[u8], &str); 3] = [
            ("self/stat", b"234 (core) test) D 1 22 22 0 0 0\n", "main=D"),
            ("self/io", b"rchar: 2000\nread_bytes: 1000\n", "rchar=2000 read_bytes=1000"),
            ("meminfo", b"MemAvailable: 432100 kB\n", "mem_available_kib=432100"),
        ];
        for (name, seed, expected) in inputs {
            for (fault, bytes) in crate::file_faults::faults(seed) {
                let file = dir.path().join(name);
                if let Some(bytes) = bytes {
                    std::fs::write(&file, bytes).unwrap();
                } else {
                    std::fs::remove_file(&file).unwrap();
                }
                let sample = n64_wait_sample(dir.path());
                assert_eq!(sample.split_whitespace().count(), 4, "{name} {fault}: {sample}");
                if fault == "valid" { assert!(sample.contains(expected), "{sample}"); }
                if matches!(fault.as_str(), "missing" | "empty" | "encoding") {
                    let unknown = match name {
                        "self/stat" => "main=?",
                        "self/io" => "rchar=? read_bytes=?",
                        _ => "mem_available_kib=?",
                    };
                    assert!(sample.contains(unknown), "{name} {fault}: {sample}");
                }
            }
        }
    }

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_a_blocked_load_signals_the_ui_and_finishing_or_failing_clears_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("loading");
        let guard = watch_load_at(path.clone(), Duration::from_millis(20));
        let until = Instant::now() + crate::testutil::timeout(Duration::from_secs(2));
        while !path.exists() && Instant::now() < until { std::thread::sleep(Duration::from_millis(5)); }
        assert!(path.exists(), "a blocked read tells the UI it is loading");
        drop(guard);
        assert!(!path.exists(), "completion or an error removes the loading note");
        drop(watch_load_at(path.clone(), Duration::from_secs(3)));
        assert!(!path.exists(), "a quick load never flashes a loading note");
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// The put-off work leaves the first picture its two frames, runs once, and settles only what was shown.
    #[test]
    fn start_work_follows_the_first_picture() {
        let t0 = Instant::now();
        let mut w = StartWork::new(t0);
        assert_eq!(w.turn(t0), Turn::At(t0 + WITHOUT_PICTURE));
        let shown = t0 + ms(80);
        assert!(w.picture_shown(shown), "the first of the process");
        assert!(!w.picture_shown(shown + ms(10)), "reported once");
        assert!(w.picture_seen() && !w.jobs_done() && !w.settled());
        assert_eq!(w.turn(shown), Turn::At(shown + ms(34)));
        assert_eq!(w.turn(shown + ms(33)), Turn::At(shown + ms(34)), "a second picture doesn't move it");
        assert_eq!(w.rest_from(t0), None, "nothing is made ahead before the start's work");
        assert_eq!(w.turn(shown + ms(34)), Turn::Now { jobs: true, picture: true });
        assert!(w.jobs_done() && w.settled());
        for later in [34, 35, 5000] {
            assert_eq!(w.turn(shown + ms(later)), Turn::Idle);
        }
        assert_eq!(w.rest_from(t0), Some(shown), "the start's own moment is no input");
        assert_eq!(w.rest_from(shown + ms(700)), Some(shown + ms(700)));
    }

    #[test]
    fn start_work_without_a_picture_confirms_nothing_until_one_comes() {
        let t0 = Instant::now();
        let mut w = StartWork::new(t0);
        assert_eq!(w.turn(t0 + ms(1999)), Turn::At(t0 + ms(2000)));
        assert_eq!(w.turn(t0 + ms(2000)), Turn::Now { jobs: true, picture: false });
        assert!(w.jobs_done() && !w.picture_seen() && !w.settled());
        assert_eq!(w.turn(t0 + ms(9000)), Turn::Idle);
        assert_eq!(w.rest_from(t0), None);
        // The picture comes after all: only what follows it is left.
        let shown = t0 + ms(9100);
        assert!(w.picture_shown(shown) && !w.settled());
        assert_eq!(w.turn(shown), Turn::At(shown + ms(34)));
        assert_eq!(w.turn(shown + ms(40)), Turn::Now { jobs: false, picture: true });
        assert!(w.settled());
        assert_eq!(w.turn(shown + ms(41)), Turn::Idle);
    }

    /// Android takes the window away at any moment of the start: nothing runs behind, the waits start over with the view,
    /// the work never comes twice, and a picture that is gone confirms nothing.
    #[test]
    fn a_view_that_left_starts_over_and_never_twice() {
        // How far the start was as the view left: (a picture was shown, how long after it or the start, jobs, settled).
        for (picture, at, had_jobs, had_settled) in
            [(false, 500, false, false), (true, 10, false, false), (false, 2000, true, false), (true, 34, true, true)]
        {
            let case = format!("picture {picture}, {at} ms");
            let t0 = Instant::now();
            let mut w = StartWork::new(t0);
            let mut jobs = 0;
            let mut turn = |w: &mut StartWork, now| {
                let t = w.turn(now);
                jobs += u32::from(matches!(t, Turn::Now { jobs: true, .. }));
                t
            };
            if picture {
                w.picture_shown(t0);
            }
            turn(&mut w, t0 + ms(at));
            assert_eq!((w.jobs_done(), w.settled()), (had_jobs, had_settled), "{case}");
            w.view_left();
            for behind in [at + 1, at + 40, at + 60_000] {
                assert_eq!(turn(&mut w, t0 + ms(behind)), Turn::Idle, "{case}: behind");
            }
            assert_eq!(w.picture_seen(), had_settled, "{case}: a picture nothing followed is gone");
            let back = t0 + ms(at + 70_000);
            w.view_back(back);
            assert_eq!((w.jobs_done(), w.settled()), (had_jobs, had_settled), "{case}: what is done stays done");
            if had_settled {
                assert_eq!(turn(&mut w, back + ms(5000)), Turn::Idle, "{case}");
            } else {
                assert_eq!(turn(&mut w, back), if had_jobs { Turn::Idle } else { Turn::At(back + WITHOUT_PICTURE) }, "{case}");
                let shown = back + ms(100);
                w.picture_shown(shown);
                assert_eq!(turn(&mut w, shown + ms(33)), Turn::At(shown + ms(34)), "{case}");
                assert!(!w.settled(), "{case}");
                assert_eq!(turn(&mut w, shown + ms(34)), Turn::Now { jobs: !had_jobs, picture: true }, "{case}");
                assert!(w.settled(), "{case}");
            }
            assert_eq!(jobs, 1, "{case}");
        }
        // Linux adopts its first window the same way: nothing left, so nothing starts over.
        let t0 = Instant::now();
        let mut w = StartWork::new(t0);
        w.view_back(t0 + ms(900));
        assert_eq!(w.turn(t0 + ms(900)), Turn::At(t0 + ms(2000)));
    }

    #[test]
    fn where_was_i_holds_after_cozys_animation_and_a_still_hold_waits_for_the_moment() {
        for now in [1000.0, 5000.0, 60_000.0, 3_600_000.0] {
            assert!(held_at(2600.0, now, true), "the reminder waits for a button at {now} ms");
        }
        assert!(!held_at(999.0, 1000.0, false), "animation over");
        assert!(!held_at(3001.0, 1000.0, false), "ordinary launches keep the 2 s safety bound");
        assert!(held_at(2600.0, 1000.0, false), "Cozy's ordinary 1.6 s deadline still works");
        // Still only in "Where was I?"'s hold, and only once the moment is in.
        assert!(stands_still(true, true, false));
        assert!(!stands_still(true, false, false), "Cozy's hold alone: the game runs silently, as before");
        assert!(!stands_still(true, true, true), "a 3D core's moment not loaded yet: its first frames run");
        assert!(!stands_still(false, true, false), "a button ended it: the game plays");
    }

    #[test]
    fn the_finger_on_the_start_button_is_no_new_press() {
        let mut before = None;
        assert!(!new_press(&[0b01u16, 0], &mut before), "A still down from the start");
        assert!(!new_press(&[0b01, 0], &mut before));
        assert!(new_press(&[0b11, 0], &mut before), "another button");
        assert!(!new_press(&[0b10, 0], &mut before), "letting go is no press");
        assert!(new_press(&[0b11, 0], &mut before), "A again");
        let mut before = None;
        assert!(!new_press(&[0u16, 0], &mut before));
        assert!(new_press(&[0, 1], &mut before), "the second player's too");
    }

    use super::*;

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_jobs_wait_for_the_first_frame_and_later_ones_start_at_once() {
        use std::sync::mpsc::channel;
        let (tx, rx) = channel();
        let tx2 = tx.clone();
        after_first_frame("test-early", move || tx.send("early").unwrap());
        assert!(rx.recv_timeout(Duration::from_millis(50)).is_err(), "nothing before the first frame");
        first_frame_done();
        assert_eq!(rx.recv_timeout(crate::testutil::timeout(Duration::from_secs(5))), Ok("early"));
        after_first_frame("test-late", move || tx2.send("late").unwrap());
        assert_eq!(rx.recv_timeout(crate::testutil::timeout(Duration::from_secs(5))), Ok("late"));
    }

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_later_is_read_on_its_thread_after_start_or_at_once_when_used_before() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        let reads = Arc::new(AtomicUsize::new(0));
        let r = reads.clone();
        let mut early = Later::new("early", move || {
            r.fetch_add(1, Ordering::SeqCst);
            std::thread::current().name().map(str::to_string)
        });
        assert_eq!(reads.load(Ordering::SeqCst), 0, "nothing is read before start or the first use");
        assert!(early.loaded().is_none());
        // Used before the first frame: read here, on this thread, once.
        let here = std::thread::current().name().map(str::to_string);
        assert_eq!(*early.get(), here);
        early.start(|| {});
        assert_eq!(*early.get_mut(), here);
        assert_eq!(reads.load(Ordering::SeqCst), 1);

        let r = reads.clone();
        let late = Later::new("late", move || {
            r.fetch_add(1, Ordering::SeqCst);
            std::thread::current().name().map(str::to_string)
        });
        late.start(|| {});
        late.start(|| {});
        let t0 = Instant::now();
        while late.loaded().is_none() && t0.elapsed() < crate::testutil::timeout(Duration::from_secs(5)) {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(late.loaded().cloned(), Some(Some("later-late".to_string())), "read on its own thread");
        assert_eq!(reads.load(Ordering::SeqCst), 2, "once each");
        assert_eq!(*Later::ready("there", 7).get(), 7);
    }

    /// The notice comes while the reader's thread still runs: the value has to be there by then, or the picture it asks
    /// for shows nothing new and no other follows.
    #[test]
    fn a_value_is_there_when_its_notice_comes() {
        use std::sync::mpsc::channel;
        let long = crate::testutil::timeout(Duration::from_secs(10));
        let ((go, may_load), (told, notice), (end, may_end)) = (channel::<()>(), channel::<()>(), channel::<()>());
        let later = Later::new("slow", move || {
            may_load.recv().unwrap();
            7
        });
        assert_eq!(later.loaded(), None);
        later.start(move || {
            told.send(()).unwrap();
            // The thread is held open past its notice.
            let _ = may_end.recv();
        });
        assert_eq!(later.loaded(), None, "still reading: not there, and not waited for");
        assert_eq!(later.shown(), None);
        go.send(()).unwrap();
        notice.recv_timeout(long).expect("the notice");
        assert_eq!(later.loaded(), Some(&7), "there with the notice, the thread still running");
        drop(end);
    }

    /// Whatever read the value first, whoever waits for news of it hears exactly once.
    #[test]
    fn a_notice_comes_once_whoever_read_it_first() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::mpsc::channel;
        use std::sync::Arc;
        let long = crate::testutil::timeout(Duration::from_secs(10));
        let count = || {
            let (n, (tx, rx)) = (Arc::new(AtomicUsize::new(0)), channel::<()>());
            let theirs = n.clone();
            (n, rx, move || {
                theirs.fetch_add(1, Ordering::SeqCst);
                let _ = tx.send(());
            })
        };
        // Used before `start`: told at once, on this thread.
        let used = Later::new("used", || 1);
        assert_eq!(*used.get(), 1);
        let (n, _rx, tell) = count();
        used.start(tell);
        assert_eq!(n.load(Ordering::SeqCst), 1, "read before the start");
        // There from the beginning.
        let there = Later::ready("there", 2);
        let (n, _rx, tell) = count();
        there.start(tell);
        assert_eq!(n.load(Ordering::SeqCst), 1, "there already");
        // No thread to be had: read here, then told.
        let alone = Later::new("alone", || 3);
        let (n, _rx, tell) = count();
        alone.start_on(Box::new(tell), |_, job| {
            drop(job);
            false
        });
        assert_eq!((alone.loaded(), n.load(Ordering::SeqCst)), (Some(&3), 1), "without a thread");
        // Waited for while its thread reads.
        let ((go, may_load), (n, rx, tell)) = (channel::<()>(), count());
        let asked = Later::new("asked", move || {
            may_load.recv().unwrap();
            4
        });
        asked.start(tell);
        go.send(()).unwrap();
        assert_eq!(*asked.get(), 4);
        rx.recv_timeout(long).expect("told although it was waited for");
        // A second start, for each of them.
        for later in [&used, &there, &alone, &asked] {
            let (again, _rx, tell) = count();
            later.start(tell);
            assert_eq!(again.load(Ordering::SeqCst), 0, "a second start of {} says nothing", later.name);
        }
        assert_eq!(n.load(Ordering::SeqCst), 1, "once");
    }

    /// News for a reader that isn't there yet, in the order it came: also what comes after the value was read but before
    /// its notice, and what handling the news brings itself.
    #[test]
    fn early_news_goes_in_the_order_it_came() {
        use std::sync::mpsc::channel;
        fn take(held: &mut Held<&'static str>, item: &'static str, seen: &mut Vec<&'static str>) {
            let Some(item) = held.admit(item) else { return };
            seen.push(item);
            if item == "2" {
                take(held, "inner", seen);
            }
        }
        let long = crate::testutil::timeout(Duration::from_secs(10));
        let ((go, may_load), (told, notice)) = (channel::<()>(), channel::<()>());
        let reader = Later::new("reader", move || may_load.recv().unwrap());
        let (mut held, mut seen) = (Held::default(), Vec::new());
        take(&mut held, "1", &mut seen);
        reader.start(move || told.send(()).unwrap());
        take(&mut held, "2", &mut seen);
        go.send(()).unwrap();
        notice.recv_timeout(long).expect("the notice");
        assert!(reader.loaded().is_some());
        // The notice is on its way through the event loop: this news is there before it.
        take(&mut held, "3", &mut seen);
        assert!(seen.is_empty(), "nothing goes in before the notice is handled: {seen:?}");
        for item in held.open() {
            // Let through by `open` already.
            seen.push(item);
            if item == "2" {
                take(&mut held, "inner", &mut seen);
            }
        }
        take(&mut held, "late", &mut seen);
        assert_eq!(seen, ["1", "2", "inner", "3", "late"]);
    }

    #[test]
    fn steps_are_measured_from_the_one_before() {
        let t0 = Instant::now();
        let marks = [("a", t0 + Duration::from_millis(5)), ("b", t0 + Duration::from_millis(12)), ("c", t0 + Duration::from_millis(12))];
        let s = steps(t0, &marks);
        assert_eq!(s, vec![("a", Duration::from_millis(5)), ("b", Duration::from_millis(7)), ("c", Duration::ZERO)]);
    }

    #[test]
    fn a_boot_stamp_leaves_out_what_it_cannot_read() {
        let stat = "    1204      310    48210      912       17        9      208       31        0      640      943\n";
        assert_eq!(stamp(Some(3.2141), 812, Some(stat)), " at uptime 3.214 s, pid 812, card 1204 reads 48210 sectors 912 ms");
        for bad in [None, Some(""), Some("1204 310"), Some("a b c d")] {
            assert_eq!(stamp(Some(3.2), 812, bad), " at uptime 3.200 s, pid 812", "{bad:?}");
        }
        assert_eq!(stamp(None, 812, None), " pid 812");
    }

    /// The lines about the first picture name one moment, however long the printing takes.
    #[test]
    fn the_first_pictures_lines_name_one_moment() {
        let lines = first_picture_lines(Duration::from_millis(412), Some(3.2141), "logs 1.2", Some(" at uptime 2.802 s, pid 812"));
        assert_eq!(lines[..2], ["first frame after 412ms at uptime 3.214s (logs 1.2 ms)", "pocket-ui began at uptime 2.802 s, pid 812"]);
        let handed = format!("first picture handed over at uptime 3.214 s, pid {}", std::process::id());
        assert!(lines.len() == 3 && lines[2].starts_with(&handed), "{lines:?}");
        assert_eq!(first_picture_lines(Duration::from_millis(412), None, "", None), ["first frame after 412ms ( ms)"]);
    }

    #[test]
    fn uptime_is_the_first_number_of_proc_uptime() {
        assert_eq!(parse_uptime("3.62 5.10\n"), Some(3.62));
        assert_eq!(parse_uptime("12345.67 1.00"), Some(12345.67));
        assert_eq!(parse_uptime(""), None);
        assert_eq!(parse_uptime("x 1"), None);
        assert_eq!(parse_uptime("-1 1"), None);
    }
}
