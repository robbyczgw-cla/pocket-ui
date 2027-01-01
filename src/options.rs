//! In-game options, NextUI-style: a few groups of settings with fixed choices and a one-line
//! explanation each. Values are kept per console, optionally overridden per game, and read by
//! pocket-core when a game starts.
//!
//! Files: `<data>/game-settings/<system>.json` and `<data>/game-settings/<system>/<game>.json`,
//! each a flat JSON object of key → value. A game file replaces the console file entirely.
//!
//! A value nobody saved comes from, in this order: Settings > Playing > Performance & fan for Performance and Fan
//! (`perf_fan::game_defaults`, `<data>/performance.json`), the console's own default (`console_default`), the start value
//! for this screen (`smart_scale`: Screen scaling and Sharpness of the 2D consoles), the setting's default here.

use std::collections::BTreeMap;
use std::path::Path;

use crate::android_hotkeys::{HotkeyConfig, FF_MODE_KEY, FF_TRIGGER_KEY, RW_TRIGGER_KEY};
use crate::look;

pub use crate::option_table::*;

/// Whether a setting means anything for `system`: run-ahead only for the light systems, Earlier only with save states.
pub fn applies(key: &str, system: &str) -> bool {
    applies_in(key, system, crate::device::android_profile())
}

/// Whether `value` of `setting` is offered for `system`: a console's own frame only for that console.
/// A saved value is kept either way.
pub fn offered(setting: &Setting, value: &str, system: &str) -> bool {
    offered_in(setting, value, system, crate::device::android_profile())
}

impl Group {
    /// The line under the group's row in Options: Speed, rumble, fan's without the fan where there is none (`device::no_fan`).
    pub fn desc_here(&self) -> &'static str {
        if self.desc == EXTRAS_DESC_FAN && crate::device::no_fan() { EXTRAS_DESC_NO_FAN } else { self.desc }
    }

    /// The settings shown while the values are `values`: a sub-choice only while the setting it
    /// belongs to has its value (the shell colour while the frame is Shell, Sharpness and Effect while the Look is Custom).
    pub fn visible(&self, values: Option<&GameSettings>) -> Vec<&Setting> {
        self.settings
            .iter()
            .filter(|s| without_console(s, values))
            .filter(|s| values.is_none_or(|v| applies(s.key, &v.system) && !(v.hardcore && HARDCORE_OUT.contains(&s.key))))
            // Resolution only for a running core that has it (a DS game switched to melonDS DS: none).
            .filter(|s| s.key != crate::render_scale::KEY || values.and_then(|v| v.core.as_deref()).is_none_or(crate::render_scale::row_for_core))
            // Play on is hidden for dual-screen split cores (for example GBA on gba_ds).
            .filter(|s| s.key != crate::second_display::PLAY_ON_KEY || values.is_none_or(|v| !crate::second_display::is_split_system(&v.system, v.core.as_deref())))
            .filter(|s| match s.shown_when {
                None => true,
                Some((key, _)) => {
                    let parent = setting(key).expect("shown_when names a setting");
                    let i = values.map_or(parent.default, |v| v.index(parent));
                    sub_choice_shown(s, parent.choices[i].value, values.map(|v| v.value_of("effect")))
                }
            })
            .collect()
    }

    /// The most rows the group shows at once for these values' console: every setting that is always shown, plus
    /// the sub-choices of each setting that has them. A setting's sub-choices belong to different values of it, so only
    /// the largest set shows at a time: the frame's colour, or Sharpness and Effect (and on the GBA the LCD grid's colours)
    /// under Custom. The preview stays where it is while the Look or the frame changes.
    pub fn max_rows(&self, values: Option<&GameSettings>) -> usize {
        let applying: Vec<&Setting> = self.settings.iter().filter(|s| without_console(s, values) && values.is_none_or(|v| applies(s.key, &v.system))).collect();
        let always = applying.iter().filter(|s| s.shown_when.is_none()).count();
        let mut under: BTreeMap<(&str, &str), usize> = BTreeMap::new();
        for s in &applying {
            if let Some(when) = s.shown_when {
                *under.entry(when).or_default() += 1;
            }
            // Custom's Effect = LCD grid / SimpleTex / Pixel Transparency shows lcd_colour too, beside Sharpness and Effect.
            if s.key == "lcd_colour" {
                *under.entry((LOOK, "custom")).or_default() += 1;
                *under.entry((LOOK, "pixeltrans")).or_default() += 1;
            }
            // Custom's Effect = Pixel Transparency shows pt_strength too, beside Sharpness and Effect.
            if s.key == "pt_strength" {
                *under.entry((LOOK, "custom")).or_default() += 1;
            }
        }
        let mut largest: BTreeMap<&str, usize> = BTreeMap::new();
        for ((parent, _), n) in under {
            let m = largest.entry(parent).or_default();
            *m = (*m).max(n);
        }
        always + largest.values().sum::<usize>()
    }

    /// Every explanation the group can show, for the room the longest needs.
    pub fn descs(&self) -> Vec<&'static str> {
        self.settings.iter().flat_map(|s| std::iter::once(s.desc).chain(android_desc(s.key)).chain(value_descs(s.key).iter().map(|(_, d)| *d)).chain(extra_descs(s.key))).collect()
    }
}

/// Rows that belong to a console's own values: Resolution, Mode 7 and Widescreen are there only for some consoles on some handhelds (`render_scale`, `mode7_hd`, `dc_widescreen`),
/// so with no values (no console known) it is not counted or shown.
fn without_console(s: &Setting, values: Option<&GameSettings>) -> bool {
    values.is_some()
        || (s.key != crate::render_scale::KEY
            && s.key != crate::mode7_hd::KEY
            && s.key != crate::dc_widescreen::KEY
            && s.key != crate::second_display::PLAY_ON_KEY)
}

/// What the row says about its current value: the Look's and the Custom rows' value explanation, else the row's own `desc`.
/// The Rumble row's line while Game rumble is off for every game.
pub const RUMBLE_OFF_EVERYWHERE: &str = "Game rumble is off for every game (Settings › Controls). This choice counts once it is on.";

pub fn describe(setting: &Setting, values: Option<&GameSettings>) -> String {
    describe_in(setting, values, crate::device::android_profile())
}

/// [`describe`] with Android's profile given.
pub fn describe_in(setting: &Setting, values: Option<&GameSettings>, android: bool) -> String {
    if let Some(text) = android.then(|| android_desc(setting.key)).flatten() {
        return text.to_string();
    }
    if setting.key == LOOK {
        let look = values.map_or(look::Look::Clean, |v| v.look());
        let gba_colours = values.is_some_and(|v| v.value_of("lcd_colour") == "on" && applies("lcd_colour", &v.system));
        return look::explain(look, gba_colours).to_string();
    }
    // Game rumble off for every game wins over this row (`rumble::effective`): the line says so instead of a strength.
    if setting.key == "rumble" && !android && !crate::rumble::games_rumble() {
        return RUMBLE_OFF_EVERYWHERE.to_string();
    }
    if let Some(text) = values.filter(|_| !android).and_then(|v| speed_desc(setting.key, v.speed_keys())) {
        return text;
    }
    let table = value_descs(setting.key);
    let current = values.map_or(setting.choices[setting.default].value, |v| setting.choices[v.index(setting)].value);
    table.iter().find(|(value, _)| *value == current).map_or(setting.desc, |(_, d)| d).to_string()
}

/// The lines that name fast-forward's and rewind's buttons, as chosen.
fn speed_desc(key: &str, keys: HotkeyConfig) -> Option<String> {
    match key {
        crate::play_speed::FF_KEY => Some(crate::pause_options::ff_desc_for(keys)),
        crate::play_speed::REWIND_KEY => Some(crate::pause_options::rewind_desc_for(keys)),
        "hk_ff" => {
            let desc = crate::pause_options::ff_desc_for(keys);
            let toggles = desc.lines().nth(1).unwrap_or_default();
            Some(format!("{toggles}\nThe speed is set under Speed, rumble, fan."))
        }
        "hk_rewind" => {
            let first = match keys.effective_rw_trigger().shortcut_key("HOME") {
                Some(button) => format!("Hold {button} to rewind."),
                None => "Rewind button is off.".to_string(),
            };
            Some(format!("{first}\nEnable Rewind under Speed, rumble, fan."))
        }
        _ => None,
    }
}

/// The Picture page's line for a row beside the preview: what its value does (`option_table::picture_help`).
pub fn picture_help(setting: &Setting, values: Option<&GameSettings>) -> &'static str {
    let value = match values {
        Some(v) if setting.key == LOOK => v.look().value(),
        Some(v) => setting.choices[v.index(setting)].value,
        None => setting.choices[setting.default].value,
    };
    let gba_colours = values.is_some_and(|v| v.value_of("lcd_colour") == "on" && applies("lcd_colour", &v.system));
    crate::option_table::picture_help(setting.key, value, gba_colours, crate::device::android_profile())
}

pub use crate::game_settings::Level;

pub struct GameSettings {
    /// The console's and the game's files (`game_settings`, shared with Android's player).
    files: crate::game_settings::Files,
    system: String,
    pub values: BTreeMap<String, String>,
    pub level: Level,
    /// Settings > Playing > Performance & fan and Settings > Screen frames: what games start with when neither file has a
    /// value (`perf_fan`, `settings::frames`).
    globals: BTreeMap<String, String>,
    /// The Look row was turned to Custom (or the saved values fit no Look) while this page is open: Sharpness and Effect stay
    /// open, even if their values come to match a Look. Not saved and not sent to pocket-core; `close_custom` forgets it.
    custom_open: bool,
    /// Over the game offers its Pixel Path level (`over_game::pixel_path_offered`, read at `load`).
    pixel_path: bool,
    /// RetroAchievements' Hardcore holds for the running game (`achievements::hardcore`): the rows it switches off
    /// ([`HARDCORE_OUT`]) aren't shown. Set by the pause menu; not saved.
    pub hardcore: bool,
    /// The core the running game plays with (`Running::core`, pocket-core's), set by the pause menu like `hardcore`; not saved.
    /// Resolution is left out where that core has none (a DS game in melonDS DS: only DSperate draws it, `render_scale`).
    pub core: Option<String>,
}

/// The rows Hardcore has no use for: state shortcuts, rewind and Earlier (the pause menu leaves them out
/// while it holds; their values stay for the games without it).
/// Fast-forward and its shortcut stay: RetroAchievements allows speeding up in Hardcore (RetroArch does too).
pub const HARDCORE_OUT: &[&str] = &["hk_save", "hk_load", "hk_slot", "hk_rewind", "rewind", RW_TRIGGER_KEY, crate::timeline::KEY];

/// A shortcut's switch under Shortcuts, its button row, and the button the switch gives back after Off.
const SWITCHED: [(&str, &str, &str); 2] = [("hk_ff", FF_TRIGGER_KEY, "menu_r2"), ("hk_rewind", RW_TRIGGER_KEY, "menu_l2")];

impl GameSettings {
    pub fn load(data_dir: &Path, system: &str, rom: &Path) -> Self {
        let files = crate::game_settings::Files::new(data_dir, system, rom);
        let (values, level) = files.read();
        let mut values = values;
        // Auto was called Balanced until 2026-10-23: an old file's choice stays the choice it was.
        if let Some(v) = values.get_mut("performance").filter(|v| v.as_str() == "balanced") {
            *v = crate::power::Performance::Auto.value().to_string();
        }
        // Show FPS and the Pixel Path shortcut became Over the game on 2026-10-25: an old choice is the closest level.
        crate::over_game::migrate(&mut values);
        let mut globals = crate::perf_fan::game_defaults(data_dir);
        // Settings → Screen frames: Auto below the console's and the game's own choice, on every console or only on
        // the handhelds; Off (the start setting) leaves every console without a frame, and no console starts with
        // a screen effect either (a clean picture out of the box).
        match crate::settings::frames(data_dir) {
            crate::settings::Frames::Every => {
                globals.insert("frame".into(), "auto".into());
            }
            crate::settings::Frames::Handhelds if HANDHELDS.contains(&system) => {
                globals.insert("frame".into(), "auto".into());
            }
            _ => {}
        }
        // Settings → Playing → Over the game: what a game draws over itself unless it or its console has a choice.
        let over = crate::settings::over_game(data_dir);
        if over != crate::over_game::Level::Off {
            globals.insert(crate::over_game::KEY.into(), over.value().into());
        }
        // Its Pixel Path level only with the pause menu's Pixel Path (Enthusiast): otherwise a saved one is FPS, here
        // and in the game (`over_game::Level::offered`), and the Options row walks past it (`step`).
        let pixel_path = crate::over_game::pixel_path_offered(data_dir);
        for v in [values.get_mut(crate::over_game::KEY), globals.get_mut(crate::over_game::KEY)].into_iter().flatten() {
            *v = crate::over_game::Level::parse(v).offered(pixel_path).value().to_string();
        }
        // When a game has its own file without an explicit `play_on` key, inherit the console's `play_on` choice so
        // setting `Play on: Lower screen` for a console still reaches games that only customised scaling or shaders.
        if level == Level::Game && !values.contains_key(crate::second_display::PLAY_ON_KEY) {
            if let Some(console_play_on) = crate::second_display::read_play_on_console(data_dir, system) {
                globals.insert(crate::second_display::PLAY_ON_KEY.into(), console_play_on.value().into());
            }
        }
        GameSettings { files, system: system.to_string(), values, level, globals, custom_open: false, pixel_path, hardcore: false, core: None }
    }

    /// Index of the current choice for `setting`: saved value (this game's, else this console's), else the default
    /// of Settings > Playing > Performance & fan, else the console's default, else the setting's own.
    pub fn index(&self, setting: &Setting) -> usize {
        if setting.key == LOOK {
            let value = self.look().value();
            return setting.choices.iter().position(|c| c.value == value).unwrap_or(setting.default);
        }
        let android = crate::device::android_profile();
        let find = |v: &str| setting.choices.iter().position(|c| c.value == if android { android_reading(setting.key, v) } else { v });
        // A shortcut switched off and its button Off are one thing: either row says Off.
        let off = |key: &str| self.values.get(key).is_some_and(|v| v == "off");
        if SWITCHED.iter().any(|&(switch, button, _)| (setting.key == switch && off(button)) || (setting.key == button && off(switch))) {
            return find("off").unwrap_or(setting.default);
        }
        self.values
            .get(setting.key)
            .and_then(|v| find(current_value(setting.key, v)))
            .or_else(|| self.globals.get(setting.key).and_then(|v| find(current_value(setting.key, v))))
            .or_else(|| console_default(&self.system, setting.key).and_then(find))
            .or_else(|| matches!(setting.key, "scaling" | "sharpness").then(|| crate::smart_scale::starting(&self.system, setting.key, self.framed())).flatten().and_then(find))
            .unwrap_or(setting.default)
    }

    /// A Screen frame drawn in the border is in use (saved, or Settings > Screen frames): Screen scaling then starts at
    /// Integer, which leaves the frame its border (`smart_scale::frame_keeps_integer`).
    fn framed(&self) -> bool {
        crate::smart_scale::frame_keeps_integer(self.value_of("frame"))
    }

    /// Current value of every setting, defaults filled in.
    pub fn effective(&self) -> BTreeMap<String, String> {
        GROUPS
            .iter()
            .flat_map(|g| g.settings.iter())
            .filter(|s| s.key != LOOK)
            .map(|s| (s.key.to_string(), s.choices[self.index(s)].value.to_string()))
            .collect()
    }

    /// The value in use of a setting by key ("" for an unknown key).
    pub fn value_of(&self, key: &str) -> &'static str {
        setting(key).map_or("", |s| s.choices[self.index(s)].value)
    }

    /// The Look shown for the values in use: Custom while it is open, else worked out from Sharpness and Effect.
    pub fn look(&self) -> look::Look {
        // Android's player has four effects, which are four Looks: what is saved reads as the one it draws.
        if crate::device::android_profile() {
            return android_look(self.value_of("sharpness"), self.value_of("effect"));
        }
        if self.custom_open {
            look::Look::Custom
        } else {
            look::derive(self.value_of("sharpness"), self.value_of("effect"), Some(&self.system))
        }
    }

    /// The page is opened again (or the settings were reset): the Look is worked out from the values anew.
    pub fn close_custom(&mut self) {
        self.custom_open = false;
    }

    /// Moves `setting` one choice left (-1) or right (+1), wrapping around, past choices that aren't
    /// offered for this console (`offered`). Returns the (key, value) pairs that changed, to send to the running game:
    /// one for a setting, the two or three behind a Look (`look::Look::canonical`, and `lcd_colour` on for the GBA's LCD
    /// grid), none for Custom, which only opens Sharpness and Effect and changes no picture.
    pub fn step(&mut self, setting: &Setting, delta: i32) -> Vec<(&'static str, String)> {
        self.step_in(setting, delta, crate::device::android_profile())
    }

    /// Whether a held Left/Right may step `setting` again and again: three values or more offered here (`step_in`'s
    /// walk). A two-value setting is a switch that would flicker.
    pub fn repeats_sideways(&self, setting: &Setting) -> bool {
        let android = crate::device::android_profile();
        let offered = |v: &str| offered_in(setting, v, &self.system, android) && (setting.key != crate::over_game::KEY || self.pixel_path || v != "pixel");
        setting.choices.iter().filter(|c| offered(c.value)).count() >= 3
    }

    /// [`step`](Self::step) with Android's profile given.
    pub fn step_in(&mut self, setting: &Setting, delta: i32, android: bool) -> Vec<(&'static str, String)> {
        let n = setting.choices.len() as i32;
        let mut i = self.index(setting) as i32;
        for _ in 0..n {
            i = (i + delta).rem_euclid(n);
            let value = setting.choices[i as usize].value;
            if offered_in(setting, value, &self.system, android) && (setting.key != crate::over_game::KEY || self.pixel_path || value != "pixel") {
                break;
            }
        }
        let value = setting.choices[i as usize].value;
        // A frame switched on or off can change the start value of Screen scaling and Sharpness (`smart_scale`), and a
        // shortcut's switch and its button row read each other's Off: the running game is told those too, without saving
        // them as a choice.
        let follow = ["scaling", "sharpness", "hk_ff", FF_TRIGGER_KEY, "hk_rewind", RW_TRIGGER_KEY];
        let start_before = follow.map(|key| self.value_of(key));
        let mut changed = self.step_to(setting, value);
        for (key, before) in follow.into_iter().zip(start_before) {
            let now = self.value_of(key);
            if now != before && !changed.iter().any(|(k, _)| *k == key) {
                changed.push((key, now.to_string()));
            }
        }
        changed
    }

    /// Sets `setting` to `value` (a Look to its Sharpness and Effect): the pairs that changed.
    fn step_to(&mut self, setting: &Setting, value: &'static str) -> Vec<(&'static str, String)> {
        if setting.key == LOOK {
            let Some((sharpness, effect)) = look::Look::from_value(value).and_then(look::Look::canonical) else {
                self.custom_open = true;
                return Vec::new();
            };
            self.custom_open = false;
            let mut changed = vec![("sharpness", sharpness.to_string()), ("effect", effect.to_string())];
            // Choosing a GBA handheld LCD look (LCD grid, SimpleTex or Pixel Transparency) takes its screen's colours too; they can be turned off after, the Look stays.
            if matches!(effect, "grid" | "simpletex" | "pixeltrans") && applies("lcd_colour", &self.system) {
                changed.push(("lcd_colour", "on".to_string()));
            }
            for (k, v) in &changed {
                self.values.insert((*k).to_string(), v.clone());
            }
            return changed;
        }
        self.values.insert(setting.key.to_string(), value.to_string());
        let mut changed = vec![(setting.key, value.to_string())];
        // The switch and the button row go together: Off in one is Off in both (RetroArch reads the switch only), a
        // button chosen switches its shortcut on, and a shortcut switched on gets a button.
        for (switch, button, first) in SWITCHED {
            let is_off = |key: &str| self.values.get(key).is_some_and(|v| v == "off");
            let also = if setting.key == button && (value == "off") != is_off(switch) {
                Some((switch, if value == "off" { "off" } else { "on" }))
            } else if setting.key == switch && value == "on" && is_off(button) {
                Some((button, first))
            } else {
                None
            };
            if let Some((k, v)) = also {
                self.values.insert(k.to_string(), v.to_string());
                changed.push((k, v.to_string()));
            }
        }
        changed
    }

    /// The fast-forward and rewind buttons in use.
    pub fn speed_keys(&self) -> HotkeyConfig {
        HotkeyConfig::from_lookup(|k| Some(self.value_of(k)))
    }

    /// The label of the value in use. Shortcuts' Fast-forward and Rewind name the button chosen for them.
    pub fn label(&self, setting: &Setting) -> &'static str {
        let choice = &setting.choices[self.index(setting)];
        let button = SWITCHED.iter().find(|(switch, ..)| *switch == setting.key).and_then(|&(_, button, _)| crate::options::setting(button));
        match button {
            Some(button) if choice.value == "on" => button.choices[self.index(button)].label,
            _ => choice.label,
        }
    }

    /// Makes the current values the console's settings; drops this game's own file.
    pub fn save_for_console(&mut self) -> bool {
        let ok = self.files.save_for_console(&self.values);
        if ok {
            self.level = Level::Console;
        }
        ok
    }

    /// Keeps the values in use where `level` says (the console's file for `Console`, else this game's), after a change in
    /// the pause menu: every change stays at once, as in Settings. The write goes to the card writer, so the menu does
    /// not wait for the card.
    pub fn keep(&mut self) {
        self.level = self.files.keep(self.level, &self.values);
    }

    /// "Keep for" moved to the other side: from this game to the whole console or back. The values in use are written
    /// there now. Returns the new level, None when the card refused.
    pub fn keep_elsewhere(&mut self) -> Option<Level> {
        let ok = if self.level == Level::Console { self.save_for_game() } else { self.save_for_console() };
        ok.then_some(self.level)
    }

    pub fn save_for_game(&mut self) -> bool {
        let ok = self.files.save_for_game(&self.values);
        if ok {
            self.level = Level::Game;
        }
        ok
    }

    /// This game's or its console's own value of `key` (`level` says whose), None when it comes from Settings >
    /// Performance & fan or the defaults (Quick settings say so, `quick_profiles`).
    pub fn own(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }

    /// The value of Settings > Playing > Performance & fan below the console's and the game's own, changed while this was
    /// loaded (Quick settings over the paused game).
    pub fn set_global(&mut self, key: &str, value: &str) {
        self.globals.insert(key.to_string(), value.to_string());
    }

    /// Takes this game off its own settings: its file goes and the console's (or the defaults) are read again. For the
    /// "Game options" page's "Reset game options".
    pub fn forget_game(&mut self, data_dir: &Path, rom: &Path) {
        self.files.forget_game();
        let fresh = GameSettings::load(data_dir, &self.system, rom);
        self.values = fresh.values;
        self.level = fresh.level;
        self.custom_open = false;
    }

    /// Back to the built-in defaults: removes both files for this game's console and the game.
    pub fn restore_defaults(&mut self) {
        self.files.restore_defaults();
        self.values.clear();
        self.level = Level::Defaults;
        self.custom_open = false;
    }
}

/// The Options of the running game between two visits to the pause menu. A change applies to the game at once
/// (`set <key> <value>` to pocket-core) and is kept at once (`keep`: for this game, or for the console). So the menu, when
/// it opens again, starts from what the game uses now (the files hold the same): the row shows the changed value and
/// Left/Right step on from it. A new start of the game begins with a new `Session`, from the saved values.
#[derive(Default)]
pub struct Session {
    /// The values the menu left the last time it closed; None before the first visit.
    kept: Option<BTreeMap<String, String>>,
}

impl Session {
    /// The Options as the pause menu opens them: the saved files (and Settings' defaults below them, read again),
    /// then this session's values, saved or not.
    pub fn open(&self, data_dir: &Path, system: &str, rom: &Path) -> GameSettings {
        let mut settings = GameSettings::load(data_dir, system, rom);
        // The level stays the files': it says where the changes are kept.
        if let Some(kept) = &self.kept {
            settings.values = kept.clone();
        }
        settings
    }

    /// The pause menu closes over the running game: its values are what the game goes on with.
    pub fn keep(&mut self, settings: &GameSettings) {
        self.kept = Some(settings.values.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    /// Shortcuts' Fast-forward and Rewind switches and the button rows under Speed, rumble, fan are one choice: they never
    /// say different things, and the lines name the button in use.
    #[test]
    fn a_shortcut_switch_and_its_button_row_agree() {
        let dir = TestDir::new("opt-speed-keys");
        let mut s = GameSettings::load(&dir, "psx", Path::new("x.rom"));
        let (switch, button, speed) = (setting("hk_ff").unwrap(), setting("android_ff_key").unwrap(), setting("ff_speed").unwrap());
        assert_eq!((s.label(switch), s.label(button)), ("HOME + R2", "HOME + R2"), "the standard, as before");
        assert_eq!(describe_in(speed, Some(&s), false), speed.desc);

        assert_eq!(s.step_in(button, 1, false), [("android_ff_key", "r2".to_string())]);
        assert_eq!((s.label(switch), s.label(button)), ("R2", "R2"));
        assert!(describe_in(speed, Some(&s), false).contains("\nR2 turns fast-forward on and off."));
        assert!(describe_in(switch, Some(&s), false).starts_with("R2 turns"));

        s.step_in(switch, 1, false);
        assert_eq!((s.label(switch), s.label(button)), ("Off", "Off"));
        s.step_in(switch, 1, false);
        assert_eq!((s.label(switch), s.label(button)), ("R2", "R2"), "switched on again: the button chosen before");

        assert_eq!(s.step_in(button, -2, false).last(), Some(&("hk_ff", "off".to_string())), "RetroArch reads the switch");
        assert_eq!((s.label(switch), s.label(button)), ("Off", "Off"));
        assert_eq!(s.step_in(switch, 1, false).last(), Some(&("android_ff_key", "menu_r2".to_string())), "on: the standard again");

        // A shortcut switched off before there was a button row: the row says Off, and choosing a button switches it on.
        s.values.clear();
        s.values.insert("hk_rewind".into(), "off".into());
        let rewind = setting("android_rw_key").unwrap();
        assert_eq!(s.label(rewind), "Off");
        assert_eq!(s.step_in(rewind, 1, false), [("android_rw_key", "menu_l2".to_string()), ("hk_rewind", "on".to_string())]);
        assert_eq!(s.label(setting("hk_rewind").unwrap()), "HOME + L2");
    }

    /// A settings file with only the switch or only the button row Off (the switch alone is what was there before the button
    /// rows): switching it on tells the running game what a new start would read.
    #[test]
    fn switching_a_shortcut_on_reaches_the_running_game_at_once() {
        use crate::extras::Settings;
        let dir = TestDir::new("opt-speed-legacy");
        for (stored, row) in [("hk_ff", "hk_ff"), ("hk_rewind", "hk_rewind"), ("hk_ff", "android_ff_key"),
            ("android_ff_key", "hk_ff"), ("android_ff_key", "android_ff_key"), ("android_rw_key", "hk_rewind")] {
            let mut s = GameSettings::load(&dir, "psx", Path::new("x.rom"));
            s.values.insert(stored.into(), "off".into());
            let mut running = Settings::from_values(&s.effective());
            for (key, value) in s.step_in(setting(row).unwrap(), 1, false) {
                running.set(key, &value);
            }
            let fresh = Settings::from_values(&s.effective());
            assert_eq!((running.shortcuts, running.speed), (fresh.shortcuts, fresh.speed), "{stored} off, {row} switched on");
        }
    }

    /// A held Left/Right on a pause menu Options group repeats a setting only where three steps pass three values or
    /// more (`step`'s walk): a two-value setting is a switch and would flicker. Every visible row, for several systems.
    #[test]
    fn held_sideways_repeats_settings_with_three_values_never_switches() {
        let (mut lists, mut switches) = (0, 0);
        for system in ["gba", "snes", "psx", "n64", "nds"] {
            let dir = TestDir::new("opt-repeat");
            let base = GameSettings::load(&dir, system, Path::new("x.rom"));
            for group in GROUPS.iter() {
                for setting in group.visible(Some(&base)) {
                    let mut s = GameSettings::load(&dir, system, Path::new("x.rom"));
                    let mut seen = vec![s.value_of(setting.key).to_string()];
                    for _ in 0..3 {
                        s.step(setting, 1);
                        let now = s.value_of(setting.key).to_string();
                        if !seen.contains(&now) {
                            seen.push(now);
                        }
                    }
                    assert_eq!(base.repeats_sideways(setting), seen.len() >= 3, "{system} {}: {seen:?}", setting.key);
                    if seen.len() >= 3 { lists += 1 } else { switches += 1 }
                }
            }
        }
        assert!(lists > 0 && switches > 0, "both kinds are checked: {lists} lists, {switches} switches");
    }

    /// What Android's player draws for these values (`android/player/src/picture.rs`): the scaling it knows, Linux's shader variant,
    /// Linux's frame (Auto the console's own, Ambient none).
    fn android_draws(values: &BTreeMap<String, String>, system: &str) -> (crate::video::Scaling, crate::video_program::Variant, Option<crate::bezel::Style>) {
        let mut read = values.clone();
        for key in ["scaling", "frame"] {
            if let Some(v) = read.get_mut(key) {
                *v = android_reading(key, v).to_string();
            }
        }
        let v = crate::video::VideoSettings::from_values(&read);
        let lcd = v.lcd_colour && v.effect.supports_lcd_colour() && system == "gba";
        let frame = match v.frame {
            crate::video::FrameMode::None | crate::video::FrameMode::Ambient => None,
            crate::video::FrameMode::Auto => Some(crate::bezel::style_for(system)),
            _ => v.fixed_style(system),
        };
        (v.scaling, (v.sharpness, v.effect, lcd), frame)
    }

    /// Android's handheld view lists only the picture settings its player draws; Rewind, Earlier states, the shortcuts and the rest
    /// of Linux's list are not there (a row for them is a switch that does nothing). Linux keeps every row.
    #[test]
    fn android_lists_only_the_picture_rows_its_player_draws() {
        let keys: Vec<&str> = GROUPS.iter().flat_map(|g| g.settings.iter().map(|s| s.key)).collect();
        for key in ["rewind", "timeline", "hk_save", "hk_load", "hk_rewind", "ff_speed", "rumble", "performance", "run_ahead", "orientation", "over_game", "hk_over", "sharpness", "effect"] {
            assert!(keys.contains(&key), "{key} is a setting");
            assert!(!applies_in(key, "gba", true), "{key} on Android");
        }
        // Whatever Linux adds later is out until the player draws it.
        let shown: Vec<&str> = keys.iter().copied().filter(|k| applies_in(k, "gba", true)).collect();
        assert_eq!(shown, ["scaling", "look", "pt_strength", "lcd_colour", "frame", "frame_colour", "frame_tv", "frame_brick", "frame_pocket", "frame_clamshell"]);
        let shown_gb: Vec<&str> = keys.iter().copied().filter(|k| applies_in(k, "gb", true)).collect();
        assert!(shown_gb.contains(&"frame_gb"), "Game Boy offers Game Boy model on Android: {shown_gb:?}");
        assert!(shown_gb.contains(&"pt_strength"), "Game Boy offers Pixel Transparency strength on Android: {shown_gb:?}");
        assert!(!applies_in("pt_strength", "snes", true), "TV consoles have no Pixel Transparency on Android");
    }

    /// Every value Android's handheld view offers for a picture row changes what its player draws, and no two values draw the same.
    /// Walked with the pad's Left/Right.
    #[test]
    fn every_picture_value_android_offers_changes_what_its_player_draws() {
        let dir = TestDir::new("android-values");
        for system in ["gba", "gb", "gbc", "nds", "psp", "nes", "snes", "megadrive", "psx", "n64", "arcade"] {
            for key in ["scaling", LOOK, "frame"] {
                let row = setting(key).unwrap();
                let mut s = GameSettings::load(&dir, system, Path::new("x.rom"));
                let mut seen: Vec<(String, _)> = Vec::new();
                for _ in 0..=row.choices.len() {
                    let (value, drawn) = (row.choices[s.index(row)].value.to_string(), android_draws(&s.effective(), system));
                    if !seen.iter().any(|(v, _)| *v == value) {
                        seen.push((value, drawn));
                    }
                    s.step_in(row, 1, true);
                }
                for (i, (a, da)) in seen.iter().enumerate() {
                    assert!(ANDROID_VALUES.iter().any(|(k, vs)| *k == key && vs.contains(&a.as_str())), "{system} {key}: {a} is offered on Android, the player has no such value");
                    for (b, db) in &seen[i + 1..] {
                        // Auto is the console's own frame, which is also its named one (GBA: Auto draws GBA), as on Linux.
                        if key == "frame" && (a == "auto" || b == "auto") {
                            continue;
                        }
                        assert_ne!(da, db, "{system} {key}: {a} and {b} draw the same picture on Android");
                    }
                }
                let offered: Vec<&str> = seen.iter().map(|(v, _)| v.as_str()).collect();
                let all = ANDROID_VALUES.iter().find(|(k, _)| *k == key).unwrap().1;
                if system != "psp" {
                    assert!(all.iter().all(|v| offered.contains(v) || !offered_in(row, v, system, true)), "{system} {key}: a value of the player's is not reachable: {offered:?}");
                }
            }
        }
    }

    /// A value saved on Linux (or before) that the player has no choice for shows as the choice that draws the same, so the row
    /// says what the player does; a Custom pair shows as its effect's Look and is drawn as saved.
    #[test]
    fn a_saved_value_android_cannot_offer_reads_as_the_one_that_looks_the_same() {
        let drawn = |pairs: &[(&str, &str)]| android_draws(&pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(), "snes");
        for key in ["scaling", "frame"] {
            let row = setting(key).unwrap();
            let offers = ANDROID_VALUES.iter().find(|(k, _)| *k == key).unwrap().1;
            for c in row.choices {
                let read = android_reading(key, c.value);
                assert!(offers.contains(&read), "{key} {}: reads as {read}, which Android does not offer", c.value);
                assert_eq!(drawn(&[(key, c.value)]), drawn(&[(key, read)]), "{key} {}: reads as {read}, which draws something else", c.value);
            }
        }
        let offers = ANDROID_VALUES.iter().find(|(k, _)| *k == LOOK).unwrap().1;
        for sharpness in ["sharp", "crisp", "soft"] {
            for effect in ["none", "grid", "simpletex", "pixeltrans", "phosphor", "scanlines", "crt", "trinitron", "softglow", "smooth"] {
                let look = android_look(sharpness, effect);
                assert!(offers.contains(&look.value()), "{sharpness}/{effect} reads as the Look {}, which Android does not offer", look.value());
                // A pair that is a Look reads as that Look (Sharp and Crisp count the same, as on Linux: `look::derive`).
                let linux = crate::look::derive(sharpness, effect, None);
                if linux != crate::look::Look::Custom {
                    assert_eq!(look, linux, "{sharpness}/{effect}");
                }
            }
        }
    }

    /// The words of Android's picture rows are Linux's (since the player draws Linux's frames, 18.11.2026): Auto is "Auto";
    /// Screen scaling's line leaves out Integer smaller, which the player has not.
    #[test]
    fn android_s_picture_rows_say_only_what_the_player_has() {
        let dir = TestDir::new("android-words");
        let s = GameSettings::load(&dir, "gba", Path::new("x.rom"));
        assert_eq!(label_in(setting("frame").unwrap(), "auto", true), "Auto");
        let text = describe_in(setting("scaling").unwrap(), Some(&s), true);
        assert!(!text.contains("smaller"), "{text}");
        // The frame's line is Linux's lines but Ambient's (the player doesn't draw Ambient).
        let (android, linux) = (describe_in(setting("frame").unwrap(), Some(&s), true), describe_in(setting("frame").unwrap(), Some(&s), false));
        assert!(android.lines().all(|l| linux.lines().any(|m| m == l)) && !android.contains("Ambient"), "{android}");
    }

    #[test]
    fn an_old_balanced_performance_reads_as_auto_and_a_global_can_change_below_it() {
        let dir = TestDir::new("balanced");
        std::fs::create_dir_all(dir.join("game-settings/gba")).unwrap();
        std::fs::write(dir.join("game-settings/gba/Old.json"), br#"{"performance": "balanced"}"#).unwrap();
        let perf = setting("performance").unwrap();
        let mut s = GameSettings::load(&dir, "gba", Path::new("/r/gba/Old.gba"));
        assert_eq!(perf.choices[s.index(perf)].label, "Auto", "Balanced, as Auto was called, stays the game's choice");
        assert_eq!(s.own("performance"), Some("auto"));
        assert_eq!(s.effective()["performance"], "auto");
        // Quick settings change the default under it: the game's own choice still wins.
        s.set_global("performance", "performance");
        assert_eq!(s.effective()["performance"], "auto");
        let mut other = GameSettings::load(&dir, "gba", Path::new("/r/gba/New.gba"));
        assert_eq!(other.own("performance"), None);
        other.set_global("performance", "battery");
        assert_eq!(other.effective()["performance"], "battery");
        assert_eq!(perf.choices.iter().map(|c| c.label).collect::<Vec<_>>(), ["Battery", "Auto", "Max"]);
    }

    #[test]
    fn pending_changes_cannot_recreate_an_override_after_keep_for_or_reset() {
        use std::sync::mpsc;
        use std::time::Duration;
        for reset in [false, true] {
            let dir = TestDir::new(if reset { "queued-reset" } else { "queued-console" });
            let rom = Path::new("/r/gba/Keep.gba");
            let mut settings = GameSettings::load(&dir, "gba", rom);
            // A slow card keeps the actual settings write queued until after the
            // player asks to change its scope or restore the defaults.
            let (started_tx, started_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel();
            crate::fsutil::write_json_checked_soon(&dir.join("writer.json"), &0, move |_| {
                started_tx.send(()).unwrap();
                let _ = release_rx.recv_timeout(crate::testutil::timeout(Duration::from_secs(10)));
            }).unwrap();
            started_rx.recv_timeout(crate::testutil::timeout(Duration::from_secs(10))).unwrap();
            settings.values.insert("rumble".into(), "off".into());
            settings.keep();
            let (done_tx, done_rx) = mpsc::channel();
            let (thread_tx, thread_rx) = mpsc::channel();
            let change = std::thread::spawn(move || {
                thread_tx.send(std::thread::current().id()).unwrap();
                if reset {
                    settings.restore_defaults();
                } else {
                    assert_eq!(settings.keep_elsewhere(), Some(Level::Console));
                }
                let _ = done_tx.send(());
            });
            let thread = thread_rx.recv_timeout(crate::testutil::timeout(Duration::from_secs(10))).unwrap();
            crate::testutil::clock::wait_for(|| {
                match done_rx.try_recv() {
                    Ok(()) => panic!("the scope change skipped the pending-write barrier"),
                    Err(mpsc::TryRecvError::Disconnected) => panic!("scope-change worker failed"),
                    Err(mpsc::TryRecvError::Empty) => {}
                }
                crate::fsutil::waiting_for_writes(thread)
            }, Duration::from_secs(10), "scope change reached the blocked card writer");
            release_tx.send(()).unwrap();
            change.join().unwrap();
            crate::fsutil::settle();
            let loaded = GameSettings::load(&dir, "gba", rom);
            assert_eq!(loaded.level, if reset { Level::Defaults } else { Level::Console },
                "an older queued change must not bring back this game's override");
            assert_eq!(loaded.own("rumble"), if reset { None } else { Some("off") });
        }
    }

    #[test]
    fn a_change_is_kept_at_once_for_the_game_and_keep_for_moves_it_to_the_console_and_back() {
        let dir = TestDir::new("keep-for");
        let rom = Path::new("/r/gba/Keep.gba");
        let mut s = GameSettings::load(&dir, "gba", rom);
        assert_eq!(s.level, Level::Defaults);
        s.values.insert("rumble".into(), "off".into());
        s.keep();
        crate::fsutil::settle();
        assert_eq!(s.level, Level::Game, "the first change is kept for this game");
        assert_eq!(GameSettings::load(&dir, "gba", rom).own("rumble"), Some("off"));
        assert_eq!(GameSettings::load(&dir, "gba", Path::new("/r/gba/Other.gba")).own("rumble"), None, "not for the console");
        assert_eq!(s.keep_elsewhere(), Some(Level::Console));
        assert_eq!(GameSettings::load(&dir, "gba", Path::new("/r/gba/Other.gba")).own("rumble"), Some("off"), "now every game of the console");
        s.values.insert("rumble".into(), "on".into());
        s.keep();
        crate::fsutil::settle();
        assert_eq!(GameSettings::load(&dir, "gba", Path::new("/r/gba/Other.gba")).own("rumble"), Some("on"), "kept where Keep for says");
        assert_eq!(s.keep_elsewhere(), Some(Level::Game));
        assert_eq!(GameSettings::load(&dir, "gba", rom).level, Level::Game);
    }

    #[test]
    fn screen_frames_on_every_console_is_auto_below_the_consoles_and_the_games_own_choice() {
        let dir = TestDir::new("frames-every");
        let frame = |sys: &str, rom: &str| GameSettings::load(&dir, sys, Path::new(rom)).effective()["frame"].clone();
        assert_eq!((frame("snes", "a.sfc").as_str(), frame("gba", "a.gba").as_str()), ("none", "none"), "Off, the start setting");
        crate::settings::Settings { frames: crate::settings::Frames::Handhelds, ..Default::default() }.save(&dir);
        assert_eq!((frame("snes", "a.sfc").as_str(), frame("gba", "a.gba").as_str(), frame("gbh", "a.gb").as_str()), ("none", "auto", "auto"), "Handhelds");
        crate::settings::Settings { frames: crate::settings::Frames::Every, ..Default::default() }.save(&dir);
        assert_eq!((frame("snes", "a.sfc").as_str(), frame("nds", "a.nds").as_str(), frame("gba", "a.gba").as_str()), ("auto", "auto", "auto"));
        // A frame chosen for the console or the game still wins.
        let mut s = GameSettings::load(&dir, "snes", Path::new("b.sfc"));
        s.values.insert("frame".into(), "crt".into());
        assert!(s.save_for_game());
        assert_eq!((frame("snes", "b.sfc").as_str(), frame("snes", "a.sfc").as_str()), ("crt", "auto"));
    }

    /// The start value of Screen scaling on this screen (`smart_scale`), below every saved choice: on the Mini V2's
    /// 1240x1080 (the test machine's screen when no handheld is set) the Master System at 4x is 768 of the 930 lines that
    /// fit, so it starts at Aspect and Crisp; the NES (4x, 1170x896) stays Integer. A choice for the console or the game
    /// and a Screen frame keep Integer; a frame switched on in the pause menu tells the running game the new scaling too.
    #[test]
    fn screen_scaling_starts_by_the_screen_and_a_saved_choice_or_a_frame_wins() {
        if crate::device::current().screen() != (1240, 1080) || crate::device::android_profile() {
            return;
        }
        let dir = TestDir::new("smart-scale-start");
        let start = |sys: &str, rom: &str| {
            let e = GameSettings::load(&dir, sys, Path::new(rom)).effective();
            (e["scaling"].clone(), e["sharpness"].clone())
        };
        let (aspect, integer) = (("aspect".to_string(), "crisp".to_string()), ("native".to_string(), "sharp".to_string()));
        assert_eq!(start("mastersystem", "a.sms"), aspect, "Master System on 1240x1080");
        assert_eq!(start("nes", "a.nes"), integer, "NES 4x is 94 % of Aspect");
        assert_eq!(start("gba", "a.gba"), integer, "GBA 5x is 97 % of Aspect");
        assert_eq!(start("psx", "a.cue"), aspect, "disc systems as before");
        // The player's choice for the game stays.
        let mut s = GameSettings::load(&dir, "mastersystem", Path::new("b.sms"));
        s.values.insert("scaling".into(), "native".into());
        assert!(s.save_for_game());
        assert_eq!(start("mastersystem", "b.sms").0, "native", "a saved Integer stays Integer");
        assert_eq!(start("mastersystem", "a.sms").0, "aspect", "other games keep the start value");
        // A console choice is the console's file: a game without a file of its own uses it, and Restore defaults in the
        // open menu brings the start value back at once.
        let mut c = GameSettings::load(&dir, "mastersystem", Path::new("c.sms"));
        c.values.insert("scaling".into(), "native".into());
        assert!(c.save_for_console());
        assert_eq!(start("mastersystem", "e.sms").0, "native", "the console's Integer");
        let mut live = GameSettings::load(&dir, "mastersystem", Path::new("e.sms"));
        live.restore_defaults();
        assert_eq!((live.value_of("scaling"), live.value_of("sharpness")), ("aspect", "crisp"));
        assert_eq!(start("mastersystem", "e.sms"), aspect, "Restore defaults: the start value again");
        // A frame switched on in the pause menu: the game is told Integer and Sharp too, and only the frame is saved.
        let mut p = GameSettings::load(&dir, "mastersystem", Path::new("e.sms"));
        let frame = setting("frame").unwrap();
        let changed = p.step(frame, 1);
        assert!(changed.contains(&("scaling", "native".to_string())) && changed.contains(&("sharpness", "sharp".to_string())), "{changed:?}");
        assert!(!p.values.contains_key("scaling"), "the start value is not saved as a choice");
        // Screen frames on: Integer, which leaves the frame its border.
        crate::settings::Settings { frames: crate::settings::Frames::Every, ..Default::default() }.save(&dir);
        assert_eq!(start("mastersystem", "a.sms"), integer);
    }

    #[test]
    fn over_the_game_starts_from_settings_and_a_console_or_game_choice_wins() {
        use crate::over_game::Level;
        let dir = TestDir::new("over-game-default");
        let over = |rom: &str| GameSettings::load(&dir, "gba", Path::new(rom)).effective()["over_game"].clone();
        assert_eq!(over("a.gba"), "off", "a new device: nothing over the game");
        crate::settings::Settings { over_game: Level::Sensors, ..Default::default() }.save(&dir);
        assert_eq!(over("a.gba"), "sensors");
        let mut s = GameSettings::load(&dir, "gba", Path::new("b.gba"));
        s.values.insert("over_game".into(), "fps".into());
        assert!(s.save_for_game());
        assert_eq!((over("b.gba").as_str(), over("a.gba").as_str()), ("fps", "sensors"), "a game's own choice wins");
        // Pixel Path (an Enthusiast's, with the pause menu's Pixel Path): drawn as saved; for everyone else the FPS line.
        crate::settings::Settings { over_game: Level::PixelPath, ..Default::default() }.save(&dir);
        assert_eq!(over("a.gba"), "fps", "Pixel Path without the pause menu's Pixel Path: FPS");
        std::fs::write(dir.join("curator.json"), br#"{"pixel_path": true}"#).unwrap();
        assert_eq!(over("a.gba"), "pixel");
    }

    #[test]
    fn show_fps_saved_for_a_console_or_a_game_reads_as_over_the_game() {
        let dir = TestDir::new("over-game-migrate");
        std::fs::create_dir_all(dir.join("game-settings/snes")).unwrap();
        std::fs::write(dir.join("game-settings/gba.json"), br#"{"show_fps": "on", "hk_pixel": "off", "rewind": "on"}"#).unwrap();
        std::fs::write(dir.join("game-settings/snes/Zelda.json"), br#"{"show_fps": "sensors"}"#).unwrap();
        std::fs::write(dir.join("game-settings/nes.json"), br#"{"show_fps": "pixel"}"#).unwrap();
        let load = |sys: &str, rom: &str| GameSettings::load(&dir, sys, Path::new(rom));
        let gba = load("gba", "x.gba");
        let v = gba.effective();
        assert_eq!((v["over_game"].as_str(), v["hk_over"].as_str(), v["rewind"].as_str()), ("fps", "off", "on"), "On is FPS; the shortcut stays off");
        assert!(!v.contains_key("show_fps") && !v.contains_key("hk_pixel"));
        assert_eq!(load("snes", "Zelda.sfc").effective()["over_game"], "sensors");
        assert_eq!(load("nes", "x.nes").effective()["over_game"], "fps", "Pixel Path is the FPS line without the pause menu's Pixel Path (0.4)");
        // Saved again, the file has the new keys only.
        let mut gba = gba;
        assert!(gba.save_for_console());
        let text = std::fs::read_to_string(dir.join("game-settings/gba.json")).unwrap();
        assert!(text.contains("\"over_game\": \"fps\"") && !text.contains("show_fps") && !text.contains("hk_pixel"), "{text}");
    }

    #[test]
    fn scummvm_fills_the_screen_instead_of_stepping_by_whole_numbers() {
        // A 320x200 adventure at Native stops at 3x (960 of 1240 px wide); smoothed to fit it fills the screen.
        let dir = TestDir::new("defaults-svm");
        let s = GameSettings::load(&dir, "scummvm", Path::new("x")).effective();
        assert_eq!((s["scaling"].as_str(), s["sharpness"].as_str(), s["effect"].as_str()), ("aspect", "crisp", "none"));
    }

    #[test]
    fn consoles_start_with_their_own_look() {
        let dir = TestDir::new("defaults");
        let effect = |sys: &str| GameSettings::load(&dir, sys, Path::new("x.rom")).effective()["effect"].clone();
        // A clean picture out of the box: no console starts with a screen effect.
        for sys in ["gbc", "gba", "snes", "megadrive-japan", "sg-1000", "atari2600", "neogeo", "ggh", "pokemini", "atarilynx", "n64"] {
            assert_eq!(effect(sys), "none", "{sys}");
        }
        for sys in ["segacd", "pcenginecd", "tg16cd", "psx", "n64", "psp", "dreamcast"] {
            let s = GameSettings::load(&dir, sys, Path::new("x.cue")).effective();
            assert_eq!((s["scaling"].as_str(), s["sharpness"].as_str()), ("aspect", "crisp"), "{sys}");
        }
        let frame = |sys: &str| GameSettings::load(&dir, sys, Path::new("x.rom")).effective()["frame"].clone();
        assert_eq!((frame("gba").as_str(), frame("gb").as_str(), frame("snes").as_str()), ("none", "none", "none"), "no frames out of the box");
        assert_eq!(GameSettings::load(&dir, "psx", Path::new("x.cue")).effective()["scaling"], "aspect");
        let nds = GameSettings::load(&dir, "nds", Path::new("x.nds")).effective();
        assert_eq!((nds["scaling"].as_str(), nds["sharpness"].as_str(), nds["effect"].as_str(), nds["frame"].as_str()), ("aspect", "crisp", "none", "none"));
    }

    #[test]
    fn frames_offer_every_style_and_keep_their_defaults() {
        let frame = setting("frame").unwrap();
        let values: Vec<&str> = frame.choices.iter().map(|c| c.value).collect();
        assert_eq!(
            values,
            ["none", "auto", "console", "ambient", "brick", "pocket", "shell", "wide", "clamshell", "twin", "gloss", "crt", "studio", "portable-tv", "woodgrain", "arcade", "glow"]
        );
        // Every value means a frame to pocket-core, and every finish is one its frame knows.
        for v in &values {
            assert!(*v == "none" || crate::video::FrameMode::parse(v) != crate::video::FrameMode::None, "{v}");
        }
        use crate::bezel::{BrickColour, ClamFinish, SlimFinish};
        let finishes = |key: &str| setting(key).unwrap().choices.iter().map(|c| c.value).collect::<Vec<_>>();
        assert_eq!(finishes("frame_brick"), BrickColour::ALL.iter().map(|f| f.value()).collect::<Vec<_>>());
        assert_eq!(finishes("frame_pocket"), SlimFinish::ALL.iter().map(|f| f.value()).collect::<Vec<_>>());
        assert_eq!(finishes("frame_clamshell"), ClamFinish::ALL.iter().map(|f| f.value()).collect::<Vec<_>>());
        assert!(setting("frame_swan").is_none() && setting("frame_watch").is_none(), "Swan and Watch have no finish rows");
        let scaling: Vec<&str> = setting("scaling").unwrap().choices.iter().map(|c| c.value).collect();
        assert_eq!(scaling, ["native", "integer-smaller", "aspect", "fullscreen"]);
        let colours: Vec<&str> = setting("frame_colour").unwrap().choices.iter().map(|c| c.value).collect();
        assert_eq!(colours, ["grey", "indigo", "clear-purple", "atomic-purple", "black", "white", "glacier"]);
        // Out of the box no console has a frame (Settings → Screen frames: Off).
        let dir = TestDir::new("framedefaults");
        for (sys, want) in [("gba", "none"), ("gbc", "none"), ("gb", "none"), ("snes", "none"), ("nes", "none"), ("psx", "none")] {
            let v = GameSettings::load(&dir, sys, Path::new("x.rom")).effective();
            assert_eq!(v["frame"], want, "{sys}");
            assert_ne!(v["scaling"], "integer-smaller", "{sys}");
            assert_eq!((v["frame_colour"].as_str(), v["frame_tv"].as_str()), ("grey", "plastic"));
        }
    }

    #[test]
    fn resolution_is_the_render_scale_row_and_stays_out_where_the_handheld_was_not_measured() {
        let row = setting(crate::render_scale::KEY).expect("Picture has Resolution");
        assert_eq!(row.name, "Resolution", "the same row name as PS2, GameCube, Wii and Xbox");
        assert_eq!(row.choices.iter().map(|c| c.value).collect::<Vec<_>>(), crate::render_scale::VALUES);
        assert!(row.desc.ends_with("Applies on next launch."));
        assert!(GROUPS.iter().find(|g| g.name == "Picture").unwrap().settings.iter().any(|s| s.key == row.key));
        // This test machine is no handheld (`device::current` has no model): no row, no starting value, no value offered,
        // so a console's Picture page and what pocket-core is given stay as they were. The handhelds' numbers are
        // `render_scale`'s tests; these are the places the page asks.
        if crate::device::current().model.is_none() {
            for sys in ["n64", "psp", "dreamcast", "gba", "psx"] {
                assert!(!applies_in(row.key, sys, false), "{sys}");
                assert_eq!(console_default(sys, row.key), None, "{sys}");
                assert!(!offered_in(row, "2", sys, false), "{sys}");
            }
        }
        // The Handheld view's Game options page lists only the rows it hands the player (`ANDROID_PLAYER_SETTINGS`); the player's
        // own Options page has Resolution (`pause_options::picture_rows`).
        assert!(!applies_in(row.key, "n64", true), "not on the Handheld view's Game options page");
        let picture = GROUPS.iter().find(|g| g.name == "Picture").unwrap();
        assert!(picture.visible(None).iter().all(|s| s.key != row.key), "no console known: no Resolution row");
    }

    #[test]
    fn sub_choices_show_only_under_their_frame() {
        let dir = TestDir::new("subchoice");
        let picture = GROUPS.iter().find(|g| g.name == "Picture").unwrap();
        let keys = |s: &GameSettings| picture.visible(Some(s)).iter().map(|s| s.key).collect::<Vec<_>>();
        let mut s = GameSettings::load(&dir, "gba", Path::new("x.gba"));
        assert_eq!(keys(&s), ["scaling", "look", "frame", "orientation"]);
        s.values.insert("frame".into(), "shell".into());
        assert_eq!(keys(&s), ["scaling", "look", "frame", "frame_colour", "orientation"]);
        s.values.insert("frame".into(), "crt".into());
        assert_eq!(keys(&s), ["scaling", "look", "frame", "frame_tv", "orientation"]);
        for (frame, sub) in [("brick", "frame_brick"), ("pocket", "frame_pocket"), ("clamshell", "frame_clamshell")] {
            s.values.insert("frame".into(), frame.into());
            assert_eq!(keys(&s), ["scaling", "look", "frame", sub, "orientation"], "{frame}");
        }
        for frame in ["wide", "twin", "gloss", "studio", "portable-tv", "woodgrain"] {
            s.values.insert("frame".into(), frame.into());
            assert_eq!(keys(&s).len(), 4, "{frame} has no sub-choice");
        }
        assert_eq!(picture.visible(None).len(), 4, "defaults: Look Clean, frame None, no sub-choice");
        let snes = GameSettings::load(&dir, "snes", Path::new("x.sfc"));
        // Always: scaling, look, frame, orientation; the frame's colour; Sharpness and Effect under Custom (pt_strength and LCD colours are handheld-only).
        assert_eq!(picture.max_rows(Some(&snes)), 7, "a frame's colour, Custom's two rows; handheld LCD options stay off TV consoles");
        assert_eq!(picture.max_rows(Some(&s)), 9, "the GBA: pt_strength and LCD colours beside Custom's rows");
        s.values.insert("effect".into(), "grid".into());
        assert_eq!(keys(&s), ["scaling", "look", "lcd_colour", "frame", "orientation"], "LCD colours under the LCD grid look");
        assert_eq!(picture.visible(Some(&snes)).len(), 4);
        let extras = GROUPS.iter().find(|g| g.name == "Speed, rumble, fan").unwrap();
        assert_eq!(extras.max_rows(None), extras.settings.len());
    }

    fn look_of(s: &GameSettings) -> &'static str {
        s.value_of(LOOK)
    }

    fn visible_keys(s: &GameSettings) -> Vec<&'static str> {
        GROUPS.iter().find(|g| g.name == "Picture").unwrap().visible(Some(s)).iter().map(|s| s.key).collect()
    }

    /// Every saved pair of sharpness and effect, on a handheld and a TV console: the Look shown, the rows open, and the values
    /// the picture is drawn with (what `VideoSettings` reads) untouched by showing it.
    #[test]
    fn every_saved_pair_shows_a_look_or_custom_and_no_picture_value_changes() {
        let dir = TestDir::new("look-derive");
        std::fs::create_dir_all(dir.join("game-settings")).unwrap();
        let want = |sys: &str, s: &str, e: &str| -> &'static str {
            match (s, e) {
                (_, "none") if s != "soft" => "clean",
                ("soft", "none") => "soft",
                ("soft", _) => "custom",
                (_, "smooth") => "smooth",
                (_, "softglow") => "bloom",
                (_, "grid") if crate::look::kind(sys) == crate::look::Kind::Handheld => "lcd",
                (_, "simpletex") if crate::look::kind(sys) == crate::look::Kind::Handheld => "simpletex",
                (_, "pixeltrans") if crate::look::kind(sys) == crate::look::Kind::Handheld => "pixeltrans",
                (_, "phosphor") if crate::look::kind(sys) == crate::look::Kind::Tv => "phosphor",
                (_, "scanlines") if crate::look::kind(sys) == crate::look::Kind::Tv => "scanlines",
                (_, "crt") if crate::look::kind(sys) == crate::look::Kind::Tv => "oldtv",
                (_, "trinitron") if crate::look::kind(sys) == crate::look::Kind::Tv => "trinitron",
                _ => "custom",
            }
        };
        for sys in ["gb", "gba", "nds", "snes", "psx"] {
            for sharpness in ["sharp", "crisp", "soft"] {
                for effect in ["none", "grid", "simpletex", "pixeltrans", "phosphor", "scanlines", "crt", "trinitron", "softglow", "smooth"] {
                    std::fs::write(dir.join(format!("game-settings/{sys}.json")), format!(r#"{{"sharpness": "{sharpness}", "effect": "{effect}"}}"#)).unwrap();
                    let mut s = GameSettings::load(&dir, sys, Path::new("x.rom"));
                    let before = s.effective();
                    assert_eq!(look_of(&s), want(sys, sharpness, effect), "{sys} {sharpness}+{effect}");
                    let keys = visible_keys(&s);
                    assert_eq!(keys.contains(&"sharpness") && keys.contains(&"effect"), look_of(&s) == "custom", "{sys} {sharpness}+{effect}: Custom opens the rows");
                    // Only a look shows; nothing is written or changed by reading, painting or opening the page.
                    s.close_custom();
                    assert_eq!(s.effective(), before, "{sys} {sharpness}+{effect}");
                    assert_eq!((before["sharpness"].as_str(), before["effect"].as_str()), (sharpness, effect));
                    assert!(!before.contains_key(LOOK), "look is no saved value");
                }
            }
        }
    }

    #[test]
    fn console_starts_show_clean_and_restore_defaults_is_not_crisp() {
        let dir = TestDir::new("look-starts");
        for sys in ["gb", "gba", "snes", "nes", "psx", "n64", "nds", "scummvm"] {
            let s = GameSettings::load(&dir, sys, Path::new("x.rom"));
            assert_eq!(look_of(&s), "clean", "{sys} starts on Clean, never Custom");
            assert!(!visible_keys(&s).contains(&"sharpness"), "{sys}");
        }
        let mut s = GameSettings::load(&dir, "gb", Path::new("x.gb"));
        assert_eq!(s.effective()["sharpness"], "sharp");
        s.step(setting(LOOK).unwrap(), 1);
        s.step(setting(LOOK).unwrap(), -1);
        assert_eq!(s.effective()["sharpness"], "crisp", "choosing Clean writes its canonical form");
        s.restore_defaults();
        assert_eq!((s.effective()["sharpness"].as_str(), s.effective()["effect"].as_str()), ("sharp", "none"), "Restore defaults keeps the console's own start");
        assert_eq!(look_of(&s), "clean");
    }

    #[test]
    fn choosing_a_look_writes_the_two_keys_and_custom_writes_nothing() {
        let dir = TestDir::new("look-step");
        let look = setting(LOOK).unwrap();
        let mut s = GameSettings::load(&dir, "snes", Path::new("x.sfc"));
        // Right from Clean: Smooth, Soft, Bloom, (handheld looks left out), CRT Phosphor, Scanlines, Old TV, Trinitron, Custom.
        let mut walk = Vec::new();
        for _ in 0..9 {
            let changed = s.step(look, 1);
            walk.push((look_of(&s), changed.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ")));
        }
        assert_eq!(
            walk,
            [
                ("smooth", "sharpness=crisp effect=smooth".to_string()),
                ("soft", "sharpness=soft effect=none".into()),
                ("bloom", "sharpness=crisp effect=softglow".into()),
                ("phosphor", "sharpness=crisp effect=phosphor".into()),
                ("scanlines", "sharpness=crisp effect=scanlines".into()),
                ("oldtv", "sharpness=crisp effect=crt".into()),
                ("trinitron", "sharpness=crisp effect=trinitron".into()),
                ("custom", String::new()),
                ("clean", "sharpness=crisp effect=none".into()),
            ]
        );
        assert_eq!(s.values["effect"], "none");
        // Custom: nothing is written, the picture stays as it is, the rows open.
        let mut s = GameSettings::load(&dir, "snes", Path::new("y.sfc"));
        s.values.insert("sharpness".into(), "crisp".into());
        s.values.insert("effect".into(), "trinitron".into());
        let before = s.values.clone();
        assert_eq!(look_of(&s), "trinitron");
        assert!(s.step(look, 1).is_empty(), "Trinitron → Custom");
        assert_eq!((look_of(&s), &s.values), ("custom", &before), "writes nothing, the old look's values stay");
        assert_eq!(visible_keys(&s), ["scaling", "look", "sharpness", "effect", "frame", "orientation"]);
        // Edited to match a look, it stays Custom while the page is open: no row folds away under the cursor.
        let (sharpness, effect) = (setting("sharpness").unwrap(), setting("effect").unwrap());
        for _ in 0..7 {
            s.step(effect, -1);
        }
        assert_eq!(s.values["effect"], "none");
        s.step(sharpness, 1);
        s.step(sharpness, -1);
        assert_eq!((look_of(&s), s.values["sharpness"].as_str()), ("custom", "crisp"));
        assert!(visible_keys(&s).contains(&"effect"));
        // Opened again, the values decide.
        s.close_custom();
        assert_eq!(look_of(&s), "clean");
    }

    #[test]
    fn the_lcd_grid_look_takes_the_gba_colours_and_keeps_its_name_without_them() {
        let dir = TestDir::new("look-lcd");
        let look = setting(LOOK).unwrap();
        let mut gba = GameSettings::load(&dir, "gba", Path::new("x.gba"));
        // Clean → Smooth → Soft → Bloom → LCD grid.
        let changed: Vec<_> = (0..4).flat_map(|_| gba.step(look, 1)).collect();
        assert_eq!(gba.value_of(LOOK), "lcd");
        assert_eq!(changed.iter().rev().take(3).map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>(), ["lcd_colour=on", "effect=grid", "sharpness=sharp"]);
        assert_eq!(visible_keys(&gba), ["scaling", "look", "lcd_colour", "frame", "orientation"]);
        gba.values.insert("lcd_colour".into(), "off".into());
        assert_eq!(gba.value_of(LOOK), "lcd", "turning the colours off leaves the Look");
        assert_eq!(describe(look, Some(&gba)), "Thin lines between the pixels, like a handheld's screen.");
        gba.values.insert("lcd_colour".into(), "on".into());
        assert!(describe(look, Some(&gba)).ends_with("in the GBA screen's colours."));
        // Other consoles have no colours row; a gb has the grid but no lcd_colour.
        let mut gb = GameSettings::load(&dir, "gb", Path::new("x.gb"));
        let changed: Vec<_> = (0..4).flat_map(|_| gb.step(look, 1)).collect();
        assert_eq!(gb.value_of(LOOK), "lcd");
        assert!(changed.iter().all(|(k, _)| *k != "lcd_colour"));
        assert!(!visible_keys(&gb).contains(&"lcd_colour"));
        // Custom with either handheld LCD effect shows the row too, beside Sharpness and Effect.
        let mut custom = GameSettings::load(&dir, "gba", Path::new("c.gba"));
        custom.values.insert("effect".into(), "grid".into());
        custom.values.insert("sharpness".into(), "soft".into());
        assert_eq!(visible_keys(&custom), ["scaling", "look", "sharpness", "effect", "lcd_colour", "frame", "orientation"]);
        custom.values.insert("effect".into(), "simpletex".into());
        assert_eq!(visible_keys(&custom), ["scaling", "look", "sharpness", "effect", "lcd_colour", "frame", "orientation"]);
        custom.values.insert("effect".into(), "pixeltrans".into());
        assert_eq!(visible_keys(&custom), ["scaling", "look", "sharpness", "effect", "pt_strength", "lcd_colour", "frame", "orientation"]);
        // Next step from LCD grid on GBA is SimpleTex: crisp + simpletex + lcd_colour on, and toggling lcd_colour keeps SimpleTex.
        let step_st = gba.step(look, 1);
        assert_eq!(gba.value_of(LOOK), "simpletex");
        assert_eq!(step_st.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>(), ["sharpness=crisp", "effect=simpletex", "lcd_colour=on"]);
        assert_eq!(visible_keys(&gba), ["scaling", "look", "lcd_colour", "frame", "orientation"]);
        assert!(describe(look, Some(&gba)).ends_with("in the GBA screen's colours."));
        gba.values.insert("lcd_colour".into(), "off".into());
        assert_eq!(gba.value_of(LOOK), "simpletex");
        assert_eq!(describe(look, Some(&gba)), "Bright LCD texture and fine pixel grid, sharp at any scale.");
        // Next step from SimpleTex on GBA is Pixel Transparency: crisp + pixeltrans + lcd_colour on, showing pt_strength too.
        let step_pt = gba.step(look, 1);
        assert_eq!(gba.value_of(LOOK), "pixeltrans");
        assert_eq!(step_pt.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>(), ["sharpness=crisp", "effect=pixeltrans", "lcd_colour=on"]);
        assert_eq!(visible_keys(&gba), ["scaling", "look", "pt_strength", "lcd_colour", "frame", "orientation"]);
        assert_eq!(gba.value_of("pt_strength"), "authentic", "default Pixel Transparency strength is Authentic");
        // Stepping pt_strength cycles Authentic -> Strong -> Subtle -> Authentic and persists cleanly.
        let pt_row = setting("pt_strength").unwrap();
        assert_eq!(gba.step(pt_row, 1), vec![("pt_strength", "strong".to_string())]);
        assert_eq!(gba.step(pt_row, 1), vec![("pt_strength", "subtle".to_string())]);
        assert!(gba.save_for_game());
        let reloaded = GameSettings::load(&dir, "gba", Path::new("x.gba"));
        assert_eq!(reloaded.value_of("pt_strength"), "subtle");
        assert_eq!(visible_keys(&reloaded), ["scaling", "look", "pt_strength", "lcd_colour", "frame", "orientation"]);
        assert!(describe(look, Some(&gba)).ends_with("in the GBA screen's colours."));
        gba.values.insert("lcd_colour".into(), "off".into());
        assert_eq!(gba.value_of(LOOK), "pixeltrans");
        assert_eq!(describe(look, Some(&gba)), "Reflective LCD backing with soft pixel shadows and a fine grid.");
    }

    /// A game's file replaces the console's whole (no key-by-key fallback): the Look follows the file that is used.
    #[test]
    fn the_look_follows_the_file_in_use_game_over_console_over_defaults() {
        let dir = TestDir::new("look-files");
        std::fs::create_dir_all(dir.join("game-settings/gb")).unwrap();
        std::fs::write(dir.join("game-settings/gb.json"), br#"{"effect": "grid", "sharpness": "crisp"}"#).unwrap();
        std::fs::write(dir.join("game-settings/gb/Tetris.json"), br#"{"sharpness": "soft"}"#).unwrap();
        std::fs::write(dir.join("game-settings/gb/Empty.json"), b"{}").unwrap();
        let look = |rom: &str| look_of(&GameSettings::load(&dir, "gb", Path::new(rom)));
        assert_eq!(look("Other.gb"), "lcd", "the console's file");
        assert_eq!(look("Tetris.gb"), "soft", "the game's file replaces it: soft + the default effect");
        assert_eq!(look("Empty.gb"), "clean", "an empty game file is still the game's");
        assert_eq!(look_of(&GameSettings::load(&TestDir::new("look-none"), "psx", Path::new("a.cue"))), "clean");
    }

    #[test]
    fn the_custom_rows_describe_their_value_and_the_looks_are_all_described() {
        let dir = TestDir::new("look-desc");
        let mut s = GameSettings::load(&dir, "snes", Path::new("x.sfc"));
        let (sharpness, effect) = (setting("sharpness").unwrap(), setting("effect").unwrap());
        s.values.insert("sharpness".into(), "crisp".into());
        assert_eq!(describe(sharpness, Some(&s)), "Even pixels at any scale; matches Sharp at Integer scaling.");
        for _ in 0..8 {
            s.step(effect, 1);
        }
        assert_eq!(s.value_of("effect"), "softglow");
        assert_eq!(describe(effect, Some(&s)), "Soft glow around bright highlights; crisp elsewhere.");
        for sh in sharpness.choices {
            assert!(value_descs("sharpness").iter().any(|(v, _)| *v == sh.value), "{}", sh.value);
        }
        for e in effect.choices {
            assert!(value_descs("effect").iter().any(|(v, _)| *v == e.value), "{}", e.value);
        }
        // Names of the Custom rows, and the labels the player reads (the shader's words are the saved strings).
        let labels: Vec<_> = effect.choices.iter().map(|c| c.label).collect();
        assert_eq!(labels, ["None", "LCD grid", "SimpleTex", "Pixel Transparency", "CRT Phosphor", "Scanlines", "Old TV", "Trinitron", "Bloom", "Smooth"]);
        assert_eq!(setting(LOOK).unwrap().choices.iter().map(|c| c.value).collect::<Vec<_>>(), look::ALL.iter().map(|l| l.value()).collect::<Vec<_>>());
        assert!(indented(sharpness) && indented(effect) && !indented(setting(LOOK).unwrap()) && !indented(setting("frame_colour").unwrap()));
        let picture = GROUPS.iter().find(|g| g.name == "Picture").unwrap();
        assert!(picture.descs().len() > 15, "every explanation counts for the room under the list");
    }

    /// Over the game's shortcut is there for everyone, its Pixel Path level since 0.4 only with the pause menu's Pixel
    /// Path (`curator.json`'s `pixel_path`, the Enthusiast profile's): without it the Options row walks Off, FPS and
    /// FPS + sensors.
    #[test]
    fn over_the_game_offers_pixel_path_only_with_the_pause_menus_pixel_path() {
        let dir = TestDir::new("over-game-levels");
        let over = setting("over_game").unwrap();
        let shortcuts = GROUPS.iter().find(|g| g.name == "Shortcuts").unwrap();
        let walk = |s: &mut GameSettings| -> Vec<String> {
            (0..4)
                .map(|_| {
                    s.step(over, 1);
                    s.values["over_game"].clone()
                })
                .collect()
        };
        let mut s = GameSettings::load(&dir, "gba", Path::new("x.gba"));
        assert_eq!(walk(&mut s), ["fps", "sensors", "off", "fps"]);
        s.step(over, -1);
        assert_eq!(s.values["over_game"], "off", "left goes back");
        s.step(over, -1);
        assert_eq!(s.values["over_game"], "sensors", "and past Pixel Path");
        std::fs::write(dir.join("curator.json"), br#"{"pixel_path": true}"#).unwrap();
        let mut s = GameSettings::load(&dir, "gba", Path::new("x.gba"));
        assert_eq!(walk(&mut s), ["fps", "sensors", "pixel", "off"]);
        s.step(over, -1);
        assert_eq!(s.values["over_game"], "pixel", "left goes back");
        std::fs::remove_file(dir.join("curator.json")).unwrap();
        let loaded = GameSettings::load(&dir, "gba", Path::new("x.gba"));
        assert!(shortcuts.visible(Some(&loaded)).iter().any(|s| s.key == "hk_over"));
        assert_eq!(loaded.effective()["over_game"], "off", "starts off");
        // The Options' choices are the levels, with their names.
        let levels: Vec<(&str, &str)> = crate::over_game::Level::ALL.iter().map(|l| (l.value(), l.label())).collect();
        assert_eq!(over.choices.iter().map(|c| (c.value, c.label)).collect::<Vec<_>>(), levels);
    }

    #[test]
    fn console_frames_are_offered_for_their_console_only() {
        let dir = TestDir::new("twin");
        let frame = setting("frame").unwrap();
        // Walking right through the list from None shows only what the console may have.
        let walk = |system: &str| {
            let mut s = GameSettings::load(&dir, system, Path::new("x.rom"));
            let mut seen = vec![];
            loop {
                s.step(frame, 1);
                if s.values["frame"] == "none" {
                    break;
                }
                seen.push(s.values["frame"].clone());
            }
            seen.retain(|v| ["brick", "pocket", "shell", "wide", "clamshell", "twin", "gloss"].contains(&v.as_str()));
            seen
        };
        assert_eq!(walk("nds"), ["twin"]);
        assert_eq!(walk("gba"), ["wide", "clamshell"]);
        assert_eq!(walk("gb"), ["brick", "pocket", "shell"]);
        assert_eq!(walk("gbc"), ["brick", "pocket", "shell"]);
        assert_eq!(walk("psp"), ["gloss"]);
        assert!(walk("snes").is_empty() && walk("psx").is_empty());
        // Swan, Watch and Goggles left the list: a saved one reads as Auto, in the menu and for pocket-core.
        let mut s = GameSettings::load(&dir, "wonderswan", Path::new("x.ws"));
        for old in ["swan", "watch", "goggles"] {
            s.values.insert("frame".into(), old.into());
            assert_eq!(frame.choices[s.index(frame)].value, "auto", "{old}");
            assert_eq!(s.effective()["frame"], "auto", "{old}");
            assert!(crate::video::VideoSettings::from_values(&s.effective()).fixed_style("wonderswan").is_none());
        }
        // Old and hand-made settings files keep working: a saved Twin elsewhere stays as it is.
        let mut s = GameSettings::load(&dir, "gba", Path::new("x.gba"));
        s.values.insert("frame".into(), "twin".into());
        assert_eq!(frame.choices[s.index(frame)].value, "twin");
        let old: BTreeMap<String, String> = [("frame", "shell"), ("frame_colour", "indigo")].iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let v = crate::video::VideoSettings::from_values(&old);
        assert_eq!(v.fixed_style("gb"), Some(crate::bezel::Style::Shell(crate::bezel::Colourway::Indigo)), "an explicit Shell stays Shell");
    }

    #[test]
    fn run_ahead_is_offered_for_light_systems_only_and_starts_off() {
        let dir = TestDir::new("runahead-rows");
        let extras = GROUPS.iter().find(|g| g.name == "Speed, rumble, fan").unwrap();
        let has = |sys: &str| extras.visible(Some(&GameSettings::load(&dir, sys, Path::new("x.rom")))).iter().any(|s| s.key == "run_ahead");
        for sys in ["nes", "snes", "gb", "gbc", "gba", "megadrive", "mastersystem", "gamegear", "pcengine"] {
            assert!(has(sys), "{sys}");
            assert_eq!(GameSettings::load(&dir, sys, Path::new("x.rom")).effective()["run_ahead"], "off", "{sys}");
        }
        for sys in ["n64", "psp", "psx", "nds", "dreamcast", "pc", "scummvm"] {
            assert!(!has(sys), "{sys}");
        }
        assert_eq!(extras.visible(None).len(), extras.settings.len(), "without settings every row");
        let values: Vec<&str> = setting("run_ahead").unwrap().choices.iter().map(|c| c.value).collect();
        assert_eq!(values, ["off", "1", "2"]);
    }

    /// Per game over per console over Settings > Playing > Performance & fan (which has no run-ahead) over the default.
    #[test]
    fn run_ahead_follows_game_then_console_then_default() {
        let dir = TestDir::new("runahead-levels");
        let (rom, other) = (Path::new("/roms/snes/A.smc"), Path::new("/roms/snes/B.smc"));
        let ra = setting("run_ahead").unwrap();
        let value = |rom: &Path| GameSettings::load(&dir, "snes", rom).effective()["run_ahead"].clone();
        // The global page's file (performance.json) is there and sets other things: run-ahead stays at its default.
        let mut prefs = crate::perf_fan::Prefs::load(&dir);
        prefs.games_performance = crate::power::Performance::Performance;
        assert!(prefs.save(&dir));
        assert_eq!(value(rom), "off");
        let mut s = GameSettings::load(&dir, "snes", rom);
        s.step(ra, 1);
        assert!(s.save_for_console());
        assert_eq!((value(rom).as_str(), value(other).as_str()), ("1", "1"), "the console's value for every game");
        let mut s = GameSettings::load(&dir, "snes", rom);
        s.step(ra, 1);
        assert!(s.save_for_game());
        assert_eq!((value(rom).as_str(), value(other).as_str()), ("2", "1"), "this game's own");
        assert_eq!(GameSettings::load(&dir, "snes", rom).effective()["performance"], "performance", "the global page still reaches the game");
        GameSettings::load(&dir, "snes", rom).restore_defaults();
        assert_eq!(value(rom), "off");
    }

    #[test]
    fn screen_orientation_is_saved_per_game_or_per_console_and_starts_normal() {
        let dir = TestDir::new("orientation");
        let o = setting("orientation").unwrap();
        let values = |c: &[Choice]| c.iter().map(|c| c.value).collect::<Vec<_>>();
        assert_eq!(values(o.choices), ["normal", "left", "right"]);
        let (shmup, other) = (Path::new("/roms/wonderswan/Judgement Silversword.ws"), Path::new("/roms/wonderswan/Other.ws"));
        let mut s = GameSettings::load(&dir, "wonderswan", shmup);
        assert_eq!(s.effective()["orientation"], "normal", "every game starts upright");
        s.step(o, 1);
        assert!(s.save_for_game());
        let read = |rom: &Path| crate::video::VideoSettings::load(&dir, "wonderswan", rom).orientation;
        assert_eq!(read(shmup), crate::video::Orientation::Left, "Turned left kept for this game");
        assert_eq!(read(other), crate::video::Orientation::Normal, "and for it alone");
        let mut c = GameSettings::load(&dir, "wonderswan", other);
        c.step(o, -1);
        assert!(c.save_for_console());
        assert_eq!(read(other), crate::video::Orientation::Right, "Turned right for the console");
        assert_eq!(read(shmup), crate::video::Orientation::Left, "the game's own file still wins");
    }

    #[test]
    fn game_overrides_console_and_restore_clears_both() {
        let dir = TestDir::new("opts");
        let rom = Path::new("/roms/gbc/Game.gbc");
        let scaling = setting("scaling").unwrap();

        let mut s = GameSettings::load(&dir, "gbc", rom);
        assert_eq!(s.level, Level::Defaults);
        assert_eq!(s.index(scaling), 0);
        s.step(scaling, 1);
        assert!(s.save_for_console());

        let mut s = GameSettings::load(&dir, "gbc", rom);
        assert_eq!((s.level, s.index(scaling)), (Level::Console, 1));
        s.step(scaling, -2);
        assert!(s.save_for_game());
        assert_eq!(GameSettings::load(&dir, "gbc", rom).index(scaling), 3, "wraps and the game file wins");

        s.restore_defaults();
        assert_eq!(GameSettings::load(&dir, "gbc", rom).level, Level::Defaults);
    }

    /// Found on the Mini V2 (2026-10-25): Extras → Over the game and Picture → Screen orientation changed, the page
    /// left, the game kept the change, but the page opened again showed the saved value and stepped on from it.
    #[test]
    fn a_change_not_saved_is_what_the_pages_show_when_the_menu_opens_again() {
        let dir = TestDir::new("opts-session");
        let rom = Path::new("/roms/wonderswan/Judgement Silversword.ws");
        let label = |s: &GameSettings, key: &str| {
            let set = setting(key).unwrap();
            set.choices[s.index(set)].label
        };
        let mut session = Session::default();
        let mut menu = session.open(&dir, "wonderswan", rom);
        assert_eq!((label(&menu, "orientation"), label(&menu, "over_game")), ("Normal", "Off"));
        menu.step(setting("orientation").unwrap(), 1);
        menu.step(setting("over_game").unwrap(), 1);
        session.keep(&menu);
        // Back to the game, then the menu again.
        let mut menu = session.open(&dir, "wonderswan", rom);
        assert_eq!((label(&menu, "orientation"), label(&menu, "over_game")), ("Turned left", "FPS"), "what the game uses now");
        assert_eq!(menu.level, Level::Defaults, "nothing was saved");
        menu.step(setting("orientation").unwrap(), 1);
        menu.step(setting("over_game").unwrap(), -1);
        assert_eq!((label(&menu, "orientation"), label(&menu, "over_game")), ("Turned right", "Off"), "stepped on from there");
        session.keep(&menu);
        // Not saved: the next start of the game begins from the files.
        let start = Session::default().open(&dir, "wonderswan", rom);
        assert_eq!((label(&start, "orientation"), label(&start, "over_game")), ("Normal", "Off"));
        assert!(!dir.join("game-settings").exists(), "no file written");
        // Saved, changed again and left: the change shows, the level is the saved one.
        let mut menu = session.open(&dir, "wonderswan", rom);
        assert_eq!(label(&menu, "orientation"), "Turned right");
        assert!(menu.save_for_game());
        menu.step(setting("effect").unwrap(), 1);
        session.keep(&menu);
        let menu = session.open(&dir, "wonderswan", rom);
        assert_eq!((menu.level, label(&menu, "orientation"), label(&menu, "effect")), (Level::Game, "Turned right", "LCD grid"));
        assert_eq!(label(&Session::default().open(&dir, "wonderswan", rom), "effect"), "None", "the effect was not saved");
    }

    #[test]
    fn every_row_of_every_page_keeps_its_change_between_visits_to_the_menu() {
        let dir = TestDir::new("opts-session-all");
        // The GBA has every row (its LCD colours, run-ahead, Earlier).
        let rom = Path::new("/roms/gba/Game.gba");
        for group in GROUPS {
            for set in group.settings.iter().filter(|s| applies(s.key, "gba")) {
                for delta in [1, -1] {
                    let mut session = Session::default();
                    let mut menu = session.open(&dir, "gba", rom);
                    let before = menu.index(set);
                    menu.step(set, delta);
                    let changed = menu.index(set);
                    assert_ne!(before, changed, "{} steps", set.key);
                    // Custom only opens Sharpness and Effect for this visit; the Look is worked out again when the page opens.
                    if menu.look() == look::Look::Custom && set.key == LOOK {
                        continue;
                    }
                    session.keep(&menu);
                    let mut again = session.open(&dir, "gba", rom);
                    assert_eq!(again.index(set), changed, "{} > {} shows the change when it opens again", group.name, set.name);
                    again.step(set, delta);
                    menu.step(set, delta);
                    assert_eq!(again.index(set), menu.index(set), "{} steps on from the change", set.key);
                }
            }
        }
    }

    #[test]
    fn an_old_aspect_screen_choice_shows_as_fullscreen() {
        let dir = TestDir::new("opts-aspect");
        std::fs::create_dir_all(dir.join("game-settings")).unwrap();
        std::fs::write(dir.join("game-settings/gba.json"), br#"{"scaling": "aspect-screen"}"#).unwrap();
        let scaling = setting("scaling").unwrap();
        let s = GameSettings::load(&dir, "gba", Path::new("/roms/gba/Game.gba"));
        assert_eq!(scaling.choices[s.index(scaling)].value, "fullscreen");
    }
}
