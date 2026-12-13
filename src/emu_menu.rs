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
        for o in &file.options {
            values.insert(o.key.clone(), o.current.clone());
            let key = format!("{KEY_PREFIX}{}", o.key);
            if let Some(ra) = file.retroarch_underlay.get(&o.key) {
                // Keep any explicit saved choice matching RetroArch, and persist values differing from
                // RetroArch (including the core default), without freezing untouched RetroArch values.
                if o.current != *ra {
                    settings.values.insert(key, o.current.clone());
                }
            } else if o.current != o.default {
                settings.values.insert(key, o.current.clone());
            } else {
                settings.values.remove(&key);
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

    /// Lines of the Emulator page: at the top level the categories, then the options that have none;
    /// inside a category its options.
    pub fn entries(&self, cat: Option<usize>) -> Vec<Entry> {
        core_options::page_entries(&self.file.categories, &self.file.options, cat)
    }

    /// The page's rows (`core_options::page_rows`, the same as Android's player shows).
    pub fn rows(&self, cat: Option<usize>) -> Vec<Row> {
        core_options::page_rows(&self.file.categories, &self.file.options, cat, |o| {
            self.values.get(&o.key).map_or_else(|| self.file.effective_default(o).to_string(), String::clone)
        })
            .into_iter()
            .map(|(name, value, desc)| Row { name, value, desc })
            .collect()
    }

    pub fn category_label(&self, cat: usize) -> Option<String> {
        self.file.categories.get(cat).map(|c| c.label.clone())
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
                let has_underlay = self.file.retroarch_underlay.contains_key(&key);
                let is_default = !has_underlay && next == o.default;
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
        }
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
}
