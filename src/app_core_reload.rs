//! Part of the pocket-ui binary: the App's side of `pocket_ui::core_reload`. Going back to a pocket-core game whose menu
//! left options that only a new start applies: the game saves this moment, ends, and starts again on it. The same steps
//! as for the big emulators' Options (`begin_reapply`, `emu_settings::Restart`); only the save is pocket-core's own.

use std::time::{Duration, Instant};

use pocket_ui::core_reload;
use pocket_ui::exit_receipt;
use pocket_ui::quit::{self, Escalation, How};

use super::{control, emu_settings, App, QuickMenu, Reapply, SaveAction, UserEvent};

/// How often pocket-core's receipt is looked for.
const LOOK: Duration = Duration::from_millis(20);
/// After this the wait ends without an answer: the game was long told to end (`Escalation`), and its end is an event.
const ANSWER_WITHIN: Duration = Duration::from_secs(120);

impl App {
    /// The pause menu opened: what the running core started with, before anything is changed.
    pub(crate) fn core_reload_note(&mut self) {
        let (Some(menu), Some(run)) = (self.menu.as_ref().filter(|m| m.hosted), self.running.as_mut()) else { return };
        run.started_with.note(core_reload::values(menu.settings.as_ref(), menu.emu.as_ref()));
    }

    /// Whether going back to the game can start it again on this moment: a pocket-core game with save states whose saves
    /// reach the card, not in Hardcore (RetroAchievements has no states there), not refused before in this run.
    pub(crate) fn core_reload_possible(run: &super::Running, menu: &QuickMenu) -> bool {
        cfg!(target_os = "linux")
            && menu.hosted
            && menu.saves == pocket_ui::pause_saves::Saves::Slots
            && menu.save_trouble.is_none()
            && !menu.settings.as_ref().is_some_and(|s| s.hardcore)
            && !run.started_with.refused()
    }

    /// Back to the game (`resume_game`): with changed start options by a new start, else False and the game goes on. Save's
    /// own state is written first. From the start begins the game again in the new start. Load and Earlier go to their moment
    /// in the running core; the options wait for the next time the menu closes.
    pub(crate) fn core_reload(&mut self, action: Option<SaveAction>) -> bool {
        if !matches!(action, None | Some(SaveAction::Save | SaveAction::Restart)) {
            return false;
        }
        let (Some(menu), Some(run)) = (self.menu.as_ref(), self.running.as_ref()) else { return false };
        if menu.quitting || !Self::core_reload_possible(run, menu) || !run.started_with.changed(&core_reload::values(menu.settings.as_ref(), menu.emu.as_ref())) {
            return false;
        }
        let Some(pgid) = run.pgid else { return false };
        let game = (run.system.clone(), run.name.clone(), run.path.clone());
        if matches!(action, Some(SaveAction::Save)) {
            control::pocket_core(&format!("save {}", menu.slot + 1));
        }
        let receipt = exit_receipt::file();
        // This request's receipt only: one a refused power off left can't stand for it.
        exit_receipt::clear(&receipt);
        if !self.quit_to_relaunch() {
            return false;
        }
        println!("options: a new start applies them, saving {}", game.2.display());
        if let Some(menu) = self.menu.as_mut() {
            menu.page = super::Page::Main;
            menu.quitting = true;
            menu.applying = true;
        }
        self.quit = Some(Escalation::new(Instant::now(), quit::grace(How::Window)));
        let (restart, _) = emu_settings::Restart::start();
        self.reapply = Some(Reapply { restart, game, from_start: matches!(action, Some(SaveAction::Restart)) });
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let asked = Instant::now();
            while asked.elapsed() < ANSWER_WITHIN {
                if let Some(r) = exit_receipt::read_for(&receipt, pgid) {
                    // A game that ended without its save is `game_exited`'s to tell: there is none to go back to.
                    if r.saved() || r.alive {
                        let _ = proxy.send_event(UserEvent::OptionsSaved(r.saved()));
                    }
                    return;
                }
                std::thread::sleep(LOOK);
            }
        });
        self.request_redraw();
        true
    }

    /// The game ended (`game_exited`): the new start that was asked for, when its moment is on the card. The end can be here
    /// before the receipt's own event. Not while the Pocket switches off: its next start goes on from the same moment.
    pub(crate) fn reapply_after_exit(&mut self) -> Option<Reapply> {
        let mut r = self.reapply.take()?;
        let run = self.running.as_ref()?;
        if run.hosted() {
            let saved = run.pgid.and_then(|g| exit_receipt::read_for(&exit_receipt::file(), g)).is_some_and(|r| r.saved());
            if !saved || self.sleep.overlay().is_some() {
                return None;
            }
            let _ = r.restart.on(emu_settings::Event::Saved(true));
        }
        (r.restart.on(emu_settings::Event::Exited) == Some(emu_settings::Cmd::Relaunch)).then_some(r)
    }
}
