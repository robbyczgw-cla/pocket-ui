//! The RG DS Plus's lower panel (docs/DUAL-SCREEN.md). Other devices require an explicit testing override.
//!
//! One idea, nothing more: pocket-ui as everywhere on the upper screen, and on the lower one the console deck
//! (`console_deck`, Variant C): the game the shelf rests on, its console on a table and its cartridge, card or disc in
//! front of it, with a strip of where you are. A plays the start there. In a game the lower screen is switched off
//! (battery), except for the systems whose emulator draws on both screens itself (DS, 3DS): those are left to it.
//!
//! **RG DS Plus.** Two 1024x768 panels, both on from boot (ROCKNIX `111-sway-init`), touch on the lower one only.
//! Confirmed on the device (2026-11-05, `rgds-capture/`): DSI-2 above with `backlight1`, DSI-1 below with `backlight0`,
//! the Goodix touch screen on the lower one. All of it is `Panels` (one table, one log line at start, and
//! `POCKETUI_DUAL_PANELS` to correct it on the device without a new build). Touch on the lower panel is dropped while
//! the second screen is on (`app_touch`): it can never tap the shelf above.
//!
//! A second output for tests and the virtual device is opt-in only (`POCKETUI_SECOND_OUTPUT`), so every other handheld
//! keeps its single window.
//!
//! Elsewhere nothing here runs: `find` is None, no second window is made, a single screen is as before.
//! This file has the decisions (which output, lit or not, the sway commands); `app_second_screen` the window.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::display_out::Output;

pub use crate::control::SECOND_APP_ID as APP_ID;

/// Names the second screen's output where there is no add-on or RG DS Plus to find: the virtual device's second
/// headless output (`POCKETUI_SECOND_OUTPUT=HEADLESS-2`, docs/DUAL-SCREEN.md). Wins over `Panels` too.
pub const ENV: &str = "POCKETUI_SECOND_OUTPUT";

/// Corrects `Panels` on the device without a new build, e.g. `top=DSI-1 bottom=DSI-2 top_light=backlight0` (any of
/// the keys of `Panels::set`, separated by spaces or commas).
pub const PANELS_ENV: &str = "POCKETUI_DUAL_PANELS";

/// The window's title. Not one of the words ROCKNIX's sway rules send to the lower panel (`111-sway-init`:
/// `.*(Secondary|\[w2\]|Sub|Bottom|Screen 2|GamePad).*`, for the emulators' second windows): our rules place it.
pub const TITLE: &str = "pocket-ui game info";

/// How long the selection rests before the screen below follows it. Scrolling along the shelf paints nothing there.
pub const FOLLOW_MS: u64 = 180;
/// How long the box shows before the info page (the facts, your play, the save slots) takes its place.
pub const TURN_MS: u64 = 4000;

/// The two panels of a handheld with two screens: what the device must confirm, in one place. On the RG DS Plus the
/// best guesses are `Panels::rg_ds_plus`; `POCKETUI_DUAL_PANELS` changes any of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Panels {
    /// sway's output of the upper panel: the shelf, menus and games.
    pub top: String,
    /// sway's output of the lower panel: the game info, off in games.
    pub bottom: String,
    /// The upper panel's backlight (`/sys/class/backlight/<top_light>`): the brightness row and the screen-off moves it.
    pub top_light: String,
    /// The lower panel's: off with its output, and following the upper one's brightness.
    pub bottom_light: String,
    /// The touch screen's name (evdev). It lies on the lower panel; pocket-ui drops its touches there.
    pub touch: String,
    /// How the touch screen is turned against the lower panel, in degrees (only logged: no touch is used yet).
    pub touch_turn: u16,
}

impl Panels {
    /// ROCKNIX's RG DS Plus, read from its sources and found so on the device (05.11.2026, `rgds-capture/`: the log line
    /// "all found", the shelf placed on DSI-2):
    /// - outputs: `111-sway-init` takes the last connected connector as the main output (`con`, so DSI-2 of DSI-1 and
    ///   DSI-2) and the other as `second_con` (DSI-1), which it powers off for EmulationStation and DraStic powers on.
    ///   So DSI-2 above, DSI-1 below.
    /// - backlights: `rk3568-anbernic-rg-ds-plus.dts` gives dsi0 (DSI-1) `backlight0` and dsi1 (DSI-2) `backlight1`.
    /// - touch: one Goodix GT911 (`touchscreen-size` 1024x768, landscape like the panel), which the RG DS block of
    ///   `111-sway-init` names `1046:911:Goodix_Capacitive_TouchScreen`.
    pub fn rg_ds_plus() -> Panels {
        Panels {
            top: "DSI-2".into(),
            bottom: "DSI-1".into(),
            top_light: "backlight1".into(),
            bottom_light: "backlight0".into(),
            touch: "Goodix Capacitive TouchScreen".into(),
            touch_turn: 0,
        }
    }

    /// One `key=value`. False for an unknown key or a bad value.
    fn set(&mut self, key: &str, value: &str) -> bool {
        let value = value.trim().to_string();
        if key.trim() != "touch" && !value.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) {
            return false;
        }
        match key.trim() {
            "top" => self.top = value,
            "bottom" => self.bottom = value,
            "top_light" => self.top_light = value,
            "bottom_light" => self.bottom_light = value,
            "touch" => self.touch = value.replace('_', " "),
            "touch_turn" => match value.parse() {
                Ok(d @ (0 | 90 | 180 | 270)) => self.touch_turn = d,
                _ => return false,
            },
            _ => return false,
        }
        true
    }

    /// `POCKETUI_DUAL_PANELS`'s changes; the pairs it could not use, for the log.
    pub fn with(mut self, spec: &str) -> (Panels, Vec<String>) {
        let mut bad = Vec::new();
        for pair in spec.split([' ', ',']).filter(|p| !p.is_empty()) {
            if !pair.split_once('=').is_some_and(|(k, v)| !v.trim().is_empty() && self.set(k, v)) {
                bad.push(pair.to_string());
            }
        }
        if self.top == self.bottom || self.top_light == self.bottom_light {
            bad.push("top and bottom must be different outputs and backlights".into());
            return (Panels::rg_ds_plus(), bad);
        }
        (self, bad)
    }

    /// The device's two panels (None: one screen), with `POCKETUI_DUAL_PANELS` applied.
    pub fn of(model: Option<crate::device::Model>, spec: Option<&str>) -> Option<(Panels, Vec<String>)> {
        let base = match model? {
            crate::device::Model::RgDsPlus => Panels::rg_ds_plus(),
            _ => return None,
        };
        Some(base.with(spec.unwrap_or("")))
    }

    /// This device's, read once.
    pub fn current() -> Option<&'static Panels> {
        static PANELS: OnceLock<Option<Panels>> = OnceLock::new();
        PANELS
            .get_or_init(|| {
                // pocket-ui for Android on an RG DS Plus: Android owns both panels.
                if crate::device::android_profile() {
                    return None;
                }
                let spec = std::env::var(PANELS_ENV).ok();
                let (p, bad) = Panels::of(crate::device::current().model, spec.as_deref())?;
                if !bad.is_empty() {
                    eprintln!("second screen: {PANELS_ENV}: can't use {}", bad.join(" "));
                }
                Some(p)
            })
            .as_ref()
    }

    /// The table and what the device has, in one line (at start, `app_second_screen`): what to correct is readable
    /// from it. `outputs` are sway's, `lights` the names in /sys/class/backlight. The touch screen that was opened has
    /// its own line (`touch: <name>`).
    pub fn log_line(&self, outputs: &[Output], lights: &[String]) -> String {
        let has_out = |n: &str| outputs.iter().any(|o| o.name == n);
        let has_light = |n: &str| lights.iter().any(|l| l == n);
        let mut wrong = Vec::new();
        for (what, name, there) in [
            ("top", &self.top, has_out(&self.top)),
            ("bottom", &self.bottom, has_out(&self.bottom)),
            ("top_light", &self.top_light, has_light(&self.top_light)),
            ("bottom_light", &self.bottom_light, has_light(&self.bottom_light)),
        ] {
            if !there {
                wrong.push(format!("{what} {name} not found"));
            }
        }
        let outs: Vec<String> = outputs
            .iter()
            .map(|o| {
                let mode = o.current.as_ref().map_or("no mode".to_string(), |m| format!("{}x{}", m.w, m.h));
                format!("{} {mode}{}", o.name, if o.power { "" } else { " off" })
            })
            .collect();
        format!(
            "second screen: panels top {} (light {}), bottom {} (light {}), touch {:?} turned {}; sway has [{}], backlights [{}]; {}",
            self.top,
            self.top_light,
            self.bottom,
            self.bottom_light,
            self.touch,
            self.touch_turn,
            outs.join(", "),
            lights.join(", "),
            if wrong.is_empty() { "all found".to_string() } else { format!("CHECK: {} (set {PANELS_ENV})", wrong.join("; ")) }
        )
    }
}

#[cfg(test)]
thread_local! {
    static TEST_LINUX_OFFERED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// True on a Linux handheld with two panels (`Panels`, e.g. RG DS Plus) or when a second output is explicitly
/// requested for testing (`ENV`). Always false on single-screen Linux handhelds and on Android.
pub fn linux_offered() -> bool {
    #[cfg(test)]
    if let Some(v) = TEST_LINUX_OFFERED.with(|c| c.get()) {
        return v;
    }
    Panels::current().is_some() || std::env::var_os(ENV).is_some_and(|v| !v.is_empty())
}

/// Runs `f` with a thread-local `linux_offered()` override so parallel tests never race on environment variables.
#[cfg(test)]
pub fn with_linux_offered<T>(offered: bool, f: impl FnOnce() -> T) -> T {
    struct Reset(Option<bool>);
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_LINUX_OFFERED.with(|c| c.set(self.0));
        }
    }
    let prev = TEST_LINUX_OFFERED.with(|c| c.replace(Some(offered)));
    let _reset = Reset(prev);
    f()
}

/// Settings → Screen & sound → Lower screen is there: a handheld with two panels (`Panels`), a second output named for
/// testing (`ENV`), or on Android a second display (`second_display::pick`, while it is there).
pub fn offered() -> bool {
    linux_offered() || crate::device::android_second_display()
}


/// The two outputs, from sway's: (the shelf's, the second screen's). `named` (from `ENV`) names the second screen and
/// the shelf goes on any other; else the panels of a device with two (`Panels`, both outputs there); else the
/// no automatic second screen on other profiles.
pub fn find(outputs: &[Output], named: Option<&str>, panels: Option<&Panels>) -> Option<(String, String)> {
    if named.is_some_and(|n| !n.is_empty() && !n.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))) { return None; }
    let (main, second) = match (named.filter(|n| !n.is_empty()), panels) {
        (Some(n), _) => (outputs.iter().find(|o| o.active && o.name != n)?, outputs.iter().find(|o| o.active && o.name == n)?),
        (None, Some(p)) if p.top != p.bottom => (outputs.iter().find(|o| o.active && o.name == p.top)?, outputs.iter().find(|o| o.active && o.name == p.bottom)?),
        _ => return None,
    };
    [main, second].iter().all(|o| o.name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)))
        .then(|| (main.name.clone(), second.name.clone()))
}

/// The systems whose emulator puts its second picture on the second screen itself (`second_display::emulator_owns_both`).
pub use crate::second_display::emulator_owns_both;

/// What `power` takes for the running game: its system, or `HOSTED` for a game in pocket-core, whose one window is the
/// upper screen's (its DS cores draw both DS screens into it): the lower screen goes off for it like any one-screen game.
pub fn running_key<'a>(system: &'a str, hosted: bool) -> &'a str {
    if hosted { HOSTED } else { system }
}

/// `running_key` of a game in pocket-core.
pub const HOSTED: &str = "pocket-core";

/// What the lower screen shows while browsing the shelf or a game card (`Settings › Screen & sound › Lower screen`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LowerMode {
    /// 3D console desk with cartridge/disc and info strip.
    #[default]
    GameInfo,
    /// The selected game's box in the hand (`box_spin`): a finger turns it to its spine and its back. A system or a row
    /// that is no game shows the console desk.
    GameBox,
    /// Live RetroAchievements progress and trophies for the selected game, falling back to the 3D console desk when none.
    Achievements,
    /// Lower screen switched off outside dual-screen emulators.
    Off,
}

impl LowerMode {
    /// From the settings: the row on (`on`), Achievements (`achievements`) or Game box (`game_box`) chosen; Achievements
    /// wins over a hand-edited file with both.
    pub fn from_flags(on: bool, achievements: bool, game_box: bool) -> LowerMode {
        if !on {
            LowerMode::Off
        } else if achievements {
            LowerMode::Achievements
        } else if game_box {
            LowerMode::GameBox
        } else {
            LowerMode::GameInfo
        }
    }

    /// (on, achievements, game box) for the settings.
    pub fn to_flags(self) -> (bool, bool, bool) {
        match self {
            LowerMode::GameInfo => (true, false, false),
            LowerMode::GameBox => (true, false, true),
            LowerMode::Achievements => (true, true, false),
            LowerMode::Off => (false, false, false),
        }
    }

    /// The row's order: Game info, Game box, Achievements, Off.
    pub fn step(self, forward: bool) -> LowerMode {
        const ORDER: [LowerMode; 4] = [LowerMode::GameInfo, LowerMode::GameBox, LowerMode::Achievements, LowerMode::Off];
        let i = ORDER.iter().position(|m| *m == self).unwrap_or(0);
        ORDER[(i + if forward { 1 } else { ORDER.len() - 1 }) % ORDER.len()]
    }

    pub fn label(self) -> &'static str {
        match self {
            LowerMode::GameInfo => "Game info",
            LowerMode::GameBox => "Game box",
            LowerMode::Achievements => "Achievements",
            LowerMode::Off => "Off",
        }
    }

    pub fn is_on(self) -> bool {
        !matches!(self, LowerMode::Off)
    }
}

/// What the second screen does now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Power {
    /// pocket-ui's window shows the selected game.
    Lit,
    /// Switched off: a game is running that has no use for it, or Settings says Off.
    Off,
    /// Left to the emulator (DS, 3DS): lit, pocket-ui's window off it.
    Emulator,
}

/// `running`: the system of the game that runs now, if any. `on`: Settings → Screen & sound → Lower screen is Game info (and no Kids mode).
pub fn power(running: Option<&str>, on: bool) -> Power {
    match running {
        Some(s) if emulator_owns_both(s) => Power::Emulator,
        Some(_) => Power::Off,
        None if on => Power::Lit,
        None => Power::Off,
    }
}

/// Sleep always wins over menu/Game info and the emulator's two-panel request.
pub fn power_awake(running: Option<&str>, on: bool, awake: bool) -> Power {
    if awake { power(running, on) } else { Power::Off }
}

/// The start below (`app_console_deck`): while the game goes into its console on this screen (`starting`), the screen
/// stays lit for it, then it goes dark or to the DS emulator as `power` says. Sleep still wins.
pub fn power_starting(running: Option<&str>, on: bool, awake: bool, starting: bool) -> Power {
    if starting && awake && running.is_some() { Power::Lit } else { power_awake(running, on, awake) }
}

/// The lower panel's power decision right now:
/// - During a one-screen game (`!emulator_owns_both(s)`), stays `Power::Lit` while `paused` (pause menu open)
///   or while `live_lower` is active (Settings › Screen & sound › While playing showing the live map/guide reader
///   or console desk), as long as Lower screen is `on` (no Kids mode) and the device is `awake`.
/// - Dual-screen emulators (DS, 3DS, DSiWare) always keep `Power::Emulator` while awake.
/// - Sleep (`!awake`) always wins and powers the lower panel off.
pub fn power_now(running: Option<&str>, on: bool, awake: bool, starting: bool, paused: bool, live_lower: bool) -> Power {
    match running {
        Some(s) if !emulator_owns_both(s) && on && awake && (paused || live_lower) => Power::Lit,
        _ => power_starting(running, on, awake, starting),
    }
}

/// Whether returning from a game delegates its eject animation to the lower console deck instead of overlaying a
/// duplicate top-screen console+medium eject over the upper shelf. True whenever a second display/deck is attached
/// (`has_deck`), Settings → Lower screen is on and Kids mode is off (`wanted`), and the device is awake (`awake`).
/// Does not require the lower screen to be `Power::Lit` already: during gameplay it was `Power::Off` or `Power::Emulator`.
pub fn eject_on_deck(has_deck: bool, wanted: bool, awake: bool) -> bool {
    has_deck && wanted && awake
}

/// The rule that puts the second window on its output, fullscreen, as it opens; and nothing focuses it on its own
/// (games open on the focused output, which stays the shelf's). Set before the window is made: a command sent after it
/// can come before sway has the window and finds nothing. Two rules: `fullscreen enable` chained after the move in one
/// rule leaves the window tiled (Debian trixie's sway, headless, 2026-11-04); on a rule of its own it takes.
pub fn rule_cmd(output: &str) -> String {
    format!(r#"for_window [app_id="{APP_ID}"] move container to output {output}; for_window [app_id="{APP_ID}"] fullscreen enable; no_focus [app_id="{APP_ID}"]"#)
}

/// Puts the shelf's window on its output and the focus there, so that games open there too. ROCKNIX's rules name
/// EmulationStation's window, not pocket-ui's, and the shelf could open on the other screen.
pub fn main_cmd(output: &str) -> String {
    format!(r#"{own} move container to output {output}; focus output {output}"#, own = crate::control::OWN_WINDOW)
}

/// The sway commands from `from` to `to`, each sent on its own (a command whose criteria find nothing ends its line).
/// Off powers the output off; the others on. Emulator moves our window to the scratchpad, so the emulator's second
/// window has the screen; back to Lit it comes out of there onto its output. Every change ends with the focus on the
/// shelf's output, where the game opens.
pub fn power_cmds(main: &str, output: &str, from: Power, to: Power) -> Vec<String> {
    let mut cmds = vec![format!("output {output} power {}", if to == Power::Off { "off" } else { "on" })];
    let win = format!(r#"[app_id="{APP_ID}"]"#);
    match (from, to) {
        (_, Power::Emulator) => cmds.push(format!("{win} move scratchpad")),
        (Power::Emulator, _) => {
            // Hide first: retrying a partially accepted transition must not toggle a visible window off again.
            cmds.push(format!("{win} move scratchpad"));
            // Shown on the lower output's workspace, never the shelf's: a window shown over the upper workspace ends its
            // fullscreen, and the shelf stayed tiled after a DS game.
            cmds.push(format!("focus output {output}"));
            cmds.push(format!("{win} scratchpad show, floating disable, fullscreen enable"));
        }
        _ => {}
    }
    cmds.push(format!("focus output {main}"));
    cmds
}

/// `bl_power` for the lower panel's backlight: 0 lit, 4 off (FB_BLANK_POWERDOWN). The panel's own driver may switch it
/// with the output already; writing it as well makes sure the light is off in a game.
pub fn bl_power(p: Power) -> &'static str {
    if p == Power::Off {
        "4"
    } else {
        "0"
    }
}

/// The level `level` of a light whose maximum is `from_max`, on one whose maximum is `to_max` (the lower panel's
/// brightness follows the upper one's).
pub fn same_level(level: u32, from_max: u32, to_max: u32) -> u32 {
    if from_max == 0 {
        return 0;
    }
    ((level as u64 * to_max as u64 + from_max as u64 / 2) / from_max as u64) as u32
}

/// The backlight directory `name` below `root`'s /sys/class/backlight, if it is there.
pub fn light_dir(root: &Path, name: &str) -> Option<PathBuf> {
    let d = root.join("sys/class/backlight").join(name);
    (!name.is_empty() && d.join("brightness").exists()).then_some(d)
}

/// Sets the lower panel's light to `level` of the upper one's maximum `top_max` (brightness row, screen on and off).
pub fn follow_light(root: &Path, level: u32, top_max: u32) {
    let Some(d) = Panels::current().and_then(|p| light_dir(root, &p.bottom_light)) else { return };
    let max = std::fs::read_to_string(d.join("max_brightness")).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(top_max);
    let _ = std::fs::write(d.join("brightness"), same_level(level, top_max, max).to_string());
}

/// Reads sway's outputs on the controller thread: (the
/// shelf's, the second screen's). None without sway or without a second screen. On a device with two panels the
/// table's line is logged once, whatever is found.
#[cfg(target_os = "linux")]
pub fn detect() -> Option<((String, String), bool)> {
    let named = std::env::var(ENV).ok();
    let panels = Panels::current();
    if named.as_deref().is_none_or(str::is_empty) && panels.is_none() {
        return None;
    }
    let json = crate::control::ipc::request(crate::control::ipc::GET_OUTPUTS, "", crate::control::SWAY_TIMEOUT).ok()?;
    let outputs = crate::display_out::parse_outputs(&json);
    static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if let Some(p) = panels.filter(|_| !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed)) {
        let mut lights: Vec<String> = std::fs::read_dir("/sys/class/backlight")
            .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        lights.sort();
        println!("{}", p.log_line(&outputs, &lights));
    }
    let found = find(&outputs, named.as_deref(), panels)?;
    let lower_on = outputs.iter().any(|o| o.name == found.1 && o.power);
    Some((found, lower_on))
}

/// The upper screen's output while two are there (the worker's), and whether the running game's emulator has both
/// (the UI's, `set_game_on_both`): `grim_output`.
static GRIM: std::sync::Mutex<(Option<String>, bool)> = std::sync::Mutex::new((None, false));

/// What a screenshot or the pause menu's picture of the game takes with `grim -o`: the upper screen's output on a
/// handheld with two (the lower one is dark or the deck in a one-screen game), None (the whole layout) with one screen
/// or while the DS emulator plays over both, whose screenshot keeps both DS screens.
pub fn grim_output() -> Option<String> {
    GRIM.lock().ok().and_then(|g| g.0.clone().filter(|_| !g.1))
}

fn note_grim(main: Option<&str>) {
    if let Ok(mut g) = GRIM.lock() { g.0 = main.map(str::to_string); }
}

/// The running game's emulator has both screens (DraStic), from the UI thread as the game starts and ends.
pub fn set_game_on_both(both: bool) {
    if let Ok(mut g) = GRIM.lock() { g.1 = both; }
}

/// A single worker owns detection, window placement and power writes. No older transition can finish after a
/// newer one. A missing output releases the second window; reconnecting creates a fresh one.
pub struct Controller {
    tx: Option<std::sync::mpsc::Sender<Power>>,
    thread: Option<std::thread::JoinHandle<()>>,
    wanted: Option<Power>,
}

impl Controller {
    #[cfg(target_os = "linux")]
    pub fn start(send: impl Fn(Option<(String, String)>) -> bool + Send + 'static) -> Option<Self> {
        if !offered() { return None; }
        let (tx, rx) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new().name("second-screen".into()).spawn(move || {
            let mut outputs: Option<(String, String)> = None;
            let mut wanted = Power::Off;
            let mut applied = None;
            let mut rule_output: Option<String> = None;
            loop {
                let seen = detect();
                // ROCKNIX's own scripts (vertical-check's lowerdeck for RetroArch) can power the lower output on again
                // after pocket-ui switched it off for a game: Off is applied again.
                if applied == Some(Power::Off) && seen.as_ref().is_some_and(|(_, on)| *on) {
                    println!("second screen: the lower output came on by itself, off again");
                    applied = None;
                }
                let mut found = seen.map(|(f, _)| f);
                if found != outputs && found.as_ref().is_some_and(|(main, output)| {
                    if rule_output.as_ref() != Some(output) {
                        if !crate::control::sway_command(&rule_cmd(output)) { return true; }
                        rule_output = Some(output.clone());
                    }
                    !crate::control::sway_command(&main_cmd(main))
                }) { found = None; }
                if found != outputs {
                    // Do not power a disappearing output back on: this can be a suspend modeset. Reconnect
                    // reapplies the latest request, and the launcher handles restoration if the UI ends here.
                    outputs = found;
                    note_grim(outputs.as_ref().map(|(main, _)| main.as_str()));
                    applied = None;
                    if !send(outputs.clone()) { break; }
                }
                if let Some((main, output)) = &outputs {
                    if applied != Some(wanted) {
                        // A failed transition may still have moved the window to or from the scratchpad.
                        // Its previous successful state no longer describes the panel. Treat an unknown
                        // state as hidden so returning to Game info always restores the window explicitly.
                        applied = if apply_power(main, output, applied.unwrap_or(Power::Emulator), wanted) {
                            Some(wanted)
                        } else {
                            None
                        };
                    }
                }
                match rx.recv_timeout(std::time::Duration::from_secs(2)) {
                    Ok(p) => {
                        wanted = p;
                        while let Ok(p) = rx.try_recv() { wanted = p; }
                        note_grim(outputs.as_ref().map(|(main, _)| main.as_str()));
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {},
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
            if let Some((main, output)) = outputs {
                apply_power(&main, &output, applied.unwrap_or(Power::Emulator), Power::Lit);
            }
        }).ok()?;
        Some(Self { tx: Some(tx), thread: Some(thread), wanted: None })
    }

    pub fn set_power(&mut self, power: Power) {
        if self.wanted != Some(power) {
            if let Some(tx) = &self.tx { let _ = tx.send(power); }
            self.wanted = Some(power);
        }
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(thread) = self.thread.take() { let _ = thread.join(); }
    }
}

/// Recovery marker, before either brightness or output writes. Sleep registers it even before output discovery.
pub fn note_restore() -> bool {
    let note = std::env::var_os("POCKETUI_SECOND_RESTORE_FILE").map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp/pocket-ui-second.restore"));
    std::fs::write(note, "restore\n").is_ok()
}

fn apply_power(main: &str, output: &str, from: Power, to: Power) -> bool {
    let mut ok = true;
    // Register cleanup before the first hardware write: the launcher recovers even SIGKILL/abort.
    if Panels::current().is_some() && !note_restore() { return false; }
    for cmd in power_cmds(main, output, from, to) {
        let done = crate::control::sway_command(&cmd);
        println!("second screen: {cmd} ({})", if done { "done" } else { "sway said no" });
        ok &= done;
    }
    if let Some(d) = Panels::current().and_then(|p| light_dir(Path::new("/"), &p.bottom_light)) {
        let done = std::fs::write(d.join("bl_power"), bl_power(to)).is_ok();
        println!("second screen: {} bl_power {} ({})", d.display(), bl_power(to), if done { "done" } else { "can't write" });
        ok &= done;
    }
    ok
}

/// Recover both lights after a UI crash, including one in light sleep. Called by the launcher, after the game
/// has ended, before restarting or handing over to EmulationStation. None of this runs on other profiles.
pub fn recover_panels(root: &Path, panels: &Panels, saved: Option<u32>) -> bool {
    let top = light_dir(root, &panels.top_light);
    let bottom = light_dir(root, &panels.bottom_light);
    // A light that isn't there is not restored: the launcher keeps its note and tries again.
    let mut ok = top.is_some() && bottom.is_some();
    // One wrong/missing table entry must not strand the other panel dark after a crash.
    let read = |p: PathBuf| std::fs::read_to_string(p).ok().and_then(|v| v.trim().parse::<u32>().ok());
    let max = top.as_ref().and_then(|d| read(d.join("max_brightness"))).unwrap_or(255).max(1);
    let level = saved.filter(|v| *v > 0).or_else(|| top.as_ref().and_then(|d| read(d.join("brightness"))).filter(|v| *v > 0)).unwrap_or((max / 2).max(1)).min(max);
    if let Some(top) = top {
        ok &= std::fs::write(top.join("brightness"), level.to_string()).is_ok();
        ok &= std::fs::write(top.join("bl_power"), "0").is_ok();
    }
    if let Some(bottom) = bottom {
        let bottom_max = read(bottom.join("max_brightness")).unwrap_or(max).max(1);
        ok &= std::fs::write(bottom.join("brightness"), same_level(level, max, bottom_max).to_string()).is_ok();
        ok &= std::fs::write(bottom.join("bl_power"), "0").is_ok();
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display_out::Mode;

    fn out(name: &str, make: &str) -> Output {
        Output { name: name.into(), make: make.into(), model: String::new(), active: true, power: true, current: None, modes: vec![] }
    }

    #[test]
    fn a_single_screen_has_no_second_screen() {
        assert_eq!(find(&[out("DSI-1", "")], None, None), None);
        // A TV on USB-C is display out (`display_out`), not a second screen.
        assert_eq!(find(&[out("DSI-1", ""), out("DP-1", "Samsung")], None, None), None);
    }

    #[test]
    fn existing_devices_do_not_auto_activate_the_prototype() {
        let found = find(&[out("DP-1", "Lontium Semiconductor"), out("DSI-1", "")], None, None);
        assert_eq!(found, None, "even a Retroid add-on needs explicit opt-in on this branch");
    }

    #[test]
    fn a_named_output_wins_only_when_it_is_there() {
        let outs = [out("HEADLESS-1", ""), out("HEADLESS-2", "")];
        assert_eq!(find(&outs, Some("HEADLESS-2"), None), Some(("HEADLESS-1".into(), "HEADLESS-2".into())));
        assert_eq!(find(&outs, Some("HEADLESS-3"), None), None);
        // Over the RG DS Plus's table too: the virtual device names its outputs itself.
        assert_eq!(find(&outs, Some("HEADLESS-2"), Some(&Panels::rg_ds_plus())), Some(("HEADLESS-1".into(), "HEADLESS-2".into())));
    }

    /// The RG DS Plus: the table's outputs, in its order whatever order sway lists them in; nothing when one is missing
    /// (the log line says which).
    #[test]
    fn the_rg_ds_plus_puts_the_shelf_on_its_upper_panel() {
        let p = Panels::rg_ds_plus();
        let both = [out("DSI-1", ""), out("DSI-2", "")];
        assert_eq!(find(&both, None, Some(&p)), Some(("DSI-2".into(), "DSI-1".into())));
        assert_eq!(find(&[out("DSI-2", "")], None, Some(&p)), None);
        let (swapped, bad) = p.clone().with("top=DSI-1 bottom=DSI-2");
        assert!(bad.is_empty());
        assert_eq!(find(&both, None, Some(&swapped)), Some(("DSI-1".into(), "DSI-2".into())));
    }

    #[test]
    fn the_table_is_the_rg_ds_plus_alone_and_the_env_corrects_it() {
        use crate::device::Model;
        for model in [Some(Model::MiniV2), Some(Model::Odin2Mini), Some(Model::RgRotate), Some(Model::Rg556), crate::device::from_override("rg35xx-plus").model] {
            assert_eq!(Panels::of(model, Some("top=DSI-1 bottom=DSI-2")), None,
                "an override must not activate dual-panel hardware writes on an existing profile: {model:?}");
        }
        assert_eq!(Panels::of(None, Some("top=DSI-1")), None);
        let (p, bad) = Panels::of(Some(Model::RgDsPlus), Some("top_light=backlight0,bottom_light=backlight1 touch=Goodix_X touch_turn=90 nope=1 touch_turn=45 top=")).unwrap();
        assert_eq!((p.top.as_str(), p.bottom.as_str()), ("DSI-2", "DSI-1"));
        assert_eq!((p.top_light.as_str(), p.bottom_light.as_str(), p.touch.as_str(), p.touch_turn), ("backlight0", "backlight1", "Goodix X", 90));
        assert_eq!(bad, ["nope=1", "touch_turn=45", "top="]);
    }

    #[test]
    fn the_log_line_names_what_the_device_must_correct() {
        let p = Panels::rg_ds_plus();
        let mut a = out("DSI-1", "");
        a.current = Some(Mode { w: 1024, h: 768, mhz: 60000 });
        a.power = false;
        let lights = vec!["backlight0".to_string(), "backlight1".to_string()];
        let line = p.log_line(&[a.clone(), out("DSI-2", "")], &lights);
        assert!(line.contains("top DSI-2 (light backlight1), bottom DSI-1 (light backlight0)"), "{line}");
        assert!(line.contains("sway has [DSI-1 1024x768 off, DSI-2 no mode]") && line.ends_with("all found"), "{line}");
        let line = p.log_line(&[a], &["panel".to_string()]);
        assert!(line.contains("CHECK: top DSI-2 not found; top_light backlight1 not found; bottom_light backlight0 not found (set POCKETUI_DUAL_PANELS)"), "{line}");
    }

    #[test]
    fn games_switch_it_off_but_ds_and_3ds_keep_it() {
        // DSiWare too; a DS game in pocket-core (one window, the upper screen) leaves it off.
        assert_eq!(power(Some(running_key("ndsiware", false)), true), Power::Emulator);
        assert_eq!(power(Some(running_key("nds", true)), true), Power::Off);
        assert_eq!(running_key("snes", false), "snes");
        assert_eq!(power(None, true), Power::Lit);
        assert_eq!(power(None, false), Power::Off, "Settings: Off");
        assert_eq!(power(Some("snes"), true), Power::Off);
        assert_eq!(power(Some("nds"), true), Power::Emulator);
        assert_eq!(power(Some("nds"), false), Power::Emulator, "a DS game needs both screens whatever the setting");
        assert_eq!(power(Some("3ds"), true), Power::Emulator);
        assert_eq!((bl_power(Power::Off), bl_power(Power::Lit), bl_power(Power::Emulator)), ("4", "0", "0"));
    }

    #[test]
    fn the_power_commands_hand_the_screen_to_the_emulator_and_back() {
        let w = r#"[app_id="pocket-ui-second"]"#;
        assert_eq!(power_cmds("DSI-2", "DSI-1", Power::Lit, Power::Off), ["output DSI-1 power off", "focus output DSI-2"]);
        assert_eq!(power_cmds("DSI-2", "DSI-1", Power::Off, Power::Lit), ["output DSI-1 power on", "focus output DSI-2"]);
        assert_eq!(power_cmds("DSI-2", "DSI-1", Power::Lit, Power::Emulator), ["output DSI-1 power on".to_string(), format!("{w} move scratchpad"), "focus output DSI-2".into()]);
        assert_eq!(
            power_cmds("DSI-2", "DSI-1", Power::Emulator, Power::Lit),
            ["output DSI-1 power on".to_string(), format!("{w} move scratchpad"), "focus output DSI-1".into(), format!("{w} scratchpad show, floating disable, fullscreen enable"), "focus output DSI-2".into()]
        );
    }

    #[test]
    fn the_second_window_goes_to_its_output_as_it_opens() {
        assert_eq!(
            rule_cmd("DSI-1"),
            r#"for_window [app_id="pocket-ui-second"] move container to output DSI-1; for_window [app_id="pocket-ui-second"] fullscreen enable; no_focus [app_id="pocket-ui-second"]"#
        );
        assert_eq!(main_cmd("DSI-2"), format!("{} move container to output DSI-2; focus output DSI-2", crate::control::OWN_WINDOW));
    }

    /// ROCKNIX's rule for the emulators' second windows must not catch ours (it would move and power it on its own).
    #[test]
    fn the_title_is_none_of_rocknixs_second_window_words() {
        for word in ["Secondary", "[w2]", "Sub", "Bottom", "Screen 2", "GamePad"] {
            assert!(!TITLE.contains(word), "{word}");
        }
    }

    #[test]
    fn the_lower_light_follows_the_upper_ones_level() {
        assert_eq!(same_level(128, 255, 255), 128);
        assert_eq!(same_level(255, 255, 1023), 1023);
        assert_eq!(same_level(51, 255, 100), 20);
        assert_eq!(same_level(5, 0, 100), 0);
    }
    #[test]
    fn sleep_keeps_both_menu_and_ds_requests_dark() {
        for running in [None, Some("snes"), Some("nds")] {
            for on in [false, true] { assert_eq!(power_awake(running, on, false), Power::Off); }
        }
        assert_eq!(power_awake(None, true, true), Power::Lit);
        assert_eq!(power_awake(Some("nds"), false, true), Power::Emulator);
    }

    /// A game started: the screen below stays lit while its cartridge goes in, then goes dark (or to the DS emulator);
    /// the player waits for none of it, and a lid closed meanwhile darkens it at once.
    #[test]
    fn the_start_below_keeps_the_screen_lit_only_while_it_plays() {
        assert_eq!(power_starting(Some("snes"), true, true, true), Power::Lit);
        assert_eq!(power_starting(Some("snes"), true, true, false), Power::Off);
        assert_eq!(power_starting(Some("nds"), true, true, false), Power::Emulator);
        assert_eq!(power_starting(Some("snes"), true, false, true), Power::Off, "asleep: dark whatever plays");
        assert_eq!(power_starting(None, false, true, true), Power::Off, "the game ended early: as Settings says");
    }

    /// HOME in a one-screen game: the screen below comes on with the pause menu above and goes dark again with it; a DS
    /// game's emulator keeps it, Off / Kids mode and a closed lid keep it dark. With `live_lower` enabled (While playing
    /// active with live guide content or Console desk), one-screen games keep the lower panel lit while playing too.
    #[test]
    fn the_pause_menu_lights_the_screen_below_for_one_screen_games() {
        for game in ["snes", HOSTED, "psx"] {
            assert_eq!(power_now(Some(game), true, true, false, true, false), Power::Lit, "{game}: paused");
            assert_eq!(power_now(Some(game), true, true, false, false, false), Power::Off, "{game}: playing");
            assert_eq!(power_now(Some(game), true, true, false, false, true), Power::Lit, "{game}: live lower reader");
            assert_eq!(power_now(Some(game), false, true, false, true, true), Power::Off, "{game}: Lower screen Off");
            assert_eq!(power_now(Some(game), true, false, false, true, true), Power::Off, "{game}: asleep");
        }
        assert_eq!(power_now(Some("nds"), true, true, false, true, true), Power::Emulator, "DraStic keeps its lower screen");
        assert_eq!(power_now(Some("3ds"), true, true, false, false, true), Power::Emulator, "3DS keeps both screens");
        assert_eq!(power_now(None, true, true, false, true, false), Power::Lit, "no game: as Settings says");
        assert_eq!(power_now(None, false, true, false, false, true), Power::Off);
    }

    /// Every one-screen handheld: no panel table, so no second-screen thread, output query, window, power write or
    /// touch routing (`Controller::start` and `detect` need `offered`), and two outputs found on such a device (a TV
    /// through USB-C beside the panel) never make one; only the RG DS Plus has two.
    #[test]
    fn one_screen_handhelds_never_get_a_second_screen() {
        use crate::device::{Model, H700_BOARDS, RK3326_BOARDS, RK3566_BOARDS};
        let models: Vec<Model> = [Model::PocketClassic, Model::MiniV2, Model::MiniV1, Model::Pocket5, Model::Flip2, Model::Pocket6,
            Model::Nova, Model::Odin2, Model::Odin2Mini, Model::Odin2Portal, Model::RgRotate, Model::Rg556, Model::RgVitaPro]
            .into_iter()
            .chain(H700_BOARDS.iter().map(Model::H700))
            .chain(RK3566_BOARDS.iter().map(Model::Rk3566))
            .chain(RK3326_BOARDS.iter().map(Model::Rk3326))
            .collect();
        let outputs = [out("DSI-1", ""), out("DSI-2", ""), out("HDMI-A-1", "")];
        for m in models {
            assert!(!m.two_screens(), "{m:?}");
            assert!(Panels::of(Some(m), None).is_none(), "{m:?}: a panel table");
            assert!(Panels::of(Some(m), Some("top=DSI-2 bottom=DSI-1")).is_none(), "{m:?}: POCKETUI_DUAL_PANELS alone makes no second screen");
            assert_eq!(find(&outputs, None, Panels::of(Some(m), None).map(|p| p.0).as_ref()), None, "{m:?}: a second screen found");
        }
        assert!(Panels::of(None, None).is_none(), "an unknown device has one screen");
        assert!(Panels::of(Some(Model::RgDsPlus), None).is_some());
        // Nothing noted: a screenshot takes the whole screen, as before (`grim_output`).
        note_grim(None);
        set_game_on_both(false);
        assert_eq!(grim_output(), None);
        note_grim(Some("DSI-2"));
        assert_eq!(grim_output().as_deref(), Some("DSI-2"));
        set_game_on_both(true);
        assert_eq!(grim_output(), None, "DS over both screens: both in the screenshot");
        set_game_on_both(false);
        note_grim(None);
    }

    #[test]
    fn a_disabled_or_missing_panel_is_not_a_second_screen() {
        let p = Panels::rg_ds_plus();
        let mut bottom = out(&p.bottom, "");
        bottom.active = false;
        assert_eq!(find(&[out(&p.top, ""), bottom], None, Some(&p)), None);
        let (bad, errors) = p.with("top=DSI-1 bottom=DSI-1");
        assert!(!errors.is_empty());
        assert_ne!(bad.top, bad.bottom, "a bad override must never power off the upper screen");
        let (_, errors) = bad.with("bottom_light=../../backlight1 top=DSI-2;power");
        assert_eq!(errors.len(), 2);
    }

    #[test]
    fn a_crash_in_a_game_or_sleep_restores_both_lights() {
        let root = tempfile::tempdir().unwrap();
        let panels = Panels::rg_ds_plus();
        for (light, max) in [(&panels.top_light, 255), (&panels.bottom_light, 1023)] {
            let dir = root.path().join("sys/class/backlight").join(light);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("brightness"), "0").unwrap();
            std::fs::write(dir.join("bl_power"), "4").unwrap();
            std::fs::write(dir.join("max_brightness"), max.to_string()).unwrap();
        }
        assert!(recover_panels(root.path(), &panels, Some(128)), "both lights there: restored");
        let top = light_dir(root.path(), &panels.top_light).unwrap();
        let bottom = light_dir(root.path(), &panels.bottom_light).unwrap();
        assert_eq!(std::fs::read_to_string(top.join("brightness")).unwrap(), "128");
        assert_eq!(std::fs::read_to_string(bottom.join("brightness")).unwrap(), "514");
        for light in [&top, &bottom] { assert_eq!(std::fs::read_to_string(light.join("bl_power")).unwrap(), "0"); }
        // No saved brightness (e.g. a crash during a game): even a driver left at zero recovers visibly.
        std::fs::write(top.join("brightness"), "0").unwrap();
        recover_panels(root.path(), &panels, None);
        assert!(std::fs::read_to_string(top.join("brightness")).unwrap().parse::<u32>().unwrap() > 0);
        assert!(std::fs::read_to_string(bottom.join("brightness")).unwrap().parse::<u32>().unwrap() > 0);
    }

    #[test]
    fn a_missing_upper_backlight_does_not_strand_the_lower_panel_dark() {
        let root = tempfile::tempdir().unwrap();
        let panels = Panels::rg_ds_plus();
        let bottom = root.path().join("sys/class/backlight").join(&panels.bottom_light);
        std::fs::create_dir_all(&bottom).unwrap();
        std::fs::write(bottom.join("brightness"), "0").unwrap();
        std::fs::write(bottom.join("max_brightness"), "255").unwrap();
        std::fs::write(bottom.join("bl_power"), "4").unwrap();
        assert!(!recover_panels(root.path(), &panels, None), "the upper light is missing: not restored, the note stays");
        assert_eq!(std::fs::read_to_string(bottom.join("bl_power")).unwrap(), "0");
        assert!(std::fs::read_to_string(bottom.join("brightness")).unwrap().parse::<u32>().unwrap() > 0);
    }

    #[test]
    fn dual_screen_eject_delegates_to_lower_deck_only_when_active() {
        // Active dual-screen deck (Linux RG DS Plus or Android Retroid Pocket Duo / AYN Thor): lower deck owns eject.
        assert!(eject_on_deck(true, true, true));
        // Single-screen handheld, Lower screen: Off / Kids mode, or asleep: upper screen keeps normal eject.
        assert!(!eject_on_deck(false, true, true));
        assert!(!eject_on_deck(true, false, true));
        assert!(!eject_on_deck(true, true, false));
        // Android built-in dual-screen plan agrees with `eject_on_deck` for On vs Off.
        let duo = vec![
            crate::second_display::Panel { id: 0, name: "Built-in".into(), w: 1920, h: 1080, flags: 0, kind: crate::second_display::Kind::Internal, state: 2, dpi: None },
            crate::second_display::Panel { id: 1, name: "Built-in 2".into(), w: 1280, h: 960, flags: crate::second_display::FLAG_PRESENTATION, kind: crate::second_display::Kind::Internal, state: 2, dpi: None },
        ];
        let dev = crate::second_display::Device { manufacturer: "Retroid".into(), model: "Pocket Duo".into(), force: String::new() };
        let pair = crate::second_display::pick(&duo, &dev).expect("duo pair");
        let on_wanted = crate::second_display::wanted(&pair, true, false);
        let on_plan = crate::second_display::plan(Some(&pair), on_wanted);
        assert!(eject_on_deck(on_plan.deck.is_some(), on_wanted, true));
        let off_wanted = crate::second_display::wanted(&pair, false, false);
        let off_plan = crate::second_display::plan(Some(&pair), off_wanted);
        assert!(!eject_on_deck(off_plan.deck.is_some(), off_wanted, true));
    }

    #[test]
    fn lower_mode_cycles_between_game_info_game_box_achievements_and_off() {
        assert_eq!(LowerMode::from_flags(true, false, false), LowerMode::GameInfo);
        assert_eq!(LowerMode::from_flags(true, false, true), LowerMode::GameBox);
        assert_eq!(LowerMode::from_flags(true, true, false), LowerMode::Achievements);
        assert_eq!(LowerMode::from_flags(true, true, true), LowerMode::Achievements);
        assert_eq!(LowerMode::from_flags(false, false, false), LowerMode::Off);
        assert_eq!(LowerMode::from_flags(false, true, true), LowerMode::Off);

        let order = [LowerMode::GameInfo, LowerMode::GameBox, LowerMode::Achievements, LowerMode::Off];
        let labels = ["Game info", "Game box", "Achievements", "Off"];
        for (i, m) in order.iter().enumerate() {
            assert_eq!(m.label(), labels[i]);
            assert_eq!(m.is_on(), *m != LowerMode::Off);
            assert_eq!(m.step(true), order[(i + 1) % 4], "{m:?} forward");
            assert_eq!(m.step(false), order[(i + 3) % 4], "{m:?} back");
            let (on, ach, game_box) = m.to_flags();
            assert_eq!(LowerMode::from_flags(on, ach, game_box), *m);
        }
    }
}
