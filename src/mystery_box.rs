//! Mystery Box 5-minute discovery mode: draw an unplayed game from the player's own shelf, play with a gentle
//! one-time 5-minute reminder (never force-stopping gameplay), and choose Favourite, Keep playing, or Next Mystery Box
//! on exit.
//!
//! Pure platform-independent state machine shared across Linux, TrimUI Brick, Android handheld, and Android player.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::shelf_space::ShelfSpace;

/// Gentle discovery trial length: 5 minutes (300 seconds).
pub const TRIAL_DURATION: Duration = Duration::from_secs(5 * 60);
/// Trial length in seconds for Android player launch settings.
pub const TRIAL_SECS: u32 = 300;
/// Environment variable forwarding the active Mystery Box trial duration to Android's player.
pub const TRIAL_SECS_ENV: &str = "POCKETUI_MYSTERY_TRIAL_SECS";
/// Minimum session duration (2 minutes) before a "Next Mystery Box" exit keeps the game in Continue / Playing.
pub const SHORT_PEEK_SECS: u64 = 120;
/// One-time gentle in-game reminder sent at 5 minutes (never interrupts or stops gameplay).
pub const NUDGE_TEXT: &str = "5 minutes up. Quit anytime to favourite or try the next Mystery Box.";
/// Warm empty-pool message when every unplayed game on the shelf has been tried.
pub const ALL_PLAYED_NOTE: &str = "You've tried every unplayed game on your shelf!";

/// Active in-game Mystery Box session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub system: String,
    pub system_name: String,
    pub name: String,
    pub path: PathBuf,
    pub stripe: u32,
    pub started_at: Instant,
    /// True once the gentle 5-minute reminder has been sent (never sent twice).
    pub nudged: bool,
    /// Paths already drawn in this discovery chain so "Next Mystery Box" never repeats.
    pub seen: Vec<PathBuf>,
    /// Whether this game was absent from `recents` before this trial (for short-peek Continue hygiene).
    pub was_in_recents: bool,
}

impl Session {
    pub fn new(
        system: String,
        system_name: String,
        name: String,
        path: PathBuf,
        stripe: u32,
        started_at: Instant,
        mut seen: Vec<PathBuf>,
        was_in_recents: bool,
    ) -> Self {
        if !seen.contains(&path) {
            seen.push(path.clone());
        }
        Self {
            system,
            system_name,
            name,
            path,
            stripe,
            started_at,
            nudged: false,
            seen,
            was_in_recents,
        }
    }

    /// True once `now` reaches or passes the 5-minute mark and the reminder has not been sent yet.
    pub fn should_nudge(&self, now: Instant) -> bool {
        !self.nudged && now.saturating_duration_since(self.started_at) >= TRIAL_DURATION
    }

    /// Marks the 5-minute reminder as sent if due. Returns `true` at most once per session and never stops gameplay.
    pub fn mark_nudged(&mut self, now: Instant) -> bool {
        if self.should_nudge(now) {
            self.nudged = true;
            true
        } else {
            false
        }
    }

    /// Whether the try is still on: its game runs, its start is being prepared, or a question before that start waits for
    /// its answer (the clock, a Continue that can't be protected). Otherwise the start was refused, failed or cancelled, and
    /// a later start of the same game is no try.
    pub fn is_on(&self, running: Option<&Path>, starting: Option<&Path>, asked: Option<&Path>) -> bool {
        [running, starting, asked].contains(&Some(self.path.as_path()))
    }

    /// When the event loop should wake to send the gentle 5-minute reminder, or `None` once already sent.
    pub fn next_nudge_at(&self) -> Option<Instant> {
        (!self.nudged).then(|| self.started_at + TRIAL_DURATION)
    }
}

/// The three post-game choices on the Mystery Box exit sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExitChoice {
    /// Star the game, mark Playing, close Mystery Box, and return to shelf.
    Favourite,
    /// Resume this exact game right away as a normal session (no more Mystery Box timer).
    KeepPlaying,
    /// Draw another unplayed game immediately.
    NextBox,
}

impl ExitChoice {
    pub const ALL: [ExitChoice; 3] = [ExitChoice::Favourite, ExitChoice::KeepPlaying, ExitChoice::NextBox];

    pub fn from_index(i: usize) -> ExitChoice {
        Self::ALL[i.min(Self::ALL.len() - 1)]
    }

    pub fn label(self) -> &'static str {
        match self {
            ExitChoice::Favourite => "Favourite",
            ExitChoice::KeepPlaying => "Keep playing",
            ExitChoice::NextBox => "Next Mystery Box",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            ExitChoice::Favourite => "Add to Favourites and keep it on your shelf.",
            ExitChoice::KeepPlaying => "Jump right back in with no timer.",
            ExitChoice::NextBox => "Draw another unplayed game for 5 minutes.",
        }
    }
}

/// Overlay state shown on the shelf before launch (`Reveal`) and after exiting (`Exit`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Overlay {
    Reveal {
        system: String,
        system_name: String,
        name: String,
        path: PathBuf,
        stripe: u32,
        seen: Vec<PathBuf>,
    },
    Exit {
        system: String,
        system_name: String,
        name: String,
        path: PathBuf,
        stripe: u32,
        secs: u64,
        sel: usize,
        seen: Vec<PathBuf>,
        was_in_recents: bool,
    },
}

/// Whether Mystery Box is offered on this shelf: disabled in Kids Mode and on empty libraries.
pub fn available(kids_live: bool, has_games: bool) -> bool {
    !kids_live && has_games
}

/// Whether the post-game 3-way discovery sheet may open after `game_exited`.
/// Always yields to failed starts, crash/save notices, Kids Mode, and Cartridge power-off.
pub fn should_open_exit_sheet(never_started: bool, has_notice: bool, kids_live: bool, poweroff: bool) -> bool {
    !never_started && !has_notice && !kids_live && !poweroff
}

/// Whether a Mystery Box trial should stay in Continue / Playing status after the player chooses `choice`.
/// Choosing `NextBox` after a quick peek (< 2 min) keeps Continue and Playing clean.
pub fn keep_in_continue(choice: ExitChoice, secs: u64) -> bool {
    matches!(choice, ExitChoice::Favourite | ExitChoice::KeepPlaying) || secs >= SHORT_PEEK_SECS
}

/// The Shelf space shelf with the game of a try that ran `secs` seconds on it: after the full five minutes the game goes
/// from the crate onto a free place. None when the shelf stays as it is: the try was shorter, Shelf space is off, the
/// game stands there already or no place is free (another game never makes room for it).
pub fn shelf_after_try(space: &ShelfSpace, game: &Path, secs: u64) -> Option<ShelfSpace> {
    if secs < u64::from(TRIAL_SECS) || !space.on() || space.free() == 0 || space.on_shelf(game) {
        return None;
    }
    let mut next = space.clone();
    next.put(game).then_some(next)
}

/// Concise play-time summary shown on the post-game exit sheet.
pub fn played_label(secs: u64) -> String {
    let mins = secs / 60;
    if mins == 0 {
        "Under 1 min played".into()
    } else if mins == 1 {
        "1 min played".into()
    } else {
        format!("{mins} min played")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mystery_box_nudges_once_at_five_minutes_and_never_forces_exit() {
        let t0 = Instant::now();
        let mut s = Session::new(
            "gba".into(),
            "Game Boy Advance".into(),
            "Golden Sun".into(),
            PathBuf::from("/roms/gba/Golden Sun.gba"),
            0x5b4aa6,
            t0,
            Vec::new(),
            false,
        );
        assert!(!s.should_nudge(t0));
        assert!(!s.should_nudge(t0 + Duration::from_secs(299)));
        assert!(!s.mark_nudged(t0 + Duration::from_secs(299)));
        assert!(s.next_nudge_at().is_some());

        // Exactly at 5 minutes (300 s): triggers once.
        assert!(s.should_nudge(t0 + Duration::from_secs(300)));
        assert!(s.mark_nudged(t0 + Duration::from_secs(300)));
        assert!(s.nudged);
        assert_eq!(s.next_nudge_at(), None);

        // Never triggers a second time even hours later (never force-stops gameplay).
        assert!(!s.should_nudge(t0 + Duration::from_secs(3600)));
        assert!(!s.mark_nudged(t0 + Duration::from_secs(3600)));
    }

    #[test]
    fn mystery_box_exit_sheet_yields_to_crash_notice_kids_mode_and_never_started() {
        assert!(should_open_exit_sheet(false, false, false, false));
        assert!(!should_open_exit_sheet(true, false, false, false), "never_started must show error, not sheet");
        assert!(!should_open_exit_sheet(false, true, false, false), "crash/save notice wins over sheet");
        assert!(!should_open_exit_sheet(false, false, true, false), "Kids Mode never opens Mystery Box sheet");
        assert!(!should_open_exit_sheet(false, false, false, true), "cartridge power-off must not open sheet");
    }

    #[test]
    fn mystery_box_next_after_short_peek_does_not_pollute_continue_or_playing_status() {
        assert!(!keep_in_continue(ExitChoice::NextBox, 0));
        assert!(!keep_in_continue(ExitChoice::NextBox, 45));
        assert!(!keep_in_continue(ExitChoice::NextBox, 119));
        assert!(keep_in_continue(ExitChoice::NextBox, 120));
        assert!(keep_in_continue(ExitChoice::NextBox, 300));
        assert!(keep_in_continue(ExitChoice::Favourite, 20));
        assert!(keep_in_continue(ExitChoice::KeepPlaying, 20));
    }

    /// A try's game goes onto the shelf only after the whole five minutes and only onto a free place. In every other case
    /// (a shorter try, on the shelf already, a full shelf, Shelf space off) the shelf stays exactly as it was.
    #[test]
    fn a_full_try_puts_its_game_on_a_free_place_and_never_moves_another() {
        let p = |s: &str| PathBuf::from(format!("/roms/gba/{s}.gba"));
        let shelf = |limit: u32, games: &[&str]| {
            let dir = tempfile::tempdir().unwrap();
            let list: Vec<String> = games.iter().map(|g| p(g).to_string_lossy().into_owned()).collect();
            let body = serde_json::json!({ "limit": limit, "shelf": list }).to_string();
            std::fs::write(dir.path().join("shelf_space.json"), body).unwrap();
            ShelfSpace::load(dir.path())
        };
        let roomy = shelf(3, &["a", "b"]);
        assert_eq!(shelf_after_try(&roomy, &p("new"), 0), None, "quit at once");
        assert_eq!(shelf_after_try(&roomy, &p("new"), 299), None, "a second short");
        for secs in [300, 4000] {
            let next = shelf_after_try(&roomy, &p("new"), secs).expect("played the five minutes, a place is free");
            assert_eq!(next.shelf, [p("a"), p("b"), p("new")], "{secs} s: at the end, the others where they were");
            assert_eq!((next.limit, next.free()), (Some(3), 0));
            assert_eq!(shelf_after_try(&next, &p("new"), secs), None, "only once");
            assert_eq!(shelf_after_try(&next, &p("other"), secs), None, "full now: nothing makes room");
        }
        assert_eq!(shelf_after_try(&roomy, &p("a"), 300), None, "on the shelf already");

        let mut off = shelf(3, &["a"]);
        off.switch_off();
        assert_eq!(shelf_after_try(&off, &p("new"), 300), None, "Shelf space off: what it remembers stays");
        assert_eq!(shelf_after_try(&ShelfSpace::default(), &p("new"), 300), None, "never switched on");
    }

    #[test]
    fn mystery_box_respects_kids_mode_availability() {
        assert!(available(false, true));
        assert!(!available(true, true), "disabled in Kids Mode");
        assert!(!available(false, false), "disabled on empty library");
    }

    #[test]
    fn exit_choice_three_way_labels_and_played_label() {
        assert_eq!(ExitChoice::ALL.len(), 3);
        assert_eq!(ExitChoice::Favourite.label(), "Favourite");
        assert_eq!(ExitChoice::KeepPlaying.label(), "Keep playing");
        assert_eq!(ExitChoice::NextBox.label(), "Next Mystery Box");
        assert_eq!(played_label(30), "Under 1 min played");
        assert_eq!(played_label(60), "1 min played");
        assert_eq!(played_label(305), "5 min played");
    }
}
