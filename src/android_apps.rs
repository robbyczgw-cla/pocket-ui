//! All apps: the handheld view's drawer of every Android app with a start icon (0.9.1: the Mobile view, whose drawer it
//! was, is gone; pocket-ui as Android's Home app needs a way to every app with the pad alone). Opened from Quick settings
//! (HOME on the shelf) and from Settings › Games › Ports & apps. A opens the app, Y puts it on the Ports & apps shelf or
//! takes it off (`android_games::Picks`), X types a filter, L1/R1 jump by letter, B goes back (a filter first).
//!
//! The list is Android's (`AppDrawer.list`, the same as Ports & apps reads), by name; the apps opened from here last stand
//! first as Recent (`RECENT`, at most [`RECENT_MAX`]), so the few a player uses every day are one press away.
//! Plain data and the pad's rules, so every rule has a test on Linux; the App paints it (`app_android_apps.rs`).
use std::path::Path;

use crate::android_games::{App, Picks};
use crate::pad::Button;

/// The apps opened from the drawer last, newest first, in the view's data folder.
pub const RECENT: &str = "apps-recent.json";
/// How many stand as Recent.
pub const RECENT_MAX: usize = 5;

/// What a press on the drawer asks of the App.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Nothing,
    Close,
    /// Open this app (its package).
    Open(String),
    /// The app at this row went onto the Ports & apps shelf (true) or off it; the App saves the choices.
    Shelf(String, bool),
    /// The filter's keyboard opens.
    Type,
}

/// One row of the drawer: an app of the list (its index), under Recent or under All apps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub app: usize,
    pub recent: bool,
}

/// The drawer's state.
#[derive(Debug, Default)]
pub struct Drawer {
    /// Android's list, by name (`android_games::parse`); None until Android answered.
    pub apps: Option<Vec<App>>,
    /// Packages opened from here, newest first.
    pub recent: Vec<String>,
    /// What the player typed (empty: no filter).
    pub filter: String,
    pub sel: usize,
}

impl Drawer {
    pub fn new(apps: Option<Vec<App>>, recent: Vec<String>) -> Drawer {
        Drawer { apps, recent, filter: String::new(), sel: 0 }
    }

    /// The rows in order: Recent (the opened apps Android still lists, at most `RECENT_MAX`) then every app by name; with a
    /// filter, only the apps whose name (or package) holds it, by name, no Recent.
    pub fn rows(&self) -> Vec<Row> {
        let Some(apps) = &self.apps else { return Vec::new() };
        let filter = crate::search::fold(&self.filter);
        if !filter.is_empty() {
            return apps
                .iter()
                .enumerate()
                .filter(|(_, a)| crate::search::fold(&a.label).contains(&filter) || a.package.to_lowercase().contains(&filter))
                .map(|(i, _)| Row { app: i, recent: false })
                .collect();
        }
        let mut rows: Vec<Row> = self.recent.iter().filter_map(|p| apps.iter().position(|a| &a.package == p)).take(RECENT_MAX).map(|i| Row { app: i, recent: true }).collect();
        rows.extend((0..apps.len()).map(|i| Row { app: i, recent: false }));
        rows
    }

    /// The selected row's app and whether it stands under Recent.
    pub fn selected_row(&self) -> Option<(String, bool)> {
        let row = *self.rows().get(self.sel)?;
        Some((self.apps.as_ref()?.get(row.app)?.package.clone(), row.recent))
    }

    /// Selects `package` in the same section as before (Recent or All apps), else in the other, else keeps the place within
    /// the list: after Recent changed order or Android's list changed.
    pub fn select(&mut self, package: &str, recent: bool) {
        let rows = self.rows();
        let Some(apps) = &self.apps else { return };
        let at = |want: bool| rows.iter().position(|r| apps[r.app].package == package && r.recent == want);
        self.sel = at(recent).or_else(|| at(!recent)).unwrap_or(self.sel).min(rows.len().saturating_sub(1));
    }

    pub fn selected(&self) -> Option<&App> {
        let row = *self.rows().get(self.sel)?;
        self.apps.as_ref()?.get(row.app)
    }

    /// The pad: Up/Down move (round the ends), L1/R1 to the next or previous first letter of All apps, A opens (`confirm`),
    /// Y puts on the shelf or takes off, X types, B (`cancel`) clears a filter first, then closes.
    pub fn press(&mut self, b: Button, confirm: Button, cancel: Button, picks: &mut Picks) -> Action {
        let rows = self.rows();
        let n = rows.len();
        match b {
            b if b == cancel && !self.filter.is_empty() => {
                self.filter.clear();
                self.sel = 0;
                Action::Nothing
            }
            b if b == cancel => Action::Close,
            Button::Up if n > 0 => {
                self.sel = (self.sel + n - 1) % n;
                Action::Nothing
            }
            Button::Down if n > 0 => {
                self.sel = (self.sel + 1) % n;
                Action::Nothing
            }
            Button::R1 | Button::L1 if n > 0 => {
                self.sel = self.letter_jump(&rows, b == Button::R1);
                Action::Nothing
            }
            Button::North | Button::Start => Action::Type,
            b if b == confirm => self.selected().map_or(Action::Nothing, |a| Action::Open(a.package.clone())),
            Button::West => {
                let Some(app) = self.selected().cloned() else { return Action::Nothing };
                let on = picks.toggle(&app);
                Action::Shelf(app.package, on)
            }
            _ => Action::Nothing,
        }
    }

    /// The row of the next (`forward`) or previous first letter among All apps (Recent rows are left out), round the ends.
    fn letter_jump(&self, rows: &[Row], forward: bool) -> usize {
        let Some(apps) = &self.apps else { return self.sel };
        let letter = |r: &Row| crate::search::fold(&apps[r.app].label).chars().next().unwrap_or(' ');
        let all: Vec<usize> = (0..rows.len()).filter(|&i| !rows[i].recent).collect();
        if all.is_empty() {
            return self.sel;
        }
        let here = rows.get(self.sel).filter(|r| !r.recent).map(letter);
        let order: Vec<usize> = if forward {
            all.iter().copied().filter(|&i| i > self.sel).chain(all.iter().copied().filter(|&i| i <= self.sel)).collect()
        } else {
            all.iter().rev().copied().filter(|&i| i < self.sel).chain(all.iter().rev().copied().filter(|&i| i >= self.sel)).collect()
        };
        let next = order.iter().copied().find(|&i| Some(letter(&rows[i])) != here).unwrap_or(self.sel);
        if forward {
            return next;
        }
        // Back: to the first app of that letter.
        let l = letter(&rows[next]);
        all.iter().copied().find(|&i| letter(&rows[i]) == l).unwrap_or(next)
    }

    /// The line over the list: while Android answers, an empty list, or no app for the filter. None: the list says it all.
    pub fn line(&self) -> Option<&'static str> {
        match &self.apps {
            None => Some("Reading your apps…"),
            Some(a) if a.is_empty() => Some("No other apps found on this device."),
            Some(_) if !self.filter.is_empty() && self.rows().is_empty() => Some("No app has that name. B clears what you typed."),
            Some(_) => None,
        }
    }

    /// The filter typed: the selection goes to the first row.
    pub fn set_filter(&mut self, filter: &str) {
        self.filter = filter.trim().to_string();
        self.sel = 0;
    }
}

/// The apps opened from the drawer, newest first; a missing or broken file is none.
pub fn load_recent(data: &Path) -> Vec<String> {
    crate::fsutil::read_json_or_backup::<Vec<String>>(&data.join(RECENT)).unwrap_or_default()
}

/// `package` was opened: first in the list, once, at most `RECENT_MAX` kept. Returns the list as it is now.
pub fn opened(recent: &[String], package: &str) -> Vec<String> {
    let mut next = vec![package.to_string()];
    next.extend(recent.iter().filter(|p| *p != package).cloned());
    next.truncate(RECENT_MAX);
    next
}

/// The fixed words the App paints with the drawer: one list, so the translation test covers them all.
pub const WORDS: &[&str] = &[
    "All apps",
    "Recent",
    "Open",
    "Search",
    "On the shelf",
    "Put on shelf",
    "Take off shelf",
    "Reading your apps…",
    "No other apps found on this device.",
    "Clear search",
    "No app has that name. B clears what you typed.",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn app(package: &str, label: &str) -> App {
        App { package: package.into(), label: label.into(), game: false, icon: String::new() }
    }

    fn drawer() -> Drawer {
        let apps = vec![app("com.android.chrome", "Chrome"), app("com.example.files", "Files"), app("com.android.settings", "Settings"), app("app.syncthing", "Syncthing"), app("com.android.vending", "Play Store")];
        let mut apps = apps;
        apps.sort_by_key(|a| a.label.to_lowercase());
        Drawer::new(Some(apps), vec!["com.android.settings".into(), "gone.app".into()])
    }

    /// The apps opened last stand first as Recent (an app Android no longer lists isn't there), then every app by name.
    #[test]
    fn recent_apps_stand_first_then_every_app_by_name() {
        let d = drawer();
        let names: Vec<(&str, bool)> = d.rows().iter().map(|r| (d.apps.as_ref().unwrap()[r.app].label.as_str(), r.recent)).collect();
        assert_eq!(names, [("Settings", true), ("Chrome", false), ("Files", false), ("Play Store", false), ("Settings", false), ("Syncthing", false)]);
    }

    /// A opens the selected app; Y puts it on the Ports & apps shelf and takes it off again; X and START type; B clears a
    /// filter before it closes.
    #[test]
    fn the_pad_opens_shelves_types_and_goes_back() {
        let mut d = drawer();
        let mut picks = Picks::default();
        assert_eq!(d.press(Button::South, Button::South, Button::East, &mut picks), Action::Open("com.android.settings".into()));
        d.press(Button::Down, Button::South, Button::East, &mut picks);
        assert_eq!(d.press(Button::West, Button::South, Button::East, &mut picks), Action::Shelf("com.android.chrome".into(), true));
        assert!(picks.marked.contains_key("com.android.chrome"));
        assert_eq!(d.press(Button::West, Button::South, Button::East, &mut picks), Action::Shelf("com.android.chrome".into(), false));
        assert_eq!(d.press(Button::North, Button::South, Button::East, &mut picks), Action::Type);
        assert_eq!(d.press(Button::Start, Button::South, Button::East, &mut picks), Action::Type);
        d.set_filter("sync");
        assert_eq!(d.press(Button::East, Button::South, Button::East, &mut picks), Action::Nothing, "B clears the filter first");
        assert!(d.filter.is_empty());
        assert_eq!(d.press(Button::East, Button::South, Button::East, &mut picks), Action::Close);
        d.sel = 0;
        assert_eq!(d.press(Button::Up, Button::South, Button::East, &mut picks), Action::Nothing);
        assert_eq!(d.sel, d.rows().len() - 1, "round the ends");
    }

    /// The filter finds apps by name whatever the case and accents (or by package), without Recent; none says how to clear it.
    #[test]
    fn the_filter_finds_by_name_and_says_when_nothing_has_it() {
        let mut d = drawer();
        d.apps.as_mut().unwrap().push(app("com.example.cafe", "Café Racer"));
        d.set_filter("CAFE");
        let rows = d.rows();
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].recent);
        assert_eq!(d.selected().map(|a| a.package.as_str()), Some("com.example.cafe"));
        d.set_filter("vending");
        assert_eq!(d.selected().map(|a| a.label.as_str()), Some("Play Store"), "by package too");
        d.set_filter("zzz");
        assert!(d.rows().is_empty() && d.line().is_some());
        assert_eq!(Drawer::new(None, Vec::new()).line(), Some("Reading your apps…"));
        assert_eq!(Drawer::new(Some(Vec::new()), Vec::new()).line(), Some("No other apps found on this device."), "never an empty page");
    }

    /// R1 goes to the next first letter among All apps, L1 back to the first app of the letter before.
    #[test]
    fn l1_and_r1_jump_by_letter() {
        let mut d = drawer();
        let mut picks = Picks::default();
        let label = |d: &Drawer| d.selected().unwrap().label.clone();
        d.press(Button::R1, Button::South, Button::East, &mut picks);
        assert_eq!(label(&d), "Chrome", "from Recent to the first letter");
        d.press(Button::R1, Button::South, Button::East, &mut picks);
        assert_eq!(label(&d), "Files");
        d.press(Button::R1, Button::South, Button::East, &mut picks);
        assert_eq!(label(&d), "Play Store");
        d.press(Button::R1, Button::South, Button::East, &mut picks);
        assert_eq!(label(&d), "Settings");
        d.press(Button::L1, Button::South, Button::East, &mut picks);
        assert_eq!(label(&d), "Play Store");
    }

    /// Opening the second Recent app moved it first, and the selection stayed on the second row (another app);
    /// the selection follows its app in its section.
    #[test]
    fn the_selection_follows_its_app_when_recent_changes_order() {
        let mut d = drawer();
        d.recent = vec!["com.android.settings".into(), "com.android.chrome".into()];
        d.sel = 1;
        let (package, recent) = d.selected_row().unwrap();
        assert_eq!((package.as_str(), recent), ("com.android.chrome", true));
        d.recent = opened(&d.recent, &package);
        d.select(&package, recent);
        assert_eq!(d.selected_row(), Some(("com.android.chrome".to_string(), true)));
        assert_eq!(d.sel, 0);
    }

    /// Recent keeps the newest first, each app once, at most five; it survives a restart.
    #[test]
    fn recent_keeps_five_newest_first_and_survives_a_restart() {
        let mut recent = Vec::new();
        for p in ["a", "b", "c", "d", "e", "f", "c"] {
            recent = opened(&recent, p);
        }
        assert_eq!(recent, ["c", "f", "e", "d", "b"]);
        let data = crate::testutil::TestDir::new("apps-recent");
        crate::fsutil::write_json(&data.join(RECENT), &recent).unwrap();
        assert_eq!(load_recent(&data), recent);
        std::fs::write(data.join(RECENT), "{broken").unwrap();
        assert!(load_recent(&data).is_empty() || load_recent(&data) == recent, "a broken file is none (or its last good copy)");
    }
}
