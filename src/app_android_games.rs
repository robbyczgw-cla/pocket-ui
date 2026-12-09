//! Part of the pocket-ui binary: Android's handheld view's side of `pocket_ui::android_games`. The game apps Android lists
//! (ports, recompilations, store games: `Picks::on_shelf`), and the apps the player put there by hand (the Mobile view's list
//! in `launcher.json`, one list for both views), stand on the shelf "Ports & apps" as the system `android`: a folder of this
//! view's own with one small file per game and a gamelist with their names and case fronts (`android_games::write_folder`,
//! `case_front`), which the library reads as it reads any system. A on one plays the start's scene (the case into the crate
//! that stands in for a console) and then starts its app, as a home screen starts it (`spawn_game` in
//! `android/handheld/app_android.rs`); the way back is the view coming to the front again, on the same place on the shelf.
//! Settings › Games › Ports & apps lists every app Android lists: A puts one on the shelf or takes it off.
//!
//! Android's list is read on a thread (its first read draws the icons), with the case fronts of the shelf's apps, at the start
//! and whenever the view comes back. Before its first answer the folder stays as the last run left it.

use std::collections::BTreeMap;
use std::path::PathBuf;

use pocket_ui::android_games::{self as ag, Action, Page, Picks};
use pocket_ui::gfx::Canvas;
use pocket_ui::palette::*;
use pocket_ui::text::Face;
use pocket_ui::touch::Area;

use super::{App, SettingsPage, UserEvent, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD, NU_SMALL};

/// The name in the Settings list, to come back to.
pub(crate) const SETTINGS_NAME: &str = "Ports & apps";

#[derive(Default)]
pub(crate) struct AndroidGamesUi {
    /// Android's list at its last answer; None before the first.
    apps: Option<Vec<ag::App>>,
    /// The player's choices, as `launcher.json` had them at the last read or as this view wrote them.
    picks: Picks,
    /// A read of Android's list is on its way.
    reading: bool,
    /// The choices changed while it was: one more read when it ends, for the case fronts of the shelf of now.
    again: Option<&'static str>,
    page: Option<Page>,
}

/// Android's list of apps with a start icon (`AppDrawer.list`). Elsewhere (the Linux build in Android's profile, tests): what
/// `POCKETUI_ANDROID_APPS` says, else none.
fn read_apps() -> Vec<ag::App> {
    #[cfg(all(target_os = "android", feature = "handheld"))]
    return ag::parse(&super::app_android::launcher_apps());
    #[cfg(not(all(target_os = "android", feature = "handheld")))]
    return ag::parse(&std::env::var(ag::APPS_ENV).unwrap_or_default());
}

/// The case fronts of `games` (package, name): Android draws each app's banner or icon (`AppDrawer.cover`, again only after
/// the app was updated), and the front is made from it (`android_games::write_case_front`, again only after a new drawing).
/// On the reading thread: nothing of it on a frame. Elsewhere than Android: from art already in the folder (snapshots, tests).
/// The packages whose front was made anew.
fn draw_case_fronts(dir: &std::path::Path, games: &[(String, String)]) -> Vec<String> {
    let mut made = Vec::new();
    for (package, _) in games {
        let art = ag::art_path(dir, package);
        #[cfg(all(target_os = "android", feature = "handheld"))]
        super::app_android::app_cover(package, &art);
        if ag::write_case_front(&art, &ag::cover_path(dir, package)) {
            made.push(package.clone());
        }
    }
    made
}

impl App {
    fn android_games_dir(&self) -> PathBuf {
        self.data_dir.join(ag::FOLDER)
    }

    /// The choices of `launcher.json` and Android's list read again (the list and the shelf's case fronts on a thread): at the
    /// start, whenever the view comes back to the front, after a change on the page, and when it opens. Only in Android's
    /// profile.
    pub(crate) fn android_games_refresh(&mut self, why: &'static str) {
        if !pocket_ui::device::android_profile() {
            return;
        }
        self.android_games.picks = Picks::read(&std::fs::read_to_string(self.phone_prefs_path()).unwrap_or_default());
        self.android_games_write(why);
        if self.android_games.reading {
            self.android_games.again = Some(why);
            return;
        }
        self.android_games.reading = true;
        let proxy = self.proxy.clone();
        let (picks, dir) = (self.android_games.picks.clone(), self.android_games_dir());
        let spawned = std::thread::Builder::new().name("android-apps".into()).spawn(move || {
            let apps = read_apps();
            let fronts = draw_case_fronts(&dir, &ag::handheld_shelf(&picks, &apps));
            let _ = proxy.send_event(UserEvent::AndroidApps(apps, fronts, why));
        });
        if spawned.is_err() {
            self.android_games.reading = false;
        }
    }

    /// Android answered: names follow their app's, the shelf loses apps that went, the open page keeps its app selected.
    pub(crate) fn android_apps_event(&mut self, apps: Vec<ag::App>, fronts: Vec<String>, why: &'static str) {
        self.android_games.reading = false;
        // A front made anew under the same name and size (an app updated its icon): the pictures are read again, as after
        // "Choose cover…" (the caches know a picture by its file and size).
        if !fronts.is_empty() {
            let dir = self.android_games_dir();
            self.covers.clear();
            self.pictures_changed();
            for package in &fronts {
                // By the game and by its picture: the cabinet keeps colours and cuts under both.
                self.cabinet.cover_replaced(&dir.join(format!("{package}.{}", ag::EXTENSION)));
                self.cabinet.cover_replaced(&ag::cover_path(&dir, package));
            }
            self.cabinet.covers_changed();
        }
        let mut picks = Picks::read(&std::fs::read_to_string(self.phone_prefs_path()).unwrap_or_default());
        if ag::follow_names(&mut picks.marked, &apps) {
            self.android_games_save(&picks);
        }
        self.android_games.picks = picks;
        if let Some(page) = self.android_games.page.as_mut() {
            let at = page.selected().map(|a| a.package.clone());
            page.sel = at.and_then(|p| apps.iter().position(|a| a.package == p)).unwrap_or(page.sel).min(apps.len().saturating_sub(1));
            page.apps = Some(apps.clone());
        }
        // The open All apps follows the same list (`app_android_apps`).
        self.android_apps_listed(&apps);
        self.android_games.apps = Some(apps);
        self.android_games_write(why);
        if let Some(again) = self.android_games.again.take() {
            self.android_games_refresh(again);
        }
        self.request_redraw();
    }

    /// The folder after the choices or Android's list changed: its files and gamelist (the case fronts are the reading
    /// thread's, `draw_case_fronts`); the library is read again when anything in it changed. Nothing before Android's first
    /// answer: the folder of the last run stands until then (a game Android files under games would leave and come back).
    fn android_games_write(&mut self, why: &'static str) {
        let Some(apps) = self.android_games.apps.as_deref() else { return };
        let games = ag::handheld_shelf(&self.android_games.picks, apps);
        let dir = self.android_games_dir();
        match ag::write_folder(&dir, &games) {
            Ok(true) => {
                println!("android games: {} on the shelf ({why})", games.len());
                // A scan already running (the start's own, right after the first frame) may have read the folder before:
                // one more follows it (`library_apply_pending`), so the shelf of now is never left out.
                if !self.library_rescan(why) {
                    self.library_ui_rescan_after_game();
                }
            }
            Ok(false) => {}
            Err(e) => eprintln!("android games: the folder can't be written: {e}"),
        }
    }

    /// The choices into `launcher.json`, the Mobile view's file: everything else in it stays.
    fn android_games_save(&self, picks: &Picks) -> bool {
        let path = self.phone_prefs_path();
        // A file that is there but can't be read now is left as it is: writing the choices over it would lose the rest of it
        // (Emulators' choices, the Game Boy core). Missing: a new file.
        let old = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => {
                eprintln!("android games: launcher.json not read, choices not saved: {e}");
                return false;
            }
        };
        if let Err(e) = pocket_ui::fsutil::write_atomic(&path, picks.json_with(&old).as_bytes()) {
            eprintln!("android games: launcher.json not written: {e}");
            return false;
        }
        true
    }

    /// The Settings row's value: how many games stand on the shelf.
    pub(crate) fn android_games_list_value(&self) -> String {
        let n = match self.android_games.apps.as_deref() {
            Some(apps) => ag::handheld_shelf(&self.android_games.picks, apps).len(),
            None => self.android_games.picks.marked.keys().filter(|p| !self.android_games.picks.off.contains(*p)).count(),
        };
        pocket_ui::settings_values::page(&ag::count(n))
    }

    pub(crate) fn open_android_games(&mut self) -> Option<SettingsPage> {
        self.android_games.page = Some(Page::new(self.android_games.apps.clone()));
        self.android_games_refresh("page opened");
        Some(SettingsPage::AndroidGames)
    }

    pub(crate) fn android_games_input(&mut self, b: pocket_ui::pad::Button) -> Option<SettingsPage> {
        let back = Some(SettingsPage::List(super::settings_row(SETTINGS_NAME)));
        // X: All apps, to open any app (`app_android_apps`); B there comes back here.
        if b == pocket_ui::pad::Button::North && pocket_ui::device::android_profile() {
            return self.open_android_apps(Some(SettingsPage::AndroidGames));
        }
        let Some(page) = self.android_games.page.as_mut() else { return back };
        let mut picks = self.android_games.picks.clone();
        match page.press(b, CONFIRM, CANCEL, &mut picks) {
            Action::Nothing => {}
            Action::Close => {
                self.android_games.page = None;
                return back;
            }
            Action::Marked(_, on) => {
                println!("android games: {} {}", page.selected().map_or("", |a| a.package.as_str()), if on { "on the shelf" } else { "off the shelf" });
                self.android_games_save(&picks);
                self.android_games.picks = picks;
                // The folder now, its case front with the list read again (`draw_case_fronts`).
                self.android_games_refresh("marked");
            }
        }
        Some(SettingsPage::AndroidGames)
    }

    /// Android's list as last read (None before its first answer), for All apps (`app_android_apps`).
    pub(crate) fn android_app_list(&self) -> Option<Vec<ag::App>> {
        self.android_games.apps.clone()
    }

    /// The player's choices for the Ports & apps shelf, as All apps' Y changes them.
    pub(crate) fn android_picks(&self) -> Picks {
        self.android_games.picks.clone()
    }

    /// All apps' Y put an app on the shelf or took it off: kept in launcher.json, the shelf follows (its case front with the
    /// list read again, as on this page).
    /// False when the choices couldn't be kept (launcher.json not read or written): nothing changed then.
    pub(crate) fn android_set_picks(&mut self, picks: Picks, why: &'static str) -> bool {
        if !self.android_games_save(&picks) {
            return false;
        }
        self.android_games.picks = picks;
        self.android_games_refresh(why);
        true
    }

    /// Where the page's selection stands, and the marks: a change is what the menu sounds and haptics answer.
    pub(crate) fn android_games_row(&self) -> Option<(usize, usize, usize)> {
        self.android_games.page.as_ref().map(|p| (p.sel, p.len(), self.android_games.picks.marked.len() + self.android_games.picks.off.len()))
    }

    pub(crate) fn paint_android_games(&mut self, c: &mut Canvas) {
        let Some(page) = self.android_games.page.take() else { return };
        self.paint_android_games_page(c, &page);
        self.android_games.page = Some(page);
    }

    fn paint_android_games_page(&mut self, c: &mut Canvas, page: &Page) {
        c.clear(pal().void);
        let (pad, row, font) = (NU_PAD, pocket_ui::type_scale::row(58, 34), 34u32);
        self.sheet_header(c, SETTINGS_NAME);
        let picks = self.android_games.picks.clone();
        let (left, right) = (pad + NU_BTN_PAD, c.w - pad);
        let width = right - NU_BTN_PAD - left;
        // The line over the list: how games get there, or why there is no list.
        let mut y = pocket_ui::kit::header_bottom(c.h) + 12 + pocket_ui::type_scale::line(NU_SMALL, 12);
        for line in self.text.wrap_prose(Face::Body, NU_SMALL, page.line(&picks), width).into_iter().take(3) {
            self.text.draw(c, Face::Body, NU_SMALL, left, y, pal().chalk, &line);
            y += pocket_ui::type_scale::line(NU_SMALL, 12);
        }
        let top = y + 4;
        let bottom = pocket_ui::kit::hint_bar_top(c.h) - 16;
        let visible = ((bottom - top) / row).max(1) as usize;
        let first = super::window_start(page.sel, visible, page.len());
        let apps = page.apps.as_deref().unwrap_or_default();
        for (i, app) in apps.iter().enumerate().skip(first).take(visible) {
            let y = top + (i - first) as i32 * row;
            self.hits.row(Area::new(pad, y, right - pad, row), i);
            let selected = i == page.sel;
            let note = Page::note(app, &picks);
            let note_w = if note.is_empty() { 0 } else { self.text.width(Face::Body, font, note) + 40 };
            let base = pocket_ui::kit::row_label(c, &mut self.text, (pad, y, right - pad, row), font, "", selected);
            let name = self.text.fit(Face::Body, font, &app.label, right - pad - 2 * NU_BTN_PAD - note_w);
            self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD, base, if selected { pal().ink } else { pal().text }, &name);
            if !note.is_empty() {
                let on = picks.on_shelf(app);
                let colour = if selected { pal().ink } else if on { pal().chalk } else { pal().dust };
                self.text.draw_right(c, Face::Body, font, right - NU_BTN_PAD, base, colour, note);
            }
        }
        self.hits.list(page.sel, page.len(), 0.0, row as f32);
        pocket_ui::kit::scrollbar(c, top, visible as i32 * row, first, visible, page.len());
        let mut hints = vec![("B", "Back")];
        if let Some(a) = page.a_hint(&picks) {
            hints.push(("A", a));
        }
        hints.push(("X", super::app_android_apps::TITLE));
        self.nu_hints(c, &hints);
    }

    /// `--snapshot android-games[:demo|:none][:<row>]`: the page for the apps `POCKETUI_ANDROID_APPS` lists and the choices
    /// in launcher.json; `demo`: three made-up apps, a game Android files under games (on the shelf by itself) and one put
    /// there by hand (the translations' states); `none`: the same with nothing on the shelf.
    pub(crate) fn android_games_snapshot(&mut self, state: &str) -> bool {
        let Some(rest) = state.strip_prefix("android-games") else { return false };
        self.android_games.picks = Picks::read(&std::fs::read_to_string(self.phone_prefs_path()).unwrap_or_default());
        self.android_games.apps = Some(read_apps());
        let mut row = 0;
        for part in rest.split(':').filter(|p| !p.is_empty()) {
            if part == "demo" || part == "none" {
                self.android_games.apps = Some(ag::parse(r#"[{"package":"com.example.mail","label":"MailBox"},{"package":"com.example.racer","label":"Pixel Racer","game":true},{"package":"com.example.tower","label":"Tower Quest"}]"#));
                self.android_games.picks = Picks::default();
                if part == "demo" {
                    self.android_games.picks.marked = BTreeMap::from([("com.example.tower".to_string(), "Tower Quest".to_string())]);
                } else {
                    self.android_games.picks.off.insert("com.example.racer".to_string());
                }
            } else if let Ok(r) = part.parse::<usize>() {
                row = r;
            }
        }
        let mut page = Page::new(self.android_games.apps.clone());
        page.sel = row.min(page.len().saturating_sub(1));
        self.android_games.page = Some(page);
        self.settings_page = Some(SettingsPage::AndroidGames);
        true
    }
}
