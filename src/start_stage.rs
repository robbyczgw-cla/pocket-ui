//! What a long start is doing, in one calm line on the boot screen (docs/BOOT-SPLASH.md "A start that says what it does").
//!
//! A normal start needs no words: the picture alone, then the shelf. When the start takes longer, the screen says why once
//! it has been up [`SAY_AFTER`]:
//!
//! * **The card check** after an unexpected power-off: the SD image's `deploy/image/games-mount.sh` checks the GAMES drive
//!   (exFAT keeps no journal) and writes [`FILE`] while it does, with its own estimate (the last check's time on this card,
//!   else one from the drive's size). `pocket-splash` reads the file once a second and shows the line with a thin bar and
//!   the time left ("About 40 s left", "Almost done…" once the estimate has passed: the bar then waits short of its end).
//! * **Reading the games** when pocket-ui itself has no list yet (a first start with a big library, no cache, a games card
//!   in cartridge mode): pocket-ui's own window shows the boot picture with that line until the shelf is ready
//!   (`app_start_wait`, on every Linux handheld: the ROCKNIX image, the TrimUI card, the dArkOS port).
//! * **The first start** keeps its own line from the first frame ("Getting ready for the first start…", `splash::Note`).
//!
//! The file is one line, `<stage> <since> <estimate>`: the stage's word ([`Stage::word`]), when it began in whole seconds
//! of `/proc/uptime` (the clock both sides share from power on, before any network time), and the estimate in seconds (0:
//! none). The writer removes it when the step is done; a file older than [`STALE_AFTER`] past its estimate is ignored (a
//! writer killed in the middle never leaves a line on the screen for good). `POCKETUI_START_STAGE` moves it (tests).
//!
//! What is not here: ROCKNIX's own check of its two partitions and the checksum of a system update run in the initramfs,
//! before any pocket-ui program; there only the early picture's own art shows (docs/BOOT-SPLASH.md "The early picture").

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::i18n::{self, SplashLine};

/// Where the stage is written (tmpfs, gone at the next start).
pub const FILE: &str = "/run/pocket-ui-start";
/// Moves [`FILE`] (the tests, the image's script tests).
pub const ENV: &str = "POCKETUI_START_STAGE";
/// A start says what it does once the picture has been up this long; a quicker start shows no line at all.
pub const SAY_AFTER: Duration = Duration::from_secs(10);
/// A stage this long past its estimate (or this long without one) is taken for a writer that died.
pub const STALE_AFTER: Duration = Duration::from_secs(10 * 60);
/// The bar never reaches its end before the step is done: past the estimate it waits here (of 255).
pub const BAR_WAITS_AT: u8 = 242;

/// The English lines (sources of the translations; the boot screen takes them from `i18n::splash_line`).
pub const CARD_CHECK: &str = "Checking the card after an unexpected power-off…";
pub const LIBRARY: &str = "Reading your games…";
pub const SECONDS_LEFT: &str = "About {n} s left";
pub const MINUTES_LEFT: &str = "About {n} min left";
pub const ALMOST_DONE: &str = "Almost done…";

/// What the start is doing.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Stage {
    /// The GAMES drive's check after a power cut (`games-mount.sh`).
    CardCheck,
    /// pocket-ui reads the games folders before its first shelf (`app_start_wait`).
    Library,
}

impl Stage {
    pub const ALL: [Stage; 2] = [Stage::CardCheck, Stage::Library];

    /// Its word in [`FILE`].
    pub fn word(self) -> &'static str {
        match self {
            Stage::CardCheck => "card-check",
            Stage::Library => "library",
        }
    }

    pub fn from_word(w: &str) -> Option<Stage> {
        Stage::ALL.into_iter().find(|s| s.word() == w)
    }

    pub fn line(self) -> SplashLine {
        match self {
            Stage::CardCheck => SplashLine::CardCheck,
            Stage::Library => SplashLine::Library,
        }
    }

    /// The line in the current language.
    pub fn text(self) -> String {
        i18n::splash_line(i18n::current(), self.line()).into_owned()
    }
}

/// One stage as [`FILE`] says it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Status {
    pub stage: Stage,
    /// When it began, seconds of `/proc/uptime`.
    pub since: u64,
    /// How long the writer expects it to take; None: it doesn't know.
    pub estimate: Option<Duration>,
}

impl Status {
    /// `<stage> <since> <estimate>`; anything else is None (an unknown word, a cut line).
    pub fn parse(text: &str) -> Option<Status> {
        let mut it = text.split_whitespace();
        let stage = Stage::from_word(it.next()?)?;
        let since = it.next()?.split('.').next()?.parse().ok()?;
        // A day at most: anything longer is no estimate (and no sum below can overflow).
        let estimate = it.next().and_then(|e| e.parse::<u64>().ok()).filter(|e| (1..=86_400).contains(e)).map(Duration::from_secs);
        Some(Status { stage, since, estimate })
    }

    /// The line [`FILE`] holds.
    pub fn line(&self) -> String {
        format!("{} {} {}\n", self.stage.word(), self.since, self.estimate.map_or(0, |e| e.as_secs()))
    }

    /// How long it has run at `uptime` (seconds since power on).
    pub fn elapsed(&self, uptime: f64) -> Duration {
        Duration::from_secs_f64((uptime - self.since as f64).max(0.0))
    }

    /// Whether a writer that died left it: far past its estimate.
    pub fn stale(&self, uptime: f64) -> bool {
        self.elapsed(uptime) > self.estimate.unwrap_or_default().saturating_add(STALE_AFTER)
    }

    /// What it shows `elapsed` in.
    pub fn progress(&self, elapsed: Duration) -> Progress {
        Progress::of(elapsed, self.estimate)
    }
}

/// The bar and the time left of a stage with an estimate.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Progress {
    /// The bar's fill, 0..=[`BAR_WAITS_AT`]; None: no bar (no estimate).
    pub fill: Option<u8>,
    pub left: Left,
}

/// The time left, in the steps it is said in (so the line changes every few seconds, not every frame).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Left {
    /// No estimate: nothing is said.
    Unknown,
    /// "About {n} s left", in steps of 5 s (at least 5).
    Seconds(u32),
    /// "About {n} min left", from 90 s on.
    Minutes(u32),
    /// The estimate has passed: "Almost done…".
    AlmostDone,
}

impl Progress {
    pub fn of(elapsed: Duration, estimate: Option<Duration>) -> Progress {
        let Some(est) = estimate.filter(|e| !e.is_zero()) else { return Progress { fill: None, left: Left::Unknown } };
        let p = (elapsed.as_secs_f32() / est.as_secs_f32()).clamp(0.0, 1.0);
        let fill = ((p * BAR_WAITS_AT as f32).round() as u8).min(BAR_WAITS_AT);
        let rest = est.saturating_sub(elapsed).as_secs_f32();
        let left = if rest <= 0.0 {
            Left::AlmostDone
        } else if rest >= 90.0 {
            Left::Minutes((rest / 60.0).round() as u32)
        } else {
            Left::Seconds(((rest / 5.0).ceil() as u32 * 5).max(5))
        };
        Progress { fill: Some(fill), left }
    }
}

impl Left {
    /// In the current language; None: nothing to say.
    pub fn text(self) -> Option<String> {
        let lang = i18n::current();
        let n = |line, n: u32| i18n::splash_line(lang, line).replace("{n}", &n.to_string());
        match self {
            Left::Unknown => None,
            Left::Seconds(s) => Some(n(SplashLine::SecondsLeft, s)),
            Left::Minutes(m) => Some(n(SplashLine::MinutesLeft, m)),
            Left::AlmostDone => Some(i18n::splash_line(lang, SplashLine::AlmostDone).into_owned()),
        }
    }
}

/// [`FILE`], or `POCKETUI_START_STAGE`.
pub fn path() -> PathBuf {
    std::env::var_os(ENV).map_or_else(|| PathBuf::from(FILE), PathBuf::from)
}

/// The stage in `file` at `uptime`: None without a file, with a line it can't read, or a stale one.
pub fn read(file: &Path, uptime: f64) -> Option<Status> {
    let s = Status::parse(&std::fs::read_to_string(file).ok()?)?;
    (!s.stale(uptime)).then_some(s)
}

/// Seconds since power on (`/proc/uptime`); None where it can't be read.
pub fn uptime() -> Option<f64> {
    std::fs::read_to_string("/proc/uptime").ok()?.split_whitespace().next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Lang;

    #[test]
    fn the_file_line_reads_back() {
        let s = Status { stage: Stage::CardCheck, since: 7, estimate: Some(Duration::from_secs(42)) };
        assert_eq!(s.line(), "card-check 7 42\n");
        assert_eq!(Status::parse(&s.line()), Some(s));
        // The shell writes whole seconds, but a fraction or no estimate reads too.
        assert_eq!(Status::parse("library 12.83 0"), Some(Status { stage: Stage::Library, since: 12, estimate: None }));
        assert_eq!(Status::parse("library 12"), Some(Status { stage: Stage::Library, since: 12, estimate: None }));
        for bad in ["", "card-check", "dance 1 2", "card-check x 2", "\n"] {
            assert_eq!(Status::parse(bad), None, "{bad:?}");
        }
        // An estimate past a day is none (and never overflows the stale check).
        let huge = Status::parse("card-check 5 18446744073709551615").unwrap();
        assert_eq!(huge.estimate, None);
        assert!(!huge.stale(10.0) && huge.stale(5.0 + STALE_AFTER.as_secs_f64() + 1.0));
    }

    #[test]
    fn a_writer_that_died_leaves_no_line_for_good() {
        let dir = crate::testutil::TestDir::new("start-stage-stale");
        let f = dir.join("stage");
        std::fs::write(&f, "card-check 100 60\n").unwrap();
        assert!(read(&f, 130.0).is_some());
        assert!(read(&f, 100.0 + 60.0 + STALE_AFTER.as_secs_f64() - 1.0).is_some(), "still within its time");
        assert!(read(&f, 100.0 + 60.0 + STALE_AFTER.as_secs_f64() + 1.0).is_none(), "long past its estimate");
        std::fs::remove_file(&f).unwrap();
        assert!(read(&f, 130.0).is_none(), "no file, no line");
    }

    #[test]
    fn the_bar_fills_with_the_estimate_and_waits_short_of_its_end() {
        let est = Some(Duration::from_secs(60));
        let at = |s: u64| Progress::of(Duration::from_secs(s), est);
        assert_eq!(at(0).fill, Some(0));
        assert_eq!(at(30).fill, Some(BAR_WAITS_AT / 2));
        assert_eq!(at(60).fill, Some(BAR_WAITS_AT));
        assert_eq!(at(600).fill, Some(BAR_WAITS_AT), "never full before it is done");
        let mut last = 0;
        for s in 0..=90 {
            let f = at(s).fill.unwrap();
            assert!(f >= last, "the bar never goes back ({s} s)");
            last = f;
        }
        assert_eq!(Progress::of(Duration::from_secs(5), None), Progress { fill: None, left: Left::Unknown }, "no estimate: no bar, no time");
    }

    #[test]
    fn the_time_left_is_said_in_calm_steps() {
        let est = Some(Duration::from_secs(60));
        assert_eq!(Progress::of(Duration::from_secs(0), est).left, Left::Seconds(60));
        assert_eq!(Progress::of(Duration::from_secs(21), est).left, Left::Seconds(40));
        assert_eq!(Progress::of(Duration::from_secs(59), est).left, Left::Seconds(5));
        assert_eq!(Progress::of(Duration::from_secs(60), est).left, Left::AlmostDone);
        assert_eq!(Progress::of(Duration::from_secs(0), Some(Duration::from_secs(180))).left, Left::Minutes(3));
        assert_eq!(Progress::of(Duration::from_secs(100), Some(Duration::from_secs(180))).left, Left::Seconds(80));
        // The text changes at most every 5 s.
        let texts: std::collections::HashSet<Left> = (0..60).map(|s| Progress::of(Duration::from_secs(s), est).left).collect();
        assert!(texts.len() <= 13, "{texts:?}");
    }

    #[test]
    fn every_line_is_said_in_every_language() {
        // The English sources are the generated table's (build_i18n.rs SPLASH_LINES).
        assert_eq!(SplashLine::CardCheck.english(), CARD_CHECK);
        assert_eq!(SplashLine::Library.english(), LIBRARY);
        assert_eq!(SplashLine::SecondsLeft.english(), SECONDS_LEFT);
        assert_eq!(SplashLine::MinutesLeft.english(), MINUTES_LEFT);
        assert_eq!(SplashLine::AlmostDone.english(), ALMOST_DONE);
        for lang in Lang::ALL {
            let _l = i18n::for_this_thread(lang);
            for stage in Stage::ALL {
                let t = stage.text();
                assert!(!t.is_empty() && (lang == Lang::En || t != stage.line().english()), "{lang:?} {stage:?}: {t}");
            }
            for left in [Left::Seconds(40), Left::Minutes(3), Left::AlmostDone] {
                let t = left.text().unwrap();
                assert!(!t.contains('{'), "{lang:?}: {t}");
                assert!(matches!(left, Left::AlmostDone) || t.contains(if matches!(left, Left::Seconds(_)) { "40" } else { "3" }), "{lang:?}: {t}");
            }
            assert_eq!(Left::Unknown.text(), None);
        }
    }
}
