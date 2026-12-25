//! Part of the pocket-ui binary: the pause menu's Disc row for multi-disc games on pocket-ui's own host
//! (`pocket_ui::disc`).
//!
//! When the menu opens, the row is built from what pocket-core wrote about the game's discs (`disc::FILE`, one small
//! read on tmpfs); a game with one disc, a core without disc control or no file at all leave the menu as it was.
//! Left/Right choose a disc, A sends `disc <n>` on pocket-core's FIFO and waits for its answer: a disc the core read
//! back goes back to the game, which saw the tray open and close, and pocket-core shows "Disc 2 of 3" over it. A
//! refusal keeps the menu open and A tries again (`disc::Answer`).

use pocket_ui::control;
use pocket_ui::disc::{DiscRow, Discs};

use super::{App, MainItem, Running};

impl App {
    /// The Disc row for the game the menu opens over: pocket-core games with two discs or more.
    pub(crate) fn disc_row_at_open(run: &Running) -> Option<DiscRow> {
        if !run.hosted() {
            return None;
        }
        Discs::read(&run.path).and_then(DiscRow::new)
    }

    /// A on the Disc row: pocket-core puts the disc in and answers with the disc it read back (`disc::Answer`); only
    /// then does the game go on. A refusal, no answer in time, or a pocket-core that can't be told keep the menu open on
    /// the disc really in the drive, the row on the disc asked for, and A tries again.
    pub(crate) fn put_in_disc(&mut self) {
        let Some(row) = self.menu.as_ref().and_then(|m| m.disc) else { return };
        let Some(rom) = self.running.as_ref().map(|r| r.path.clone()) else { return };
        let target = row.target();
        pocket_ui::disc::Answer::clear();
        let answer = control::pocket_core(&row.command()).then(|| pocket_ui::disc::Answer::wait(&rom, pocket_ui::disc::ANSWER_WAIT)).flatten();
        if answer == Some(pocket_ui::disc::Answer::Changed(target)) {
            // In the running core, whatever other options wait for a new start: the disc is in its drive.
            self.back_to_game(None);
            return;
        }
        println!("disc {}: {answer:?}, the menu stays", target + 1);
        let now = Discs::read(&rom).unwrap_or(row.discs);
        if let Some(menu) = self.menu.as_mut() {
            menu.disc = DiscRow::after_refusal(now, target);
        }
        pocket_ui::ui_sound::refuse();
        self.request_redraw();
    }

    /// Snapshots: "…:disc=<in>/<count>" gives the menu a Disc row (`?` for the disc in the drive: the core named none)
    /// over a PlayStation game, selected.
    pub(crate) fn disc_snapshot(&mut self, state: &str) {
        let Some(spec) = state.split(':').find_map(|p| p.strip_prefix("disc=")) else { return };
        let (at, count) = spec.split_once('/').unwrap_or((spec, "3"));
        let count: u32 = count.parse().unwrap_or(3);
        let discs = Discs { current: at.parse::<u32>().ok().filter(|n| (1..=count).contains(n)).map(|n| n - 1), count };
        if let Some(run) = self.running.as_mut() {
            run.system = "psx".into();
            run.name = "Final Fantasy VII".into();
            run.path = "/storage/roms/psx/Final Fantasy VII/Final Fantasy VII.m3u".into();
        }
        let Some(menu) = self.menu.as_mut() else { return };
        menu.disc = DiscRow::new(discs);
        menu.sel = menu.items().iter().position(|i| *i == MainItem::Disc).unwrap_or(menu.sel);
    }
}
