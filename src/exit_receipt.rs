//! The answer to a wish for a game's end: pocket-core says whether what it had to save is really on the card, written, synced
//! and read back the same (`fsutil::verify_on_card`). A game that ended is no proof that it saved.
//!
//! One line in [`FILE`] (tmpfs): `<pgid> <saved|failed> <word> <alive|ended> <token>`, written after the exit save and before
//! the teardown. `pgid` is pocket-core's process group (pocket-ui's handle of the game) and `token` the number of the order it
//! answers (`core_command::Order`), so an answer left by another game or to an earlier wish never counts. Four words are an
//! older pocket-core's: they answer no order.
//!
//! `saved - ended`: everything is on the card and the process goes on to end. `failed <why> alive`: the game stays, paused, and
//! waits. `failed unplayed ended`: nothing had been played, the Continue is still the right one. `failed discarded ended`: the
//! player chose that. Only the first lets anything be built on this game's saves ([`ReceiptFor`]).

use std::num::NonZeroU64;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::fast_switch::PocketCoreGroup;
use crate::save_trouble::Trouble;

/// Where pocket-core leaves the receipt.
pub const FILE: &str = "/tmp/pocket-core.exit";

/// Where pocket-core leaves the receipt of its sleep save (`autosave`): the same line, `alive`.
pub const AUTOSAVE_FILE: &str = "/tmp/pocket-core.autosaved";

/// [`AUTOSAVE_FILE`], as [`file`] for test runs.
pub fn autosave_file() -> PathBuf {
    if std::env::var_os("POCKET_CORE_TEST").is_some() {
        std::env::temp_dir().join("pocket-core.autosaved")
    } else {
        PathBuf::from(AUTOSAVE_FILE)
    }
}

/// [`FILE`]; host test runs of pocket-core (`POCKET_CORE_TEST`) keep theirs in their own temporary folder, as the FIFO.
pub fn file() -> PathBuf {
    if std::env::var_os("POCKET_CORE_TEST").is_some() {
        std::env::temp_dir().join("pocket-core.exit")
    } else {
        PathBuf::from(FILE)
    }
}

/// The shelf's notice after a Quit whose pocket-core left no receipt: it ended in the middle of its exit save.
pub const NO_RECEIPT: &str = "The game closed before its save was confirmed. Your last good save is safe.";

/// What the exit save came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Battery save and moment on the card as written (or no moment to write: no states for the system, Continue off).
    Saved,
    /// Not confirmed: why, when it is something the player can act on (a full card), else None (the card held other
    /// bytes than were written, or the save was blocked).
    Failed(Option<Trouble>),
    /// The game looked frozen (`freeze_guard`): its moment wasn't written, the Continue before it stays. Not a failure of
    /// the card, but no save of now either.
    Frozen,
    /// It ended before anything was played.
    Unplayed,
    /// It ended without a save because the player said so.
    Discarded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Receipt {
    pub pgid: i32,
    pub verdict: Verdict,
    /// pocket-core kept the game: paused, waiting for pocket-ui's answer.
    pub alive: bool,
}

impl Receipt {
    pub fn saved(&self) -> bool {
        self.verdict == Verdict::Saved
    }

    /// Why the save failed, when the player can act on it.
    pub fn trouble(&self) -> Option<Trouble> {
        match self.verdict {
            Verdict::Saved | Verdict::Frozen | Verdict::Unplayed | Verdict::Discarded => None,
            Verdict::Failed(t) => t,
        }
    }

    fn line(&self) -> String {
        let (verdict, word) = match self.verdict {
            Verdict::Saved => ("saved", "-"),
            Verdict::Failed(t) => ("failed", t.map_or("unconfirmed", Trouble::word)),
            Verdict::Frozen => ("failed", "frozen"),
            Verdict::Unplayed => ("failed", "unplayed"),
            Verdict::Discarded => ("failed", "discarded"),
        };
        format!("{} {verdict} {word} {}\n", self.pgid, if self.alive { "alive" } else { "ended" })
    }

    /// The line and the token of the request it answers (the sleep save's, `autosave <token>`; 0: none).
    fn parse_with_token(line: &str) -> Option<(Receipt, u64)> {
        let words: Vec<&str> = line.split_whitespace().collect();
        let (pgid, verdict, word, alive, token) = match words[..] {
            [pgid, verdict, word, alive] => (pgid, verdict, word, alive, 0),
            [pgid, verdict, word, alive, token] => (pgid, verdict, word, alive, token.parse().ok()?),
            _ => return None,
        };
        let verdict = match verdict {
            "saved" if word == "-" => Verdict::Saved,
            "failed" => match word {
                "frozen" => Verdict::Frozen,
                "unplayed" => Verdict::Unplayed,
                "discarded" => Verdict::Discarded,
                "unconfirmed" => Verdict::Failed(None),
                word => Verdict::Failed(Some(Trouble::from_word(word)?)),
            },
            _ => return None,
        };
        let alive = match alive {
            "alive" => true,
            "ended" => false,
            _ => return None,
        };
        Some((Receipt { pgid: pgid.parse().ok().filter(|p| *p > 0)?, verdict, alive }, token))
    }
}

/// pocket-core: the sleep save's receipt, answering the request with `token` (`autosave <token>`).
pub fn write_answer(file: &Path, receipt: &Receipt, token: Option<u64>) {
    let mut line = receipt.line();
    if let Some(t) = token {
        line = format!("{} {t}\n", line.trim_end());
    }
    if let Err(e) = crate::fsutil::replace_file(file, line.as_bytes()) {
        eprintln!("sleep save: couldn't leave its receipt in {}: {e}", file.display());
    }
}

/// pocket-ui: the receipt game `pgid` left in `file` for the request with `token`; an answer to another request: None.
pub fn read_answer(file: &Path, pgid: i32, token: u64) -> Option<Receipt> {
    std::fs::read_to_string(file).ok().as_deref().and_then(Receipt::parse_with_token).filter(|(r, t)| r.pgid == pgid && *t == token).map(|(r, _)| r)
}

/// pocket-core: the exit's answer to the order with `token`, whole or not at all. False: it isn't there.
pub fn write_exit(file: &Path, receipt: &Receipt, token: NonZeroU64) -> bool {
    write_answer(file, receipt, Some(token.get()));
    read_exit(file, receipt.pgid, token) == Some(*receipt)
}

/// The exit's answer of game `pgid` to the order with `token`. Another game's, one to another order, one without a number
/// and one that says what can't be (a save that is done in a game that stays): None.
pub fn read_exit(file: &Path, pgid: i32, token: NonZeroU64) -> Option<Receipt> {
    read_answer(file, pgid, token.get()).filter(|r| match r.verdict {
        Verdict::Saved | Verdict::Unplayed | Verdict::Discarded => !r.alive,
        Verdict::Failed(_) | Verdict::Frozen => true,
    })
}

/// What a game that has ended said last, to any order: for what the shelf tells the player, never for what may follow.
pub fn last_word(file: &Path, pgid: i32) -> Option<Receipt> {
    let (r, token) = std::fs::read_to_string(file).ok().as_deref().and_then(Receipt::parse_with_token)?;
    read_exit(file, pgid, NonZeroU64::new(token)?).filter(|_| !r.alive)
}

/// The proof that everything of one game is on the card, for one order: its final answer, and no writer of it at work.
/// Nothing else makes one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReceiptFor {
    group: PocketCoreGroup,
    token: NonZeroU64,
}

impl ReceiptFor {
    pub fn read(file: &Path, group: &PocketCoreGroup, token: NonZeroU64) -> Option<ReceiptFor> {
        let answer = read_exit(file, group.pgid(), token)?;
        (answer.saved() && !answer.alive && !crate::fast_switch::saving_now(group.pgid())).then(|| ReceiptFor { group: group.clone(), token })
    }

    pub fn is_for(&self, group: &PocketCoreGroup) -> bool {
        self.group == *group
    }

    pub fn token(&self) -> NonZeroU64 {
        self.token
    }
}

/// The number of a new wish: never one that was used before, by this process or the one before it.
pub fn new_token() -> NonZeroU64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64);
    let last = LAST.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |last| Some(now.max(last.wrapping_add(1)).max(1))).unwrap_or(0);
    NonZeroU64::new(now.max(last.wrapping_add(1))).unwrap_or(NonZeroU64::MIN)
}

/// Where pocket-core asks for a new start of its game: a core that can't be reset (`state_policy::core_boots_on_its_own_thread`)
/// goes on only in a new process.
const AGAIN_FILE: &str = "/tmp/pocket-core.again";

/// [`AGAIN_FILE`], as [`file`] for test runs.
pub fn again_file() -> PathBuf {
    if std::env::var_os("POCKET_CORE_TEST").is_some() { std::env::temp_dir().join("pocket-core.again") } else { AGAIN_FILE.into() }
}

/// What the new start does with the game's moment (`frozen::START_OVER_ENV`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Again {
    /// The player wants the game from its start: the Continue stays until the next Quit.
    Over,
    /// The core refused the moment, or was left with part of it: everything the start could go on from goes aside.
    Refused,
}

impl Again {
    pub fn word(self) -> &'static str {
        match self {
            Again::Over => "1",
            Again::Refused => "refused",
        }
    }
}

/// The shelf's notice when the new start didn't come about.
pub const START_AGAIN: &str = "The game has to start again. Pick it once more.";

/// pocket-core, right before it ends: game `pgid` (this process group, started then) is to start again. False: nobody will
/// read it.
pub fn ask_again(file: &Path, group: &PocketCoreGroup, how: Again) -> bool {
    crate::fsutil::replace_file(file, format!("{} {} {}\n", group.pgid(), group.started(), how.word()).as_bytes()).is_ok()
}

/// pocket-ui, once game `group` has ended: whether it asked for a new start. Read once: the file is gone afterwards, so no
/// second start comes of it. Another game's request is gone as well, unanswered.
pub fn take_again(file: &Path, group: &PocketCoreGroup) -> Option<Again> {
    let text = std::fs::read_to_string(file).ok()?;
    std::fs::remove_file(file).ok()?;
    let mut words = text.split_whitespace();
    let theirs = (words.next()?.parse().ok()?, words.next()?.parse().ok()?);
    let how = match words.next()? {
        "1" => Again::Over,
        "refused" => Again::Refused,
        _ => return None,
    };
    (theirs == (group.pgid(), group.started()) && words.next().is_none()).then_some(how)
}

/// pocket-ui, before it asks a game to quit: nothing old can be taken for this quit's answer.
pub fn clear(file: &Path) {
    let _ = std::fs::remove_file(file);
}

/// pocket-core's own process group, the receipt's name for the game.
pub fn own_pgid() -> i32 {
    // SAFETY: getpgrp(2) has no arguments and cannot fail.
    unsafe { libc::getpgrp() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    #[test]
    fn a_receipt_answers_one_order_of_one_game() {
        let d = TestDir::new("exit-receipt");
        std::fs::create_dir_all(&*d).unwrap();
        let file = d.join("pocket-core.exit");
        let n = |n| NonZeroU64::new(n).unwrap();
        for receipt in [
            Receipt { pgid: 4321, verdict: Verdict::Saved, alive: false },
            Receipt { pgid: 4321, verdict: Verdict::Failed(Some(Trouble::Full)), alive: true },
            Receipt { pgid: 4321, verdict: Verdict::Failed(Some(Trouble::Unwritable)), alive: false },
            Receipt { pgid: 4321, verdict: Verdict::Failed(None), alive: true },
            Receipt { pgid: 4321, verdict: Verdict::Frozen, alive: true },
            Receipt { pgid: 4321, verdict: Verdict::Unplayed, alive: false },
            Receipt { pgid: 4321, verdict: Verdict::Discarded, alive: false },
        ] {
            assert!(write_exit(&file, &receipt, n(9)));
            assert_eq!(read_exit(&file, 4321, n(9)), Some(receipt));
            assert_eq!(read_exit(&file, 4322, n(9)), None, "another game's receipt");
            assert_eq!(read_exit(&file, 4321, n(8)), None, "an answer to another order");
            assert_eq!(last_word(&file, 4321), (!receipt.alive).then_some(receipt));
        }
        clear(&file);
        assert_eq!(read_exit(&file, 4321, n(9)), None);
        // The sleep save's: a save that is done in a game that goes on.
        let saved = Receipt { pgid: 4321, verdict: Verdict::Saved, alive: true };
        write_answer(&file, &saved, Some(7));
        assert_eq!(read_answer(&file, 4321, 7), Some(saved));
        assert_eq!(read_answer(&file, 4321, 8), None);
        assert_eq!(read_exit(&file, 4321, n(7)), None);
        for damaged in ["", "4321 saved", "4321 maybe - ended 7", "0 saved - ended 7", "x saved - ended 7", "4321 saved - asleep 7", "4321 saved full ended 7", "4321 failed - ended 7",
            "4321 failed soon ended 7", "4321 saved - ended", "4321 saved - ended 0", "4321 saved - ended 7 7", "4321 failed discarded alive 7"] {
            std::fs::write(&file, damaged).unwrap();
            assert_eq!(read_exit(&file, 4321, n(7)), None, "{damaged:?}");
            assert_eq!(last_word(&file, 4321), None, "{damaged:?}");
        }
    }

    /// What may close a game without a question: the last word of this very game to this very order, and only a save.
    #[test]
    fn a_proof_is_one_games_answer_to_one_order() {
        let d = TestDir::new("exit-proof");
        std::fs::create_dir_all(&*d).unwrap();
        let file = d.join("pocket-core.exit");
        let mut sleeper = std::process::Command::new("sleep").arg("60").spawn().unwrap();
        let me = PocketCoreGroup::of(own_pgid()).or_else(|| PocketCoreGroup::of(sleeper.id() as i32));
        let _ = (sleeper.kill(), sleeper.wait());
        let me = me.expect("a process group with a leader");
        let n = |n| NonZeroU64::new(n).unwrap();
        let saved = Receipt { pgid: me.pgid(), verdict: Verdict::Saved, alive: false };
        assert!(write_exit(&file, &saved, n(9)));
        assert!(ReceiptFor::read(&file, &me, n(9)).is_some_and(|p| p.is_for(&me) && p.token() == n(9)));
        assert_eq!(ReceiptFor::read(&file, &me, n(10)), None, "the answer to the order before");
        for other in [Receipt { pgid: me.pgid() + 1, ..saved }, Receipt { verdict: Verdict::Failed(None), ..saved }, Receipt { verdict: Verdict::Discarded, ..saved }, Receipt { alive: true, ..saved }] {
            write_exit(&file, &other, n(9));
            assert_eq!(ReceiptFor::read(&file, &me, n(9)), None, "{other:?}");
        }
    }

    #[test]
    fn a_new_start_is_asked_for_once_and_by_its_own_game() {
        let d = TestDir::new("start-again");
        std::fs::create_dir_all(&*d).unwrap();
        let file = d.join("pocket-core.again");
        let mut sleeper = std::process::Command::new("sleep").arg("60").spawn().unwrap();
        // Only a group's leader names a game: this test's own process may not be one.
        let me = PocketCoreGroup::of(own_pgid()).or_else(|| PocketCoreGroup::of(sleeper.id() as i32));
        let _ = (sleeper.kill(), sleeper.wait());
        let me = me.expect("a process group with a leader");
        for how in [Again::Over, Again::Refused] {
            assert!(ask_again(&file, &me, how));
            assert_eq!(take_again(&file, &me), Some(how));
            assert_eq!(take_again(&file, &me), None, "a second start");
        }
        for foreign in [format!("{} {} 1", me.pgid(), me.started() + 1), format!("{} {} 1", me.pgid() + 1, me.started()), format!("{} {}", me.pgid(), me.started()),
            format!("{} {} 1 1", me.pgid(), me.started()), format!("{} {} yes", me.pgid(), me.started()), String::new()] {
            std::fs::write(&file, &foreign).unwrap();
            assert_eq!(take_again(&file, &me), None, "{foreign:?}");
            assert!(!file.exists());
        }
    }

    #[test]
    fn every_wish_has_a_number_of_its_own() {
        let mut seen: Vec<_> = (0..4).map(|_| std::thread::spawn(|| (0..500).map(|_| new_token()).collect::<Vec<_>>())).flat_map(|t| t.join().unwrap()).collect();
        seen.sort();
        seen.dedup();
        assert_eq!(seen.len(), 2000);
    }
}
