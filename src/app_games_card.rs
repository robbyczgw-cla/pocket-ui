//! What the shelf does when a games card comes or goes.

use std::time::Instant;

use pocket_ui::games_card::Change;

use super::{App, Notice};

/// Over the shelf, once, after a games card came out; over a game it waits until the game ended.
pub(crate) const CARD_OUT: &str = "Your games card came out. Put it back to play: your games and saves are on it. A game that was running couldn't save after that moment.";
const CARD_IN: &str = "Games card found. Its games show together with the games on your first card.";
/// The games card is back after it came out during this run (0.9 #9): a loose card can slip out again, so the saves on
/// it are backed up now (A: Backup & reset, whose folders go to the games card).
pub(crate) const CARD_BACK: &str = "Your games card is back. Since it slipped out once, back up your saves just in case.";


impl App {








    pub(crate) fn games_card_changed(&mut self, change: Change) {
        println!("games card: {change:?}");
        // Back after it came out this run (also during a game): the word that it is out is stale, the offer to back up
        // its saves waits for a free shelf.
        if change == Change::Came && std::mem::take(&mut self.card_was_out) {
            self.card_out_note = false;
            self.card_back_note = true;
            if self.notice.as_ref().is_some_and(|n| n.text() == CARD_OUT) {
                self.notice = None;
            }
        }
        match change {
            // Not over a game: its files stay where they are, the folders are read when it has ended.
            Change::Came | Change::Left if self.running.is_some() => self.library_ui_rescan_after_game(),
            Change::Came => {
                self.card_out_note = false;
                if !self.card_back_note {
                    self.toast = Some((CARD_IN.to_string(), Instant::now()));
                }
                self.library_rescan("a games card came");
            }
            Change::Left => {
                self.library_rescan("back on the first card");
            }
            Change::Gone => {
                self.card_out_note = true;
                self.card_was_out = true;
                // Out again: an offer to back it up is no use now.
                self.card_back_note = false;
                if self.notice.as_ref().is_some_and(|n| n.text() == CARD_BACK) {
                    self.notice = None;
                }
            }
        }
        self.games_card_say();
    }

    /// The word about a card that came out, or that is back after it did, as soon as nothing is in its way (after each
    /// event).
    pub(crate) fn games_card_say(&mut self) {
        if self.running.is_some() || self.notice.is_some() {
            return;
        }
        if std::mem::take(&mut self.card_out_note) {
            self.notice = Some(Notice::new(CARD_OUT.to_string()).more(pocket_ui::notice::more::SECOND_CARD));
        } else if self.card_back_note && self.shelf_notice_free() {
            // An offer, not news: on the shelf, never over a page.
            self.card_back_note = false;
            self.notice = Some(Notice::new(CARD_BACK).go(pocket_ui::notice::Go::Backup).more(pocket_ui::notice::more::SECOND_CARD));
        }
    }
}
