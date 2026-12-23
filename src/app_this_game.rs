//! Part of the pocket-ui binary: the "Game options" page (`pocket_ui::this_game_page`) over a game's card.
//!
//! START on the card opens it (one press); "Runs on" inside it is the emulator page (`app_emu_choice`), drawn over it.
//! The page reads the card's game once when it opens (the settings files and, for a standalone emulator, system.cfg:
//! a handful of small files, logged) and writes each change at once, where the pause menu and pocket-core read them.

use std::path::Path;
use std::time::Instant;

use pocket_ui::emu_settings::Files;
use pocket_ui::gfx::Canvas;
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::text::Face;
use pocket_ui::this_game_page::{Action, Mode, Row, Subject, ThisGamePage};
use pocket_ui::touch::Area;

use super::app_emu_choice::Opener;
use super::{App, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD, NU_SMALL};

impl App {
    /// What plays the game at `path` now, as the page's subject: the console, the resolved emulator, whether pocket-core
    /// could host the system.
    pub(crate) fn this_game_subject(&self, system: &str, name: &str, path: &Path) -> Option<Subject> {
        let sys = self.systems.iter().find(|s| pocket_ui::region_pairs::same_shelf(&s.name, &system))?;
        let hosted = self.emu_hostable(sys, path);
        let runner = self.resolve_runner(sys, Some(path), std::path::Path::new(super::host_bin()).exists()).runner;
        Some(Subject {
            system: sys.name.clone(),
            system_name: sys.fullname.clone(),
            name: name.to_string(),
            rom: path.to_path_buf(),
            hosted,
            runs_on: pocket_ui::consoles::runner_text(&runner.emulator, &runner.core).unwrap_or_default(),
            on_pocket_core: runner.emulator == pocket_ui::emu_choice::POCKET_CORE,
            core: runner.core.clone(),
            // PPSSPP on its own has the Options rows too (`emu_settings::options_emu`).
            emu: pocket_ui::emu_settings::options_emu(&sys.name, &runner.emulator, &runner.core),
        })
    }

    /// START on a game's card.
    pub(crate) fn this_game_for_card(&mut self) {
        let Some(open) = self.card.as_ref() else { return };
        let (system, name, path) = (open.system.clone(), open.name.clone(), open.path.clone());
        let started = Instant::now();
        let Some(subject) = self.this_game_subject(&system, &name, &path) else {
            pocket_ui::ui_sound::refuse();
            return;
        };
        let mut page = ThisGamePage::new(subject, &self.data_dir, Files::default());
        page.set_patch(self.patch_option(&system, &path));
        self.this_game = Some(page);
        println!("this game: page for {system} opened in {:?}", started.elapsed());
    }

    /// The page is open over the card (and "Runs on" is not drawn over it).
    pub(crate) fn this_game_on_shelf(&self) -> bool {
        self.this_game.is_some() && self.running.is_none() && !self.emu_choice_on_shelf()
    }

    /// Open at all, also while "Runs on" is on top of it.
    pub(crate) fn this_game_open(&self) -> bool {
        self.this_game.is_some() && self.running.is_none()
    }

    pub(crate) fn this_game_input(&mut self, b: Button) {
        if self.card.as_ref().is_some_and(|o| matches!(o.card.mode, pocket_ui::game_card::Mode::Patch { .. })) {
            self.card_input(b);
            return;
        }
        let Some(page) = self.this_game.as_mut() else { return };
        self.tip_check_until = None;
        match page.press(b, CONFIRM, CANCEL) {
            Action::Nothing => {}
            Action::Close => self.this_game = None,
            Action::Patch => self.open_patch_picker_for_card(),
            Action::RunsOn => {
                let Some(open) = self.card.as_ref() else { return };
                let (system, name, path) = (open.system.clone(), open.name.clone(), open.path.clone());
                if !self.open_emu_choice(&system, Some((&name, &path)), Opener::Shelf) {
                    pocket_ui::ui_sound::refuse();
                }
            }
        }
    }

    /// Where the page stands, for the sounds and the repaint check.
    pub(crate) fn this_game_mark(&self) -> Option<(usize, Mode, u32)> {
        self.this_game.as_ref().map(|p| p.mark())
    }

    pub(crate) fn paint_this_game(&mut self, c: &mut Canvas) {
        let Some(mut page) = self.this_game.take() else { return };
        // "Runs on" may have been changed since the page last painted.
        if let Some(open) = self.card.as_ref() {
            if let Some(s) = self.this_game_subject(&open.system, &open.name, &open.path) {
                page.set_runner(s.runs_on, s.on_pocket_core, s.core, s.emu);
            }
        }
        c.clear(pal().void);
        self.paint_this_game_page(c, &page);
        if let Some(open) = self.card.as_ref() {
            if matches!(open.card.mode, pocket_ui::game_card::Mode::Patch { .. }) {
                open.card.paint_sheet(c, &mut self.text);
                open.card.sheet_targets(&mut self.hits);
            }
        }
        self.this_game = Some(page);
    }

    fn paint_this_game_page(&mut self, c: &mut Canvas, page: &ThisGamePage) {
        let pad = NU_PAD;
        self.status_pill(c);
        let right = c.w - pad;
        let title = self.text.fit(Face::Title, 50, &page.subject.name, c.w - 2 * pad - 2 * NU_BTN_PAD - 330);
        self.text.draw(c, Face::Title, 50, pad + NU_BTN_PAD, pocket_ui::kit::header_title(c.h), pal().chalk, &title);
        let checked = self.tip_check_until.is_some_and(|end| Instant::now() < end) && matches!(page.mode, Mode::List);
        let sub = match page.mode {
            Mode::List if checked => "All set!".to_string(),
            Mode::List => format!("Game options · {}", page.subject.system_name),
            Mode::Picture(_) => format!("Picture · {}", page.subject.system_name),
            Mode::Controls(_) => format!("Controls · {}", page.subject.system_name),
            Mode::SpeedShortcuts(_) => format!("Speed & shortcuts · {}", page.subject.system_name),
        };
        let sub = self.text.fit(Face::Body, 28, &sub, c.w - 2 * pad - 2 * NU_BTN_PAD);
        // Lower by as much as its letters would meet the title's (`Text::lower_under`; Large on the 720x720 square in
        // Japanese, Korean and Chinese).
        let title_base = pocket_ui::kit::header_title(c.h);
        let clear = self.text.lower_under((Face::Title, 50, &title), (Face::Body, 28, &sub), (pad + 104 - title_base).max(0));
        let base = pad + 104 + clear;
        if checked {
            let size = pocket_ui::type_scale::row(42, 28);
            pocket_ui::setup::tick(c, pad + NU_BTN_PAD, base - size / 2 - pocket_ui::type_scale::mid(28), size, pal().amber);
            self.text.draw(c, Face::Body, 28, pad + NU_BTN_PAD + size, base, pal().amber, &sub);
        } else {
            self.text.draw(c, Face::Body, 28, pad + NU_BTN_PAD, base, pal().dust, &sub);
        }
        let top = pocket_ui::kit::header_bottom(c.h) + 46;

        // (name, value or ">" for a page, explanation) of every line, and the selected one.
        // `arrows`: Left and Right change the value (not on a row that opens a page).
        let mut indents: Vec<bool> = Vec::new();
        let (lines, arrows, sel): (Vec<(String, String, String)>, Vec<bool>, usize) = match page.mode {
            Mode::List => {
                let rows = page.rows();
                let arrows = rows.iter().map(|r| matches!(r, Row::Setting(_) | Row::Standalone(_))).collect();
                indents = rows.iter().map(|r| page.indented(*r)).collect();
                (rows.into_iter().map(|r| page.describe(r)).collect(), arrows, page.sel)
            }
            Mode::Picture(sel) => {
                let rows = page.picture_rows();
                indents = rows.iter().map(|r| page.indented(*r)).collect();
                (rows.iter().map(|r| page.describe(*r)).collect(), vec![true; rows.len()], sel)
            }
            Mode::SpeedShortcuts(sel) => {
                let rows = page.speed_shortcut_rows();
                (rows.iter().map(|r| page.describe(*r)).collect(), vec![true; rows.len()], sel)
            }
            Mode::Controls(sel) => {
                let rows = page.control_rows();
                (rows.iter().map(|r| (r.name.clone(), r.value.clone(), r.desc.clone())).collect(), vec![true; rows.len()], sel)
            }
        };
        let sel = sel.min(lines.len().saturating_sub(1));
        let font = 34u32;
        let row = pocket_ui::type_scale::row(54, font);
        // Reserve two lines for every explanation. On narrow screens and in longer
        // translations the overview needs more. Size it once for all choices so
        // changing rows never moves the notes or changes how many rows fit.
        let (left, width) = (pad + NU_BTN_PAD, c.w - 2 * (pad + NU_BTN_PAD));
        let hints_top = pocket_ui::kit::hint_bar_top(c.h) - 16;
        let desc_step = pocket_ui::type_scale::line(NU_SMALL, 12);
        let mut desc_lines = 2;
        let mut desc_inset = 30;
        if matches!(page.mode, Mode::List) {
            for (_, _, desc) in &lines {
                let mut count = 0;
                for line in desc.lines() {
                    let wrapped = self.text.wrap(Face::Body, NU_SMALL, line, width);
                    // Leave clear space under the full height of the selection bar.
                    if let Some(first) = wrapped.first().filter(|_| count == 0) {
                        desc_inset = desc_inset.max(self.text.ink_top(Face::Body, NU_SMALL, first) + 10);
                    }
                    count += wrapped.len();
                }
                desc_lines = desc_lines.max(count);
            }
        }
        let desc_height = desc_lines as i32 * desc_step;
        let has_profile = matches!(page.mode, Mode::List) && page.profile_banner().is_some();
        let below = match page.mode {
            Mode::List => desc_height + (if has_profile { 4 } else { 2 }) * pocket_ui::type_scale::line(24, 8) + desc_inset,
            _ => 4 * pocket_ui::type_scale::line(NU_SMALL, 12) + 3 * pocket_ui::type_scale::line(24, 8) + 28,
        };
        let visible = (((hints_top - top - below) / row).max(3) as usize).min(lines.len().max(1));
        let first = super::window_start(sel, visible, lines.len());
        for (k, (name, value, _)) in lines.iter().enumerate().skip(first).take(visible) {
            let y = top + (k - first) as i32 * row;
            self.hits.row(Area::new(pad, y, right - pad, row), k);
            let base = y + row / 2 + pocket_ui::type_scale::mid(font);
            let selected = k == sel;
            let value_w = if value.is_empty() { 0 } else { (self.text.width(Face::Body, font, value) + 60).min((right - pad) / 2) };
            // Sharpness and Effect stand a step in under the Look (Custom).
            let step_in = if indents.get(k).copied().unwrap_or(false) { 36 } else { 0 };
            let name = self.text.fit(Face::Body, font, name, right - pad - 2 * NU_BTN_PAD - value_w - step_in);
            if selected {
                pocket_ui::kit::selection(c, pad, y, right - pad, row);
                self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD + step_in, base, pal().ink, &name);
            } else {
                self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD + step_in, base, pal().text, &name);
            }
            if value.is_empty() {
                continue;
            }
            let vx = right - NU_BTN_PAD;
            let name_w = self.text.width(Face::Body, font, &name) + step_in;
            if value == ">" {
                pocket_ui::kit::row_value(c, &mut self.text, font, vx, base, ">", selected);
                continue;
            }
            let room = right - pad - 2 * NU_BTN_PAD - name_w - 60;
            let shown = if selected && arrows[k] { format!("‹ {value} ›") } else { value.clone() };
            let shown = self.text.fit(Face::Body, font, &shown, room);
            pocket_ui::kit::row_value(c, &mut self.text, font, vx, base, &shown, selected);
            if selected && arrows[k] {
                let vw = self.text.width(Face::Body, font, &shown);
                let aw = self.text.width(Face::Body, font, "‹ ") + 24;
                self.hits.button(Area::new(vx - vw - 24, y, aw, row), Button::Left);
                self.hits.button(Area::new(vx - aw + 24, y, aw, row), Button::Right);
            }
        }
        self.hits.list(sel, lines.len(), 0.0, row as f32);
        if lines.len() > visible {
            // The window's place in the list, as the pause menu's lists show it.
            let track = visible as i32 * row;
            let (bar_h, bar_y) = (track * visible as i32 / lines.len() as i32, track * first as i32 / lines.len() as i32);
            c.rect(c.w - 12, top, 4, track, pal().band);
            c.rect(c.w - 12, top + bar_y, 4, bar_h.max(12), pal().dust);
        }

        // What the selected row is for, then where the settings come from.
        let desc_top = top + visible as i32 * row + desc_inset;
        let desc = lines.get(sel).map_or("", |l| l.2.as_str());
        // Lower by as much as its first line's letters would meet the last row's name (Vietnamese marks in Large on the
        // 720x720 square reached into "Phím tắt: Lưu trạng thái").
        let last_base = top + (visible as i32 - 1) * row + row / 2 + pocket_ui::type_scale::mid(font);
        let last = lines.get(first + visible - 1).map_or("", |l| l.0.as_str());
        let clear = lines.iter().enumerate()
            .filter(|(i, _)| *i == sel || matches!(page.mode, Mode::List))
            .filter_map(|(_, l)| l.2.lines().next())
            .map(|line| self.text.lower_under((Face::Body, font, last), (Face::Body, NU_SMALL, line), desc_top - last_base))
            .max().unwrap_or(0);
        let mut y = desc_top + clear;
        for line in desc.lines() {
            y = self.text.paragraph(c, Face::Body, NU_SMALL, (left, y), width, desc_step, hints_top, pal().dust, line);
        }
        // Keep the reserved space even for a single line.
        y = y.max(desc_top + clear + desc_height) + 8;
        let mut notes: Vec<(String, u32)> = Vec::new();
        if let Some(n) = &page.note {
            notes.push((n.clone(), pal().amber));
        }
        if page.picture_selected() {
            notes.push((pocket_ui::this_game_page::PICTURE_HINT.to_string(), pal().chalk));
        }
        if matches!(page.mode, Mode::List) {
            if let Some((head, summary)) = page.profile_banner() {
                notes.push((format!("{}: {}", pocket_ui::i18n::tr(head), pocket_ui::i18n::tr(summary)), pal().amber));
            }
            let level = page.level_line();
            if !level.is_empty() {
                notes.push((level.to_string(), pal().quiet));
            }
            if let Some(f) = page.footer() {
                notes.push((f.to_string(), pal().quiet));
            }
        }
        for (text, color) in notes {
            y = self.text.paragraph(c, Face::Body, 24, (left, y), width, pocket_ui::type_scale::line(24, 8), hints_top, color, &text);
            y += 4;
        }

        let hints: &[(&str, &str)] = match page.mode {
            Mode::Picture(_) | Mode::SpeedShortcuts(_) | Mode::Controls(_) => &[("B", "Back"), ("< >", "Change")],
            Mode::List => match page.row() {
                Row::Setting(_) | Row::Standalone(_) => &[("B", "Back"), ("< >", "Change")],
                Row::Reset => &[("B", "Back"), ("A", "Reset")],
                Row::Picture | Row::SpeedShortcuts | Row::Controls | Row::RunsOn | Row::Patch => &[("B", "Back"), ("A", "Open")],
            },
        };
        self.nu_hints(c, hints);
    }

    /// `--snapshot this-game[:<system>[:<game file>]][:picture|:controls|:speed][:<row>][:<key>=<value>...]`:
    /// the page for a game of the snapshot library, optionally opened into one of its sub-groups.
    pub(crate) fn this_game_snapshot(&mut self, state: &str) -> bool {
        let Some((system, file, group, row, sets)) = parse_this_game_snapshot(state) else { return false };
        let Some(sys) = self.systems.iter().find(|s| pocket_ui::region_pairs::same_shelf(&s.name, &system)) else {
            eprintln!("this-game:{system}: no such system in the library");
            return false;
        };
        let game = file
            .as_ref()
            .and_then(|f| sys.games.iter().find(|g| g.path.file_name().and_then(|n| n.to_str()) == Some(f.as_str())))
            .or_else(|| sys.games.first());
        let (name, path) = match game {
            Some(g) => (g.name.clone(), g.path.clone()),
            None => ("Game".to_string(), std::path::PathBuf::from(format!("/storage/roms/{system}/Game.rom"))),
        };
        let Some(mut subject) = self.this_game_subject(&system, &name, &path) else { return false };
        // "emu=hakux": the standalone emulator the snapshot library's EmulationStation file doesn't list.
        if let Some((_, e)) = sets.iter().find(|(k, _)| k == "emu") {
            subject.emu = pocket_ui::emu_settings::options_emu(&system, e, "");
        }
        let mut page = ThisGamePage::new(subject, &self.data_dir, Files::default());
        page.set_patch(self.patch_option(&system, &path));
        for (k, v) in sets.into_iter().filter(|(k, _)| k != "emu") {
            if k == "tuned" {
                let summary = if v == "ps2" {
                    "Keeps snow effects smooth and frame pacing steady."
                } else {
                    "Enables accurate photo detection and camera framing."
                };
                page.demo_profile(summary, v == "custom" || v == "ps2");
            } else {
                page.demo_set(&k, &v);
            }
        }
        match group {
            Some("picture") if !page.picture_rows().is_empty() => {
                page.mode = Mode::Picture(row.min(page.picture_rows().len() - 1));
            }
            Some("speed") if !page.speed_shortcut_rows().is_empty() => {
                page.mode = Mode::SpeedShortcuts(row.min(page.speed_shortcut_rows().len() - 1));
            }
            Some("controls") if !page.control_rows().is_empty() => {
                page.mode = Mode::Controls(row.min(page.control_rows().len() - 1));
            }
            _ => {
                page.sel = row.min(page.rows().len() - 1);
            }
        }
        self.this_game = Some(page);
        true
    }
}

fn parse_this_game_snapshot(state: &str) -> Option<(String, Option<String>, Option<&'static str>, usize, Vec<(String, String)>)> {
    let rest = state.strip_prefix("this-game")?;
    let (mut system, mut file, mut group, mut row, mut sets) = (None::<String>, None::<String>, None::<&'static str>, 0usize, Vec::new());
    for p in rest.split(':').filter(|p| !p.is_empty()) {
        if let Ok(n) = p.parse() {
            row = n;
        } else if let Some((k, v)) = p.split_once('=') {
            sets.push((k.to_string(), v.to_string()));
        } else if matches!(p, "picture" | "controls" | "speed") {
            group = Some(match p {
                "picture" => "picture",
                "controls" => "controls",
                _ => "speed",
            });
        } else if system.is_none() {
            system = Some(p.to_string());
        } else {
            file = Some(p.to_string());
        }
    }
    Some((system.unwrap_or_else(|| "gba".into()), file, group, row, sets))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_game_snapshot_parses_shorthand_and_explicit_system_groups() {
        assert_eq!(
            parse_this_game_snapshot("this-game:picture"),
            Some(("gba".into(), None, Some("picture"), 0, vec![]))
        );
        assert_eq!(
            parse_this_game_snapshot("this-game:controls:2"),
            Some(("gba".into(), None, Some("controls"), 2, vec![]))
        );
        assert_eq!(
            parse_this_game_snapshot("this-game:speed:fast_forward=2x"),
            Some(("gba".into(), None, Some("speed"), 0, vec![("fast_forward".into(), "2x".into())]))
        );
        assert_eq!(
            parse_this_game_snapshot("this-game:snes:picture:1"),
            Some(("snes".into(), None, Some("picture"), 1, vec![]))
        );
        assert_eq!(
            parse_this_game_snapshot("this-game:snes:mario.sfc:controls:3"),
            Some(("snes".into(), Some("mario.sfc".into()), Some("controls"), 3, vec![]))
        );
    }
}
