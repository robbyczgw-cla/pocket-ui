//! The "Last restart" code: six characters a tester can paste into a chat after something went wrong, saying what happened,
//! on which version and on which day (docs/user/safe-mode.md "Last restart code"). Settings › Help & tools shows it for
//! [`KEEP_DAYS`] days after the last unexpected restart, Report a problem sends it, and pocket-ui's log names it with its
//! meaning at every start.
//!
//! The code: the first character is the cause ([`Cause::letter`]: `A` pocket-ui stopped and started again, `D` the device
//! shut down unexpectedly (a freeze, the power cut, held power), `G` a game's player stopped), the five after it are 25 bits
//! in Crockford's base 32 (no I, L, O, U: nothing to misread): the version (12 bits: major 2, minor 6, patch 4) and the day
//! (13 bits: days since 2026-01-01, UTC). "D140AK" reads "the device shut down unexpectedly, 0.9.0, 6 December 2026"
//! ([`decode`]). A version without three numbers (a test build) is 0.0.0.
//!
//! The file `<data dir>/last-restart` holds the newest one as `<unix seconds> <letter> <version>`: written by the panic
//! hook and the boot's unclean check (`crash::record`, `crash::record_unclean`), so the newest cause always wins. Older
//! than [`KEEP_DAYS`] it is no longer shown and goes at the next start (`forget_old`). A handheld without a clock battery
//! may start in 1970 until the network time comes: a code noticed then takes the first start's time with a real clock.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

/// The file in the data dir.
pub const FILE: &str = "last-restart";
/// Settings › Help & tools: the row, shown while there is a code (its value), and its line.
pub const ROW: &str = "Last restart";
pub const ROW_HELP: &str = "The code of the last unexpected restart, for a bug report or a support chat. Shown for 30 days.";
/// How long a code is shown.
pub const KEEP_DAYS: u64 = 30;
/// The day the code's days count from: 2026-01-01 00:00 UTC.
pub const EPOCH: u64 = 1_767_225_600;
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// What ended the run.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Cause {
    /// pocket-ui stopped unexpectedly (its panic hook) and its launcher started it again.
    App,
    /// The boot before ended without a clean shutdown: a freeze and the watchdog, the power cut, held power.
    Device,
    /// A game's player (pocket-core) stopped unexpectedly.
    Game,
}

impl Cause {
    pub const ALL: [Cause; 3] = [Cause::App, Cause::Device, Cause::Game];

    pub fn letter(self) -> char {
        match self {
            Cause::App => 'A',
            Cause::Device => 'D',
            Cause::Game => 'G',
        }
    }

    pub fn from_letter(c: char) -> Option<Cause> {
        Cause::ALL.into_iter().find(|k| k.letter() == c.to_ascii_uppercase())
    }

    /// The cause in plain words (English: the log line; the Settings page translates it).
    pub fn words(self) -> &'static str {
        match self {
            Cause::App => "pocket-ui stopped unexpectedly",
            Cause::Device => "the device shut down unexpectedly",
            Cause::Game => "a game stopped unexpectedly",
        }
    }
}

/// The last unexpected restart.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Restart {
    /// When it was noticed (Unix seconds).
    pub at: u64,
    pub cause: Cause,
    /// pocket-ui's version that noticed it (`update::app_version`).
    pub version: String,
}

/// "0.9.1" (any suffix after the numbers ignored) as (major, minor, patch), each kept to its bits; 0.0.0 when it is not a
/// version (a test build).
pub fn version_parts(v: &str) -> (u32, u32, u32) {
    let mut n = v.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty()).take(3).map(|p| p.parse::<u32>().unwrap_or(0));
    let starts_with_digit = v.trim().chars().next().is_some_and(|c| c.is_ascii_digit());
    if !starts_with_digit {
        return (0, 0, 0);
    }
    let (a, b, c) = (n.next().unwrap_or(0), n.next().unwrap_or(0), n.next().unwrap_or(0));
    (a.min(3), b.min(63), c.min(15))
}

/// The day number of the code (days since [`EPOCH`], kept to 13 bits).
pub fn day_of(unix: u64) -> u32 {
    (unix.saturating_sub(EPOCH) / 86_400).min(8191) as u32
}

impl Restart {
    /// The six characters.
    pub fn code(&self) -> String {
        let (a, b, c) = version_parts(&self.version);
        let bits = ((a << 10 | b << 4 | c) << 13) | day_of(self.at);
        let mut out = String::with_capacity(6);
        out.push(self.cause.letter());
        for i in (0..5).rev() {
            out.push(ALPHABET[((bits >> (i * 5)) & 31) as usize] as char);
        }
        out
    }

    /// The file's line.
    pub fn line(&self) -> String {
        format!("{} {} {}\n", self.at, self.cause.letter(), self.version.split_whitespace().next().unwrap_or("0"))
    }

    pub fn parse(text: &str) -> Option<Restart> {
        let mut it = text.split_whitespace();
        let at = it.next()?.parse().ok()?;
        let mut letter = it.next()?.chars();
        let cause = Cause::from_letter(letter.next()?).filter(|_| letter.next().is_none())?;
        let version = it.next().unwrap_or("0").to_string();
        Some(Restart { at, cause, version })
    }

    /// One line for pocket-ui's log and crash.log: "restart code D0Y5BC: the device shut down unexpectedly, 0.9.0, 2026-12-06".
    pub fn log_line(&self) -> String {
        format!("restart code {}: {}, {}, {}", self.code(), self.cause.words(), self.version, &crate::crash::timestamp(self.at)[..10])
    }

    /// Whether it is still shown at `now`. One noticed before the clock was set (before 2026) waits for a real clock:
    /// shown until then (`clocked` gives it its day).
    pub fn fresh(&self, now: u64) -> bool {
        self.at < EPOCH || now.saturating_sub(self.at) < KEEP_DAYS * 86_400
    }

    /// Noticed before the clock was set and the clock is real now: `now` is its day (what `forget_old` writes down at the
    /// next start), so its 30 days count from there.
    pub fn clocked(mut self, now: u64) -> Restart {
        if self.at < EPOCH && now >= EPOCH {
            self.at = now;
        }
        self
    }
}

/// What a code says: the cause, the version (major, minor, patch) and the date as "2026-12-06". None for anything that is
/// not a code (a typo: a wrong length, a letter that isn't a cause or a character outside the alphabet).
pub fn decode(code: &str) -> Option<(Cause, (u32, u32, u32), String)> {
    let code: String = code.trim().chars().filter(|c| !matches!(c, '-' | ' ')).collect::<String>().to_ascii_uppercase();
    let mut chars = code.chars();
    let cause = Cause::from_letter(chars.next()?)?;
    let rest: Vec<char> = chars.collect();
    if rest.len() != 5 {
        return None;
    }
    let mut bits = 0u32;
    for c in rest {
        // Crockford's own forgiving reads: O as 0, I and L as 1.
        let c = match c {
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        };
        bits = bits << 5 | ALPHABET.iter().position(|a| *a as char == c)? as u32;
    }
    let (v, day) = (bits >> 13, bits & 8191);
    let date = crate::crash::timestamp(EPOCH + day as u64 * 86_400)[..10].to_string();
    Some((cause, (v >> 10 & 3, v >> 4 & 63, v & 15), date))
}

/// The code pocket-ui shows (Settings, Report a problem): read from the file at the start and after a game, never on the
/// UI thread's own time (`remember`), with the turn of the read that put it there (a later read always wins).
static SHOWN: Mutex<(u64, Option<Restart>)> = Mutex::new((0, None));
/// The turns of `remember`, in the order they started.
static READS: AtomicU64 = AtomicU64::new(0);
/// A name of its own for each new file (two threads' panics at once never write into one).
static WRITES: AtomicU64 = AtomicU64::new(0);

/// The record's lock (`<data dir>/last-restart.lock`, `flock`): a crash's write and the start's clean-up never cross, also
/// between pocket-ui and pocket-core. `wait` false: None when it is busy (the clean-up then leaves the file as it is).
fn lock(dir: &Path, wait: bool) -> Option<crate::fsutil::FlockGuard> {
    use crate::fsutil::FlockGuard;
    let _ = std::fs::create_dir_all(dir);
    let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join(format!("{FILE}.lock"))).ok()?;
    if wait { FlockGuard::wait(f).ok() } else { FlockGuard::try_lock(f).ok().flatten() }
}

/// `r` as `dir`'s record, whole or not at all: a new file of its own renamed over the old one.
fn write_record(dir: &Path, r: &Restart) {
    let _ = std::fs::create_dir_all(dir);
    let tmp = dir.join(format!("{FILE}.new.{}.{}", std::process::id(), WRITES.fetch_add(1, Ordering::Relaxed)));
    if std::fs::write(&tmp, r.line()).is_err() || std::fs::rename(&tmp, dir.join(FILE)).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Writes `cause` at `at` with this program's version as the newest restart, whole or not at all (a new file renamed over
/// the old one, so a full card or a cut write never leaves half a line), and returns it. Never fails, never panics (it
/// runs in the panic hook).
pub fn record(dir: &Path, cause: Cause, at: u64) -> Restart {
    let r = Restart { at, cause, version: crate::update::app_version().to_string() };
    // Without the lock (it can't be made) the record is still written: a crash's code matters more than the race.
    let _lock = lock(dir, true);
    write_record(dir, &r);
    r
}

/// The newest restart in `dir`, if it is still shown at `now` (one from before the clock was set takes `now`).
pub fn last(dir: &Path, now: u64) -> Option<Restart> {
    Restart::parse(&std::fs::read_to_string(dir.join(FILE)).ok()?).filter(|r| r.fresh(now)).map(|r| r.clocked(now))
}

/// Removes a code older than [`KEEP_DAYS`] (or a file that is not one); keeps a fresh one. A code noticed before the clock
/// was set (before 2026) takes `now` once the clock is real. Returns the one kept.
pub fn forget_old(dir: &Path, now: u64) -> Option<Restart> {
    let f = dir.join(FILE);
    // Under the record's lock, so a crash's new record is never overwritten or removed; busy: nothing is changed now.
    let Some(_lock) = lock(dir, false) else { return last(dir, now) };
    let text = std::fs::read_to_string(&f).ok()?;
    let mut r = Restart::parse(&text);
    if let Some(r) = r.as_mut().filter(|r| r.at < EPOCH && now >= EPOCH) {
        r.at = now;
        write_record(dir, r);
    }
    match r.filter(|r| r.fresh(now) || now < EPOCH) {
        Some(r) => Some(r),
        None => {
            let _ = std::fs::remove_file(&f);
            None
        }
    }
}

/// Reads `dir`'s code into memory for the pages (call on a thread): at the start, after a game. Of two reads that
/// overlap, the one that started later is kept (a slow first read never puts back an older code).
pub fn remember(dir: &Path, now: u64) -> Option<Restart> {
    let turn = READS.fetch_add(1, Ordering::Relaxed) + 1;
    let r = last(dir, now);
    let mut shown = SHOWN.lock().unwrap_or_else(|p| p.into_inner());
    if turn > shown.0 {
        *shown = (turn, r.clone());
    }
    r
}

/// The code in memory (`remember`), if it is still fresh at `now`. One noticed before the clock was set takes the day
/// the clock became real once, and keeps it for the rest of the run (its code doesn't change at midnight).
pub fn shown(now: u64) -> Option<Restart> {
    let mut shown = SHOWN.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(r) = shown.1.take() {
        shown.1 = Some(r.clocked(now));
    }
    shown.1.clone().filter(|r| r.fresh(now))
}

/// Sets the code in memory (the tests, the snapshots).
pub fn set_shown(r: Option<Restart>) {
    let turn = READS.fetch_add(1, Ordering::Relaxed) + 1;
    *SHOWN.lock().unwrap_or_else(|p| p.into_inner()) = (turn, r);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    /// 6 December 2026, 14:00 UTC.
    const DEC6: u64 = 1_796_565_600;

    #[test]
    fn a_code_is_six_characters_saying_cause_version_and_day() {
        let r = Restart { at: DEC6, cause: Cause::Device, version: "0.9.0".into() };
        let code = r.code();
        assert_eq!(code.len(), 6);
        assert!(code.starts_with('D'), "{code}");
        assert!(code.chars().skip(1).all(|c| ALPHABET.contains(&(c as u8))), "{code}");
        assert_eq!(decode(&code), Some((Cause::Device, (0, 9, 0), "2026-12-06".into())));
        assert_eq!(code, "D140AK", "the example in the docs");
        assert_eq!(timestamp_day(DEC6), "2026-12-06");
        // Every cause, every version a release could have, the whole range of days: the code reads back.
        for cause in Cause::ALL {
            for v in ["0.8.3", "0.9.1", "1.0.0", "3.63.15", "0.12.4-rc2"] {
                for day in [0u64, 1, 340, 4000, 8191] {
                    let at = EPOCH + day * 86_400 + 3600;
                    let r = Restart { at, cause, version: v.into() };
                    let (c, ver, date) = decode(&r.code()).unwrap();
                    assert_eq!((c, ver), (cause, version_parts(v)), "{v} {day}");
                    assert_eq!(date, timestamp_day(at), "{v} {day}");
                }
            }
        }
    }

    fn timestamp_day(at: u64) -> String {
        crate::crash::timestamp(at)[..10].to_string()
    }

    #[test]
    fn a_typo_is_not_read_as_another_code() {
        let code = Restart { at: DEC6, cause: Cause::App, version: "0.9.0".into() }.code();
        assert!(decode(&code[..5]).is_none(), "too short");
        assert!(decode(&format!("{code}7")).is_none(), "too long");
        assert!(decode(&format!("X{}", &code[1..])).is_none(), "no such cause");
        assert!(decode(&format!("{}U", &code[..5])).is_none(), "U is not in the alphabet");
        // Pasted lower case, with a dash or spaces, O for 0: the same code.
        assert_eq!(decode(&code.to_lowercase()), decode(&code));
        assert_eq!(decode(&format!("{}-{}", &code[..3], &code[3..])), decode(&code));
        let with_o = code.replace('0', "O");
        assert_eq!(decode(&with_o), decode(&code));
    }

    #[test]
    fn versions_that_are_not_release_numbers_read_as_zero() {
        assert_eq!(version_parts("0.9.1"), (0, 9, 1));
        assert_eq!(version_parts("0.4.0-android.3"), (0, 4, 0));
        assert_eq!(version_parts("brick-7f95a8fd"), (0, 0, 0));
        assert_eq!(version_parts(""), (0, 0, 0));
        assert_eq!(version_parts("9.99.99"), (3, 63, 15), "kept to its bits");
    }

    #[test]
    fn the_newest_restart_is_kept_thirty_days_then_forgotten() {
        let dir = TestDir::new("restart-code");
        assert!(last(&dir, DEC6).is_none(), "no file: nothing to show");
        record(&dir, Cause::Game, DEC6);
        record(&dir, Cause::Device, DEC6 + 60);
        let r = last(&dir, DEC6 + 120).expect("the newest");
        assert_eq!((r.cause, r.at, r.version.as_str()), (Cause::Device, DEC6 + 60, crate::update::app_version()));
        let day = 86_400;
        assert!(last(&dir, DEC6 + 60 + 29 * day).is_some(), "29 days later");
        assert!(last(&dir, DEC6 + 60 + 30 * day).is_none(), "30 days later");
        assert!(forget_old(&dir, DEC6 + 60 + 29 * day).is_some() && dir.join(FILE).exists(), "a fresh one stays");
        assert!(forget_old(&dir, DEC6 + 60 + 31 * day).is_none());
        assert!(!dir.join(FILE).exists(), "an old one goes");
        std::fs::write(dir.join(FILE), "garbage\n").unwrap();
        assert!(forget_old(&dir, DEC6).is_none() && !dir.join(FILE).exists(), "a file that is no code goes");
        // Noticed while the clock said 1970: shown all the same, with the day the clock became real (also when that
        // happens during the same run), then the first start with a real clock writes that day down and its 30 days run.
        std::fs::write(dir.join(FILE), "86400 D 0.9.0\n").unwrap();
        assert_eq!(last(&dir, DEC6 + 5).map(|r| r.at), Some(DEC6 + 5), "the clock came during the run: today");
        assert!(forget_old(&dir, 86_400 * 2).is_some(), "still no real clock: kept");
        assert_eq!(forget_old(&dir, DEC6).map(|r| r.at), Some(DEC6));
        assert_eq!(last(&dir, DEC6 + day).map(|r| r.at), Some(DEC6));
        // Unwritable: nothing happens, nothing panics; no half-written file is left beside it.
        record(Path::new("/proc/definitely/not/here"), Cause::App, DEC6);
        record(&dir, Cause::App, DEC6);
        let mut left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, [FILE.to_string(), format!("{FILE}.lock")], "only the record and its lock: {left:?}");
        // The clean-up leaves the record alone while a writer holds the lock.
        let held = lock(&dir, true).unwrap();
        std::fs::write(dir.join(FILE), format!("{EPOCH} D 0.9.0\n")).unwrap();
        assert!(forget_old(&dir, DEC6).is_none() && dir.join(FILE).exists(), "busy: an old record is not removed now");
        // Free again though a program starting meanwhile still holds the file.
        let inherited = held.try_clone().unwrap();
        drop(held);
        assert!(forget_old(&dir, DEC6).is_none() && !dir.join(FILE).exists(), "free again: it goes");
        drop(inherited);
        record(&dir, Cause::App, DEC6);
        // The memory: a later read wins over an earlier, slower one.
        set_shown(None);
        assert!(remember(&dir, DEC6).is_some());
        assert_eq!(shown(DEC6).map(|r| r.cause), Some(Cause::App));
        set_shown(None);
    }

    #[test]
    fn the_file_line_reads_back_and_the_log_says_it_in_words() {
        let r = Restart { at: DEC6, cause: Cause::App, version: "0.9.0".into() };
        assert_eq!(Restart::parse(&r.line()), Some(r.clone()));
        assert_eq!(r.log_line(), format!("restart code {}: pocket-ui stopped unexpectedly, 0.9.0, 2026-12-06", r.code()));
        assert!(Restart::parse("1 Q 0.9.0").is_none());
        assert!(Restart::parse("1 DA 0.9.0").is_none());
        assert_eq!(Restart::parse("5 g").map(|r| (r.cause, r.version)), Some((Cause::Game, "0".into())));
    }
}
