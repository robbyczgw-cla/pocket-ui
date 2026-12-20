//! Part of the pocket-ui binary: the App's side of `pocket_ui::brick_hw`, the TrimUI Brick's own motor, lights and F keys
//! (docs/TRIMUI-BRICK-HW.md). Settings > Haptics (strength), > LEDs (`app_leds` does the page; this keeps the Battery look current),
//! > F1 button and > F2 button, and what the keys do on the shelf and over a game.

use std::time::{Duration, Instant};

use pocket_ui::brick_hw::{self, FKey, FKeys, Look, SliderOverlay};
use pocket_ui::leds::{self, Job, Mode, LEVELS};
use pocket_ui::pad::Button;

use super::{App, UserEvent};

/// How often the Battery lights look at the battery again (it changes by the minute; a charger plugged in shows within this).
const BATTERY_EVERY: Duration = Duration::from_secs(30);

/// What the App remembers of the Brick's hardware.
pub(crate) struct State {
    pub(crate) keys: FKeys,
    pub(crate) slider: brick_hw::Slider,
    /// Live physical position of the side FN switch (true = down/active). Pure RAM state, never saved.
    pub(crate) slider_active: bool,
    /// Currently applied temporary overlays from the side FN switch. Pure RAM state, never saved.
    pub(crate) slider_overlay: SliderOverlay,
    /// Each light's choices, which light the page shows, and whether the page is the "Each light" level.
    pub(crate) lights: brick_hw::Lights,
    pub(crate) light: usize,
    pub(crate) detail: bool,
    /// The look the Battery lights were last given, and when they look again.
    led_last: Option<Look>,
    led_next: Option<Instant>,
    /// Last `(screen_dark, switch_leds_off)` applied to LED output. None until the first tick,
    /// which writes the active choice once (so Off really clears the firmware's boot breathing).
    led_mask: Option<(bool, bool)>,
    /// Last active LED mode remembered when toggled off via an F-key shortcut.
    led_restore: Option<Mode>,
    /// Last active Night light mode remembered when toggled off via an F-key shortcut.
    night_restore: Option<pocket_ui::night_light::Mode>,
}

impl State {
    /// Toggles `cfg.mode` between Off and the remembered active mode (defaulting to Colour).
    pub(crate) fn toggle_leds_mode(&mut self, cfg: &mut leds::Config) -> bool {
        if cfg.mode == Mode::Off {
            cfg.mode = self.led_restore.filter(|m| *m != Mode::Off).unwrap_or(Mode::Colour);
            true
        } else {
            self.led_restore = Some(cfg.mode);
            cfg.mode = Mode::Off;
            false
        }
    }

    /// Computes a temporary LED output choice without mutating saved light preferences (`saved`
    /// or `self.lights`). When `switch_off` is true, ALL lights (including `Battery` and Custom
    /// battery zones) go completely dark; when released, the exact saved choice returns.
    fn output_choice(&mut self, saved: leds::Config, dark: bool, switch_off: bool) -> Option<leds::Config> {
        let mask = (dark, switch_off);
        if Some(mask) == self.led_mask {
            return None;
        }
        let prev_switch_off = self.led_mask.is_some_and(|(_, s)| s);
        self.led_mask = Some(mask);
        if switch_off {
            return Some(leds::Config { mode: Mode::Off, ..saved });
        }
        if !prev_switch_off && saved.mode == Mode::Battery {
            return None;
        }
        Some(if dark && saved.mode != Mode::Battery && !(saved.mode == Mode::Custom && self.lights.shows_battery()) {
            leds::Config { mode: Mode::Off, ..saved }
        } else {
            saved
        })
    }

    pub(crate) fn load(data_dir: &std::path::Path) -> State {
        // Each light's choices are the Brick's (`Board::each_light`): elsewhere (a Brick Pro, a file from a Brick's backup) the lights
        // follow the page alone, so no saved battery or colour-cycle light keeps a zone lit past Off.
        let each = pocket_ui::brick_profile::board().is_none_or(|b| b.each_light());
        let lights = if each { brick_hw::Lights::load(data_dir) } else { brick_hw::Lights::default() };
        brick_hw::set_lights(lights);
        State {
            keys: FKeys::load(data_dir),
            slider: brick_hw::Slider::load(data_dir),
            slider_active: false,
            slider_overlay: SliderOverlay::default(),
            lights,
            light: 0,
            detail: false,
            led_last: None,
            led_next: None,
            led_mask: None,
            led_restore: None,
            night_restore: None,
        }
    }
}

/// The strength steps of Settings > Haptics, in the order the row goes round them.
const STRENGTH: [&str; 4] = ["Off", "Low", "Medium", "High"];

impl App {
    /// Settings > Haptics on the Brick: Off, Low, Medium, High. A tick shows the new strength.
    pub(crate) fn brick_haptics_step(&mut self, delta: i32) {
        let now = pocket_ui::rumble::menu_step() as i32;
        let next = (now + delta.signum()).rem_euclid(STRENGTH.len() as i32) as u8;
        pocket_ui::rumble::set_menu_step(&self.data_dir, next);
    }

    pub(crate) fn brick_haptics_value(&self, selected: bool) -> String {
        let v = STRENGTH[pocket_ui::rumble::menu_step() as usize % STRENGTH.len()];
        if selected { format!("‹ {v} ›") } else { v.to_string() }
    }

    /// Settings > F1 button / F2 button: the next (or previous) choice, saved at once. pocket-core reads it when the next game starts.
    pub(crate) fn brick_key_step(&mut self, n: u8, delta: i32) {
        let keys = &mut self.brick.keys;
        if n == 1 {
            keys.f1 = keys.f1.next(delta);
        } else {
            keys.f2 = keys.f2.next(delta);
        }
        keys.save(&self.data_dir);
    }

    /// F1 or F2 went down. In-game core actions (Quick save, Quick load, Fast-forward, Rewind, Switch Look,
    /// Screenshot) are handled by pocket-core (`hotkeys`); hardware toggles (LEDs on/off, Night light),
    /// Quick settings, Recent games, Pause menu, and shelf shortcuts (Favourites, Search) are handled here.
    pub(crate) fn brick_fkey(&mut self, b: Button, in_game: bool) {
        let n = if b == Button::F1 { 1 } else { 2 };
        let key = self.brick.keys.of(n);
        match key {
            FKey::Leds => {
                if pocket_ui::brick_profile::board().is_some_and(|b| !b.leds()) {
                    return;
                }
                let on = self.brick.toggle_leds_mode(&mut self.leds);
                self.leds.save(&self.data_dir);
                leds::apply_in_background(Job::Choice(self.leds));
                if !in_game {
                    let msg = if on { "LEDs: On" } else { "LEDs: Off" };
                    self.toast = Some((pocket_ui::i18n::tr(msg).to_string(), Instant::now()));
                    self.toast_over_page = true;
                }
            }
            FKey::NightLight => {
                let mut restore = self.brick.night_restore;
                let on = self.toggle_night_light_shortcut(&mut restore);
                self.brick.night_restore = restore;
                if !in_game {
                    let msg = if on { "Night light: On" } else { "Night light: Off" };
                    self.toast = Some((pocket_ui::i18n::tr(msg).to_string(), Instant::now()));
                    self.toast_over_page = true;
                }
            }
            FKey::QuickSettings => {
                if self.switcher.is_some() || self.kids_live() {
                    return;
                }
                if in_game {
                    if self.menu.is_none() {
                        self.open_menu();
                        if self.menu.is_some() {
                            self.open_quick_settings_over_game();
                        }
                    }
                } else if self.setup.is_none() && self.settings_page.is_none() && !self.sys.power_menu_open() {
                    self.sys.toggle_quick(Instant::now());
                }
            }
            FKey::Pause => {
                if in_game && self.menu.is_none() && self.switcher.is_none() {
                    self.open_menu();
                }
            }
            FKey::Recent => {
                if self.switcher.is_some() {
                    return;
                }
                if in_game {
                    if self.menu.is_none() {
                        self.open_menu();
                        if self.menu.is_some() {
                            self.open_switcher(true, false);
                        }
                    }
                } else if self.settings_page.is_none() && self.setup.is_none() && !self.kids_live() {
                    self.open_switcher(false, false);
                }
            }
            FKey::Favorites => {
                if !in_game && !self.kids_live() && self.shelf_alone() {
                    if self.screen == super::Screen::Favorites {
                        self.screen = super::Screen::Home;
                    } else {
                        self.home_item = Some(pocket_ui::shelf::Item::Favorites);
                        self.screen = super::Screen::Favorites;
                    }
                    self.sel = 0;
                    self.rebuild();
                }
            }
            FKey::Search => {
                if !in_game && !self.kids_live() && self.shelf_alone() {
                    self.open_search();
                }
            }
            FKey::Save
            | FKey::Load
            | FKey::FastForward
            | FKey::Rewind
            | FKey::SwitchLook
            | FKey::Screenshot
            | FKey::Nothing => {}
        }
    }

    /// Starts following the side FN switch state file written by `brick-hw slider-watch` (the
    /// single hardware watcher for `gpio243`). Reads any already-active state at startup so boot
    /// with the switch down activates Night light / LEDs off / Fast-forward immediately.
    pub(crate) fn brick_slider_start(&mut self) {
        if pocket_ui::brick_profile::board().is_some_and(|b| !b.slider()) {
            return;
        }
        let Some(path) = brick_hw::slider_state_path() else { return };
        let initial = brick_hw::read_slider_state(&path);
        if let Some(active) = initial {
            self.brick.slider_active = active;
            self.brick_slider_sync();
        }
        let proxy = std::sync::Mutex::new(self.proxy.clone());
        brick_hw::watch_slider_state(path, initial, move |active| {
            let _ = proxy.lock().unwrap().send_event(UserEvent::BrickSlider(active));
        });
    }

    /// Physical FN switch changed position (delivered from `brick_hw::watch_slider_state`).
    pub(crate) fn brick_slider_event(&mut self, active: bool) {
        if self.brick.slider_active == active {
            return;
        }
        self.brick.slider_active = active;
        self.brick_slider_sync();
    }

    /// Whether a newly launched hosted game should start with Fast-forward FN switch overlay on.
    pub(crate) fn brick_ff_switch_active(&self) -> bool {
        self.brick.slider_overlay.fast_forward && !self.kids_live()
    }

    /// Reconciles live temporary RAM-only overlays with `(slider_mode, slider_active, board, kids)`.
    /// Changing the FN switch function while the switch is active atomically releases the old
    /// overlay and activates the new one without mutating any saved user configuration.
    pub(crate) fn brick_slider_sync(&mut self) {
        let board = pocket_ui::brick_profile::board();
        let has_slider = board.is_none_or(|b| b.slider());
        let has_leds = board.is_none_or(|b| b.leds());
        let next = if has_slider {
            SliderOverlay::resolve(self.brick.slider, self.brick.slider_active, has_leds, self.kids_live())
        } else {
            SliderOverlay::default()
        };
        let prev = self.brick.slider_overlay;
        if prev == next {
            return;
        }
        self.brick.slider_overlay = next;

        if prev.fast_forward != next.fast_forward {
            if self.running.as_ref().is_some_and(|r| r.hosted()) {
                let _ = pocket_ui::control::pocket_core(pocket_ui::core_command::ff_switch_command(next.fast_forward));
            }
        }
        if prev.night_light != next.night_light {
            pocket_ui::night_light::set_override(next.night_light);
        }
        if prev.leds_off != next.leds_off {
            brick_hw::set_led_override_off(next.leds_off);
            self.brick.led_last = None;
            self.brick_leds_tick(Instant::now());
        }
    }

    /// The Battery lights follow the charger and the level: looked at again every half minute, written only when the look changes.
    /// The time of the next look, for the loop's wake-up; None when the lights are not on Battery.
    pub(crate) fn brick_leds_tick(&mut self, now: Instant) -> Option<Instant> {
        if !pocket_ui::brick_profile::board().is_some_and(|b| b.leds()) {
            return None;
        }
        let dark = self.sleep.state() != pocket_ui::sleep::State::Awake;
        let switch_off = self.brick.slider_overlay.leds_off;
        let custom = self.leds.mode == Mode::Custom;
        let lights = self.brick.lights;
        // A dark screen puts the lights out except battery indicators; the FN switch LEDs-off
        // overlay puts ALL lights (including battery indicators and rainbow) completely dark and
        // restores the exact saved choice on release.
        if let Some(choice) = self.brick.output_choice(self.leds, dark, switch_off) {
            if switch_off {
                println!("lights: FN switch blackout, all out (effects, scale and raw picture)");
            } else if dark && custom && lights.shows_battery() {
                println!("lights: the screen is dark, only the battery lights stay on");
                brick_hw::set_lights(lights.battery_only());
            } else if !dark {
                println!("lights: restored saved choice");
                brick_hw::set_lights(lights);
            } else {
                println!("lights: the screen is dark, all out (effects, scale and the raw picture)");
            }
            leds::apply_in_background(Job::Choice(choice));
            // If returning from blackout while a game cover colour is active, re-apply the running game's cover hue.
            if !switch_off && !dark && matches!(self.leds.mode, Mode::Colour | Mode::Custom) && self.leds.hue == leds::Hue::Game {
                if let Some(r) = self.running.as_ref() {
                    self.leds_game_started(&r.system, &r.path);
                }
            }
        }
        // The colour cycle turns while a light is on it, the screen is on, and FN blackout is off.
        brick_hw::set_rainbow(custom && !dark && !switch_off && lights.cycling(), std::path::Path::new("/"));
        let st = &mut self.brick;
        let battery_lights = custom && lights.shows_battery();
        if switch_off || (self.leds.mode != Mode::Battery && !battery_lights) {
            st.led_last = None;
            st.led_next = None;
            return None;
        }
        if let Some(t) = st.led_next.filter(|t| now < *t) {
            return Some(t);
        }
        let sample = pocket_ui::battery::read(&pocket_ui::battery::dir(), 0);
        let look = brick_hw::battery_look(sample.as_ref(), LEVELS[self.leds.level.min(LEVELS.len() - 1)]);
        brick_hw::set_battery_now(Some(look));
        if st.led_last != Some(look) {
            st.led_last = Some(look);
            leds::apply_in_background(Job::Choice(self.leds));
        }
        let next = now + BATTERY_EVERY;
        st.led_next = Some(next);
        Some(next)
    }
}

#[cfg(test)]
mod standby_tests {
    use super::*;

    #[test]
    fn standby_keeps_default_lights_dark_and_restores_the_players_choice() {
        for mode in Mode::BRICK_ALL {
            for battery_zone in [false, true] {
                let dir = tempfile::tempdir().unwrap();
                let mut state = State::load(dir.path());
                if battery_zone { state.lights.zones[0].glow = brick_hw::Glow::Battery; }
                let saved = leds::Config { mode, ..leds::Config::default() };
                let before = state.lights;
                let dark = state.output_choice(saved, true, false);
                if mode == Mode::Battery {
                    assert_eq!(dark, None, "the chosen battery indication stays active");
                } else {
                    let dark = dark.expect("screen-off updates the light output");
                    let expected = if mode == Mode::Custom && battery_zone { mode } else { Mode::Off };
                    assert_eq!(dark.mode, expected, "default and colour lights go dark; chosen Custom battery zones stay active");
                    assert!(state.output_choice(saved, true, false).is_none(), "no repeated output while dark");
                    assert_eq!(state.output_choice(saved, false, false), Some(saved), "wake restores the full saved choice");
                }
                assert_eq!(state.lights, before, "no per-light choice is lost");
            }
        }
    }

    #[test]
    fn fn_switch_leds_off_blacks_out_every_mode_including_battery_and_restores_saved_choice() {
        for mode in Mode::BRICK_ALL {
            for battery_zone in [false, true] {
                let dir = tempfile::tempdir().unwrap();
                let mut state = State::load(dir.path());
                if battery_zone {
                    state.lights.zones[0].glow = brick_hw::Glow::Battery;
                }
                let saved = leds::Config { mode, hue: leds::Hue::Teal, level: 3, ..leds::Config::default() };
                let before_lights = state.lights;
                // Initial awake tick establishes baseline.
                let _ = state.output_choice(saved, false, false);
                // Flipping FN switch to LEDs off forces Mode::Off EVEN for Mode::Battery & Custom battery zones.
                let off = state.output_choice(saved, false, true).expect("FN switch blackout must emit Off");
                assert_eq!(off.mode, Mode::Off, "{mode:?} (battery_zone={battery_zone}) must go completely dark");
                assert!(state.output_choice(saved, false, true).is_none(), "no duplicate writes while held");
                // Releasing FN switch restores the exact saved config & per-light custom choices untouched.
                let restored = state.output_choice(saved, false, false).expect("release must restore saved choice");
                assert_eq!(restored, saved, "exact saved LED mode, hue, and brightness must return");
                assert_eq!(state.lights, before_lights, "per-LED custom zones must never be mutated");
            }
        }
    }

    #[test]
    fn fkey_leds_toggle_remembers_previous_mode_and_defaults_to_colour() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = State::load(dir.path());
        // Starting from Off (default), first toggle enables Colour.
        let mut cfg = leds::Config { mode: Mode::Off, ..Default::default() };
        assert!(state.toggle_leds_mode(&mut cfg));
        assert_eq!(cfg.mode, Mode::Colour);
        // Switching to Battery then toggling Off -> On restores Battery cleanly.
        cfg.mode = Mode::Battery;
        assert!(!state.toggle_leds_mode(&mut cfg));
        assert_eq!(cfg.mode, Mode::Off);
        assert!(state.toggle_leds_mode(&mut cfg));
        assert_eq!(cfg.mode, Mode::Battery);
    }
}
