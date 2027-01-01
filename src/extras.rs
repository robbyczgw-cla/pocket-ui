//! What the pause menu's Extras and Shortcuts settings do inside pocket-core: fast-forward, rewind,
//! Over the game (`over_game`: the FPS line, the sensors, Pixel Path's line), the CPU and fan profiles, run-ahead (`run_ahead`), Earlier (`timeline`) and the in-game hotkeys. `options.rs` lists the
//! choices; this turns the chosen values into behaviour.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::android_hotkeys::{self, FfMode, FfTrigger, HotkeyConfig, RwTrigger};
use crate::hotkeys::{Enabled, Hotkeys};
use crate::over_game::Level;
use crate::power::{Fan, Lease, Performance, Power};
use crate::rewind_recorder::Recorder;
use crate::rumble::Strength;

/// Set by pocket-ui for a Kids Mode game (`app_kids`): no HOME shortcut does anything.
pub const NO_SHORTCUTS: &str = "POCKET_CORE_NO_SHORTCUTS";

/// Set by pocket-ui (`"1"`) when a game launches with the TrimUI Brick FN switch already active in Fast-forward mode.
pub const FF_SWITCH_ENV: &str = "POCKET_CORE_FF_SWITCH";

/// Set by pocket-ui for a Easy game (`app_big_shelf`): nothing is drawn over the game and HOME + Y does nothing,
/// whatever Over the game says anywhere. The setting itself is untouched, so another look has it back.
pub const NO_OVER_GAME: &str = "POCKET_CORE_NO_OVER_GAME";

/// Whether this game may draw its FPS line, sensors or Pixel Path's line (`NO_OVER_GAME`).
fn over_game_allowed() -> bool {
    std::env::var_os(NO_OVER_GAME).is_none()
}

/// What the settings ask for, or nothing in a Kids Mode game: applying the game's settings comes through here as well.
fn allowed_shortcuts(wanted: Enabled) -> Enabled {
    shortcuts_for(wanted, std::env::var_os(NO_SHORTCUTS).is_some(), over_game_allowed())
}

/// The shortcuts a game gets from the ones switched on: none in Kids Mode, no HOME + Y in Easy. Also RetroArch's
/// (`ra_hotkeys`), which pocket-ui works out before the start instead of pocket-core's environment.
pub fn allowed_for(wanted: Enabled, kids: bool, easy: bool) -> Enabled {
    shortcuts_for(wanted, kids, !easy)
}

fn shortcuts_for(wanted: Enabled, none: bool, over_game: bool) -> Enabled {
    if none {
        Enabled::none()
    } else {
        Enabled { over_game: wanted.over_game && over_game, ..wanted }
    }
}

/// The level a game starts or changes to: Off where nothing may be drawn over the game.
fn level_for(value: &str, allowed: bool) -> Level {
    if allowed { Level::parse(value) } else { Level::Off }
}

pub use crate::play_speed::{FastForward, MAX_FF_BUDGET_MS, MAX_FF_RUNS};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Settings {
    pub fast_forward: FastForward,
    pub rewind: bool,
    /// Over the game: Off, the FPS line, with the sensors, or Pixel Path's line (`over_game`).
    pub over_game: Level,
    pub rumble: Strength,
    pub performance: Performance,
    pub fan: Fan,
    pub shortcuts: Enabled,
    /// The buttons for fast-forward and rewind (`android_hotkeys`).
    pub speed: HotkeyConfig,
    /// Frames to run ahead (0: off; `run_ahead`).
    pub run_ahead: u32,
    /// Earlier: a state every 5 minutes of play (`timeline`).
    pub timeline: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            fast_forward: FastForward::Times(4),
            rewind: false,
            over_game: Level::Off,
            rumble: Strength::Medium,
            performance: Performance::Auto,
            // Games: fan's start value (`perf_fan::games_fan_default`), as in options.rs.
            fan: Fan::Quiet,
            shortcuts: Enabled::default(),
            speed: HotkeyConfig::default(),
            run_ahead: 0,
            timeline: true,
        }
    }
}

impl Settings {
    /// Missing or unknown values mean the defaults.
    pub fn from_values(values: &BTreeMap<String, String>) -> Self {
        let mut s = Settings::default();
        for (k, v) in values {
            s.set(k, v);
        }
        s
    }

    /// Applies one `key value` pair; false for a key that isn't ours.
    pub fn set(&mut self, key: &str, value: &str) -> bool {
        let on = value == "on";
        match key {
            crate::play_speed::FF_KEY => self.fast_forward = FastForward::parse(value),
            crate::play_speed::REWIND_KEY => self.rewind = on,
            crate::over_game::KEY => self.over_game = level_for(value, over_game_allowed()),
            "rumble" => self.rumble = Strength::parse(value),
            "performance" => self.performance = Performance::parse(value),
            "fan" => self.fan = Fan::parse(value),
            "hk_save" => self.shortcuts.save = on,
            "hk_load" => self.shortcuts.load = on,
            "hk_slot" => self.shortcuts.slot = on,
            android_hotkeys::FF_TRIGGER_KEY => self.speed.ff_trigger = FfTrigger::parse(value),
            android_hotkeys::FF_MODE_KEY => self.speed.ff_mode = FfMode::parse(value),
            android_hotkeys::RW_TRIGGER_KEY => self.speed.rw_trigger = RwTrigger::parse(value),
            "hk_ff" => self.shortcuts.fast_forward = on,
            "hk_rewind" => self.shortcuts.rewind = on,
            crate::over_game::SHORTCUT_KEY => self.shortcuts.over_game = on,
            "hk_shot" => self.shortcuts.screenshot = on,
            "hk_zoom" => self.shortcuts.zoom = on,
            "hk_quit" => self.shortcuts.quick_quit = on,
            // "off", "1", "2"; anything else is off.
            "run_ahead" => self.run_ahead = value.parse::<u32>().unwrap_or(0).min(crate::run_ahead::MAX_FRAMES),
            crate::timeline::KEY => self.timeline = on,
            _ => return false,
        }
        true
    }
}

pub struct Extras {
    pub cfg: Settings,
    pub hotkeys: Arc<Mutex<Hotkeys>>,
    pub power: Power,
    /// Rewind (`rewind_recorder`): pocket-core's frame loop gives it each refresh, and steps back with it.
    pub rewind: Recorder,
    /// Fast-forward was switched on with its shortcut (`HOME + R2` / F-key).
    pub ff_on: bool,
    /// Temporary fast-forward overlay held by a hardware 2-position FN switch (orthogonal to `ff_on`).
    pub ff_switch: bool,
    /// The rewind shortcut over the refreshes (`play_speed::RewindHold`): held before, states stepped back.
    pub rewind_hold: crate::play_speed::RewindHold,
    /// Run-ahead (`run_ahead`): pocket-core's frame loop asks it each refresh.
    pub ahead: crate::run_ahead::RunAhead,
    /// What is drawn over the game now: the setting's level, moved on by HOME + Y until the setting changes.
    pub over_game: Level,
    /// pocket-ui drives the fan (Smooth fan, `fan_curve`): the game's fan choice is written here for it to follow,
    /// and the trips are left alone. None: `power.set_fan`, ROCKNIX's trips, as before.
    pub fan_request: Option<std::path::PathBuf>,
    /// The CPU's lease, from the start or from [`Extras::catch_up`] until [`Extras::let_go`].
    lease: Option<Lease>,
    /// The game before still had the lease at this one's start.
    late: Option<Late>,
}

/// What [`Extras::catch_up`] needs: the lease's file, the notes for `Power::start_after`, and when to look next.
struct Late {
    file: PathBuf,
    others: Vec<PathBuf>,
    next: Instant,
}

/// How often a game that started without the CPU's lease looks for it: one open and one `flock` in a refresh.
const LEASE_AGAIN: Duration = Duration::from_secs(1);

impl Extras {
    pub fn new(values: &BTreeMap<String, String>, power: Power) -> Self {
        Self::new_for_host(values, power, crate::device::baseos_host())
    }

    pub(crate) fn new_for_host(values: &BTreeMap<String, String>, power: Power, is_baseos: bool) -> Self {
        let cfg = Settings::from_values(values);
        let ex = Extras {
            // What is in place before anything is applied: the system's own fan (Auto), so a Quiet game sets it.
            cfg: Settings {
                fan: Fan::Auto,
                ..Settings::default()
            },
            hotkeys: Arc::new(Mutex::new(Hotkeys::new(allowed_shortcuts(cfg.shortcuts)))),
            power,
            rewind: Recorder::default(),
            ff_on: false,
            ff_switch: std::env::var_os(FF_SWITCH_ENV).is_some_and(|v| v == "1"),
            rewind_hold: Default::default(),
            ahead: crate::run_ahead::RunAhead::new(),
            over_game: Level::Off,
            fan_request: crate::fan_curve::request_target(),
            lease: None,
            late: None,
        };
        let mut ex = ex;
        ex.apply_settings_for_host(cfg, is_baseos);
        ex.apply_auto(is_baseos);
        // Always, Auto too: pocket-ui otherwise goes by Games: fan, which this game may have overridden.
        if let Some(p) = &ex.fan_request {
            crate::fan_curve::request(p, ex.cfg.fan);
        }
        ex
    }

    /// Auto is a profile of its own on some systems: applied once at launch, as nothing changed from the default.
    fn apply_auto(&mut self, is_baseos: bool) {
        if self.cfg.performance != Performance::Auto {
            return;
        }
        // On the Brick, Auto selects the steady per-system CPU clock tier.
        #[cfg(feature = "brick")]
        if !is_baseos && crate::device::brick() {
            self.power.set_performance(Performance::Auto);
        }
        if is_baseos {
            if !self.power.has_saved_cpu() {
                self.power.set_performance_baseos(Performance::Auto);
            }
        } else if crate::device::current().model.is_some_and(|m| m.h700_class()) {
            self.power.set_performance(Performance::Auto);
        }
    }

    /// The `lease` this game's start got, kept until [`Extras::let_go`]. None: `power` changes nothing (`Power::start_after`), and
    /// [`Extras::catch_up`] looks for the lease in `file`; `others` as for `Power::start_after`.
    pub fn keep_lease(&mut self, lease: Option<Lease>, file: &Path, others: &[&Path]) {
        self.late = lease.is_none().then(|| Late {
            file: file.to_path_buf(),
            others: others.iter().map(|o| o.to_path_buf()).collect(),
            next: Instant::now() + LEASE_AGAIN,
        });
        self.lease = lease;
    }

    /// Each refresh: a game that started before the one before had put the CPU back takes the lease once it is free, and only then
    /// notes the system's values and gets the profile and fan chosen by now. Nothing to do for any other game.
    pub fn catch_up(&mut self) {
        if self.late.is_some() {
            self.catch_up_for_host(Instant::now(), crate::device::baseos_host());
        }
    }

    fn catch_up_for_host(&mut self, now: Instant, is_baseos: bool) {
        let Some(late) = self.late.as_mut().filter(|l| now >= l.next) else { return };
        late.next = now + LEASE_AGAIN;
        let Some(lease) = Lease::take(&late.file, Duration::ZERO, || false) else { return };
        println!("power: the game before has put the CPU back; this game's settings go in");
        let others = self.late.take().map(|l| l.others).unwrap_or_default();
        self.power.start_after(Some(&lease), &others.iter().map(PathBuf::as_path).collect::<Vec<_>>());
        self.lease = Some(lease);
        match self.cfg.performance {
            Performance::Auto => self.apply_auto(is_baseos),
            mode if is_baseos => {
                self.power.set_performance_baseos(mode);
            }
            mode => {
                self.power.set_performance(mode);
            }
        }
        // With `fan_request` pocket-ui has had the choice all along.
        if self.fan_request.is_none() && self.cfg.fan != Fan::Auto {
            self.power.set_fan(self.cfg.fan);
        }
    }

    /// After `power.restore()`: the next game may note the CPU, and this one changes nothing any more.
    pub fn let_go(&mut self) {
        self.late = None;
        self.power.start_after(None, &[]);
        self.lease = None;
    }

    /// The game waits behind a dark screen (`dark`) or plays again: on the TrimUI Brick the CPU goes to its lowest speed meanwhile and
    /// back to the game's profile after. Elsewhere nothing changes (ROCKNIX suspends, or its own governor rules the dark screen).
    #[cfg(feature = "brick")]
    pub fn dark(&mut self, dark: bool) {
        if crate::device::brick() {
            if dark {
                self.power.set_dark();
            } else {
                self.power.set_performance(self.cfg.performance);
            }
        }
    }

    /// Switches to `new`, doing only what changed.
    pub fn apply_settings(&mut self, new: Settings) {
        self.apply_settings_for_host(new, crate::device::baseos_host());
    }

    pub(crate) fn apply_settings_for_host(&mut self, new: Settings, is_baseos: bool) {
        let old = std::mem::replace(&mut self.cfg, new);
        if new.rumble != old.rumble {
            crate::rumble::set_strength(new.rumble);
        }
        let old_extra = old.rewind || old.run_ahead > 0;
        let new_extra = new.rewind || new.run_ahead > 0;
        if is_baseos {
            if new.performance != old.performance {
                self.power.set_extra_load_flag(new_extra);
                self.power.set_performance_baseos(new.performance);
            } else if new_extra != old_extra {
                self.power.set_extra_load_for_host(new_extra, true);
            }
        } else if new.performance != old.performance {
            self.power.set_performance(new.performance);
        }
        if new.fan != old.fan {
            match &self.fan_request {
                Some(p) => crate::fan_curve::request(p, new.fan),
                None => {
                    self.power.set_fan(new.fan);
                }
            }
        }
        self.rewind.switch(new.rewind);
        {
            let mut keys = self.hotkeys.lock().unwrap();
            keys.enabled = allowed_shortcuts(new.shortcuts);
            keys.speed = new.speed;
        }
        // Toggle's fast-forward ends with what could switch it off: its shortcut or button gone, or Hold chosen.
        let toggles = |s: &Settings| s.shortcuts.fast_forward && s.speed.ff_trigger != FfTrigger::Off;
        if (toggles(&old) && !toggles(&new)) || (old.speed.ff_mode != FfMode::Hold && new.speed.ff_mode == FfMode::Hold) {
            self.ff_on = false;
        }
        self.ahead.configure(new.run_ahead);
        if new.over_game != old.over_game {
            self.over_game = new.over_game;
        }
    }

    /// One `set <key> <value>` from the pause menu.
    pub fn set(&mut self, key: &str, value: &str) {
        self.set_for_host(key, value, crate::device::baseos_host());
    }

    pub(crate) fn set_for_host(&mut self, key: &str, value: &str, is_baseos: bool) {
        let mut next = self.cfg;
        if next.set(key, value) {
            self.apply_settings_for_host(next, is_baseos);
        }
    }

    /// Lines for the exit log: what run-ahead and rewind cost.
    pub fn report(&mut self) {
        let ahead = [self.ahead.report_plain(), self.ahead.report()].into_iter().flatten();
        for line in ahead.chain(self.rewind.report()) {
            println!("{line}");
        }
    }

    /// The speed to run at while fast-forward is on (pad hotkey, its button held in Hold mode, or hardware FN switch).
    /// The hardware FN switch follows the fast-forward shortcut policy (off in Kids Mode or when
    /// fast-forward shortcuts are disabled), while never mutating `ff_on` or saved settings.
    pub fn fast_forward(&self) -> Option<FastForward> {
        let held = {
            let keys = self.hotkeys.lock().unwrap();
            keys.ff_held() || (self.ff_switch && keys.enabled.fast_forward)
        };
        (self.ff_on || held).then_some(self.cfg.fast_forward)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::options::{GameSettings, GROUPS};
    use crate::testutil::TestDir;
    use std::path::Path;

    fn values(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn just_play_draws_nothing_over_the_game_whatever_the_setting_says() {
        for level in Level::ALL {
            assert_eq!(level_for(level.value(), true), level, "other looks keep {}", level.label());
            assert_eq!(level_for(level.value(), false), Level::Off, "Easy: {}", level.label());
        }
        let wanted = Enabled::default();
        assert!(wanted.over_game, "HOME + Y is on by default");
        assert!(shortcuts_for(wanted, false, true).over_game);
        let off = shortcuts_for(wanted, false, false);
        assert!(!off.over_game, "HOME + Y does nothing in Easy");
        assert_eq!(Enabled { over_game: true, ..off }, wanted, "the other shortcuts stay as they are");
        assert_eq!(shortcuts_for(wanted, true, true), Enabled::none());
    }

    #[test]
    fn the_defaults_in_options_rs_are_the_defaults_here() {
        // A fresh install: no settings files at all.
        let dir = TestDir::new("extras-defaults");
        for system in ["gb", "gbc", "gba", "nes", "snes"] {
            let effective = GameSettings::load(&dir, system, Path::new("x.rom")).effective();
            assert_eq!(Settings::from_values(&effective), Settings::default(), "{system}");
        }
    }

    #[test]
    fn every_extras_and_shortcuts_choice_is_understood() {
        // Each choice of each setting of those two groups must change something or be the default.
        for g in GROUPS.iter().filter(|g| g.name == "Speed, rumble, fan" || g.name == "Shortcuts") {
            for s in g.settings {
                let mut seen = Vec::new();
                for c in s.choices {
                    let mut st = Settings::default();
                    assert!(st.set(s.key, c.value), "{} is not handled", s.key);
                    seen.push(st);
                }
                assert!(seen.windows(2).any(|w| w[0] != w[1]), "{}: choices make no difference", s.key);
                let default = &s.choices[s.default];
                let mut st = Settings::default();
                st.set(s.key, default.value);
                assert_eq!(st, Settings::default(), "{}: the listed default is not the real default", s.key);
            }
        }
    }

    #[test]
    fn with_smooth_fan_the_game_tells_pocket_ui_its_fan_and_leaves_the_trips_alone() {
        let f = crate::power::fake::Fake::new("extras-curve");
        let mut ex = Extras::new(&values(&[]), f.power());
        let request = f.0.join("fan.game");
        ex.fan_request = Some(request.clone());
        ex.set("fan", "cool");
        assert_eq!(std::fs::read_to_string(&request).unwrap(), "cool");
        assert_eq!(f.trip(2), "52000", "the trips stay the system's");
        ex.set("fan", "auto");
        assert_eq!(std::fs::read_to_string(&request).unwrap(), "auto");
        // Without pocket-ui driving the fan: ROCKNIX's trips, as before.
        ex.fan_request = None;
        ex.set("fan", "cool");
        assert_eq!(f.trip(2), "40000");
        ex.power.restore();
    }

    #[test]
    fn over_the_game_follows_the_setting_and_home_y_moves_it_on_for_the_session() {
        let dir = TestDir::new("extras-over");
        for l in Level::ALL {
            assert_eq!(Settings::from_values(&values(&[("over_game", l.value())])).over_game, l);
        }
        assert_eq!(Settings::from_values(&values(&[("over_game", "junk")])).over_game, Level::Off);
        let mut ex = Extras::new(&values(&[("over_game", "pixel")]), Power::with_root(dir.to_path_buf(), dir.join("r.json")));
        assert_eq!(ex.over_game, Level::PixelPath);
        ex.over_game = ex.over_game.step(1, true); // HOME + Y with the pause menu's Pixel Path
        assert_eq!(ex.over_game, Level::Off);
        ex.set("rewind", "on");
        assert_eq!(ex.over_game, Level::Off, "another setting leaves the shortcut's choice alone");
        ex.set("over_game", "fps");
        assert_eq!(ex.over_game, Level::Fps, "changing Over the game sets it again");
        ex.set("hk_over", "off");
        assert!(!ex.hotkeys.lock().unwrap().enabled.over_game);
        // Off: nothing at all is wanted, so pocket-core draws nothing, starts no reader and builds no report.
        let ex = Extras::new(&values(&[]), Power::with_root(dir.to_path_buf(), dir.join("r.json")));
        assert_eq!(ex.over_game, Level::Off);
        assert!(!ex.over_game.counter() && !ex.over_game.sensors() && !ex.over_game.strip());
    }

    #[test]
    fn values_parse_and_junk_falls_back() {
        let s = Settings::from_values(&values(&[("ff_speed", "max"), ("rewind", "on"), ("performance", "battery"), ("fan", "cool"), ("hk_save", "off"), ("hk_rewind", "off"), ("hk_shot", "off")]));
        assert_eq!(s.fast_forward, FastForward::Max);
        assert!(s.rewind && s.over_game == Level::Off);
        assert_eq!((s.performance, s.fan), (Performance::Battery, Fan::Cool));
        assert!(!s.shortcuts.save && s.shortcuts.load && !s.shortcuts.rewind);
        assert!(!s.shortcuts.screenshot && Settings::default().shortcuts.screenshot, "on unless switched off");
        assert_eq!(FastForward::parse("8"), FastForward::Times(8));
        for (v, want) in [("off", 0), ("1", 1), ("2", 2), ("3", 2), ("", 0), ("on", 0)] {
            assert_eq!(Settings::from_values(&values(&[("run_ahead", v)])).run_ahead, want, "{v:?}");
        }
        for junk in ["", "0", "1", "99", "fast", "-3"] {
            assert_eq!(FastForward::parse(junk), FastForward::Times(4), "{junk}");
        }
        assert!(!Settings::default().set("scaling", "aspect"), "picture keys belong to video.rs");
    }

    #[test]
    fn set_applies_hotkeys_and_clears_rewind_when_switched_off() {
        let dir = TestDir::new("extras");
        let mut ex = Extras::new(&values(&[("rewind", "on")]), Power::with_root(dir.to_path_buf(), dir.join("r.json")));
        assert!(ex.cfg.rewind);
        ex.rewind.push(&[1, 2, 3, 4]);
        ex.rewind.push(&[1, 2, 3, 5]);
        assert_eq!(ex.rewind.len(), 1);
        ex.set("hk_ff", "off");
        assert!(!ex.hotkeys.lock().unwrap().enabled.fast_forward);
        ex.set("rewind", "off");
        assert!(ex.rewind.is_empty() && ex.rewind.bytes() == 0);
        ex.set("fast_forward_typo", "x"); // ignored
        assert_eq!(ex.fast_forward(), None);
        ex.ff_on = true;
        ex.set("ff_speed", "3");
        assert_eq!(ex.fast_forward(), Some(FastForward::Times(3)));
        // Run-ahead reaches the frame loop's controller; it waits for the core to be looked at.
        ex.set("run_ahead", "2");
        assert_eq!(ex.cfg.run_ahead, 2);
        assert!(ex.ahead.needs_admit());
        ex.set("run_ahead", "off");
        assert!(!ex.ahead.needs_admit());
    }

    /// The pause menu's Fast-forward button and mode reach the running game: a held button fast-forwards, and a
    /// switched-on Toggle doesn't stay behind once Hold is chosen.
    #[test]
    fn a_chosen_fast_forward_button_works_in_the_running_game() {
        use crate::pad::{Button, PadEvent};
        let dir = TestDir::new("ff-button");
        let mut ex = Extras::new(&values(&[("ff_speed", "8")]), Power::with_root(dir.to_path_buf(), dir.join("r.json")));
        let press = |ex: &Extras, pressed| ex.hotkeys.lock().unwrap().feed(&PadEvent::Button { source: 0, button: Button::R2, pressed });
        ex.ff_on = true;
        ex.set("android_ff_key", "r2");
        ex.set("android_ff_mode", "hold");
        assert_eq!(ex.fast_forward(), None);
        press(&ex, true);
        assert_eq!(ex.fast_forward(), Some(FastForward::Times(8)));
        press(&ex, false);
        assert_eq!(ex.fast_forward(), None);
    }

    /// Fast-forward switched off in the pause menu ends a running one, by its shortcut's switch as by its button; a held
    /// rewind ends with its switch too.
    #[test]
    fn switching_a_speed_shortcut_off_ends_what_it_started() {
        use crate::pad::{Button, PadEvent};
        let dir = TestDir::new("ff-off");
        let mut ex = Extras::new(&values(&[("ff_speed", "4")]), Power::with_root(dir.to_path_buf(), dir.join("r.json")));
        for (key, on) in [("hk_ff", "on"), ("android_ff_key", "menu_r2")] {
            ex.ff_on = true;
            ex.set(key, "off");
            assert_eq!(ex.fast_forward(), None, "{key}");
            ex.set(key, on);
            assert_eq!(ex.fast_forward(), None, "{key}: on again waits for a press");
        }
        for button in [Button::Mode, Button::L2] {
            ex.hotkeys.lock().unwrap().feed(&PadEvent::Button { source: 0, button, pressed: true });
        }
        assert!(ex.hotkeys.lock().unwrap().rewind_held());
        ex.set("hk_rewind", "off");
        assert!(!ex.hotkeys.lock().unwrap().rewind_held());
    }

    #[test]
    fn fast_forward_switch_overlays_independently_of_hotkey_and_respects_shortcuts_policy() {
        let dir = TestDir::new("extras-ff-switch");
        let mut ex = Extras::new(&values(&[("ff_speed", "3")]), Power::with_root(dir.to_path_buf(), dir.join("r.json")));
        assert_eq!(ex.fast_forward(), None);

        // Switch alone enables fast-forward and cleanly restores off when released.
        ex.ff_switch = true;
        assert_eq!(ex.fast_forward(), Some(FastForward::Times(3)));
        ex.ff_switch = false;
        assert_eq!(ex.fast_forward(), None);

        // Hotkey ON + switch ON -> releasing switch MUST leave hotkey ON untouched!
        ex.ff_on = true;
        ex.ff_switch = true;
        assert_eq!(ex.fast_forward(), Some(FastForward::Times(3)));
        ex.ff_switch = false;
        assert!(ex.ff_on, "releasing FN switch must not clear hotkey state");
        assert_eq!(ex.fast_forward(), Some(FastForward::Times(3)));

        // Turning hotkey OFF while switch is ON keeps fast-forward active until switch releases.
        ex.ff_switch = true;
        ex.ff_on = false;
        assert_eq!(ex.fast_forward(), Some(FastForward::Times(3)));
        ex.ff_switch = false;
        assert_eq!(ex.fast_forward(), None);

        // Shortcuts disabled (e.g. Options > Shortcuts or Kids Mode) suppress the FN switch overlay without losing its state.
        ex.ff_switch = true;
        ex.set("hk_ff", "off");
        assert_eq!(ex.fast_forward(), None);
        ex.set("hk_ff", "on");
        assert_eq!(ex.fast_forward(), Some(FastForward::Times(3)));
    }

    /// The game before held the CPU's lease for longer than this one's start waits: nothing is written meanwhile, whatever is chosen in
    /// the pause menu, and once it is free the profile and fan chosen by then go in and come back at the end.
    #[test]
    fn a_game_that_started_without_the_lease_gets_its_profile_once_it_is_free() {
        for (chosen, governor, max, fan) in [(None, "performance", "2841600", "52000"), (Some("battery"), "schedutil", "1516800", "40000")] {
            let f = crate::power::fake::Fake::new(&format!("extras-late-{}", chosen.unwrap_or("auto")));
            let gpu = f.0.join("sys/class/devfreq/gpu");
            std::fs::create_dir_all(&gpu).unwrap();
            for (file, value) in [("available_frequencies", "648000000 456000000"), ("min_freq", "600000000"), ("max_freq", "0")] {
                std::fs::write(gpu.join(file), value).unwrap();
            }
            let now = || {
                let floor = std::fs::read_to_string(gpu.join("min_freq")).unwrap();
                (f.cpu("policy7", "scaling_governor"), f.cpu("policy7", "scaling_max_freq"), f.trip(2), floor)
            };
            let (lock, note) = (f.0.join("perf.lock"), f.0.join("restore.json"));
            let other = Lease::take(&lock, Duration::ZERO, || false).unwrap();
            let there = now();
            let mut power = f.power().with_system("n64");
            power.start_after(None, &[]);
            let mut ex = Extras::new_for_host(&values(&[]), power, true);
            ex.fan_request = None;
            ex.keep_lease(None, &lock, &[]);
            let start = Instant::now();
            if let Some(mode) = chosen {
                ex.set_for_host("performance", mode, true);
                ex.set_for_host("fan", "cool", true);
            }
            ex.catch_up_for_host(start + LEASE_AGAIN * 2, true);
            assert!(now() == there && !note.exists(), "{chosen:?}: the CPU is still the other's");
            // The one before puts back what it had changed, and lets go.
            std::fs::write(gpu.join("min_freq"), "456000000").unwrap();
            drop(other);
            ex.catch_up_for_host(start + LEASE_AGAIN * 2, true);
            assert!(!note.exists(), "{chosen:?}: one look a second");
            ex.catch_up_for_host(start + LEASE_AGAIN * 4, true);
            let floor = if chosen.is_some() { "456000000" } else { "648000000" };
            assert_eq!(now(), (governor.into(), max.into(), fan.into(), floor.into()), "{chosen:?}");
            assert!(Lease::take(&lock, Duration::ZERO, || false).is_none(), "{chosen:?}: held while it plays");
            assert!(ex.power.restore());
            ex.let_go();
            assert_eq!(now(), (there.0, there.1, there.2, "456000000".into()), "{chosen:?}: as the system had it");
            assert!(Lease::take(&lock, Duration::ZERO, || false).is_some(), "{chosen:?}: the next game's now");
            ex.set_for_host("performance", "performance", true);
            assert!(!note.exists() && std::fs::read_to_string(gpu.join("min_freq")).unwrap() == "456000000", "{chosen:?}: over");
        }
    }

    #[test]
    fn baseos_extras_hybrid_policy_handles_light_2d_rewind_run_ahead_heavy_battery_and_exit() {
        let make_sysfs = |label: &str| {
            let root = TestDir::new(&format!("extras-baseos-{label}"));
            let cpufreq = root.join("sys/devices/system/cpu/cpufreq");
            let pol = cpufreq.join("policy0");
            std::fs::create_dir_all(&pol).unwrap();
            std::fs::write(pol.join("scaling_governor"), "ondemand\n").unwrap();
            std::fs::write(pol.join("scaling_max_freq"), "1512000\n").unwrap();
            std::fs::write(pol.join("cpuinfo_max_freq"), "1512000\n").unwrap();
            std::fs::write(pol.join("scaling_available_governors"), "ondemand performance\n").unwrap();
            std::fs::write(pol.join("scaling_available_frequencies"), "480000 720000 1008000 1200000 1512000\n").unwrap();
            let od = cpufreq.join("ondemand");
            std::fs::create_dir_all(&od).unwrap();
            std::fs::write(od.join("sampling_rate"), "2000000\n").unwrap();
            std::fs::write(od.join("min_sampling_rate"), "40000\n").unwrap();
            std::fs::write(od.join("up_threshold"), "95\n").unwrap();
            std::fs::write(od.join("io_is_busy"), "0\n").unwrap();
            root
        };
        let gov = |root: &Path| std::fs::read_to_string(root.join("sys/devices/system/cpu/cpufreq/policy0/scaling_governor")).unwrap().trim().to_string();
        let max = |root: &Path| std::fs::read_to_string(root.join("sys/devices/system/cpu/cpufreq/policy0/scaling_max_freq")).unwrap().trim().to_string();

        // 1. Light 2D (GBA / SNES / NES) under Auto stays on dynamic scaling (`ondemand` @ 1512 MHz);
        //    live pause-menu toggles for Rewind and Run-Ahead lift to `performance` and drop back when both are off.
        for sys in ["gba", "snes", "nes"] {
            let root = make_sysfs(&format!("light-{sys}"));
            let mut ex = Extras::new_for_host(&values(&[]), Power::with_root(&root, root.join("r.json")).with_system(sys), true);
            assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("ondemand", "1512000"), "{sys} Auto launch");

            // Pause menu: Rewind ON -> performance; Rewind OFF -> back to ondemand.
            ex.set_for_host("rewind", "on", true);
            assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("performance", "1512000"), "{sys} rewind on");
            ex.set_for_host("rewind", "off", true);
            assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("ondemand", "1512000"), "{sys} rewind off");

            // Pause menu: Run-Ahead 1 -> performance; adding Rewind keeps performance;
            // turning Run-Ahead off while Rewind is still ON keeps performance; turning both off returns to ondemand.
            ex.set_for_host("run_ahead", "1", true);
            assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("performance", "1512000"), "{sys} run_ahead=1");
            ex.set_for_host("rewind", "on", true);
            assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("performance", "1512000"), "{sys} both on");
            ex.set_for_host("run_ahead", "off", true);
            assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("performance", "1512000"), "{sys} rewind still on");
            ex.set_for_host("rewind", "off", true);
            assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("ondemand", "1512000"), "{sys} both off");

            // Switching to Battery caps to 1008 MHz ondemand even if Rewind is enabled while on Battery,
            // and returning to Auto with Rewind still enabled immediately lifts to performance.
            ex.set_for_host("performance", "battery", true);
            assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("ondemand", "1008000"), "{sys} Battery");
            ex.set_for_host("rewind", "on", true);
            assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("ondemand", "1008000"), "{sys} Battery + rewind");
            ex.set_for_host("performance", "auto", true);
            assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("performance", "1512000"), "{sys} Auto + rewind");
            assert!(ex.power.restore());
            assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("ondemand", "1512000"), "{sys} exit restore");
        }

        // 2. Light 2D launching with Rewind OR Run-Ahead already enabled starts straight on `performance`.
        for (label, pair) in [("launch-rewind", ("rewind", "on")), ("launch-runahead", ("run_ahead", "1"))] {
            let root = make_sysfs(label);
            let mut ex = Extras::new_for_host(&values(&[pair]), Power::with_root(&root, root.join("r.json")).with_system("gba"), true);
            assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("performance", "1512000"), "{label}");
            ex.set_for_host(pair.0, "off", true);
            assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("ondemand", "1512000"), "{label} turned off");
            assert!(ex.power.restore());
        }

        // 3. Heavy system (PS1 / N64 / Dreamcast / Arcade) launches on `performance` @ 1512 MHz under Auto,
        //    switches to Battery (`ondemand` @ 1008 MHz), returns to `performance` on Auto, and restores on exit.
        let root = make_sysfs("heavy-psx");
        let mut ex = Extras::new_for_host(&values(&[]), Power::with_root(&root, root.join("r1.json")).with_system("psx"), true);
        assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("performance", "1512000"));
        ex.set_for_host("performance", "battery", true);
        assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("ondemand", "1008000"));
        ex.set_for_host("performance", "auto", true);
        assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("performance", "1512000"));
        assert!(ex.power.restore());
        assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("ondemand", "1512000"));
    }
}
