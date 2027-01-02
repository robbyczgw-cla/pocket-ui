//! What the shelf does when a games card comes or goes.

use std::path::Path;
use std::time::Instant;

use pocket_ui::games_card::Change;

use super::{App, Notice};

/// Over the shelf, once, after a games card came out; over a game it waits until the game ended.
pub(crate) const CARD_OUT: &str = "Your games card came out. Put it back to play: your games and saves are on it. A game that was running couldn't save after that moment.";
const CARD_IN: &str = "Games card found. Its games show together with the games on your first card.";
/// The games card is back after it came out during this run (0.9 #9): a loose card can slip out again, so the saves on
/// it are backed up now (A: Backup & reset, whose folders go to the games card).
pub(crate) const CARD_BACK: &str = "Your games card is back. Since it slipped out once, back up your saves just in case.";
/// Before a game of the second card that would start as new although a save of it is there (`foreign_save`).
pub(crate) const FOREIGN_SAVE: &str = "Another system's save for this game is on the card. A copy is used if it fits, else the game starts as new. The original stays.";


impl App {








    /// At start: why the card in the second slot isn't on the shelf (PaperPlaneOS, `games_card::take_note`).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) fn say_games_card_note(&mut self) {
        let Some(text) = pocket_ui::games_card::take_note(std::path::Path::new(pocket_ui::games_card::NOTE)) else { return };
        println!("start: {text}");
        self.warn(text);
    }

    /// Before a game of the second card whose only save is another system's: asked, not started as new without a word.
    /// True when it asked (the start waits for the answer). A starts it, B goes back (`Go::ForeignSave`).
    pub(crate) fn foreign_save_first(&mut self, system: &str, name: &str, path: &Path) -> bool {
        use pocket_ui::notice::Go;
        // The question is up (a second A came before it was painted): the start waits for its answer.
        if self.notice.as_ref().and_then(Notice::leads_to).is_some_and(|g| matches!(g, Go::ForeignSave { path: p, .. } if p == path)) {
            return true;
        }
        // PSP keeps its saves as folders in a memory stick of its own.
        if system == "psp" || self.foreign_save_ok.iter().any(|p| p == path) {
            return false;
        }
        let Some(games) = pocket_ui::library::games_card_root() else { return false };
        let patches = pocket_ui::softpatch::active_patches(&self.data_dir, path);
        // The game as a start sees it, when it was played here before.
        let played = self.recents.list.iter().find(|r| r.path == path).and_then(|r| self.frozen_game(r));
        if !pocket_ui::foreign_save::unread(&games, system, path, &patches, played.as_ref()) {
            return false;
        }
        println!("launch: {name} has another system's save only: asked first");
        if let Some(waiting) = self.notice.take() {
            self.notice_later.insert(0, waiting.text().to_string());
        }
        let go = Go::ForeignSave { system: system.to_string(), name: name.to_string(), path: path.to_path_buf() };
        self.notice = Some(Notice::new(FOREIGN_SAVE).go(go).more(pocket_ui::notice::more::SECOND_CARD));
        self.request_redraw();
        true
    }

    pub(crate) fn games_card_changed(&mut self, change: Change) {
        println!("games card: {change:?}");
        // The start script has looked at the slot while the shelf already showed: the card's games, or why it isn't one.
        if change == Change::Looked {
            return match pocket_ui::library::games_card_root() {
                Some(_) => self.games_card_changed(Change::Came),
                None => self.say_games_card_note(),
            };
        }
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
            Change::Looked => {}
            // Not over a game: its files stay where they are, the folders are read when it has ended.
            Change::Came | Change::Left if self.running.is_some() => self.library_ui_rescan_after_game(),
            Change::Came => {
                self.card_out_note = false;
                if !self.card_back_note {
                    self.toast = Some((CARD_IN.to_string(), Instant::now()));
                }
                // A read that runs may have listed the folders before the card changed: one more follows it
                // (`library_apply_pending`).
                if !self.library_rescan("a games card came") {
                    self.library_ui_rescan_after_game();
                }
            }
            Change::Left => {
                if !self.library_rescan("back on the first card") {
                    self.library_ui_rescan_after_game();
                }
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
