//! The one rule for messages on the shelf (docs/DESIGN.md, "Messages"): a short confirmation is a toast
//! (`App::toast`, `toast_len`: by its length, 2 s at the least), and what went wrong, or needs a decision, is a notice
//! (`App::warn`): a card at the top that stays until A, B or a tap closes it, so a player who looked away still reads
//! the reason. The notice is drawn over every page of the shelf, not only over Home.

use pocket_ui::gfx::Canvas;
use pocket_ui::notice::Notice;
use pocket_ui::pad::PadEvent;
use pocket_ui::touch::{Phase, TouchEvent};

use super::{App, CANCEL, CONFIRM};

impl App {
    /// Says what went wrong: a notice that stays until it is closed. One that is up is not pushed away unread: the
    /// new words wait and come up when it is closed.
    pub(crate) fn warn(&mut self, text: impl Into<String>) {
        let text = text.into();
        match &self.notice {
            Some(up) if up.text() == text => {}
            Some(_) if !self.notice_later.contains(&text) => self.notice_later.push(text),
            Some(_) => {}
            None => self.notice = Some(Notice::new(text)),
        }
        self.request_redraw();
    }

    /// A page other than Home was painted this frame: the notice goes over it too (Home paints its own, under the
    /// toast).
    pub(crate) fn paint_notice_over_page(&mut self, c: &mut Canvas) {
        if self.notice_painted || self.running.is_some() || self.sleep.overlay().is_some() {
            return;
        }
        self.paint_shelf_notice(c);
    }

    /// Whether a notice is painted over the page this frame and owns A and B (Home's own or `paint_notice_over_page`),
    /// asked before the page paints its hint bar. Not under Kids Mode's screens: they take every button first
    /// (`kids_pad`), so their own hints stay (review 02.12.2026). Not while something is painted over the notice either
    /// (`overlay_over_notice`).
    pub(crate) fn notice_over_page_now(&self) -> bool {
        self.notice.is_some() && !self.android_files_ask && self.running.is_none() && self.sleep.overlay().is_none() && self.kids_view().is_none()
            && !self.overlay_over_notice()
    }

    /// Quick settings, the power menu and the time screens (`sys`), and the dialog before EmulationStation (`leave`),
    /// paint after the notice and cover it: while one is open its A and B are its own, and the notice waits behind it
    /// (0.8.2: A on the power menu's Sleep only closed the hidden notice; under the update notice it opened Updates).
    fn overlay_over_notice(&self) -> bool {
        self.sys.is_open() || self.leave.is_some()
    }

    /// The file-access sheet takes the whole screen. A pending notice waits for the shelf. Under quick settings, the
    /// power menu or the EmulationStation dialog it waits too: its "Press A to close." would stand over the menu that
    /// owns A, and a notice not on the screen is never closed unseen (`notice_can_close` asks `notice_painted`).
    pub(crate) fn paint_shelf_notice(&mut self, c: &mut Canvas) -> i32 {
        let bottom = self.notice.as_ref().filter(|_| !self.android_files_ask && !self.overlay_over_notice()).map_or(0, |n| n.paint(c, &mut self.text));
        self.notice_painted = bottom > 0;
        bottom
    }

    fn notice_can_close(&self) -> bool {
        !self.android_files_ask && self.notice_painted && self.notice.is_some() && self.running.is_none() && !self.overlay_over_notice()
    }

    /// A or B closes a notice that is on the screen, and nothing else happens with that press (Android's update card:
    /// the press goes on to the shelf). Any other button works as usual and leaves the notice up.
    pub(crate) fn close_notice_pad(&mut self, pe: &PadEvent) -> bool {
        let PadEvent::Button { button, pressed: true, .. } = pe else { return false };
        if !self.notice_can_close() || !(*button == CONFIRM || *button == CANCEL) {
            return false;
        }
        // Android's installer at work (`app_update_hint`): B stops it, A leaves the card up (it is what is going on).
        if self.notice.as_ref().is_some_and(Notice::cancels_update) {
            if *button == CANCEL {
                self.cancel_android_install();
            }
            return true;
        }
        // Android's "newer pocket-ui is ready" card (walk 03.12.2026, item 8): A is the shelf's (Play, Continue), never an
        // install a player back from a game didn't mean. On the shelf A or B closes the card and does what it always does;
        // over any other page (Settings, a card) it only closes it, as before, so A never also chooses a row the player
        // can't see behind the card (review 03.12.2026). The card names Settings › System › Updates, where the install is.
        if pocket_ui::device::android_profile() && self.notice.as_ref().is_some_and(|n| n.opens_updates() && !n.installs_from_card()) {
            let w = self.where_now();
            let on_shelf = matches!(w.place, super::app_where::Place::Shelf(_)) && w.covers.iter().all(|c| matches!(c, super::app_where::Cover::Notice));
            self.drop_notice();
            return !on_shelf;
        }
        // The "newer pocket-ui is ready" card: A goes to the Updates page, B only closes (`app_update_hint`).
        let to_updates = *button == CONFIRM && self.notice.as_ref().is_some_and(Notice::opens_updates);
        let from_card = to_updates && self.notice.as_ref().is_some_and(Notice::installs_from_card);
        self.drop_notice();
        if from_card {
            self.install_card_update_from_notice();
        } else if to_updates {
            self.open_updates_from_notice();
        }
        true
    }

    /// A tap closes it, and the finger does nothing else.
    pub(crate) fn close_notice_touch(&mut self, t: &TouchEvent) -> bool {
        if t.phase != Phase::Down || !self.notice_can_close() {
            return false;
        }
        self.touch_rec.reset();
        self.drop_notice();
        true
    }

    fn drop_notice(&mut self) {
        // The "is ready" card closed by the player is the one that counts as said (`app_update_hint`).
        if self.notice.as_ref().is_some_and(|n| n.opens_updates() && !n.installs_from_card()) {
            self.update_hint_closed();
        }
        self.notice = (!self.notice_later.is_empty()).then(|| Notice::new(self.notice_later.remove(0)));
        self.notice_painted = false;
        self.request_redraw();
    }
}
