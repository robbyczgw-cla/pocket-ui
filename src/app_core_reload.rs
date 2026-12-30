//! Part of the pocket-ui binary: the App's side of `pocket_ui::core_reload`. Going back to a pocket-core game whose menu
//! left options that only a new start applies: the game saves this moment, ends, and starts again on it. The same steps
//! as for the big emulators' Options (`begin_reapply`, `emu_settings::Restart`); only the save is pocket-core's own.

use pocket_ui::core_reload;
use pocket_ui::exit_receipt::Again;

use std::sync::atomic::{AtomicI32, Ordering};

use super::{control, emu_settings, App, QuickMenu, Reapply, SaveAction};

/// The running game that said its core keeps cheats that were switched off (`App::cheats_stay`), by its process group; 0: none.
/// Its file (`cheats::unclear_in`) says the same, unless there was no room to write it.
static KEEPS_CHEATS: AtomicI32 = AtomicI32::new(0);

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
        // Cheats switched off that the core can't let go of (`cheats::STILL_ON`): the same way, on the moment of now. If that
        // can't be saved, the game stays as it is.
        let cheats_stay = || menu.cheats.as_ref().is_none_or(|c| c.enabled() == 0) && run.pgid.is_some_and(|g| KEEPS_CHEATS.load(Ordering::Relaxed) == g || pocket_ui::cheats::unclear_in(g));
        if menu.quitting || !Self::core_reload_possible(run, menu) || !(run.started_with.changed(&core_reload::values(menu.settings.as_ref(), menu.emu.as_ref())) || cheats_stay()) {
            return false;
        }
        let game = (run.system.clone(), run.name.clone(), run.path.clone());
        if matches!(action, Some(SaveAction::Save)) {
            control::pocket_core(&format!("save {}", menu.slot + 1));
        }
        if !self.quit_to_relaunch() {
            return false;
        }
        println!("options: a new start applies them, saving {}", game.2.display());
        let (restart, _) = emu_settings::Restart::start();
        let from_start = matches!(action, Some(SaveAction::Restart)).then_some(Again::Over);
        self.reapply = Some(Reapply { restart, game, from_start });
        self.request_redraw();
        true
    }

    /// Game `pgid` says that its core keeps cheats that were switched off. It may learn so only after the menu was closed: then
    /// this moment is where the game starts again. With the menu open, going back to the game does it (`core_reload`).
    pub(crate) fn cheats_stay(&mut self, pgid: i32) {
        if self.running.as_ref().is_none_or(|r| r.pgid != Some(pgid)) {
            return;
        }
        KEEPS_CHEATS.store(pgid, Ordering::Relaxed);
        let playing = self.menu.is_none() && self.quit.is_none() && self.sleep.overlay().is_none();
        println!("cheats: game {pgid} keeps cheats that are off{}", if playing { ", it starts again" } else { "" });
        if playing {
            self.open_menu();
            if self.menu.is_some() {
                self.resume_game(None);
            }
        }
    }

    /// The game ended (`game_exited`): the new start that was asked for, when its moment is proven to be on the card, or the
    /// one pocket-core asked for because its core goes on only in a new process (`exit_receipt::Again`). One at most, and not
    /// while the Pocket switches off: its next start goes on from the same moment.
    pub(crate) fn reapply_after_exit(&mut self) -> Option<Reapply> {
        KEEPS_CHEATS.store(0, Ordering::Relaxed);
        let (saved, again) = self.core_game_ended();
        let asked = self.reapply.take();
        let run = self.running.as_ref()?;
        let mut r = match again {
            Some(how) => {
                println!("game exit: {} asks for a new start ({how:?})", run.path.display());
                Reapply { restart: emu_settings::Restart::start().0, game: (run.system.clone(), run.name.clone(), run.path.clone()), from_start: Some(how) }
            }
            None => asked?,
        };
        if run.hosted() {
            if !(saved || again.is_some()) || self.sleep.overlay().is_some() {
                return None;
            }
            let _ = r.restart.on(emu_settings::Event::Saved(true));
        }
        (r.restart.on(emu_settings::Event::Exited) == Some(emu_settings::Cmd::Relaunch)).then_some(r)
    }
}
