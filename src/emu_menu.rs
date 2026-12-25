//! The pause menu's "Emulator" and "Controls" pages: state and input handling. Painting stays in
//! main.rs, which turns the `Row`s into the same list the other option pages use.
//!
//! Both pages work from the snapshot pocket-core writes for the running game
//! (`core_options::CoreOptionsFile`): the core's options with their values and the console's own
//! button names. Changes go to pocket-core at once (`opt …` / `ctl …` over the command FIFO) and into
//! the game settings map as `opt.<key>` / `ctl.<key>`, so "Save changes" stores them for the console
//! or the game exactly like the picture settings.

use std::collections::HashMap;
use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;

use crate::control;
use crate::controls::{self, Mapping, MENU_ORDER};
use crate::core_options::{self, CoreOptionsFile, KEY_PREFIX};
use crate::options::GameSettings;

/// One line of a page: name on the left, value on the right, explanation at the bottom.
pub struct Row {
    pub name: String,
    pub value: String,
    pub desc: String,
}

/// A line of the Emulator page: a category or an option (`core_options::PageEntry`, shared with Android's player).
pub use crate::core_options::PageEntry as Entry;

pub struct EmuMenu {
    file: CoreOptionsFile,
    values: HashMap<String, String>,
    mapping: Mapping,
    system: String,
    /// The Controls row being stepped through (`controls::ControlsPage::browse`).
    browse: Option<controls::Browse>,
}


impl EmuMenu {
    /// Reads pocket-core's snapshot for this very game. None when there is none (yet).
    ///
    /// What the running game really uses is in the snapshot, not in the saved files: a change made in
    /// an earlier visit to the menu and never saved is still in effect. Those values go into `settings`
    /// too, so that Save changes stores what is on screen.
    pub fn load(data_dir: &Path, system: &str, rom: &Path, settings: &mut GameSettings) -> Option<EmuMenu> {
        let file = CoreOptionsFile::read(&core_options::file_path(data_dir, system), rom)?;
        let mut values = HashMap::new();
        let console_scope = settings.level == crate::game_settings::Level::Console;
        for o in &file.options {
            values.insert(o.key.clone(), o.current.clone());
            let key = format!("{KEY_PREFIX}{}", o.key);
            let is_scope_default = file.is_scope_default(o, &o.current, console_scope);
            if o.current != file.effective_default(o) {
                if is_scope_default {
                    settings.values.remove(&key);
                } else {
                    settings.values.insert(key, o.current.clone());
                }
            } else if is_scope_default {
                settings.values.remove(&key);
            } else if settings.values.contains_key(&key) {
                // Keep any explicit saved choice matching RetroArch's underlay or this game's profile
                // (for example a console-wide choice matching Pokemon Snap's Sync), without freezing
                // untouched underlay or per-game profile defaults into saved settings.
                settings.values.insert(key, o.current.clone());
            }
        }
        let mapping = Mapping::from_file(&file.controls);
        let defaults = Mapping::defaults(system);
        for id in 0..16u8 {
            let key = format!("{}{}", controls::KEY_PREFIX, controls::KEYS[id as usize]);
            if mapping.value_of(id) != defaults.value_of(id) {
                settings.values.insert(key, mapping.value_of(id).to_string());
            } else {
                settings.values.remove(&key);
            }
        }
        let stick = format!("{}{}", controls::KEY_PREFIX, controls::STICK_KEY);
        if mapping.stick_dpad != defaults.stick_dpad {
            settings.values.insert(stick, on_off(mapping.stick_dpad).into());
        } else {
            settings.values.remove(&stick);
        }
        let dpad = format!("{}{}", controls::KEY_PREFIX, controls::DPAD_STICK_KEY);
        if mapping.dpad_stick != defaults.dpad_stick {
            settings.values.insert(dpad, on_off(mapping.dpad_stick).into());
        } else {
            settings.values.remove(&dpad);
        }
        let hold = format!("{}{}", controls::KEY_PREFIX, controls::HOLD_KEY);
        if mapping.hold_toggle != defaults.hold_toggle {
            settings.values.insert(hold, mapping.hold_value().into());
        } else {
            settings.values.remove(&hold);
        }
        Some(EmuMenu { file, values, mapping, system: system.to_string(), browse: None })
    }

    /// The Controls page for a game that is not running ("Game options" on the shelf): the standard button names, the
    /// mapping from the saved `ctl.*` values. There is no snapshot of the core's own names before the game runs.
    pub fn offline(system: &str, settings: &GameSettings) -> EmuMenu {
        let mapping = Mapping::from_values(system, &settings.values);
        let file = CoreOptionsFile { controls: mapping.to_file(Vec::new()), ..CoreOptionsFile::default() };
        EmuMenu { file, values: HashMap::new(), mapping, system: system.to_string(), browse: None }
    }

    /// Whether the core has anything to show on the Emulator page.
    pub fn has_options(&self) -> bool {
        !self.file.options.is_empty()
    }

    /// Player-friendly summary of the active per-game performance/compatibility profile, if any.
    pub fn profile_summary(&self) -> Option<&str> {
        self.file.profile_summary.as_deref()
    }

    /// Lines of the Emulator page: at the top level the categories, then the options that have none;
    /// inside a category its options.
    pub fn entries(&self, cat: Option<usize>) -> Vec<Entry> {
        core_options::page_entries(&self.file.categories, &self.file.options, cat)
    }

    /// The page's rows (`core_options::page_rows`, the same as Android's player shows).
    pub fn rows(&self, cat: Option<usize>) -> Vec<Row> {
        self.rows_noting(cat, core_options::RESTART_NOTE)
    }

    /// [`EmuMenu::rows`] with what an option that needs a new start says about it (`core_reload::NOTE` where the game restarts
    /// by itself).
    pub fn rows_noting(&self, cat: Option<usize>, restart_note: &str) -> Vec<Row> {
        core_options::page_rows(&self.file.categories, &self.file.options, cat, restart_note, |o| {
            self.values.get(&o.key).map_or_else(|| self.file.effective_default(o).to_string(), String::clone)
        })
            .into_iter()
            .map(|(name, value, desc)| Row { name, value, desc })
            .collect()
    }

    /// The options the core reads only when it starts, with their values now (`core_reload`).
    pub fn restart_values(&self) -> impl Iterator<Item = (&str, &str)> {
        self.file.options.iter().filter(|o| core_options::needs_restart(&o.key, &o.label)).map(|o| {
            (o.key.as_str(), self.values.get(&o.key).map_or_else(|| self.file.effective_default(o), String::as_str))
        })
    }

    pub fn category_label(&self, cat: usize) -> Option<String> {
        self.file.categories.get(cat).map(|c| c.label.clone())
    }

    /// Whether a held Left/Right may step line `sel` again and again: an option with three values or more. A category
    /// opens a page and a two-value option is a switch that would flicker.
    pub fn repeats_sideways(&self, cat: Option<usize>, sel: usize) -> bool {
        matches!(self.entries(cat).get(sel), Some(Entry::Option(i)) if self.file.options[*i].values.len() >= 3)
    }

    /// A/Right (`delta` 1) or Left (-1) on a line. Returns the category to open when a category was chosen.
    pub fn step(&mut self, cat: Option<usize>, sel: usize, delta: i32, settings: &mut GameSettings) -> Option<usize> {
        match self.entries(cat).get(sel).copied()? {
            Entry::Category(c) => (delta == 1).then_some(c),
            Entry::Option(i) => {
                let o = &self.file.options[i];
                let n = o.values.len() as i32;
                let now = self.values.get(&o.key).and_then(|v| o.values.iter().position(|x| x.value == *v)).unwrap_or(0) as i32;
                let next = o.values[(now + delta).rem_euclid(n) as usize].value.clone();
                let key = o.key.clone();
                let console_scope = settings.level == crate::game_settings::Level::Console;
                let is_default = self.file.is_scope_default(o, &next, console_scope);
                self.values.insert(key.clone(), next.clone());
                let setting = format!("{KEY_PREFIX}{key}");
                if is_default {
                    settings.values.remove(&setting);
                } else {
                    settings.values.insert(setting, next.clone());
                }
                control::pocket_core(&format!("opt {key} {next}"));
                None
            }
        }
    }

    // ---- Controls ----

    /// The Controls page as Android's player shows it too (`controls::ControlsPage`).
    fn controls_page(&self) -> controls::ControlsPage {
        controls::ControlsPage { mapping: self.mapping, targets: self.file.controls.targets.clone(), system: self.system.clone(), browse: self.browse }
    }

    /// Row 0 is the stick, then D-pad as left stick, the Mini V2's buttons in `MENU_ORDER`, then "Hold to toggle" and
    /// "Reset controls" (`controls::ControlsPage::rows`).
    pub fn control_rows(&self) -> Vec<Row> {
        self.controls_page().rows().into_iter().map(|(name, value, desc)| Row { name, value, desc }).collect()
    }

    /// Whether a held Left/Right may step Controls row `sel` again (`controls::ControlsPage::repeats_sideways`).
    pub fn control_repeats_sideways(&self, sel: usize) -> bool {
        self.controls_page().repeats_sideways(sel)
    }

    pub fn control_count(&self) -> usize {
        self.controls_page().count()
    }

    /// The Controls page opens: its first step starts from the layout as it is (`controls::ControlsPage::browse`).
    pub fn controls_opened(&mut self) {
        self.browse = None;
    }

    /// A step on the Controls page (`ControlsPage::step`): kept in the game's settings where it differs from the
    /// default, and sent to pocket-core at once.
    pub fn control_step(&mut self, sel: usize, delta: i32, settings: &mut GameSettings) {
        let prefix = controls::KEY_PREFIX;
        let mut page = self.controls_page();
        let change = page.step(sel, delta);
        self.mapping = page.mapping;
        self.browse = page.browse;
        match change {
            controls::ControlsChange::Set(entries) => {
                for (key, value, default) in entries {
                    if default {
                        settings.values.remove(&format!("{prefix}{key}"));
                    } else {
                        settings.values.insert(format!("{prefix}{key}"), value.clone());
                    }
                    control::pocket_core(&format!("ctl {key} {value}"));
                }
            }
            controls::ControlsChange::Reset => {
                settings.values.retain(|k, _| !k.starts_with(prefix));
                for id in 0..16usize {
                    control::pocket_core(&format!("ctl {} {}", controls::KEYS[id], self.mapping.value_of(id as u8)));
                }
                control::pocket_core(&format!("ctl {} {}", controls::STICK_KEY, on_off(self.mapping.stick_dpad)));
                control::pocket_core(&format!("ctl {} {}", controls::DPAD_STICK_KEY, on_off(self.mapping.dpad_stick)));
                control::pocket_core(&format!("ctl {} {}", controls::HOLD_KEY, self.mapping.hold_value()));
            }
        }
    }

    /// Restore defaults was chosen: every option and button is back to its default.
    pub fn restored(&mut self) {
        for o in &self.file.options {
            self.values.insert(o.key.clone(), self.file.effective_default(o).to_string());
        }
        self.mapping = Mapping::defaults(&self.system);
    }
}

fn on_off(on: bool) -> &'static str {
    if on {
        "on"
    } else {
        "off"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controls::Target;
    use crate::core_options::{FileCategory, FileOption, FileValue};

    fn opt(key: &str, cat: Option<&str>, values: &[&str], default: &str, current: &str) -> FileOption {
        FileOption {
            key: key.into(),
            label: key.to_uppercase(),
            info: format!("about {key}"),
            category: cat.map(String::from),
            values: values.iter().map(|v| FileValue { value: v.to_string(), label: v.to_uppercase() }).collect(),
            default: default.into(),
            current: current.into(),
            ..Default::default()
        }
    }

    fn menu_with(file: CoreOptionsFile, saved: &[(&str, &str)]) -> (EmuMenu, GameSettings) {
        menu_for("gbc", file, saved)
    }

    fn menu_for(system: &str, mut file: CoreOptionsFile, saved: &[(&str, &str)]) -> (EmuMenu, GameSettings) {
        let dir = crate::testutil::TestDir::new("emumenu");
        let rom = if system == "gbc" { PathBuf::from(&file.rom) } else { PathBuf::from(format!("/roms/{system}/g.rom")) };
        file.rom = rom.to_string_lossy().into_owned();
        let mut s = GameSettings::load(&dir, system, &rom);
        for (k, v) in saved {
            s.values.insert(k.to_string(), v.to_string());
        }
        assert!(file.write(&core_options::file_path(&dir, system)));
        let m = EmuMenu::load(&dir, system, &rom, &mut s).expect("snapshot is readable");
        (m, s)
    }

    #[test]
    fn an_n64_game_offers_the_d_pad_as_its_left_stick_and_a_game_boy_does_not() {
        // On a Brick or RG35XX Plus (no sticks) Mario 64 could not walk. The row sits under the stick row.
        let (mut m, mut s) = menu_for("n64", with_controls(), &[]);
        let rows = m.control_rows();
        assert_eq!(rows.len(), m.control_count());
        assert_eq!(rows[1].name, "D-pad as left stick");
        assert_eq!(rows[1].value, if pocket_ui_has_sticks() { "Off" } else { "On" });
        assert_eq!(rows[2].name, "A", "the buttons follow");
        let before = m.mapping.dpad_stick;
        m.control_step(1, 1, &mut s);
        assert_eq!(m.mapping.dpad_stick, !before);
        assert_eq!(s.values["ctl.dpad_stick"], on_off(!before), "a change from the device's default is kept for the game");
        m.control_step(1, 1, &mut s);
        assert!(!s.values.contains_key("ctl.dpad_stick"));
        // A button row still remaps its own button, Hold to toggle and Reset keep working from the end.
        m.control_step(2, 1, &mut s);
        assert!(s.values.contains_key("ctl.a"));
        let last = m.control_count() - 1;
        m.control_step(last, 1, &mut s);
        assert!(s.values.keys().all(|k| !k.starts_with("ctl.")));
        let (gb, _) = menu_with(with_controls(), &[]);
        assert!(gb.control_rows().iter().all(|r| r.name != "D-pad as left stick"));
        assert_eq!(gb.control_rows()[1].name, "A");
    }

    fn pocket_ui_has_sticks() -> bool {
        crate::device::current().has_sticks()
    }

    fn sample() -> CoreOptionsFile {
        CoreOptionsFile {
            core: "Test".into(),
            rom: "/roms/gbc/g.gbc".into(),
            categories: vec![FileCategory { key: "video".into(), label: "Video".into(), info: "Picture.".into() }],
            options: vec![
                opt("pal", Some("video"), &["grey", "green", "blue"], "grey", "grey"),
                opt("loose", None, &["off", "on"], "off", "on"),
                opt("boot", None, &["a", "b"], "a", "a"),
            ],
            controls: controls::ControlsFile::default(),
            retroarch_underlay: Default::default(),
            profile_summary: None,
        }
    }

    /// A held Left/Right on the Emulator page repeats an option with three values or more only: never a category (it
    /// opens a page) nor a two-value option (a switch). The Controls page's rows follow `ControlsPage::repeats_sideways`:
    /// never Reset controls nor the stick switches.
    #[test]
    fn held_sideways_repeats_lists_never_categories_switches_or_reset() {
        let (m, _) = menu_with(sample(), &[]);
        assert!(!m.repeats_sideways(None, 0), "the Video category opens a page");
        assert!(!m.repeats_sideways(None, 1), "loose: off/on is a switch");
        assert!(!m.repeats_sideways(None, 2), "boot: two values");
        assert!(!m.repeats_sideways(None, 3), "past the last line");
        assert!(m.repeats_sideways(Some(0), 0), "pal: three palettes");
        let (n64, _) = menu_for("n64", with_controls(), &[]);
        let last = n64.control_count() - 1;
        assert_eq!(n64.control_rows()[last].name, "Reset controls");
        assert!(!n64.control_repeats_sideways(last), "Reset controls never repeats");
        assert!(!n64.control_repeats_sideways(0), "Left stick as D-pad never repeats");
        assert!(!n64.control_repeats_sideways(1), "D-pad as left stick never repeats");
        assert!(n64.control_repeats_sideways(2), "a button's action walks a list");
        assert!(n64.control_repeats_sideways(last - 1), "Hold to toggle walks a list");
    }

    #[test]
    fn categories_first_then_loose_options_and_category_pages() {
        let (m, _) = menu_with(sample(), &[]);
        assert_eq!(m.entries(None), [Entry::Category(0), Entry::Option(1), Entry::Option(2)]);
        assert_eq!(m.entries(Some(0)), [Entry::Option(0)]);
        let rows = m.rows(None);
        assert_eq!((rows[0].name.as_str(), rows[0].value.as_str(), rows[0].desc.as_str()), ("Video", ">", "Picture."));
        assert_eq!((rows[1].name.as_str(), rows[1].value.as_str()), ("LOOSE", "ON"));
    }

    #[test]
    fn unsaved_changes_from_an_earlier_visit_end_up_in_the_settings() {
        // `loose` runs at "on" (default "off") although nothing was saved; `pal` was saved as green but is back at grey.
        let (_, s) = menu_with(sample(), &[("opt.pal", "green"), ("opt.stale", "x")]);
        assert_eq!(s.values.get("opt.loose").map(String::as_str), Some("on"));
        assert_eq!(s.values.get("opt.pal"), None, "back at the default: nothing to store");
        assert_eq!(s.values.get("opt.stale").map(String::as_str), Some("x"), "unknown keys are left alone");
    }

    #[test]
    fn stepping_cycles_values_and_keeps_only_non_defaults() {
        let (mut m, mut s) = menu_with(sample(), &[]);
        assert_eq!(m.step(Some(0), 0, 1, &mut s), None);
        assert_eq!(s.values["opt.pal"], "green");
        m.step(Some(0), 0, 1, &mut s);
        m.step(Some(0), 0, 1, &mut s);
        assert_eq!(m.rows(Some(0))[0].value, "GREY", "wrapped around to the default");
        assert!(!s.values.contains_key("opt.pal"));
        m.step(Some(0), 0, -1, &mut s);
        assert_eq!(s.values["opt.pal"], "blue", "left wraps the other way");
    }

    #[test]
    fn a_category_opens_with_right_or_ok_only() {
        let (mut m, mut s) = menu_with(sample(), &[]);
        assert_eq!(m.step(None, 0, -1, &mut s), None);
        assert_eq!(m.step(None, 0, 1, &mut s), Some(0));
    }

    #[test]
    fn restart_options_get_a_note() {
        let mut f = sample();
        f.options[2].label = "Use BIOS (Restart)".into();
        let (m, _) = menu_with(f, &[]);
        assert!(m.rows(None)[2].desc.contains("next time the game starts"));
        assert!(!m.rows(None)[1].desc.contains("next time"));
    }

    fn with_controls() -> CoreOptionsFile {
        let mut f = sample();
        f.controls.targets = vec![
            Target { id: 8, label: "A".into() },
            Target { id: 0, label: "B".into() },
            Target { id: 3, label: "Start".into() },
            Target { id: 2, label: "Select".into() },
        ];
        f.controls.mapping = Mapping::defaults("gbc").to_file(vec![]).mapping;
        f.controls.stick_dpad = true;
        f
    }

    #[test]
    fn controls_show_the_consoles_names_and_none_for_buttons_it_lacks() {
        let (m, _) = menu_with(with_controls(), &[]);
        let rows = m.control_rows();
        assert_eq!(rows.len(), m.control_count());
        assert_eq!((rows[0].name.as_str(), rows[0].value.as_str()), ("Left stick as D-pad", "On"));
        assert_eq!((rows[1].name.as_str(), rows[1].value.as_str()), ("A", "A"));
        assert_eq!((rows[3].name.as_str(), rows[3].value.as_str()), ("X", "None"), "a Game Boy has no X");
        assert_eq!(rows[3].desc, "X does nothing in this game.\nAn occupied action swaps with this button's previous action.");
        assert!(rows[1].desc.starts_with("A presses A"));
    }

    #[test]
    fn remapping_a_button_cycles_through_the_described_buttons_and_stores_only_changes() {
        let (mut m, mut s) = menu_with(with_controls(), &[]);
        // Row 3 is X: None → (one right) A.
        m.control_step(3, 1, &mut s);
        assert_eq!(m.control_rows()[3].value, "A");
        assert_eq!(s.values["ctl.x"], "a");
        // Left from A goes back to None. The default is the identity (X presses X), so None is stored.
        m.control_step(3, -1, &mut s);
        assert_eq!(m.control_rows()[3].value, "None");
        assert_eq!(s.values["ctl.x"], "none", "None differs from the default identity, so it is stored");
        // Stepping on from A gave the A button its own A back: browsing one row never leaves another button changed.
        assert_eq!(m.control_rows()[1].value, "A");
        assert!(!s.values.contains_key("ctl.a"), "the A button is back to its default");
        // A one step on chooses B and swaps the former B.
        m.control_step(1, 1, &mut s);
        assert_eq!(m.control_rows()[1].value, "B");
        assert_eq!(m.control_rows()[2].value, "A");
        assert_eq!(s.values["ctl.a"], "b");
        // Reset removes every ctl.* entry.
        let last = m.control_count() - 1;
        m.control_step(last, 1, &mut s);
        assert!(s.values.keys().all(|k| !k.starts_with("ctl.")));
        assert_eq!(m.control_rows()[1].value, "A");
    }

    #[test]
    fn the_stick_toggle_is_stored_only_when_it_differs_from_the_system_default() {
        let (mut m, mut s) = menu_with(with_controls(), &[]);
        m.control_step(0, 1, &mut s);
        assert_eq!(s.values["ctl.stick_dpad"], "off");
        assert_eq!(m.control_rows()[0].value, "Off");
        m.control_step(0, 1, &mut s);
        assert!(!s.values.contains_key("ctl.stick_dpad"));
    }

    #[test]
    fn hold_to_toggle_offers_only_buttons_the_console_has_to_hold_and_is_stored_per_game() {
        let (mut m, mut s) = menu_with(with_controls(), &[]);
        let hold = m.control_count() - 2;
        assert_eq!((m.control_rows()[hold].name.as_str(), m.control_rows()[hold].value.as_str()), ("Hold to toggle", "Off"));
        // A Game Boy has A and B (Start and Select are not held down): Off → A → B → Off.
        m.control_step(hold, 1, &mut s);
        assert_eq!(m.control_rows()[hold].value, "A");
        assert_eq!(s.values["ctl.hold_toggle"], "a");
        m.control_step(hold, 1, &mut s);
        assert_eq!((m.control_rows()[hold].value.as_str(), s.values["ctl.hold_toggle"].as_str()), ("B", "b"));
        m.control_step(hold, 1, &mut s);
        assert_eq!(m.control_rows()[hold].value, "Off");
        assert!(!s.values.contains_key("ctl.hold_toggle"), "Off is the default and is not stored");
        // Left goes the other way round; Reset controls puts it back to Off with the rest.
        m.control_step(hold, -1, &mut s);
        assert_eq!(m.control_rows()[hold].value, "B");
        m.control_step(m.control_count() - 1, 1, &mut s);
        assert_eq!(m.control_rows()[hold].value, "Off");
        assert!(s.values.keys().all(|k| !k.starts_with("ctl.")));
        // A game that is not running: the standard buttons, and its saved choice is shown.
        s.values.insert("ctl.hold_toggle".to_string(), "y".to_string());
        let offline = EmuMenu::offline("snes", &s);
        assert_eq!(offline.control_rows()[offline.control_count() - 2].value, "Y");
    }

    #[test]
    fn hold_toggle_can_be_off_for_one_game_while_the_console_keeps_it_on() {
        let dir = crate::testutil::TestDir::new("hold-settings");
        let state = dir.join("first.pstate");
        std::fs::write(&state, b"existing progress").unwrap();
        let game = Path::new("/roms/gbc/first.gbc");
        let other = Path::new("/roms/gbc/second.gbc");
        let mut settings = GameSettings::load(&dir, "gbc", game);
        let mut menu = EmuMenu::offline("gbc", &settings);
        let hold = menu.control_count() - 2;
        assert_eq!(menu.control_rows()[hold].value, "Off");
        menu.control_step(hold, 1, &mut settings);
        assert!(settings.save_for_console());
        let mut settings = GameSettings::load(&dir, "gbc", game);
        let mut menu = EmuMenu::offline("gbc", &settings);
        assert_ne!(menu.control_rows()[hold].value, "Off", "the console choice survives reopening");
        menu.control_step(hold, -1, &mut settings);
        assert!(settings.save_for_game());
        assert_eq!(EmuMenu::offline("gbc", &GameSettings::load(&dir, "gbc", game)).control_rows()[hold].value, "Off");
        assert_ne!(EmuMenu::offline("gbc", &GameSettings::load(&dir, "gbc", other)).control_rows()[hold].value, "Off");
        assert_eq!(std::fs::read(&state).unwrap(), b"existing progress", "control choices keep saved progress intact");
    }

    #[test]
    fn a_core_without_descriptors_offers_the_standard_buttons() {
        let mut f = with_controls();
        f.controls.targets.clear();
        let (m, _) = menu_with(f, &[]);
        assert_eq!(m.control_rows()[3].value, "X");
    }

    #[test]
    fn restore_defaults_resets_the_screen_state() {
        let (mut m, mut s) = menu_with(with_controls(), &[]);
        m.step(None, 1, 1, &mut s);
        m.control_step(1, 1, &mut s);
        s.restore_defaults();
        m.restored();
        assert_eq!(m.rows(None)[1].value, "OFF");
        assert_eq!(m.control_rows()[1].value, "A");
    }

    #[test]
    fn resetting_a_retroarch_overridden_option_to_core_default_writes_it_explicitly() {
        // Covers every 3D core with a RetroArch underlay (PPSSPP, Flycast, Mupen64Plus-Next):
        // when RetroArch sets an option differently from the core default, resetting it back to
        // the core default in Options -> Emulator must persist `opt.<key> = <core default>` across
        // saves, pause-menu reloads, and restarts. Options without a differing RetroArch value keep
        // deleting the key as before.
        for (system, core, key, values, core_default, ra_value) in [
            ("psp", "PPSSPP", "ppsspp_spline_quality", &["High", "Medium", "Low"][..], "High", "Low"),
            ("dreamcast", "Flycast", "reicast_alpha_sorting", &["per-triangle", "per-strip"][..], "per-triangle", "per-strip"),
            ("n64", "Mupen64Plus-Next", "mupen64plus-ThreadedRenderer", &["False", "True"][..], "False", "True"),
        ] {
            let dir = crate::testutil::TestDir::new(&format!("emumenu-ra-{system}"));
            let rom = PathBuf::from(format!("/roms/{system}/g.rom"));
            let ra_options = vec![
                (key.to_string(), ra_value.to_string()),
                ("untouched_same".to_string(), "on".to_string()),
            ];
            let options = vec![
                opt(key, None, values, core_default, ra_value),
                opt("untouched_same", None, &["on", "off"], "on", "on"),
                opt("core_only", None, &["off", "on"], "off", "off"),
            ];
            let underlay = core_options::retroarch_underlay(&options, &ra_options);
            assert_eq!(underlay.len(), 1, "{core}: only the option where RetroArch differs from default");
            assert_eq!(underlay.get(key).map(String::as_str), Some(ra_value));

            let file = CoreOptionsFile {
                core: core.into(),
                rom: rom.to_string_lossy().into_owned(),
                categories: vec![],
                options,
                controls: controls::ControlsFile::default(),
                retroarch_underlay: underlay.clone(),
                profile_summary: None,
            };
            assert!(file.write(&core_options::file_path(&dir, system)));

            // Opening the pause menu while running at RetroArch's value must not freeze RetroArch's value into settings.
            let mut s = GameSettings::load(&dir, system, &rom);
            let mut m = EmuMenu::load(&dir, system, &rom, &mut s).expect("snapshot");
            let opt_key = format!("{KEY_PREFIX}{key}");
            assert!(!s.values.contains_key(&opt_key), "{core}: opening menu does not pollute saved settings");

            // Step from `ra_value` (last element) + 1 -> wraps to `core_default` (index 0).
            assert_eq!(m.step(None, 0, 1, &mut s), None);
            assert_eq!(m.rows(None)[0].value, core_default.to_uppercase());
            assert_eq!(s.values.get(&opt_key).map(String::as_str), Some(core_default),
                "{core}: core default must be written explicitly so RetroArch's underlay does not return on restart");
            assert!(s.save_for_console());

            // Simulate a restart: load saved settings, apply retroarch_beneath, and open the pause menu again.
            let restarted = GameSettings::load(&dir, system, &rom);
            let saved = core_options::saved_from(&restarted.values);
            let above: Vec<(&str, &str)> = saved.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            let beneath = core_options::retroarch_beneath(&ra_options, &above);
            assert!(beneath.iter().all(|(k, _)| k != key), "{core}: saved explicit default blocks RetroArch on restart");

            // Reopening the pause menu while the game runs at `core_default` must NOT delete `opt.<key>`.
            let mut reopened_file = file.clone();
            reopened_file.options[0].current = core_default.into();
            assert!(reopened_file.write(&core_options::file_path(&dir, system)));
            let mut s2 = GameSettings::load(&dir, system, &rom);
            let mut m2 = EmuMenu::load(&dir, system, &rom, &mut s2).expect("reopened snapshot");
            assert_eq!(s2.values.get(&opt_key).map(String::as_str), Some(core_default),
                "{core}: reopening pause menu keeps explicit core default");

            // Options without a differing RetroArch underlay still delete their key when returned to default.
            m2.step(None, 2, 1, &mut s2);
            assert_eq!(s2.values.get("opt.core_only").map(String::as_str), Some("on"));
            m2.step(None, 2, 1, &mut s2);
            assert!(!s2.values.contains_key("opt.core_only"), "{core}: non-underlay option still clears on default");

            // Stepping back to RetroArch's own value still writes the explicit choice so later RetroArch
            // config changes do not silently alter what the player picked, and reopening keeps it.
            m2.step(None, 0, -1, &mut s2);
            assert_eq!(m2.rows(None)[0].value, ra_value.to_uppercase());
            assert_eq!(s2.values.get(&opt_key).map(String::as_str), Some(ra_value),
                "{core}: explicit choice matching RetroArch stays saved");
            assert!(s2.save_for_console());
            assert!(file.write(&core_options::file_path(&dir, system)));
            let mut s3 = GameSettings::load(&dir, system, &rom);
            let mut m3 = EmuMenu::load(&dir, system, &rom, &mut s3).expect("reopened snapshot with saved ra value");
            assert_eq!(s3.values.get(&opt_key).map(String::as_str), Some(ra_value),
                "{core}: opening pause menu does not erase an explicit saved choice matching RetroArch");

            // Restore defaults resets the menu row to the effective default (what pocket-core reload applies).
            m3.step(None, 0, 1, &mut s3);
            s3.restore_defaults();
            m3.restored();
            assert_eq!(m3.rows(None)[0].value, ra_value.to_uppercase());
            assert_eq!(m3.rows(None)[2].value, "OFF");
        }
    }

    #[test]
    fn console_scope_keeps_explicit_choice_matching_game_profile_while_game_scope_clears_it() {
        use crate::core_options::{OptionDef, OptionLayers, OptionSet};

        let dir = crate::testutil::TestDir::new("emumenu-console-scope-profile");
        let snap_rom = PathBuf::from("/roms/n64/Pokemon Snap (USA).z64");
        let mario_rom = PathBuf::from("/roms/n64/Super Mario 64 (USA).z64");
        let copy_color_key = "mupen64plus-EnableCopyColorToRDRAM";
        let opt_key = format!("{KEY_PREFIX}{copy_color_key}");

        // Resolve Pokemon Snap on Low tier: Layer 3 tier default is "Off", Layer 4 game profile is "Sync".
        let snap_id = crate::game_profiles::RomIdentity {
            game_code: Some("NPFE".into()),
            game_code_base: Some("NPF".into()),
            internal_name: Some("POKEMON SNAP".into()),
            file_stem: "Pokemon Snap (USA)".into(),
            ..Default::default()
        };
        let resolved = crate::game_profiles::resolve(
            "n64",
            "mupen64plus_next",
            &snap_id,
            crate::device_tier::DeviceTier::Low,
            crate::game_profiles::Capabilities::default(),
        );
        let defs = || {
            vec![
                OptionDef {
                    key: copy_color_key.into(),
                    label: "Copy Color".into(),
                    values: ["Off", "Sync", "Async"].iter().map(|v| (v.to_string(), v.to_string())).collect(),
                    default: "Async".into(),
                    visible: true,
                    ..Default::default()
                },
                OptionDef {
                    key: "mupen64plus-EnableCopyAuxToRDRAM".into(),
                    label: "Copy Aux".into(),
                    values: ["False", "True"].iter().map(|v| (v.to_string(), v.to_string())).collect(),
                    default: "False".into(),
                    visible: true,
                    ..Default::default()
                },
            ]
        };

        let build_snapshot = |saved: Vec<(String, String)>, underlay: Vec<(String, String)>| {
            let layers = OptionLayers {
                underlay,
                recommended: resolved.tier_owned_pairs(),
                game_profile: resolved.game_owned_pairs(),
                saved,
            };
            let mut set = OptionSet::with_layers(core_options::curation("mupen64plus_next"), &layers);
            set.declare(vec![], defs());
            let (categories, options) = set.snapshot();
            let retroarch_underlay = set.active_underlay(&options);
            CoreOptionsFile {
                core: "Mupen64Plus-Next".into(),
                rom: snap_rom.to_string_lossy().into_owned(),
                categories,
                options,
                controls: controls::ControlsFile::default(),
                retroarch_underlay,
                profile_summary: resolved.profile.map(|p| p.summary.to_string()),
            }
        };

        // Start with console-level picture settings (Keep for = Every N64 game) and no saved opt.*.
        let mut init_s = GameSettings::load(&dir, "n64", &snap_rom);
        init_s.values.insert("scaling".into(), "aspect".into());
        assert!(init_s.save_for_console());

        let snap_file = build_snapshot(vec![], vec![]);
        let copy_opt = snap_file.options.iter().find(|o| o.key == copy_color_key).unwrap();
        assert_eq!(copy_opt.default, "Sync", "game default is Pokemon Snap's profile");
        assert_eq!(copy_opt.system_default(), "Off", "system default is Low tier Off without Pokemon Snap's profile");
        assert!(snap_file.write(&core_options::file_path(&dir, "n64")));

        // Opening the pause menu in Console scope while Pokemon Snap runs at its automatic profile must NOT freeze Sync into n64.json.
        let mut s = GameSettings::load(&dir, "n64", &snap_rom);
        assert_eq!(s.level, crate::game_settings::Level::Console);
        let mut m = EmuMenu::load(&dir, "n64", &snap_rom, &mut s).expect("snapshot");
        assert!(!s.values.contains_key(&opt_key), "untouched game profile must not pollute console settings on menu open");

        // Under Console scope, stepping Sync -> Async -> Sync explicitly chooses Sync for EVERY N64 game.
        assert_eq!(m.step(None, 0, 1, &mut s), None);
        assert_eq!(s.values.get(&opt_key).map(String::as_str), Some("Async"));
        assert_eq!(m.step(None, 0, -1, &mut s), None);
        assert_eq!(
            s.values.get(&opt_key).map(String::as_str),
            Some("Sync"),
            "explicit Sync in Console scope must stay saved because system default is Off, not Sync",
        );
        assert!(s.save_for_console());

        // Another N64 game without a CopyColor profile inherits Sync from n64.json!
        let mario_settings = GameSettings::load(&dir, "n64", &mario_rom);
        assert_eq!(mario_settings.values.get(&opt_key).map(String::as_str), Some("Sync"));

        // Reopening the pause menu in Pokemon Snap with Sync saved in n64.json must preserve the console override.
        assert!(build_snapshot(core_options::saved_from(&mario_settings.values), vec![])
            .write(&core_options::file_path(&dir, "n64")));
        let mut s2 = GameSettings::load(&dir, "n64", &snap_rom);
        assert_eq!(s2.level, crate::game_settings::Level::Console);
        let mut m2 = EmuMenu::load(&dir, "n64", &snap_rom, &mut s2).expect("reopened snapshot");
        assert_eq!(
            s2.values.get(&opt_key).map(String::as_str),
            Some("Sync"),
            "opening pause menu in Pokemon Snap must not wipe an explicit console-wide Sync override",
        );

        // Choosing the system default ("Off") in Console scope clears the console override cleanly.
        assert_eq!(m2.step(None, 0, -1, &mut s2), None);
        assert_eq!(m2.rows(None)[0].value, "Off");
        assert!(!s2.values.contains_key(&opt_key), "choosing system default Off in Console scope removes console override");

        // In Game scope (Keep for = This game), stepping Off -> Sync compares against Pokemon Snap's effective default ("Sync") and clears opt.*.
        assert!(s2.save_for_game());
        assert_eq!(s2.level, crate::game_settings::Level::Game);
        assert_eq!(m2.step(None, 0, 1, &mut s2), None);
        assert_eq!(m2.rows(None)[0].value, "Sync");
        assert!(!s2.values.contains_key(&opt_key), "Game scope compares against effective_default Sync");
        assert_eq!(m2.step(None, 0, -1, &mut s2), None);
        assert_eq!(s2.values.get(&opt_key).map(String::as_str), Some("Off"), "Game scope stores non-profile choice Off");

        // System-level RetroArch underlay on an option covered only by Layer 4 (EnableCopyAuxToRDRAM: core False,
        // RetroArch True, Pokemon Snap True): picking core default False in Console scope must still persist opt.*.
        let ra_snap = build_snapshot(vec![], vec![("mupen64plus-EnableCopyAuxToRDRAM".into(), "True".into())]);
        let aux_opt = ra_snap.options.iter().find(|o| o.key == "mupen64plus-EnableCopyAuxToRDRAM").unwrap();
        assert!(aux_opt.system_underlay, "system-level RetroArch underlay flagged when Layer 2/3 do not cover key");
        assert!(ra_snap.write(&core_options::file_path(&dir, "n64")));
        let mut s_ra = GameSettings::load(&dir, "n64", &snap_rom);
        assert!(s_ra.save_for_console());
        let mut m_ra = EmuMenu::load(&dir, "n64", &snap_rom, &mut s_ra).expect("ra snapshot");
        assert_eq!(m_ra.step(None, 1, 1, &mut s_ra), None);
        assert_eq!(m_ra.rows(None)[1].value, "False");
        assert_eq!(
            s_ra.values.get("opt.mupen64plus-EnableCopyAuxToRDRAM").map(String::as_str),
            Some("False"),
            "Console scope preserves explicit core default when RetroArch underlay applies to other games",
        );
    }
}
