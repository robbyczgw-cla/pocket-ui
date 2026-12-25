//! Options a core reads only when it starts, changed in the pause menu: the emulator's own (`core_options::needs_restart`), and
//! Options → Picture → Resolution and Widescreen, which are start options underneath. A soft reset (`retro_reset`) doesn't
//! read them again. When the player goes back to the game, pocket-ui ends pocket-core by `quit relaunch` (the exit save,
//! confirmed on the card, or the game stays) and starts the same game again, which goes on from that moment
//! (`app_core_reload`). A new process, so nothing of the old core, its window or its sound stream is left over.
//!
//! Here: which values the running core started with, and whether the menu left it with others. Without a moment to come
//! back to (Hardcore, a core without save states) the options wait for the next start as before.

use std::collections::BTreeMap;

use crate::emu_menu::EmuMenu;
use crate::options::GameSettings;

/// What a changed row says while going back to the game applies it (the line the big emulators' Options use,
/// `emu_settings::Menu::note`).
pub const NOTE: &str = "Applies when you go back to the game: it restarts where you are (a state is saved and loaded).";

/// The Picture rows pocket-core reads only when it starts. Not Mode 7 (another core plays then, whose moments are its own).
const PICTURE_ROWS: [&str; 2] = [crate::render_scale::KEY, crate::dc_widescreen::KEY];

pub fn picture_row(key: &str) -> bool {
    PICTURE_ROWS.contains(&key)
}

/// The start-only options as the menu shows them now.
pub fn values(settings: Option<&GameSettings>, emu: Option<&EmuMenu>) -> BTreeMap<String, String> {
    let picture = settings.into_iter().flat_map(|s| {
        crate::options::GROUPS.iter().flat_map(|g| g.visible(Some(s))).filter(|row| picture_row(row.key)).map(|row| (format!("picture.{}", row.key), s.value_of(row.key).to_string()))
    });
    let core = emu.into_iter().flat_map(|e| e.restart_values()).map(|(k, v)| (format!("core.{k}"), v.to_string()));
    picture.chain(core).collect()
}

/// The start-only options of one run of a game: what it started with, as the pause menu first found them.
#[derive(Default)]
pub struct Started {
    values: BTreeMap<String, String>,
    /// A new start was refused or its moment couldn't be saved: not asked again in this run, the next start applies it.
    refused: bool,
}

impl Started {
    /// The pause menu opened. An option not seen before (a core can show more of them later) joins with the value it has.
    pub fn note(&mut self, now: BTreeMap<String, String>) {
        for (k, v) in now {
            self.values.entry(k).or_insert(v);
        }
    }

    /// Whether the menu shows another value than the game started with. Turned back, nothing is left to apply.
    pub fn changed(&self, now: &BTreeMap<String, String>) -> bool {
        now.iter().any(|(k, v)| self.values.get(k).is_some_and(|started| started != v))
    }

    /// Whether the Picture row `key` differs from the game's start.
    pub fn row_changed(&self, key: &str, settings: &GameSettings) -> bool {
        self.values.get(&format!("picture.{key}")).is_some_and(|started| started != settings.value_of(key))
    }

    pub fn refuse(&mut self) {
        self.refused = true;
    }

    pub fn refused(&self) -> bool {
        self.refused
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn changed_against_the_start_not_against_the_last_visit() {
        let mut s = Started::default();
        s.note(map(&[("core.res", "1x"), ("core.cpu", "fast")]));
        assert!(!s.changed(&map(&[("core.res", "1x"), ("core.cpu", "fast")])));
        assert!(s.changed(&map(&[("core.res", "2x"), ("core.cpu", "fast")])));
        // The menu opens again on the changed value: the running core still has the old one.
        s.note(map(&[("core.res", "2x"), ("core.cpu", "fast")]));
        assert!(s.changed(&map(&[("core.res", "2x"), ("core.cpu", "fast")])));
        assert!(!s.changed(&map(&[("core.res", "1x"), ("core.cpu", "fast")])), "turned back: nothing to apply");
    }

    #[test]
    fn an_option_the_core_shows_later_is_no_change_by_itself() {
        let mut s = Started::default();
        s.note(map(&[("core.res", "1x")]));
        let more = map(&[("core.res", "1x"), ("core.filter", "on")]);
        assert!(!s.changed(&more));
        s.note(more);
        assert!(s.changed(&map(&[("core.filter", "off")])));
    }

    /// The core's own options: only those it says it reads at its start.
    #[test]
    fn values_hold_the_cores_restart_options_and_no_live_one() {
        let dir = crate::testutil::TestDir::new("core-reload");
        let rom = std::path::Path::new("/roms/n64/Game.z64");
        let option = |key: &str, label: &str| crate::core_options::FileOption {
            key: key.into(), label: label.into(), default: "a".into(), current: "a".into(),
            values: ["a", "b"].iter().map(|v| crate::core_options::FileValue { value: v.to_string(), label: v.to_string() }).collect(),
            ..Default::default()
        };
        let file = crate::core_options::CoreOptionsFile {
            core: "stub".into(), rom: rom.to_string_lossy().into_owned(),
            options: vec![option("stub_size", "Internal size (Restart)"), option("stub_live", "Live tint")],
            controls: crate::controls::Mapping::defaults("n64").to_file(Vec::new()),
            ..Default::default()
        };
        assert!(file.write(&crate::core_options::file_path(&dir, "n64")));
        let mut settings = GameSettings::load(&dir, "n64", rom);
        let mut emu = EmuMenu::load(&dir, "n64", rom, &mut settings).expect("the game's own snapshot");
        let core = |v: &BTreeMap<String, String>| v.iter().filter(|(k, _)| k.starts_with("core.")).map(|(k, v)| (k.clone(), v.clone())).collect::<Vec<_>>();
        let mut started = Started::default();
        started.note(values(Some(&settings), Some(&emu)));
        assert_eq!(core(&values(Some(&settings), Some(&emu))), [("core.stub_size".to_string(), "a".to_string())]);
        emu.step(None, 1, 1, &mut settings);
        assert!(!started.changed(&values(Some(&settings), Some(&emu))), "a live option needs no new start");
        emu.step(None, 0, 1, &mut settings);
        assert!(started.changed(&values(Some(&settings), Some(&emu))));
        emu.step(None, 0, 1, &mut settings);
        assert!(!started.changed(&values(Some(&settings), Some(&emu))));
    }

    /// The N64's options say nothing of a restart, and its core reads them only when it starts: a higher internal resolution
    /// showed no change after From the start. Its controller paks are live.
    #[test]
    fn n64_options_count_as_start_options_without_saying_so() {
        use crate::core_options::needs_restart;
        for key in ["mupen64plus-EnableNativeResFactor", "mupen64plus-43screensize", "mupen64plus-cpucore", "mupen64plus-rsp-plugin", "mupen64plus-EnableFBEmulation"] {
            assert!(needs_restart(key, "Native Resolution Factor"), "{key}");
        }
        for (key, label) in [("mupen64plus-pak1", "Player 1 Pak"), ("mupen64plus-astick-deadzone", "Analog Deadzone (percent)"), ("gambatte_mix_frames", "Interframe Blending")] {
            assert!(!needs_restart(key, label), "{key}");
        }
    }

    /// Widescreen is a start option of the Dreamcast; the same row's value means nothing to a console without it.
    #[test]
    fn picture_rows_count_only_where_the_console_has_them() {
        let dir = crate::testutil::TestDir::new("core-reload-picture");
        let mut snes = GameSettings::load(&dir, "snes", std::path::Path::new("x.sfc"));
        snes.values.insert(crate::render_scale::KEY.into(), "2".into());
        snes.values.insert(crate::dc_widescreen::KEY.into(), "hack".into());
        assert!(values(Some(&snes), None).is_empty());
        if crate::dc_widescreen::applies("dreamcast") {
            let mut dc = GameSettings::load(&dir, "dreamcast", std::path::Path::new("x.gdi"));
            let mut started = Started::default();
            started.note(values(Some(&dc), None));
            dc.values.insert(crate::dc_widescreen::KEY.into(), "hack".into());
            assert!(started.changed(&values(Some(&dc), None)));
            assert!(started.row_changed(crate::dc_widescreen::KEY, &dc) && !started.row_changed(crate::render_scale::KEY, &dc));
        }
    }
}
