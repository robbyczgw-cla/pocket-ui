//! Part of the pocket-ui binary: the start after a switch-off after sleeping (`pocket_ui::auto_off`) says why the
//! Pocket was off, once and calmly: "Switched off after 3 h asleep to save the battery."
//!
//! - The resume note sent the start into the game (`on_start` rule 1, whatever On start says), and it is a pocket-core
//!   game: over the game, as pocket-core's `note` (a line at the bottom for a few seconds). pocket-core makes its
//!   command FIFO a moment after it starts, so a thread of its own tries until it can write (at most `TRY_FOR`).
//! - Another emulator: on the shelf when the game ends (pocket-ui's window is under the game until then).
//! - No game (switched off on the shelf, or the game's file is gone): on the shelf right away.
//!
//! The switch-off at an empty battery (`low_battery::EmptyNote`, 0.9) is said the same way: "The battery ran out, so the
//! Pocket switched off. Metroid Fusion was saved first, right where you were." SELECT on the shelf's card opens the
//! manual about the battery, or about sleep after a switch-off after sleeping.

use std::time::{Duration, Instant};

use pocket_ui::notice::Notice;

use super::App;

/// The manual's place for the line (`notice::more`): the battery's after an empty one, sleep's after a switch-off
/// after sleeping; another line kept for after a game (`after_game_note`) has none.
fn more_about(text: &str) -> Option<&'static str> {
    if text.starts_with(pocket_ui::low_battery::EMPTY_SAID) {
        Some(pocket_ui::notice::more::BATTERY)
    } else if text.starts_with("Switched off after") {
        Some(pocket_ui::notice::more::SLEEP)
    } else {
        None
    }
}

fn notice(text: String) -> Notice {
    let place = more_about(&text);
    let n = Notice::new(text);
    match place {
        Some(p) => n.more(p),
        None => n,
    }
}

/// How long the thread keeps trying to reach a starting pocket-core.
const TRY_FOR: Duration = Duration::from_secs(30);
const TRY_EVERY: Duration = Duration::from_millis(200);

impl App {
    /// At start, after the game of the resume note was started (or not).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) fn say_switched_off(&mut self) {
        let Some(text) = self.sleep.take_switched_off() else { return };
        println!("start: {text}");
        // The resume note's game is usually still being prepared here (`queue_launch` runs beside its animation): it
        // counts as running, so the line goes over it or waits for its end instead of a notice it would hide and the
        // game's end would replace.
        let pending = self.pending_launch.as_ref().map(|p| matches!(p.run.player, super::Player::Hosted));
        match (&self.running, pending) {
            (None, Some(true)) => self.note_over_starting_game(text),
            (None, Some(false)) => self.after_game_note = Some(text),
            (running, _) => self.switched_off_now(running.as_ref().map(|r| r.hosted()), text),
        }
    }

    /// Over a pocket-core game, as its `note`; pocket-core makes its command FIFO a moment after it starts, so a thread
    /// of its own tries until it can write (at most `TRY_FOR`).
    fn note_over_starting_game(&mut self, text: String) {
        let line = format!("note {text}");
        let _ = std::thread::Builder::new().name("switched-off-note".into()).spawn(move || {
            let end = Instant::now() + TRY_FOR;
            while !pocket_ui::control::pocket_core(&line) && Instant::now() < end {
                std::thread::sleep(TRY_EVERY);
            }
        });
    }

    /// `hosted`: the game that runs is pocket-core's (Some(true)), another emulator's (Some(false)), none (None).
    fn switched_off_now(&mut self, hosted: Option<bool>, text: String) {
        match hosted {
            Some(true) => self.note_over_starting_game(text),
            Some(false) => self.after_game_note = Some(text),
            None if self.notice.is_none() => self.notice = Some(notice(text)),
            // A notice of its own is up (a crash before): this one beside it, smaller.
            None => self.toast = Some((text, Instant::now())),
        }
    }

    /// A game ended: the switch-off's line, if it is still to be said and nothing else is.
    pub(crate) fn switched_off_after_game(&mut self) {
        if let Some(text) = self.after_game_note.take() {
            if self.notice.is_none() {
                self.notice = Some(notice(text));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_after_a_switch_off_opens_the_manual_where_it_belongs() {
        let empty = pocket_ui::low_battery::EmptyNote { game: Some("Metroid Fusion".into()), ran: true }.text();
        assert_eq!(more_about(&empty), Some(pocket_ui::notice::more::BATTERY));
        #[cfg(not(feature = "brick"))]
        let slept = pocket_ui::auto_off::Note { hours: 3, brightness: None }.text();
        #[cfg(feature = "brick")]
        let slept = pocket_ui::auto_off::Note { minutes: 180, hours: 0, brightness: None }.text();
        assert_eq!(more_about(&slept), Some(pocket_ui::notice::more::SLEEP));
        assert_eq!(more_about("Battery reading reset."), None);
    }
}
