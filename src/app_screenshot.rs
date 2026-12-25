//! Part of the pocket-ui binary: HOME + A in a game that pocket-core does not host (`pocket_ui::screenshot`).
//!
//! pocket-core takes its own screenshots from the core's frame (`pocket_core.rs`, `App::screenshot`), so this is for
//! RetroArch (whose own screenshot key is off, `ra_hotkeys`: its files would miss the gallery), the standalone emulators
//! (PlayStation 2, GameCube, Wii, 3DS) and PortMaster ports: the game is on screen and pocket-ui is out of sight behind
//! it, so `grim` reads the whole screen. In RetroArch games Options → Shortcuts → Screenshot switches it off.
//! The read, the encode and the write all run on the screenshot thread; the UI thread only hands the request over.
//!
//! There is nothing to draw on: pocket-ui is not in front of these games, so no toast. The answer is a quiet shutter
//! click when Settings > Sounds is on, and the error tick when it did not work (the reason goes to the log).

use std::sync::OnceLock;

use pocket_ui::screenshot::{self, Outcome, Request, Saver, Source, Stamp};
use pocket_ui::ui_sound::{self, Sound};
#[cfg(feature = "brick")]
use pocket_ui::pad::{Button, PadEvent};

use super::App;

/// The thread, started at the first screenshot (None: it could not be started).
static SAVER: OnceLock<Option<Saver>> = OnceLock::new();

/// Whether HOME + A is pocket-ui's in a running game: not pocket-core's (its own frame, its own toast), not an app
/// (PC streaming, a tool), not a dArkOS port game in dArkOS's command (pocket-fb cannot read the screen it has, and its
/// RetroArch takes the shot itself, `ra_hotkeys::prepare_darkos`).
pub(crate) fn applies(emulator: &str) -> bool {
    emulator != "pocket-core" && emulator != pocket_ui::moonlight::EMULATOR && emulator != pocket_ui::tools::EMULATOR && emulator != "darkos"
}

/// Whether HOME + A takes the picture in this game: in RetroArch games as Options → Shortcuts → Screenshot says (as in
/// pocket-core's), never in Kids Mode; elsewhere always (the standalone emulators and ports have no such switch).
pub(crate) fn switched_on(emulator: &str, shot: &str, kids: bool) -> bool {
    emulator != "retroarch" || (shot != "off" && !kids)
}

impl App {
    /// HOME + A went down in a game (the pause menu is not open).
    pub(crate) fn screenshot_key(&mut self) {
        let Some(run) = self.running.as_ref().filter(|r| applies(&r.emulator)) else { return };
        let shot = if run.emulator == "retroarch" { run.options.open(&self.data_dir, &run.system, &run.path).value_of("hk_shot") } else { "on" };
        if !switched_on(&run.emulator, shot, self.kids_live()) {
            return;
        }
        let saver = SAVER.get_or_init(|| {
            let data = self.data_dir.clone();
            Saver::start(screenshot::dir(), move |outcome| {
                let sounds = ui_sound::Config::load(&data);
                match outcome {
                    Outcome::Saved(_) => {
                        ui_sound::play_over_game(Sound::Shutter, sounds);
                    }
                    Outcome::Failed(why) => {
                        eprintln!("{}", why.toast());
                        ui_sound::play_over_game(Sound::Error, sounds);
                    }
                }
            })
            .map_err(|e| eprintln!("screenshot: no thread: {e}"))
            .ok()
        });
        let game = run.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| run.name.clone());
        let req = Request { system: run.system.clone(), game, stamp: Stamp::now(), source: Source::Screen };
        if !saver.as_ref().is_some_and(|s| s.submit(req)) {
            println!("screenshot: busy or no thread, press ignored");
        }
    }
}

/// What the UI's screenshots are filed under (`<screenshots>/pocket-ui/Pocket UI <time>.png`, the gallery lists them like a game's).
#[cfg(feature = "brick")]
const UI_SYSTEM: &str = "pocket-ui";
#[cfg(feature = "brick")]
const UI_NAME: &str = "Pocket UI";

#[cfg(feature = "brick")]
static UI_SAVER: OnceLock<Option<Saver>> = OnceLock::new();

#[cfg(feature = "brick")]
fn ui_screenshot_allowed(kids_on: bool, brick: bool, card_host: bool) -> bool {
    !kids_on && (brick || card_host)
}

/// [`ui_screenshot_allowed`] on this device.
#[cfg(feature = "brick")]
fn ui_screenshot_here(kids_on: bool) -> bool {
    ui_screenshot_allowed(kids_on, pocket_ui::device::brick(), pocket_ui::card_host::here())
}

#[cfg(feature = "brick")]
impl App {
    /// A press while no game runs: true when it was HOME + A and is used up by the screenshot. It comes before the page on
    /// show, where A would start a game or change something. A start on its way keeps its skip, Test buttons shows every
    /// button, and Kids Mode has no key for it: there A does what it does without HOME.
    pub(crate) fn ui_screenshot_press(&mut self, ev: &super::UserEvent) -> bool {
        let super::UserEvent::Pad(PadEvent::Button { button, pressed: true, .. }) = ev else { return false };
        if self.running.is_some() || self.pending_launch.is_some()
            || !self.pad.is_pressed(Button::Mode) || !pocket_ui::button_layout::get().is_printed_a(*button)
            || self.settings_page == Some(super::SettingsPage::TestButtons)
            || self.kids_flow_open() || !ui_screenshot_here(self.kids.cfg.on)
        {
            return false;
        }
        // HOME was half of the combination: letting it go opens nothing.
        self.sys.cancel_home_tap();
        self.start_tap.disarm();
        // A key held before keeps no repeat going under it.
        self.held = None;
        self.ui_screenshot();
        true
    }

    /// The screen as pocket-ui shows it (Brick, BaseOS and PaperPlaneOS cards: nothing else takes it), as `grim` hands it over (the card's
    /// stand-in asks pocket-fb for the window on show), a toast and the shutter when it is in place, or why not.
    fn ui_screenshot(&mut self) {
        let saver = UI_SAVER.get_or_init(|| {
            let (data, proxy) = (self.data_dir.clone(), self.proxy.clone());
            Saver::start(screenshot::dir(), move |outcome| {
                let sounds = ui_sound::Config::load(&data);
                let failed = match outcome {
                    Outcome::Saved(_) => {
                        ui_sound::play_over_game(Sound::Shutter, sounds);
                        None
                    }
                    Outcome::Failed(why) => {
                        eprintln!("{}", why.toast());
                        Some(why.toast())
                    }
                };
                let _ = proxy.send_event(super::UserEvent::UiScreenshot(failed));
            })
            .map_err(|e| eprintln!("screenshot: no thread: {e}"))
            .ok()
        });
        let req = Request { system: UI_SYSTEM.into(), game: UI_NAME.into(), stamp: Stamp::now(), source: Source::Screen };
        if !saver.as_ref().is_some_and(|s| s.submit(req)) {
            println!("screenshot: busy or no thread, press ignored");
        }
    }

    /// The screenshot thread finished one: the toast.
    pub(crate) fn ui_screenshot_done(&mut self, failed: Option<&'static str>) {
        self.toast = Some((failed.unwrap_or("Screenshot saved").to_string(), std::time::Instant::now()));
        self.gallery_refresh("ui screenshot");
        self.request_redraw();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_games_pocket_core_does_not_run_are_ours() {
        assert!(applies("armsx2") && applies("dolphin") && applies("azahar") && applies("portmaster"));
        assert!(!applies("pocket-core"), "its own frame and toast");
        // RetroArch's own screenshot key is off (`ra_hotkeys`): its files would not be in the gallery.
        assert!(applies("retroarch"), "HOME + A in a RetroArch game is pocket-ui's");
        assert!(!applies(pocket_ui::moonlight::EMULATOR) && !applies(pocket_ui::tools::EMULATOR), "apps have no screenshot");
        assert!(!applies("darkos"), "dArkOS's RetroArch takes HOME + A there");
    }

    #[cfg(feature = "brick")]
    #[test]
    fn ui_screenshot_is_enabled_on_brick_and_baseos_outside_kids_mode() {
        assert!(ui_screenshot_allowed(false, true, false));
        assert!(ui_screenshot_allowed(false, false, true));
        assert!(!ui_screenshot_allowed(false, false, false));
        assert!(!ui_screenshot_allowed(true, true, false));
        assert!(!ui_screenshot_allowed(true, false, true));
    }

    #[cfg(all(feature = "brick", target_os = "linux"))]
    #[test]
    fn ui_screenshot_per_host() {
        crate::hosts::check_hosts(|h| {
            assert_eq!(ui_screenshot_here(false), matches!(h, "paperplane" | "baseos" | "brick-card"));
            assert!(!ui_screenshot_here(true), "Kids Mode has no key for it");
        });
    }

    /// Options → Shortcuts → Screenshot off is off in RetroArch games as in pocket-core's; Kids Mode has no shortcuts.
    #[test]
    fn retroarch_games_follow_the_screenshot_switch() {
        assert!(switched_on("retroarch", "on", false));
        assert!(!switched_on("retroarch", "off", false));
        assert!(!switched_on("retroarch", "on", true));
        assert!(switched_on("dolphin", "off", false), "the standalone emulators have no switch");
    }
}
