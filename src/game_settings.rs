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
    /// The values a menu was opened with while the card gave no answer about one of the files ([`Files::read`]).
    unclear: std::sync::Arc<std::sync::Mutex<Option<Unclear>>>,
}

/// A menu's values that may lack what is saved: only what the player changes in them counts.
#[derive(Debug)]
struct Unclear {
    /// The values as the menu opened with them, or as they were last saved.
    base: BTreeMap<String, String>,
    /// The menu's values as they last came by.
    last: BTreeMap<String, String>,
    /// The [`INHERIT_BY_KEY`] keys the player set in this menu.
    set: std::collections::BTreeSet<String>,
    /// Whose values the menu shows.
    level: Level,
}

impl Unclear {
    fn follow(&mut self, values: &BTreeMap<String, String>) {
        for (k, v) in values {
            if INHERIT_BY_KEY.contains(&k.as_str()) && self.last.get(k) != Some(v) {
                self.set.insert(k.clone());
            }
        }
        self.last = values.clone();
    }

    /// `saved` with what the player changed and no save has yet. A change that was taken back is none.
    fn onto(&self, mut saved: BTreeMap<String, String>) -> BTreeMap<String, String> {
        for (k, v) in &self.last {
            if self.base.get(k) != Some(v) {
                saved.insert(k.clone(), v.clone());
            }
        }
        for k in self.base.keys().filter(|k| !self.last.contains_key(*k)) {
            // Android's player leaves out what it takes for the console's (`INHERIT_BY_KEY`). Whose it is wasn't known.
            if !INHERIT_BY_KEY.contains(&k.as_str()) || self.set.contains(k) {
                saved.remove(k);
            }
        }
        saved
    }
}

type Saved = Option<BTreeMap<String, String>>;

impl Files {
    pub fn new(data_dir: &Path, system: &str, rom: &Path) -> Self {
        let game = rom.file_stem().and_then(|s| s.to_str()).unwrap_or("game").to_string();
        Files { dir: data_dir.join("game-settings"), system: system.to_string(), game, unclear: Default::default() }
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

    /// The values saved for the game, else for its console, and which; with the renames every reader needs. When the card
    /// gives no answer about one of the files, these are the ones to show, and a save takes over only what differs from them.
    pub fn read(&self) -> (BTreeMap<String, String>, Level) {
        use crate::fsutil::Kept;
        let mut unclear = false;
        let mut read = |p: PathBuf| match crate::fsutil::read_kept::<BTreeMap<String, String>>(&p) {
            Kept::Good(v) | Kept::Restored(v) => Some(v),
            Kept::Missing | Kept::Damaged => None,
            Kept::Unclear(shown) => {
                unclear = true;
                shown
            }
        };
        let (game, console) = (read(self.game_file()), read(self.console_file()));
        let (values, level) = Self::in_use(&game, &console);
        *self.unclear() = unclear.then(|| Unclear { base: values.clone(), last: values.clone(), set: Default::default(), level });
        (values, level)
    }

    fn unclear(&self) -> std::sync::MutexGuard<'_, Option<Unclear>> {
        self.unclear.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Whether the last [`read`](Self::read) had no answer about one of the files, so a menu may show other values than theirs.
    pub fn is_unclear(&self) -> bool {
        self.unclear().is_some()
    }

    /// Both files for a change to one of them: the game's, the console's. None: the card gives no answer about one, and
    /// nothing may be written (`fsutil::read_to_change`).
    fn saved(&self) -> Option<(Saved, Saved)> {
        Some((crate::fsutil::read_base(&self.game_file()).ok()?, crate::fsutil::read_base(&self.console_file()).ok()?))
    }

    /// What a save of `values` writes, with the files as they are: `values` themselves, after an unclear [`read`](Self::read)
    /// the saved ones with the player's changes, and then also the level those are at.
    fn to_save(&self, values: &BTreeMap<String, String>, (game, console): &(Saved, Saved)) -> (BTreeMap<String, String>, Option<Level>) {
        match self.unclear().as_ref() {
            None => (values.clone(), None),
            Some(u) => {
                let (saved, level) = Self::in_use(game, console);
                (u.onto(saved), Some(level))
            }
        }
    }

    /// Notes what of `values` the player changed, should the menu have opened with unclear ones: also when the save then has
    /// to wait, so the next one has it.
    fn follow(&self, values: &BTreeMap<String, String>) {
        if let Some(u) = self.unclear().as_mut() {
            u.follow(values);
        }
    }

    /// What was followed is saved now, at `level`: the next save goes on from there.
    fn caught_up(&self, level: Level) {
        if let Some(u) = self.unclear().as_mut() {
            u.base = u.last.clone();
            u.level = level;
        }
    }

    /// The values a game uses with these two files, and whose they are.
    fn in_use(game: &Saved, console: &Saved) -> (BTreeMap<String, String>, Level) {
        let (mut values, level) = match (game, console) {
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
        crate::core_options::rename_old_choices(&mut values);
        (values, level)
    }

    /// The values become the console's; the game's own file goes. False when the card refused, or gave no answer about
    /// what either file holds. Also when the game has values of its own after all, which the menu couldn't show: the player
    /// didn't mean those for every game.
    pub fn save_for_console(&self, values: &BTreeMap<String, String>) -> bool {
        self.follow(values);
        crate::fsutil::wait_for_writes(None);
        let Some(saved) = self.saved() else { return false };
        let (values, found) = self.to_save(values, &saved);
        let never_shown = |u: &Unclear| {
            let apart = |key: &&str| saved.0.as_ref().and_then(|g| g.get(*key)).is_some_and(|v| u.last.get(*key) != Some(v));
            u.level != Level::Game && (found == Some(Level::Game) || SEPARATE.iter().any(apart))
        };
        if self.unclear().as_ref().is_some_and(never_shown) {
            return false;
        }
        let ok = crate::fsutil::write_json(&self.console_file(), &values).is_ok()
            && crate::fsutil::remove_json(&self.game_file());
        if ok {
            self.caught_up(Level::Console);
        }
        ok
    }

    /// The values become this game's own. False as in [`save_for_console`](Self::save_for_console).
    pub fn save_for_game(&self, values: &BTreeMap<String, String>) -> bool {
        self.follow(values);
        crate::fsutil::wait_for_writes(None);
        let Some(saved) = self.saved() else { return false };
        let (values, _) = self.to_save(values, &saved);
        let ok = crate::fsutil::write_json(&self.game_file(), &Self::own_values(&values, &saved)).is_ok();
        if ok {
            self.caught_up(Level::Game);
        }
        ok
    }

    /// The values kept where `level` says, written now: [`keep`](Self::keep) for Android's player, a process of its own that
    /// may end with the menu. Whether that worked, and the level they are kept at. It is another one than `level` when the
    /// menu opened without an answer about the files and the game turns out to have its own values: then those got the change,
    /// the console's stay as they are, and the menu has to read again what it shows.
    pub fn keep_now(&self, level: Level, values: &BTreeMap<String, String>) -> (bool, Level) {
        self.follow(values);
        crate::fsutil::wait_for_writes(None);
        let at = |level| if level == Level::Console { Level::Console } else { Level::Game };
        let Some(saved) = self.saved() else { return (false, at(level)) };
        let (values, found) = self.to_save(values, &saved);
        let to = at(found.unwrap_or(level));
        let ok = if to == Level::Console {
            self.change_console(&values, &saved)
        } else {
            crate::fsutil::write_json(&self.game_file(), &Self::own_values(&values, &saved)).is_ok()
        };
        if ok {
            self.caught_up(to);
        }
        (ok, if ok { to } else { at(level) })
    }

    /// What a change kept for the console writes there, of the `values` the game uses. What the game has apart from its
    /// console ([`SEPARATE`]) stays the game's: the console keeps its own value of that. Only one the player changed just now
    /// counts for every game, as `Keep for` says, and the game lets go of the keys in the second.
    fn console_values(mut values: BTreeMap<String, String>, (game, console): &(Saved, Saved)) -> (BTreeMap<String, String>, Vec<&'static str>) {
        let mut let_go = Vec::new();
        for key in SEPARATE {
            let Some(own) = game.as_ref().and_then(|g| g.get(*key)) else { continue };
            if values.get(*key) != Some(own) {
                let_go.push(*key);
            } else if let Some(v) = console.as_ref().and_then(|c| c.get(*key)) {
                values.insert((*key).to_string(), v.clone());
            } else {
                values.remove(*key);
            }
        }
        (values, let_go)
    }

    /// A change kept for the console ([`console_values`](Self::console_values)), written now. Unlike
    /// [`save_for_console`](Self::save_for_console) it is no wish to give up the game's file.
    fn change_console(&self, values: &BTreeMap<String, String>, saved: &(Saved, Saved)) -> bool {
        let (values, let_go) = Self::console_values(values.clone(), saved);
        crate::fsutil::write_json(&self.console_file(), &values).is_ok() && let_go.into_iter().all(|key| self.set_game_separate(key, None))
    }

    /// What a game's file keeps of `values` (`read`'s, maybe changed): any key in [`INHERIT_BY_KEY`]
    /// that the console set and the game had no override of stays inherited unless changed here.
    fn own_values(values: &BTreeMap<String, String>, (game, console): &(Saved, Saved)) -> BTreeMap<String, String> {
        let mut own = values.clone();
        for key in INHERIT_BY_KEY {
            let overridden = game.as_ref().is_some_and(|g| g.contains_key(*key));
            if !overridden && own.get(*key).is_some_and(|v| console.as_ref().and_then(|c| c.get(*key)) == Some(v)) {
                own.remove(*key);
            }
        }
        own
    }

    /// Keeps the values where `level` says after a change (the console's file for `Console`, else the game's), written
    /// soon by the card writer so a menu doesn't wait. Returns the level they are kept at now. While the card gives no
    /// answer about the files nothing is written and the player hears so (`fsutil::take_write_trouble`); the next change
    /// takes this one along.
    pub fn keep(&self, level: Level, values: &BTreeMap<String, String>) -> Level {
        self.follow(values);
        // Rare: the level comes from the files then, so a change still on its way must be in them.
        if self.unclear().is_some() {
            crate::fsutil::wait_for_writes(None);
        }
        let at = |level| if level == Level::Console { Level::Console } else { Level::Game };
        let Some(saved) = self.saved() else { return at(level) };
        let (values, found) = self.to_save(values, &saved);
        let level = at(found.unwrap_or(level));
        if level == Level::Console {
            let (console, let_go) = Self::console_values(values.clone(), &saved);
            crate::fsutil::write_json_soon(&self.console_file(), &console);
            if !let_go.is_empty() {
                // Rare too: the console has the new value before the game gives up its own.
                crate::fsutil::wait_for_writes(None);
                for key in let_go {
                    self.set_game_separate(key, None);
                }
            }
        } else {
            crate::fsutil::write_json_soon(&self.game_file(), &Self::own_values(&values, &saved));
        }
        self.caught_up(level);
        level
    }

    /// One game's own value of a separate key (`SEPARATE`), None to follow the console again: only that key changes in
    /// the game's file, nothing of the console's picture is copied in. A file left with nothing goes. False when the card
    /// refused, or gave no answer about what the file holds.
    pub fn set_game_separate(&self, key: &str, value: Option<&str>) -> bool {
        debug_assert!(SEPARATE.contains(&key));
        let Ok(saved) = crate::fsutil::read_to_change::<BTreeMap<String, String>>(&self.game_file()) else { return false };
        let mut map = saved.unwrap_or_default();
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
        if self.unclear().is_some() {
            // What was changed for this game went with its file.
            self.read();
        }
    }

    /// Back to the built-in defaults: both files go.
    pub fn restore_defaults(&self) {
        // The player let go of whatever was there.
        *self.unclear() = None;
        crate::fsutil::remove_json(&self.game_file());
        crate::fsutil::remove_json(&self.console_file());
    }
}

/// Android's player keeps its choices through [`Files::keep_now`].
#[cfg(test)]
#[path = "../android/player/src/picture.rs"]
#[allow(dead_code)]
mod android_picture;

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

    /// arqGBA renamed its options (armGBA's `armgba_*` to `arq_gba_*`), and one value that was the core's own name: what a
    /// player had chosen still reaches the core, a choice made since the rename wins over the old one, and going back to the
    /// default stays that way after a restart.
    #[test]
    fn arqgba_choices_made_under_its_old_name_still_count() {
        let dir = crate::testutil::TestDir::new("game-settings-arqgba");
        let f = Files::new(&dir, "gba", Path::new("/roms/gba/Golden Sun.gba"));
        let map = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<BTreeMap<_, _>>();
        // What the core runs with, for a start with the settings as they are on the card.
        let runs_with = |key: &str| {
            let (values, _) = f.read();
            let option = |key: &str, values: &[&str]| crate::core_options::OptionDef {
                key: key.into(), values: values.iter().map(|v| (v.to_string(), v.to_string())).collect(), default: values[0].into(),
                visible: true, ..Default::default()
            };
            let mut set = crate::core_options::OptionSet::new(crate::core_options::curation(crate::armgba::CORE), &crate::core_options::saved_from(&values));
            set.declare(Vec::new(), vec![option("arq_gba_color_correction", &["disabled", "enabled"]), option("arq_gba_frame_skip", &["disabled", "auto", "1"]),
                                         option("arq_gba_player1_saves", &["retroarch", "arq_gba"])]);
            set.get(key).unwrap().to_string()
        };
        assert_eq!(runs_with("arq_gba_color_correction"), "disabled", "nothing chosen");
        // The console's choices, as an earlier version wrote them.
        assert!(f.save_for_console(&map(&[("scaling", "native"), ("opt.armgba_color_correction", "enabled"), ("opt.armgba_player1_saves", "armgba"),
                                          ("opt.mgba_frameskip", "1")])));
        assert_eq!(f.read(), (map(&[("scaling", "native"), ("opt.arq_gba_color_correction", "enabled"), ("opt.arq_gba_player1_saves", "arq_gba"),
                                    ("opt.mgba_frameskip", "1")]), Level::Console), "only this core's names change");
        assert_eq!(runs_with("arq_gba_color_correction"), "enabled");
        assert_eq!(runs_with("arq_gba_player1_saves"), "arq_gba", "the value named after the core");
        // One game's own file, with both names in it: the new one is the later choice.
        assert!(f.save_for_game(&map(&[("opt.armgba_frame_skip", "auto"), ("opt.arq_gba_frame_skip", "1"), ("opt.armgba_color_correction", "enabled")])));
        assert_eq!(runs_with("arq_gba_frame_skip"), "1", "an old choice never replaces a new one");
        assert_eq!(runs_with("arq_gba_color_correction"), "enabled");
        // Back to the default in the pause menu: the option leaves the file, under both names.
        let (mut values, _) = f.read();
        values.remove("opt.arq_gba_frame_skip");
        assert!(f.save_for_game(&values));
        assert_eq!(runs_with("arq_gba_frame_skip"), "disabled", "the old name doesn't bring it back");
        assert!(!std::fs::read_to_string(f.game_file()).unwrap().contains("armgba_"));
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

    fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    /// A picture option changed in the pause menu while the card gives no answer about the game's files: nothing is written
    /// over them, the player hears of it, and once the card answers the next change saves both on top of what was there, at the
    /// level the values really belong to.
    #[test]
    fn a_change_after_an_unread_start_keeps_the_other_options() {
        use crate::fsutil::{no_answer, settle, take_write_trouble};
        for (own, level) in [(true, Level::Game), (false, Level::Console)] {
            for looks in [false, true] {
                let what = format!("the game's own: {own}, not found out: {looks}");
                let dir = crate::testutil::TestDir::new("game-settings-unread");
                let f = Files::new(&dir, "snes", Path::new("/roms/snes/Zelda.sfc"));
                assert!(f.save_for_console(&map(&[("scaling", "aspect"), ("effect", "crt")])));
                if own {
                    assert!(f.save_for_game(&map(&[("scaling", "native"), ("frame", "off")])));
                }
                let before = f.read().0;
                let files = [f.game_file(), crate::fsutil::backup_path(&f.game_file()), f.console_file(), crate::fsutil::backup_path(&f.console_file())];
                let on_card = || files.each_ref().map(|p| std::fs::read(p).ok());
                let was = on_card();
                let menu = Files::new(&dir, "snes", Path::new("/roms/snes/Zelda.sfc"));
                let mut values;
                let mut at;
                {
                    let _fault = if looks { no_answer::reads_and_looks(&files) } else { no_answer::reads(&files) };
                    (values, at) = menu.read();
                    assert!(values.is_empty(), "{what}");
                    values.insert("rewind".into(), "on".into());
                    at = menu.keep(at, &values);
                    assert!(settle());
                    assert!(!menu.save_for_game(&values) && !menu.save_for_console(&values), "{what}");
                    // Without a file of its own the game has nothing to lose, and the card said so.
                    if own || looks {
                        assert!(!menu.set_game_separate("play_on", Some("lower")) && !menu.set_game_separate("play_on", None), "{what}");
                    }
                    assert_eq!(on_card(), was, "{what}: all as they were");
                    assert_eq!(take_write_trouble(&dir), Some(crate::save_trouble::Trouble::Unwritable), "{what}: told");
                }
                values.insert("scaling".into(), "integer".into());
                assert_eq!(menu.keep(at, &values), level, "{what}");
                assert!(settle());
                let want: BTreeMap<_, _> = before.into_iter().chain(map(&[("rewind", "on"), ("scaling", "integer")])).collect();
                assert_eq!(Files::new(&dir, "snes", Path::new("/roms/snes/Zelda.sfc")).read(), (want, level), "{what}: after a restart");
                // Back to what the menu showed first is a change as well.
                values.remove("rewind");
                menu.keep(level, &values);
                assert!(settle());
                assert!(!f.read().0.contains_key("rewind"), "{what}");
            }
        }
    }

    /// A change that is refused although the menu opened well: the menu still has every value, and the next change saves them.
    #[test]
    fn a_change_refused_once_goes_along_with_the_next() {
        let dir = crate::testutil::TestDir::new("game-settings-later");
        let f = Files::new(&dir, "snes", Path::new("/roms/snes/Zelda.sfc"));
        assert!(f.save_for_game(&map(&[("scaling", "native"), ("frame", "off")])));
        let (mut values, level) = f.read();
        values.insert("rewind".into(), "on".into());
        {
            let _fault = crate::fsutil::no_answer::reads(&[f.game_file(), crate::fsutil::backup_path(&f.game_file())]);
            f.keep(level, &values);
            assert!(crate::fsutil::settle());
        }
        assert!(!f.read().0.contains_key("rewind"));
        values.insert("effect".into(), "crt".into());
        f.keep(level, &values);
        assert!(crate::fsutil::settle());
        assert_eq!(f.read(), (map(&[("scaling", "native"), ("frame", "off"), ("rewind", "on"), ("effect", "crt")]), Level::Game));
    }

    /// The game's file cut off, its copy good: the display choice goes in beside the picture, and the cut file is kept.
    #[test]
    fn a_display_choice_after_a_cut_off_file_goes_on_from_its_good_copy() {
        let dir = crate::testutil::TestDir::new("game-settings-cut");
        let f = Files::new(&dir, "snes", Path::new("/roms/snes/Zelda.sfc"));
        assert!(f.save_for_game(&map(&[("scaling", "native")])));
        std::fs::write(f.game_file(), "{\"sca").unwrap();
        assert!(f.set_game_separate("play_on", Some("lower")));
        assert_eq!(f.read(), (map(&[("scaling", "native"), ("play_on", "lower")]), Level::Game));
        assert_eq!(std::fs::read_to_string(crate::fsutil::with_suffix(&f.game_file(), ".damaged")).unwrap(), "{\"sca");
    }

    /// Android's player started the game while the card gave no answer about its own values, and so shows the console's. The next
    /// change belongs to the game: every other game's picture stays, the game keeps its values, and the menu shows them.
    #[test]
    fn a_change_in_androids_menu_after_an_unread_start_never_moves_a_games_values_to_its_console() {
        use super::android_picture::{Settings, SHEET};
        use crate::fsutil::{backup_path, no_answer};
        let rom = Path::new("/roms/snes/Zelda.sfc");
        let dir = crate::testutil::TestDir::new("game-settings-android");
        let f = Files::new(&dir, "snes", rom);
        let console = map(&[("scaling", "aspect"), ("effect", "crt")]);
        let game = map(&[("scaling", "native"), ("opt.region", "pal")]);
        let reset = || assert!(f.save_for_console(&console) && f.save_for_game(&game));
        let on_card = || [f.console_file(), f.game_file()].map(|p| crate::fsutil::read_json_or_backup::<BTreeMap<String, String>>(&p));
        let unread = [f.game_file(), backup_path(&f.game_file())];
        let start = || {
            let _fault = no_answer::reads(&unread);
            Settings::load(&dir, "snes", rom, Default::default())
        };
        reset();
        let mut menu = start();
        assert_eq!((menu.for_game(), menu.value("scaling")), (false, Some("aspect")), "all it could read");
        menu.change(SHEET.len(), 1).unwrap();
        assert_eq!(on_card(), [Some(console.clone()), Some(game.clone())], "Keep for: this game, which has its own");
        assert_eq!((menu.for_game(), menu.value("scaling")), (true, Some("native")));
        reset();
        let mut menu = start();
        menu.set_rewind(true).unwrap();
        let mut want = game.clone();
        want.insert("rewind".into(), "on".into());
        assert_eq!(on_card(), [Some(console.clone()), Some(want.clone())], "the change went to the game");
        assert_eq!((menu.for_game(), menu.value("scaling"), menu.core_option("region").as_deref()), (true, Some("native"), Some("pal")), "and the menu shows its values");
        menu.set_earlier(true).unwrap();
        want.insert(crate::timeline_policy::KEY.into(), "on".into());
        assert_eq!(on_card(), [Some(console.clone()), Some(want)], "the one after it too");

        // A choice that was refused and taken back is no wish to take the game's own away.
        reset();
        let mut menu = start();
        {
            let _fault = no_answer::reads(&unread);
            assert!(menu.set_core_option("region", Some("ntsc")).is_err());
        }
        menu.set_rewind(true).unwrap();
        assert_eq!(on_card()[1].as_ref().unwrap()["opt.region"], "pal");

        // Nothing could be read, and the game turns out to have none of its own: the console gets the change, nothing else.
        assert!(f.save_for_console(&console));
        let mut menu = {
            let _fault = no_answer::reads(&[f.console_file(), backup_path(&f.console_file())]);
            Settings::load(&dir, "snes", rom, Default::default())
        };
        menu.set_core_option("region", Some("pal")).unwrap();
        let mut want = console.clone();
        want.insert("opt.region".into(), "pal".into());
        assert_eq!((on_card(), menu.for_game()), ([Some(want), None], false));
    }

    /// "Keep for: every game" is refused while the game's own values are ones the menu never showed.
    #[test]
    fn values_the_menu_never_showed_are_not_made_every_games() {
        let dir = crate::testutil::TestDir::new("game-settings-never-shown");
        let f = Files::new(&dir, "snes", Path::new("/roms/snes/Zelda.sfc"));
        assert!(f.save_for_game(&map(&[("scaling", "native")])));
        let menu = Files::new(&dir, "snes", Path::new("/roms/snes/Zelda.sfc"));
        let (values, level) = {
            let _fault = crate::fsutil::no_answer::reads(&[f.game_file(), crate::fsutil::backup_path(&f.game_file())]);
            menu.read()
        };
        assert_eq!(level, Level::Defaults);
        assert!(!menu.save_for_console(&values));
        assert!(!f.console_file().exists() && f.game_file().exists());
        // Read again, the player sees them and may.
        let (values, _) = menu.read();
        assert!(menu.save_for_console(&values));
        assert_eq!(f.read(), (map(&[("scaling", "native")]), Level::Console));

        // The same for a display that only this game plays on.
        crate::fsutil::remove_json(&f.console_file());
        assert!(f.set_game_separate("play_on", Some("lower")));
        let (values, level) = {
            let _fault = crate::fsutil::no_answer::reads(&[f.game_file(), crate::fsutil::backup_path(&f.game_file())]);
            menu.read()
        };
        assert_eq!(level, Level::Defaults);
        assert!(!menu.save_for_console(&values));
        assert!(!f.console_file().exists());
        assert_eq!(f.read().0, map(&[("play_on", "lower")]));
    }

    /// The console plays on the upper display, and this game alone on the lower one. Other choices made in the game's menu are
    /// the console's, one after the other: every other game stays on the upper display and this one on its own, whether or not
    /// the card gave an answer when the game started.
    #[test]
    fn choices_for_the_console_leave_a_games_own_display_with_the_game() {
        use super::android_picture::{Settings, SHEET};
        use crate::fsutil::{backup_path, no_answer};
        let rom = Path::new("/roms/snes/Zelda.sfc");
        let lower = map(&[("play_on", "lower")]);
        for console in [map(&[("play_on", "top"), ("scaling", "aspect")]), map(&[("scaling", "aspect")])] {
            for unread in [true, false] {
                let what = format!("{console:?}, unread start: {unread}");
                let dir = crate::testutil::TestDir::new("game-settings-own-display");
                let f = Files::new(&dir, "snes", rom);
                let on_card = || [f.console_file(), f.game_file()].map(|p| crate::fsutil::read_json_or_backup::<BTreeMap<String, String>>(&p));
                let copies = [f.game_file(), backup_path(&f.game_file())];
                let reset = || {
                    assert!(f.save_for_console(&console));
                    // Twice, so there is a last good copy too.
                    assert!(f.set_game_separate("play_on", Some("top")) && f.set_game_separate("play_on", Some("lower")));
                };
                let start = || {
                    let _fault = unread.then(|| no_answer::reads(&copies));
                    Settings::load(&dir, "snes", rom, Default::default())
                };
                reset();
                let was = copies.each_ref().map(|p| std::fs::read(p).unwrap());
                let mut menu = start();
                let mut want = console.clone();
                for (key, on) in [("rewind", true), (crate::timeline_policy::KEY, true), ("rewind", false)] {
                    if key == "rewind" { menu.set_rewind(on) } else { menu.set_earlier(on) }.unwrap();
                    want.insert(key.into(), if on { "on" } else { "off" }.into());
                    assert_eq!(on_card(), [Some(want.clone()), Some(lower.clone())], "{what}: {key}");
                    assert_eq!(copies.each_ref().map(|p| std::fs::read(p).unwrap()), was, "{what}: the game's file and its copy");
                    assert_eq!((menu.for_game(), menu.value("play_on")), (false, Some("lower")), "{what}: and the menu shows it");
                }

                // "Keep for: this game" takes the display along.
                menu.change(SHEET.len(), 1).unwrap();
                assert_eq!(on_card()[0], Some(want.clone()), "{what}");
                want.insert("play_on".into(), "lower".into());
                assert_eq!((on_card()[1].clone(), menu.value("play_on")), (Some(want), Some("lower")), "{what}: kept for this game");

                // The display itself chosen for every game: the console has it, and the game follows.
                assert!(crate::fsutil::remove_json(&f.game_file()));
                reset();
                let mut menu = Settings::load(&dir, "snes", rom, Default::default());
                menu.set_values(&[("play_on", "beside".into())]).unwrap();
                assert_eq!((on_card()[0].as_ref().unwrap()["play_on"].as_str(), on_card()[1].clone()), ("beside", None), "{what}");

                // The Handheld view's page, which doesn't wait for the card.
                reset();
                let page = Files::new(&dir, "snes", rom);
                let (mut values, mut level) = {
                    let _fault = unread.then(|| no_answer::reads(&copies));
                    page.read()
                };
                let mut want = console.clone();
                for on in ["on", "off"] {
                    values.insert("rewind".into(), on.into());
                    want.insert("rewind".into(), on.into());
                    level = page.keep(level, &values);
                    crate::fsutil::wait_for_writes(None);
                    assert_eq!((level, on_card()), (Level::Console, [Some(want.clone()), Some(lower.clone())]), "{what}: the page");
                }
                values = page.read().0;
                values.insert("play_on".into(), "beside".into());
                page.keep(level, &values);
                crate::fsutil::wait_for_writes(None);
                assert_eq!((on_card()[0].as_ref().unwrap()["play_on"].as_str(), on_card()[1].clone()), ("beside", None), "{what}: the page");
            }
        }
    }
}
