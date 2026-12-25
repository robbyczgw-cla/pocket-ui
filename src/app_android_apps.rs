//! Part of the pocket-ui binary: All apps, the handheld view's drawer of every Android app (`pocket_ui::android_apps`). It
//! opens from Quick settings (HOME on the shelf, `quick::Row::Apps`; B goes back to the shelf) and with X on Settings ›
//! Games › Ports & apps (B goes back there). A opens the app as a home screen opens it (`AppDrawer.launch`), Y puts it on the
//! Ports & apps shelf or takes it off (the same choices as that page), X or START types a filter on the pad keyboard.
//!
//! The list is the one Ports & apps reads (`app_android_games`, read on a thread at the start and whenever the view comes
//! back); its icons are the files `AppDrawer.list` wrote, read once each and laid on a key-coloured tile.

use std::collections::HashMap;

use pocket_ui::android_apps::{self as aa, Action, Drawer};
use pocket_ui::gfx::Canvas;
use pocket_ui::keyboard::{Keyboard, Outcome};
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::text::Face;
use pocket_ui::touch::Area;

use super::{App, SettingsPage, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD, NU_SMALL};

/// The page's heading, and the Quick settings row that opens it.
pub(crate) const TITLE: &str = "All apps";

#[derive(Default)]
pub(crate) struct AndroidAppsUi {
    drawer: Option<Drawer>,
    /// The filter's keyboard, over the list while it is up.
    typing: Option<Keyboard>,
    /// Where B goes: the page it was opened from (Ports & apps), or the shelf (None).
    back: Option<SettingsPage>,
    /// Each app's icon on its tile, made once (None: no icon to read).
    icons: HashMap<String, Option<pocket_ui::image::Image>>,
}

/// An app's icon laid on a key-coloured tile (its transparent corners show the tile), `side` pixels a side.
fn tile(icon_path: &str, side: u32) -> Option<pocket_ui::image::Image> {
    let icon = pocket_ui::android_games::read_icon(icon_path)?;
    let bg = pal().keycap;
    let mut px = Vec::with_capacity((side * side) as usize);
    for y in 0..side {
        for x in 0..side {
            let p = icon.px[((y * icon.h / side) * icon.w + x * icon.w / side) as usize];
            px.push(pocket_ui::gfx::mix(bg, p & 0xff_ffff, p >> 24));
        }
    }
    Some(pocket_ui::image::Image { w: side, h: side, px })
}

impl App {
    /// Opens the drawer; `back`: the page B returns to (None: the shelf). The list is read again on the way.
    pub(crate) fn open_android_apps(&mut self, back: Option<SettingsPage>) -> Option<SettingsPage> {
        if !pocket_ui::device::android_profile() {
            return back;
        }
        let recent = aa::load_recent(&self.data_dir);
        self.android_apps = AndroidAppsUi { drawer: Some(Drawer::new(self.android_app_list(), recent)), typing: None, back, icons: std::mem::take(&mut self.android_apps.icons) };
        self.android_games_refresh("all apps opened");
        Some(SettingsPage::AndroidApps)
    }

    /// Android's list arrived (`android_apps_event`): the open drawer keeps its app selected.
    pub(crate) fn android_apps_listed(&mut self, apps: &[pocket_ui::android_games::App]) {
        let Some(d) = self.android_apps.drawer.as_mut() else { return };
        let at = d.selected_row();
        d.apps = Some(apps.to_vec());
        match at {
            Some((package, recent)) => d.select(&package, recent),
            None => d.sel = d.sel.min(d.rows().len().saturating_sub(1)),
        }
        // An app updated may have a new icon.
        self.android_apps.icons.clear();
    }

    pub(crate) fn android_apps_input(&mut self, b: Button) -> Option<SettingsPage> {
        // The keyboard first: Done filters, B on an empty line goes back to the list.
        if let Some(kb) = self.android_apps.typing.as_mut() {
            match kb.press(b) {
                Outcome::Editing => {
                    let typed = kb.text.clone();
                    if let Some(d) = self.android_apps.drawer.as_mut() {
                        d.set_filter(&typed);
                    }
                }
                Outcome::Done(text) => {
                    self.android_apps.typing = None;
                    if let Some(d) = self.android_apps.drawer.as_mut() {
                        d.set_filter(&text);
                    }
                }
                Outcome::Cancelled => self.android_apps.typing = None,
            }
            return Some(SettingsPage::AndroidApps);
        }
        let back = self.android_apps.back;
        let mut picks = self.android_picks();
        let Some(d) = self.android_apps.drawer.as_mut() else { return back };
        match d.press(b, CONFIRM, CANCEL, &mut picks) {
            Action::Nothing => {}
            Action::Close => {
                self.android_apps.drawer = None;
                return back;
            }
            Action::Type => {
                let mut kb = Keyboard::for_search();
                kb.text = d.filter.clone();
                self.android_apps.typing = Some(kb);
            }
            Action::Open(package) => {
                let name = d.selected().map_or_else(|| package.clone(), |a| a.label.clone());
                let was_recent = d.selected_row().is_some_and(|(_, r)| r);
                let recent = aa::opened(&d.recent, &package);
                d.recent = recent.clone();
                // The app moved first under Recent: the selection goes with it.
                d.select(&package, was_recent);
                if let Err(e) = pocket_ui::fsutil::write_json(&self.data_dir.join(aa::RECENT), &recent) {
                    eprintln!("all apps: recent not kept: {e}");
                }
                self.play_sound(pocket_ui::ui_sound::Sound::Confirm);
                println!("all apps: opening {package}");
                if let Err(why) = open_app(&package) {
                    println!("all apps: {package} didn't open: {why}");
                    self.notice = Some(pocket_ui::notice::Notice::new(pocket_ui::android_games::not_started(&name)));
                }
            }
            Action::Shelf(package, on) => {
                println!("all apps: {package} {}", if on { "on the shelf" } else { "off the shelf" });
                // Not kept (the app's settings file can't be read or written now): the shelf stays as it was, and says so.
                if !self.android_set_picks(picks, "all apps") {
                    self.notice = Some(pocket_ui::notice::Notice::new("This change couldn't be saved. Try again in a moment."));
                }
            }
        }
        Some(SettingsPage::AndroidApps)
    }

    /// Where the selection stands and the filter: a change is what the menu sounds and haptics answer.
    pub(crate) fn android_apps_row(&self) -> Option<(usize, usize, bool)> {
        self.android_apps.drawer.as_ref().map(|d| (d.sel, d.filter.len(), self.android_apps.typing.is_some()))
    }

    /// The search's keyboard while it is open.
    pub(crate) fn android_apps_keyboard(&mut self) -> Option<&mut Keyboard> {
        self.android_apps.typing.as_mut()
    }

    pub(crate) fn paint_android_apps(&mut self, c: &mut Canvas) {
        let Some(d) = self.android_apps.drawer.take() else { return };
        c.clear(pal().void);
        if let Some(kb) = self.android_apps.typing.take() {
            let heading = self.text.fit(Face::Title, 50, "Search", c.w - 2 * NU_PAD);
            self.text.draw(c, Face::Title, 50, NU_PAD, 110, pal().chalk, &heading);
            pocket_ui::setup::paint_keyboard_noted(c, &mut self.text, &kb, "Search", "");
            // The keys a pad needs here, as every keyboard of the app has them (B deletes, or goes back when empty).
            pocket_ui::keyboard::register_touch(&mut self.hits, &kb, (c.w, c.h), true);
            self.keyboard_hints(c, &[("A", "Type"), ("B", "Delete"), ("START", "Search")]);
            self.android_apps.typing = Some(kb);
        } else {
            self.paint_android_apps_list(c, &d);
        }
        self.android_apps.drawer = Some(d);
    }

    fn paint_android_apps_list(&mut self, c: &mut Canvas, d: &Drawer) {
        let (pad, row, font) = (NU_PAD, pocket_ui::type_scale::row(64, 40), 34u32);
        self.sheet_header(c, TITLE);
        let (left, right) = (pad + NU_BTN_PAD, c.w - pad);
        let mut top = pocket_ui::kit::header_bottom(c.h) + 12;
        // What was typed, over the list it filters (X types again, B clears it).
        if !d.filter.is_empty() {
            // "Search: s" (the table keeps what was typed as it is).
            let typed = self.text.fit(Face::Body, NU_SMALL, &format!("Search: {}", d.filter), right - left);
            top += pocket_ui::type_scale::line(NU_SMALL, 12);
            self.text.draw(c, Face::Body, NU_SMALL, left, top, pal().chalk, &typed);
            top += 20;
        }
        // No list (Android still answering, none at all, nothing for the filter): a line that says so, never an empty page.
        if let Some(line) = d.line() {
            let y = top + pocket_ui::type_scale::line(NU_SMALL, 12);
            for (i, l) in self.text.wrap_prose(Face::Body, NU_SMALL, line, right - left).into_iter().take(3).enumerate() {
                self.text.draw(c, Face::Body, NU_SMALL, left, y + i as i32 * pocket_ui::type_scale::line(NU_SMALL, 12), pal().chalk, &l);
            }
            top = y + 3 * pocket_ui::type_scale::line(NU_SMALL, 12);
        }
        let rows = d.rows();
        let apps = d.apps.as_deref().unwrap_or_default();
        let picks = self.android_picks();
        let bottom = pocket_ui::kit::hint_bar_top(c.h) - 16;
        let visible = ((bottom - top) / row).max(1) as usize;
        let first = super::window_start(d.sel, visible, rows.len());
        let side = (row - 12).max(16);
        for (i, r) in rows.iter().enumerate().skip(first).take(visible) {
            let y = top + (i - first) as i32 * row;
            let app = &apps[r.app];
            // Where Recent ends and the list of all apps begins: a line between, so the same app twice reads as two places.
            if i > 0 && !r.recent && rows[i - 1].recent {
                c.rect(left, y - 1, right - NU_BTN_PAD - left, 2, pal().keycap);
            }
            self.hits.row(Area::new(pad, y, right - pad, row), i);
            let selected = i == d.sel;
            // Recent apps say so on the right; an app on the shelf says that (Recent wins: it is the first group).
            let note = if r.recent { "Recent" } else if picks.on_shelf(app) { "On the shelf" } else { "" };
            let note_w = if note.is_empty() { 0 } else { self.text.width(Face::Body, NU_SMALL, note) + 40 };
            let base = pocket_ui::kit::row_label(c, &mut self.text, (pad, y, right - pad, row), font, "", selected);
            let icon = self.android_apps.icons.entry(app.package.clone()).or_insert_with(|| tile(&app.icon, side as u32));
            let mut x = left;
            let ty = y + (row - side) / 2;
            if let Some(img) = icon {
                c.blit_scaled(img, x, ty, side, side);
            } else {
                // No icon to read: a key-coloured tile with the app's first letter, so every row lines up.
                c.rect(x, ty, side, side, pal().keycap);
                let first: String = app.label.chars().next().map(|ch| ch.to_uppercase().collect()).unwrap_or_default();
                let px = (side as u32 * 11 / 20).max(12);
                let fw = self.text.width(Face::Title, px, &first);
                self.text.draw_name(c, Face::Title, px, x + (side - fw) / 2, ty + side / 2 + px as i32 * 7 / 20, pal().text, &first);
            }
            x += side + 20;
            // An app's name as Android gives it, never put through the menus' table ("Settings" stays the app's own name).
            let name = self.text.fit_name(Face::Body, font, &app.label, right - NU_BTN_PAD - x - note_w);
            self.text.draw_name(c, Face::Body, font, x, base, if selected { pal().ink } else { pal().text }, &name);
            if !note.is_empty() {
                self.text.draw_right(c, Face::Body, NU_SMALL, right - NU_BTN_PAD, base, if selected { pal().ink } else { pal().dust }, note);
            }
        }
        self.hits.list(d.sel, rows.len(), 0.0, row as f32);
        pocket_ui::kit::scrollbar(c, top, visible as i32 * row, first, visible, rows.len());
        let mut hints = vec![("B", if d.filter.is_empty() { "Back" } else { "Clear search" })];
        if let Some(app) = d.selected() {
            hints.push(("A", "Open"));
            hints.push(("Y", if picks.on_shelf(app) { "Take off shelf" } else { "Put on shelf" }));
        }
        if d.apps.as_ref().is_some_and(|a| !a.is_empty()) {
            hints.push(("X", "Search"));
        }
        self.nu_hints(c, &hints);
    }

    /// `--snapshot android-apps[:recent][:search=<text>][:keyboard][:<row>]`: the drawer for the apps `POCKETUI_ANDROID_APPS`
    /// lists (or three made-up ones when it lists none); `recent`: one opened before; `keyboard`: the filter's keyboard up.
    pub(crate) fn android_apps_snapshot(&mut self, state: &str) -> bool {
        let Some(rest) = state.strip_prefix("android-apps") else { return false };
        let mut apps = self.android_app_list().unwrap_or_default();
        if apps.is_empty() && !rest.split(':').any(|p| p == "empty") {
            apps = pocket_ui::android_games::parse(r#"[{"package":"com.example.mail","label":"MailBox"},{"package":"com.example.racer","label":"Pixel Racer","game":true},{"package":"com.android.settings","label":"Settings"}]"#);
        }
        let mut d = Drawer::new(Some(apps), Vec::new());
        let mut typing = None;
        for part in rest.split(':').filter(|p| !p.is_empty()) {
            if part == "recent" {
                d.recent = vec!["com.android.settings".into()];
            } else if let Some(text) = part.strip_prefix("search=") {
                d.set_filter(text);
            } else if part == "keyboard" {
                let mut kb = Keyboard::for_search();
                kb.text = d.filter.clone();
                typing = Some(kb);
            } else if let Ok(r) = part.parse::<usize>() {
                d.sel = r.min(d.rows().len().saturating_sub(1));
            }
        }
        self.android_apps = AndroidAppsUi { drawer: Some(d), typing, back: None, icons: HashMap::new() };
        self.settings_page = Some(SettingsPage::AndroidApps);
        true
    }
}

/// Opens an app as a home screen opens it (`AppDrawer.launch`): Err with why when Android refused.
fn open_app(package: &str) -> Result<(), String> {
    #[cfg(all(target_os = "android", feature = "handheld"))]
    {
        let said = super::app_android::launch_app(package);
        return if said.is_empty() { Ok(()) } else { Err(said) };
    }
    #[cfg(not(all(target_os = "android", feature = "handheld")))]
    {
        let _ = package;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    /// The drawer's words are in every table the gate checks (German is required).
    #[test]
    fn the_drawers_words_are_translated() {
        for w in pocket_ui::android_apps::WORDS.iter().chain([super::TITLE].iter()) {
            assert_ne!(pocket_ui::i18n::tr_in(pocket_ui::i18n::Lang::De, w), *w, "German has {w}");
        }
    }
}
