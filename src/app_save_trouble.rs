//! Part of the pocket-ui binary: the pause menu's side of game saves that don't reach the card
//! (`pocket_ui::save_trouble`).
//!
//! When the menu opens over a pocket-core game, the note pocket-core leaves while its saves fail is read (one small
//! read on tmpfs, as the Disc row's). While there is one, the main page says so under the title, and Quit asks once
//! before it goes: "Couldn't save. Quit anyway?", with what is at stake. The same question comes when the game was asked to
//! end and stayed, or didn't answer (`app_fast_switch`, `save_trouble::Unsaved`). Keep playing (the first row, and A on it)
//! goes back to the game, which goes on trying; B comes back to the menu; Quit without saving ends the game as it is.
//! Nothing waits for the card.

use pocket_ui::gfx::Canvas;
use pocket_ui::image::Image;
use pocket_ui::pad::Button;
use pocket_ui::save_trouble::{self, Trouble, Unsaved};

use super::{App, MainItem, Page, QuickMenu, CANCEL, CONFIRM};

/// Save & quit's line while saves fail: what A does then (the question), not the moment it can't promise
/// (before, "Next time, A continues from this moment." stood beside the warning that saves fail).
pub(crate) const QUIT_NOTE: &str = "Saving fails right now. A asks before quitting.";
/// Cartridge mode's Quit row powers off instead of quitting to the shelf.
pub(crate) const QUIT_POWER_NOTE: &str = "Saving fails right now. A asks before powering off.";

/// Whether Quit asks first: the game's saves don't reach the card and the player hasn't answered yet.
pub(crate) fn asks_before_quit(menu: &QuickMenu) -> bool {
    menu.save_trouble.is_some()
}

impl App {
    /// The note pocket-core left for the game the menu opens over (pocket-core games only).
    pub(crate) fn save_trouble_at_open(hosted: bool) -> Option<Trouble> {
        if !hosted {
            return None;
        }
        save_trouble::read_from(&save_trouble::file())
    }

    /// On the shelf, once a run for each kind: settings or lists the card refused to save (full, read-only), so a
    /// change that is gone at the next start doesn't go without a word (`save_trouble::CardRefusals`). Not while a game
    /// runs or starts, nor over another notice: then it waits.
    pub(crate) fn card_refusal_notice(&mut self) {
        if self.running.is_some() || self.launch_at.is_some() || self.notice.is_some() {
            return;
        }
        let data_dir = self.data_dir.as_path();
        // Android keeps the shared launcher.json beside handheld/, the shelf's own data folder.
        #[cfg(all(target_os = "android", feature = "handheld"))]
        let data_dir = data_dir.parent().unwrap_or(data_dir);
        if let Some(trouble) = self.card_refusals.next(data_dir) {
            eprintln!("fsutil: the SD card refused a save of pocket-ui's own files, told on the shelf");
            self.notice = Some(trouble.lead_on(pocket_ui::notice::Notice::new(trouble.changes_lost())));
        }
    }

    /// Input on the question before Quit.
    pub(crate) fn quit_question_input(&mut self, b: Button) {
        let Some(menu) = self.menu.as_mut() else { return };
        let Page::QuitUnsaved { sel, why } = menu.page else { return };
        match b {
            Button::Up | Button::Down => menu.page = Page::QuitUnsaved { sel: 1 - sel, why },
            b if b == CANCEL => {
                // Cartridge mode: a Shelf chosen before this question is taken back with it (`app_cartridge`).
                menu.to_shelf = false;
                menu.page = Page::Main;
                menu.sel = menu.items().iter().position(|i| *i == MainItem::Quit).unwrap_or(0);
            }
            b if b == CONFIRM && sel == 0 => self.resume_game(None),
            b if b == CONFIRM => {
                menu.sel = menu.items().iter().position(|i| *i == MainItem::Quit).unwrap_or(0);
                if !self.quit_without_saving() {
                    pocket_ui::ui_sound::refuse();
                }
            }
            _ => {}
        }
    }

    /// A requested power off stayed on: the game's save isn't confirmed on the card (`sleep::Refusal`). The game still
    /// there: the pause menu asks, Keep playing or go on anyway, over the game paused again (the power off had let it run
    /// to quit; `sleep` stops it again). The game gone: the shelf says why the
    /// handheld is still on, once nothing else is said (`power_note_notice`).
    pub(crate) fn power_refused(&mut self, refusal: pocket_ui::sleep::Refusal) {
        use pocket_ui::sleep::Refusal;
        println!("power: stayed on ({refusal:?})");
        // Cartridge mode is over until the next power on: its game's end must not switch off after all (`app_cartridge`).
        self.cartridge_run = None;
        match refusal {
            // The game stopped again already where the menu had stopped it (`sleep`); one without a menu gets it now.
            Refusal::Ask { .. } if self.running.is_some() => {
                if self.menu.is_none() {
                    self.open_menu();
                }
                match self.menu.as_mut() {
                    Some(menu) => menu.page = Page::PowerOffUnsaved { sel: 0, refusal },
                    // No pause menu could open (the switcher is up): the game stays as it is, the power menu can try again.
                    None => println!("power: no pause menu for the question; the game stays"),
                }
            }
            _ => self.power_note = Some(refusal.notice()),
        }
        self.request_redraw();
    }

    /// On the shelf: the power off that stayed on because the game ended without a confirmed save (`power_refused`). Not
    /// while a game runs or over another notice (pocket-core's own reason, `save_trouble::after_quit`, goes first).
    pub(crate) fn power_note_notice(&mut self) {
        if self.running.is_some() || self.launch_at.is_some() || self.notice.is_some() {
            return;
        }
        if let Some(text) = self.power_note.take() {
            self.notice = Some(pocket_ui::notice::Notice::new(text));
        }
    }

    /// Input on the question after a refused power off: Keep playing (back to the game, as the pause menu's Continue),
    /// B (back to the pause menu), or go on anyway (`Sleep::shut_down_anyway`).
    pub(crate) fn power_question_input(&mut self, b: Button) {
        let Some(menu) = self.menu.as_mut() else { return };
        let Page::PowerOffUnsaved { sel, refusal } = menu.page else { return };
        match b {
            Button::Up | Button::Down => menu.page = Page::PowerOffUnsaved { sel: 1 - sel, refusal },
            b if b == CANCEL => menu.page = Page::Main,
            b if b == CONFIRM && sel == 0 => self.resume_game(None),
            b if b == CONFIRM => {
                menu.page = Page::Main;
                self.power_paused_game = false;
                self.sleep.shut_down_anyway(refusal.action());
            }
            _ => {}
        }
    }

    /// The question's rows with what each means, for `paint_options` (the heading is the question).
    pub(crate) fn power_question_rows(refusal: pocket_ui::sleep::Refusal) -> Vec<(String, String, String)> {
        refusal.rows().iter().map(|(name, desc)| (name.to_string(), String::new(), desc.to_string())).collect()
    }

    /// The question's rows with their explanation, for `paint_options` (the heading is the question).
    pub(crate) fn quit_question_rows(why: Unsaved) -> Vec<(String, String, String)> {
        why.rows().iter().map(|(name, desc)| (name.to_string(), String::new(), desc.to_string())).collect()
    }

    /// Snapshots: "…:save=<full|unwritable>" gives the pause menu the line (the menu: `menu:pocket-core:5:save=full`
    /// has Quit selected; `:nosave` turns resume saving off, `:cartridge` turns cartridge mode on);
    /// "quit-unsaved[:<row>][:full|:unwritable|:stayed|:frozen|:silent]" is the question with that row selected;
    /// "power-unsaved[:<row>][:full|:hung][:restart]" the question after a refused power off (`power_refused`).
    pub(crate) fn save_trouble_snapshot(&mut self, state: &str) {
        let kind = |s: &str| if s.contains("unwritable") { Trouble::Unwritable } else { Trouble::Full };
        let Some(menu) = self.menu.as_mut() else { return };
        if let Some(spec) = state.split(':').find_map(|p| p.strip_prefix("save=")) {
            menu.save_trouble = Some(kind(spec));
            if state.split(':').any(|p| p == "nosave") {
                menu.without_saving = true;
            }
            if state.split(':').any(|p| p == "cartridge") {
                menu.cartridge = true;
                let rows = menu.items();
                menu.sel = rows.iter().position(|i| *i == MainItem::Quit).unwrap_or(menu.sel);
            }
        }
        if let Some(rest) = state.strip_prefix("power-unsaved") {
            let parts: Vec<&str> = rest.split(':').collect();
            let sel = parts.iter().find_map(|p| p.parse::<usize>().ok()).unwrap_or(0).min(1);
            let action = if parts.contains(&"restart") { pocket_ui::system_ctl::PowerAction::Reboot } else { pocket_ui::system_ctl::PowerAction::PowerOff };
            let trouble = parts.contains(&"full").then_some(Trouble::Full);
            let refusal = pocket_ui::sleep::Refusal::Ask { action, hung: parts.contains(&"hung"), trouble, frozen: parts.contains(&"frozen") };
            menu.page = Page::PowerOffUnsaved { sel, refusal };
        }
        if let Some(rest) = state.strip_prefix("quit-unsaved") {
            let parts: Vec<&str> = rest.split(':').collect();
            let why = match () {
                _ if parts.contains(&"stayed") => Unsaved::Stayed(None),
                _ if parts.contains(&"frozen") => Unsaved::Frozen,
                _ if parts.contains(&"silent") => Unsaved::Silent,
                _ => Unsaved::Known(kind(rest)),
            };
            if let Unsaved::Known(t) = why {
                menu.save_trouble = Some(t);
            }
            let sel = parts.iter().find_map(|p| p.parse::<usize>().ok()).unwrap_or(0).min(1);
            menu.page = Page::QuitUnsaved { sel, why };
        }
    }
}

/// Snapshot "game-save-warning[:full|:unwritable]" (and "game-twin-note", `frozen::SHARED`): what pocket-core shows over the
/// game while saves fail, its line in
/// the pill `overlay::paint_pill` paints (the same function pocket-core draws with), at the bottom of the game's picture
/// (`background`, else a grey stand-in). Returns the pixels, or None for another state.
pub(crate) fn game_warning_snapshot(state: &str, background: Option<Image>, w: u32, h: u32, text: &mut pocket_ui::text::Text) -> Option<Vec<u32>> {
    let rest = if state == "game-twin-note" { state } else { state.strip_prefix("game-save-warning")? };
    // pocket-core draws it, at the design's sizes whatever Settings → Text size says.
    let _fixed = pocket_ui::type_scale::fixed();
    let trouble = if rest.contains("unwritable") { Trouble::Unwritable } else { Trouble::Full };
    let mut buf = vec![0x202024u32; (w * h) as usize];
    let mut c = Canvas::new(&mut buf, w, h);
    if let Some(img) = background {
        let (iw, ih) = img.fit(w as i32, h as i32);
        c.blit_scaled(&img, (w as i32 - iw) / 2, (h as i32 - ih) / 2, iw, ih);
    }
    let line = if state == "game-twin-note" { pocket_ui::frozen::SHARED } else { trouble.line() };
    let (pw, ph, pill) = pocket_ui::overlay::paint_pill_on(text, line, w);
    println!("pill={pw}x{ph}");
    // As the overlay draws it: bottom centre, 24 px up, 82 % opaque, the key colour transparent.
    let (x0, y0) = ((w as i32 - pw) / 2, h as i32 - 24 - ph);
    for y in 0..ph {
        for x in 0..pw {
            let p = pill[(y * pw + x) as usize];
            if p == pocket_ui::pixel_live::KEY {
                continue;
            }
            let at = ((y0 + y) as u32 * w + (x0 + x) as u32) as usize;
            buf[at] = blend(buf[at], p, 0.82);
        }
    }
    Some(buf)
}

fn blend(under: u32, over: u32, a: f32) -> u32 {
    let ch = |v: u32, s: u32| (((v >> s) & 0xff) as f32 * (1.0 - a) + ((over >> s) & 0xff) as f32 * a).round() as u32;
    (ch(under, 16) << 16) | (ch(under, 8) << 8) | ch(under, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whatever the reason, there is a way back and a way out, and each says what it means.
    #[test]
    fn the_question_always_has_both_its_rows() {
        let known = [Trouble::Full, Trouble::Unwritable, Trouble::Unreadable, Trouble::Conflict];
        let whys = known.map(Unsaved::Known).into_iter().chain(known.map(|t| Unsaved::Stayed(Some(t)))).chain([Unsaved::Stayed(None), Unsaved::Frozen, Unsaved::Silent]);
        for why in whys {
            let rows = App::quit_question_rows(why);
            assert_eq!(rows.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(), [save_trouble::KEEP_PLAYING, save_trouble::QUIT_WITHOUT_SAVING], "{why:?}");
            assert!(rows.iter().all(|r| !r.2.is_empty()) && rows[0].2 != rows[1].2, "{why:?}: {rows:?}");
        }
    }

    /// Keep playing's line on the question said "this banner clears once a save succeeds", and no
    /// banner is on that page; for an unreadable save the core skips writes this session, so nothing retries or clears.
    #[test]
    fn keep_playing_names_no_banner_the_page_does_not_show() {
        for trouble in [Trouble::Full, Trouble::Unwritable] {
            let rows = App::quit_question_rows(Unsaved::Known(trouble));
            assert!(!rows[0].2.contains("banner") && rows[0].2.contains("warning"), "{}", rows[0].2);
        }
        let unreadable = App::quit_question_rows(Unsaved::Known(Trouble::Unreadable));
        assert!(!unreadable[0].2.contains("banner") && !unreadable[0].2.contains("retrying") && !unreadable[0].2.contains("clears"), "{}", unreadable[0].2);
    }
}
