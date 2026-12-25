//! The exit save's receipt: pocket-core says whether its exit save (battery save and auto-resume state) is really on the
//! card, written, synced and read back the same (`fsutil::verify_on_card`), and pocket-ui's power off goes by it
//! (`sleep`): a game that ended is no proof any more that it saved.
//!
//! One line in [`FILE`] (tmpfs): `<pgid> <saved|failed> <word> <alive|ended>`, written by pocket-core after the exit save
//! and before its teardown, for every kind of Quit. `pgid` is pocket-core's process group (pocket-ui's handle of the
//! game), so a receipt left by another game never counts. pocket-ui removes the file before it asks a game to quit.
//!
//! `quit confirm` (`core_command::Quit::Confirm`, the power off's quit) asks pocket-core to keep the game when the save is
//! not confirmed: it stays, paused, writes `… failed <word> alive`, and waits for the next command (`quit` ends it anyway,
//! `resume` plays on). `quit relaunch` (`core_command::Quit::Relaunch`, a new start with other core options) does the same.

use std::path::{Path, PathBuf};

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
    /// Battery save and moment on the card as written (or nothing of them to write: no states for the system, the
    /// freeze guard keeping the Continue there was, `quit nosave`'s battery save only).
    Saved,
    /// Not confirmed: why, when it is something the player can act on (a full card), else None (the card held other
    /// bytes than were written, or the save was blocked).
    Failed(Option<Trouble>),
    /// `quit confirm` of a game that looked frozen (`freeze_guard`): its moment wasn't written, the Continue before it
    /// stays. Not a failure of the card, but no save of now either: the power off asks.
    Frozen,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Receipt {
    pub pgid: i32,
    pub verdict: Verdict,
    /// pocket-core kept the game after a failed `quit confirm`: paused, waiting for pocket-ui's answer.
    pub alive: bool,
}

impl Receipt {
    pub fn saved(&self) -> bool {
        self.verdict == Verdict::Saved
    }

    /// Why the save failed, when the player can act on it.
    pub fn trouble(&self) -> Option<Trouble> {
        match self.verdict {
            Verdict::Saved | Verdict::Frozen => None,
            Verdict::Failed(t) => t,
        }
    }

    fn line(&self) -> String {
        let (verdict, word) = match self.verdict {
            Verdict::Saved => ("saved", "-"),
            Verdict::Failed(t) => ("failed", t.map_or("unconfirmed", Trouble::word)),
            Verdict::Frozen => ("failed", "frozen"),
        };
        format!("{} {verdict} {word} {}\n", self.pgid, if self.alive { "alive" } else { "ended" })
    }

    fn parse(line: &str) -> Option<Receipt> {
        Self::parse_with_token(line).map(|(r, _)| r)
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
            "saved" => Verdict::Saved,
            "failed" if word == "frozen" => Verdict::Frozen,
            "failed" => Verdict::Failed(Trouble::from_word(word)),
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

/// pocket-core: leaves `receipt` in `file`, whole or not at all (a temporary file put in place). tmpfs: no sync.
pub fn write_to(file: &Path, receipt: &Receipt) {
    if let Err(e) = crate::fsutil::replace_file(file, receipt.line().as_bytes()) {
        eprintln!("exit save: couldn't leave its receipt in {}: {e}", file.display());
    }
}

/// pocket-ui: the receipt game `pgid` left in `file`, if any. Another game's, a damaged one or none: None.
pub fn read_for(file: &Path, pgid: i32) -> Option<Receipt> {
    std::fs::read_to_string(file).ok().as_deref().and_then(Receipt::parse).filter(|r| r.pgid == pgid)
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
    fn a_receipt_is_read_back_as_written_and_only_for_its_own_game() {
        let d = TestDir::new("exit-receipt");
        std::fs::create_dir_all(&*d).unwrap();
        let file = d.join("pocket-core.exit");
        for receipt in [
            Receipt { pgid: 4321, verdict: Verdict::Saved, alive: false },
            Receipt { pgid: 4321, verdict: Verdict::Failed(Some(Trouble::Full)), alive: true },
            Receipt { pgid: 4321, verdict: Verdict::Failed(Some(Trouble::Unwritable)), alive: false },
            Receipt { pgid: 4321, verdict: Verdict::Failed(None), alive: true },
            Receipt { pgid: 4321, verdict: Verdict::Frozen, alive: true },
        ] {
            write_to(&file, &receipt);
            assert_eq!(read_for(&file, 4321), Some(receipt));
            assert_eq!(read_for(&file, 4322), None, "another game's receipt");
        }
        clear(&file);
        assert_eq!(read_for(&file, 4321), None);
        // The sleep save's: only the answer to this request (a late one to the request before is not it).
        let saved = Receipt { pgid: 4321, verdict: Verdict::Saved, alive: true };
        write_answer(&file, &saved, Some(7));
        assert_eq!(read_answer(&file, 4321, 7), Some(saved));
        assert_eq!(read_answer(&file, 4321, 8), None);
        assert_eq!(read_for(&file, 4321), Some(saved));
        for damaged in ["", "4321 saved", "4321 maybe - ended", "0 saved - ended", "x saved - ended", "4321 saved - asleep"] {
            std::fs::write(&file, damaged).unwrap();
            assert_eq!(read_for(&file, 4321), None, "{damaged:?}");
        }
    }
}
