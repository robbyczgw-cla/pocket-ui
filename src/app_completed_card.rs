//! The keepsake card over a game's card (`completed_card`): opened when the player sets the game to Completed, or by
//! X in the status picker of a completed game; A or B puts it away. Its facts come from what is in memory: the card's
//! data, `library.json`'s time, the play log's status changes and the kept RetroAchievements tally.

use std::path::Path;

use pocket_ui::completed_card::{self, Keepsake};
use pocket_ui::gfx::Canvas;
use pocket_ui::library_meta::Status;
use pocket_ui::pad::Button;

use crate::App;

/// The newest day `path` was set to Completed in `log`, as unix seconds and the UTC offset it was set in.
fn completed_at(log: &pocket_ui::play_log::Log, path: &Path) -> Option<(u64, i32)> {
    let game = log.find(&path.to_string_lossy())?;
    log.statuses.iter().filter(|s| s.game == game && s.status == Status::Completed).map(|s| (s.at, s.tz)).max_by_key(|(at, _)| *at)
}

fn day(unix: u64, tz: i32) -> (i32, u32, u32) {
    pocket_ui::civil_date::civil(pocket_ui::civil_date::local_day(unix, tz))
}

impl App {
    /// The keepsake of the open card's game. `fresh`: it was set to Completed just now (the day is today); else the
    /// play log says when, or the day is left out.
    pub(crate) fn open_keepsake(&mut self, fresh: bool) {
        let Some((item, path)) = self.card.as_ref().map(|o| (o.item, o.path.clone())) else { return };
        let now = pocket_ui::recents::now_secs();
        let tz = pocket_ui::timezone::utc_offset_now(now as i64);
        let finished = if fresh {
            Some((now, tz))
        } else {
            pocket_ui::play_log::view().and_then(|log| completed_at(&log, &path))
        };
        let badge = self.achievements_badge(item);
        let counted = self.library.get(&path).secs;
        let Some(open) = self.card.as_mut() else { return };
        let d = &open.card.data;
        let played = d.played.map(|(_, secs)| secs).unwrap_or(0).max(counted);
        open.keepsake = Some(Keepsake {
            finished: finished.map(|(at, tz)| day(at, tz)),
            today: day(now, tz),
            played: (played > 0).then_some(played),
            rating: d.rating,
            badge,
            fresh,
        });
    }

    /// A button while the keepsake is up: true when it took the press (it is up, every button is its).
    pub(crate) fn keepsake_input(&mut self, b: Button) -> bool {
        let Some(open) = self.card.as_mut() else { return false };
        let Some(k) = open.keepsake.as_mut() else { return false };
        if k.press(b) {
            open.keepsake = None;
        }
        true
    }

    /// Paints the keepsake over the card already painted, when it is up; its hint bar and the card are the touch targets.
    pub(crate) fn paint_keepsake(&mut self, c: &mut Canvas) {
        let Some((item, keepsake)) = self.card.as_ref().and_then(|o| o.keepsake.clone().map(|k| (o.item, k))) else { return };
        let (cw, ch) = completed_card::cover_room(c.w, c.h);
        let cover = self.cover(item, cw, ch);
        let console = self.item_rom(item).and_then(|(system, _)| pocket_ui::system_art::get(&system));
        let Some(open) = self.card.as_ref() else { return };
        completed_card::paint(c, &mut self.text, &keepsake, &open.card.data, cover.as_deref(), console, &mut self.hits);
        if let Some(open) = self.card.as_ref().filter(|_| std::env::var_os("POCKETUI_SNAPSHOT_KEEPSAKE").is_some()) {
            // For the snapshot tests: what the keepsake shows, one line.
            let facts: Vec<String> = keepsake.facts().iter().map(|f| format!("{f:?}")).collect();
            println!("keepsake title={:?} system={:?} fresh={} facts=[{}]", open.card.data.title, open.card.data.system, keepsake.fresh, facts.join(", "));
        }
    }

    /// Whether the keepsake is up over the open card.
    pub(crate) fn keepsake_open(&self) -> bool {
        self.card.as_ref().is_some_and(|o| o.keepsake.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pocket_ui::play_log::{build, Game, StatusChange};

    #[test]
    fn the_day_shown_is_the_newest_change_to_completed_of_that_game() {
        let games = vec![
            Game { path: "/roms/gba/a.gba".into(), name: "A".into(), system: "gba".into() },
            Game { path: "/roms/gba/b.gba".into(), name: "B".into(), system: "gba".into() },
        ];
        let at = |d: u64| 1_780_000_000 + d * 86_400;
        let statuses = vec![
            StatusChange { game: 0, at: at(1), tz: 3600, status: Status::Completed },
            StatusChange { game: 0, at: at(3), tz: 3600, status: Status::Playing },
            StatusChange { game: 0, at: at(5), tz: 3600, status: Status::Completed },
            StatusChange { game: 1, at: at(9), tz: 3600, status: Status::Completed },
        ];
        let log = build(games, Vec::new(), statuses, Vec::new());
        assert_eq!(completed_at(&log, Path::new("/roms/gba/a.gba")), Some((at(5), 3600)));
        assert_eq!(completed_at(&log, Path::new("/roms/gba/c.gba")), None, "a game the log doesn't know");
    }
}
