//! Where a game's settings live, for both players: `<data>/game-settings/<system>.json` for the console and
//! `<data>/game-settings/<system>/<rom stem>.json` for one game, each a map of setting keys to values (Linux's words:
//! `scaling: native`, `effect: crt`, `frame_pocket: …`). The game's file wins over the console's; neither means the
//! defaults. pocket-ui and pocket-core on Linux read and write them through `options::GameSettings`, which adds the
//! setting rows, the defaults and Settings' globals on top; Android's player reads and writes the very same files with
//! this alone (the Handheld view's, so a change in its pause menu is the view's This game page's too).
//!
//! Until 18.11.2026 Android's player kept its own `picture/systems|games/*.json` (indexes) and the Handheld view translated
//! them back and forth (`android_handheld::picture_choice`, `picture_back`); the player's `picture::migrate_old` takes such a file over.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Keys kept apart from the picture: which display a game plays on (`second_display::PLAY_ON_KEY`). A game's own value
/// of one is no picture exception: only a nonempty file made up of separate keys inherits the console's picture. Each
/// separate key is inherited on its own, the game's value first, else the console's (`Files::read`). Before 0.11 a
/// display choice for one game copied every picture value of its console into the game's file, so later console
/// changes never reached that game again.
pub const SEPARATE: &[&str] = &["play_on"];

/// Keys resolved individually (`Game -> Console -> Default`) and never copied from the console file
/// into a game file unless explicitly overridden for that game. Customising one key (such as
/// `android_ff_key`) therefore never freezes later console-wide changes to the other keys.
pub const INHERIT_BY_KEY: &[&str] = &[
    "play_on",
    crate::android_hotkeys::FF_TRIGGER_KEY,
    crate::android_hotkeys::FF_MODE_KEY,
    crate::android_hotkeys::RW_TRIGGER_KEY,
];

/// True when a saved game settings map overrides the console's settings rather than holding only `SEPARATE` keys
/// (such as `play_on`). An empty game file explicitly resets every picture option to its default.
pub fn is_full_override(map: &BTreeMap<String, String>) -> bool {
    map.is_empty() || map.keys().any(|k| !SEPARATE.contains(&k.as_str()))
}

/// Where the values in use came from.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Level {
    Defaults,
    Console,
    Game,
}

/// One game's two files.
#[derive(Clone, Debug)]
pub struct Files {
    dir: PathBuf,
    system: String,
    game: String,
}

impl Files {
    pub fn new(data_dir: &Path, system: &str, rom: &Path) -> Self {
        let game = rom.file_stem().and_then(|s| s.to_str()).unwrap_or("game").to_string();
        Files { dir: data_dir.join("game-settings"), system: system.to_string(), game }
    }

    pub fn system(&self) -> &str {
        &self.system
    }

    pub fn game_file(&self) -> PathBuf {
        self.dir.join(&self.system).join(format!("{}.json", self.game))
    }

    pub fn console_file(&self) -> PathBuf {
        self.dir.join(format!("{}.json", self.system))
    }

    /// The values saved for the game, else for its console, and which; with the renames every reader needs.
    pub fn read(&self) -> (BTreeMap<String, String>, Level) {
        let read = |p: PathBuf| crate::fsutil::read_json_or_backup::<BTreeMap<String, String>>(&p);
        let (game, console) = (read(self.game_file()), read(self.console_file()));
        let (mut values, level) = match (&game, &console) {
            (Some(v), _) if is_full_override(v) => (v.clone(), Level::Game),
            (_, Some(v)) => (v.clone(), Level::Console),
            (_, None) => (BTreeMap::new(), Level::Defaults),
        };
        for key in INHERIT_BY_KEY {
            values.remove(*key);
            if let Some(v) = game.as_ref().and_then(|g| g.get(*key)).or_else(|| console.as_ref().and_then(|c| c.get(*key))) {
                values.insert((*key).to_string(), v.clone());
            }
        }
        // "Aspect screen" was dropped on 2026-10-24 (it always matched Fullscreen): an old choice shows as Fullscreen.
        if values.get("scaling").map(String::as_str) == Some("aspect-screen") {
            values.insert("scaling".into(), "fullscreen".into());
        }
        (values, level)
    }

    /// The values become the console's; the game's own file goes. False when the card refused.
    pub fn save_for_console(&self, values: &BTreeMap<String, String>) -> bool {
        crate::fsutil::write_json(&self.console_file(), values).is_ok()
            && crate::fsutil::remove_json(&self.game_file())
    }

    /// The values become this game's own. False when the card refused.
    pub fn save_for_game(&self, values: &BTreeMap<String, String>) -> bool {
        crate::fsutil::write_json(&self.game_file(), &self.own_values(values)).is_ok()
    }

    /// What a game's file keeps of `values` (`read`'s, maybe changed): any key in [`INHERIT_BY_KEY`]
    /// that the console set and the game had no override of stays inherited unless changed here.
    fn own_values(&self, values: &BTreeMap<String, String>) -> BTreeMap<String, String> {
        let read = |p: PathBuf| crate::fsutil::read_json_or_backup::<BTreeMap<String, String>>(&p);
        let (game, console) = (read(self.game_file()).unwrap_or_default(), read(self.console_file()).unwrap_or_default());
        let mut own = values.clone();
        for key in INHERIT_BY_KEY {
            if !game.contains_key(*key) && own.get(*key).is_some_and(|v| console.get(*key) == Some(v)) {
                own.remove(*key);
            }
        }
        own
    }

    /// Keeps the values where `level` says after a change (the console's file for `Console`, else the game's), written
    /// soon by the card writer so a menu doesn't wait. Returns the level they are kept at now.
    pub fn keep(&self, level: Level, values: &BTreeMap<String, String>) -> Level {
        if level == Level::Console {
            crate::fsutil::write_json_soon(&self.console_file(), values);
            Level::Console
        } else {
            crate::fsutil::write_json_soon(&self.game_file(), &self.own_values(values));
            Level::Game
        }
    }

    /// One game's own value of a separate key (`SEPARATE`), None to follow the console again: only that key changes in
    /// the game's file, nothing of the console's picture is copied in. A file left with nothing goes. False when the card
    /// refused.
    pub fn set_game_separate(&self, key: &str, value: Option<&str>) -> bool {
        debug_assert!(SEPARATE.contains(&key));
        let mut map = crate::fsutil::read_json_or_backup::<BTreeMap<String, String>>(&self.game_file()).unwrap_or_default();
        match value {
            Some(v) => map.insert(key.to_string(), v.to_string()),
            None => map.remove(key),
        };
        if map.is_empty() {
            crate::fsutil::remove_json(&self.game_file())
        } else {
            crate::fsutil::write_json(&self.game_file(), &map).is_ok()
        }
    }

    /// The game's own file goes (its console's, or the defaults, count again).
    pub fn forget_game(&self) {
        crate::fsutil::remove_json(&self.game_file());
    }

    /// Back to the built-in defaults: both files go.
    pub fn restore_defaults(&self) {
        crate::fsutil::remove_json(&self.game_file());
        crate::fsutil::remove_json(&self.console_file());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_console_write_preserves_the_game_and_its_backup() {
        let dir = crate::testutil::TestDir::new("game-settings-console-write");
        let files = Files::new(&dir, "gba", Path::new("Game.gba"));
        let old = BTreeMap::from([("scaling".into(), "native".into())]);
        let new = BTreeMap::from([("scaling".into(), "fullscreen".into())]);
        assert!(files.save_for_game(&old));
        assert!(files.save_for_game(&new));
        let backup = crate::fsutil::backup_path(&files.game_file());
        let backup_content = std::fs::read(&backup).unwrap();

        std::fs::create_dir(files.console_file()).unwrap();
        assert!(!files.save_for_console(&new));
        assert_eq!(files.read(), (new.clone(), Level::Game));
        assert_eq!(std::fs::read(&backup).unwrap(), backup_content);

        std::fs::remove_dir(files.console_file()).unwrap();
        assert!(files.save_for_console(&new));
        assert_eq!(files.read(), (new, Level::Console));
        assert!(!files.game_file().exists() && !backup.exists());
    }

    #[test]
    fn failed_game_cleanup_can_be_retried_after_the_console_write() {
        let dir = crate::testutil::TestDir::new("game-settings-console-cleanup");
        let files = Files::new(&dir, "gba", Path::new("Game.gba"));
        let game = BTreeMap::from([("scaling".into(), "native".into())]);
        let console = BTreeMap::from([("scaling".into(), "fullscreen".into())]);
        assert!(files.save_for_game(&game));
        let backup = crate::fsutil::backup_path(&files.game_file());
        std::fs::remove_file(&backup).unwrap();
        std::fs::create_dir(&backup).unwrap();

        assert!(!files.save_for_console(&console));
        assert_eq!(files.read(), (game, Level::Game));
        assert_eq!(crate::fsutil::read_json_or_backup(&files.console_file()), Some(console.clone()));

        std::fs::remove_dir(backup).unwrap();
        assert!(files.save_for_console(&console));
        assert_eq!(files.read(), (console, Level::Console));
    }

    /// 0.11: Aspect for the console, then "Play on: Lower screen" for one game only, then Integer for
    /// the console, a restart, and the display back for the game. Before, the game's display choice had copied Aspect
    /// into its own file and the game never saw Integer. The display choice is its own key now; a real picture exception
    /// of the game stays its own.
    #[test]
    fn a_display_choice_for_one_game_never_freezes_its_consoles_picture() {
        let dir = crate::testutil::TestDir::new("game-settings-play-on");
        let f = Files::new(&dir, "snes", Path::new("/roms/snes/Chrono Trigger.sfc"));
        let console = |scaling: &str, play_on: Option<&str>| {
            let mut m = BTreeMap::from([("scaling".to_string(), scaling.to_string())]);
            if let Some(p) = play_on { m.insert("play_on".into(), p.into()); }
            m
        };
        assert!(f.save_for_console(&console("aspect", None)));
        assert!(f.set_game_separate("play_on", Some("lower")));
        let only_display: BTreeMap<String, String> = crate::fsutil::read_json_or_backup(&f.game_file()).unwrap();
        assert_eq!(only_display, BTreeMap::from([("play_on".to_string(), "lower".to_string())]), "nothing of the console copied");
        assert_eq!(f.read(), (console("aspect", Some("lower")), Level::Console), "the picture is the console's");
        // The console changes its picture: the game follows, and keeps its own display.
        assert!(std::fs::write(f.console_file(), r#"{"scaling":"integer","play_on":"top"}"#).is_ok());
        let again = Files::new(&dir, "snes", Path::new("/roms/snes/Chrono Trigger.sfc"));
        assert_eq!(again.read(), (console("integer", Some("lower")), Level::Console), "after a restart too");
        // The display back to the console's: the game's file goes, the console's display counts.
        assert!(again.set_game_separate("play_on", None));
        assert!(!again.game_file().exists());
        assert_eq!(again.read(), (console("integer", Some("top")), Level::Console));
        // A real picture exception stays the game's own; its display still follows the console unless set.
        let own = BTreeMap::from([("scaling".to_string(), "native".to_string())]);
        assert!(again.save_for_game(&own));
        assert_eq!(again.read(), (console("native", Some("top")), Level::Game));
        assert!(again.set_game_separate("play_on", Some("lower")));
        assert_eq!(again.read(), (console("native", Some("lower")), Level::Game));
        assert!(again.set_game_separate("play_on", None));
        assert_eq!(again.read(), (console("native", Some("top")), Level::Game), "the exception survives the display reset");
        // Saving the game's picture again (a pause menu change) doesn't pin the console's display into the game.
        let (mut values, _) = again.read();
        values.insert("scaling".into(), "fullscreen".into());
        assert!(again.save_for_game(&values));
        let stored: BTreeMap<String, String> = crate::fsutil::read_json_or_backup(&again.game_file()).unwrap();
        assert!(!stored.contains_key("play_on"), "{stored:?}");
    }

    #[test]
    fn the_game_file_wins_and_keep_follows_the_level() {
        let dir = crate::testutil::TestDir::new("game-settings-files");
        let f = Files::new(&dir, "gba", Path::new("/roms/gba/Golden Sun.gba"));
        assert_eq!(f.read().1, Level::Defaults);
        let v: BTreeMap<String, String> = [("effect".to_string(), "crt".to_string())].into_iter().collect();
        assert!(f.save_for_console(&v));
        assert_eq!(f.read(), (v.clone(), Level::Console));
        let mut w = v.clone();
        w.insert("scaling".into(), "aspect-screen".into());
        assert!(f.save_for_game(&w));
        let (read, level) = f.read();
        assert_eq!((read["scaling"].as_str(), level), ("fullscreen", Level::Game), "the game's file, renamed value");
        assert_eq!(f.game_file(), dir.join("game-settings/gba/Golden Sun.json"));
        f.forget_game();
        assert_eq!(f.read().1, Level::Console);
        f.restore_defaults();
        assert_eq!(f.read().1, Level::Defaults);
    }

    #[test]
    fn full_override_distinguishes_separate_only_files_from_real_overrides() {
        assert!(is_full_override(&BTreeMap::new()), "empty game file resets picture to defaults");
        assert!(!is_full_override(&BTreeMap::from([("play_on".into(), "lower".into())])), "play_on alone inherits console");
        assert!(is_full_override(&BTreeMap::from([("play_on".into(), "lower".into()), ("scaling".into(), "native".into())])));
        assert!(is_full_override(&BTreeMap::from([("opt.mupen64plus-CountPerOp".into(), "1".into())])));
    }

    #[test]
    fn per_game_hotkey_override_keeps_other_console_hotkeys_live() {
        let dir = crate::testutil::TestDir::new("game-settings-hotkeys-inherit");
        let f = Files::new(&dir, "nds", Path::new("/roms/nds/HeartGold.nds"));
        let console = BTreeMap::from([
            ("scaling".into(), "native".into()),
            (crate::android_hotkeys::FF_TRIGGER_KEY.into(), "r2".into()),
            (crate::android_hotkeys::FF_MODE_KEY.into(), "hold".into()),
            (crate::android_hotkeys::RW_TRIGGER_KEY.into(), "l3".into()),
        ]);
        assert!(f.save_for_console(&console));

        // Game overrides ONLY android_ff_key; untouched console hotkeys must NOT be snapshotted into the game file.
        let (mut vals, _) = f.read();
        vals.insert(crate::android_hotkeys::FF_TRIGGER_KEY.into(), "r3".into());
        assert!(f.save_for_game(&vals));

        let stored_game: BTreeMap<String, String> = crate::fsutil::read_json_or_backup(&f.game_file()).unwrap();
        assert_eq!(stored_game.get(crate::android_hotkeys::FF_TRIGGER_KEY).map(String::as_str), Some("r3"));
        assert!(!stored_game.contains_key(crate::android_hotkeys::FF_MODE_KEY), "untouched console ff_mode must not be frozen: {stored_game:?}");
        assert!(!stored_game.contains_key(crate::android_hotkeys::RW_TRIGGER_KEY), "untouched console rw_key must not be frozen: {stored_game:?}");

        // Later console changes to ff_mode and rw_key immediately take effect for HeartGold.
        let updated_console: BTreeMap<String, String> = BTreeMap::from([
            ("scaling".into(), "native".into()),
            (crate::android_hotkeys::FF_TRIGGER_KEY.into(), "r2".into()),
            (crate::android_hotkeys::FF_MODE_KEY.into(), "toggle".into()),
            (crate::android_hotkeys::RW_TRIGGER_KEY.into(), "select_l2".into()),
        ]);
        assert!(crate::fsutil::write_json(&f.console_file(), &updated_console).is_ok());

        let (resolved, level) = f.read();
        assert_eq!(level, Level::Game);
        assert_eq!(resolved.get(crate::android_hotkeys::FF_TRIGGER_KEY).map(String::as_str), Some("r3"));
        assert_eq!(resolved.get(crate::android_hotkeys::FF_MODE_KEY).map(String::as_str), Some("toggle"));
        assert_eq!(resolved.get(crate::android_hotkeys::RW_TRIGGER_KEY).map(String::as_str), Some("select_l2"));
    }
}
