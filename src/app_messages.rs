//! The one rule for messages on the shelf (docs/DESIGN.md, "Messages"): a short confirmation is a toast
//! (`App::toast`, `toast_len`: by its length, 2 s at the least), and what went wrong, or needs a decision, is a notice
//! (`App::warn`): a card at the top that stays until A, B or a tap closes it, so a player who looked away still reads
//! the reason. The notice is drawn over every page of the shelf, not only over Home.

use pocket_ui::gfx::Canvas;
use pocket_ui::notice::{Go, Notice};
use pocket_ui::pad::{Button, PadEvent};
use pocket_ui::touch::{Phase, TouchEvent};

use super::{App, CANCEL, CONFIRM};

impl App {
    /// What the launcher left for this start in its folder `root` (deploy/run-pocket-ui.sh): that it handed over to
    /// EmulationStation by itself last time (`rescue`), or took back a version that didn't start or kept crashing
    /// (`update-pending`, known-good). Each said once.
    pub(crate) fn say_launcher_notes(&mut self, root: &std::path::Path) {
        if let Some(note) = pocket_ui::rescue::take_es_note(root) {
            if self.notice.is_none() {
                self.notice = Some(Notice::new(note));
            } else {
                self.toast = Some((note, std::time::Instant::now()));
            }
        }
        if let Some(version) = pocket_ui::update::take_rollback_note(root) {
            let note = format!("Version {version} didn't start properly, so the last version that worked is back.");
            self.warn(note.clone());
            self.updates.message = Some(note);
        }
    }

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
        // The manual (opened by a notice's SELECT, or from Settings) is read whole: a notice waits under it, and A and B
        // stay the manual's until B leaves it (B on the clock question started the game from the manual).
        if self.notice_painted || self.running.is_some() || self.sleep.overlay().is_some() || self.settings_page == Some(super::SettingsPage::Manual) {
            return;
        }
        self.paint_shelf_notice(c);
    }

    /// Whether a notice is painted over the page this frame and owns A and B (Home's own or `paint_notice_over_page`),
    /// asked before the page paints its hint bar. Not under Kids Mode's screens: they take every button first
    /// (`kids_pad`), so their own hints stay. Not while something is painted over the notice either
    /// (`overlay_over_notice`), nor while the manual SELECT opened from it is up (the notice waits under it).
    pub(crate) fn notice_over_page_now(&self) -> bool {
        self.notice.is_some() && !self.android_files_ask && self.running.is_none() && self.sleep.overlay().is_none() && self.kids_view().is_none()
            && !self.overlay_over_notice() && self.settings_page != Some(super::SettingsPage::Manual)
    }

    /// Quick settings, the power menu and the time screens (`sys`), and the dialog before EmulationStation (`leave`),
    /// paint after the notice and cover it: while one is open its A and B are its own, and the notice waits behind it
    /// (0.8.2: A on the power menu's Sleep only closed the hidden notice; under the update notice it opened Updates).
    /// The tour ("New in this version", Settings › Tour) is read whole too: a notice that comes while it is open (a
    /// library scan that found files it can't read) waits until it is closed, and A and B stay the tour's. Not one
    /// about the battery: a low battery is told at once, over the tour, while there is time to plug in.
    fn overlay_over_notice(&self) -> bool {
        self.sys.is_open() || self.leave.is_some() || (self.tour.is_open() && !self.notice_about_battery())
    }

    /// The notice up is about the battery (its manual page, `notice::more::BATTERY`): it never waits behind the tour.
    pub(crate) fn notice_about_battery(&self) -> bool {
        self.notice.as_ref().is_some_and(|n| n.more_at() == Some(pocket_ui::notice::more::BATTERY))
    }

    /// The file-access sheet takes the whole screen. A pending notice waits for the shelf. Under quick settings, the
    /// power menu or the EmulationStation dialog it waits too: its "Press A to close." would stand over the menu that
    /// owns A, and a notice not on the screen is never closed unseen (`notice_can_close` asks `notice_painted`).
    /// Where the notice owns A and B (`notice_over_page_now`) the page's hint bar gave way, and the notice paints its own
    /// there (`Notice::keys`: A where it leads, SELECT More about this, B Close); its card then needs no line saying so.
    /// Under Kids Mode's screens, which take every button first, the card keeps its line and no bar.
    pub(crate) fn paint_shelf_notice(&mut self, c: &mut Canvas) -> i32 {
        self.notice_keys.clear();
        let Some(n) = self.notice.as_ref().filter(|_| !self.android_files_ask && !self.overlay_over_notice()) else {
            self.notice_painted = false;
            return 0;
        };
        let bottom = if self.notice_over_page_now() {
            let keys = n.keys();
            let bottom = n.paint_over_keys(c, &mut self.text);
            // The page's bar is hidden for this frame (`kit::HintsHidden`); the notice's own is the one painted.
            let _shown = pocket_ui::kit::HintsHidden::new(false);
            self.notice_keys = pocket_ui::kit::page_hints(c, &mut self.text, &keys);
            bottom
        } else {
            n.paint(c, &mut self.text)
        };
        self.notice_painted = bottom > 0;
        bottom
    }

    /// The notice takes A, B and SELECT only while it is the layer in front: painted in the last frame, and no quick
    /// settings or power menu over it (B on the clock question must never start a game from there).
    pub(crate) fn notice_can_close(&self) -> bool {
        !self.android_files_ask && self.notice_painted && self.notice.is_some() && self.running.is_none() && !self.overlay_over_notice()
    }

    /// A or B closes a notice that is on the screen, and nothing else happens with that press. A on a notice that
    /// leads somewhere (`Notice::go`) goes there; SELECT on one with a page of the manual (`Notice::more`) opens it,
    /// the notice waiting under it. Any other button works as usual and leaves the notice up.
    pub(crate) fn close_notice_pad(&mut self, pe: &PadEvent) -> bool {
        let PadEvent::Button { button, pressed, .. } = pe else { return false };
        // SELECT counts when it is let go with nothing else pressed meanwhile: SELECT + START held is still the way to
        // Report a problem that the card of a game that didn't start names.
        // Every press starts afresh: a SELECT armed before and let go elsewhere never stays armed (a later SELECT on the
        // first start's setup would not open its manual).
        if *pressed {
            self.notice_select = false;
        }
        // Only a SELECT that goes down alone is the notice's, and only its own release: with START held first, or START
        // pressed in between (which disarms it), both go on to the SELECT + START chord as always.
        if *button == Button::Select && self.notice_can_close() {
            if let Some(place) = self.notice.as_ref().and_then(Notice::more_at) {
                // The press goes on as always (SELECT held is also a modifier, SELECT + Vol); only its release is ours.
                if *pressed && !self.pad.is_pressed(Button::Start) {
                    self.notice_select = true;
                    return false;
                }
                if !*pressed && std::mem::take(&mut self.notice_select) {
                    self.open_notice_more(place);
                    return true;
                }
            }
        }
        // The questions about a Continue that can't be protected and about a moment that is gone have a third answer.
        let without = *button == Button::North && self.notice.as_ref().and_then(Notice::leads_to).is_some_and(|g| matches!(g, Go::Unprotected { .. } | Go::Import { missing: true, .. }));
        if !*pressed || !self.notice_can_close() || !(*button == CONFIRM || *button == CANCEL || without) {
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
        // can't see behind the card. The card names Settings › System › Updates, where the install is.
        if pocket_ui::device::android_profile() && self.notice.as_ref().is_some_and(|n| n.opens_updates() && !n.installs_from_card()) {
            let w = self.where_now();
            let on_shelf = matches!(w.place, super::app_where::Place::Shelf(_)) && w.covers.iter().all(|c| matches!(c, super::app_where::Cover::Notice));
            self.drop_notice();
            // B is "Close" on the card's own bar: it only closes (from a game list it also went back).
            return *button == CANCEL || !on_shelf;
        }
        // The "newer pocket-ui is ready" card: A goes to the Updates page, B only closes (`app_update_hint`).
        let to_updates = *button == CONFIRM && self.notice.as_ref().is_some_and(Notice::opens_updates);
        let from_card = to_updates && self.notice.as_ref().is_some_and(Notice::installs_from_card);
        let go = self.notice.as_ref().and_then(Notice::leads_to).cloned();
        // What the card said: Game check shows it for a game it finds nothing about (`game_check_page::Focus::said`).
        let said = self.notice.as_ref().map(|n| n.text().to_string()).unwrap_or_default();
        self.drop_notice();
        if from_card {
            self.install_card_update_from_notice();
        } else if to_updates {
            self.open_updates_from_notice();
        } else if let Some(go) = go {
            if *button == CONFIRM {
                self.follow_notice(go, said);
            } else if let Go::ClockFirst { system, name, path } = go {
                // B: "play anyway". The question is not asked again this session (`app_clock::clock_first`). A warning
                // that waited behind the question waits on through the game, unread (the game's end brings it up).
                if let Some(waiting) = self.notice.take() {
                    self.notice_later.insert(0, waiting.text().to_string());
                }
                self.queue_launch(system, name, path);
            } else if let Go::Unprotected { system, name, path } = go {
                if without {
                    self.launch_without_continue(system, name, path);
                }
            } else if let Go::Import { system, name, path, .. } = go {
                if without {
                    self.play_without_moment(system, name, path);
                }
            }
        }
        true
    }

    /// A on a notice that leads on: the page where it is put right.
    fn follow_notice(&mut self, go: Go, said: String) {
        println!("notice: A goes to {go:?}");
        match go {
            Go::GameCheck { rom, system, name } => self.settings_page = self.open_game_check_for(&rom, &system, &name, said),
            // From a notice on the shelf, B in Game check goes back to the shelf, not into Settings (as `b_leaves` for one
            // game's check; the unread-files notice after Look around led into Settings).
            Go::GameCheckAll if self.settings_page.is_none() => self.settings_page = self.open_game_check_from_home(),
            Go::GameCheckAll => self.settings_page = self.open_game_check(),
            Go::Time | Go::ClockFirst { .. } => self.sys.open_time(std::time::Instant::now()),
            Go::Storage => self.settings_page = self.open_storage(),
            Go::Backup => self.settings_page = self.open_backup(),
            Go::Updates => self.settings_page = Some(self.open_updates()),
            Go::Web => self.settings_page = self.open_web(),
            // The same start, asked from the beginning.
            Go::Unprotected { system, name, path } | Go::Import { system, name, path, .. } => self.queue_launch(system, name, path),
            Go::ForeignSave { system, name, path } => {
                self.foreign_save_ok.push(path.clone());
                self.queue_launch(system, name, path);
            }
        }
        self.request_redraw();
    }

    /// SELECT on a notice: its page of the manual, over the shelf; B comes back to the notice, still up.
    fn open_notice_more(&mut self, place: &str) {
        if self.manual.open_at(place) {
            println!("notice: SELECT opens the manual at {place}");
            // Not in front any more from this moment, before the next frame says so.
            self.notice_painted = false;
            self.manual_over = true;
            // B in the manual comes back to the page the notice was over (a Settings page, or the shelf: None).
            self.manual_back = self.settings_page.take();
            self.settings_page = Some(super::SettingsPage::Manual);
            self.request_redraw();
        }
    }

    /// A tap on a key of the notice's own bar is that key (`notice_tap`, pressed by the caller: A where it leads, SELECT
    /// the manual, B away); a tap anywhere else closes it, and the finger does nothing else.
    pub(crate) fn close_notice_touch(&mut self, t: &TouchEvent) -> bool {
        if t.phase != Phase::Down || !self.notice_can_close() {
            return false;
        }
        self.touch_rec.reset();
        let (w, h) = self.screen_size();
        let (x, y) = pocket_ui::touch::to_px((t.x, t.y), w, h);
        if let Some(&(_, b)) = self.notice_keys.iter().find(|(a, _)| a.contains(x, y)) {
            println!("notice: a tap on its key {b:?}");
            self.notice_tap = Some(b);
            return true;
        }
        // Android's installer at work: only its B Cancel stops it; a tap elsewhere closed the card, which came back.
        if self.notice.as_ref().is_some_and(Notice::cancels_update) {
            return true;
        }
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
