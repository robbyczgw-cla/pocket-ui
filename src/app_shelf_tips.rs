//! First game help uses the live hint bar. Only the next action survives a restart.
use std::path::Path;

use pocket_ui::game_card::Mode;
use pocket_ui::gfx::Canvas;
use pocket_ui::library_meta::LibraryMeta;
use pocket_ui::recents::Recents;
use pocket_ui::cabinet::ShelfKey;
use pocket_ui::settings::{self, Settings, Theme};
use pocket_ui::shelf::{FirstGameTip, Item};

use super::{App, Screen};

pub(crate) fn initial(settings: &Settings, data: &Path, library: &LibraryMeta, recents: &Recents, saves: bool) -> Option<FirstGameTip> {
    // Arm before setup can save preferences. A missing field in an existing file means finished.
    let next = settings.first_game_tip.or_else(|| {
        (!settings.onboarded && !data.join(settings::FILE).exists()).then_some(FirstGameTip::Details)
    })?;
    (!saves && recents.list.is_empty() && library.played().is_empty()).then_some(next)
}

fn eligible(tip: Option<FirstGameTip>, onboarded: bool, kids: bool, system: &str) -> Option<FirstGameTip> {
    tip.filter(|_| onboarded && !kids && system != pocket_ui::android_games::SYSTEM_ID && system != pocket_ui::port_perf::SYSTEM)
}

impl App {
    pub(crate) fn set_game_tip(&mut self, next: Option<FirstGameTip>) {
        if self.first_game_tip != next {
            self.first_game_tip = next;
            self.save_settings();
        }
    }

    pub(crate) fn skip_tips(&mut self) {
        self.set_game_tip(None);
        // Keep Back's normal navigation without playing a sound for skipping.
        pocket_ui::ui_sound::played();
    }

    pub(crate) fn shelf_tip(&self) -> Option<FirstGameTip> {
        if self.first_game_tip != Some(FirstGameTip::Details) || self.screen == Screen::Crate
            || self.big_failure_open() || self.notice.is_some() || self.setup.is_some() || self.settings_page.is_some()
            || self.launch_at.is_some() || self.toast.as_ref().is_some_and(|(m, at)| super::toast_age(*at) < super::toast_len(m)) {
            return None;
        }
        let Item::Game(s, g) = *self.items.get(self.sel)? else { return None };
        let system = self.systems.get(s)?;
        system.games.get(g)?;
        eligible(self.first_game_tip, self.onboarded, self.kids_live(), &system.name)
    }

    /// Where Up and Down lead in the Cabinet, for a new player's first bar: the other consoles' shelves (by series, the
    /// other series'). None in the looks that list the consoles, and with a single shelf of games.
    fn shelf_tip_shelves(&self) -> Option<&'static str> {
        let games = self.cabinet.cab.shelves.iter().filter(|s| matches!(s.key, ShelfKey::System(_) | ShelfKey::Series(_))).count();
        (self.theme == Theme::Cabinet && games > 1).then(|| if self.series_on() { "Shelves" } else { "Consoles" })
    }

    pub(crate) fn paint_game_hints(&mut self, c: &mut Canvas, hints: &[(&str, &'static str)]) {
        if let Some(tip) = self.shelf_tip() {
            let play = hints.iter().find(|h| h.0 == "A").map_or("Play", |h| h.1);
            let shelves = self.shelf_tip_shelves();
            for (area, button) in pocket_ui::kit::first_game_hints(c, &mut self.text, tip, false, play, shelves) {
                self.hits.button(area, button);
            }
        } else {
            self.paint_hint_row(c, hints);
        }
    }

    pub(crate) fn card_tip(&self) -> Option<FirstGameTip> {
        let open = self.card.as_ref()?;
        let card = &open.card;
        if !matches!(card.mode, Mode::View) || (!card.on_grid() && card.boxed.is_none())
            || card.boxed.as_ref().is_some_and(|b| b.zoomed() || b.album.is_some()) {
            return None;
        }
        self.card_tip_for_action()
    }

    pub(crate) fn card_tip_for_action(&self) -> Option<FirstGameTip> {
        let tip = self.first_game_tip?;
        let open = self.card.as_ref()?;
        let card = &open.card;
        if tip == FirstGameTip::Details || self.notice.is_some()
            || card.data.plain || card.data.surprise.is_some() || !matches!(open.item, Item::Game(..)) {
            return None;
        }
        eligible(Some(tip), self.onboarded, self.kids_live(), &open.system)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_game_tips_respect_old_settings_play_and_kids_mode() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let mut library = LibraryMeta::load(data);
        let mut recents = Recents::load(data);
        let settings = Settings::load(data);
        let fresh = initial(&settings, data, &library, &recents, false);
        assert_eq!(fresh, Some(FirstGameTip::Details));
        assert_eq!(eligible(fresh, false, false, "gb"), None);
        assert_eq!(eligible(fresh, true, true, "gb"), None);
        assert_eq!(eligible(fresh, true, false, "gb"), fresh);
        assert_eq!(eligible(fresh, true, false, "ports"), None);
        assert_eq!(eligible(fresh, true, false, pocket_ui::android_games::SYSTEM_ID), None);
        assert_eq!(initial(&settings, data, &library, &recents, true), None);
        for json in [r#"{"onboarded":true}"#, "{}", r#"{"onboarded":true,"first_game_tip":"future"}"#] {
            std::fs::write(data.join(settings::FILE), json).unwrap();
            assert_eq!(initial(&Settings::load(data), data, &library, &recents, false), None);
        }
        let started = Settings { onboarded: true, first_game_tip: fresh, ..Default::default() };
        started.save(data);
        recents.note("gb", "Other", Path::new("other.gb"), 42);
        assert_eq!(initial(&started, data, &library, &recents, false), None);
        let recents = Recents::load(data);
        library.record_session(Path::new("other.gb"), 123);
        assert_eq!(initial(&Settings::load(data), data, &LibraryMeta::load(data), &recents, false), None);
    }
}
