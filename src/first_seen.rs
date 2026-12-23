//! First seen: the local day each game file first appeared on the shelf, so a year's review can say "N new games on
//! your shelf". Recorded only; nothing shows it yet (docs/HISTORY.md "First seen").
//!
//! * **Off the UI thread, after a scan.** Each scan takes its place in the order where it is started ([`reserve`], on
//!   the UI thread: no I/O); its thread fills it with the games and the day its result was there ([`Slot::fill`]).
//!   [`write_waiting`] writes the filled scans oldest first, never past one still running, unless a game runs: then
//!   they wait, with their days, until it ended ([`write_later`]). A scan that finds nothing new writes nothing.
//! * **The whole library is never new.** The first time the file is made, every game already on the shelf is marked as
//!   there when recording began (no day), so only games that arrive later count. An empty shelf makes no file (a card
//!   not read yet would else make the whole library new later).
//! * **Once seen, kept.** A game that disappears stays recorded with its day: a card swapped out and back in, or a
//!   file moved away and back, is not new again.
//! * **Atomic, private.** The file is rewritten whole (`fsutil::write_atomic`) in the data directory and never leaves
//!   the device. A file that can't be read (another program's, damage on the card) is kept aside as
//!   `first-seen.tsv.damaged` and a new one begins, with every game on the shelf as there when it began.
//! * **Honest days.** Nothing is recorded while the clock is not set (before `play_log::CLOCK_SET`): the next scan
//!   with a set clock records it.
//!
//! The file, `<data>/first-seen.tsv`, is text: a header `pocket-ui first seen 1<TAB><day recording began>`, then a
//! line a game, `<day><TAB><path>`, the day `YYYY-MM-DD` (local) or `-` for a game that was there when recording
//! began. The path is the rest of the line (it may hold a tab); paths with a line break are not recorded.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::io;
use std::path::Path;

use crate::civil_date::{civil, day_of, local_day};

pub const FILE: &str = "first-seen.tsv";
const MAGIC: &str = "pocket-ui first seen";
const VERSION: u32 = 1;

/// What is known of the shelf's games: when each first appeared.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FirstSeen {
    /// The local day (days since 1 January 1970) recording began; None: there is no file (yet).
    pub began: Option<i64>,
    /// Every game recorded, in the order they were first seen: its path, and the local day it appeared (None: it was
    /// there when recording began).
    pub games: Vec<(String, Option<i64>)>,
    by_path: HashMap<String, usize>,
}

impl FirstSeen {
    /// The day a game first appeared: `Some(Some(day))`, `Some(None)` when it was there when recording began, None
    /// when it was never seen.
    pub fn day(&self, path: &str) -> Option<Option<i64>> {
        self.by_path.get(path).map(|&i| self.games[i].1)
    }

    /// How many games first appeared from `first_day` to `last_day` (local day numbers, both included).
    pub fn new_in(&self, first_day: i64, last_day: i64) -> usize {
        self.games.iter().filter(|(_, d)| d.is_some_and(|d| (first_day..=last_day).contains(&d))).count()
    }

    /// The games that first appeared from `first_day` to `last_day`, with their day, in the order they appeared.
    pub fn new_paths(&self, first_day: i64, last_day: i64) -> Vec<(&str, i64)> {
        self.games.iter().filter_map(|(p, d)| d.filter(|d| (first_day..=last_day).contains(d)).map(|d| (p.as_str(), d))).collect()
    }

    fn push(&mut self, path: String, day: Option<i64>) {
        self.by_path.insert(path.clone(), self.games.len());
        self.games.push((path, day));
    }

    fn encode(&self) -> String {
        let mut out = format!("{MAGIC} {VERSION}\t{}\n", self.began.map_or_else(|| "-".to_string(), iso));
        for (path, day) in &self.games {
            out.push_str(&day.map_or_else(|| "-".to_string(), iso));
            out.push('\t');
            out.push_str(path);
            out.push('\n');
        }
        out
    }
}

fn iso(day: i64) -> String {
    let (y, m, d) = civil(day);
    format!("{y:04}-{m:02}-{d:02}")
}

fn parse_day(s: &str) -> Option<i64> {
    let mut it = s.splitn(3, '-');
    let (y, m, d) = (it.next()?.parse::<i32>().ok()?, it.next()?.parse::<u32>().ok()?, it.next()?.parse::<u32>().ok()?);
    if s.len() != 10 || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let day = day_of(y, m, d);
    (civil(day) == (y, m, d)).then_some(day)
}

/// `Some(None)` for `-`.
fn parse_mark(s: &str) -> Option<Option<i64>> {
    if s == "-" {
        Some(None)
    } else {
        parse_day(s).map(Some)
    }
}

/// Validates a `first-seen.tsv` payload against the on-disk schema.
pub fn validate_tsv(text: &str) -> Result<(), String> {
    parse(text).map(|_| ())
}

/// The file's contents, or why it is no first-seen file.
fn parse(text: &str) -> Result<FirstSeen, String> {
    let mut lines = text.lines();
    let head = lines.next().ok_or("empty")?;
    let (magic, began) = head.split_once('\t').ok_or("no header")?;
    let version = magic.strip_prefix(MAGIC).map(str::trim).ok_or("not a first-seen file")?;
    if version != VERSION.to_string() {
        return Err(format!("version {version} (this pocket-ui reads {VERSION})"));
    }
    let mut seen = FirstSeen { began: parse_mark(began).ok_or("a damaged header")?, ..Default::default() };
    for (n, line) in lines.enumerate() {
        if line.is_empty() {
            continue;
        }
        let (day, path) = line.split_once('\t').ok_or_else(|| format!("line {} is damaged", n + 2))?;
        let day = parse_mark(day).ok_or_else(|| format!("line {} is damaged", n + 2))?;
        if path.is_empty() {
            return Err(format!("line {} is damaged", n + 2));
        }
        // A path twice (a file put together by hand): the first day holds.
        if !seen.by_path.contains_key(path) {
            seen.push(path.to_string(), day);
        }
    }
    Ok(seen)
}

/// What the data directory's file says; an absent or unreadable file is nothing seen yet (`began` None).
pub fn read(data_dir: &Path) -> FirstSeen {
    std::fs::read(data_dir.join(FILE)).ok().and_then(|b| parse(&String::from_utf8_lossy(&b)).ok()).unwrap_or_default()
}

/// What a [`record`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recorded {
    /// The file was made: this many games, all there when recording began.
    Began(usize),
    /// This many games were new today.
    New(usize),
    /// Nothing new, nothing written.
    Nothing,
}

/// Scans not written yet, in the order they were made: each game once, with the day of the first scan that found it,
/// and whether it was on the first shelf with games (the baseline, should the file not be there yet).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Observed {
    games: Vec<(String, i64, bool)>,
    at: HashMap<String, usize>,
    /// A scan that found games came: later ones are no baseline.
    based: bool,
}

impl Observed {
    /// One scan's games (`paths`), found on local day `day`. Scans go in in the order they were made.
    pub fn add<'a>(&mut self, paths: impl IntoIterator<Item = &'a str>, day: i64) {
        let first = !self.based;
        for path in paths {
            if path.contains(['\n', '\r']) || self.at.contains_key(path) {
                continue;
            }
            self.at.insert(path.to_string(), self.games.len());
            self.games.push((path.to_string(), day, first));
            self.based = true;
        }
    }

    pub fn is_empty(&self) -> bool {
        self.games.is_empty()
    }
}

/// Writes what the scans in `seen` found: a game not in the file gets the day of the first scan that found it; the
/// first time (no file, or one kept aside as damaged) the games of the first scan with games are marked as there when
/// recording began, and recording began on that scan's day. Writes only when something is new. For a thread, never
/// the UI thread: it reads and may write the file.
pub fn write(data_dir: &Path, seen: &Observed) -> io::Result<Recorded> {
    write_while(data_dir, seen, &|| true)
}

fn held_back() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "held back")
}

/// [`write`] that stops when `go_on` says no (a game or an update took the card): asked after the read, before a
/// damaged file is set aside, and right before the new file is synced and published (`fsutil::write_atomic_while`).
/// Stopped, nothing is changed and the error is `Interrupted`.
fn write_while(data_dir: &Path, seen: &Observed, go_on: &dyn Fn() -> bool) -> io::Result<Recorded> {
    let file = data_dir.join(FILE);
    let read = std::fs::read(&file);
    if !go_on() {
        return Err(held_back());
    }
    let (mut known, fresh) = match read {
        Ok(bytes) => match parse(&String::from_utf8_lossy(&bytes)) {
            Ok(known) => (known, false),
            Err(e) => {
                if !go_on() {
                    return Err(held_back());
                }
                eprintln!("first seen: {e}; kept aside, recording begins again");
                std::fs::rename(&file, file.with_extension("tsv.damaged"))?;
                (FirstSeen::default(), true)
            }
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => (FirstSeen::default(), true),
        Err(e) => return Err(e),
    };
    // Begun again after damage, when the first scan was written already: what these scans found is the baseline.
    let all_first = fresh && !seen.games.iter().any(|g| g.2);
    let mut added = 0;
    for (path, day, first) in &seen.games {
        if known.by_path.contains_key(path) {
            continue;
        }
        let baseline = fresh && (*first || all_first);
        if baseline {
            known.began = Some(known.began.map_or(*day, |b| b.min(*day)));
        }
        known.push(path.clone(), (!baseline).then_some(*day));
        added += 1;
    }
    // Nothing new: nothing written. The first time, an empty shelf (or a card not read yet) makes no file, so the games
    // that come later are not all new.
    if added == 0 {
        return Ok(Recorded::Nothing);
    }
    crate::fsutil::write_atomic_while(&file, known.encode().as_bytes(), go_on)?;
    Ok(if fresh { Recorded::Began(added) } else { Recorded::New(added) })
}

/// [`write`] for one scan: the games on the shelf now (`paths`), on local day `today`.
pub fn record<'a>(data_dir: &Path, paths: impl IntoIterator<Item = &'a str>, today: i64) -> io::Result<Recorded> {
    let mut seen = Observed::default();
    seen.add(paths, today);
    write(data_dir, &seen)
}

/// The games' paths of a shelf, as [`Slot::fill`] takes them.
pub fn paths(systems: &[crate::library::System]) -> Vec<String> {
    systems.iter().flat_map(|s| &s.games).map(|g| g.path.to_string_lossy().into_owned()).collect()
}

/// A scan's games and the day its result was there; None while the scan runs (its [`Slot`] is not filled yet).
type Scan = Option<(Vec<String>, i64)>;

/// The scans of a data directory not written yet, in the order they were started ([`reserve`]).
struct Queue {
    dir: std::path::PathBuf,
    scans: std::collections::VecDeque<(u64, Scan)>,
    /// A writer has taken the scans at the front out and writes them.
    writing: bool,
}

static QUEUES: std::sync::Mutex<Vec<Queue>> = std::sync::Mutex::new(Vec::new());
static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
/// A filled scan waits at the front of a queue, no writer on it (read without the lock on the UI thread).
static ANY_WAITING: AtomicBool = AtomicBool::new(false);
/// A thread of [`write_later`] runs.
static WRITER: AtomicBool = AtomicBool::new(false);
/// When a write last failed (seconds of [`clock_secs`]; 0: never): [`write_later`] tries again a minute later, not
/// after every event.
static FAILED_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
const RETRY_SECS: u64 = 60;

fn clock_secs() -> u64 {
    static BASE: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    BASE.get_or_init(std::time::Instant::now).elapsed().as_secs() + 1
}

fn queues() -> std::sync::MutexGuard<'static, Vec<Queue>> {
    QUEUES.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether some queue has a filled scan at its front and no writer (with the lock held).
fn ready(qs: &[Queue]) -> bool {
    qs.iter().any(|q| !q.writing && q.scans.front().is_some_and(|s| s.1.is_some()))
}

/// Today's local day, None while the clock is not set (nothing is recorded then).
pub fn today() -> Option<i64> {
    let now = crate::recents::now_secs();
    (now >= crate::play_log::CLOCK_SET).then(|| local_day(now, crate::appearance::utc_offset_now(now as i64)))
}

/// A scan's place in the order: taken where the scan is started (the UI thread: a lock and a push, no I/O), filled on
/// its thread with what it found ([`Slot::fill`]). Dropped unfilled (the scan failed or yielded to a game), its place
/// goes. The writer never writes past a place still open, so scans are written in the order they were started and
/// the first one sets the baseline.
pub struct Slot {
    dir: std::path::PathBuf,
    id: u64,
}

/// Reserves the next place in `data_dir`'s queue.
pub fn reserve(data_dir: &Path) -> Slot {
    let id = NEXT.fetch_add(1, Ordering::SeqCst);
    let mut qs = queues();
    match qs.iter_mut().find(|q| q.dir == data_dir) {
        Some(q) => q.scans.push_back((id, None)),
        None => qs.push(Queue { dir: data_dir.to_path_buf(), scans: [(id, None)].into(), writing: false }),
    }
    Slot { dir: data_dir.to_path_buf(), id }
}

impl Slot {
    /// The scan's games (`paths`) and the day its result was there. No I/O; [`write_waiting`] writes it.
    pub fn fill(self, paths: Vec<String>, day: i64) {
        let mut qs = queues();
        if let Some(s) = qs.iter_mut().filter(|q| q.dir == self.dir).flat_map(|q| q.scans.iter_mut()).find(|s| s.0 == self.id) {
            s.1 = Some((paths, day));
        }
        ANY_WAITING.store(ready(&qs), Ordering::SeqCst);
        drop(qs);
    }
}

impl Drop for Slot {
    /// An unfilled place goes (a filled one was taken over by [`Slot::fill`]).
    fn drop(&mut self) {
        let mut qs = queues();
        if let Some(q) = qs.iter_mut().find(|q| q.dir == self.dir) {
            q.scans.retain(|s| s.0 != self.id || s.1.is_some());
        }
        ANY_WAITING.store(ready(&qs), Ordering::SeqCst);
    }
}

/// Whether a filled scan waits to be written (an atomic load: for the UI thread).
pub fn any_waiting() -> bool {
    ANY_WAITING.load(Ordering::SeqCst)
}

/// Writes `data_dir`'s scans that wait, oldest first, up to one still running, unless a game runs or an update holds
/// the card (`background_io`): then they wait for [`write_later`] after it. The queue's lock is held only to take the
/// scans out and to put them back (a write that failed, a game that started meanwhile), never through the file's
/// read and write. One writer a queue. On a thread.
pub fn write_waiting(data_dir: &Path) {
    write_waiting_if(data_dir, || !crate::background_io::paused());
}

fn write_waiting_if(data_dir: &Path, may: impl Fn() -> bool) {
    loop {
        let taken: Vec<(u64, (Vec<String>, i64))> = {
            let mut qs = queues();
            let Some(q) = qs.iter_mut().find(|q| q.dir == data_dir && !q.writing) else { return };
            let mut taken = Vec::new();
            while q.scans.front().is_some_and(|s| s.1.is_some()) {
                let (id, scan) = q.scans.pop_front().unwrap_or_default();
                taken.extend(scan.map(|s| (id, s)));
            }
            q.writing = !taken.is_empty();
            ANY_WAITING.store(ready(&qs), Ordering::SeqCst);
            taken
        };
        if taken.is_empty() {
            return;
        }
        // Checked before the write and inside it (after the read, before the publish): a game that takes the card holds
        // them back.
        let written = may() && {
            let mut seen = Observed::default();
            for (_, (paths, day)) in &taken {
                seen.add(paths.iter().map(String::as_str), *day);
            }
            let t0 = std::time::Instant::now();
            match write_while(data_dir, &seen, &may) {
                Ok(r) => {
                    match r {
                        Recorded::Began(n) => println!("first seen: recording begins, {n} games there already ({:?})", t0.elapsed()),
                        Recorded::New(n) => println!("first seen: {n} new on the shelf ({:?})", t0.elapsed()),
                        Recorded::Nothing => {}
                    }
                    true
                }
                // A game took the card meanwhile: back in the queue, written after it.
                Err(e) if e.kind() == io::ErrorKind::Interrupted => false,
                Err(e) => {
                    eprintln!("first seen: not written yet: {e}");
                    FAILED_AT.store(clock_secs(), Ordering::SeqCst);
                    false
                }
            }
        };
        let mut qs = queues();
        if let Some(q) = qs.iter_mut().find(|q| q.dir == data_dir) {
            q.writing = false;
            if !written {
                // Back at the front, in their order, before any scan queued meanwhile.
                for (id, scan) in taken.into_iter().rev() {
                    q.scans.push_front((id, Some(scan)));
                }
            }
        }
        ANY_WAITING.store(ready(&qs), Ordering::SeqCst);
        if !written {
            return;
        }
    }
}

/// [`write_waiting`] for every queue, on a thread of its own (one at a time): after a game, from the UI thread
/// (`app_library`).
pub fn write_later() {
    let failed = FAILED_AT.load(Ordering::SeqCst);
    if failed != 0 && clock_secs() < failed + RETRY_SECS {
        return;
    }
    if WRITER.swap(true, Ordering::SeqCst) {
        return;
    }
    let spawned = std::thread::Builder::new().name("first-seen".into()).spawn(|| {
        let dirs: Vec<std::path::PathBuf> = queues().iter().map(|q| q.dir.clone()).collect();
        for dir in dirs {
            write_waiting(&dir);
        }
        WRITER.store(false, Ordering::SeqCst);
    });
    if spawned.is_err() {
        WRITER.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;
    use std::fs;

    fn dir(name: &str) -> TestDir {
        let d = TestDir::new(&format!("first-seen-{name}"));
        fs::create_dir_all(&d).unwrap();
        d
    }

    const DAY: i64 = 20_792; // 5 December 2026
    const TETRIS: &str = "/storage/roms/gb/Tetris.gb";
    const ZELDA: &str = "/storage/roms/gba/Zelda.gba";
    const MARIO: &str = "/storage/roms/snes/Mario.sfc";

    #[test]
    fn the_games_there_when_recording_begins_are_not_new() {
        let d = dir("begin");
        assert_eq!(record(&d, [TETRIS, ZELDA], DAY).unwrap(), Recorded::Began(2));
        let seen = read(&d);
        assert_eq!(seen.began, Some(DAY));
        assert_eq!((seen.day(TETRIS), seen.day(ZELDA), seen.day(MARIO)), (Some(None), Some(None), None));
        assert_eq!(seen.new_in(DAY - 400, DAY + 400), 0, "the whole library never counts as new");
    }

    #[test]
    fn a_new_game_gets_its_day_and_a_scan_with_nothing_new_writes_nothing() {
        let d = dir("new");
        record(&d, [TETRIS], DAY).unwrap();
        assert_eq!(record(&d, [TETRIS, MARIO], DAY + 3).unwrap(), Recorded::New(1));
        let seen = read(&d);
        assert_eq!(seen.day(MARIO), Some(Some(DAY + 3)));
        assert_eq!(seen.new_in(DAY + 3, DAY + 3), 1);
        assert_eq!(seen.new_in(DAY, DAY + 2), 0);
        assert_eq!(seen.new_paths(DAY, DAY + 10), [(MARIO, DAY + 3)]);
        // The same shelf again: not a byte written (the file's time and contents stay).
        let file = d.join(FILE);
        let (before, at) = (fs::read(&file).unwrap(), fs::metadata(&file).unwrap().modified().unwrap());
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(record(&d, [MARIO, TETRIS, TETRIS], DAY + 9).unwrap(), Recorded::Nothing);
        assert_eq!((fs::read(&file).unwrap(), fs::metadata(&file).unwrap().modified().unwrap()), (before, at));
    }

    #[test]
    fn a_game_removed_and_put_back_keeps_its_first_day() {
        let d = dir("back");
        record(&d, [TETRIS], DAY).unwrap();
        record(&d, [TETRIS, ZELDA], DAY + 1).unwrap();
        // The card swapped out: an empty shelf, then a shelf without Zelda. Nothing is forgotten.
        assert_eq!(record(&d, [], DAY + 2).unwrap(), Recorded::Nothing);
        assert_eq!(record(&d, [TETRIS], DAY + 3).unwrap(), Recorded::Nothing);
        assert_eq!(record(&d, [TETRIS, ZELDA], DAY + 40).unwrap(), Recorded::Nothing);
        let seen = read(&d);
        assert_eq!((seen.day(TETRIS), seen.day(ZELDA)), (Some(None), Some(Some(DAY + 1))));
        assert_eq!(seen.new_in(DAY + 30, DAY + 50), 0, "not new again");
    }

    #[test]
    fn an_empty_first_shelf_makes_no_file() {
        let d = dir("empty");
        assert_eq!(record(&d, [], DAY).unwrap(), Recorded::Nothing);
        assert!(!d.join(FILE).exists());
        assert_eq!(read(&d).began, None);
        // The games of the first shelf that has some are there when recording began.
        assert_eq!(record(&d, [TETRIS], DAY + 1).unwrap(), Recorded::Began(1));
        assert_eq!(read(&d).day(TETRIS), Some(None));
    }

    #[test]
    fn a_damaged_file_is_kept_aside_and_recording_begins_again() {
        for (name, bytes) in [("zeros", vec![0u8; 64]), ("other", b"something else entirely\n".to_vec()), ("line", format!("{MAGIC} 1\t2026-12-01\n2026-13-45\t{TETRIS}\n").into_bytes()), ("version", format!("{MAGIC} 9\t2026-12-01\n").into_bytes())] {
            let d = dir(&format!("damaged-{name}"));
            fs::write(d.join(FILE), &bytes).unwrap();
            assert_eq!(read(&d), FirstSeen::default(), "{name}: read as nothing seen");
            assert_eq!(record(&d, [TETRIS, ZELDA], DAY).unwrap(), Recorded::Began(2), "{name}");
            assert_eq!(fs::read(d.join("first-seen.tsv.damaged")).unwrap(), bytes, "{name}: kept aside as it was");
            let seen = read(&d);
            assert_eq!((seen.began, seen.new_in(i64::MIN, i64::MAX)), (Some(DAY), 0), "{name}: none of them new");
        }
    }

    #[test]
    fn the_file_reads_back_as_written() {
        let d = dir("roundtrip");
        let odd = "/storage/roms/gb/Tab\there (Ünï).gb";
        record(&d, [TETRIS], DAY).unwrap();
        record(&d, [TETRIS, odd, "/roms/a\nb.gb"], DAY + 1).unwrap();
        let text = fs::read_to_string(d.join(FILE)).unwrap();
        assert_eq!(text, format!("{MAGIC} 1\t2026-12-05\n-\t{TETRIS}\n2026-12-06\t{odd}\n"), "a path with a line break is left out");
        let seen = read(&d);
        assert_eq!(seen.day(odd), Some(Some(DAY + 1)));
        assert_eq!(parse(&seen.encode()).unwrap(), seen);
        assert_eq!(iso(DAY), "2026-12-05");
        assert_eq!(parse_day("2026-02-30"), None);
    }

    fn scan(d: &Path, paths: &[&str], day: i64) {
        reserve(d).fill(paths.iter().map(|p| p.to_string()).collect(), day);
    }

    /// A scan made before a game and written after it keeps the day it was made; scans held back are
    /// written in the order they were made, and nothing of them is lost.
    #[test]
    fn a_scan_held_back_by_a_game_keeps_its_day_and_its_place() {
        let d = dir("held");
        // The first scan, while a game runs: nothing is written, the start's shelf stays the baseline.
        scan(&d, &[TETRIS], DAY);
        write_waiting_if(&d, || false);
        assert!(!d.join(FILE).exists());
        // A second scan comes (Mario copied on day + 1), still during the game; Tetris then removed on day + 2.
        scan(&d, &[TETRIS, MARIO], DAY + 1);
        scan(&d, &[MARIO], DAY + 2);
        write_waiting_if(&d, || false);
        assert!(!d.join(FILE).exists());
        // The game ended days later: written now, each with the day its scan was made.
        write_waiting_if(&d, || true);
        let seen = read(&d);
        assert_eq!(seen.began, Some(DAY));
        assert_eq!((seen.day(TETRIS), seen.day(MARIO)), (Some(None), Some(Some(DAY + 1))));
        // And a scan before the next game, written after it, onto the file that is there now.
        scan(&d, &[MARIO, ZELDA], DAY + 7);
        write_waiting_if(&d, || false);
        assert_eq!(read(&d).day(ZELDA), None);
        write_waiting_if(&d, || true);
        assert_eq!(read(&d).day(ZELDA), Some(Some(DAY + 7)), "its own day, not the day it was written");
        assert_eq!(read(&d).day(TETRIS), Some(None), "the removed game stays");
    }

    /// The start's list takes its place before a rescan begins; a rescan that finishes first waits
    /// behind it, so games copied since the start are new, not baseline. A scan that ends without a result frees its
    /// place.
    #[test]
    fn the_start_list_is_the_baseline_even_when_a_rescan_finishes_first() {
        let d = dir("race");
        let start = reserve(&d);
        let rescan = reserve(&d);
        let failed = reserve(&d);
        rescan.fill(vec![TETRIS.into(), MARIO.into()], DAY + 1);
        drop(failed);
        write_waiting_if(&d, || true);
        assert!(!d.join(FILE).exists(), "nothing past the start's open place");
        start.fill(vec![TETRIS.into()], DAY);
        write_waiting_if(&d, || true);
        let seen = read(&d);
        assert_eq!((seen.began, seen.day(TETRIS), seen.day(MARIO)), (Some(DAY), Some(None), Some(Some(DAY + 1))));
        assert!(queues().iter().find(|q| q.dir == *d).is_none_or(|q| q.scans.is_empty()), "the failed scan left no place");
    }

    /// The queue is free while the file is read and written (a scan that finishes then is not held
    /// up), and scans taken out for a write that a game then stops go back to the front, in their order.
    #[test]
    fn the_writer_holds_the_queue_only_to_take_and_put_back() {
        let d = dir("lock");
        scan(&d, &[TETRIS], DAY);
        scan(&d, &[TETRIS, ZELDA], DAY + 1);
        // A game takes the card after the scans were taken out; meanwhile another scan finishes, without waiting.
        // (Were the queue held through the write, this scan would wait on the writer's own thread: the test would hang.)
        write_waiting_if(&d, || {
            scan(&d, &[TETRIS, ZELDA, MARIO], DAY + 2);
            false
        });
        assert!(!d.join(FILE).exists());
        let order: Vec<i64> = queues().iter().find(|q| q.dir == *d).unwrap().scans.iter().map(|s| s.1.as_ref().unwrap().1).collect();
        assert_eq!(order, [DAY, DAY + 1, DAY + 2], "put back in front of the newer one");
        write_waiting_if(&d, || true);
        let seen = read(&d);
        assert_eq!((seen.began, seen.day(ZELDA), seen.day(MARIO)), (Some(DAY), Some(Some(DAY + 1)), Some(Some(DAY + 2))));
    }

    /// Third look 05.12. (1): a game or an update that takes the card during the write (after the read, or before the
    /// new file is published) stops it: the file stays as it was, no temporary copy is left, the scans go back.
    #[test]
    fn a_write_a_game_interrupts_publishes_nothing_and_requeues() {
        let d = dir("interrupt");
        record(&d, [TETRIS], DAY).unwrap();
        let before = fs::read(d.join(FILE)).unwrap();
        for stop_at in 2..=3 {
            scan(&d, &[TETRIS, MARIO], DAY + 1);
            let asked = std::cell::Cell::new(0);
            // Asked 1: before the batch is made; 2: after the read; 3: right before the publish.
            write_waiting_if(&d, || {
                asked.set(asked.get() + 1);
                asked.get() < stop_at
            });
            assert_eq!(asked.get(), stop_at, "asked again inside the write");
            assert_eq!(fs::read(d.join(FILE)).unwrap(), before, "nothing published (stopped at {stop_at})");
            assert_eq!(fs::read_dir(&*d).unwrap().count(), 1, "no temporary copy left (stopped at {stop_at})");
            write_waiting_if(&d, || true);
            assert_eq!(read(&d).day(MARIO), Some(Some(DAY + 1)), "written after the game, with its day");
            fs::write(d.join(FILE), &before).unwrap();
        }
    }

    /// Scans written together come out as if each had been written at once, in order; the first shelf with games is
    /// the baseline, not a later one.
    #[test]
    fn scans_written_together_are_taken_in_order() {
        let scans: [(&[&str], i64); 4] = [(&[], DAY), (&[TETRIS, ZELDA], DAY + 1), (&[TETRIS], DAY + 2), (&[TETRIS, ZELDA, MARIO], DAY + 3)];
        let (one_by_one, together) = (dir("order-one"), dir("order-together"));
        let mut seen = Observed::default();
        for (paths, day) in scans {
            record(&one_by_one, paths.iter().copied(), day).unwrap();
            seen.add(paths.iter().copied(), day);
        }
        assert_eq!(write(&together, &seen).unwrap(), Recorded::Began(3));
        assert_eq!(fs::read_to_string(together.join(FILE)).unwrap(), fs::read_to_string(one_by_one.join(FILE)).unwrap());
        let got = read(&together);
        assert_eq!((got.began, got.day(TETRIS), got.day(ZELDA), got.day(MARIO)), (Some(DAY + 1), Some(None), Some(None), Some(Some(DAY + 3))));
        // Onto a file that is there: every game the file lacks gets its first scan's day.
        let mut later = Observed::default();
        later.add([TETRIS, "/roms/a.gb"], DAY + 10);
        later.add(["/roms/a.gb", "/roms/b.gb"], DAY + 11);
        assert_eq!(write(&together, &later).unwrap(), Recorded::New(2));
        let got = read(&together);
        assert_eq!((got.day("/roms/a.gb"), got.day("/roms/b.gb")), (Some(Some(DAY + 10)), Some(Some(DAY + 11))));
    }

    /// A big shelf with nothing new costs a read and a look-up a game: well under the scan it follows.
    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_a_big_shelf_with_nothing_new_is_quick() {
        let d = dir("big");
        let paths: Vec<String> = (0..10_000).map(|i| format!("/storage/roms/gba/Game {i:05} (Europe).gba")).collect();
        record(&d, paths.iter().map(String::as_str), DAY).unwrap();
        let t0 = std::time::Instant::now();
        assert_eq!(record(&d, paths.iter().map(String::as_str), DAY + 1).unwrap(), Recorded::Nothing);
        assert!(t0.elapsed() < std::time::Duration::from_millis(500), "{:?}", t0.elapsed());
    }
}
