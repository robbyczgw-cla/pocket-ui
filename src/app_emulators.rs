//! Part of the pocket-ui binary: Settings › Games › Emulators, one row per system with games and the emulator that plays
//! them now (`App::resolve_runner` for the console as a whole: "Default · mGBA on pocket-core" while nobody chose, else the
//! choice). A on a row opens that console's "Runs on" (`app_emu_choice`, the page START opens on a console page), over this
//! list; B there comes back here with the row's value read again.
//!
//! Choosing the emulator was "extremely hidden" (a console page's START, which its hint bar left out, or a
//! game card's START → Game options). This list is the way every look and both views share: the Linux handhelds, the Brick
//! and Android's handheld view (whose Runs on speaks of its player and the apps, `app_runs_on_android`). Nothing is read
//! from the card to paint it: the choices come from `emu_choice`'s cache (Android: `play_route`'s), the rows are worked out
//! when the page opens and again when Runs on closes.

use pocket_ui::emu_choice::From;
use pocket_ui::gfx::Canvas;
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::text::Face;
use pocket_ui::touch::Area;

use super::app_emu_choice::Opener;
use super::{App, SettingsPage, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD, NU_SMALL};

/// The row's name in Settings › Games and the page's title.
pub(crate) const SETTINGS_NAME: &str = "Emulators";
/// The row's line at the bottom of Settings.
pub(crate) const SETTINGS_LINE: &str = "Which emulator plays each console's games. For one game: X on it, then START.";
/// The line over the list.
const PAGE_LINE: &str = "Pick a console to choose what plays all its games. For one game: X on the game, then START.";
/// Android's first row: the pause menu over emulator apps (`android_extras`'s switch), so it is found where the apps are chosen.
const PAUSE_ROW: &str = "Pause menu in emulator apps";
/// The line over the list on Android, with the pause menu row first.
const PAUSE_LINE: &str = "First row: pocket-ui's pause menu over the emulator apps too. Then pick a console to choose what plays all its games.";
/// The line where no system has games yet.
const EMPTY_LINE: &str = "No games yet, so no emulators to choose. Put games on the card: Settings › Games › Add games.";
/// The same on Android, which has no card: Add games says where the games go there.
const EMPTY_LINE_ANDROID: &str = "No games yet, so no emulators to choose. Settings › Games › Add games shows where they go.";

/// One system of the list: its place in the library, its name and what plays it now.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct EmuRow {
    /// The system's id ("gba"): what A opens, found again after a rescan reorders the library.
    pub(crate) id: String,
    pub(crate) system: usize,
    pub(crate) name: String,
    pub(crate) value: String,
    /// Nobody chose: the system's default plays it.
    pub(crate) default: bool,
}

/// Android's handheld view: the list starts with the pause menu row (`PAUSE_ROW`).
fn pause_row() -> bool {
    pocket_ui::device::android_profile()
}

#[derive(Default)]
pub(crate) struct EmulatorsUi {
    pub(crate) sel: usize,
    pub(crate) rows: Vec<EmuRow>,
}

/// Systems that have no emulator to choose: PortMaster's ports (each brings its own) and Android's own games (their app).
pub(crate) fn offers_choice(system: &str) -> bool {
    !system.eq_ignore_ascii_case("ports") && system != pocket_ui::android_games::SYSTEM_ID
}

/// The row's value: the choice, or "Default · …" with what the default is, or that nothing plays it yet.
pub(crate) fn value_text(runner: Option<String>, default: bool) -> String {
    match (runner, default) {
        (Some(r), true) => format!("Default · {r}"),
        (Some(r), false) => r,
        // Nothing plays it (Android without an emulator app for the system, `play_route::Way::NoApp`): A says what it needs.
        (None, _) => "No emulator yet".to_string(),
    }
}

/// The row's value with what Android is missing: where nothing plays a system only an app plays, that app ("Cemu (not
/// installed)"), as Runs on and the console page say it (RG556 QA 06.12.2026: the list said "No emulator yet").
pub(crate) fn row_value(runner: Option<String>, default: bool, missing_app: Option<String>) -> String {
    match (runner, missing_app) {
        (None, Some(app)) => app,
        (runner, _) => value_text(runner, default),
    }
}

/// A row's name: the console's, with its folder on a merged shelf, where two rows would else read alike ("Mega Drive
/// (megadrive)", "Sega Genesis (genesis)").
pub(crate) fn row_name(fullname: &str, id: &str, merged: bool) -> String {
    if merged {
        format!("{fullname} ({id})")
    } else {
        fullname.to_string()
    }
}

impl App {
    /// The list's rows as the choices stand now: every system with games that has emulators to choose, in the library's order
    /// (the shelf's).
    pub(crate) fn emulator_rows(&self) -> Vec<EmuRow> {
        // As the console page says it (`app_console::pocket_core_installed`; snapshots draw it installed).
        let host_bin = super::app_console::pocket_core_installed();
        let mut rows = Vec::new();
        for (s, shelf) in self.systems.iter().enumerate().filter(|(_, sys)| !sys.games.is_empty() && offers_choice(&sys.name)) {
            // A merged shelf (Mega Drive with a `genesis` folder) is a row per folder system: each has its own choice
            // (`System::choice_systems`; the list named only the lead, a `genesis` game's choice was nowhere).
            let merged = !shelf.parts.is_empty();
            for sys in shelf.choice_systems() {
                let resolved = self.resolve_runner(&sys, None, host_bin);
                let default = matches!(resolved.from, From::Default | From::Fallback);
                let runner = pocket_ui::consoles::runner_text(&resolved.runner.emulator, &resolved.runner.core);
                let name = row_name(&sys.fullname, &sys.name, merged);
                let value = row_value(runner, default, pocket_ui::consoles::app_not_installed(&sys.name));
                rows.push(EmuRow { id: sys.name.clone(), system: s, name, value, default });
            }
        }
        rows
    }

    /// The Settings row's value: how many consoles play with another emulator than their default.
    pub(crate) fn emulators_list_value(&self) -> String {
        let rows = self.emulator_rows();
        let chosen = rows.iter().filter(|r| !r.default).count();
        pocket_ui::settings_values::page(&if rows.is_empty() {
            String::new()
        } else if chosen == 0 {
            "All default".to_string()
        } else {
            format!("{chosen} chosen")
        })
    }

    pub(crate) fn open_emulators(&mut self) -> Option<SettingsPage> {
        // A Runs on left open by HOME (Settings closed under it) is gone.
        self.emulators_close_choice();
        self.emulators.rows = self.emulator_rows();
        self.emulators.sel = self.emulators.sel.min(self.emulators_len().saturating_sub(1));
        if pause_row() {
            // The pause menu row's value: what Android says now (a thread; the row shows its angle until then).
            self.android_extras_read();
        }
        Some(SettingsPage::Emulators)
    }

    /// The rows read again (Runs on closed, a Brick write taken back), the selection kept on its console.
    pub(crate) fn emulators_refresh(&mut self) {
        let at = self.emulators_selected().map(|r| r.id.clone());
        self.emulators.rows = self.emulator_rows();
        let off = usize::from(pause_row());
        self.emulators.sel = at
            .and_then(|id| self.emulators.rows.iter().position(|r| r.id == id).map(|i| i + off))
            .unwrap_or(self.emulators.sel)
            .min(self.emulators_len().saturating_sub(1));
    }

    /// Rows on the page: the consoles, and the pause menu row first on Android.
    fn emulators_len(&self) -> usize {
        self.emulators.rows.len() + usize::from(pause_row())
    }

    /// The console at the selection (None: the pause menu row).
    fn emulators_selected(&self) -> Option<&EmuRow> {
        self.emulators.sel.checked_sub(usize::from(pause_row())).and_then(|i| self.emulators.rows.get(i))
    }

    /// Runs on is open over the list.
    pub(crate) fn emulators_choice_open(&self) -> bool {
        matches!(self.emu.page, Some((_, Opener::Settings)))
    }

    /// A Runs on opened from this list holds a choice not saved yet ("Not saved yet: Save changes keeps it."): HOME keeps
    /// out, B asks to save (audit 04.12.2026: HOME closed Settings and the choice was gone without a word).
    pub(crate) fn emulators_choice_unsaved(&self) -> bool {
        matches!(&self.emu.page, Some((page, Opener::Settings)) if page.unsaved())
    }

    /// Settings closed (HOME) or the page opened again: a Runs on of this list goes.
    pub(crate) fn emulators_close_choice(&mut self) {
        if self.emulators_choice_open() {
            self.emu.page = None;
        }
    }

    pub(crate) fn emulators_input(&mut self, b: Button) -> Option<SettingsPage> {
        if self.emulators_choice_open() {
            self.emu_choice_input(b);
            if !self.emulators_choice_open() {
                // Saved or not: the row says what plays now.
                self.emulators_refresh();
            }
            return Some(SettingsPage::Emulators);
        }
        let n = self.emulators_len();
        match b {
            b if b == CANCEL => return Some(SettingsPage::List(super::settings_row(SETTINGS_NAME))),
            Button::Up if n > 0 => self.emulators.sel = (self.emulators.sel + n - 1) % n,
            Button::Down if n > 0 => self.emulators.sel = (self.emulators.sel + 1) % n,
            // A page at a time, as the long lists of Settings.
            Button::L1 if n > 0 => self.emulators.sel = self.emulators.sel.saturating_sub(6),
            Button::R1 if n > 0 => self.emulators.sel = (self.emulators.sel + 6).min(n - 1),
            b if b == CONFIRM && pause_row() && self.emulators.sel == 0 => return self.open_android_extras_at_pause_menu(),
            b if b == CONFIRM => {
                // The rows as the library stands now (a rescan may have reordered or merged it since the list was made),
                // then the selected console by its id.
                let before = self.emulators_selected().map(|r| r.id.clone());
                self.emulators_refresh();
                let Some(system) = self.emulators_selected().map(|r| r.id.clone()) else {
                    return Some(SettingsPage::Emulators);
                };
                // The console under the selection went away in the rescan: the list shows what is there now and A waits for
                // the player, never opening the console that moved into its place.
                if before.as_deref() != Some(system.as_str()) {
                    return Some(SettingsPage::Emulators);
                }
                if !self.open_emu_choice(&system, None, Opener::Settings) {
                    pocket_ui::ui_sound::refuse();
                }
            }
            _ => {}
        }
        Some(SettingsPage::Emulators)
    }

    /// Where the list's selection stands and Runs on over it: what the menu sounds and haptics answer.
    pub(crate) fn emulators_row(&self) -> Option<(usize, usize)> {
        Some((self.emulators.sel, self.emulators_len()))
    }

    pub(crate) fn paint_emulators(&mut self, c: &mut Canvas) {
        if self.emulators_choice_open() {
            return self.paint_emu_choice(c);
        }
        c.clear(pal().void);
        let (pad, row, font) = (NU_PAD, pocket_ui::type_scale::row(58, 34), 34u32);
        self.sheet_header(c, SETTINGS_NAME);
        let (left, right) = (pad + NU_BTN_PAD, c.w - pad);
        let width = right - NU_BTN_PAD - left;
        let rows = std::mem::take(&mut self.emulators.rows);
        let pause = pause_row();
        let line = match (rows.is_empty(), pause) {
            (true, true) => EMPTY_LINE_ANDROID,
            (true, false) => EMPTY_LINE,
            (false, true) => PAUSE_LINE,
            (false, false) => PAGE_LINE,
        };
        // What the page lists: the pause menu row first on Android, then the consoles (name, value, a default).
        let mut shown: Vec<(String, String, bool)> = Vec::new();
        if pause {
            let v = self.pause_menu_value();
            shown.push((PAUSE_ROW.to_string(), v.to_string(), v != "On"));
        }
        shown.extend(rows.iter().map(|r| (r.name.clone(), r.value.clone(), r.default)));
        let mut y = pocket_ui::kit::header_bottom(c.h) + 12 + pocket_ui::type_scale::line(NU_SMALL, 12);
        for l in self.text.wrap_prose(Face::Body, NU_SMALL, line, width).into_iter().take(3) {
            self.text.draw(c, Face::Body, NU_SMALL, left, y, pal().chalk, &l);
            y += pocket_ui::type_scale::line(NU_SMALL, 12);
        }
        let top = y + 4;
        let bottom = pocket_ui::kit::hint_bar_top(c.h) - 16;
        let visible = ((bottom - top) / row).max(1) as usize;
        let sel = self.emulators.sel.min(shown.len().saturating_sub(1));
        let first = super::window_start(sel, visible, shown.len());
        for (i, (r_name, r_value, r_default)) in shown.iter().enumerate().skip(first).take(visible) {
            let y = top + (i - first) as i32 * row;
            self.hits.row(Area::new(pad, y, right - pad, row), i);
            let selected = i == sel;
            let base = pocket_ui::kit::row_label(c, &mut self.text, (pad, y, right - pad, row), font, "", selected);
            // The console's name takes two fifths of the row, or what the whole value leaves; the value the rest, cut with "…".
            // The pause menu row's name is longer: it may take three fifths.
            let share = if pause && i == 0 { 3 } else { 2 };
            // More where the value is short: the name is cut only where both don't fit ("Nintendo
            // Entertainment Sys…" beside a short value with room to spare).
            let total = right - pad - 2 * NU_BTN_PAD;
            let value_w = self.text.width(Face::Body, font, &pocket_ui::i18n::tr(r_value)) + self.text.width(Face::Body, font, " >");
            let name = self.text.fit(Face::Body, font, r_name, (total * share / 5).max(total - value_w - 32));
            self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD, base, if selected { pal().ink } else { pal().text }, &name);
            let drawn_w = self.text.width(Face::Body, font, &name);
            // Room for the value and its page angle (`kit::row_value`: every row here opens Runs on).
            let value_room = right - NU_BTN_PAD - (pad + NU_BTN_PAD + drawn_w + 32) - self.text.width(Face::Body, font, " >");
            // Cut from the translation, never from the English (`settings_values::fit_translated`).
            let lang = pocket_ui::i18n::current();
            let text = &mut self.text;
            let value = pocket_ui::settings_values::fit_translated(r_value, value_room, |v| pocket_ui::i18n::tr_in(lang, v), |s| text.width(Face::Body, font, s));
            let colour = if selected { pal().ink } else if *r_default { pal().dust } else { pal().chalk };
            pocket_ui::kit::row_value_in(c, &mut self.text, font, right - NU_BTN_PAD, base, &pocket_ui::settings_values::page(&value), (colour, colour));
        }
        self.hits.list(sel, shown.len(), 0.0, row as f32);
        pocket_ui::kit::scrollbar(c, top, visible as i32 * row, first, visible, shown.len());
        let hints: &[(&str, &str)] = if shown.is_empty() { &[("B", "Back")] } else { &[("B", "Back"), ("A", "Choose")] };
        self.emulators.rows = rows;
        self.nu_hints(c, hints);
    }

    /// `--snapshot emulators[:<row>][:open][:back]`: the list on that row; `open`: its Runs on over it; `back`: then B there.
    pub(crate) fn emulators_snapshot(&mut self, state: &str) -> bool {
        let Some(rest) = state.strip_prefix("emulators") else { return false };
        if !(rest.is_empty() || rest.starts_with(':')) {
            return false;
        }
        super::app_console::ASSUME_POCKET_CORE.store(true, std::sync::atomic::Ordering::Relaxed);
        self.settings_page = self.open_emulators();
        if pause_row() {
            self.android_extras_read_now();
        }
        let (mut open, mut back) = (false, false);
        for part in rest.split(':').filter(|p| !p.is_empty()) {
            if part == "open" {
                open = true;
            } else if part == "back" {
                back = true;
            } else if let Ok(r) = part.parse::<usize>() {
                self.emulators.sel = r.min(self.emulators_len().saturating_sub(1));
            }
        }
        if open {
            self.emulators_input(CONFIRM);
        }
        if back {
            self.settings_page = self.emulators_input(CANCEL);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_value_says_default_with_what_it_is_or_the_choice() {
        assert_eq!(value_text(Some("mGBA on pocket-core".into()), true), "Default · mGBA on pocket-core");
        assert_eq!(value_text(Some("gpSP in RetroArch".into()), false), "gpSP in RetroArch");
        assert_eq!(value_text(None, true), "No emulator yet");
        assert_eq!(row_value(None, true, Some("Cemu (not installed)".into())), "Cemu (not installed)");
        assert_eq!(row_value(None, true, None), "No emulator yet");
        assert_eq!(row_value(Some("Cemu".into()), false, Some("Cemu (not installed)".into())), "Cemu", "a choice made stays");
    }

    /// Android has no card: its empty list points at Add games, which says where games go there (snapshots 03.12.2026).
    #[test]
    fn the_android_empty_line_names_no_card() {
        assert!(EMPTY_LINE.contains("card"));
        assert!(!EMPTY_LINE_ANDROID.contains("card") && EMPTY_LINE_ANDROID.contains("Add games"));
    }

    #[test]
    fn ports_and_android_games_have_nothing_to_choose() {
        assert!(!offers_choice("ports"));
        assert!(!offers_choice(pocket_ui::android_games::SYSTEM_ID));
        assert!(offers_choice("gba"));
        assert!(offers_choice("psx"));
    }
}
