//! Part of the pocket-ui binary: HOME + START in a game (Options → Shortcuts → Quick quit, `hk_quit`), off unless switched
//! on. It is the pause menu's Quit in one step: the menu opens and its Quit row is chosen, so every rule of that row holds
//! here too (Continue where I quit, Hardcore, a save the card refuses, a RetroArch state still being written, cartridge
//! mode), and what it can't do right away stays on screen as the menu.
//!
//! RetroArch has a quit of its own on the same keys. `ra_hotkeys` takes it away while this shortcut is on, so one press
//! never quits twice. Where that didn't work (no autoconfig for the pad, a config that can't be written) the keys stay
//! RetroArch's for that start. A game in dArkOS's own command keeps RetroArch's quit too: pocket-ui has no quick way to end
//! that one (`handles`).

use pocket_ui::pad::Button;
use pocket_ui::ra_hotkeys::QuitKeys;

use super::{App, MainItem, CONFIRM};

/// The setting's key in a game's or a console's options.
const KEY: &str = "hk_quit";

/// Whether HOME + START is pocket-ui's in a game this emulator plays: in RetroArch only when its own quit on these keys is off
/// (`Running::quit_keys`), never in dArkOS's own command, whose RetroArch keeps it (`ra_hotkeys::darkos_lines`).
fn handles(emulator: &str, quit_keys: QuitKeys) -> bool {
    match emulator {
        "darkos" => false,
        "retroarch" => quit_keys == QuitKeys::PocketUi,
        _ => true,
    }
}

impl App {
    /// `button` went down in a game, on the device `source`. Returns whether the press was ours: START, with HOME down on the
    /// same controller right now. HOME on one controller and START on another are two players' own buttons.
    pub(crate) fn quick_quit_key(&mut self, button: Button, source: usize) -> bool {
        if button != Button::Start || self.menu.is_some() || self.kids_live() || !self.pad.same_controller_holds(source, Button::Mode) {
            return false;
        }
        // Android owns the Home key: its settings have no such shortcut, a migrated file may still name one.
        if pocket_ui::device::android_profile() {
            return false;
        }
        let Some(run) = self.running.as_ref().filter(|r| handles(&r.emulator, r.quit_keys)) else { return false };
        // RetroArch's keys were shared out when it started, with the option as it was then.
        if run.quit_keys != QuitKeys::PocketUi && run.options.open(&self.data_dir, &run.system, &run.path).value_of(KEY) != "on" {
            return false;
        }
        // Not a HOME tap: the release must not open the menu on its own.
        self.home_tap = false;
        self.open_menu();
        let Some(menu) = self.menu.as_mut() else { return true };
        let Some(quit) = menu.items().iter().position(|i| *i == MainItem::Quit) else { return true };
        menu.sel = quit;
        self.menu_input(CONFIRM);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{handles, QuitKeys};

    const ALL: [QuitKeys; 3] = [QuitKeys::RetroArch, QuitKeys::PocketUi, QuitKeys::Nobody];

    #[test]
    fn darkos_own_command_keeps_retroarchs_quit() {
        assert!(ALL.iter().all(|k| !handles("darkos", *k)));
        for emulator in ["pocket-core", "armsx2-sa", "dolphin-emu-sa"] {
            assert!(ALL.iter().all(|k| handles(emulator, *k)), "{emulator}");
        }
    }

    #[test]
    fn retroarch_keeps_the_keys_unless_its_own_quit_is_off() {
        assert_eq!(ALL.map(|k| handles("retroarch", k)), [false, true, false]);
    }
}
