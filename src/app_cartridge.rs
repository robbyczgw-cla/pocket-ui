//! Settings → System → Cartridge mode in the app (`pocket_ui::cartridge` has the rules): the games card's one game
//! starts at power on, and when it ends well the Pocket powers off, as a cartridge console does. The pause menu's
//! Shelf row ends the game and keeps the Pocket on.

use std::path::{Path, PathBuf};

use super::App;

/// How the cartridge's game ended (`game_exited`).
pub(crate) struct Ended {
    /// Without an error, or asked to quit and ended cleanly.
    pub well: bool,
    pub never_started: bool,
    /// The same game starts again (a retry, options applied): nothing ends.
    pub again: bool,
    /// The pause menu's Shelf.
    pub to_shelf: bool,
    /// A message about the game waits on the shelf.
    pub to_read: bool,
}

/// What cartridge mode made of the start.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum AtStart {
    /// Its game is starting.
    Started,
    /// A button was held: the shelf, and no other game either (not the resume note's, not On start's).
    Shelf,
    /// Off, no cartridge, or a reason against it: the start goes on as without it.
    NotMine,
}

impl App {
    /// The games card's one game, with cartridge mode on: its system, name and file.
    pub(crate) fn cartridge_game(&self) -> Option<(String, String, PathBuf)> {
        if !self.cartridge {
            return None;
        }
        let hidden = pocket_ui::library_meta::hidden_paths(&self.data_dir);
        pocket_ui::cartridge::lone_game_besides(&self.systems, &pocket_ui::cartridge::card_roots_now(), &hidden)
    }

    /// At start, before the resume note and Settings > On start (`pocket_ui::cartridge::decide`). `first`: pocket-ui's
    /// first start in this boot; `note`: a resume note is there (its game starts after this, `cartridge_resumed`).
    pub(crate) fn cartridge_at_start(&mut self, first: bool, note: bool) -> AtStart {
        use pocket_ui::cartridge::{self, Facts};
        if !self.cartridge || self.kids_live() {
            return AtStart::NotMine;
        }
        let Some((system, name, path)) = self.cartridge_game() else {
            println!("cartridge mode: no games card with exactly one game");
            return AtStart::NotMine;
        };
        // A button held asks for the shelf, over the resume note and On start too (Sol review P2). The buttons are read only
        // here, with a cartridge in: a look at every input device, once.
        if cartridge::button_held() {
            println!("cartridge mode: the shelf, a button was held at the start");
            return AtStart::Shelf;
        }
        if note {
            return AtStart::NotMine;
        }
        let last = pocket_ui::on_start::last_game(&self.data_dir);
        let facts = Facts {
            setting: self.cartridge,
            onboarded: self.onboarded,
            first_start_this_boot: first,
            crash_notice: self.notice.is_some(),
            held: false,
            game: Some(&path),
            last_game: last.as_ref(),
        };
        let decision = cartridge::decide(&facts);
        println!("{}", cartridge::log_line(decision, Some(&path)));
        if decision.is_err() {
            return AtStart::NotMine;
        }
        self.cartridge_run = Some(path.clone());
        // The normal start: from the game's moment when it has one, else from the beginning (`frozen::at_launch`); its
        // start picture is the game's box art (`warm_launch_cover`).
        self.launch(system, name, path);
        AtStart::Started
    }

    /// The game of a resume note (a power off in the game) is the cartridge's: its Quit powers off again.
    pub(crate) fn cartridge_resumed(&mut self, path: &Path) {
        if self.cartridge_game().is_some_and(|g| g.2 == path) {
            self.cartridge_run = Some(path.to_path_buf());
        }
    }

    /// The game at `path` ended (`game_exited`). The cartridge's game that ended well powers the Pocket off. Its Shelf,
    /// a failed start or end, a message about it to read (a save that failed), or the player going on to another game
    /// (the switcher) leave the Pocket on the shelf, and cartridge mode is over until the next power on.
    pub(crate) fn cartridge_game_ended(&mut self, path: &Path, e: Ended) {
        if e.again || self.cartridge_run.as_deref() != Some(path) {
            return;
        }
        self.cartridge_run = None;
        if e.to_shelf {
            println!("cartridge mode: Shelf, the Pocket stays on");
            return;
        }
        if !e.well || e.never_started {
            println!("cartridge mode: {} ended with an error, the shelf", path.display());
            return;
        }
        if e.to_read {
            println!("cartridge mode: a message to read, the shelf");
            return;
        }
        if self.switch_to.is_some() || self.pending_launch.is_some() {
            println!("cartridge mode: another game was chosen, the shelf");
            return;
        }
        // The older saves the game's last saves replaced wait in tmpfs until the drain puts them on the card: a power off
        // before that would lose them (Sol review 30.11.). Bounded, a hung card doesn't keep the Pocket on for ever.
        if let Some(d) = self.spool_drain.take() {
            let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while !d.is_finished() && std::time::Instant::now() < end {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            println!("cartridge mode: older saves on the card ({})", if d.is_finished() { "done" } else { "still going after 20 s" });
        }
        println!("cartridge mode: the game ended, powering off");
        self.sleep.power_off();
    }

    /// The pause menu shows Shelf and says Quit powers off: the running game is the cartridge's.
    pub(crate) fn cartridge_in_play(&self) -> bool {
        self.cartridge_run.as_deref().is_some_and(|p| self.running.as_ref().is_some_and(|r| r.path == p))
    }
}
